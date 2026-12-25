use std::sync::atomic::{AtomicBool, Ordering};

use relm4::gtk::gdk::{Key, ModifierType};

use rust_commander::ops::Choice;

pub static SYNCING: AtomicBool = AtomicBool::new(false);

pub fn syncing() -> bool {
    SYNCING.load(Ordering::Relaxed)
}

#[derive(Debug)]
pub enum Msg {
    Key(Key, ModifierType),
    FKey(u8, bool),
    Listed(
        usize,
        usize,
        u64,
        Result<Vec<rust_commander::entry::Entry>, String>,
        // Directory mtime taken before the read, so a change during the read is noticed next time.
        Option<std::time::SystemTime>,
    ),
    Cursor(usize, u32),
    Activate(usize),
    FilterChanged(usize, String),
    PathGo(usize, String),
    CopyShownPath(usize),
    CloseSearch,
    SearchEscape,
    SearchStart,
    SearchCancel,
    SearchGo(usize),
    SearchEvent(u64, rust_commander::search::Event),
    Sort(usize, rust_commander::listing::SortKey),
    Submit(String),
    SyncFiles(Vec<(std::path::PathBuf, std::path::PathBuf)>),
    CancelAsk,
    Hotlist,
    HotlistPick(usize),
    HotlistMenu(usize),
    HotlistBack,
    HotlistAdd,
    HotlistRemove,
    HotlistConfigure,
    HotlistAdded(String, String, bool),
    HotlistStored(Vec<rust_commander::config::Bookmark>),
    Conflict(Choice),
    Enqueue(String),
    QueuePause,
    QueueRemove,
    QueueCancel,
    QueueConflict(Choice),
    QueueClosed,
    Poll,
    Preview {
        generation: u64,
        body: rust_commander::lister::PreviewBody,
    },
    ImageReady {
        generation: u64,
        body: rust_commander::lister::PreviewBody,
    },
    ImageClosed(u64),
    ListerOpened {
        generation: u64,
        opened: Result<(rust_commander::lister::Reader, String), String>,
    },
    ListerText {
        generation: u64,
        text: String,
    },
    ReloadTheme,
    PickPlace(usize, std::path::PathBuf),
    Mount(usize, std::path::PathBuf),
    DiskInfo(Option<std::path::PathBuf>),
    // Answers read on a thread, so a silent network mount cannot hold the window. An older generation is dropped.
    DiskInfoRead(u64, Result<rust_commander::places::DiskInfo, String>),
    // A path typed in a path field, resolved for Enter or completed for Tab, on a thread for the same reason.
    PathResolved(u64, Result<std::path::PathBuf, String>),
    PathCompleted(u64, Result<String, String>),
    // Whether a new archive or checksum file would take a name already in use. Asked on a thread.
    TargetChecked(u64, bool),
    // F7, a new file or Shift+F6 in this pane and folder, done on a thread. An error has a dialog title, or None
    // for the status line.
    Made(usize, std::path::PathBuf, Result<(), (Option<&'static str>, String)>),
    // Properties of the item under the cursor, an image's size, and the user and group lists, read on a thread.
    PropsRead(u64, Result<(rust_commander::props::Facts, Option<(u32, u32)>, Vec<(u32, String)>, Vec<(u32, String)>), String>),
    // Whether the trash can take what F8 is about to delete. Asked on a thread, since it stats each item.
    DeleteTarget(u64, bool),
    EditRead(u64, Result<(String, rust_commander::lister::TextForm), String>),
    // Ctrl+S finished writing. An older save must not mark a newer edit as saved.
    TextSaved(u64, Result<(), String>),
    // Disk usage. The number is the count the answer belongs to; an older one is dropped.
    UsageTick(u64, rust_commander::usage::Snapshot),
    UsageDone(u64, Result<rust_commander::usage::Report, String>),
    UsageDisk(u64, u64),
    UsageTimer(u64),
    UsageCancel(u64),
    // The network disk question was answered. Some(mount) also remembers the disk.
    UsageGo(usize, Option<String>, bool),
    DrivesChanged,
    MountVolume(usize, String),
    EjectVolume(String),
    Unmount(std::path::PathBuf, bool),
    ForgetMount(std::path::PathBuf),
    DriveStatus(String),
    MountClosed(u64),
    MountFinished {
        generation: u64,
        point: std::path::PathBuf,
        open: bool,
        error: Option<String>,
    },
    FocusPane(usize),
    ColumnSized(usize),
    PanesResized,
    ToggleAutoColumns,
    ToggleHidden,
    ToggleModeButtons,
    ToggleCommandBar,
    ToggleFileIcons,
    ToggleSyntax,
    ToggleFlashFeedback,
    ToggleBackgroundStretch,
    ToggleImageScale,
    ImageStep(i32),
    SetCharset(rust_commander::lister::Charset),
    ToggleQuickEdit,
    SaveQuick,
    DiscardQuick,
    CopyPreviewPath,
    CopyPreviewImage,
    Run(rust_commander::commands::Act),
    // The row menu opened on the cursor row. Its action finds that file again by path.
    RowMenu(usize),
    RowAct(usize, rust_commander::commands::RowAct),
    ShowCommands,
    CommandsClosed,
    PropsSaved,
    RefreshActive,
    ImagesSaved(String),
    /// The Image Compress dialog closed with these choices. `replace` is None when the batch could not replace.
    CompressChoices { quality: u8, webp: bool, replace: Option<bool> },
    PreviewImageCopied {
        generation: u64,
        image: Result<(u32, u32, Vec<u8>), String>,
    },
    CloseWindow,
    CloseLister,
    PickBackground,
    ClearBackground,
    BackgroundImage(std::path::PathBuf),
    BackgroundColor(String),
    BackgroundAlpha(u8),
    CursorColor(String),
    CursorTextColor(String),
    MarkColor(String),
    ArchiveColor(String),
    BlinkColor(String),
    MouseBack,
    BlinkSpeed(u8),
    BlinkCount(u8),
    CursorAlpha(u8),
    ToggleCursorFrame,
    CloseSettings,
    ArchiveListed(u64, Result<rust_commander::archive::Listed, String>),
    BrowseListed(u64, Result<rust_commander::archive::Listed, String>),
    MemberView {
        generation: u64,
        name: String,
        image: bool,
        read: Result<(Vec<u8>, bool), String>,
    },
    UnpackPick(String, Vec<String>),
    PackPick(String, rust_commander::pack::Options),
    SetSevenZip(String),
    SetRar(String),
    SetPackFormat(String),
    SetEditor(String),
    EditorPickCancelled,
    PickEditor,
    SetTheme(String),
    SetIconPack(String),
    ShellExited(u64),
    SelectShell(u64, bool),
    Smoke,
    // Step of the disk usage test on a slow or silent mount, driven by RUST_COMMANDER_SMOKE_NETFS.
    SmokeNet(u32),
    DirChanged(usize, std::path::PathBuf),
    // pane, path, mtime we compared, mtime just read. The stat runs off the UI thread.
    DirStamp(
        Vec<(
            usize,
            std::path::PathBuf,
            Option<std::time::SystemTime>,
            Option<std::time::SystemTime>,
        )>,
    ),
    SearchFeed,
    MakeLink {
        symbolic: bool,
        target: String,
        link: String,
    },
    SumKind(u8),
    LinkMade(Result<(), String>),
    EncodePick {
        decode: bool,
        codec: u8,
    },
    AudioEvent(rust_commander::audio::Event),
    AudioCover {
        generation: u64,
        image: Option<(u32, u32, Vec<u8>)>,
        key: Option<std::path::PathBuf>,
    },
    AudioSeek(f64),
    AudioVolume(f64),
    AudioToggle,
    AudioMute,
    AudioPrev,
    AudioNext,
    AudioShuffle,
    AudioRepeat,
    AudioMinimize,
    AudioExpand,
    AudioClose,
    AudioVisualOn(bool),
    AudioVisualToggle,
    AudioVisualStyle(rust_commander::audio::VisualStyle),
    AudioVisualStrength(u8),
    AudioVisualSmooth(u8),
    AudioVisualDensity(u8),
    AudioRepeatSet(rust_commander::audio::Repeat),
    Status(String),
    // Files copied in another program. `dest` is the folder that was open when Ctrl+V was pressed.
    DesktopPaste {
        mime: String,
        bytes: Vec<u8>,
        dest: std::path::PathBuf,
    },
    // The mp4 probe ran off the UI thread: true when the file holds a film and not only sound.
    FilmChecked {
        path: std::path::PathBuf,
        film: bool,
    },
    // The folder answered a stat, so its monitor can be made without blocking.
    // The third value is a GFileMonitor with its ref, or 0 when the directory could not be watched.
    // The object is not Send, so the pointer crosses from the thread that created it.
    WatchReady(usize, std::path::PathBuf, usize),
}
