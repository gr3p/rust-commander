use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::{self, File, Metadata};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use similar::{DiffTag, TextDiff};

#[derive(Debug)]
pub struct Difference {
    pub name: OsString,
    pub detail: String,
    pub sources: [bool; 2],
}

impl Difference {
    pub fn pair(&self, roots: &[PathBuf; 2], from: usize) -> Option<(PathBuf, PathBuf)> {
        self.sources[from].then(|| (roots[from].join(&self.name), roots[1 - from].join(&self.name)))
    }
}

fn check(stop: &AtomicBool) -> io::Result<()> {
    if stop.load(Ordering::Relaxed) {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "Comparison cancelled"));
    }
    Ok(())
}

fn at(path: &Path, err: io::Error) -> io::Error {
    io::Error::new(err.kind(), format!("{}: {err}", path.display()))
}

pub fn folders(roots: &[PathBuf; 2], hidden: bool, stop: &AtomicBool) -> io::Result<Vec<Difference>> {
    let mut names: BTreeMap<OsString, [Option<Metadata>; 2]> = BTreeMap::new();
    for (side, root) in roots.iter().enumerate() {
        for item in fs::read_dir(root).map_err(|e| at(root, e))? {
            check(stop)?;
            let item = item.map_err(|e| at(root, e))?;
            let name = item.file_name();
            if hidden || !name.as_encoded_bytes().starts_with(b".") {
                names.entry(name).or_default()[side] = Some(item.metadata().map_err(|e| at(&item.path(), e))?);
            }
        }
    }
    let mut rows = Vec::new();
    for (name, sides) in names {
        check(stop)?;
        let paths = [roots[0].join(&name), roots[1].join(&name)];
        let mut sources = [sides[0].is_some(), sides[1].is_some()];
        let detail = match &sides {
            _ if sides.iter().flatten().any(|m| !m.is_file() && !m.is_dir() && !m.is_symlink()) => {
                sources = [false; 2];
                "Special files can’t be copied here".into()
            }
            [Some(m), None] | [None, Some(m)] => {
                let side = if sources[0] { "left" } else { "right" };
                let kind = if m.is_dir() {
                    "folder only, without its contents"
                } else if m.is_symlink() {
                    "link"
                } else {
                    "file"
                };
                format!("Only on the {side} · {kind}")
            }
            [Some(a), Some(b)] if a.file_type() != b.file_type() => {
                sources = [false; 2];
                "The same name refers to different file types".into()
            }
            [Some(a), Some(_)] if a.is_dir() => continue,
            [Some(a), Some(_)] if a.is_symlink() => {
                let target = |path: &Path| fs::read_link(path).map_err(|e| at(path, e));
                if target(&paths[0])?.as_os_str() == target(&paths[1])?.as_os_str() {
                    continue;
                }
                "Different link targets".into()
            }
            [Some(a), Some(b)] => {
                let mut changes = Vec::new();
                match a.modified()?.cmp(&b.modified()?) {
                    std::cmp::Ordering::Greater => changes.push("Newer on the left"),
                    std::cmp::Ordering::Less => changes.push("Newer on the right"),
                    std::cmp::Ordering::Equal => {}
                }
                if a.len() != b.len() {
                    changes.push("Different size");
                } else if first_difference(&paths, stop)?.is_some() {
                    changes.push("Different content");
                } else if changes.is_empty() {
                    continue;
                } else {
                    changes.push("Same content");
                }
                if a.len() == b.len() {
                    format!("{} · {} B each", changes.join(" · "), a.len())
                } else {
                    format!("{} · Left: {} B · Right: {} B", changes.join(" · "), a.len(), b.len())
                }
            }
            [None, None] => unreachable!(),
        };
        rows.push(Difference { name, detail, sources });
    }
    Ok(rows)
}

fn open(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    let file = File::options().read(true).custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW).open(path).map_err(|e| at(path, e))?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other(format!("Not a regular file: {}", path.display())));
    }
    Ok(file)
}

// Fill a block even when a network filesystem returns a short read.
fn block(file: &mut File, buf: &mut [u8]) -> io::Result<usize> {
    let mut used = 0;
    while used < buf.len() {
        let n = file.read(&mut buf[used..])?;
        if n == 0 {
            break;
        }
        used += n;
    }
    Ok(used)
}

fn mismatch(a: &[u8], b: &[u8], offset: u64) -> Option<String> {
    if a == b {
        return None;
    }
    let i = a.iter().zip(b).position(|(x, y)| x != y).unwrap_or(a.len().min(b.len()));
    let byte = |buf: &[u8]| buf.get(i).map_or_else(|| "EOF".into(), |x| format!("0x{x:02X}"));
    Some(format!("First difference at byte offset {}  ·  Left: {}  ·  Right: {}", offset + i as u64, byte(a), byte(b)))
}

fn first_difference(paths: &[PathBuf; 2], stop: &AtomicBool) -> io::Result<Option<String>> {
    let (mut left, mut right) = (open(&paths[0])?, open(&paths[1])?);
    let (mut a, mut b) = (vec![0; 65536], vec![0; 65536]);
    let mut offset = 0;
    loop {
        check(stop)?;
        let n = block(&mut left, &mut a).map_err(|e| at(&paths[0], e))?;
        let m = block(&mut right, &mut b).map_err(|e| at(&paths[1], e))?;
        let difference = mismatch(&a[..n], &b[..m], offset);
        if n == 0 || difference.is_some() {
            return Ok(difference);
        }
        offset += n as u64;
    }
}

pub struct Comparison {
    pub difference: Option<String>,
    pub text: Option<[String; 2]>,
}

const TEXT_LIMIT: u64 = 2 * 1024 * 1024;

pub fn files(paths: &[PathBuf; 2], stop: &AtomicBool) -> io::Result<Comparison> {
    check(stop)?;
    let load = |path: &Path| -> io::Result<Option<Vec<u8>>> {
        let file = open(path)?;
        if file.metadata()?.len() > TEXT_LIMIT {
            return Ok(None);
        }
        let mut bytes = Vec::new();
        file.take(TEXT_LIMIT + 1).read_to_end(&mut bytes).map_err(|e| at(path, e))?;
        Ok((bytes.len() <= TEXT_LIMIT as usize).then_some(bytes))
    };
    let left = load(&paths[0])?;
    let right = load(&paths[1])?;
    check(stop)?;
    let (difference, text) = match (left, right) {
        (Some(a), Some(b)) => {
            let text = match (std::str::from_utf8(&a), std::str::from_utf8(&b)) {
                (Ok(x), Ok(y)) if [x, y].iter().all(|s| !s.contains('\0') && s.lines().count() <= 30000) => Some(aligned(x, y)),
                _ => None,
            };
            (mismatch(&a, &b, 0), text)
        }
        _ => (first_difference(paths, stop)?, None),
    };
    Ok(Comparison { difference, text })
}

fn aligned(a: &str, b: &str) -> [String; 2] {
    use std::fmt::Write;
    let diff = TextDiff::configure().timeout(Duration::from_secs(2)).diff_lines(a, b);
    let mut out = [String::new(), String::new()];
    for op in diff.ops() {
        let ranges = [op.old_range(), op.new_range()];
        let lines = [diff.old_slices(), diff.new_slices()];
        for i in 0..ranges[0].len().max(ranges[1].len()) {
            for side in 0..2 {
                if i >= ranges[side].len() {
                    out[side].push('\n');
                    continue;
                }
                let n = ranges[side].start + i;
                let line = lines[side][n];
                let sign = if op.tag() == DiffTag::Equal { ' ' } else { ['-', '+'][side] };
                let (body, ending) = if let Some(body) = line.strip_suffix("\r\n") {
                    (body, " ␍")
                } else if let Some(body) = line.strip_suffix('\n') {
                    (body, "")
                } else {
                    (line, " [no final newline]")
                };
                let body = body.replace('\r', "␍");
                writeln!(out[side], "{n:>5} {sign} {body}{ending}", n = n + 1).unwrap();
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::{self, Choice, Kind};

    fn pair(dir: &Path) -> [PathBuf; 2] {
        [dir.join("left"), dir.join("right")]
    }

    #[test]
    fn compares_bytes_even_when_times_and_sizes_match() {
        let tmp = tempfile::tempdir().unwrap();
        let roots = pair(tmp.path());
        let stop = AtomicBool::new(false);
        for (i, root) in roots.iter().enumerate() {
            fs::create_dir(root).unwrap();
            for (name, body) in [("same", "ab"), ("different", ["ab", "cd"][i]), ("size", ["x", "xx"][i]), ("time", "xy")] {
                let path = root.join(name);
                fs::write(&path, body).unwrap();
                let secs = if name == "time" && i == 1 { 10 } else { 5 };
                File::open(path).unwrap().set_modified(std::time::UNIX_EPOCH + Duration::from_secs(secs)).unwrap();
            }
        }
        let rows = folders(&roots, false, &stop).unwrap();
        assert_eq!(rows.len(), 3);
        assert!(rows[0].name == "different" && rows[0].detail.contains("Different content"));
        assert!(rows[1].detail.contains("Different size"));
        assert!(rows[2].detail.contains("Newer on the right") && rows[2].detail.contains("Same content"));
        assert_eq!(rows[0].pair(&roots, 1), Some((roots[1].join("different"), roots[0].join("different"))));
        stop.store(true, Ordering::Relaxed);
        assert_eq!(folders(&roots, false, &stop).unwrap_err().kind(), io::ErrorKind::Interrupted);
    }

    #[test]
    fn sync_copies_selected_level_only_and_preserves_the_other_side() {
        let tmp = tempfile::tempdir().unwrap();
        let roots = pair(tmp.path());
        let [left, right] = &roots;
        fs::create_dir_all(left.join("sub")).unwrap();
        fs::create_dir_all(right.join("conflict")).unwrap();
        fs::write(left.join("sub/deep"), "nested").unwrap();
        fs::write(left.join("copy"), "data").unwrap();
        fs::write(left.join(".hidden"), "hidden").unwrap();
        fs::write(left.join("conflict"), "file").unwrap();
        fs::write(right.join("other"), "keep").unwrap();
        let stop = AtomicBool::new(false);
        let rows = folders(&roots, false, &stop).unwrap();
        assert_eq!(rows.len(), 4);
        assert_eq!(folders(&roots, true, &stop).unwrap().len(), 5);
        assert_eq!(rows[0].sources, [false, false]);
        assert_eq!(rows[2].sources, [false, true]);
        let items: Vec<_> = rows.iter().filter_map(|r| r.pair(&roots, 0)).collect();
        let report = ops::transfer(&items, Kind::Sync, &stop, &stop, &mut |_| {}, &mut |_, _| Choice::Cancel).unwrap();
        assert_eq!(report.files, 2);
        assert!(right.join("sub").is_dir() && !right.join("sub/deep").exists());
        assert_eq!(fs::read(right.join("copy")).unwrap(), b"data");
        assert_eq!(fs::read(right.join("other")).unwrap(), b"keep");
        assert!(!right.join(".hidden").exists());
    }

    #[test]
    fn text_insertions_align_and_binary_offsets_span_blocks() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = pair(tmp.path());
        let stop = AtomicBool::new(false);
        fs::write(&paths[0], "first\nlast\n").unwrap();
        fs::write(&paths[1], "first\nextra\nlast\n").unwrap();
        let [a, b] = files(&paths, &stop).unwrap().text.unwrap();
        assert_eq!(a.lines().nth(1), Some(""));
        assert!(b.lines().nth(1).unwrap().contains("+ extra"));
        assert!(a.lines().nth(2).unwrap().ends_with("last") && b.lines().nth(2).unwrap().ends_with("last"));
        let mut bytes = vec![0; TEXT_LIMIT as usize + 1];
        fs::write(&paths[0], &bytes).unwrap();
        bytes[65536] = 255;
        fs::write(&paths[1], &bytes).unwrap();
        let result = files(&paths, &stop).unwrap();
        assert!(result.text.is_none() && result.difference.unwrap().contains("65536  ·  Left: 0x00  ·  Right: 0xFF"));
        fs::write(&paths[0], &bytes).unwrap();
        assert!(files(&paths, &stop).unwrap().difference.is_none());
        fs::write(&paths[1], &bytes[..65536]).unwrap();
        assert!(files(&paths, &stop).unwrap().difference.unwrap().contains("65536  ·  Left: 0xFF  ·  Right: EOF"));
    }
}
