use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::UNIX_EPOCH;

use crate::entry::{Entry, DIR, HIDDEN, LINK};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortKey {
    Name,
    Ext,
    Time,
    Size,
    Attr,
}

impl SortKey {
    pub fn from_config(s: &str) -> Self {
        match s {
            "ext" => Self::Ext,
            "time" => Self::Time,
            "size" => Self::Size,
            "attr" => Self::Attr,
            _ => Self::Name,
        }
    }

    pub fn as_config(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Ext => "ext",
            Self::Time => "time",
            Self::Size => "size",
            Self::Attr => "attr",
        }
    }
}

pub fn read_dir(path: &Path) -> io::Result<Vec<Entry>> {
    read_dir_while(path, || false)
}

// `stop` closes the directory fd before the next name.
pub fn read_dir_while(path: &Path, stop: impl Fn() -> bool) -> io::Result<Vec<Entry>> {
    let mut out = Vec::new();
    if path.parent().is_some() {
        out.push(Entry::dotdot());
    }
    for item in fs::read_dir(path)? {
        if stop() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        let item = item?;
        let (name, raw) = match item.file_name().into_string() {
            Ok(name) => (name, None),
            Err(raw) => (raw.to_string_lossy().into_owned(), Some(raw.into_boxed_os_str())),
        };
        // A pack, copy or save in progress writes here first. It shows once it has its real name.
        if name.starts_with(crate::ops::PARTIAL) {
            continue;
        }
        // statx on the directory fd, not a path walk from /. A file deleted meanwhile is left out.
        let meta = match item.metadata() {
            Ok(meta) => meta,
            Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
            // A dead network mount or a folder without x permission: show the name, not an error for the whole folder.
            Err(_) => {
                let kind = item.file_type().ok();
                let mut flags = 0;
                if kind.is_some_and(|kind| kind.is_dir()) {
                    flags |= DIR;
                }
                if kind.is_some_and(|kind| kind.is_symlink()) {
                    flags |= LINK;
                }
                if name.starts_with('.') {
                    flags |= HIDDEN;
                }
                out.push(Entry { name: name.into(), raw, size: 0, mtime: 0, mode: 0, flags });
                continue;
            }
        };
        let is_link = meta.file_type().is_symlink();
        let is_dir = if is_link {
            fs::metadata(item.path()).map(|m| m.is_dir()).unwrap_or(false)
        } else {
            meta.is_dir()
        };
        let mut flags = 0;
        if is_dir {
            flags |= DIR;
        }
        if is_link {
            flags |= LINK;
        }
        if name.starts_with('.') {
            flags |= HIDDEN;
        }
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        out.push(Entry {
            name: name.into(),
            raw,
            size: if is_dir { 0 } else { meta.len() },
            mtime,
            mode: meta.permissions().mode(),
            flags,
        });
    }
    Ok(out)
}

fn has_parent(entries: &[Entry]) -> bool {
    entries.first().is_some_and(|e| e.name.as_ref() == "..")
}

fn candidates(entries: &[Entry], show_hidden: bool) -> impl Iterator<Item = (usize, &Entry)> {
    entries.iter().enumerate().filter(move |(_, e)| e.name.as_ref() != ".." && (show_hidden || !e.is_hidden()))
}

pub(crate) enum NameFilter {
    Contains(String),
    SingleStar(String, String),
    Wildcard(Vec<char>),
}

impl NameFilter {
    pub(crate) fn new(filter: String) -> Self {
        if !filter.contains('?') {
            let Some((start, end)) = filter.split_once('*') else { return Self::Contains(filter) };
            if !end.contains('*') {
                return Self::SingleStar(start.into(), end.into());
            }
        }
        Self::Wildcard(filter.chars().collect())
    }

    pub(crate) fn matches(&self, name: &str) -> bool {
        match self {
            Self::Contains(text) => text.is_empty() || name.contains(text),
            Self::SingleStar(start, end) => name.strip_prefix(start).is_some_and(|rest| rest.ends_with(end)),
            Self::Wildcard(pattern) => wildcard_match(pattern, name),
        }
    }
}

fn matching<'a>(entries: &'a [Entry], show_hidden: bool, filter: &str) -> impl Iterator<Item = (usize, String)> + 'a {
    let filter = NameFilter::new(filter.to_lowercase());
    // Lowercased once per entry, not twice per comparison.
    candidates(entries, show_hidden).filter_map(move |(i, e)| {
        let name = e.name.to_lowercase();
        filter.matches(&name).then_some((i, name))
    })
}

pub(crate) fn visible_count(entries: &[Entry], show_hidden: bool, filter: &str) -> usize {
    let count = if filter.is_empty() {
        candidates(entries, show_hidden).count()
    } else {
        matching(entries, show_hidden, filter).count()
    };
    count + usize::from(has_parent(entries))
}

pub(crate) fn visible_entry<'a>(
    entries: &'a [Entry], sort: SortKey, ascending: bool, show_hidden: bool, filter: &str, cursor: usize,
) -> Option<&'a Entry> {
    let parent = usize::from(has_parent(entries));
    if cursor < parent {
        return entries.first();
    }
    let at = cursor - parent;
    let mut keyed: Vec<_> = matching(entries, show_hidden, filter).collect();
    if at >= keyed.len() {
        return None;
    }
    // Selection is unstable: break ties by input position to match the stable sort in visible_indices.
    let (_, selected, _) = keyed.select_nth_unstable_by(at, |(a, a_low), (b, b_low)| {
        cmp_entries(&entries[*a], a_low, &entries[*b], b_low, sort, ascending).then_with(|| a.cmp(b))
    });
    entries.get(selected.0)
}

pub fn visible_indices(
    entries: &[Entry],
    sort: SortKey,
    ascending: bool,
    show_hidden: bool,
    filter: &str,
) -> Vec<usize> {
    let mut keyed: Vec<_> = matching(entries, show_hidden, filter).collect();
    keyed.sort_by(|(a, a_low), (b, b_low)| cmp_entries(&entries[*a], a_low, &entries[*b], b_low, sort, ascending));
    let mut idxs: Vec<usize> = keyed.into_iter().map(|(i, _)| i).collect();
    if has_parent(entries) {
        idxs.insert(0, 0);
    }
    idxs
}

// `*` and `?` match the whole name; the pattern and name are compared as given, so lowercase both for a case-blind match.
pub fn wildcard_match(pattern: &[char], name: &str) -> bool {
    // The part after the last star must match the end, without backtracking.
    let mut chars = name.chars();
    let mut pattern = pattern;
    while let Some((&tail, rest)) = pattern.split_last() {
        if tail == '*' {
            break;
        }
        let Some(c) = chars.next_back() else { return false };
        if tail != '?' && tail != c {
            return false;
        }
        pattern = rest;
    }
    let mut retry = None;
    while !chars.as_str().is_empty() {
        // `*` is checked first, so a `*` in the name cannot use it up as a literal.
        if let Some(rest) = pattern.strip_prefix(&['*']) {
            if rest.is_empty() {
                return true;
            }
            pattern = rest;
            retry = Some((rest, chars.clone()));
        } else if pattern.first().is_some_and(|&p| chars.next().is_some_and(|c| p == '?' || p == c)) {
            pattern = &pattern[1..];
        } else if let Some((rest, start)) = &mut retry {
            start.next();
            chars = start.clone();
            pattern = rest;
        } else {
            return false;
        }
    }
    pattern.iter().all(|&p| p == '*')
}

fn cmp_entries(a: &Entry, a_low: &str, b: &Entry, b_low: &str, sort: SortKey, ascending: bool) -> std::cmp::Ordering {
    let dir = b.is_dir().cmp(&a.is_dir());
    if dir != std::cmp::Ordering::Equal {
        return dir;
    }
    let name = || a_low.cmp(b_low);
    let ord = match sort {
        SortKey::Name => name(),
        SortKey::Ext => extension(&a.name).cmp(extension(&b.name)).then_with(name),
        SortKey::Time => a.mtime.cmp(&b.mtime).then_with(name),
        SortKey::Size => a.size.cmp(&b.size).then_with(name),
        SortKey::Attr => (a.mode & 0o7777).cmp(&(b.mode & 0o7777)).then_with(name),
    };
    if ascending { ord } else { ord.reverse() }
}

pub fn extension(name: &str) -> &str {
    match name.rsplit_once('.') {
        Some((base, ext)) if !base.is_empty() => ext,
        _ => "",
    }
}

pub fn is_audio(name: &str) -> bool {
    matches!(
        extension(name).to_ascii_lowercase().as_str(),
        "mp3" | "flac" | "wav" | "ogg" | "opus" | "aac" | "m4a" | "wma" | "aiff" | "aif"
    )
}

pub fn is_video(name: &str) -> bool {
    matches!(
        extension(name).to_ascii_lowercase().as_str(),
        "mp4" | "mkv" | "webm" | "avi" | "mov" | "m4v" | "mpg" | "mpeg" | "wmv" | "flv" | "ts" | "m2ts" | "ogv" | "3gp"
    )
}

pub fn is_pdf(name: &str) -> bool {
    extension(name).eq_ignore_ascii_case("pdf")
}

pub fn is_archive(name: &str) -> bool {
    matches!(
        extension(name).to_ascii_lowercase().as_str(),
        "zip" | "7z" | "rar" | "tar" | "gz" | "tgz" | "bz2" | "xz" | "jar"
    )
}

pub fn is_media(name: &str) -> bool {
    is_audio(name) || is_video(name)
}

pub fn is_icon_preview(name: &str) -> bool {
    is_media(name) || is_pdf(name) || is_archive(name)
}

// GTK symbolic icon names, resolved by the active icon theme.
pub fn file_icon(name: &str, is_dir: bool, is_link: bool) -> &'static str {
    if name == ".." {
        return "";
    }
    if is_link {
        return "insert-link-symbolic";
    }
    if is_dir {
        return "folder-symbolic";
    }
    if is_audio(name) {
        return "audio-x-generic-symbolic";
    }
    if is_video(name) {
        return "video-x-generic-symbolic";
    }
    match extension(name).to_ascii_lowercase().as_str() {
        "txt" | "md" | "log" => "text-x-generic-symbolic",
        "jpg" | "jpeg" | "jfif" | "png" | "gif" | "webp" | "heic" | "heif" | "psd" | "psb" => "image-x-generic-symbolic",
        "zip" | "7z" | "rar" | "tar" | "gz" | "jar" => "package-x-generic-symbolic",
        "pdf" => "application-pdf",
        "rs" | "py" | "js" | "ts" | "go" | "c" | "h" => "text-x-generic-symbolic",
        _ => "text-x-generic-symbolic",
    }
}

// st_mode: file type, then rwx for user, group and other.
pub fn format_attr(mode: u32) -> String {
    if mode == 0 {
        return String::new();
    }
    let mut out = String::with_capacity(10);
    out.push(match mode & 0o170000 {
        0o040000 => 'd',
        0o120000 => 'l',
        _ => '-',
    });
    for (bit, ch) in [
        (0o400, 'r'),
        (0o200, 'w'),
        (0o100, 'x'),
        (0o040, 'r'),
        (0o020, 'w'),
        (0o010, 'x'),
        (0o004, 'r'),
        (0o002, 'w'),
        (0o001, 'x'),
    ] {
        out.push(if mode & bit != 0 { ch } else { '-' });
    }
    out
}

pub fn format_size(n: u64) -> String {
    const K: f64 = 1024.0;
    let n = n as f64;
    if n < K {
        format!("{}", n as u64)
    } else if n < K * K {
        format!("{:.1} K", n / K)
    } else if n < K * K * K {
        format!("{:.1} M", n / (K * K))
    } else {
        format!("{:.1} G", n / (K * K * K))
    }
}

pub fn format_mtime(secs: i64) -> String {
    if secs <= 0 {
        return String::new();
    }
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let time = secs as libc::time_t;
    if !unsafe { libc::localtime_r(&time, &mut tm) }.is_null() {
        return format!(
            "{:04}-{:02}-{:02} {:02}:{:02}",
            tm.tm_year + 1900,
            tm.tm_mon + 1,
            tm.tm_mday,
            tm.tm_hour,
            tm.tm_min
        );
    }
    let days = secs.div_euclid(86_400);
    let tod = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_unix_days(days);
    let h = tod / 3600;
    let min = (tod % 3600) / 60;
    format!("{y:04}-{m:02}-{d:02} {h:02}:{min:02}")
}

// Howard Hinnant: days since Unix epoch to a civil date.
fn civil_from_unix_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y as i32, m as u32, d as u32)
}

/// Longest extension the Ext column makes room for. Longer ones are cut with an ellipsis.
pub const EXT_CHARS: usize = 4;

/// The strings that decide how wide each column has to be. The window measures them in its own font.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ColumnTexts {
    pub name: Vec<String>,
    pub ext: Vec<String>,
    pub size: Vec<String>,
    pub date: Vec<String>,
    pub attr: Vec<String>,
}

/// Keeps the longest few texts offered, by character count.
struct Longest {
    keep: usize,
    items: Vec<(usize, String)>,
}

impl Longest {
    fn new(keep: usize) -> Self {
        Self { keep, items: Vec::with_capacity(keep + 1) }
    }

    fn offer(&mut self, chars: usize, text: impl FnOnce() -> String) {
        if self.items.len() == self.keep && chars <= self.items[0].0 {
            return;
        }
        let at = self.items.partition_point(|(n, _)| *n < chars);
        self.items.insert(at, (chars, text()));
        if self.items.len() > self.keep {
            self.items.remove(0);
        }
    }

    fn into_texts(self) -> Vec<String> {
        self.items.into_iter().map(|(_, text)| text).collect()
    }
}

/// The widest cells of each column: the longest names and sizes, every extension cut to `EXT_CHARS`, every
/// distinct attribute string, and one date. Dates all have the same length, so one stands for them all.
pub fn column_texts(entries: &[Entry]) -> ColumnTexts {
    let mut name = Longest::new(12);
    let mut size = Longest::new(6);
    let mut ext = std::collections::BTreeSet::new();
    let mut attr = std::collections::BTreeSet::new();
    let mut dated = false;
    for entry in entries {
        if entry.name.as_ref() == ".." {
            continue;
        }
        name.offer(shown_name_chars(entry), || {
            let suffix = if entry.is_dir() {
                "/"
            } else if entry.is_symlink() {
                "@"
            } else {
                ""
            };
            format!("{}{suffix}", entry.name)
        });
        let ext_text: String = extension(&entry.name).chars().take(EXT_CHARS).collect();
        if !ext_text.is_empty() {
            ext.insert(ext_text);
        }
        let size_text = if entry.is_dir() && entry.size == 0 { "<DIR>".to_string() } else { format_size(entry.size) };
        size.offer(size_text.chars().count(), || size_text.clone());
        dated |= entry.mtime > 0;
        let mode = format_attr(entry.mode);
        if !mode.is_empty() {
            attr.insert(mode);
        }
    }
    ColumnTexts {
        name: name.into_texts(),
        ext: ext.into_iter().collect(),
        size: size.into_texts(),
        date: if dated { vec!["0000-00-00 00:00".into()] } else { Vec::new() },
        attr: attr.into_iter().collect(),
    }
}

fn shown_name_chars(entry: &Entry) -> usize {
    let suffix = usize::from(entry.is_dir() || entry.is_symlink());
    entry.name.chars().count() + suffix
}

/// Fits the columns to the pane. `ideal` is what each column needs to show its widest cell. The columns after Name
/// keep exactly that, so Size, Date and Attr carry no air and lose no text.
///
/// Name takes what the others leave, so long names never decide the layout, and it gets at least `name_floor`. When
/// the others leave less, the least useful ones drop out, Attr first, then Ext, Date and Size, each given as a width
/// of 0, until names have their room. Only when even Name alone does not fit is the sum wider than the pane, and the
/// list scrolls sideways.
pub fn fit_columns(ideal: [i32; 5], name_floor: i32, avail: i32) -> [i32; 5] {
    if avail <= 0 {
        return ideal;
    }
    let mut out = ideal;
    let mut left = avail - out[1..].iter().sum::<i32>();
    for i in [4, 1, 3, 2] {
        if left >= name_floor {
            break;
        }
        left += out[i];
        out[i] = 0;
    }
    out[0] = left.max(name_floor);
    out
}

pub fn entry_path(dir: &Path, entry: &Entry) -> std::path::PathBuf {
    if entry.flags & crate::entry::FEED != 0 {
        if let Some(raw) = &entry.raw {
            return std::path::PathBuf::from(&**raw);
        }
    }
    if entry.name.as_ref() == ".." {
        dir.parent().unwrap_or(dir).to_path_buf()
    } else if let Some(raw) = &entry.raw {
        dir.join(&**raw)
    } else {
        dir.join(entry.name.as_ref())
    }
}

#[cfg(test)]
mod tests {
    use super::wildcard_match;

    fn hit(pattern: &str, name: &str) -> bool {
        wildcard_match(&pattern.chars().collect::<Vec<_>>(), name)
    }

    #[test]
    fn listing_leaves_out_files_still_being_written() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(".rust-commander-partial-abc.zip"), b"half").unwrap();
        std::fs::write(dir.path().join(".hidden"), b"").unwrap();
        let names: Vec<String> = super::read_dir(dir.path()).unwrap().iter().map(|e| e.name.to_string()).collect();
        assert_eq!(names, ["..", ".hidden"]);
    }

    #[test]
    fn single_star_does_not_allow_overlapping_prefix_and_suffix() {
        let filter = super::NameFilter::new("åb*bö".into());
        assert!(!filter.matches("åbö"));
        assert!(filter.matches("åbbö"));
        assert!(filter.matches("åb123bö"));
    }

    #[test]
    fn wildcard_backtracks_by_unicode_character_before_a_fixed_suffix() {
        assert!(hit("*å?b*.txt", "åååöbar.txt"));
        assert!(hit("**?.txt", "ö.txt"));
        assert!(!hit("*å?b*.txt", "åb.txt"));
        assert!(!hit("a*?.txt", "a.txt"));
    }

    #[test]
    fn star_in_the_name_still_matches_a_star_pattern() {
        assert!(hit("a*", "a*b"));
        assert!(hit("*", "*abc"));
        assert!(hit("*.txt", "*x.txt"));
        assert!(hit("a?c", "abc"));
        assert!(!hit("*.txt", "a.rs"));
    }
}
