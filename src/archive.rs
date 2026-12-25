use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::ffi::CString;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::raw::c_int;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use crate::entry::{Entry, DIR, HIDDEN};
use crate::ops::{Choice, Progress, Report};


#[derive(Clone, Debug)]
pub struct Member {
    pub name: String,
    pub size: u64,
    pub dir: bool,
}

#[derive(Clone, Debug)]
pub struct Listed {
    pub members: Vec<Member>,
    pub needs_password: bool,
}

#[derive(Debug)]
pub enum Fail {
    NeedPassword,
    BadPassword,
    Cancelled,
    Damaged(String),
    Message(String),
}

impl std::fmt::Display for Fail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Fail::NeedPassword => write!(f, "Password required"),
            Fail::BadPassword => write!(f, "Wrong password"),
            Fail::Cancelled => write!(f, "Cancelled"),
            Fail::Damaged(why) => write!(f, "Damaged data: {why}"),
            Fail::Message(text) => write!(f, "{text}"),
        }
    }
}

impl From<io::Error> for Fail {
    fn from(err: io::Error) -> Self {
        Fail::Message(err.to_string())
    }
}

impl From<zip::result::ZipError> for Fail {
    fn from(err: zip::result::ZipError) -> Self {
        match err {
            zip::result::ZipError::InvalidPassword => Fail::BadPassword,
            zip::result::ZipError::UnsupportedArchive(zip::result::ZipError::PASSWORD_REQUIRED) => Fail::NeedPassword,
            zip::result::ZipError::Io(err) => Fail::Message(err.to_string()),
            other @ zip::result::ZipError::InvalidArchive(_) => Fail::Message(format!("Archive is damaged or incomplete ({other})")),
            other => Fail::Message(other.to_string()),
        }
    }
}

impl From<unrar_ng::error::UnrarError> for Fail {
    fn from(err: unrar_ng::error::UnrarError) -> Self {
        match err.code {
            unrar_ng::error::Code::MissingPassword => Fail::NeedPassword,
            unrar_ng::error::Code::BadPassword => Fail::BadPassword,
            _ => Fail::Message(err.to_string()),
        }
    }
}

pub fn unpack_mark(name: &str) -> &'static str {
    let bytes = name.as_bytes();
    if suffix(bytes, b".zip") {
        "Z"
    } else if suffix(bytes, b".tar") || suffix(bytes, b".tar.gz") || suffix(bytes, b".tgz") {
        "T"
    } else {
        ""
    }
}

fn suffix(bytes: &[u8], tail: &[u8]) -> bool {
    bytes.len() >= tail.len() && bytes[bytes.len() - tail.len()..].eq_ignore_ascii_case(tail)
}

pub fn is_archive(path: &Path) -> bool {
    matches!(extension(path), Some("zip" | "rar" | "tar" | "tgz" | "gz"))
}

pub fn is_seven_zip(path: &Path) -> bool {
    path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| ext.eq_ignore_ascii_case("7z"))
}

pub fn can_browse(path: &Path) -> bool {
    is_archive(path) || is_seven_zip(path)
}

// gz is one compressed file. Testing it is not the archive test, and 7z is not asked to do it.
pub fn is_testable(path: &Path) -> bool {
    matches!(extension(path), Some("zip" | "rar" | "tar" | "tgz")) || is_seven_zip(path)
}

pub fn list(path: &Path, password: Option<&str>) -> Result<Listed, Fail> {
    list_until(path, password, &AtomicBool::new(false))
}

/// Like `list`, but `cancel` stops it between members with `Fail::Cancelled`. A large tgz is read to the end.
pub fn list_until(path: &Path, password: Option<&str>, cancel: &AtomicBool) -> Result<Listed, Fail> {
    match extension(path) {
        Some("zip") => list_zip(path, password, cancel),
        Some("rar") => list_rar(path, password, cancel),
        Some("tar" | "tgz") => list_tar(path, cancel),
        Some("gz") => list_gz(path),
        _ => Err(Fail::Message("Not an archive".into())),
    }
}

/// Read-only member table for quick view, in the style of `unzip -l`.
pub fn format_listed(path: &Path, listed: &Listed) -> String {
    let mut out = format!("{}\n\n{:>14}  Name\n{:->14}  ----\n", volume_label(path), "Size", "");
    let (mut files, mut dirs, mut total) = (0u64, 0u64, 0u64);
    for member in &listed.members {
        if member.dir {
            dirs += 1;
            out.push_str(&format!("{:>14}  {}\n", "<DIR>", member.name));
        } else {
            files += 1;
            total = total.saturating_add(member.size);
            out.push_str(&format!("{:>14}  {}\n", member.size, member.name));
        }
    }
    out.push_str(&format!("{:->14}  ----\n{total:>14}  {files} files, {dirs} folders\n", ""));
    if listed.needs_password {
        out.push_str("\nEncrypted members are hidden (password required)\n");
    }
    out
}

/// One directory level inside an archive. `prefix` is empty or ends with `/`.
pub fn browse_entries(members: &[Member], prefix: &str) -> Vec<Entry> {
    use std::collections::BTreeMap;
    let mut rows: BTreeMap<String, (bool, u64)> = BTreeMap::new();
    for member in members {
        let Some(rest) = member.name.strip_prefix(prefix) else { continue };
        if rest.is_empty() {
            continue;
        }
        let (name, nested) = match rest.split_once('/') {
            Some((head, _)) => (head, true),
            None => (rest, member.dir),
        };
        if name.is_empty() {
            continue;
        }
        let slot = rows.entry(name.to_string()).or_insert((false, 0));
        if nested {
            slot.0 = true;
            slot.1 = 0;
        } else if !slot.0 {
            slot.1 = member.size;
        }
    }
    let mut out = vec![Entry::dotdot()];
    for (name, (dir, size)) in rows {
        let mut flags = 0;
        if dir {
            flags |= DIR;
        }
        if name.starts_with('.') {
            flags |= HIDDEN;
        }
        out.push(Entry { name: name.into(), raw: None, size: if dir { 0 } else { size }, mtime: 0, mode: 0, flags });
    }
    out
}

pub fn member_name(prefix: &str, name: &str) -> String {
    let mut full = String::with_capacity(prefix.len() + name.len());
    full.push_str(prefix);
    full.push_str(name);
    full
}

/// Parent prefix. `None` means this prefix is the archive root.
pub fn prefix_up(prefix: &str) -> Option<String> {
    if prefix.is_empty() {
        return None;
    }
    let trimmed = prefix.trim_end_matches('/');
    match trimmed.rfind('/') {
        Some(at) => Some(format!("{}/", &trimmed[..at])),
        None => Some(String::new()),
    }
}

pub fn location(file: &Path, prefix: &str) -> String {
    let mut out = file.display().to_string();
    out.push('/');
    out.push_str(prefix);
    out
}

pub fn mark_path(file: &Path, prefix: &str, name: &str) -> PathBuf {
    file.join(member_name(prefix, name))
}

pub fn is_readme(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name == "readme" || name == "read.me" || name.starts_with("readme.")
}

pub struct Piece {
    pub bytes: Vec<u8>,
    pub truncated: bool,
}

/// The first bytes of one member. Stops at `MEMBER_CAP` so a preview cannot read a whole large file.
pub fn read_member(path: &Path, name: &str, seven: Option<&Path>, cancel: &AtomicBool) -> Result<Piece, Fail> {
    match extension(path) {
        Some("zip") => read_zip(path, name, cancel),
        Some("rar") => read_rar(path, name, cancel),
        Some("tar" | "tgz") => read_tar(path, name, cancel),
        Some("gz") => read_gz(path, name, cancel),
        _ if is_seven_zip(path) => read_seven(path, name, seven, cancel),
        _ => Err(Fail::Message("Not an archive".into())),
    }
}

pub fn extract(
    path: &Path,
    dest: &Path,
    names: Option<&HashSet<String>>,
    password: Option<&str>,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&Progress),
    conflict: &mut dyn FnMut(&Path, &Path) -> Choice,
) -> Result<Report, Fail> {
    // The chosen folder may be reached through a link (a pane entered via one); links below it stay refused.
    let real = fs::canonicalize(dest).ok();
    let dest = real.as_deref().unwrap_or(dest);
    match extension(path) {
        Some("zip") => extract_zip(path, dest, names, password, cancel, progress, conflict),
        Some("rar") => extract_rar(path, dest, names, password, cancel, progress, conflict),
        Some("tar" | "tgz") => extract_tar(path, dest, names, cancel, progress, conflict),
        _ => Err(Fail::Message("Not an archive".into())),
    }
}

fn extension(path: &Path) -> Option<&str> {
    let name = path.file_name()?.to_str()?;
    if suffix(name.as_bytes(), b".tar.gz") {
        return Some("tgz");
    }
    let ext = path.extension()?.to_str()?;
    if ext.eq_ignore_ascii_case("zip") || ext.eq_ignore_ascii_case("jar") {
        Some("zip")
    } else if ext.eq_ignore_ascii_case("rar") {
        Some("rar")
    } else if ext.eq_ignore_ascii_case("tar") {
        Some("tar")
    } else if ext.eq_ignore_ascii_case("tgz") {
        Some("tgz")
    } else if ext.eq_ignore_ascii_case("gz") {
        Some("gz")
    } else {
        None
    }
}

fn list_gz(path: &Path) -> Result<Listed, Fail> {
    let name = gz_inner_name(path).ok_or_else(|| Fail::Message("Not an archive".into()))?;
    let mut dec = flate2::read::GzDecoder::new(File::open(path)?);
    let mut probe = [0u8; 1];
    dec.read(&mut probe)?;
    Ok(Listed { members: vec![Member { name, size: gz_isize(path), dir: false }], needs_password: false })
}

fn gz_inner_name(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    if !suffix(name.as_bytes(), b".gz") {
        return None;
    }
    let stem = &name[..name.len() - 3];
    (!stem.is_empty()).then(|| stem.to_string())
}

fn gz_isize(path: &Path) -> u64 {
    let Ok(mut file) = File::open(path) else { return 0 };
    let Ok(len) = file.metadata().map(|meta| meta.len()) else { return 0 };
    if len < 8 || file.seek(SeekFrom::End(-4)).is_err() {
        return 0;
    }
    let mut buf = [0u8; 4];
    file.read_exact(&mut buf).map(|()| u32::from_le_bytes(buf) as u64).unwrap_or(0)
}

fn read_capped(input: &mut dyn Read, cancel: &AtomicBool) -> Result<Piece, Fail> {
    let mut bytes = Vec::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(Fail::Cancelled);
        }
        let n = input.read(&mut buf).map_err(|err| match err.kind() {
            io::ErrorKind::InvalidData => Fail::Damaged(err.to_string()),
            _ => Fail::from(err),
        })?;
        if n == 0 {
            return Ok(Piece { bytes, truncated: false });
        }
        let room = MEMBER_CAP.saturating_sub(bytes.len() as u64) as usize;
        if room == 0 || n > room {
            bytes.extend_from_slice(&buf[..room.min(n)]);
            return Ok(Piece { bytes, truncated: true });
        }
        bytes.extend_from_slice(&buf[..n]);
    }
}

fn missing(name: &str) -> Fail {
    Fail::Message(format!("{name} is not in the archive"))
}

fn too_big(name: &str) -> Fail {
    Fail::Message(format!("{name} is larger than 8 MB. Alt+F9 unpacks it."))
}

fn read_zip(path: &Path, name: &str, cancel: &AtomicBool) -> Result<Piece, Fail> {
    let mut archive = zip::ZipArchive::new(File::open(path)?)?;
    for index in 0..archive.len() {
        if cancel.load(Ordering::Relaxed) {
            return Err(Fail::Cancelled);
        }
        let file = archive.by_index_raw(index)?;
        let encrypted = file.encrypted();
        let found = zip_name(&file).as_deref() == Some(name);
        let dir = file.is_dir();
        drop(file);
        if !found || dir {
            continue;
        }
        if encrypted {
            return Err(Fail::NeedPassword);
        }
        let mut file = archive.by_index(index)?;
        return read_capped(&mut file, cancel);
    }
    Err(missing(name))
}

fn read_tar(path: &Path, name: &str, cancel: &AtomicBool) -> Result<Piece, Fail> {
    let mut archive = open_tar(path)?;
    for entry in archive.entries()? {
        if cancel.load(Ordering::Relaxed) {
            return Err(Fail::Cancelled);
        }
        let mut entry = entry?;
        let Some(Seen::File { name: got, .. }) = classify(&entry)? else { continue };
        if got != name {
            continue;
        }
        return read_capped(&mut entry, cancel);
    }
    Err(missing(name))
}

fn read_gz(path: &Path, name: &str, cancel: &AtomicBool) -> Result<Piece, Fail> {
    if gz_inner_name(path).as_deref() != Some(name) {
        return Err(missing(name));
    }
    let mut dec = flate2::read::GzDecoder::new(File::open(path)?);
    read_capped(&mut dec, cancel)
}

fn read_rar(path: &Path, name: &str, cancel: &AtomicBool) -> Result<Piece, Fail> {
    let owned = rar_path(path);
    let mut archive = open_rar(&owned, None).open_for_processing()?;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(Fail::Cancelled);
        }
        let Some(at) = archive.read_header()? else { return Err(missing(name)) };
        let got = at.entry().filename.to_str().and_then(|raw| slash(&raw.replace('\\', "/")));
        let size = at.entry().unpacked_size;
        let dir = at.entry().is_directory();
        if got.as_deref() == Some(name) && !dir {
            if size > MEMBER_CAP {
                return Err(too_big(name));
            }
            let (bytes, _) = at.read()?;
            return Ok(Piece { bytes, truncated: false });
        }
        archive = at.skip()?;
    }
}

fn read_seven(path: &Path, name: &str, bin: Option<&Path>, cancel: &AtomicBool) -> Result<Piece, Fail> {
    let Some(bin) = bin else {
        return Err(Fail::Message(crate::pack::SEVEN_ZIP_UNPACK.into()));
    };
    let mut child = spawn_7z(
        bin,
        &[
            std::ffi::OsStr::new("x"),
            std::ffi::OsStr::new("-so"),
            std::ffi::OsStr::new("-y"),
            std::ffi::OsStr::new("-bso0"),
            std::ffi::OsStr::new("-bsp0"),
            // A member named like a switch or @listfile is still a name.
            std::ffi::OsStr::new("--"),
            path.as_os_str(),
            std::ffi::OsStr::new(name),
        ],
        None,
    )?;
    let mut input = child.stdout.take().ok_or_else(|| Fail::Message("7z produced no output".into()))?;
    if let Some(mut err) = child.stderr.take() {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = err.read_to_end(&mut buf);
        });
    }
    let read = read_until_cancel(&child, cancel, || read_capped(&mut input, cancel));
    if cancel.load(Ordering::Relaxed) {
        stop_7z(&mut child);
        return Err(Fail::Cancelled);
    }
    // Past the cap or after a read error 7z may still be writing, and nothing reads it any more.
    if read.as_ref().is_err() || read.as_ref().is_ok_and(|piece| piece.truncated) {
        stop_7z(&mut child);
        return read;
    }
    let status = child.wait()?;
    if !status.success() {
        return Err(Fail::Message(format!("7z could not read {name}")));
    }
    read
}

fn list_zip(path: &Path, password: Option<&str>, cancel: &AtomicBool) -> Result<Listed, Fail> {
    let mut archive = zip::ZipArchive::new(File::open(path)?)?;
    let mut listed = Listed { members: Vec::new(), needs_password: false };
    let mut verified = false;
    for index in 0..archive.len() {
        if cancel.load(Ordering::Relaxed) {
            return Err(Fail::Cancelled);
        }
        // Raw access reads metadata only; decrypting AES costs a key derivation per entry.
        let file = archive.by_index_raw(index)?;
        let encrypted = file.encrypted();
        let member = zip_name(&file)
            .filter(|_| !file.is_symlink())
            .map(|name| Member { name, size: file.size(), dir: file.is_dir() });
        drop(file);
        if encrypted && password.is_none() {
            listed.needs_password = true;
            continue;
        }
        if encrypted && !verified {
            zip_at(&mut archive, index, password)?;
            verified = true;
        }
        listed.members.extend(member);
    }
    Ok(listed)
}

fn extract_zip(
    path: &Path,
    dest: &Path,
    names: Option<&HashSet<String>>,
    password: Option<&str>,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&Progress),
    conflict: &mut dyn FnMut(&Path, &Path) -> Choice,
) -> Result<Report, Fail> {
    let mut archive = zip::ZipArchive::new(File::open(path)?)?;
    let mut plan = Vec::new();
    for index in 0..archive.len() {
        let file = archive.by_index_raw(index)?;
        if file.encrypted() && password.is_none() {
            return Err(Fail::NeedPassword);
        }
        if file.is_symlink() {
            continue;
        }
        let Some(name) = zip_name(&file) else { continue };
        if names.is_some_and(|set| !set.contains(&name)) {
            continue;
        }
        plan.push((index, name, file.is_dir(), file.size()));
    }
    // Sizes come from the archive, so a crafted one must not wrap the total.
    let total = plan.iter().filter(|item| !item.2).map(|item| item.3).fold(0u64, u64::saturating_add);
    ensure_room(dest, total)?;
    let file_total = plan.iter().filter(|item| !item.2).count() as u64;
    let mut file_index = 0u64;
    let mut written = 0u64;
    let mut files = 0u64;
    let mut damaged = Vec::new();
    let mut policy = Policy::Ask;
    for (index, name, dir, size) in plan {
        if cancel.load(Ordering::Relaxed) {
            return Ok(Report { cancelled: true, files });
        }
        let rel = PathBuf::from(&name);
        let target = located(dest, &rel)?;
        if dir {
            ensure_dir(&target)?;
            continue;
        }
        let output = crate::ops::Target::new(&target)?;
        match keep(&target, &rel, &mut policy, conflict)? {
            Keep::Skip => continue,
            Keep::Cancel => return Ok(Report { cancelled: true, files }),
            Keep::Write => {}
        }
        let mut file = zip_at(&mut archive, index, password)?;
        let encrypted = file.encrypted();
        // Only the exec bits come from the archive. The umask applies as for any new file.
        let mode = if file.unix_mode().is_some_and(|mode| mode & 0o111 != 0) { 0o755 } else { 0o644 };
        let time = zip_time(&file);
        file_index += 1;
        let note = format!("{}\n{}", volume_label(path), file_line(file_index, file_total, &name));
        let mut step = |update: &Progress| {
            let mut update = update.clone();
            update.note = note.clone();
            progress(&update);
        };
        match write_reader(&mut file, &target, &output, mode, time, size, &mut written, total, &rel, cancel, &mut step) {
            Ok(()) => files += 1,
            Err(Fail::Cancelled) => return Ok(Report { cancelled: true, files }),
            Err(Fail::Damaged(why)) => {
                // ZipCrypto lets 1 in 256 wrong passwords through to the CRC check.
                if encrypted {
                    return Err(Fail::BadPassword);
                }
                damaged.push(format!("{name}  ({why})"));
            }
            Err(err) => return Err(err),
        }
    }
    finish(files, damaged)
}

fn zip_at<'a, R: Read + io::Seek>(
    archive: &'a mut zip::ZipArchive<R>,
    index: usize,
    password: Option<&str>,
) -> Result<zip::read::ZipFile<'a, R>, Fail> {
    match password {
        Some(password) => Ok(archive.by_index_decrypt(index, password.as_bytes())?),
        None => Ok(archive.by_index(index)?),
    }
}

fn zip_name(file: &zip::read::ZipFile<'_, impl Read>) -> Option<String> {
    let path = file.enclosed_name()?;
    slash(path.to_str()?)
}

// The UTC extended timestamp when there is one. Else the DOS field, which is local time.
fn zip_time(file: &zip::read::ZipFile<'_, impl Read>) -> Option<std::time::SystemTime> {
    let utc = file.extra_data_fields().find_map(|field| match field {
        zip::ExtraField::ExtendedTimestamp(stamp) => stamp.mod_time(),
        _ => None,
    });
    let secs = match utc {
        Some(secs) => i64::from(secs),
        None => {
            let dos = file.last_modified()?;
            let mut tm: libc::tm = unsafe { std::mem::zeroed() };
            tm.tm_year = i32::from(dos.year()) - 1900;
            tm.tm_mon = i32::from(dos.month()) - 1;
            tm.tm_mday = i32::from(dos.day());
            tm.tm_hour = i32::from(dos.hour());
            tm.tm_min = i32::from(dos.minute());
            tm.tm_sec = i32::from(dos.second());
            tm.tm_isdst = -1;
            i64::from(unsafe { libc::mktime(&mut tm) })
        }
    };
    let secs = u64::try_from(secs).ok()?;
    std::time::UNIX_EPOCH.checked_add(std::time::Duration::from_secs(secs))
}

enum TarKind {
    File,
    Dir,
    Skip(&'static str),
}

fn open_tar(path: &Path) -> Result<tar::Archive<Box<dyn Read>>, Fail> {
    let file = File::open(path)?;
    // gzip is only a stream around the same tar, so both share one reader.
    let reader: Box<dyn Read> = if extension(path) == Some("tgz") {
        Box::new(flate2::read::GzDecoder::new(file))
    } else {
        Box::new(file)
    };
    let mut archive = tar::Archive::new(reader);
    archive.set_preserve_permissions(false);
    archive.set_preserve_ownerships(false);
    archive.set_preserve_mtime(false);
    Ok(archive)
}

fn tar_kind(kind: tar::EntryType) -> Option<TarKind> {
    if kind.is_file() || kind.is_contiguous() {
        Some(TarKind::File)
    } else if kind.is_dir() {
        Some(TarKind::Dir)
    } else if kind.is_symlink() {
        Some(TarKind::Skip("symlink"))
    } else if kind.is_hard_link() {
        Some(TarKind::Skip("hard link"))
    } else if kind.is_fifo() {
        Some(TarKind::Skip("fifo"))
    } else if kind.is_character_special() || kind.is_block_special() {
        Some(TarKind::Skip("device"))
    } else if kind.is_gnu_sparse() {
        Some(TarKind::Skip("sparse"))
    } else if kind.is_gnu_longname()
        || kind.is_gnu_longlink()
        || kind.is_pax_local_extensions()
        || kind.is_pax_global_extensions()
    {
        None
    } else {
        Some(TarKind::Skip("special"))
    }
}

enum Seen {
    File { name: String, size: u64 },
    Dir { name: String },
    Skip { name: String, kind: &'static str },
}

fn classify(entry: &tar::Entry<Box<dyn Read>>) -> Result<Option<Seen>, Fail> {
    let Some(kind) = tar_kind(entry.header().entry_type()) else { return Ok(None) };
    let path = entry.path()?;
    // Reported, not dropped in silence: "Done" with files missing invites deleting the archive.
    let Some(name) = path.to_str().and_then(slash) else {
        return Ok(Some(Seen::Skip { name: path.to_string_lossy().into_owned(), kind: "unsafe or non-UTF-8 name" }));
    };
    Ok(Some(match kind {
        TarKind::File => Seen::File { name, size: entry.size() },
        TarKind::Dir => Seen::Dir { name },
        TarKind::Skip(kind) => Seen::Skip { name, kind },
    }))
}

fn list_tar(path: &Path, cancel: &AtomicBool) -> Result<Listed, Fail> {
    let mut archive = open_tar(path)?;
    let mut listed = Listed { members: Vec::new(), needs_password: false };
    for entry in archive.entries()? {
        if cancel.load(Ordering::Relaxed) {
            return Err(Fail::Cancelled);
        }
        match classify(&entry?)? {
            Some(Seen::File { name, size }) => listed.members.push(Member { name, size, dir: false }),
            Some(Seen::Dir { name }) => listed.members.push(Member { name, size: 0, dir: true }),
            _ => {}
        }
    }
    Ok(listed)
}

// Headers once, then the bytes. Dropping an unread entry drains its body so the next header stays aligned.
fn tar_span(path: &Path, names: Option<&HashSet<String>>, cancel: &AtomicBool) -> Result<Option<(u64, u64)>, Fail> {
    let mut archive = open_tar(path)?;
    let mut total = 0u64;
    let mut files = 0u64;
    for entry in archive.entries()? {
        if cancel.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let Some(Seen::File { name, size }) = classify(&entry?)? else { continue };
        if names.is_some_and(|set| !set.contains(&name)) {
            continue;
        }
        total = total.saturating_add(size);
        files += 1;
    }
    Ok(Some((total, files)))
}

fn extract_tar(
    path: &Path,
    dest: &Path,
    names: Option<&HashSet<String>>,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&Progress),
    conflict: &mut dyn FnMut(&Path, &Path) -> Choice,
) -> Result<Report, Fail> {
    let Some((total, file_total)) = tar_span(path, names, cancel)? else {
        return Ok(Report { cancelled: true, files: 0 });
    };
    ensure_room(dest, total)?;
    let mut archive = open_tar(path)?;
    let mut file_index = 0u64;
    let mut written = 0u64;
    let mut files = 0u64;
    let mut skipped = Vec::new();
    let mut policy = Policy::Ask;
    for entry in archive.entries()? {
        if cancel.load(Ordering::Relaxed) {
            return Ok(Report { cancelled: true, files });
        }
        let mut entry = entry?;
        let Some(seen) = classify(&entry)? else { continue };
        let (name, dir, size) = match seen {
            Seen::Skip { name, kind } => {
                if names.is_none_or(|set| set.contains(&name)) {
                    skipped.push(format!("{name} ({kind})"));
                }
                continue;
            }
            Seen::Dir { name } => (name, true, 0),
            Seen::File { name, size } => (name, false, size),
        };
        if names.is_some_and(|set| !set.contains(&name)) {
            continue;
        }
        let rel = PathBuf::from(&name);
        let target = located(dest, &rel)?;
        if dir {
            ensure_dir(&target)?;
            continue;
        }
        let output = crate::ops::Target::new(&target)?;
        match keep(&target, &rel, &mut policy, conflict)? {
            Keep::Skip => continue,
            Keep::Cancel => return Ok(Report { cancelled: true, files }),
            Keep::Write => {}
        }
        let mode = if entry.header().mode().ok().is_some_and(|mode| mode & 0o111 != 0) { 0o755 } else { 0o644 };
        let time = tar_mtime(entry.header());
        file_index += 1;
        let note = format!("{}\n{}", volume_label(path), file_line(file_index, file_total, &name));
        let mut step = |update: &Progress| {
            let mut update = update.clone();
            update.note = note.clone();
            progress(&update);
        };
        match write_reader(&mut entry, &target, &output, mode, time, size, &mut written, total, &rel, cancel, &mut step) {
            Ok(()) => files += 1,
            Err(Fail::Cancelled) => return Ok(Report { cancelled: true, files }),
            Err(err) => return Err(err),
        }
    }
    skipped_report(files, skipped)
}

fn tar_mtime(header: &tar::Header) -> Option<std::time::SystemTime> {
    let secs = header.mtime().ok()?;
    std::time::UNIX_EPOCH.checked_add(std::time::Duration::from_secs(secs))
}

fn skipped_report(files: u64, skipped: Vec<String>) -> Result<Report, Fail> {
    if skipped.is_empty() {
        return Ok(Report { cancelled: false, files });
    }
    let word = if skipped.len() == 1 { "entry" } else { "entries" };
    let mut text = format!("Skipped {} special {word}, {files} unpacked OK", skipped.len());
    for line in skipped.iter().take(20) {
        text.push_str("\n  ");
        text.push_str(line);
    }
    if skipped.len() > 20 {
        text.push_str(&format!("\n  ... {} more", skipped.len() - 20));
    }
    Err(Fail::Message(text))
}

fn list_rar(path: &Path, password: Option<&str>, cancel: &AtomicBool) -> Result<Listed, Fail> {
    let owned = rar_path(path);
    let opened = open_rar(&owned, password).open_for_listing().map_err(|err| in_volume(err.into(), &volume_label(&owned)))?;
    let mut listed = Listed { members: Vec::new(), needs_password: false };
    for item in opened {
        if cancel.load(Ordering::Relaxed) {
            return Err(Fail::Cancelled);
        }
        let header = item.map_err(|err| in_volume(err.into(), &volume_label(&owned)))?;
        if header.is_encrypted() {
            listed.needs_password = true;
        }
        if header.is_directory() {
            push_rar(&mut listed, &header, true);
            continue;
        }
        if rar_symlink(header.file_attr) {
            continue;
        }
        push_rar(&mut listed, &header, false);
    }
    Ok(listed)
}

fn push_rar(listed: &mut Listed, header: &unrar_ng::FileHeader, dir: bool) {
    let Some(name) = header.filename.to_str() else { return };
    // RAR from Windows stores backslash separators.
    let Some(name) = slash(&name.replace('\\', "/")) else { return };
    listed.members.push(Member { name, size: header.unpacked_size, dir });
}

fn volume_label(path: &Path) -> String {
    path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| "archive".into())
}

fn in_volume(fail: Fail, volume: &str) -> Fail {
    match fail {
        Fail::Message(text) => Fail::Message(format!("{text} in {volume}")),
        other => other,
    }
}

fn file_line(index: u64, total_files: u64, name: &str) -> String {
    if total_files > 1 {
        format!("File {index} of {total_files}   {name}")
    } else {
        name.to_string()
    }
}

fn finish(files: u64, damaged: Vec<String>) -> Result<Report, Fail> {
    if damaged.is_empty() {
        return Ok(Report { cancelled: false, files });
    }
    let mut text = format!("Archive is damaged: {} failed, {files} unpacked OK", damaged.len());
    for line in damaged.iter().take(20) {
        text.push_str("\n  ");
        text.push_str(line);
    }
    if damaged.len() > 20 {
        text.push_str(&format!("\n  ... {} more", damaged.len() - 20));
    }
    Err(Fail::Message(text))
}

// Shared through the unrar callback's user data, so every field uses interior mutability.
struct RarJob<'a> {
    cancel: &'a AtomicBool,
    progress: RefCell<&'a mut dyn FnMut(&Progress)>,
    total: u64,
    base: Cell<u64>,
    limit: Cell<u64>,
    seen: Cell<u64>,
    sent: Cell<u64>,
    too_big: Cell<bool>,
    volume: RefCell<String>,
    missing: RefCell<Option<String>>,
    line: RefCell<String>,
}

impl RarJob<'_> {
    fn start(&self, base: u64, limit: u64, line: String) {
        self.base.set(base);
        self.limit.set(limit);
        self.seen.set(0);
        self.sent.set(0);
        *self.line.borrow_mut() = line;
    }

    fn report(&self, done: u64, current: PathBuf) {
        let note = format!("{}\n{}", self.volume.borrow(), self.line.borrow());
        (self.progress.borrow_mut())(&Progress { done, total: self.total, current, note });
    }

    fn change_volume(&self, name: String) -> c_int {
        *self.volume.borrow_mut() = name;
        self.report(self.base.get().saturating_add(self.seen.get()), PathBuf::new());
        if self.cancel.load(Ordering::Relaxed) { -1 } else { 0 }
    }

    fn data(&self, count: u64) -> c_int {
        if self.cancel.load(Ordering::Relaxed) {
            return -1;
        }
        let seen = self.seen.get().saturating_add(count);
        self.seen.set(seen);
        if seen > self.limit.get() {
            self.too_big.set(true);
            return -1;
        }
        let done = self.base.get().saturating_add(seen);
        if self.sent.get() == 0 || seen - self.sent.get() >= 256 * 1024 {
            self.sent.set(seen);
            self.report(done, PathBuf::new());
        }
        if self.cancel.load(Ordering::Relaxed) { -1 } else { 0 }
    }
}

extern "C" fn on_rar_event(
    msg: unrar_ng_sys::UINT,
    user: unrar_ng_sys::LPARAM,
    p1: unrar_ng_sys::LPARAM,
    p2: unrar_ng_sys::LPARAM,
) -> c_int {
    if user == 0 {
        return -1;
    }
    let job = unsafe { &*(user as *const RarJob<'_>) };
    match msg {
        unrar_ng_sys::UCM_PROCESSDATA => job.data(p2.max(0) as u64),
        unrar_ng_sys::UCM_CHANGEVOLUMEW => {
            let name = volume_label(Path::new(&unsafe { wide_ptr(p1 as *const libc::wchar_t) }));
            if p2 == unrar_ng_sys::RAR_VOL_ASK {
                *job.missing.borrow_mut() = Some(name);
                -1
            } else {
                job.change_volume(name)
            }
        }
        // The password, if any, is set before reading headers.
        unrar_ng_sys::UCM_NEEDPASSWORD | unrar_ng_sys::UCM_NEEDPASSWORDW => -1,
        _ => 0,
    }
}

struct RarHandle(*const unrar_ng_sys::Handle);

impl Drop for RarHandle {
    fn drop(&mut self) {
        unsafe { unrar_ng_sys::RARCloseArchive(self.0) };
    }
}

fn rar_fail(code: c_int, when: unrar_ng::error::When) -> Fail {
    unrar_ng::error::UnrarError::from(unrar_ng::error::Code::from(code), when).into()
}

fn c_path(path: &Path) -> Result<CString, Fail> {
    CString::new(path.as_os_str().as_bytes()).map_err(|_| Fail::Message(format!("bad path {}", path.display())))
}

fn open_rar_extract(path: &Path, password: Option<&str>) -> Result<RarHandle, Fail> {
    let name = c_path(path)?;
    let mut data = unrar_ng_sys::OpenArchiveDataEx::new(name.as_ptr(), unrar_ng_sys::RAR_OM_EXTRACT);
    let raw = unsafe { unrar_ng_sys::RAROpenArchiveEx(&raw mut data) };
    let result = data.open_result as c_int;
    if raw.is_null() {
        return Err(rar_fail(result, unrar_ng::error::When::Open));
    }
    let handle = RarHandle(raw);
    if result != unrar_ng_sys::ERAR_SUCCESS {
        return Err(rar_fail(result, unrar_ng::error::When::Open));
    }
    if let Some(password) = password {
        let password = CString::new(password).map_err(|_| Fail::BadPassword)?;
        unsafe { unrar_ng_sys::RARSetPassword(handle.0, password.as_ptr()) };
    }
    Ok(handle)
}

fn wide_text(chars: &[libc::wchar_t]) -> String {
    chars.iter().take_while(|&&c| c != 0).map(|&c| char::from_u32(c as u32).unwrap_or('?')).collect()
}

// unrar passes volume names as NUL-terminated wide strings of at most 2048 chars.
unsafe fn wide_ptr(ptr: *const libc::wchar_t) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let len = (0..2048).take_while(|&i| unsafe { *ptr.add(i) } != 0).count();
    wide_text(unsafe { std::slice::from_raw_parts(ptr, len) })
}

fn rar_header_name(header: &unrar_ng_sys::HeaderDataEx) -> Option<String> {
    let wide = header.filename_w;
    let name: Option<String> = wide.iter().take_while(|&&c| c != 0).map(|&c| char::from_u32(c as u32)).collect();
    // RAR from Windows stores backslash separators.
    slash(&name?.replace('\\', "/"))
}

fn extract_rar(
    path: &Path,
    dest: &Path,
    names: Option<&HashSet<String>>,
    password: Option<&str>,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&Progress),
    conflict: &mut dyn FnMut(&Path, &Path) -> Choice,
) -> Result<Report, Fail> {
    let owned = rar_path(path);
    let listed = list_rar(&owned, password, cancel)?;
    if listed.needs_password && password.is_none() {
        return Err(Fail::NeedPassword);
    }
    let chosen = |member: &&Member| !member.dir && names.is_none_or(|set| set.contains(&member.name));
    let total = listed.members.iter().filter(chosen).map(|m| m.size).fold(0u64, u64::saturating_add);
    ensure_room(dest, total)?;
    let file_total = listed.members.iter().filter(chosen).count() as u64;
    let mut file_index = 0u64;
    let job = RarJob {
        cancel,
        progress: RefCell::new(progress),
        total,
        base: Cell::new(0),
        limit: Cell::new(0),
        seen: Cell::new(0),
        sent: Cell::new(0),
        too_big: Cell::new(false),
        volume: RefCell::new(volume_label(&owned)),
        missing: RefCell::new(None),
        line: RefCell::new(String::new()),
    };
    // Declared after `job` so the archive closes before the callback context goes away.
    let handle = open_rar_extract(&owned, password)?;
    unsafe { unrar_ng_sys::RARSetCallback(handle.0, Some(on_rar_event), &raw const job as unrar_ng_sys::LPARAM) };
    let fail = |code: c_int, when: unrar_ng::error::When| -> Fail {
        if let Some(volume) = job.missing.borrow_mut().take() {
            return Fail::Message(format!("Missing volume {volume}\nPut all parts of the archive in the same folder."));
        }
        in_volume(rar_fail(code, when), &job.volume.borrow())
    };
    let skip = |handle: &RarHandle| -> Result<(), Fail> {
        let code = unsafe { unrar_ng_sys::RARProcessFile(handle.0, unrar_ng_sys::RAR_SKIP, ptr::null(), ptr::null()) };
        if code == unrar_ng_sys::ERAR_SUCCESS { Ok(()) } else { Err(fail(code, unrar_ng::error::When::Process)) }
    };
    let mut header = Box::new(unrar_ng_sys::HeaderDataEx::default());
    let mut written = 0u64;
    let mut files = 0u64;
    let mut damaged = Vec::new();
    let mut policy = Policy::Ask;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Ok(Report { cancelled: true, files });
        }
        match unsafe { unrar_ng_sys::RARReadHeaderEx(handle.0, &raw mut *header) } {
            unrar_ng_sys::ERAR_SUCCESS => {}
            unrar_ng_sys::ERAR_END_ARCHIVE => break,
            _ if cancel.load(Ordering::Relaxed) => return Ok(Report { cancelled: true, files }),
            unrar_ng_sys::ERAR_BAD_DATA if job.missing.borrow().is_none() => {
                damaged.push(format!("file header  (damaged in {})", job.volume.borrow()));
                break;
            }
            code => return Err(fail(code, unrar_ng::error::When::Read)),
        }
        let arc_name = header.archive_name_w;
        *job.volume.borrow_mut() = volume_label(Path::new(&wide_text(&arc_name)));
        let flags = header.flags;
        let dir = flags & unrar_ng_sys::RHDF_DIRECTORY != 0;
        let size = ((header.unp_size_high as u64) << 32) | header.unp_size as u64;
        let name = rar_header_name(&header);
        let wanted = name.as_ref().is_some_and(|name| names.is_none_or(|set| set.contains(name)));
        if !wanted || rar_symlink(header.file_attr) {
            skip(&handle)?;
            continue;
        }
        let name = name.unwrap();
        let rel = PathBuf::from(&name);
        let target = located(dest, &rel)?;
        if dir {
            ensure_dir(&target)?;
            skip(&handle)?;
            continue;
        }
        let output = crate::ops::Target::new(&target)?;
        match keep(&target, &rel, &mut policy, conflict)? {
            Keep::Skip => {
                skip(&handle)?;
                continue;
            }
            Keep::Cancel => return Ok(Report { cancelled: true, files }),
            Keep::Write => {}
        }
        if let Some(parent) = target.parent() {
            ensure_dir(parent)?;
        }
        file_index += 1;
        job.start(written, size, file_line(file_index, file_total, &name));
        job.report(written, rel.clone());
        // As in write_reader: the old file stays until the new one is complete.
        let part = crate::ops::temporary_file(&target, 0o600)?.into_temp_path();
        fs::remove_file(&part)?;
        let dest_name = c_path(&part)?;
        let code = unsafe { unrar_ng_sys::RARProcessFile(handle.0, unrar_ng_sys::RAR_EXTRACT, ptr::null(), dest_name.as_ptr()) };
        if code != unrar_ng_sys::ERAR_SUCCESS {
            let _ = fs::remove_file(&part);
            if cancel.load(Ordering::Relaxed) {
                return Ok(Report { cancelled: true, files });
            }
            if job.too_big.get() {
                return Err(oversized(&rel));
            }
            // RAR4 reports a wrong password as a CRC error.
            if code == unrar_ng_sys::ERAR_BAD_DATA && password.is_some() && flags & unrar_ng_sys::RHDF_ENCRYPTED != 0 {
                return Err(Fail::BadPassword);
            }
            if code == unrar_ng_sys::ERAR_BAD_DATA && job.missing.borrow().is_none() {
                damaged.push(format!("{name}  (CRC error in {})", job.volume.borrow()));
                continue;
            }
            return Err(fail(code, unrar_ng::error::When::Process));
        }
        let placed = (|| {
            let meta = fs::symlink_metadata(&part)?;
            if meta.file_type().is_symlink() {
                return Err(Fail::Message(format!("refusing symlink {}", rel.display())));
            }
            if meta.len() > size {
                return Err(oversized(&rel));
            }
            // unrar restores the archived mode. Keep only its exec bits, as for zip.
            let mode = if meta.permissions().mode() & 0o111 != 0 { 0o755 } else { 0o644 };
            fs::set_permissions(&part, fs::Permissions::from_mode(mode))?;
            File::open(&part)?.sync_all()?;
            output.commit(&part)?;
            Ok(meta.len())
        })();
        let len = match placed {
            Ok(len) => len,
            Err(err) => {
                let _ = fs::remove_file(&part);
                return Err(err);
            }
        };
        written += len;
        files += 1;
        job.report(written, rel);
    }
    finish(files, damaged)
}

fn open_rar<'a>(path: &'a Path, password: Option<&'a str>) -> unrar_ng::Archive<'a> {
    match password {
        Some(password) => unrar_ng::Archive::with_password(path, password),
        None => unrar_ng::Archive::new(path),
    }
}

fn rar_path(path: &Path) -> PathBuf {
    let first = unrar_ng::Archive::new(path).first_part();
    if first.as_path() != path && first.is_file() { first } else { path.to_path_buf() }
}

fn rar_symlink(attr: u32) -> bool {
    (attr >> 16) & 0o170000 == 0o120000
}

fn slash(name: &str) -> Option<String> {
    let rel = safe_rel(name)?;
    let mut out = String::new();
    for part in rel.components() {
        let Component::Normal(part) = part else { return None };
        let part = part.to_str()?;
        if !out.is_empty() {
            out.push('/');
        }
        out.push_str(part);
    }
    (!out.is_empty()).then_some(out)
}

fn safe_rel(name: &str) -> Option<PathBuf> {
    if name.is_empty() || name.contains('\0') {
        return None;
    }
    let path = Path::new(name);
    if path.is_absolute() {
        return None;
    }
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::Normal(part) => out.push(part),
            Component::CurDir => {}
            _ => return None,
        }
    }
    (!out.as_os_str().is_empty()).then_some(out)
}

fn located(root: &Path, rel: &Path) -> Result<PathBuf, Fail> {
    if fs::symlink_metadata(root).is_ok_and(|meta| meta.file_type().is_symlink()) {
        return Err(Fail::Message("destination is a symlink".into()));
    }
    let mut cur = root.to_path_buf();
    let mut parts: Vec<_> = rel.components().collect();
    let Some(last) = parts.pop() else {
        return Err(Fail::Message("empty archive name".into()));
    };
    for part in parts {
        let Component::Normal(name) = part else {
            return Err(Fail::Message("unsafe archive name".into()));
        };
        cur.push(name);
        match fs::symlink_metadata(&cur) {
            Ok(meta) if meta.file_type().is_symlink() => return Err(Fail::Message("symlink in destination".into())),
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => return Err(Fail::Message(format!("{} is not a folder", cur.display()))),
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                fs::create_dir(&cur)?;
                fs::set_permissions(&cur, fs::Permissions::from_mode(0o755))?;
            }
            Err(err) => return Err(err.into()),
        }
    }
    let Component::Normal(name) = last else {
        return Err(Fail::Message("unsafe archive name".into()));
    };
    cur.push(name);
    Ok(cur)
}

fn ensure_dir(path: &Path) -> Result<(), Fail> {
    if fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink()) {
        return Err(Fail::Message("symlink in destination".into()));
    }
    if path.is_dir() {
        return Ok(());
    }
    fs::create_dir_all(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
    Ok(())
}

#[derive(Clone, Copy)]
enum Policy {
    Ask,
    Overwrite,
    Skip,
}

enum Keep {
    Write,
    Skip,
    Cancel,
}

fn keep(
    dest: &Path,
    src: &Path,
    policy: &mut Policy,
    conflict: &mut dyn FnMut(&Path, &Path) -> Choice,
) -> Result<Keep, Fail> {
    let Ok(meta) = fs::symlink_metadata(dest) else {
        return Ok(Keep::Write);
    };
    if meta.is_dir() {
        return Err(Fail::Message(format!("cannot replace folder {} with a file", dest.display())));
    }
    let choice = match *policy {
        Policy::Ask => conflict(src, dest),
        Policy::Overwrite => Choice::Overwrite,
        Policy::Skip => Choice::Skip,
    };
    match choice {
        Choice::Cancel => Ok(Keep::Cancel),
        Choice::Skip => Ok(Keep::Skip),
        Choice::SkipAll => {
            *policy = Policy::Skip;
            Ok(Keep::Skip)
        }
        Choice::OverwriteAll => {
            *policy = Policy::Overwrite;
            Ok(Keep::Write)
        }
        Choice::Overwrite => Ok(Keep::Write),
    }
}

fn oversized(rel: &Path) -> Fail {
    Fail::Message(format!("{} unpacks larger than the archive declares", rel.display()))
}

// Free bytes for unprivileged users on the filesystem holding `path` (or its nearest existing parent).
fn free_bytes(path: &Path) -> Option<u64> {
    path.ancestors().find_map(|dir| {
        let dir = if dir.as_os_str().is_empty() { Path::new(".") } else { dir };
        let c = CString::new(dir.as_os_str().as_bytes()).ok()?;
        let mut st = std::mem::MaybeUninit::<libc::statvfs>::uninit();
        if unsafe { libc::statvfs(c.as_ptr(), st.as_mut_ptr()) } != 0 {
            return None;
        }
        let st = unsafe { st.assume_init() };
        Some((st.f_bavail as u64).saturating_mul(st.f_frsize as u64))
    })
}

fn ensure_room(dest: &Path, need: u64) -> Result<(), Fail> {
    match free_bytes(dest) {
        Some(free) if free < need => Err(Fail::Message(format!(
            "Not enough space in {}: needs {}, {} free",
            dest.display(),
            crate::listing::format_size(need),
            crate::listing::format_size(free)
        ))),
        _ => Ok(()),
    }
}

// Written beside the target and renamed over it last, so a failed or cancelled member keeps the file it replaces.
fn write_reader(
    input: &mut impl Read,
    dest: &Path,
    target: &crate::ops::Target,
    mode: u32,
    time: Option<std::time::SystemTime>,
    declared: u64,
    written: &mut u64,
    total: u64,
    current: &Path,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&Progress),
) -> Result<(), Fail> {
    let mut temp = crate::ops::temporary_file(dest, mode)?;
    let result = (|| {
        let output = temp.as_file_mut();
        // Sized to the member so small files don't each zero a 1 MiB buffer.
        let mut buf = vec![0u8; declared.saturating_add(1).min(1024 * 1024) as usize];
        let mut got = 0u64;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(Fail::Cancelled);
            }
            // Decoders hand out a few KiB per read; fill the buffer so writes and progress updates stay large.
            let mut n = 0;
            while n < buf.len() {
                let count = input.read(&mut buf[n..]).map_err(|err| match err.kind() {
                    io::ErrorKind::InvalidData => Fail::Damaged(err.to_string()),
                    _ => err.into(),
                })?;
                if count == 0 {
                    break;
                }
                n += count;
            }
            if n == 0 {
                break;
            }
            got += n as u64;
            if got > declared {
                return Err(oversized(current));
            }
            output.write_all(&buf[..n])?;
            *written += n as u64;
            progress(&Progress { done: *written, total, current: current.to_path_buf(), note: String::new() });
        }
        if let Some(time) = time {
            let _ = output.set_modified(time);
        }
        output.sync_all()?;
        target.commit(temp.path())?;
        Ok(())
    })();
    result
}

const MEMBER_CAP: u64 = 8 * 1024 * 1024;

pub fn test(
    path: &Path,
    password: Option<&str>,
    seven_zip: Option<&Path>,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&Progress),
) -> Result<Report, Fail> {
    progress(&Progress { done: 0, total: 0, current: path.to_path_buf(), note: "Testing archive".into() });
    match extension(path) {
        Some("zip") => test_zip(path, password, cancel, progress),
        Some("rar") => test_rar(path, password, cancel, progress),
        Some("tar" | "tgz") => test_tar(path, cancel, progress),
        _ if is_testable(path) => {
            let Some(bin) = seven_zip else {
                return Err(Fail::Message(crate::pack::SEVEN_ZIP_HINT.into()));
            };
            test_7z(path, bin, password, cancel, progress)
        }
        _ => Err(Fail::Message("Not an archive".into())),
    }
}

pub fn archive_hit(
    path: &Path,
    name_needle: &str,
    text_needle: &str,
    case_sensitive: bool,
    cancel: &dyn Fn() -> bool,
) -> Result<bool, Fail> {
    if name_needle.is_empty() && text_needle.is_empty() {
        return Ok(false);
    }
    match extension(path) {
        Some("zip") => hit_zip(path, name_needle, text_needle, case_sensitive, cancel),
        Some("rar") => hit_rar(path, name_needle, text_needle, case_sensitive, cancel),
        Some("tar" | "tgz") => hit_tar(path, name_needle, text_needle, case_sensitive, cancel),
        _ => Ok(false),
    }
}

fn test_zip(path: &Path, password: Option<&str>, cancel: &AtomicBool, progress: &mut dyn FnMut(&Progress)) -> Result<Report, Fail> {
    let mut archive = zip::ZipArchive::new(File::open(path)?)?;
    let mut total = 0u64;
    for index in 0..archive.len() {
        let Ok(file) = archive.by_index_raw(index) else { continue };
        if !file.is_dir() && !file.is_symlink() {
            total = total.saturating_add(file.size());
        }
    }
    let mut done = 0u64;
    let mut files = 0u64;
    let mut damaged = Vec::new();
    for index in 0..archive.len() {
        if cancel.load(Ordering::Relaxed) {
            return Ok(Report { cancelled: true, files });
        }
        let name = archive.by_index_raw(index).ok().and_then(|file| zip_name(&file)).unwrap_or_else(|| format!("#{index}"));
        match zip_at(&mut archive, index, password) {
            Ok(mut file) => {
                if file.is_dir() || file.is_symlink() {
                    continue;
                }
                let size = file.size();
                let base = done;
                let current = PathBuf::from(&name);
                let mut sent = done;
                report_test(done, &mut sent, total, &current, progress, true);
                let mut buf = vec![0u8; 64 * 1024];
                loop {
                    if cancel.load(Ordering::Relaxed) {
                        return Ok(Report { cancelled: true, files });
                    }
                    match file.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            done = done.saturating_add(n as u64);
                            report_test(done, &mut sent, total, &current, progress, false);
                        }
                        Err(err) => {
                            let fail = Fail::from(err);
                            if matches!(fail, Fail::NeedPassword | Fail::BadPassword) {
                                return Err(fail);
                            }
                            damaged.push(name.clone());
                            break;
                        }
                    }
                }
                done = base.saturating_add(size).max(done);
                report_test(done, &mut sent, total, &current, progress, true);
                files += 1;
            }
            Err(err @ (Fail::NeedPassword | Fail::BadPassword)) => return Err(err),
            Err(err) => damaged.push(format!("{name} ({err})")),
        }
    }
    finish(files, damaged)
}

fn test_tar(path: &Path, cancel: &AtomicBool, progress: &mut dyn FnMut(&Progress)) -> Result<Report, Fail> {
    let total = match tar_span(path, None, cancel) {
        Ok(None) => return Ok(Report { cancelled: true, files: 0 }),
        Ok(Some((total, _))) => total,
        Err(_) => 0,
    };
    let mut archive = open_tar(path)?;
    let mut done = 0u64;
    let mut files = 0u64;
    let mut damaged = Vec::new();
    for entry in archive.entries()? {
        if cancel.load(Ordering::Relaxed) {
            return Ok(Report { cancelled: true, files });
        }
        let mut entry = match entry {
            Ok(entry) => entry,
            Err(err) => {
                damaged.push(err.to_string());
                break;
            }
        };
        let seen = classify(&entry)?;
        let (name, size) = match seen {
            Some(Seen::File { name, size }) => (name, size),
            Some(Seen::Dir { name } | Seen::Skip { name, .. }) => (name, 0),
            None => continue,
        };
        let current = PathBuf::from(&name);
        let base = done;
        let mut sent = done;
        report_test(done, &mut sent, total, &current, progress, true);
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Ok(Report { cancelled: true, files });
            }
            match entry.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    done = done.saturating_add(n as u64);
                    report_test(done, &mut sent, total, &current, progress, false);
                }
                Err(err) => {
                    damaged.push(format!("{name} ({err})"));
                    break;
                }
            }
        }
        done = base.saturating_add(size).max(done);
        report_test(done, &mut sent, total, &current, progress, true);
        files += 1;
    }
    finish(files, damaged)
}

// Byte steps stay large enough that the progress channel does not fill with one message per read.
fn report_test(done: u64, sent: &mut u64, total: u64, current: &Path, progress: &mut dyn FnMut(&Progress), force: bool) {
    if !force && done.saturating_sub(*sent) < 256 * 1024 {
        return;
    }
    *sent = done;
    progress(&Progress { done, total, current: current.to_path_buf(), note: current.display().to_string() });
}

fn test_rar(path: &Path, password: Option<&str>, cancel: &AtomicBool, progress: &mut dyn FnMut(&Progress)) -> Result<Report, Fail> {
    let owned = rar_path(path);
    let listed = list_rar(&owned, password, cancel)?;
    if listed.needs_password && password.is_none() {
        return Err(Fail::NeedPassword);
    }
    let total = listed.members.iter().filter(|member| !member.dir).map(|member| member.size).fold(0u64, u64::saturating_add);
    let job = RarTest {
        cancel,
        progress: RefCell::new(progress),
        total,
        base: Cell::new(0),
        seen: Cell::new(0),
        sent: Cell::new(0),
        name: RefCell::new(PathBuf::new()),
    };
    // Declared after `job` so the archive closes before the callback context goes away.
    let handle = open_rar_extract(&owned, password)?;
    unsafe { unrar_ng_sys::RARSetCallback(handle.0, Some(on_test_event), &raw const job as unrar_ng_sys::LPARAM) };
    let mut header = Box::new(unrar_ng_sys::HeaderDataEx::default());
    let mut files = 0u64;
    let mut damaged = Vec::new();
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Ok(Report { cancelled: true, files });
        }
        match unsafe { unrar_ng_sys::RARReadHeaderEx(handle.0, &raw mut *header) } {
            unrar_ng_sys::ERAR_SUCCESS => {}
            unrar_ng_sys::ERAR_END_ARCHIVE => break,
            code => return Err(rar_fail(code, unrar_ng::error::When::Read)),
        }
        let dir = header.flags & unrar_ng_sys::RHDF_DIRECTORY != 0;
        let size = ((header.unp_size_high as u64) << 32) | header.unp_size as u64;
        let name = rar_header_name(&header).unwrap_or_else(|| "?".into());
        let op = if dir || rar_symlink(header.file_attr) { unrar_ng_sys::RAR_SKIP } else { unrar_ng_sys::RAR_TEST };
        if op == unrar_ng_sys::RAR_TEST {
            *job.name.borrow_mut() = PathBuf::from(&name);
            job.seen.set(0);
            job.sent.set(0);
            job.report();
        }
        let code = unsafe { unrar_ng_sys::RARProcessFile(handle.0, op, ptr::null(), ptr::null()) };
        if op == unrar_ng_sys::RAR_SKIP {
            continue;
        }
        if code == unrar_ng_sys::ERAR_SUCCESS {
            files += 1;
            let end = job.base.get().saturating_add(size).max(job.base.get().saturating_add(job.seen.get()));
            job.base.set(end);
            job.seen.set(0);
            job.report();
        } else if cancel.load(Ordering::Relaxed) {
            return Ok(Report { cancelled: true, files });
        } else if code == unrar_ng_sys::ERAR_BAD_DATA && header.flags & unrar_ng_sys::RHDF_ENCRYPTED != 0 && password.is_some() {
            return Err(Fail::BadPassword);
        } else {
            damaged.push(name);
        }
    }
    finish(files, damaged)
}

struct RarTest<'a> {
    cancel: &'a AtomicBool,
    progress: RefCell<&'a mut dyn FnMut(&Progress)>,
    total: u64,
    base: Cell<u64>,
    seen: Cell<u64>,
    sent: Cell<u64>,
    name: RefCell<PathBuf>,
}

impl RarTest<'_> {
    fn report(&self) {
        let done = self.base.get().saturating_add(self.seen.get());
        let current = self.name.borrow().clone();
        let note = current.display().to_string();
        (self.progress.borrow_mut())(&Progress { done, total: self.total, current, note });
    }

    fn data(&self, count: u64) -> c_int {
        if self.cancel.load(Ordering::Relaxed) {
            return -1;
        }
        let seen = self.seen.get().saturating_add(count);
        self.seen.set(seen);
        if self.sent.get() == 0 || seen.saturating_sub(self.sent.get()) >= 256 * 1024 {
            self.sent.set(seen);
            self.report();
        }
        if self.cancel.load(Ordering::Relaxed) { -1 } else { 0 }
    }
}

extern "C" fn on_test_event(
    msg: unrar_ng_sys::UINT,
    user: unrar_ng_sys::LPARAM,
    _p1: unrar_ng_sys::LPARAM,
    p2: unrar_ng_sys::LPARAM,
) -> c_int {
    if user == 0 {
        return 0;
    }
    let job = unsafe { &*(user as *const RarTest) };
    if job.cancel.load(Ordering::Relaxed) {
        return -1;
    }
    if msg == unrar_ng_sys::UCM_PROCESSDATA {
        return job.data(p2.max(0) as u64);
    }
    0
}

fn test_7z(
    path: &Path,
    bin: &Path,
    password: Option<&str>,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&Progress),
) -> Result<Report, Fail> {
    let bytes = fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
    let mut cmd = Command::new(bin);
    cmd.arg("t").arg("-y").arg("-bso1").arg("-bsp1");
    // An empty -p means an empty password when testing. Without a tty 7z asks on stdin instead.
    unsafe {
        use std::os::unix::process::CommandExt;
        cmd.pre_exec(|| if libc::setsid() < 0 { Err(io::Error::last_os_error()) } else { Ok(()) });
    }
    cmd.arg(path).stdin(if password.is_some() { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|err| Fail::Message(err.to_string()))?;
    if let (Some(password), Some(mut input)) = (password, child.stdin.take()) {
        let _ = input.write_all(format!("{password}\n").as_bytes());
    }
    let (pct_tx, pct_rx) = mpsc::channel();
    if let Some(mut pipe) = child.stdout.take() {
        std::thread::spawn(move || {
            let mut buf = [0u8; 256];
            let mut held = Vec::new();
            let mut last = None;
            loop {
                let n = match pipe.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                held.extend_from_slice(&buf[..n]);
                if held.len() > 64 {
                    held.drain(..held.len() - 64);
                }
                if let Some(pct) = trailing_percent(&held) {
                    if last != Some(pct) {
                        last = Some(pct);
                        let _ = pct_tx.send(pct);
                    }
                }
            }
        });
    }
    let (err_tx, err_rx) = mpsc::channel();
    if let Some(pipe) = child.stderr.take() {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let mut pipe = pipe;
            let _ = std::io::Read::read_to_end(&mut pipe, &mut buf);
            let _ = err_tx.send(buf);
        });
    }
    let status = loop {
        if cancel.load(Ordering::Relaxed) {
            stop_7z(&mut child);
            return Err(Fail::Cancelled);
        }
        if bytes > 0 {
            if let Some(pct) = pct_rx.try_iter().last() {
                let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
                progress(&Progress {
                    done: bytes.saturating_mul(pct) / 100,
                    total: bytes,
                    current: path.to_path_buf(),
                    note: name,
                });
            }
        }
        if let Some(status) = child.try_wait()? {
            break status;
        }
        std::thread::sleep(Duration::from_millis(40));
    };
    let err = err_rx.recv_timeout(PIPE_GRACE).unwrap_or_default();
    if status.success() {
        return Ok(Report { cancelled: false, files: 1 });
    }
    let text = String::from_utf8_lossy(&err).to_string();
    let lower = text.to_lowercase();
    if lower.contains("wrong password") {
        return Err(Fail::BadPassword);
    }
    if lower.contains("enter password") || lower.contains("can not open encrypted") {
        return Err(Fail::NeedPassword);
    }
    let tail: String = text.chars().take(400).collect();
    Err(Fail::Message(if tail.trim().is_empty() {
        format!("7z test failed ({})", status.code().unwrap_or(-1))
    } else {
        tail
    }))
}

// 7-Zip redraws one status line, so the newest "45%" sits at the end of the tail.
fn trailing_percent(buf: &[u8]) -> Option<u64> {
    let mut end = buf.len();
    while end > 0 && matches!(buf[end - 1], b' ' | b'\r' | b'\n' | 0x08) {
        end -= 1;
    }
    if end == 0 || buf[end - 1] != b'%' {
        return None;
    }
    let mut start = end - 1;
    while start > 0 && buf[start - 1].is_ascii_digit() {
        start -= 1;
    }
    if start == end - 1 || end - start > 4 {
        return None;
    }
    let pct = std::str::from_utf8(&buf[start..end - 1]).ok()?.parse().ok()?;
    (pct <= 100).then_some(pct)
}

pub fn list_seven(path: &Path, password: Option<&str>, bin: Option<&Path>, cancel: &AtomicBool) -> Result<Listed, Fail> {
    let Some(bin) = bin else {
        return Err(Fail::Message(crate::pack::SEVEN_ZIP_UNPACK.into()));
    };
    let (status, out, err) = run_7z(bin, &[path.as_os_str()], &["l", "-slt", "-y"], password, cancel)?;
    if !status.success() {
        return Err(seven_fail(status, &out, &err));
    }
    Ok(parse_slt(&String::from_utf8_lossy(&out)))
}

pub fn extract_seven(
    path: &Path,
    dest: &Path,
    names: Option<&HashSet<String>>,
    password: Option<&str>,
    bin: Option<&Path>,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&Progress),
    conflict: &mut dyn FnMut(&Path, &Path) -> Choice,
) -> Result<Report, Fail> {
    let Some(bin) = bin else {
        return Err(Fail::Message(crate::pack::SEVEN_ZIP_UNPACK.into()));
    };
    let real = fs::canonicalize(dest).ok();
    let dest = real.as_deref().unwrap_or(dest);
    let listed = list_seven(path, password, Some(bin), cancel)?;
    if listed.needs_password && password.is_none() {
        return Err(Fail::NeedPassword);
    }
    let chosen: Vec<&Member> = listed.members.iter().filter(|member| names.is_none_or(|set| set.contains(&member.name))).collect();
    let total = chosen.iter().filter(|member| !member.dir).map(|member| member.size).fold(0u64, u64::saturating_add);
    let file_total = chosen.iter().filter(|member| !member.dir).count() as u64;
    ensure_room(dest, total)?;
    let mut written = 0u64;
    let mut files = 0u64;
    let mut file_index = 0u64;
    let mut policy = Policy::Ask;
    for member in chosen {
        if cancel.load(Ordering::Relaxed) {
            return Ok(Report { cancelled: true, files });
        }
        let rel = PathBuf::from(&member.name);
        let place = located(dest, &rel)?;
        if member.dir {
            ensure_dir(&place)?;
            continue;
        }
        let output = crate::ops::Target::new(&place)?;
        match keep(&place, &rel, &mut policy, conflict)? {
            Keep::Skip => continue,
            Keep::Cancel => return Ok(Report { cancelled: true, files }),
            Keep::Write => {}
        }
        file_index += 1;
        let note = format!("{}\n{}", volume_label(path), file_line(file_index, file_total, &member.name));
        match write_7z_member(bin, path, &member.name, &place, &output, member.size, &mut written, total, &note, password, cancel, progress) {
            Ok(()) => files += 1,
            Err(Fail::Cancelled) => return Ok(Report { cancelled: true, files }),
            Err(err) => return Err(err),
        }
    }
    Ok(Report { cancelled: false, files })
}

fn write_7z_member(
    bin: &Path,
    archive: &Path,
    name: &str,
    place: &Path,
    output: &crate::ops::Target,
    size: u64,
    written: &mut u64,
    total: u64,
    note: &str,
    password: Option<&str>,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&Progress),
) -> Result<(), Fail> {
    let mut child = spawn_7z(bin, &[std::ffi::OsStr::new("x"), std::ffi::OsStr::new("-so"), std::ffi::OsStr::new("-y"), std::ffi::OsStr::new("-bso0"), std::ffi::OsStr::new("-bsp0"), std::ffi::OsStr::new("--"), archive.as_os_str(), std::ffi::OsStr::new(name)], password)?;
    let mut input = child.stdout.take().ok_or_else(|| Fail::Message("7z produced no output".into()))?;
    let (err_tx, err_rx) = mpsc::channel();
    if let Some(mut pipe) = child.stderr.take() {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf);
            let _ = err_tx.send(buf);
        });
    } else {
        let _ = err_tx.send(Vec::new());
    }
    let mut temp = crate::ops::temporary_file(place, 0o644)?;
    let read = read_until_cancel(&child, cancel, || {
        let file = temp.as_file_mut();
        let mut buf = vec![0u8; 64 * 1024];
        let mut got = 0u64;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(Fail::Cancelled);
            }
            let n = input.read(&mut buf)?;
            if n == 0 {
                break;
            }
            got += n as u64;
            if got > size {
                return Err(oversized(Path::new(name)));
            }
            file.write_all(&buf[..n])?;
            *written += n as u64;
            progress(&Progress { done: *written, total, current: place.to_path_buf(), note: note.into() });
        }
        // Cancel kills 7z, which ends the output early. That is not a whole member.
        if cancel.load(Ordering::Relaxed) {
            return Err(Fail::Cancelled);
        }
        file.sync_all()?;
        Ok(got)
    });
    let got = match read {
        Ok(got) => got,
        Err(err) => {
            stop_7z(&mut child);
            return Err(err);
        }
    };
    let status = child.wait()?;
    let err = err_rx.recv_timeout(PIPE_GRACE).unwrap_or_default();
    if !status.success() {
        return Err(seven_fail(status, &[], &err));
    }
    if got != size {
        return Err(Fail::Message(format!("{name} unpacked {got}, archive says {size}")));
    }
    output.commit(temp.path())?;
    Ok(())
}

fn run_7z(bin: &Path, paths: &[&std::ffi::OsStr], switches: &[&str], password: Option<&str>, cancel: &AtomicBool) -> Result<(std::process::ExitStatus, Vec<u8>, Vec<u8>), Fail> {
    let mut args: Vec<&std::ffi::OsStr> = switches.iter().map(|item| std::ffi::OsStr::new(item)).collect();
    args.extend(paths);
    let mut child = spawn_7z(bin, &args, password)?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let (out_tx, out_rx) = mpsc::channel();
    let (err_tx, err_rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = stdout {
            let _ = pipe.read_to_end(&mut buf);
        }
        let _ = out_tx.send(buf);
    });
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = stderr {
            let _ = pipe.read_to_end(&mut buf);
        }
        let _ = err_tx.send(buf);
    });
    let status = loop {
        if cancel.load(Ordering::Relaxed) {
            stop_7z(&mut child);
            return Err(Fail::Cancelled);
        }
        if let Some(status) = child.try_wait()? {
            break status;
        }
        std::thread::sleep(Duration::from_millis(40));
    };
    let Ok(out) = out_rx.recv_timeout(PIPE_GRACE) else {
        return Err(Fail::Message("7z finished, but another program kept its output open. Try again.".into()));
    };
    let err = err_rx.recv_timeout(PIPE_GRACE).unwrap_or_default();
    Ok((status, out, err))
}

/// After 7z exits, a program it started may still hold its pipes. Its own output has arrived well within this.
pub(crate) const PIPE_GRACE: Duration = Duration::from_secs(2);

// 7z runs in its own session, so its pid names its whole process group. Call before 7z is reaped, while the pid is still ours.
fn stop_7z(child: &mut std::process::Child) {
    unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
    let _ = child.wait();
}

// A read from 7z blocks while 7z is silent, as on a stalled network mount. Cancel then kills 7z, so the read returns.
fn read_until_cancel<T>(child: &std::process::Child, cancel: &AtomicBool, read: impl FnOnce() -> T) -> T {
    let group = -(child.id() as i32);
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            while !done.load(Ordering::Relaxed) {
                if cancel.load(Ordering::Relaxed) {
                    unsafe { libc::kill(group, libc::SIGKILL) };
                    return;
                }
                std::thread::sleep(Duration::from_millis(40));
            }
        });
        let out = read();
        done.store(true, Ordering::Relaxed);
        out
    })
}

fn spawn_7z(bin: &Path, args: &[&std::ffi::OsStr], password: Option<&str>) -> Result<std::process::Child, Fail> {
    if password.is_some_and(|text| text.contains(['\n', '\r', '\0'])) {
        return Err(Fail::Message("Password cannot contain line breaks".into()));
    }
    let mut cmd = Command::new(bin);
    cmd.args(args);
    unsafe {
        use std::os::unix::process::CommandExt;
        cmd.pre_exec(|| if libc::setsid() < 0 { Err(io::Error::last_os_error()) } else { Ok(()) });
    }
    cmd.stdin(if password.is_some() { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|err| Fail::Message(err.to_string()))?;
    if let (Some(password), Some(mut input)) = (password, child.stdin.take()) {
        let _ = writeln!(input, "{password}");
    }
    Ok(child)
}

fn seven_fail(status: std::process::ExitStatus, out: &[u8], err: &[u8]) -> Fail {
    let err_text = String::from_utf8_lossy(err);
    let both = format!("{err_text}\n{}", String::from_utf8_lossy(out)).to_lowercase();
    if both.contains("wrong password") {
        return Fail::BadPassword;
    }
    if both.contains("enter password") || both.contains("cannot open encrypted") || both.contains("can not open encrypted") {
        return Fail::NeedPassword;
    }
    let tail: String = err_text.chars().take(400).collect();
    if tail.trim().is_empty() {
        Fail::Message(format!("7z failed ({})", status.code().unwrap_or(-1)))
    } else {
        Fail::Message(tail)
    }
}

struct SevenRec {
    path: String,
    size: u64,
    folder: bool,
    encrypted: bool,
    symlink: bool,
    typed: bool,
}

fn parse_slt(text: &str) -> Listed {
    let mut members = Vec::new();
    let mut needs_password = false;
    let mut current: Option<SevenRec> = None;
    for line in text.lines() {
        if line.is_empty() {
            take_slt(current.take(), &mut members, &mut needs_password);
            continue;
        }
        let Some((key, value)) = line.split_once(" = ") else { continue };
        match key {
            "Path" => {
                take_slt(current.take(), &mut members, &mut needs_password);
                current = Some(SevenRec { path: value.to_string(), size: 0, folder: false, encrypted: false, symlink: false, typed: false });
            }
            "Size" => {
                if let Some(rec) = &mut current {
                    rec.size = value.parse().unwrap_or(0);
                }
            }
            "Folder" => {
                if let Some(rec) = &mut current {
                    rec.folder = value == "+";
                }
            }
            "Encrypted" => {
                if let Some(rec) = &mut current {
                    rec.encrypted = value == "+";
                }
            }
            "Attributes" => {
                if let Some(rec) = &mut current {
                    // "D drwxr-xr-x": the D marks a folder. The second word is the Unix mode, and lrwxrwxrwx is a link.
                    rec.folder = rec.folder || value.starts_with('D');
                    rec.symlink = value.split_whitespace().nth(1).is_some_and(|mode| mode.starts_with('l'));
                }
            }
            "Type" => {
                if let Some(rec) = &mut current {
                    rec.typed = true;
                }
            }
            _ => {}
        }
    }
    take_slt(current.take(), &mut members, &mut needs_password);
    Listed { members, needs_password }
}

fn take_slt(current: Option<SevenRec>, members: &mut Vec<Member>, needs_password: &mut bool) {
    let Some(rec) = current else { return };
    if rec.typed {
        return;
    }
    if rec.encrypted {
        *needs_password = true;
    }
    if rec.symlink {
        return;
    }
    let Some(name) = slash(&rec.path) else { return };
    members.push(Member { name, size: rec.size, dir: rec.folder });
}

fn hit_zip(path: &Path, name_needle: &str, text_needle: &str, case_sensitive: bool, cancel: &dyn Fn() -> bool) -> Result<bool, Fail> {
    let mut archive = zip::ZipArchive::new(File::open(path)?)?;
    for index in 0..archive.len() {
        if cancel() {
            return Err(Fail::Cancelled);
        }
        let file = archive.by_index_raw(index)?;
        if file.encrypted() {
            return Err(Fail::NeedPassword);
        }
        let name = zip_name(&file).unwrap_or_default();
        let dir = file.is_dir();
        let size = file.size();
        drop(file);
        // Name and text must hit the same member.
        if !name_hit(&name, name_needle, case_sensitive) {
            continue;
        }
        if text_needle.is_empty() {
            return Ok(true);
        }
        if dir || size > MEMBER_CAP {
            continue;
        }
        let mut file = archive.by_index(index)?;
        if file.is_symlink() {
            continue;
        }
        if read_has(&mut file, text_needle, !case_sensitive, cancel)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn hit_tar(path: &Path, name_needle: &str, text_needle: &str, case_sensitive: bool, cancel: &dyn Fn() -> bool) -> Result<bool, Fail> {
    let mut archive = open_tar(path)?;
    for entry in archive.entries()? {
        if cancel() {
            return Err(Fail::Cancelled);
        }
        let mut entry = entry?;
        let Some(seen) = classify(&entry)? else { continue };
        let (name, file, size) = match seen {
            Seen::File { name, size } => (name, true, size),
            Seen::Dir { name } => (name, false, 0),
            Seen::Skip { name, .. } => (name, false, 0),
        };
        if !name_hit(&name, name_needle, case_sensitive) {
            continue;
        }
        if text_needle.is_empty() {
            return Ok(true);
        }
        if file && size <= MEMBER_CAP && read_has(&mut entry, text_needle, !case_sensitive, cancel)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn hit_rar(path: &Path, name_needle: &str, text_needle: &str, case_sensitive: bool, cancel: &dyn Fn() -> bool) -> Result<bool, Fail> {
    let owned = rar_path(path);
    let listed = list_rar(&owned, None, &AtomicBool::new(false))?;
    if listed.needs_password {
        return Err(Fail::NeedPassword);
    }
    if text_needle.is_empty() {
        return Ok(listed.members.iter().any(|member| name_hit(&member.name, name_needle, case_sensitive)));
    }
    let needle = if case_sensitive { text_needle.as_bytes().to_vec() } else { text_needle.to_lowercase().into_bytes() };
    let job = HitScan {
        cancel,
        needle: &needle,
        fold: !case_sensitive,
        found: Cell::new(false),
        skip: Cell::new(false),
        seen: Cell::new(0),
        carry: RefCell::new(Vec::new()),
    };
    let handle = open_rar_extract(&owned, None)?;
    unsafe { unrar_ng_sys::RARSetCallback(handle.0, Some(on_hit_event), &raw const job as unrar_ng_sys::LPARAM) };
    let mut header = Box::new(unrar_ng_sys::HeaderDataEx::default());
    loop {
        if cancel() {
            return Err(Fail::Cancelled);
        }
        match unsafe { unrar_ng_sys::RARReadHeaderEx(handle.0, &raw mut *header) } {
            unrar_ng_sys::ERAR_SUCCESS => {}
            unrar_ng_sys::ERAR_END_ARCHIVE => break,
            code => return Err(rar_fail(code, unrar_ng::error::When::Read)),
        }
        let size = ((header.unp_size_high as u64) << 32) | header.unp_size as u64;
        let dir = header.flags & unrar_ng_sys::RHDF_DIRECTORY != 0;
        let named = name_hit(&rar_header_name(&header).unwrap_or_default(), name_needle, case_sensitive);
        let op = if !named || dir || rar_symlink(header.file_attr) || size > MEMBER_CAP {
            unrar_ng_sys::RAR_SKIP
        } else {
            job.skip.set(false);
            job.seen.set(0);
            job.carry.borrow_mut().clear();
            unrar_ng_sys::RAR_TEST
        };
        let code = unsafe { unrar_ng_sys::RARProcessFile(handle.0, op, ptr::null(), ptr::null()) };
        if job.found.get() {
            return Ok(true);
        }
        if code != unrar_ng_sys::ERAR_SUCCESS && op == unrar_ng_sys::RAR_TEST && !cancel() {
            return Err(rar_fail(code, unrar_ng::error::When::Process));
        }
    }
    Ok(false)
}

struct HitScan<'a> {
    cancel: &'a dyn Fn() -> bool,
    needle: &'a [u8],
    fold: bool,
    found: Cell<bool>,
    skip: Cell<bool>,
    seen: Cell<u64>,
    carry: RefCell<Vec<u8>>,
}

extern "C" fn on_hit_event(
    msg: unrar_ng_sys::UINT,
    user: unrar_ng_sys::LPARAM,
    p1: unrar_ng_sys::LPARAM,
    p2: unrar_ng_sys::LPARAM,
) -> c_int {
    if user == 0 {
        return -1;
    }
    let job = unsafe { &*(user as *const HitScan<'_>) };
    if (job.cancel)() || job.found.get() {
        return -1;
    }
    if msg != unrar_ng_sys::UCM_PROCESSDATA || job.skip.get() || p1 == 0 || p2 <= 0 {
        return 0;
    }
    let bytes = unsafe { std::slice::from_raw_parts(p1 as *const u8, p2 as usize) };
    if job.seen.get() == 0 && bytes.contains(&0) {
        job.skip.set(true);
        return 0;
    }
    let seen = job.seen.get().saturating_add(bytes.len() as u64);
    job.seen.set(seen);
    if seen > MEMBER_CAP {
        job.skip.set(true);
        return 0;
    }
    let mut carry = job.carry.borrow_mut();
    if crate::search::window_has(&carry, bytes, job.needle, job.fold) {
        job.found.set(true);
        return -1;
    }
    carry.extend_from_slice(bytes);
    let cut = carry.len().saturating_sub(crate::search::carry_keep(job.needle, job.fold));
    carry.drain(..cut);
    0
}

fn read_has(read: &mut dyn Read, needle: &str, fold: bool, cancel: &dyn Fn() -> bool) -> Result<bool, Fail> {
    if needle.is_empty() {
        return Ok(false);
    }
    let needle_bytes = if fold { needle.to_lowercase().into_bytes() } else { needle.as_bytes().to_vec() };
    let mut buf = vec![0u8; 64 * 1024];
    let mut carry = Vec::new();
    let mut seen = 0u64;
    let mut first = true;
    loop {
        if cancel() {
            return Err(Fail::Cancelled);
        }
        let n = read.read(&mut buf)?;
        if n == 0 {
            return Ok(false);
        }
        if first && buf[..n].contains(&0) {
            return Ok(false);
        }
        first = false;
        seen = seen.saturating_add(n as u64);
        if seen > MEMBER_CAP {
            return Ok(false);
        }
        if crate::search::window_has(&carry, &buf[..n], &needle_bytes, fold) {
            return Ok(true);
        }
        carry.extend_from_slice(&buf[..n]);
        let cut = carry.len().saturating_sub(crate::search::carry_keep(&needle_bytes, fold));
        carry.drain(..cut);
    }
}

fn name_hit(name: &str, needle: &str, case_sensitive: bool) -> bool {
    if needle.is_empty() {
        return true;
    }
    let (name, needle) = if case_sensitive {
        (name.to_string(), needle.to_string())
    } else {
        (name.to_lowercase(), needle.to_lowercase())
    };
    let file = name.rsplit('/').next().unwrap_or(name.as_str());
    if needle.contains('*') || needle.contains('?') {
        let pattern: Vec<char> = needle.chars().collect();
        crate::listing::wildcard_match(&pattern, &name) || crate::listing::wildcard_match(&pattern, file)
    } else {
        name.contains(&needle)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;

    fn tmp(name: &str) -> PathBuf {
        static N: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "rust-commander-arc-{}-{}-{name}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    // Stands in for 7z. It runs like 7z, in its own session, and ignores its arguments.
    fn fake_7z(dir: &Path, body: &str) -> PathBuf {
        let bin = dir.join("7z");
        fs::write(&bin, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
        bin
    }

    #[test]
    fn cancel_stops_a_7z_that_went_silent() {
        let dir = tmp("seven-silent");
        // Some bytes, then nothing, like 7z reading an archive on a mount that stopped answering.
        let bin = fake_7z(&dir, "printf abc\nexec sleep 30");
        let archive = dir.join("a.7z");
        fs::write(&archive, b"").unwrap();
        let place = dir.join("member");
        for unpack in [false, true] {
            let cancel = AtomicBool::new(false);
            std::thread::scope(|scope| {
                scope.spawn(|| {
                    std::thread::sleep(Duration::from_millis(300));
                    cancel.store(true, Ordering::Relaxed);
                });
                let start = std::time::Instant::now();
                let result = if unpack {
                    let output = crate::ops::Target::new(&place).unwrap();
                    write_7z_member(&bin, &archive, "member", &place, &output, 10, &mut 0, 10, "", None, &cancel, &mut |_| {}).map(|()| ())
                } else {
                    read_seven(&archive, "member", Some(&bin), &cancel).map(|_| ())
                };
                assert!(matches!(result, Err(Fail::Cancelled)), "unpack {unpack}: {result:?}");
                assert!(start.elapsed() < Duration::from_secs(5), "unpack {unpack} took {:?}", start.elapsed());
            });
        }
        assert!(!place.exists());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2, "a partial member was left behind");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_finished_7z_does_not_wait_for_a_child_holding_its_pipes() {
        let dir = tmp("seven-straggler");
        let bin = fake_7z(&dir, "sleep 20 &\nexit 0");
        let archive = dir.join("a.7z");
        fs::write(&archive, b"").unwrap();
        let cancel = AtomicBool::new(false);
        let start = std::time::Instant::now();
        assert!(test_7z(&archive, &bin, None, &cancel, &mut |_| {}).is_ok());
        // The listing never ended, so it is not taken as an empty archive.
        assert!(list_seven(&archive, None, Some(&bin), &cancel).is_err());
        assert!(start.elapsed() < Duration::from_secs(10), "took {:?}", start.elapsed());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn listing_stops_when_cancelled() {
        let dir = tmp("list-cancel");
        let zip = zip_with(&dir, &[("a.txt", "a"), ("b.txt", "b")], None);
        assert_eq!(list_until(&zip, None, &AtomicBool::new(false)).unwrap().members.len(), 2);
        assert!(matches!(list_until(&zip, None, &AtomicBool::new(true)), Err(Fail::Cancelled)));
        let tar = dir.join("sample.tar");
        let mut builder = tar::Builder::new(File::create(&tar).unwrap());
        let mut header = tar::Header::new_gnu();
        header.set_size(1);
        header.set_mode(0o644);
        header.set_cksum();
        builder.append_data(&mut header, "c.txt", &b"c"[..]).unwrap();
        builder.finish().unwrap();
        drop(builder);
        assert_eq!(list_until(&tar, None, &AtomicBool::new(false)).unwrap().members.len(), 1);
        assert!(matches!(list_until(&tar, None, &AtomicBool::new(true)), Err(Fail::Cancelled)));
        let _ = fs::remove_dir_all(&dir);
    }

    fn zip_with(dir: &Path, files: &[(&str, &str)], link: Option<(&str, &str)>) -> PathBuf {
        let path = dir.join("sample.zip");
        let file = File::create(&path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default();
        for (name, body) in files {
            zip.start_file(*name, opts).unwrap();
            zip.write_all(body.as_bytes()).unwrap();
        }
        if let Some((name, target)) = link {
            zip.add_symlink(name, target, opts).unwrap();
        }
        zip.finish().unwrap();
        path
    }

    fn no_conflict(_: &Path, _: &Path) -> Choice {
        Choice::Cancel
    }

    #[test]
    fn unpacks_zip_tree_and_skips_escape_and_symlink() {
        let dir = tmp("zip");
        let archive = zip_with(
            &dir,
            &[("ok.txt", "hello"), ("sub/note.txt", "nested"), ("../evil.txt", "nope"), ("/tmp/rust-commander-abs.txt", "nope")],
            Some(("link", "ok.txt")),
        );
        let dest = dir.join("out");
        fs::create_dir(&dest).unwrap();
        let cancel = AtomicBool::new(false);
        let report = extract(&archive, &dest, None, None, &cancel, &mut |_| {}, &mut no_conflict).unwrap();
        assert!(!report.cancelled);
        assert_eq!(fs::read_to_string(dest.join("ok.txt")).unwrap(), "hello");
        assert_eq!(fs::read_to_string(dest.join("sub/note.txt")).unwrap(), "nested");
        // Unpacking into the folder that already holds the archive is allowed.
        extract(&archive, &dir, None, None, &cancel, &mut |_| {}, &mut no_conflict).unwrap();
        assert_eq!(fs::read_to_string(dir.join("ok.txt")).unwrap(), "hello");
        assert!(archive.is_file());
        assert!(!dir.join("evil.txt").exists());
        assert!(!Path::new("/tmp/rust-commander-abs.txt").exists());
        assert!(!dest.join("link").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn unpacks_rar_fixture() {
        let dir = tmp("rar");
        let archive = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/version.rar");
        let dest = dir.join("out");
        fs::create_dir(&dest).unwrap();
        let cancel = AtomicBool::new(false);
        let mut notes = Vec::new();
        extract(&archive, &dest, None, None, &cancel, &mut |p| notes.push(p.note.clone()), &mut no_conflict).unwrap();
        assert_eq!(fs::read(dest.join("VERSION")).unwrap(), b"unrar-0.4.0");
        // Stored as 2015-08-07.
        let time = fs::metadata(dest.join("VERSION")).unwrap().modified().unwrap();
        assert!(time < std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_500_000_000), "{time:?}");
        assert!(notes.iter().any(|note| note == "version.rar\nVERSION"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn damaged_rar_names_file_and_volume() {
        let dir = tmp("rar-bad");
        let mut bytes = fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/version.rar")).unwrap();
        // Inside the packed data of VERSION, past its header.
        bytes[0x48] ^= 0xff;
        let archive = dir.join("broken.rar");
        fs::write(&archive, bytes).unwrap();
        let dest = dir.join("out");
        fs::create_dir(&dest).unwrap();
        let cancel = AtomicBool::new(false);
        let err = extract(&archive, &dest, None, None, &cancel, &mut |_| {}, &mut no_conflict).unwrap_err().to_string();
        assert!(err.starts_with("Archive is damaged: 1 failed, 0 unpacked OK"), "{err}");
        assert!(err.contains("VERSION  (CRC error in broken.rar)"), "{err}");
        assert!(!dest.join("VERSION").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn damaged_zip_member_is_reported_and_others_kept() {
        let dir = tmp("zip-bad");
        let archive = dir.join("bad.zip");
        let mut zip = zip::ZipWriter::new(File::create(&archive).unwrap());
        let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        for (name, body) in [("a.txt", "first payload"), ("b.txt", "second payload")] {
            zip.start_file(name, opts).unwrap();
            zip.write_all(body.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        let mut bytes = fs::read(&archive).unwrap();
        let at = bytes.windows(13).position(|w| w == b"first payload").unwrap();
        bytes[at] ^= 0x20;
        fs::write(&archive, bytes).unwrap();
        let dest = dir.join("out");
        fs::create_dir(&dest).unwrap();
        let cancel = AtomicBool::new(false);
        let err = extract(&archive, &dest, None, None, &cancel, &mut |_| {}, &mut no_conflict).unwrap_err().to_string();
        assert!(err.starts_with("Archive is damaged: 1 failed, 1 unpacked OK"), "{err}");
        assert!(err.contains("a.txt"), "{err}");
        assert!(!dest.join("a.txt").exists());
        assert_eq!(fs::read_to_string(dest.join("b.txt")).unwrap(), "second payload");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn unpacks_into_symlinked_folder() {
        let dir = tmp("link-dest");
        let zip_path = dir.join("a.zip");
        let mut zip = zip::ZipWriter::new(File::create(&zip_path).unwrap());
        zip.start_file("sub/a.txt", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(b"alpha").unwrap();
        zip.finish().unwrap();
        let real = dir.join("real");
        fs::create_dir(&real).unwrap();
        std::os::unix::fs::symlink(&real, dir.join("link")).unwrap();
        let rar = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/version.rar");
        let cancel = AtomicBool::new(false);
        for archive in [zip_path, rar] {
            extract(&archive, &dir.join("link"), None, None, &cancel, &mut |_| {}, &mut |_, _| Choice::Cancel).unwrap();
        }
        assert_eq!(fs::read_to_string(real.join("sub/a.txt")).unwrap(), "alpha");
        assert!(real.join("VERSION").is_file());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn failed_overwrite_keeps_old_file() {
        let dir = tmp("keep-old");
        let good = dir.join("good.zip");
        let mut zip = zip::ZipWriter::new(File::create(&good).unwrap());
        let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        zip.start_file("a.txt", opts).unwrap();
        zip.write_all(b"first payload").unwrap();
        zip.finish().unwrap();
        let mut bytes = fs::read(&good).unwrap();
        let at = bytes.windows(13).position(|w| w == b"first payload").unwrap();
        bytes[at] ^= 0x20;
        let bad = dir.join("bad.zip");
        fs::write(&bad, bytes).unwrap();
        let mut rar = fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/version.rar")).unwrap();
        rar[0x48] ^= 0xff;
        let bad_rar = dir.join("bad.rar");
        fs::write(&bad_rar, rar).unwrap();
        let dest = dir.join("out");
        fs::create_dir(&dest).unwrap();
        fs::write(dest.join("a.txt"), "old").unwrap();
        fs::write(dest.join("VERSION"), "old").unwrap();
        let cancel = AtomicBool::new(false);
        let overwrite = &mut |_: &Path, _: &Path| Choice::Overwrite;
        assert!(extract(&bad, &dest, None, None, &cancel, &mut |_| {}, overwrite).is_err());
        assert!(extract(&bad_rar, &dest, None, None, &cancel, &mut |_| {}, overwrite).is_err());
        let report = extract(&good, &dest, None, None, &cancel, &mut |_| cancel.store(true, Ordering::Relaxed), overwrite).unwrap();
        assert!(report.cancelled);
        assert_eq!(fs::read_to_string(dest.join("a.txt")).unwrap(), "old");
        assert_eq!(fs::read_to_string(dest.join("VERSION")).unwrap(), "old");
        assert_eq!(fs::read_dir(&dest).unwrap().count(), 2);
        cancel.store(false, Ordering::Relaxed);
        extract(&good, &dest, None, None, &cancel, &mut |_| {}, overwrite).unwrap();
        assert_eq!(fs::read_to_string(dest.join("a.txt")).unwrap(), "first payload");
        assert_eq!(fs::read_dir(&dest).unwrap().count(), 2);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn zip_keeps_unpack_mark() {
        assert_eq!(unpack_mark("Movie.rar"), "");
        assert_eq!(unpack_mark("notes.ZIP"), "Z");
        assert_eq!(unpack_mark("notes.TAR"), "T");
        assert_eq!(unpack_mark("notes.tar.gz"), "T");
        assert_eq!(unpack_mark("notes.TGZ"), "T");
        assert_eq!(unpack_mark("notes.txt"), "");
        assert_eq!(unpack_mark("notes.gz"), "");
        assert!(is_archive(Path::new("notes.tar")));
        assert!(is_archive(Path::new("notes.tar.gz")));
        assert!(is_archive(Path::new("Notes.TAR.GZ")));
        assert!(is_archive(Path::new("notes.tgz")));
        assert!(is_archive(Path::new("notes.gz")));
        assert!(is_archive(Path::new("app.jar")));
        assert!(can_browse(Path::new("notes.7z")));
        assert!(!is_testable(Path::new("notes.gz")));
    }

    #[test]
    fn browse_shows_one_level_and_reads_a_member() {
        let members = vec![
            Member { name: "README.md".into(), size: 5, dir: false },
            Member { name: "src/main.rs".into(), size: 4, dir: false },
            Member { name: "src/lib.rs".into(), size: 3, dir: false },
        ];
        let root = browse_entries(&members, "");
        let names: Vec<_> = root.iter().map(|entry| entry.name.as_ref()).collect();
        assert_eq!(names, ["..", "README.md", "src"]);
        assert!(root.iter().any(|entry| entry.name.as_ref() == "src" && entry.is_dir()));
        let src = browse_entries(&members, "src/");
        assert!(src.iter().any(|entry| entry.name.as_ref() == "main.rs" && !entry.is_dir()));
        assert_eq!(prefix_up("src/lib/"), Some("src/".into()));
        assert_eq!(prefix_up("src/"), Some(String::new()));
        assert_eq!(prefix_up(""), None);
        assert!(is_readme("README.md"));
        assert!(!is_readme("read.txt"));

        let dir = tmp("browse-zip");
        let archive = dir.join("notes.zip");
        let mut zip = zip::ZipWriter::new(File::create(&archive).unwrap());
        zip.start_file("README.md", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(b"hello").unwrap();
        zip.start_file("src/main.rs", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(b"fn").unwrap();
        zip.finish().unwrap();
        let cancel = AtomicBool::new(false);
        let listed = list(&archive, None).unwrap();
        assert_eq!(browse_entries(&listed.members, "").iter().filter(|entry| entry.name.as_ref() != "..").count(), 2);
        let piece = read_member(&archive, "README.md", None, &cancel).unwrap();
        assert_eq!(piece.bytes, b"hello");
        assert!(!piece.truncated);

        let gz = dir.join("README.md.gz");
        let mut enc = flate2::write::GzEncoder::new(File::create(&gz).unwrap(), flate2::Compression::default());
        enc.write_all(b"hello").unwrap();
        enc.finish().unwrap();
        let listed = list(&gz, None).unwrap();
        assert_eq!(listed.members[0].name, "README.md");
        let piece = read_member(&gz, "README.md", None, &cancel).unwrap();
        assert_eq!(piece.bytes, b"hello");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn unpacks_tar_gz() {
        let dir = tmp("tgz");
        let archive = dir.join("sample.tar.gz");
        let enc = flate2::write::GzEncoder::new(File::create(&archive).unwrap(), flate2::Compression::default());
        let mut builder = tar::Builder::new(enc);
        let mut file = tar::Header::new_gnu();
        file.set_size(5);
        file.set_mode(0o644);
        builder.append_data(&mut file, "ok.txt", &b"hello"[..]).unwrap();
        builder.into_inner().unwrap().finish().unwrap();

        let dest = dir.join("out");
        fs::create_dir(&dest).unwrap();
        let cancel = AtomicBool::new(false);
        let report = extract(&archive, &dest, None, None, &cancel, &mut |_| {}, &mut no_conflict).unwrap();
        assert_eq!(report.files, 1);
        assert_eq!(fs::read_to_string(dest.join("ok.txt")).unwrap(), "hello");
        let listed = list(&archive, None).unwrap();
        assert_eq!(listed.members.len(), 1);
        assert_eq!(listed.members[0].name, "ok.txt");

        let tgz = dir.join("sample.tgz");
        fs::copy(&archive, &tgz).unwrap();
        let dest2 = dir.join("out2");
        fs::create_dir(&dest2).unwrap();
        extract(&tgz, &dest2, None, None, &cancel, &mut |_| {}, &mut no_conflict).unwrap();
        assert_eq!(fs::read_to_string(dest2.join("ok.txt")).unwrap(), "hello");
        let _ = fs::remove_dir_all(&dir);
    }

    fn tar_header(name: &str, body: &[u8]) -> Vec<u8> {
        let mut header = tar::Header::new_gnu();
        header.set_path("x").unwrap();
        header.set_size(body.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        let mut bytes = *header.as_bytes();
        bytes[..100].fill(0);
        bytes[..name.len()].copy_from_slice(name.as_bytes());
        bytes[148..156].fill(b' ');
        let sum: u32 = bytes.iter().map(|b| u32::from(*b)).sum();
        let octal = format!("{sum:o}");
        let mut field = [b'0'; 8];
        field[7] = 0;
        for (i, digit) in octal.bytes().rev().enumerate() {
            field[6 - i] = digit;
        }
        bytes[148..156].copy_from_slice(&field);
        let mut out = bytes.to_vec();
        out.extend_from_slice(body);
        out.extend(std::iter::repeat(0).take((512 - (body.len() % 512)) % 512));
        out
    }

    #[test]
    fn unpacks_tar_tree_and_skips_escape_and_links() {
        let dir = tmp("tar");
        let archive = dir.join("sample.tar");
        let mut builder = tar::Builder::new(File::create(&archive).unwrap());
        let mut file = tar::Header::new_gnu();
        file.set_size(5);
        file.set_mode(0o644);
        file.set_mtime(1_700_000_000);
        builder.append_data(&mut file, "ok.txt", &b"hello"[..]).unwrap();
        let mut dir_header = tar::Header::new_gnu();
        dir_header.set_entry_type(tar::EntryType::dir());
        dir_header.set_size(0);
        dir_header.set_mode(0o755);
        builder.append_data(&mut dir_header, "sub", std::io::empty()).unwrap();
        let mut nested = tar::Header::new_gnu();
        nested.set_size(6);
        nested.set_mode(0o644);
        builder.append_data(&mut nested, "sub/note.txt", &b"nested"[..]).unwrap();
        let long = format!("{}.txt", "n".repeat(120));
        let mut long_header = tar::Header::new_gnu();
        long_header.set_size(4);
        long_header.set_mode(0o644);
        builder.append_data(&mut long_header, &long, &b"long"[..]).unwrap();
        let mut exec = tar::Header::new_gnu();
        exec.set_size(2);
        exec.set_mode(0o755);
        builder.append_data(&mut exec, "run.sh", &b"sh"[..]).unwrap();
        let mut link = tar::Header::new_gnu();
        link.set_entry_type(tar::EntryType::symlink());
        link.set_size(0);
        builder.append_link(&mut link, "link", "ok.txt").unwrap();
        let mut hard = tar::Header::new_gnu();
        hard.set_entry_type(tar::EntryType::hard_link());
        hard.set_size(0);
        builder.append_link(&mut hard, "hard", "ok.txt").unwrap();
        builder.get_mut().write_all(&tar_header("../evil.txt", b"nope")).unwrap();
        builder.get_mut().write_all(&tar_header("/tmp/rust-commander-tar-abs.txt", b"nope")).unwrap();
        builder.finish().unwrap();

        let dest = dir.join("out");
        fs::create_dir(&dest).unwrap();
        let cancel = AtomicBool::new(false);
        let err = extract(&archive, &dest, None, None, &cancel, &mut |_| {}, &mut no_conflict).unwrap_err().to_string();
        assert!(err.starts_with("Skipped 4 special entries, 4 unpacked OK"), "{err}");
        assert!(err.contains("../evil.txt (unsafe or non-UTF-8 name)"), "{err}");
        assert!(err.contains("link (symlink)"), "{err}");
        assert!(err.contains("hard (hard link)"), "{err}");
        assert_eq!(fs::read_to_string(dest.join("ok.txt")).unwrap(), "hello");
        assert_eq!(fs::read_to_string(dest.join("sub/note.txt")).unwrap(), "nested");
        assert_eq!(fs::read_to_string(dest.join(&long)).unwrap(), "long");
        assert!(dest.join("sub").is_dir());
        assert_ne!(fs::metadata(dest.join("run.sh")).unwrap().permissions().mode() & 0o111, 0);
        assert_eq!(fs::metadata(dest.join("ok.txt")).unwrap().permissions().mode() & 0o111, 0);
        let modified = fs::metadata(dest.join("ok.txt")).unwrap().modified().unwrap();
        assert!(modified >= std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000));
        assert!(!dir.join("evil.txt").exists());
        assert!(!Path::new("/tmp/rust-commander-tar-abs.txt").exists());
        assert!(!dest.join("link").exists());
        assert!(!dest.join("hard").exists());
        let listed = list(&archive, Some("ignored")).unwrap();
        let names: Vec<_> = listed.members.iter().map(|member| member.name.as_str()).collect();
        assert!(names.contains(&"ok.txt"));
        assert!(names.contains(&"sub"));
        assert!(names.iter().any(|name| *name == long));
        assert!(!names.iter().any(|name| *name == "link" || *name == "hard" || name.contains("evil")));
        assert!(!listed.needs_password);

        let mut only = HashSet::new();
        only.insert("ok.txt".into());
        let picked = dir.join("picked");
        fs::create_dir(&picked).unwrap();
        let report = extract(&archive, &picked, Some(&only), None, &cancel, &mut |_| {}, &mut no_conflict).unwrap();
        assert_eq!(report.files, 1);
        assert!(picked.join("ok.txt").is_file());
        assert!(!picked.join("sub").exists());
        assert!(!picked.join("link").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rar_header_names_are_safe() {
        let named = |name: &str| {
            let mut wide = [0; 1024];
            for (slot, c) in wide.iter_mut().zip(name.chars()) {
                *slot = c as libc::wchar_t;
            }
            let mut header = Box::new(unrar_ng_sys::HeaderDataEx::default());
            header.filename_w = wide;
            rar_header_name(&header)
        };
        assert_eq!(named("dir\\möte.md").as_deref(), Some("dir/möte.md"));
        assert_eq!(named("..\\evil.txt"), None);
        assert_eq!(named("/etc/passwd"), None);
        assert_eq!(named(""), None);
    }

    #[test]
    fn cancel_stops_rar_extract() {
        let dir = tmp("rar-cancel");
        let archive = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/version.rar");
        let dest = dir.join("out");
        fs::create_dir(&dest).unwrap();
        let cancel = AtomicBool::new(false);
        let report = extract(&archive, &dest, None, None, &cancel, &mut |_| cancel.store(true, Ordering::Relaxed), &mut no_conflict).unwrap();
        assert!(report.cancelled);
        assert!(!dest.join("VERSION").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn room_check_uses_free_space_not_fixed_cap() {
        let dir = tmp("room");
        let free = free_bytes(&dir.join("missing/child")).unwrap();
        assert!(ensure_room(&dir, free / 2).is_ok());
        assert!(matches!(ensure_room(&dir, u64::MAX), Err(Fail::Message(msg)) if msg.starts_with("Not enough space")));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_reader_rejects_data_past_declared_size() {
        let dir = tmp("declared");
        let target = dir.join("out.bin");
        let cancel = AtomicBool::new(false);
        let mut written = 0;
        let output = crate::ops::Target::new(&target).unwrap();
        let err = write_reader(&mut &b"too long"[..], &target, &output, 0o644, None, 3, &mut written, 3, Path::new("out.bin"), &cancel, &mut |_| {});
        assert!(matches!(err, Err(Fail::Message(msg)) if msg.contains("larger than the archive declares")));
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tests_zip_without_writing_and_finds_member_text() {
        let dir = tmp("test-zip");
        let archive = dir.join("notes.zip");
        let mut zip = zip::ZipWriter::new(File::create(&archive).unwrap());
        let opts = zip::write::SimpleFileOptions::default();
        zip.start_file("a.txt", opts).unwrap();
        zip.write_all(b"hello secret").unwrap();
        zip.finish().unwrap();
        let cancel = AtomicBool::new(false);
        let report = test(&archive, None, None, &cancel, &mut |_| {}).unwrap();
        assert!(!report.cancelled);
        assert_eq!(report.files, 1);
        assert!(archive_hit(&archive, "", "secret", false, &|| false).unwrap());
        assert!(!archive_hit(&archive, "", "missing", false, &|| false).unwrap());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_zip_counts_bytes_while_reading() {
        let dir = tmp("test-zip-progress");
        let archive = dir.join("notes.zip");
        let mut zip = zip::ZipWriter::new(File::create(&archive).unwrap());
        zip.start_file("a.txt", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(&vec![b'a'; 300_000]).unwrap();
        zip.finish().unwrap();
        let cancel = AtomicBool::new(false);
        let mut seen = Vec::new();
        let report = test(&archive, None, None, &cancel, &mut |progress| seen.push((progress.done, progress.total))).unwrap();
        assert_eq!(report.files, 1);
        assert!(seen.iter().any(|(done, total)| *total == 300_000 && *done > 0 && *done < *total));
        assert!(seen.iter().any(|(done, total)| *done == 300_000 && *total == 300_000));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_7z_percent_from_the_redrawn_line() {
        assert_eq!(trailing_percent(b"  45%"), Some(45));
        assert_eq!(trailing_percent(b"100%\x08\x08"), Some(100));
        assert_eq!(trailing_percent(b"Everything is Ok\n"), None);
    }

    #[test]
    fn tests_rar_fixture() {
        let archive = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/version.rar");
        let cancel = AtomicBool::new(false);
        let mut seen = Vec::new();
        let report = test(&archive, None, None, &cancel, &mut |progress| {
            if progress.total > 0 {
                seen.push((progress.done, progress.total));
            }
        })
        .unwrap();
        assert_eq!(report.files, 1);
        assert!(seen.iter().any(|(done, total)| done == total && *total > 0));
    }

    #[test]
    fn archive_hit_needs_name_and_text_on_the_same_member() {
        let dir = tmp("hit-and");
        let archive = zip_with(&dir, &[("a.txt", "alpha"), ("b.log", "secret")], None);
        assert!(archive_hit(&archive, "b.log", "secret", false, &|| false).unwrap());
        assert!(!archive_hit(&archive, "a.txt", "secret", false, &|| false).unwrap());
        assert!(archive_hit(&archive, "a.txt", "", false, &|| false).unwrap());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn archive_hit_reads_rar_members() {
        let archive = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/version.rar");
        assert!(archive_hit(&archive, "version", "unrar-0.4", false, &|| false).unwrap());
        assert!(!archive_hit(&archive, "nothing", "unrar-0.4", false, &|| false).unwrap());
        assert!(!archive_hit(&archive, "version", "absent", false, &|| false).unwrap());
    }

    #[test]
    fn contents_lists_members_read_only() {
        let dir = tmp("contents");
        let archive = zip_with(&dir, &[("a.txt", "alpha"), ("sub/b.txt", "be")], None);
        let contents = |path: &Path| format_listed(path, &list(path, None).unwrap());
        let text = contents(&archive);
        assert!(text.starts_with("sample.zip\n"));
        assert!(text.contains("             5  a.txt\n") && text.contains("sub/b.txt"));
        assert!(text.contains("             7  2 files, 0 folders"));
        assert!(contents(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/version.rar")).contains("version"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_7z_list_and_skips_the_archive_record_and_links() {
        let listed = parse_slt(
            "\
Path = sample.7z
Type = 7z

Path = sub
Size = 0
Attributes = D drwxrwxr-x
Encrypted = -

Path = sub/a.txt
Folder = -
Size = 6
Attributes = A -rw-rw-r--
Encrypted = +

Path = sub/link
Folder = -
Size = 1
Attributes = A lrwxrwxrwx
Encrypted = -
",
        );
        assert!(listed.needs_password);
        assert_eq!(listed.members.len(), 2);
        assert_eq!(listed.members[0].name, "sub");
        assert!(listed.members[0].dir);
        assert_eq!(listed.members[1].name, "sub/a.txt");
        assert_eq!(listed.members[1].size, 6);
    }

    #[test]
    fn seven_zip_unpack_asks_for_settings_when_the_program_is_missing() {
        let err = extract_seven(Path::new("x.7z"), Path::new("out"), None, None, None, &AtomicBool::new(false), &mut |_| {}, &mut |_, _| Choice::Cancel)
            .unwrap_err()
            .to_string();
        assert!(err.contains("Settings"), "{err}");
        assert!(err.contains("7zip"), "{err}");
    }

    #[test]
    fn unpacks_7z_when_present() {
        let Some(bin) = crate::pack::find_program("", crate::pack::names(crate::pack::Format::SevenZ)) else { return };
        let dir = tmp("7zunpack");
        fs::create_dir(dir.join("sub")).unwrap();
        fs::write(dir.join("sub/a.txt"), b"hello").unwrap();
        let archive = dir.join("sample.7z");
        let packed = Command::new(&bin).current_dir(&dir).args(["a", "-y", "sample.7z", "sub"]).status().unwrap();
        assert!(packed.success());
        let cancel = AtomicBool::new(false);
        let listed = list_seven(&archive, None, Some(&bin), &cancel).unwrap();
        assert!(listed.members.iter().any(|member| member.name == "sub/a.txt" && member.size == 5), "{:?}", listed.members);
        let dest = dir.join("out");
        fs::create_dir(&dest).unwrap();
        extract_seven(&archive, &dest, None, None, Some(bin.as_path()), &cancel, &mut |_| {}, &mut |_, _| Choice::Overwrite).unwrap();
        assert_eq!(fs::read(dest.join("sub/a.txt")).unwrap(), b"hello");
        let _ = fs::remove_dir_all(&dir);
    }
}
