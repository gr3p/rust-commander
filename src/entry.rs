pub const DIR: u8 = 1;
pub const LINK: u8 = 2;
pub const HIDDEN: u8 = 4;
/// `raw` is an absolute path, not a file name. Used for a flat hit list.
pub const FEED: u8 = 8;

#[derive(Clone, Debug)]
pub struct Entry {
    pub name: Box<str>,
    /// The real name when it is not UTF-8. `name` is then only for display.
    pub raw: Option<Box<std::ffi::OsStr>>,
    pub size: u64,
    pub mtime: i64,
    pub mode: u32,
    pub flags: u8,
}

impl Entry {
    pub fn os_name(&self) -> &std::ffi::OsStr {
        self.raw.as_deref().unwrap_or_else(|| std::ffi::OsStr::new(self.name.as_ref()))
    }

    pub fn dotdot() -> Self {
        Self {
            name: "..".into(),
            raw: None,
            size: 0,
            mtime: 0,
            mode: 0,
            flags: DIR,
        }
    }

    pub fn is_dir(&self) -> bool {
        self.flags & DIR != 0
    }

    pub fn is_symlink(&self) -> bool {
        self.flags & LINK != 0
    }

    pub fn is_hidden(&self) -> bool {
        self.flags & HIDDEN != 0
    }
}
