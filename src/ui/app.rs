use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use relm4::RelmWidgetExt;
use relm4::gtk;
use relm4::gtk::gdk::{Key, ModifierType};
use relm4::gtk::prelude::*;
use relm4::prelude::*;

use rust_commander::config::{self, Bookmark, Config};
use rust_commander::entry::Entry;
use rust_commander::lister::{self, Charset, PreviewBody, ViewMode};
use rust_commander::ops::{self, Choice, Kind, Progress, Report};
use rust_commander::state::{AppState, PaneId};
use rust_commander::theme;

use super::msg::{Msg, SYNCING};

static SIZING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
use super::row::{self, EntryObject};
use super::shell::{self, Shell};

mod audio;
mod audio_smoke;
mod commands;
mod compare;
mod compress;
mod disk;
mod diskusage;
mod jobs;
mod mount;
mod paste;
mod music;
mod props;
mod queue;
mod search;
mod settings;
mod term;
mod tools;
mod view;
mod watch;

// Targets are taken when the dialog opens, so a cursor move or a click behind it changes nothing.
enum Ask {
    Pattern(bool),
    Copy(Vec<PathBuf>),
    Move(Vec<PathBuf>),
    CopyAs(PathBuf),
    Rename(PathBuf),
    Mkdir,
    CreateFile,
    Trash(Vec<PathBuf>),
    Permanent(Vec<PathBuf>),
    Password,
    Overwrite,
    Shred(Vec<PathBuf>),
}

struct QuickEdit {
    path: PathBuf,
    pane: usize,
    form: lister::TextForm,
    saved: u64,
    armed: Option<u64>,
}

#[derive(Clone, Copy)]
enum Work {
    Transfer(Kind),
    Delete { permanent: bool },
    Unpack,
    Pack,
    Sfv,
    Verify,
    Sum,
    Shred,
    Test,
    Encode,
    Decode,
}

#[derive(Clone, Copy)]
enum Phase {
    List,
    Extract,
    Test,
}

#[derive(Clone)]
struct PendingUnpack {
    archive: PathBuf,
    dest: PathBuf,
    names: Option<Vec<String>>,
    password: Option<String>,
    asked: u8,
    pick: bool,
    phase: Phase,
}

enum Queued {
    Pack(PathBuf, rust_commander::pack::Options),
    Checksum(Checksum),
}

struct Checksum {
    root: PathBuf,
    sources: Vec<PathBuf>,
    dest: PathBuf,
    kind: Option<rust_commander::sum::Kind>,
}

enum Conflict {
    File(PathBuf, PathBuf),
    Folder(PathBuf, PathBuf),
}

struct JobOut {
    cancel: Arc<std::sync::atomic::AtomicBool>,
    progress_tx: mpsc::Sender<Progress>,
    conflict_tx: mpsc::Sender<Conflict>,
    answer_rx: mpsc::Receiver<Choice>,
    done_tx: mpsc::Sender<Result<Report, String>>,
}

struct Job {
    work: Work,
    cancel: Arc<std::sync::atomic::AtomicBool>,
    progress_rx: mpsc::Receiver<Progress>,
    conflict_rx: mpsc::Receiver<Conflict>,
    answer_tx: mpsc::Sender<Choice>,
    done_rx: mpsc::Receiver<Result<Report, String>>,
    started: Instant,
    conflict_open: bool,
    // Title for the progress window when the status line would not say what is going on.
    caption: Option<&'static str>,
}

struct ListerUi {
    window: gtk::Window,
    view: gtk::TextView,
    tools: super::textedit::EditTools,
    reader: lister::Reader,
    mode: ViewMode,
    modes: super::shell::CharsetBar,
    edit_button: gtk::Button,
    discard_button: gtk::Button,
    editing: Rc<Cell<bool>>,
    quiet: Rc<Cell<bool>>,
    changes: Rc<Cell<u64>>,
    form: lister::TextForm,
    saved: u64,
    armed: Option<u64>,
}

struct ImageUi {
    window: gtk::Window,
    picture: gtk::Picture,
    wait: gtk::DrawingArea,
    scroll: gtk::ScrolledWindow,
    bar: gtk::Box,
    scale: gtk::Button,
    files: Vec<PathBuf>,
    index: usize,
    generation: u64,
    token: u64,
    fit: bool,
    // Bytes of one picture inside an archive. Fit re-decodes these instead of a path.
    held: Option<Vec<u8>>,
}

struct BrowseWait {
    generation: u64,
    pane: PaneId,
    token: u64,
    file: PathBuf,
    prefix: String,
    aim: Option<String>,
    readme: bool,
    // Set when a newer browse replaces this one, so the listing still running for it stops.
    cancel: Arc<AtomicBool>,
}

// Ctrl+S writes on a thread. The answer marks the editor saved only while it is still that file.
struct SaveWait {
    generation: u64,
    path: PathBuf,
    changes: u64,
    quick: bool,
}

struct EditWait {
    generation: u64,
    path: PathBuf,
    charset: Charset,
    // The quick view pane that will edit, or `None` for the F3 window.
    pane: Option<usize>,
}

struct DiskWait {
    generation: u64,
    // The dialog that was open when asked. Disk info replaces that one, but not one opened since.
    dialog: Option<gtk::Window>,
}

// A path typed in a pane's path field, checked on a thread. Its answer is used only while the pane is still in `from`.
struct PathWait {
    generation: u64,
    pane: usize,
    from: PathBuf,
    // The field text when Enter or Tab was pressed. Typing on while the folder is read wins over the answer.
    text: String,
}

// F8 asks on a thread whether the trash can take the items. The question then belongs to the folder it was asked in.
struct DeleteWait {
    generation: u64,
    paths: Vec<PathBuf>,
    what: String,
    pane: PaneId,
    from: PathBuf,
    // The dialog open when F8 was pressed. The question replaces that one, but not one opened since.
    dialog: Option<gtk::Window>,
    asked: Instant,
}

// Pack, SFV and checksum ask on a thread whether their file name is taken, then run or ask to overwrite.
struct TargetWait {
    generation: u64,
    queued: Queued,
    pane: PaneId,
    from: PathBuf,
    dialog: Option<gtk::Window>,
}

// Properties are read on a thread. The dialog then opens for `path`, if the cursor is still on it.
struct PropsWait {
    generation: u64,
    path: PathBuf,
    dialog: Option<gtk::Window>,
}

struct SettingsUi {
    window: gtk::Window,
    columns: gtk::Label,
    hidden: gtk::Label,
    hints: gtk::Label,
    commands: gtk::Label,
    icons: gtk::Label,
    flash: gtk::Label,
    syntax: gtk::Label,
    overrides: gtk::Label,
    background_color: (gtk::ColorDialogButton, gtk::Button),
    cursor_color: (gtk::ColorDialogButton, gtk::Button),
    cursor_text_color: (gtk::ColorDialogButton, gtk::Button),
    cursor_frame: gtk::Label,
    mark_color: (gtk::ColorDialogButton, gtk::Button),
    archive_color: (gtk::ColorDialogButton, gtk::Button),
    blink_color: (gtk::ColorDialogButton, gtk::Button),
    image: gtk::Label,
    clear: gtk::Button,
    stretch: gtk::Label,
    strength_name: gtk::Label,
    strength: gtk::Scale,
    editor: gtk::DropDown,
    editor_ids: Rc<RefCell<Vec<String>>>,
    editor_guard: Rc<Cell<bool>>,
    theme: gtk::DropDown,
    theme_ids: Rc<RefCell<Vec<String>>>,
    theme_guard: Rc<Cell<bool>>,
    icon_pack: gtk::DropDown,
    icon_pack_ids: Rc<RefCell<Vec<String>>>,
    icon_pack_guard: Rc<Cell<bool>>,
    music: music::MusicUi,
}

pub struct App {
    audio: audio::AudioState,
    state: AppState,
    shell: Shell,
    cfg: Config,
    status: String,
    config_save_failed: Cell<bool>,
    // The message last seen in `status` and since when, so an old one can give way to the tips.
    status_seen: (String, Instant),
    dirty: [bool; 2],
    wanted_widths: [Option<settings::ColumnPlan>; 2],
    job: Option<Job>,
    ask: Option<Ask>,
    dialog: Option<gtk::Window>,
    mount_ui: Option<mount::MountUi>,
    mount_gen: u64,
    progress: Option<(
        gtk::Window,
        gtk::Label,
        gtk::ProgressBar,
        Option<(gtk::Label, gtk::TextView)>,
    )>,
    meter: Option<f64>,
    pending: Option<PendingUnpack>,
    queued: Option<Queued>,
    // What the open Pack dialog lists. The marks may differ, as with Pack on one row from the row menu.
    pack_sources: Vec<PathBuf>,
    // Folder the pack started from. The other pane may take focus while the dialog is open.
    pack_from: PathBuf,
    queue: Option<queue::QueueUi>,
    lister: Option<ListerUi>,
    lister_wait: bool,
    archive_wait: bool,
    // A read that Edit or disk info waits for. Its answer is used only while it is the newest and still fits.
    edit_wait: Option<EditWait>,
    disk_wait: Option<DiskWait>,
    path_wait: Option<PathWait>,
    delete_wait: Option<DeleteWait>,
    target_wait: Option<TargetWait>,
    props_wait: Option<PropsWait>,
    save_wait: Option<SaveWait>,
    read_gen: u64,
    // The archive being read before unpack: its cancel flag and when it began. A late answer for an older
    // generation is dropped.
    list_wait: Option<(Arc<std::sync::atomic::AtomicBool>, Instant)>,
    list_gen: u64,
    browse_gen: u64,
    browse_wait: Option<BrowseWait>,
    member_gen: u64,
    // Set when a newer member read or a closed viewer should stop the 7z still extracting the previous one.
    member_cancel: Arc<AtomicBool>,
    lister_gen: u64,
    lister_draw: u64,
    image: Option<ImageUi>,
    image_token: u64,
    image_gen: u64,
    image_live: Arc<AtomicU64>,
    charset: Charset,
    hot: Option<gtk::Window>,
    hot_stack: Vec<Option<usize>>,
    hot_pane: PaneId,
    preview: lister::PreviewSlot,
    preview_sent: u64,
    preview_shown: [u64; 2],
    /// The panes have been painted once, so a later change of the accent border may blink.
    accent_painted: bool,
    quick_fit: bool,
    edit_quiet: Rc<Cell<bool>>,
    syntax_on: Rc<Cell<bool>>,
    edit_name: Rc<RefCell<String>>,
    edit_changes: Rc<Cell<u64>>,
    quick_edit: Option<QuickEdit>,
    preview_live: Arc<AtomicU64>,
    // Set when the cursor moves or quick view closes, so a 7z still listing the previous file is killed.
    preview_cancel: Arc<AtomicBool>,
    copy_gen: u64,
    row_target: Option<PathBuf>,
    loads: Vec<(u64, Arc<AtomicBool>)>,
    watches: [Option<watch::DirWatch>; 2],
    dir_poll: Instant,
    dir_busy: [bool; 2],
    search: Option<search::SearchUi>,
    search_gen: u64,
    usage_modes: [Option<diskusage::UsageMode>; 2],
    // The pane counts every folder it opens.
    usage_follow: [bool; 2],
    usage_scans: [Option<diskusage::UsageScan>; 2],
    usage_cache: rust_commander::usage::Cache,
    usage_gen: u64,
    search_target: Option<(PaneId, usize, u64, String)>,
    settings: Option<SettingsUi>,
    command_list: Option<gtk::Window>,
    smoke: bool,
    tx: relm4::Sender<Msg>,
}

pub fn run(smoke: bool) {
    gtk::glib::log_set_writer_func(quiet_gdk_vulkan);
    rust_commander::log::info(&format!(
        "start version={} log={}",
        rust_commander::version(),
        rust_commander::log::path().display()
    ));
    let args: Vec<String> = std::env::args().filter(|arg| arg != "--smoke").collect();
    let app = RelmApp::new("se.rustcommander.RustCommander").with_args(args);
    app.allow_multiple_instances(true);
    app.run::<App>(smoke);
}

// GLIB_DOMAIN and MESSAGE are the fields g_warning writes.
fn quiet_gdk_vulkan(
    level: gtk::glib::LogLevel,
    fields: &[gtk::glib::LogField<'_>],
) -> gtk::glib::LogWriterOutput {
    let mut gdk = false;
    let mut hit = false;
    if level == gtk::glib::LogLevel::Warning {
        for field in fields {
            match (field.key(), field.value_str()) {
                ("GLIB_DOMAIN", Some("Gdk")) => gdk = true,
                ("MESSAGE", Some(text))
                    if text.contains("VK_ERROR_OUT_OF_DATE_KHR")
                        || text.contains("VK_SUBOPTIMAL_KHR") =>
                {
                    hit = true;
                }
                _ => {}
            }
        }
    }
    if gdk && hit {
        return gtk::glib::LogWriterOutput::Handled;
    }
    gtk::glib::log_writer_default(level, fields)
}

#[relm4::component(pub)]
impl SimpleComponent for App {
    type Init = bool;
    type Input = Msg;
    type Output = ();

    view! {
        gtk::Window {
            set_title: Some(rust_commander::app_title()),
            set_default_width: 1200,
            set_default_height: 760,
        }
    }

    fn init(smoke: bool, root: Self::Root, sender: ComponentSender<Self>) -> ComponentParts<Self> {
        let widgets = view_output!();
        let (cfg, config_notice) = config::load_with_notice();
        let shell = shell::build(&root, sender.input_sender(), &cfg.icon_pack);
        shell::set_flash_enabled(cfg.flash_feedback);
        shell::set_blink_speed(cfg.blink_speed);
        shell::set_blink_count(cfg.blink_count);
        shell.mode_bar.set_visible(cfg.command_bar);
        let (left, right) = if smoke {
            smoke_dirs()
        } else {
            let home = home_dir();
            (home.clone(), home)
        };
        let mut state = AppState::new(left, right);
        state.show_hidden = cfg.show_hidden;
        let sort = cfg.sort_key();
        for pane in &mut state.panes {
            pane.sort = sort;
        }
        state.bookmarks = cfg
            .bookmarks
            .iter()
            .map(|b| (b.name.clone(), b.path.clone()))
            .collect();
        let edit_quiet = Rc::new(Cell::new(false));
        let syntax_on = Rc::new(Cell::new(cfg.syntax_highlight));
        let edit_name = Rc::new(RefCell::new(String::new()));
        let edit_changes = Rc::new(Cell::new(0u64));
        let editing = Rc::clone(&shell.editing);
        let window = shell.window.clone();
        for pane in &shell.panes {
            let tx = sender.input_sender().clone();
            pane.tools.set_app(move |cmd| {
                use super::textedit::AppCmd;
                use rust_commander::commands::Act;
                tx.emit(Msg::Run(match cmd {
                    AppCmd::Save => Act::Save,
                    AppCmd::Discard => Act::Discard,
                    AppCmd::Exit => Act::LeaveEdit,
                }))
            });
            let quiet = Rc::clone(&edit_quiet);
            let editing = Rc::clone(&editing);
            let window = window.clone();
            let name = Rc::clone(&edit_name);
            let changes = Rc::clone(&edit_changes);
            let syntax_on = Rc::clone(&syntax_on);
            let preview = pane.preview.clone();
            pane.preview.buffer().connect_changed(move |_| {
                if quiet.get() || !editing.get() {
                    return;
                }
                changes.set(changes.get() + 1);
                window.set_title(Some(&format!("{}*", name.borrow())));
                // Tags do not change the text, so this does not run again.
                view::paint_syntax(&preview, &name.borrow(), syntax_on.get());
            });
        }
        // Closing the window with a quick edit open gets the same unsaved-changes guard as Esc.
        let tx = sender.input_sender().clone();
        root.connect_close_request(move |_| {
            if editing.get() {
                tx.emit(Msg::CloseWindow);
                return gtk::glib::Propagation::Stop;
            }
            gtk::glib::Propagation::Proceed
        });
        let mut model = App {
            audio: audio::AudioState::new(),
            state,
            shell,
            cfg,
            status: config_notice.unwrap_or_default(),
            config_save_failed: Cell::new(false),
            status_seen: (String::new(), Instant::now()),
            dirty: [true, true],
            wanted_widths: [None, None],
            job: None,
            ask: None,
            dialog: None,
            mount_ui: None,
            mount_gen: 0,
            progress: None,
            lister_wait: false,
            archive_wait: false,
            edit_wait: None,
            disk_wait: None,
            path_wait: None,
            delete_wait: None,
            target_wait: None,
            props_wait: None,
            save_wait: None,
            read_gen: 0,
            list_wait: None,
            list_gen: 0,
            browse_gen: 0,
            browse_wait: None,
            member_gen: 0,
            member_cancel: Arc::new(AtomicBool::new(false)),
            meter: None,
            pending: None,
            queued: None,
            pack_sources: Vec::new(),
            pack_from: PathBuf::new(),
            queue: None,
            lister: None,
            lister_gen: 0,
            lister_draw: 0,
            image: None,
            image_token: 0,
            image_gen: 0,
            image_live: Arc::new(AtomicU64::new(0)),
            charset: Charset::Utf8,
            hot: None,
            hot_stack: Vec::new(),
            hot_pane: PaneId::Left,
            preview: lister::PreviewSlot::default(),
            preview_sent: 0,
            preview_shown: [0, 0],
            accent_painted: false,
            quick_fit: true,
            edit_quiet,
            syntax_on,
            edit_name,
            edit_changes,
            quick_edit: None,
            preview_live: Arc::new(AtomicU64::new(0)),
            preview_cancel: Arc::new(AtomicBool::new(false)),
            copy_gen: 0,
            row_target: None,
            loads: Vec::new(),
            watches: [None, None],
            dir_poll: Instant::now(),
            dir_busy: [false; 2],
            search: None,
            search_gen: 0,
            usage_modes: [None, None],
            usage_follow: [false, false],
            usage_scans: [None, None],
            usage_cache: rust_commander::usage::Cache::default(),
            usage_gen: 0,
            search_target: None,
            settings: None,
            command_list: None,
            smoke,
            tx: sender.input_sender().clone(),
        };
        model.apply_css(&theme::load_named(&theme::active_name(
            &model.cfg.theme,
            &config::active_theme_path(),
        )));
        model.watch_columns(&sender);
        model.sync();
        model.show_sort_indicator();
        for id in [PaneId::Left, PaneId::Right] {
            let path = model.state.tab(id).path.clone();
            let token = model.state.tab(id).token;
            model.spawn_load(&sender, id, 0, path, token);
        }
        let tx = sender.input_sender().clone();
        gtk::glib::timeout_add_local(Duration::from_millis(50), move || {
            tx.emit(Msg::Poll);
            gtk::glib::ControlFlow::Continue
        });
        install_usr1();
        watch_omarchy_theme();
        let tx = sender.input_sender().clone();
        super::drives::watch(move || tx.emit(Msg::DrivesChanged));
        let tx = sender.input_sender().clone();
        gtk::glib::timeout_add_local(Duration::from_millis(200), move || {
            if take_usr1() {
                tx.emit(Msg::ReloadTheme);
            }
            gtk::glib::ControlFlow::Continue
        });
        if smoke {
            let tx = sender.input_sender().clone();
            let paned = model.shell.paned.clone();
            let waiting = Instant::now();
            // The columns are sized from the pane, so the smoke test starts once the window has one.
            gtk::glib::timeout_add_local(Duration::from_millis(50), move || {
                if paned.width() <= 0 && waiting.elapsed() < Duration::from_secs(5) {
                    return gtk::glib::ControlFlow::Continue;
                }
                tx.emit(Msg::Smoke);
                gtk::glib::ControlFlow::Break
            });
        }
        if std::env::var_os("RUST_COMMANDER_SMOKE_NETFS").is_some() {
            let tx = sender.input_sender().clone();
            let mut step = 0;
            gtk::glib::timeout_add_local(Duration::from_millis(500), move || {
                tx.emit(Msg::SmokeNet(step));
                step += 1;
                gtk::glib::ControlFlow::Continue
            });
        }
        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Msg, sender: ComponentSender<Self>) {
        let idle_poll = matches!(msg, Msg::Poll);
        self.on_msg(msg, &sender);
        self.arm_watches();
        self.kick_preview(&sender);
        // Finding the file under the cursor sorts the folder, so an idle poll leaves it be.
        if !idle_poll || self.dirty.iter().any(|pane| *pane) {
            self.reconcile_audio(&sender);
        }
        if !(idle_poll && self.job.is_none() && !self.dirty.iter().any(|pane| *pane)) {
            self.sync();
        }
    }
}

impl App {
    fn on_msg(&mut self, msg: Msg, sender: &ComponentSender<Self>) {
        match msg {
            Msg::Key(key, mods) => self.on_key(key, mods, sender),
            Msg::FKey(n, shift) => self.on_fkey(n, shift, sender),
            Msg::Listed(pane, tab, token, result, stamp) => {
                self.on_listed(pane, tab, token, result, stamp)
            }
            Msg::Cursor(pane, pos) => {
                let id = PaneId::from_index(pane);
                // The hotlist popup can move the cursor in the left list while it is open.
                if self.hot.is_some() && id != self.hot_pane {
                    return;
                }
                self.shell.active.set(pane);
                self.state.active = id;
                let current = self.state.tab(self.state.active).cursor;
                if current != pos as usize {
                    self.state.set_cursor(pos as usize);
                }
            }
            Msg::Activate(pane) => {
                self.shell.active.set(pane);
                self.state.active = PaneId::from_index(pane);
                self.activate_cursor(sender);
            }
            Msg::Sort(pane, key) => {
                self.shell.active.set(pane);
                self.state.active = PaneId::from_index(pane);
                self.set_sort(key);
            }
            Msg::FilterChanged(pane, text) => {
                let id = PaneId::from_index(pane);
                // A filter that the program itself cleared comes back here as the same text. The cursor stays.
                if self.state.pane(id).filter != text {
                    self.state.tab_mut(id).cursor = 0;
                }
                self.state.pane_mut(id).filter = text;
                self.touch(id);
            }
            Msg::PathGo(pane, text) => self.go_typed_path(pane, &text),
            Msg::CopyShownPath(pane) => self.copy_shown_path(pane),
            Msg::CloseSearch => self.close_search(),
            Msg::SearchEscape => self.escape_search(),
            Msg::SearchStart => self.start_search(sender),
            Msg::SearchCancel => self.cancel_search(),
            Msg::SearchGo(index) => self.go_to_search_result(index, sender),
            Msg::SearchEvent(generation, event) => self.on_search_event(generation, event),
            Msg::Submit(text) => self.on_submit(&text, sender),
            Msg::CancelAsk => {
                self.ask = None;
                self.pending = None;
                self.queued = None;
                self.close_dialog();
            }
            Msg::Conflict(choice) => {
                // A late answer from a closed dialog must not answer the next question.
                let open = self
                    .job
                    .as_mut()
                    .is_some_and(|job| std::mem::replace(&mut job.conflict_open, false));
                if open {
                    if let Some(job) = &self.job {
                        let _ = job.answer_tx.send(choice);
                    }
                    self.close_dialog();
                }
            }
            Msg::Poll => {
                self.poll_job(sender);
                self.poll_archive_list();
                self.poll_queue(sender);
                self.tick_audio();
                self.poll_dirs(sender);
                self.expire_status();
            }
            Msg::AudioEvent(event) => self.on_audio_event(event, sender),
            Msg::AudioCover {
                generation,
                image,
                key,
            } => self.on_audio_cover(generation, image, key),
            Msg::AudioSeek(fraction) => self.audio_seek_to(fraction),
            Msg::AudioVolume(volume) => self.audio_set_volume(volume as f32),
            Msg::AudioToggle => self.audio_toggle(sender),
            Msg::AudioMute => self.audio_toggle_mute(),
            Msg::AudioPrev => self.audio_prev(sender),
            Msg::AudioNext => self.audio_next(sender),
            Msg::AudioShuffle => self.audio_toggle_shuffle(),
            Msg::AudioRepeat => self.audio_cycle_repeat(),
            Msg::AudioMinimize => self.audio_minimize(sender),
            Msg::AudioExpand => self.audio_expand(sender),
            Msg::AudioClose => self.audio_close(sender),
            Msg::AudioVisualOn(on) => self.audio_set_visual_on(on),
            Msg::AudioVisualToggle => self.audio_set_visual_on(!self.cfg.player_visual_on),
            Msg::AudioVisualStyle(style) => self.audio_set_visual_style(style),
            Msg::AudioVisualStrength(value) => {
                self.audio_set_visual_knob(value, |cfg| &mut cfg.player_visual_strength)
            }
            Msg::AudioVisualSmooth(value) => {
                self.audio_set_visual_knob(value, |cfg| &mut cfg.player_visual_smooth)
            }
            Msg::AudioVisualDensity(value) => {
                self.audio_set_visual_knob(value, |cfg| &mut cfg.player_visual_density)
            }
            Msg::AudioRepeatSet(repeat) => self.audio_set_repeat(repeat),
            Msg::Enqueue(text) => self.enqueue(&text, sender),
            Msg::QueuePause => self.toggle_queue_pause(),
            Msg::QueueRemove => self.remove_queued(),
            Msg::QueueCancel => self.cancel_queued(),
            Msg::QueueConflict(choice) => self.answer_queue_conflict(choice),
            Msg::QueueClosed => self.close_queue(),
            Msg::Preview { generation, body } => {
                if lister::apply_preview(&mut self.preview, generation, body) {
                    for pane in &self.shell.panes {
                        row::set_dot_spin(&pane.preview_wait, false);
                    }
                }
            }
            Msg::ImageReady { generation, body } => self.show_image(generation, body),
            Msg::ListerOpened { generation, opened } => {
                self.show_lister(generation, opened, sender)
            }
            Msg::ListerText { generation, text } => self.show_lister_text(generation, text),
            Msg::ImageClosed(token) => {
                if self.image.as_ref().is_some_and(|ui| ui.token == token) {
                    self.image_gen = self.image_gen.wrapping_add(1);
                    self.image_live.store(self.image_gen, Ordering::Relaxed);
                    self.image = None;
                }
            }
            Msg::ReloadTheme => {
                theme::refresh_system_style();
                let name = theme::active_name(&self.cfg.theme, &config::active_theme_path());
                self.apply_css(&theme::load_named(&name));
                self.paint_theme();
                self.paint_icon_pack();
                crate::ui::shell::repaint_drives(&self.shell.drives, &self.cfg.icon_pack);
                self.touch_both();
                self.note_preview_target();
                self.status = format!("Theme {}", theme::label(&name));
            }
            Msg::PickPlace(pane, path) => {
                let id = PaneId::from_index(pane);
                let token = self.state.navigate(id, path.clone(), true);
                let tab = self.state.pane(id).active;
                self.close_dialog();
                self.spawn_load(sender, id, tab, path, token);
            }
            Msg::ColumnSized(pane) => self.on_column_sized(pane),
            Msg::PanesResized => self.refit_columns(),
            Msg::ToggleAutoColumns => self.toggle_auto_columns(),
            Msg::ToggleHidden => self.toggle_hidden(),
            Msg::ToggleModeButtons => self.toggle_mode_buttons(),
            Msg::ToggleCommandBar => self.toggle_command_bar(),
            Msg::ToggleFileIcons => self.toggle_file_icons(),
            Msg::ToggleSyntax => self.toggle_syntax(),
            Msg::ToggleFlashFeedback => self.toggle_flash_feedback(),
            Msg::ToggleBackgroundStretch => self.toggle_background_stretch(),
            Msg::ToggleImageScale => self.toggle_shown_scale(sender),
            Msg::SetCharset(charset) => self.set_charset(charset, sender),
            Msg::ToggleQuickEdit => self.toggle_quick_edit(sender),
            Msg::SaveQuick => {
                if self.lister_editing() {
                    self.save_lister(sender);
                } else {
                    self.save_quick(sender);
                }
            }
            Msg::DiscardQuick => {
                if self.lister_editing() {
                    self.discard_lister(sender);
                } else {
                    self.discard_quick(sender);
                }
            }
            Msg::CopyPreviewPath => self.copy_preview_path(),
            Msg::CopyPreviewImage => self.copy_preview_image(sender),
            Msg::Run(act) => self.run_act(act, sender),
            Msg::RowMenu(pane) => self.note_row_target(pane),
            Msg::RowAct(pane, act) => self.row_act(pane, act, sender),
            Msg::ShowCommands => self.toggle_commands(sender),
            Msg::CommandsClosed => self.command_list = None,
            Msg::PropsSaved => {
                self.close_dialog();
                self.refresh_active(sender);
            }
            Msg::RefreshActive => self.refresh_active(sender),
            Msg::CompressChoices { quality, webp, replace } => self.remember_compress(quality, webp, replace),
            Msg::ImagesSaved(status) => {
                self.usage_after_job(sender);
                self.refresh_both(sender);
                self.status = status;
            }
            Msg::PreviewImageCopied { generation, image } => {
                self.finish_image_copy(generation, image)
            }
            Msg::ShellExited(id) => self.on_shell_exited(id),
            Msg::SelectShell(id, from_files) => self.select_shell(id, from_files),
            Msg::CloseWindow => {
                if self.leave_quick_edit(sender) {
                    self.shell.window.close();
                }
            }
            Msg::CloseLister => {
                let _ = self.close_lister();
            }
            Msg::ImageStep(delta) => self.step_shown_image(delta, sender),
            Msg::PickBackground => self.pick_background(sender),
            Msg::ClearBackground => self.clear_background(),
            Msg::BackgroundImage(path) => self.set_background_image(path),
            Msg::BackgroundColor(color) => self.set_background_color(color),
            Msg::BackgroundAlpha(alpha) => self.set_background_alpha(alpha),
            Msg::CursorColor(color) => self.set_cursor_color(color),
            Msg::CursorTextColor(color) => self.set_cursor_text_color(color),
            Msg::MarkColor(color) => self.set_mark_color(color),
            Msg::ArchiveColor(color) => self.set_archive_color(color),
            Msg::BlinkColor(color) => self.set_blink_color(color),
            Msg::MouseBack => self.history(true, sender),
            Msg::BlinkSpeed(speed) => self.set_blink_speed(speed),
            Msg::BlinkCount(count) => self.set_blink_count(count),
            Msg::CursorAlpha(alpha) => self.set_cursor_alpha(alpha),
            Msg::ToggleCursorFrame => self.toggle_cursor_frame(),
            Msg::CloseSettings => self.close_settings(),
            Msg::ArchiveListed(generation, result) => {
                self.on_archive_listed(generation, result, sender)
            }
            Msg::BrowseListed(generation, result) => self.on_browse_listed(generation, result),
            Msg::MemberView { generation, name, image, read } => {
                self.show_member(generation, &name, image, read, sender)
            }
            Msg::UnpackPick(dest, names) => self.on_unpack_pick(dest, names, sender),
            Msg::PackPick(dest, opts) => {
                self.close_dialog();
                let dest = self.target_dir(&dest);
                self.confirm_pack(dest, opts, sender);
            }
            Msg::SetSevenZip(path) => self.set_tool(true, path),
            Msg::SetRar(path) => self.set_tool(false, path),
            Msg::SetPackFormat(name) => self.set_pack_format(name),
            Msg::SetEditor(id) => self.set_editor(id),
            Msg::EditorPickCancelled => self.paint_editor(),
            Msg::PickEditor => self.pick_editor(sender),
            Msg::SetTheme(name) => self.set_theme(name, sender),
            Msg::SetIconPack(id) => self.set_icon_pack(id),
            Msg::Hotlist => self.toggle_hotlist(sender),
            Msg::HotlistPick(index) => self.hot_go(index, sender),
            Msg::HotlistMenu(index) => self.hot_menu(index, sender),
            Msg::HotlistBack => self.hot_back(sender),
            Msg::HotlistAdd => self.hot_add(sender),
            Msg::HotlistRemove => self.hot_remove(sender),
            Msg::HotlistConfigure => self.hot_configure(sender),
            Msg::HotlistAdded(title, path, with_target) => {
                self.hot_added(title, path, with_target, sender)
            }
            Msg::HotlistStored(marks) => self.hot_stored(marks),
            Msg::FocusPane(pane) => {
                // The hotlist takes focus, and GTK then focuses the left list.
                if self.hot.is_some() {
                    return;
                }
                self.audio_unfocus();
                // The shell covers this pane. Taking the accent would move the shells.
                if self.state.panel_terminal && self.shell.shell_pane == Some(pane) {
                    self.shell.active.set(self.state.active.index());
                    return;
                }
                // A click in the quick editor must not make its pane active and hide the editor.
                if self
                    .quick_edit
                    .as_ref()
                    .is_some_and(|edit| edit.pane == pane)
                {
                    self.shell.active.set(self.state.active.index());
                } else {
                    let switched = self.state.active.index() != pane;
                    self.shell.active.set(pane);
                    self.state.active = PaneId::from_index(pane);
                    if switched {
                        self.dirs_soon();
                    }
                }
            }
            Msg::Mount(pane, path) => self.goto_mount(pane, path, sender),
            Msg::DiskInfo(path) => self.show_disk_info(path, sender),
            Msg::DiskInfoRead(generation, read) => self.disk_info_read(generation, read),
            Msg::PathResolved(generation, read) => self.path_resolved(generation, read, sender),
            Msg::PathCompleted(generation, read) => self.path_completed(generation, read),
            Msg::DeleteTarget(generation, trash) => self.delete_target(generation, trash),
            Msg::TargetChecked(generation, taken) => self.target_checked(generation, taken, sender),
            Msg::Made(pane, folder, result) => self.made(pane, folder, result, sender),
            Msg::PropsRead(generation, read) => self.props_read(generation, read, sender),
            Msg::EditRead(generation, read) => self.edit_read(generation, read),
            Msg::TextSaved(generation, result) => self.text_saved(generation, result),
            Msg::UsageTick(serial, snap) => self.on_usage_tick(serial, snap),
            Msg::UsageDone(serial, result) => self.on_usage_done(serial, result),
            Msg::UsageDisk(serial, used) => self.on_usage_disk(serial, used),
            Msg::UsageTimer(serial) => self.on_usage_timer(serial),
            Msg::UsageCancel(serial) => self.cancel_usage_serial(serial),
            Msg::UsageGo(pane, remember, follow) => self.usage_go(pane, remember, follow, &sender),
            Msg::SyncFiles(items) => self.spawn_transfer(items, Kind::Sync, &sender),
            Msg::DrivesChanged => self.refresh_drives(sender),
            Msg::DriveStatus(text) => self.status = text,
            Msg::Status(text) => self.status = text,
            Msg::DesktopPaste { mime, bytes, dest } => self.paste_desktop_files(&mime, &bytes, &dest, sender),
            Msg::FilmChecked { path, film } => self.film_checked(path, film, sender),
            Msg::WatchReady(pane, path, monitor) => self.watch_ready(pane, &path, monitor),
            Msg::MountVolume(pane, id) => {
                self.status = format!("Mounting {id}");
                let tx = sender.input_sender().clone();
                super::drives::mount_volume(&id, move |result| {
                    tx.emit(match result {
                        Ok(path) => Msg::Mount(pane, path),
                        Err(err) => Msg::DriveStatus(err),
                    })
                });
            }
            Msg::EjectVolume(id) => {
                let tx = sender.input_sender().clone();
                let name = id.clone();
                super::drives::eject_volume(&id, move |result| {
                    tx.emit(Msg::DriveStatus(released(&name, result)))
                });
            }
            Msg::Unmount(path, eject) => {
                let tx = sender.input_sender().clone();
                let name = path.display().to_string();
                let path_done = path.clone();
                super::drives::release(&path, eject, move |result| {
                    let ok = result.is_ok();
                    tx.emit(Msg::DriveStatus(released(&name, result)));
                    if ok {
                        tx.emit(Msg::ForgetMount(path_done));
                    }
                });
            }
            Msg::ForgetMount(path) => {
                self.shell.released.push(path);
                self.refresh_drives(sender);
            }
            Msg::MountClosed(generation) => {
                if self.mount_gen == generation {
                    self.mount_ui = None;
                }
            }
            Msg::MountFinished {
                generation,
                point,
                open,
                error,
            } => self.mount_finished(generation, point, open, error, sender),
            Msg::Smoke => self.run_smoke(sender),
            Msg::SmokeNet(step) => self.smoke_net(step, sender),
            Msg::DirChanged(pane, path) => self.reload_watched(pane, &path, sender),
            Msg::DirStamp(stamps) => self.apply_dir_stamps(stamps, sender),
            Msg::SearchFeed => self.show_search_feed(sender),
            Msg::MakeLink {
                symbolic,
                target,
                link,
            } => self.make_link(symbolic, target, link, sender),
            Msg::SumKind(kind) => self.begin_checksum(kind, sender),
            Msg::LinkMade(result) => self.link_made(result, sender),
            Msg::EncodePick { decode, codec } => self.begin_encode(decode, codec, sender),
        }
    }

    fn on_key(&mut self, key: Key, mods: ModifierType, sender: &ComponentSender<Self>) {
        if key == Key::F12
            && !mods.contains(ModifierType::CONTROL_MASK)
            && !mods.contains(ModifierType::ALT_MASK)
        {
            self.toggle_settings(sender);
            return;
        }
        if key == Key::F1
            && !mods.contains(ModifierType::CONTROL_MASK)
            && !mods.contains(ModifierType::ALT_MASK)
            && !mods.contains(ModifierType::SHIFT_MASK)
        {
            self.toggle_commands(sender);
            return;
        }
        let ctrl = mods.contains(ModifierType::CONTROL_MASK);
        let shift = mods.contains(ModifierType::SHIFT_MASK);
        let alt = mods.contains(ModifierType::ALT_MASK);
        // The path field keeps the pane you opened it from. Tab only completes that path.
        if self.path_focused() && matches!(key, Key::Tab | Key::ISO_Left_Tab) {
            if !ctrl && !alt && !shift {
                self.complete_focused_path();
            }
            return;
        }
        // Tab leaves the filter for the file list on the same side. An empty filter closes on the way out.
        if !ctrl && !alt && !shift && matches!(key, Key::Tab | Key::ISO_Left_Tab) {
            if let Some(index) = self.focused_filter() {
                self.state.active = PaneId::from_index(index);
                self.focus_list();
                return;
            }
        }
        if self.image.is_some() && !ctrl && !alt {
            match key {
                Key::Escape => self.close_image(),
                Key::s | Key::S => self.toggle_image_scale(sender),
                Key::Left | Key::KP_Left | Key::Up | Key::KP_Up => self.step_image(-1, sender),
                Key::Right | Key::KP_Right | Key::Down | Key::KP_Down => self.step_image(1, sender),
                _ => {}
            }
            return;
        }
        if ctrl && !shift && !alt && matches!(key, Key::s | Key::S) {
            if self.lister_editing() {
                self.save_lister(sender);
                return;
            }
            if self.shell.editing.get() {
                self.save_quick(sender);
                return;
            }
        }
        if self.lister.is_some() && !ctrl && !alt {
            match key {
                Key::Escape if self.lister_editing() => self.toggle_lister_edit(sender),
                Key::Escape => {
                    let _ = self.close_lister();
                }
                Key::_1 => self.lister_set_mode(ViewMode::Text, sender),
                Key::_2 => self.lister_set_mode(ViewMode::Binary, sender),
                Key::_3 => self.lister_set_mode(ViewMode::Hex, sender),
                Key::a | Key::A => self.set_charset(Charset::Ansi, sender),
                // S is ASCII/DOS in Total Commander. D does the same.
                Key::s | Key::S | Key::d | Key::D => self.set_charset(Charset::Ascii, sender),
                // j scrolls. Shift+J is pretty JSON.
                Key::J => self.set_charset(Charset::Json, sender),
                Key::F2 => self.lister_scroll(0, sender),
                Key::Down | Key::j => self.lister_scroll(64, sender),
                Key::Up | Key::k => self.lister_scroll(-64, sender),
                Key::Page_Down => self.lister_scroll(4096, sender),
                Key::Page_Up => self.lister_scroll(-4096, sender),
                _ => {}
            }
            return;
        }
        // Ctrl+Alt+Fn is taken by the virtual terminals.
        if ctrl && alt {
            return;
        }
        if self.audio_focused() && self.audio_focus_key(key, mods, sender) {
            return;
        }
        if ctrl {
            if let Some(slot) = drive_slot(key) {
                self.pick_drive(slot, sender);
                return;
            }
            match key {
                Key::a | Key::A if !shift => {
                    self.state.toggle_visible_marks();
                    self.touch(self.state.active);
                }
                Key::Up | Key::KP_Up if !shift && self.scroll_preview(-1) => {}
                Key::Down | Key::KP_Down if !shift && self.scroll_preview(1) => {}
                Key::Page_Up | Key::KP_Page_Up if !shift && self.scroll_preview(-4096) => {}
                Key::Page_Down | Key::KP_Page_Down if !shift && self.scroll_preview(4096) => {}
                Key::Home | Key::KP_Home if !shift && self.scroll_preview(0) => {}
                Key::c | Key::C if shift => self.copy_selected_paths(),
                Key::c | Key::C if self.preview_image_focused() => self.copy_preview_image(sender),
                Key::v | Key::V if !shift => self.paste_desktop(sender),
                Key::F1 if shift => self.toggle_thumbs(),
                Key::F3 => self.set_sort(rust_commander::listing::SortKey::Name),
                Key::F4 => self.set_sort(rust_commander::listing::SortKey::Ext),
                Key::F2 if shift => self.start_test(sender),
                Key::F5 if shift => self.start_pack(true, sender),
                Key::F5 => self.set_sort(rust_commander::listing::SortKey::Time),
                Key::F6 => self.set_sort(rust_commander::listing::SortKey::Size),
                Key::F7 if shift => self.ask_encode(sender),
                Key::F7 => self.set_sort(rust_commander::listing::SortKey::Attr),
                Key::Delete | Key::KP_Delete if shift => self.ask_shred(sender),
                Key::Delete | Key::KP_Delete => self.on_fkey(8, true, sender),
                Key::F9 if shift => self.start_verify(sender),
                Key::F9 => self.new_shell(sender),
                Key::s | Key::S => {
                    if shift {
                        self.open_search(sender);
                    } else {
                        self.filter_shortcut();
                    }
                }
                Key::h | Key::H => self.toggle_hidden(),
                Key::b | Key::B => self.compare_panels(shift),
                Key::i | Key::I if shift => self.compress_images(),
                Key::i | Key::I => self.show_disk_info(None, sender),
                Key::u | Key::U => self.toggle_usage(sender),
                // Ctrl held: U then R turns on follow. R alone does too.
                Key::r | Key::R => self.toggle_usage_follow(sender),
                Key::m | Key::M if shift => {
                    let tx = sender.input_sender().clone();
                    let button = self.shell.mount_button.clone();
                    shell::blink_then(button.upcast_ref(), move || {
                        tx.emit(Msg::Run(rust_commander::commands::Act::Mount))
                    });
                }
                Key::m | Key::M => self.audio_jump(sender),
                Key::Return | Key::KP_Enter => self.audio_open_external(),
                Key::p | Key::P if shift => self.audio_add(false, sender),
                Key::p | Key::P => self.audio_send(false, sender),
                Key::l | Key::L => self.focus_path(),
                Key::y | Key::Y => self.toggle_syntax(),
                Key::t | Key::T => self.open_new_tab(sender),
                Key::w | Key::W => {
                    if self.shell_has_focus() {
                        self.close_current_shell();
                    } else {
                        self.close_active_tab();
                    }
                }
                Key::d | Key::D if self.lister_editing() => self.discard_lister(sender),
                Key::d | Key::D if self.shell.editing.get() => self.discard_quick(sender),
                Key::d | Key::D => self.toggle_hotlist(sender),
                Key::e | Key::E if self.lister.is_some() => {
                    if !self.lister_editing() {
                        self.start_lister_edit(sender);
                    }
                }
                Key::e | Key::E if self.state.quick_view && !self.shell.editing.get() => {
                    self.toggle_quick_edit(sender);
                }
                Key::q | Key::Q if shift => {
                    if self.audio_alive() {
                        self.audio_close(sender);
                    } else {
                        self.status = "No music is playing".into();
                    }
                }
                Key::q | Key::Q => self.toggle_quick_view(sender),
                Key::Tab | Key::ISO_Left_Tab if self.shell_has_focus() => self.focus_across_shell(),
                Key::Tab | Key::ISO_Left_Tab => {
                    let id = self.state.active;
                    self.state.next_tab(id, shift);
                    self.touch(id);
                    self.note_preview_target();
                }
                Key::Left | Key::KP_Left if self.state.active == PaneId::Right => {
                    self.show_active_on_other(sender)
                }
                Key::Right | Key::KP_Right if self.state.active == PaneId::Left => {
                    self.show_active_on_other(sender)
                }
                _ => {}
            }
            return;
        }
        if alt {
            if let Some(slot) = drive_slot(key) {
                self.show_shell_index(slot, sender);
                return;
            }
            match key {
                Key::c | Key::C if shift => self.copy_panel_dir(),
                Key::Return | Key::KP_Enter => self.show_properties(sender),
                Key::F1 => self.show_places(PaneId::Left, sender),
                Key::F2 => self.show_places(PaneId::Right, sender),
                Key::F3 => self.open_external(true),
                Key::p | Key::P if !shift => self.start_pack(false, sender),
                Key::F5 => self.start_pack(false, sender),
                Key::F9 if shift => self.begin_unpack(false, sender),
                Key::F9 => self.begin_unpack(true, sender),
                Key::Left => self.history(true, sender),
                Key::Right => self.history(false, sender),
                _ => {}
            }
            return;
        }
        if let Some(sign) = shift_arrow(key, mods) {
            self.mark_and_move(sign * self.row_step(false));
            return;
        }
        match key {
            Key::plus | Key::KP_Add => self.ask_pattern(true),
            Key::minus | Key::KP_Subtract => self.ask_pattern(false),
            Key::F2 => self.refresh_active(sender),
            Key::F3 => self.open_viewer(sender),
            Key::F4 => self.on_fkey(4, shift, sender),
            Key::F5 => self.on_fkey(5, shift, sender),
            Key::F6 => self.on_fkey(6, shift, sender),
            Key::F7 if shift => self.ask_link(sender),
            Key::F7 => self.on_fkey(7, false, sender),
            Key::F8 | Key::Delete => self.on_fkey(8, shift, sender),
            Key::F9 if shift => self.ask_checksum(sender),
            Key::F9 => self.toggle_panel_terminal(sender),
            Key::ISO_Left_Tab | Key::Tab if self.shell.editing.get() => {}
            Key::ISO_Left_Tab | Key::Tab if self.audio_alive() && !self.state.panel_terminal => {
                self.audio_tab(key == Key::ISO_Left_Tab || shift);
            }
            Key::ISO_Left_Tab | Key::Tab if self.state.quick_view => {}
            Key::ISO_Left_Tab | Key::Tab if self.state.panel_terminal => self.focus_across_shell(),
            Key::ISO_Left_Tab | Key::Tab => {
                self.state.active = self.state.active.other();
                self.note_preview_target();
                self.focus_list();
            }
            Key::Insert => {
                let index = self.state.tab(self.state.active).cursor;
                self.state.toggle_mark();
                self.paint_mark(self.state.active, index);
                self.focus_list();
            }
            Key::AudioPlay | Key::AudioPause if self.audio_alive() => self.audio_toggle(sender),
            Key::AudioStop if self.audio_alive() => self.audio_stop(),
            Key::AudioNext if self.audio_alive() => self.audio_next(sender),
            Key::AudioPrev if self.audio_alive() => self.audio_prev(sender),
            Key::space | Key::KP_Space => {
                let index = self.state.tab(self.state.active).cursor;
                self.state.toggle_mark_stay();
                self.paint_mark(self.state.active, index);
                self.focus_list();
            }
            Key::Back => self.history(true, sender),
            Key::BackSpace => self.go_up(sender),
            Key::Return => self.activate_cursor(sender),
            Key::Left | Key::KP_Left if self.thumbs_shown() => self.move_list(-1),
            Key::Right | Key::KP_Right if self.thumbs_shown() => self.move_list(1),
            Key::Left | Key::KP_Left if self.state.quick_view => self.step_quick_image(-1),
            Key::Right | Key::KP_Right if self.state.quick_view => self.step_quick_image(1),
            Key::Up | Key::KP_Up => self.move_list(-self.row_step(false)),
            Key::Down | Key::KP_Down => self.move_list(self.row_step(false)),
            Key::Page_Up | Key::KP_Page_Up => self.move_list(-self.row_step(true)),
            Key::Page_Down | Key::KP_Page_Down => self.move_list(self.row_step(true)),
            Key::Home | Key::KP_Home => {
                self.state.set_cursor(0);
                self.focus_list();
            }
            Key::End | Key::KP_End => {
                self.state.set_cursor(usize::MAX);
                self.focus_list();
            }
            Key::l | Key::L if self.state.quick_view && self.cursor_is_image() => self.rotate_quick_image(false),
            Key::r | Key::R if self.state.quick_view && self.cursor_is_image() => self.rotate_quick_image(true),
            Key::a | Key::A if self.state.quick_view => self.set_charset(Charset::Ansi, sender),
            Key::j | Key::J if self.state.quick_view => self.set_charset(Charset::Json, sender),
            Key::s | Key::S if self.state.quick_view && self.cursor_is_image() => {
                self.toggle_quick_scale()
            }
            Key::s | Key::S | Key::d | Key::D if self.state.quick_view => {
                self.set_charset(Charset::Ascii, sender)
            }
            Key::Escape if self.path_focused() => self.cancel_path_edit(),
            Key::Escape if self.shell.editing.get() => {
                self.leave_quick_edit(sender);
            }
            Key::Escape if self.usage_scanning(self.state.active.index()) => {
                self.cancel_usage(self.state.active.index());
            }
            Key::Escape => self.dismiss(),
            _ => {}
        }
    }

    fn on_fkey(&mut self, n: u8, shift: bool, sender: &ComponentSender<Self>) {
        if matches!(n, 4 | 5 | 6 | 7 | 8) && self.hold_archive() {
            return;
        }
        let tx = sender.input_sender().clone();
        match n {
            2 => self.refresh_active(sender),
            3 => self.open_viewer(sender),
            12 => self.toggle_settings(sender),
            4 if shift => {
                self.ask = Some(Ask::CreateFile);
                self.ask_text("New file", "", tx);
            }
            4 => self.open_external(false),
            5 if shift => {
                let Some(src) = self.cursor_path() else {
                    self.status = "Place the cursor on the item you want to copy under a new name.".into();
                    return;
                };
                self.ask = Some(Ask::CopyAs(src));
                let name = self.current_name().unwrap_or_default();
                self.ask_text(&format!("Copy {name} as"), &name, tx);
            }
            5 => {
                let sources = self.state.selected_paths(self.state.active);
                if sources.is_empty() {
                    self.status = "Select a file or folder to copy. Use Space to mark several items.".into();
                    return;
                }
                self.ask = Some(Ask::Copy(sources.clone()));
                let dest = self
                    .state
                    .tab(self.state.active.other())
                    .path
                    .display()
                    .to_string();
                self.ask_text(&format!("Copy {} to", describe(&sources)), &dest, tx);
            }
            6 if shift => {
                let Some(src) = self.cursor_path() else {
                    self.status = "Place the cursor on the item you want to rename.".into();
                    return;
                };
                self.ask = Some(Ask::Rename(src));
                let name = self.current_name().unwrap_or_default();
                self.ask_text(&format!("Rename {name} to"), &name, tx);
            }
            6 => {
                let sources = self.state.selected_paths(self.state.active);
                if sources.is_empty() {
                    self.status = "Select a file or folder to move. Use Space to mark several items.".into();
                    return;
                }
                self.ask = Some(Ask::Move(sources.clone()));
                let dest = self
                    .state
                    .tab(self.state.active.other())
                    .path
                    .display()
                    .to_string();
                self.ask_text(&format!("Move {} to", describe(&sources)), &dest, tx);
            }
            7 => {
                self.ask = Some(Ask::Mkdir);
                self.ask_text("New folder", "", tx);
            }
            8 => {
                let paths = self.state.selected_paths(self.state.active);
                let what = match paths.as_slice() {
                    [] => {
                        self.status = "Select a file or folder to delete first.".into();
                        return;
                    }
                    [one] => one
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    many => format!("{} items", many.len()),
                };
                self.ask_delete(paths, what, shift, sender);
            }
            _ => {}
        }
    }

    fn on_submit(&mut self, text: &str, sender: &ComponentSender<Self>) {
        let text = text.to_string();
        let ask = self.ask.take();
        self.close_dialog();
        match ask {
            Some(Ask::Pattern(mark)) => {
                if text.is_empty() {
                    self.status = "Enter a file pattern".into();
                    return;
                }
                let count = self.state.mark_pattern(&text, mark);
                self.touch(self.state.active);
                let action = if mark { "Marked" } else { "Unmarked" };
                self.status = format!("{action} {count} {}", if count == 1 { "file" } else { "files" });
            }
            Some(Ask::Copy(sources)) => {
                let items = jobs::items_into(sources, &self.target_dir(&text));
                self.spawn_transfer(items, Kind::Copy, sender);
            }
            Some(Ask::Move(sources)) => {
                let items = jobs::items_into(sources, &self.target_dir(&text));
                self.spawn_transfer(items, Kind::Move, sender);
            }
            Some(Ask::CopyAs(src)) => {
                // "." or ".." would merge the copy into an existing folder.
                if let Err(err) = ops::check_name(text.trim()) {
                    self.status = format!("Can’t copy under this name: {err}");
                } else {
                    let dest = src.parent().unwrap_or(Path::new(".")).join(text.trim());
                    self.spawn_transfer(vec![(src, dest)], Kind::Copy, sender);
                }
            }
            Some(Ask::Rename(path)) => {
                let name = text.trim().to_string();
                self.made_in_background(sender, move || {
                    ops::rename_in_place(&path, &name)
                        .map(|_| ())
                        .map_err(|err| (None, format!("Couldn’t rename {} to “{name}”: {err}", path.display())))
                });
            }
            Some(Ask::Mkdir) => {
                let parent = self.state.tab(self.state.active).path.clone();
                let name = text.trim().to_string();
                self.made_in_background(sender, move || match ops::make_dir(&parent, &name) {
                    Ok(path) => {
                        rust_commander::log::info(&format!("mkdir {}", path.display()));
                        Ok(())
                    }
                    Err(err) => {
                        rust_commander::log::error(&format!("mkdir {name}: {err}"));
                        Err((Some("New folder"), format!("Could not create {name} in {}: {err}", parent.display())))
                    }
                });
            }
            Some(Ask::CreateFile) => {
                let parent = self.state.tab(self.state.active).path.clone();
                let name = text.trim().to_string();
                self.made_in_background(sender, move || match ops::make_file(&parent, &name) {
                    Ok(path) => {
                        rust_commander::log::info(&format!("create {}", path.display()));
                        Ok(())
                    }
                    Err(err) => {
                        rust_commander::log::error(&format!("create {name}: {err}"));
                        Err((Some("New file"), format!("Couldn’t create “{name}” in {}: {err}", parent.display())))
                    }
                });
            }
            Some(Ask::Trash(paths)) => self.spawn_delete(paths, false, sender),
            Some(Ask::Permanent(paths)) => self.spawn_delete(paths, true, sender),
            Some(Ask::Shred(paths)) => self.spawn_shred(paths, sender),
            Some(Ask::Password) => self.retry_password(text, sender),
            Some(Ask::Overwrite) => self.confirm_overwrite(sender),
            None => {}
        }
    }

    fn on_listed(
        &mut self,
        pane: usize,
        tab: usize,
        token: u64,
        result: Result<Vec<Entry>, String>,
        stamp: Option<std::time::SystemTime>,
    ) {
        // Timed out or replaced loads have left `loads`, so their late answer is dropped here.
        let Some(at) = self.loads.iter().position(|(live, _)| *live == token) else {
            return;
        };
        self.loads.remove(at).1.store(true, Ordering::Relaxed);
        let id = PaneId::from_index(pane);
        match result {
            Ok(entries) => {
                if self.state.apply_listing(id, tab, token, entries) {
                    self.usage_after_listing(pane);
                    if let Some(stamp) = stamp {
                        self.remember_dir(pane, tab, stamp);
                    }
                    self.drop_filter_box(id);
                    self.touch(id);
                    if let Some((target_id, target_tab, target_token, name)) =
                        self.search_target.take()
                    {
                        if (id, tab, token) == (target_id, target_tab, target_token) {
                            self.point_at(id, &name);
                            self.focus_list();
                        } else if id != target_id || tab != target_tab {
                            self.search_target = Some((target_id, target_tab, target_token, name));
                        }
                    }
                    if self.state.quick_view && id == self.state.active {
                        self.state.preview_gen = self.state.preview_gen.wrapping_add(1);
                    }
                }
            }
            Err(err) => {
                self.state.cancel_load(id, token);
                rust_commander::log::error(&format!("list pane={pane}: {err}"));
                self.status = self.unreachable_note(&err).unwrap_or_else(|| format!("Couldn’t open folder: {err}"));
            }
        }
    }

    fn paint_wait(&mut self) {
        row::set_dot_spin(&self.shell.wait, self.lister_wait || self.archive_wait || self.edit_wait.is_some() || self.disk_wait.is_some()
            || self.path_wait.is_some() || self.delete_wait.is_some() || self.target_wait.is_some() || self.props_wait.is_some()
            || self.save_wait.is_some());
    }

    fn spawn_load(
        &mut self,
        sender: &ComponentSender<Self>,
        id: PaneId,
        tab: usize,
        path: PathBuf,
        token: u64,
    ) {
        rust_commander::log::info(&format!("read {}", path.display()));
        let tx = sender.input_sender().clone();
        let pane = id.index();
        // Stop only loads that no tab waits for. A load for another tab keeps going.
        let state = &self.state;
        self.loads.retain(|(live, stop)| {
            let wanted = [PaneId::Left, PaneId::Right]
                .iter()
                .any(|&id| state.pane(id).tabs.iter().any(|tab| tab.token == *live));
            if !wanted {
                stop.store(true, Ordering::Relaxed);
            }
            wanted
        });
        let stop = Arc::new(AtomicBool::new(false));
        self.loads.push((token, Arc::clone(&stop)));
        let seen = Arc::new(AtomicU64::new(0));
        watch_load(&tx, pane, tab, token, &path, &stop, &seen);
        std::thread::spawn(move || {
            // Taken before the names, so a file that arrives during the read shows up on the next check.
            let stamp = std::fs::metadata(&path).and_then(|meta| meta.modified()).ok();
            let result = rust_commander::listing::read_dir_while(&path, || {
                seen.fetch_add(1, Ordering::Relaxed);
                stop.load(Ordering::Relaxed)
            });
            if result
                .as_ref()
                .is_err_and(|err| err.kind() == std::io::ErrorKind::Interrupted)
                && stop.load(Ordering::Relaxed)
            {
                return;
            }
            tx.emit(Msg::Listed(
                pane,
                tab,
                token,
                result.map_err(|e| format!("{}: {e}", path.display())),
                stamp,
            ));
        });
    }

    fn cursor_path(&self) -> Option<PathBuf> {
        if self.inside_archive() {
            return None;
        }
        let id = self.state.active;
        let entry = self
            .state
            .cursor_entry(id)
            .filter(|entry| entry.name.as_ref() != "..")?;
        Some(rust_commander::listing::entry_path(
            &self.state.tab(id).path,
            entry,
        ))
    }

    // A relative target is taken from the active folder, not from the process working directory.
    fn target_dir(&self, text: &str) -> PathBuf {
        let text = text.trim();
        let typed = if text == "~" {
            home_dir()
        } else if let Some(rest) = text.strip_prefix("~/") {
            home_dir().join(rest)
        } else {
            PathBuf::from(text)
        };
        self.state.tab(self.state.active).path.join(typed)
    }

    fn refresh_active(&mut self, sender: &ComponentSender<Self>) {
        if self.inside_archive() {
            self.open_archive(sender, false);
            return;
        }
        let id = self.state.active;
        let (path, token) = self.state.refresh(id);
        let tab = self.state.pane(id).active;
        self.spawn_load(sender, id, tab, path, token);
        self.usage_after_refresh(id.index(), sender);
    }

    fn inside_archive(&self) -> bool {
        self.state.tab(self.state.active).packed.is_some()
    }

    fn paint_held_keys(&self) {
        let on = !self.inside_archive();
        for button in &self.shell.f_held {
            if button.is_sensitive() != on {
                button.set_sensitive(on);
            }
        }
    }

    fn hold_archive(&mut self) -> bool {
        if self.inside_archive() {
            self.status = "Inside an archive. F3 views a file. Alt+F9 unpacks.".into();
            true
        } else {
            false
        }
    }

    fn open_archive(&mut self, sender: &ComponentSender<Self>, fresh: bool) {
        if self.archive_wait || self.list_wait.is_some() || self.job.is_some() {
            self.status = "Wait for the current operation to finish before opening another archive.".into();
            return;
        }
        let id = self.state.active;
        let (file, prefix, aim, readme) = if fresh {
            let Some(file) = self.file_under_cursor() else { return };
            if rust_commander::archive::is_seven_zip(&file) && self.seven_zip().is_none() {
                self.status = rust_commander::pack::SEVEN_ZIP_UNPACK.into();
                return;
            }
            (file, String::new(), None, true)
        } else {
            let (file, prefix) = {
                let Some(packed) = self.state.tab(id).packed.as_ref() else { return };
                (packed.file.clone(), packed.prefix.clone())
            };
            let aim = self
                .state
                .cursor_entry(id)
                .filter(|entry| entry.name.as_ref() != "..")
                .map(|entry| entry.name.to_string());
            (file, prefix, aim, false)
        };
        if rust_commander::archive::is_seven_zip(&file) && self.seven_zip().is_none() {
            self.status = rust_commander::pack::SEVEN_ZIP_UNPACK.into();
            return;
        }
        let token = self.state.tab(id).token;
        self.browse_gen = self.browse_gen.wrapping_add(1);
        let generation = self.browse_gen;
        let cancel = Arc::new(AtomicBool::new(false));
        if let Some(old) = self.browse_wait.take() {
            old.cancel.store(true, Ordering::Relaxed);
        }
        self.browse_wait = Some(BrowseWait { generation, pane: id, token, file: file.clone(), prefix, aim, readme, cancel: Arc::clone(&cancel) });
        self.status = "Reading archive".into();
        self.archive_wait = true;
        self.paint_wait();
        let seven = self.seven_zip();
        let tx = sender.input_sender().clone();
        std::thread::spawn(move || {
            let result = if rust_commander::archive::is_seven_zip(&file) {
                rust_commander::archive::list_seven(&file, None, seven.as_deref(), &cancel)
            } else {
                rust_commander::archive::list_until(&file, None, &cancel)
            };
            tx.emit(Msg::BrowseListed(generation, result.map_err(|err| err.to_string())));
        });
    }

    fn on_browse_listed(&mut self, generation: u64, result: Result<rust_commander::archive::Listed, String>) {
        let Some(wait) = self.browse_wait.take() else { return };
        if wait.generation != generation {
            self.browse_wait = Some(wait);
            return;
        }
        self.archive_wait = false;
        self.paint_wait();
        let listed = match result {
            Ok(listed) => listed,
            Err(err) => {
                self.status = format!("Couldn’t open archive {}: {err}", wait.file.display());
                return;
            }
        };
        let empty = listed.members.is_empty();
        let needs_password = listed.needs_password;
        let opened = self.state.show_archive(wait.pane, wait.token, wait.file, listed.members, wait.prefix, wait.aim, wait.readme);
        if !opened {
            return;
        }
        if wait.readme {
            self.drop_filter_box(wait.pane);
        }
        if empty {
            self.status = "Archive is empty".into();
        } else if needs_password {
            self.status = "Encrypted files are hidden".into();
        } else if self.status == "Reading archive" {
            self.status.clear();
        }
        self.touch(wait.pane);
        if self.state.quick_view && self.state.active == wait.pane {
            self.state.preview_gen = self.state.preview_gen.wrapping_add(1);
        }
    }

    fn activate_archive(&mut self, sender: &ComponentSender<Self>) {
        let id = self.state.active;
        let Some(entry) = self.state.cursor_entry(id).cloned() else { return };
        if entry.name.as_ref() == ".." {
            self.climb_or_leave(sender);
            return;
        }
        if entry.is_dir() {
            if self.state.open_archive_dir(id, entry.name.as_ref()) {
                self.drop_filter_box(id);
                self.touch(id);
                self.note_preview_target();
            }
            return;
        }
        if rust_commander::archive::can_browse(Path::new(entry.name.as_ref())) {
            self.status = "Unpack to open an archive inside".into();
            return;
        }
        self.open_member(sender);
    }

    fn climb_or_leave(&mut self, sender: &ComponentSender<Self>) {
        let id = self.state.active;
        match self.state.climb_archive(id) {
            Some(true) => {
                self.drop_filter_box(id);
                self.touch(id);
                self.note_preview_target();
            }
            Some(false) => self.leave_archive(sender),
            None => {}
        }
    }

    fn leave_archive(&mut self, sender: &ComponentSender<Self>) {
        let id = self.state.active;
        if !self.state.close_archive(id) {
            return;
        }
        self.touch(id);
        let (path, token) = self.state.refresh(id);
        let tab_index = self.state.pane(id).active;
        self.spawn_load(sender, id, tab_index, path, token);
    }

    fn go_up(&mut self, sender: &ComponentSender<Self>) {
        if self.inside_archive() {
            self.climb_or_leave(sender);
            return;
        }
        let Some((id, path, token)) = self.state.up() else {
            return;
        };
        let tab = self.state.pane(id).active;
        self.spawn_load(sender, id, tab, path, token);
    }

    fn activate_cursor(&mut self, sender: &ComponentSender<Self>) {
        if self.state.tab(self.state.active).feed {
            self.open_feed_hit(sender);
            return;
        }
        if self.inside_archive() {
            self.activate_archive(sender);
            return;
        }
        if self
            .file_under_cursor()
            .is_some_and(|path| jobs::is_check_file(&path))
        {
            self.start_verify(sender);
            return;
        }
        if self.file_under_cursor().is_some_and(|path| rust_commander::archive::can_browse(&path)) {
            self.open_archive(sender, true);
            return;
        }
        // A song plays in the built-in player. Ctrl+Enter is the way to the external one.
        if self.audio_enter(sender) {
            return;
        }
        if let Some((id, path, token)) = self.state.enter() {
            let tab = self.state.pane(id).active;
            self.spawn_load(sender, id, tab, path, token);
        } else {
            // The default player takes over, so the built-in one steps aside.
            self.audio_pause_for_external();
            self.open_external(true);
        }
    }

    fn history(&mut self, back: bool, sender: &ComponentSender<Self>) {
        if back && self.inside_archive() {
            self.climb_or_leave(sender);
            return;
        }
        let id = self.state.active;
        let step = if back {
            self.state.go_back(id)
        } else {
            self.state.go_forward(id)
        };
        if let Some((path, token)) = step {
            let tab = self.state.pane(id).active;
            self.spawn_load(sender, id, tab, path, token);
        }
    }

    fn open_new_tab(&mut self, sender: &ComponentSender<Self>) {
        let id = self.state.active;
        let (tab, path, token) = self.state.new_tab(id);
        self.touch(id);
        self.spawn_load(sender, id, tab, path, token);
    }

    fn close_active_tab(&mut self) {
        let id = self.state.active;
        let count = self.state.pane(id).tabs.len();
        let closed = self.state.pane(id).active;
        self.state.close_tab(id);
        if self.state.pane(id).tabs.len() < count {
            self.usage_after_close_tab(id.index(), closed);
        }
        self.touch(id);
    }

    fn set_sort(&mut self, key: rust_commander::listing::SortKey) {
        let id = self.state.active;
        let pane = self.state.pane_mut(id);
        if pane.sort == key {
            pane.ascending = !pane.ascending;
        } else {
            pane.sort = key;
            pane.ascending = true;
        }
        self.cfg.sort = self.state.pane(id).sort.as_config().into();
        self.save_settings();
        self.touch(id);
        self.show_sort_indicator();
    }

    fn show_sort_indicator(&self) {
        let keys = [
            rust_commander::listing::SortKey::Name,
            rust_commander::listing::SortKey::Ext,
            rust_commander::listing::SortKey::Size,
            rust_commander::listing::SortKey::Time,
            rust_commander::listing::SortKey::Attr,
        ];
        let titles = ["Name", "Ext", "Size", "Date", "Attr"];
        for (i, pane) in self.shell.panes.iter().enumerate() {
            let sort = self.state.panes[i].sort;
            let arrow = if self.state.panes[i].ascending {
                "↑"
            } else {
                "↓"
            };
            let cols = pane.list.columns();
            let mut data = 0;
            for col_i in 0..cols.n_items() {
                let Some(col) = cols
                    .item(col_i)
                    .and_then(|obj| obj.downcast::<gtk::ColumnViewColumn>().ok())
                else {
                    continue;
                };
                if col.title().map(|title| title.is_empty()).unwrap_or(true) {
                    continue;
                }
                let Some(title) = titles.get(data) else {
                    continue;
                };
                let text = if keys[data] == sort {
                    format!("{title} {arrow}")
                } else {
                    (*title).to_string()
                };
                data += 1;
                if col.title().as_deref() != Some(text.as_str()) {
                    col.set_title(Some(&text));
                }
            }
        }
    }

    fn current_name(&self) -> Option<String> {
        self.state
            .cursor_entry(self.state.active)
            .map(|e| e.name.to_string())
    }

    fn open_external(&mut self, viewer: bool) {
        if self.hold_archive() {
            return;
        }
        let Some(path) = self.file_under_cursor().or_else(|| {
            self.state.cursor_entry(self.state.active).map(|e| {
                rust_commander::listing::entry_path(&self.state.tab(self.state.active).path, e)
            })
        }) else {
            self.status = "Select a file to open first.".into();
            return;
        };
        if viewer && self.cfg.viewer.trim().is_empty() {
            // The type lookup reads the file, which can stall on a dead mount.
            let tx = self.tx.clone();
            std::thread::spawn(move || {
                if let Err(err) = launch_default(&path) {
                    rust_commander::log::error(&err);
                    tx.emit(Msg::Status(format!("Couldn’t open {}: {err}", path.display())));
                }
            });
            return;
        }
        let argv = if viewer {
            rust_commander::external::viewer_argv(&self.cfg.viewer, &path)
        } else {
            rust_commander::external::editor_argv(
                &self.cfg.editor,
                std::env::var("EDITOR").ok().as_deref(),
                &path,
            )
        };
        if argv.is_empty() {
            self.status = if viewer {
                "No viewer found. Set a default application for this file type.".into()
            } else {
                "No editor found. Choose an editor in Settings (F12).".into()
            };
            return;
        }
        if let Err(err) = spawn_argv(&argv) {
            rust_commander::log::error(&err);
            self.status = if viewer { format!("Couldn’t open {}: {err}", path.display()) } else { format!("{err}. Check the editor in Settings (F12).") };
        }
    }

    fn show_places(&mut self, id: PaneId, sender: &ComponentSender<Self>) {
        let tx = sender.input_sender().clone();
        let pane = id.index();
        let places = rust_commander::places::places(&home_dir(), &self.cfg.bookmarks);
        self.close_dialog();
        let win = gtk::Window::new();
        win.set_title(Some(if pane == 0 {
            "Left places"
        } else {
            "Right places"
        }));
        win.set_modal(true);
        win.set_transient_for(Some(&self.shell.window));
        win.set_default_width(420);
        win.set_default_height(360);
        let list = gtk::Box::new(gtk::Orientation::Vertical, 4);
        list.set_margin_all(8);
        for (label, path) in places {
            let button = gtk::Button::with_label(&format!("{label}  {}", path.display()));
            button.set_halign(gtk::Align::Start);
            let tx = tx.clone();
            shell::on_click(&button, move || {
                tx.emit(Msg::PickPlace(pane, path.clone()));
            });
            list.append(&button);
        }
        let scroll = gtk::ScrolledWindow::new();
        scroll.set_child(Some(&list));
        win.set_child(Some(&scroll));
        let win_esc = win.clone();
        shell::on_escape(&win, move || win_esc.close());
        win.present();
        self.dialog = Some(win);
    }

    fn toggle_hotlist(&mut self, sender: &ComponentSender<Self>) {
        if self.hot.is_some() {
            self.close_hot();
            return;
        }
        self.hot_pane = self.state.active;
        self.hot_stack = vec![None];
        if let Err(err) = config::reload_bookmarks(&mut self.cfg) {
            self.status = format!("Couldn’t refresh bookmarks from {}: {err}", config::config_path().display());
        }
        self.present_hot(sender);
    }

    fn present_hot(&mut self, sender: &ComponentSender<Self>) {
        if let Some(win) = self.hot.take() {
            win.close();
        }
        let view = self.hot_stack.last().copied().flatten();
        let current = self.state.tab(self.hot_pane).path.clone();
        let win = super::hotlist::popup(
            &self.shell.window,
            &self.cfg.bookmarks,
            view,
            &current,
            sender.input_sender(),
        );
        win.present();
        self.hot = Some(win);
    }

    fn close_hot(&mut self) {
        self.hot_stack.clear();
        if let Some(win) = self.hot.take() {
            win.close();
        }
        self.state.active = self.hot_pane;
        self.focus_list();
    }

    fn hot_back(&mut self, sender: &ComponentSender<Self>) {
        self.hot_stack.pop();
        if self.hot_stack.is_empty() {
            self.close_hot();
        } else {
            self.present_hot(sender);
        }
    }

    fn hot_menu(&mut self, index: usize, sender: &ComponentSender<Self>) {
        self.hot_stack.push(Some(index));
        self.present_hot(sender);
    }

    fn hot_go(&mut self, index: usize, sender: &ComponentSender<Self>) {
        let Some(mark) = self.cfg.bookmarks.get(index).cloned() else {
            return;
        };
        if !rust_commander::hotlist::is_dir(&mark) || mark.path.as_os_str().is_empty() {
            return;
        }
        let source = self.hot_pane;
        let target = mark.target.clone();
        let path = mark.path.clone();
        self.state.active = source;
        self.close_hot();
        let token = self.state.navigate(source, path.clone(), true);
        let tab = self.state.pane(source).active;
        self.spawn_load(sender, source, tab, path, token);
        if !target.as_os_str().is_empty() {
            let other = source.other();
            let token = self.state.navigate(other, target.clone(), true);
            let tab = self.state.pane(other).active;
            self.spawn_load(sender, other, tab, target, token);
        }
        self.focus_list();
    }

    fn hot_add(&mut self, sender: &ComponentSender<Self>) {
        let path = self.state.tab(self.state.active).path.clone();
        if rust_commander::hotlist::dir_index(&self.cfg.bookmarks, &path).is_some() {
            return;
        }
        let title = path
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        let path_text = path.display().to_string();
        self.close_dialog();
        let win = super::hotlist::add_dialog(
            &self.shell.window,
            &title,
            &path_text,
            sender.input_sender(),
        );
        win.present();
        self.dialog = Some(win);
    }

    fn hot_added(
        &mut self,
        title: String,
        path: String,
        with_target: bool,
        sender: &ComponentSender<Self>,
    ) {
        self.close_dialog();
        let title = title.trim().to_string();
        let path = PathBuf::from(path.trim());
        if title.is_empty() || path.as_os_str().is_empty() {
            return;
        }
        let target = if with_target {
            self.state.tab(self.state.active.other()).path.clone()
        } else {
            std::path::PathBuf::new()
        };
        self.cfg.bookmarks.push(Bookmark {
            name: title,
            path,
            target,
            kind: String::new(),
        });
        self.save_settings();
        if self.hot_stack.is_empty() {
            self.hot_stack = vec![None];
        }
        self.present_hot(sender);
    }

    fn hot_remove(&mut self, sender: &ComponentSender<Self>) {
        let path = self.state.tab(self.state.active).path.clone();
        let Some(index) = rust_commander::hotlist::dir_index(&self.cfg.bookmarks, &path) else {
            return;
        };
        self.cfg.bookmarks.remove(index);
        self.save_settings();
        for slot in &mut self.hot_stack {
            if let Some(i) = slot {
                if *i == index {
                    *slot = None;
                } else if *i > index {
                    *i -= 1;
                }
            }
        }
        if self.hot.is_some() {
            self.present_hot(sender);
        }
    }

    fn hot_configure(&mut self, sender: &ComponentSender<Self>) {
        self.close_hot();
        self.close_dialog();
        let win = super::hotlist::configure(
            &self.shell.window,
            self.cfg.bookmarks.clone(),
            sender.input_sender(),
        );
        win.present();
        self.dialog = Some(win);
    }

    fn hot_stored(&mut self, marks: Vec<Bookmark>) {
        self.cfg.bookmarks = marks;
        self.save_settings();
        self.close_dialog();
    }

    fn sync(&mut self) {
        SYNCING.store(true, Ordering::Relaxed);
        if self.state.panel_terminal {
            self.layout_shells();
        }
        self.restamp_shells();
        let mut pending: [Option<Vec<Entry>>; 2] = [None, None];
        // First sync only paints the accent. A later focus change blinks that border, then it stays.
        // That includes the keys coming back from the player, when no list had the accent.
        let focused_before = self.accent_painted;
        for pane in 0..2 {
            let id = PaneId::from_index(pane);
            let active = self.state.active == id;
            let show_terminal = self.state.panel_terminal && self.shell.shell_pane == Some(pane);
            let show_preview = self.state.quick_view && !active && !show_terminal;
            let path = self.state.location(id);
            let cursor = self.state.tab(id).cursor;
            let filter_on = !self.state.pane(id).filter.is_empty();
            let tab_titles: Vec<String> = self
                .state
                .pane(id)
                .tabs
                .iter()
                .map(|t| {
                    let shown = t.packed.as_ref().map(|packed| packed.file.as_path()).unwrap_or(t.path.as_path());
                    shown
                        .file_name()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "/".into())
                })
                .collect();
            let tab_active = self.state.pane(id).active;
            self.paint_archive_column(pane);
            let pane_dirty = self.dirty[pane];
            let usage = self.usage_modes[pane]
                .as_ref()
                .filter(|_| self.state.tab(id).packed.is_none() && !self.state.tab(id).feed)
                .filter(|held| held.tab == tab_active && held.view.path == self.state.tab(id).path)
                .map(|held| &held.view);
            let ui = &self.shell.panes[pane];
            if ui.usage_col.is_visible() != usage.is_some() {
                ui.usage_col.set_visible(usage.is_some());
            }
            row::set_loading(
                &ui.list,
                self.loads
                    .iter()
                    .any(|(live, _)| *live == self.state.tab(id).token),
            );
            // While the small player has the keys, no list looks like the one they go to.
            let class = if active && !self.audio_focused() {
                "pane-active"
            } else {
                "pane"
            };
            if !ui.frame.has_css_class(class) {
                ui.frame.set_css_classes(&[class]);
                if class == "pane-active" && focused_before {
                    shell::blink_frame(&ui.frame, pane, true);
                }
            }
            if !self.focus_inside(&ui.path) && ui.path.text().as_str() != path {
                ui.path.set_text(&path);
            }
            let show_filter = filter_on
                || ui.filter.has_focus()
                || gtk::prelude::WidgetExt::is_visible(&ui.filter);
            if gtk::prelude::WidgetExt::is_visible(&ui.filter) != show_filter {
                ui.filter.set_visible(show_filter);
            }
            let page = if show_terminal {
                "terminal"
            } else if show_preview {
                "preview"
            } else if self.state.pane(id).thumbs {
                "thumbs"
            } else {
                "list"
            };
            let switched = ui.stack.visible_child_name().as_deref() != Some(page);
            if switched {
                ui.stack.set_visible_child_name(page);
            }
            if show_preview && !self.shell.editing.get() {
                let (syntax, name) = self.preview_syntax();
                if let Some(rev) = view::show_slot(
                    ui,
                    &self.preview,
                    self.preview_shown[pane],
                    self.quick_fit,
                    syntax,
                    &name,
                ) {
                    self.preview_shown[pane] = rev;
                }
                self.paint_audio();
            }
            let labels = tab_labels(&tab_titles, tab_active);
            if tabs_current(&ui.tabs) != labels {
                rust_commander::log::info(&format!("tabs rebuild pane={pane}"));
                while let Some(child) = ui.tabs.first_child() {
                    ui.tabs.remove(&child);
                }
                for label in &labels {
                    ui.tabs.append(&gtk::Button::with_label(label));
                }
            }
            if pane_dirty {
                let tab = self.state.tab(id);
                let visible = self.state.visible(id);
                rust_commander::log::info(&format!("list reload pane={pane} rows={}", visible.len()));
                let up = tab.packed.as_ref().filter(|packed| packed.prefix.is_empty()).and_then(|packed| {
                    packed.file.file_name().map(|name| name.to_string_lossy().into_owned())
                });
                let pack = crate::ui::iconpack::active(&self.cfg.icon_pack);
                let mut rows = Vec::with_capacity(visible.len());
                let mut columns = Vec::new();
                for i in visible {
                    let entry = &tab.entries[i];
                    let marked = !tab.marked.is_empty() && tab.marked.contains(&rust_commander::state::AppState::entry_mark(tab, entry));
                    let obj = EntryObject::from_entry(entry, &tab.path, marked, self.cfg.file_icons, &pack, up.as_deref());
                    row::paint_usage_row(&obj, usage);
                    rows.push(obj);
                    if self.cfg.auto_columns {
                        columns.push(entry.clone());
                    }
                }
                ui.store.splice(0, ui.store.n_items(), &rows);
                self.dirty[pane] = false;
                pending[pane] = Some(columns);
            }
            let n = ui.selection.n_items();
            if n > 0 {
                let want = (cursor as u32).min(n - 1);
                if ui.selection.selected() != want {
                    ui.selection.set_selected(want);
                    reveal_row(&ui.list, want);
                    row::reveal_cell(&ui.grid, want);
                }
                // A view that was just shown has no size yet, so it can only scroll once it has one.
                if switched {
                    let (list, grid) = (ui.list.clone(), ui.grid.clone());
                    gtk::glib::idle_add_local_once(move || {
                        reveal_row(&list, want);
                        row::reveal_cell(&grid, want);
                    });
                }
            }
        }
        for (pane, entries) in pending.into_iter().enumerate() {
            if let Some(entries) = entries {
                self.layout_columns(pane, &entries);
            }
        }
        // Quick view owns the status line until it closes. An empty line is the mode itself.
        if self.state.quick_view {
            if self.status.is_empty() {
                self.status = self.quick_status_idle();
            }
        } else if self.status.starts_with("QUICKVIEW") {
            self.status.clear();
        }
        self.show_status();
        self.paint_held_keys();
        self.paint_mode_bar();
        self.mark_drives();
        if self.shell.shell_hold.replace(false) {
            self.grab_shell();
        }
        self.accent_painted = true;
        SYNCING.store(false, Ordering::Relaxed);
    }

    // The music player on real files, through the real engine and ALSA's null device.
    fn smoke_music(&mut self, errors: &mut Vec<String>, sender: &ComponentSender<Self>) {
        if !rust_commander::audio::alsa_available() {
            println!("SMOKE_MUSIC skipped: no ALSA library");
            return;
        }
        self.smoke_player(errors, sender);
        println!("SMOKE_MUSIC ran");
    }

    fn run_smoke(&mut self, sender: &ComponentSender<Self>) {
        if !self.smoke {
            return;
        }
        let mut errors = Vec::new();
        let want = [
            "F3 View",
            "F4 Edit",
            "F5 Copy",
            "F6 Move",
            "F7 Mkdir",
            "F8 Delete",
            "F12 Settings",
        ];
        for label in want {
            if !self.shell.f_labels.iter().any(|have| have == label) {
                errors.push(format!("missing {label}"));
            }
        }
        for id in [PaneId::Left, PaneId::Right] {
            self.reload_pane(id);
        }
        self.sync();
        let tab_widget = self.shell.panes[0].tabs.first_child();
        self.sync();
        if self.shell.panes[0].tabs.first_child() != tab_widget {
            errors.push("tabs rebuilt".into());
        }
        let left = self.state.tab(PaneId::Left).path.clone();
        let right = self.state.tab(PaneId::Right).path.clone();
        let previous_status = self.status.clone();
        for (key, marked) in [(Key::plus, true), (Key::KP_Subtract, false)] {
            self.on_key(key, ModifierType::empty(), sender);
            if !matches!(self.ask, Some(Ask::Pattern(mark)) if mark == marked) {
                errors.push("pattern shortcut did not open the expected dialog".into());
                break;
            }
            self.on_submit("note.???", sender);
            self.sync();
            if self.state.tab(PaneId::Left).marked.contains(&left.join("note.txt")) != marked {
                errors.push("pattern shortcut did not update the active pane".into());
            }
        }
        self.status = previous_status;
        // Typed paths are answered by a thread. Only the newest answer counts, and Tab yields to further typing.
        self.shell.panes[0].path.set_text("sub");
        let older = self.wait_path(0, &left, "sub");
        let newer = self.wait_path(0, &left, "sub");
        let before = self.state.tab(PaneId::Left).token;
        self.path_resolved(older, Ok(left.join("sub")), sender);
        if self.state.tab(PaneId::Left).token != before {
            errors.push("an older typed path answer was used".into());
        }
        self.path_resolved(newer, Ok(left.join("sub")), sender);
        let token = self.state.tab(PaneId::Left).token;
        if token == before || !self.loads.iter().any(|(live, _)| *live == token) {
            errors.push("the newest typed path answer was not used".into());
        }
        self.state.cancel_load(PaneId::Left, token);
        self.shell.panes[0].path.set_text("su");
        let completing = self.wait_path(0, &left, "su");
        self.shell.panes[0].path.set_text("sub");
        self.path_completed(completing, Ok("sub/".into()));
        if self.shell.panes[0].path.text().as_str() != "sub" || self.path_wait.is_some() {
            errors.push("path completion overwrote newer typing".into());
        }
        self.shell.panes[0].path.set_text("sub");
        let going = self.wait_path(0, &left, "sub");
        self.shell.panes[0].path.set_text("sub/b");
        let before_edit = self.state.tab(PaneId::Left).token;
        self.path_resolved(going, Ok(left.join("sub")), sender);
        if self.state.tab(PaneId::Left).token != before_edit {
            errors.push("an edited path was opened".into());
        }
        self.shell.panes[0].path.set_text(&left.display().to_string());
        if self.shell.panes[0].path.text().as_str() != left.display().to_string() {
            errors.push("left path".into());
        }
        if self.shell.panes[1].path.text().as_str() != right.display().to_string() {
            errors.push("right path".into());
        }
        if !self.shell.panes[0].frame.has_css_class("pane-active") {
            errors.push("left frame".into());
        }
        for pane in &self.shell.panes {
            let cols = pane.list.columns();
            let mut titles = Vec::new();
            let mut date_resizable = false;
            for i in 0..cols.n_items() {
                let Some(col) = cols
                    .item(i)
                    .and_then(|obj| obj.downcast::<gtk::ColumnViewColumn>().ok())
                else {
                    continue;
                };
                if let Some(title) = col.title() {
                    if title.contains("Date") {
                        date_resizable = col.is_resizable();
                    }
                    titles.push(title.to_string());
                }
            }
            for want in ["Name", "Ext", "Size", "Date", "Attr"] {
                if !titles.iter().any(|text| text.contains(want)) {
                    errors.push(format!("missing column {want}"));
                }
            }
            if !date_resizable {
                errors.push("date column fixed".into());
            }
            if super::shell::header_titles(&pane.list).len() != 5 {
                errors.push("header titles".into());
            }
        }
        let before = self.shell.panes[0].selection.selected();
        self.state.active = PaneId::Left;
        self.state.move_cursor(1);
        self.sync();
        if self.shell.panes[0].selection.selected() == before {
            errors.push("arrow cursor".into());
        }
        for page in ["thumbs", "list"] {
            self.on_key(
                Key::F1,
                ModifierType::CONTROL_MASK | ModifierType::SHIFT_MASK,
                sender,
            );
            if self.shell.panes[0].stack.visible_child_name().as_deref() != Some(page)
                || self.shell.panes[1].stack.visible_child_name().as_deref() != Some("list")
            {
                errors.push(format!("thumbnail toggle {page}"));
            }
        }
        self.state.active = PaneId::Right;
        self.sync();
        if !self.shell.panes[1].frame.has_css_class("pane-active")
            || self.shell.panes[0].frame.has_css_class("pane-active")
        {
            errors.push("tab frame".into());
        }
        self.state.active = PaneId::Left;
        self.state.navigate(PaneId::Left, left.join("sub"), true);
        self.sync();
        if self.shell.panes[0].path.text().as_str() != left.display().to_string() {
            errors.push("navigate before listing".into());
        }
        self.reload_pane(PaneId::Left);
        self.sync();
        if self.shell.panes[0].path.text().as_str() != left.join("sub").display().to_string()
            || self.shell.panes[1].path.text().as_str() != right.display().to_string()
        {
            errors.push("navigate".into());
        }
        self.history(true, sender);
        self.reload_pane(PaneId::Left);
        if self.state.tab(PaneId::Left).path != left {
            errors.push("mouse back history".into());
        }
        self.state.navigate(PaneId::Left, left.clone(), true);
        self.reload_pane(PaneId::Left);
        let previous_status = self.status.clone();
        let target = right.join("folder-conflict");
        std::fs::write(&target, "keep").unwrap();
        self.spawn_transfer(vec![(left.join("sub"), target.clone())], Kind::Copy, sender);
        for _ in 0..300 {
            self.poll_job(sender);
            if self.job.as_ref().is_none_or(|job| job.conflict_open) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let default = self.dialog.as_ref().and_then(|win| win.default_widget()).and_downcast::<gtk::Button>();
        if default.and_then(|button| button.label()).as_deref() != Some("_Skip") {
            errors.push("folder overwrite must default to Skip".into());
        }
        self.on_msg(Msg::Conflict(Choice::Skip), sender);
        if !self.wait_job(sender) || !std::fs::read_to_string(&target).is_ok_and(|text| text == "keep") {
            errors.push("skipping folder overwrite lost the file".into());
        }
        let _ = std::fs::remove_file(target);
        // The original selection must survive a change of focus before confirmation.
        for (kind, name) in [(0, "note.sfv"), (3, "note.sha256")] {
            let list = left.join(name);
            std::fs::write(&list, "old").unwrap();
            let tab = self.state.tab_mut(PaneId::Left);
            tab.marked.clear();
            tab.marked.insert(left.join("note.txt"));
            self.begin_checksum(kind, sender);
            self.state.tab_mut(PaneId::Left).marked.clear();
            self.state.active = PaneId::Right;
            self.on_submit("", sender);
            if !self.wait_job(sender) || !std::fs::read_to_string(&list).is_ok_and(|text| text.contains("note.txt")) {
                errors.push(format!("checksum after panel switch: {name}"));
            }
            self.state.active = PaneId::Left;
            let _ = std::fs::remove_file(list);
        }
        self.status = previous_status;
        self.state.active = PaneId::Left;
        self.state.tab_mut(PaneId::Left).marked.clear();
        self.state.set_cursor(1);
        let rows = |app: &Self| {
            let tab = app.state.tab(PaneId::Left);
            let marked: Vec<usize> = app
                .state
                .visible(PaneId::Left)
                .iter()
                .enumerate()
                .filter(|(_, idx)| tab.marked.contains(&AppState::entry_mark(tab, &tab.entries[**idx])))
                .map(|(row, _)| row)
                .collect();
            (marked, tab.cursor)
        };
        // Each press toggles the row it leaves, so going back up unmarks the rows again.
        self.on_key(Key::Down, ModifierType::SHIFT_MASK, sender);
        self.on_key(Key::Down, ModifierType::SHIFT_MASK, sender);
        if rows(self) != (vec![1, 2], 3) {
            errors.push(format!("Shift+Down marks: {:?}", rows(self)));
        }
        self.on_key(Key::Up, ModifierType::SHIFT_MASK, sender);
        self.on_key(Key::Up, ModifierType::SHIFT_MASK | ModifierType::LOCK_MASK, sender);
        if rows(self) != (vec![1, 3], 1) {
            errors.push(format!("Shift+Up marks: {:?}", rows(self)));
        }
        self.on_key(Key::Down, ModifierType::empty(), sender);
        if rows(self) != (vec![1, 3], 2) {
            errors.push(format!("plain Down changed marks: {:?}", rows(self)));
        }
        self.state.tab_mut(PaneId::Left).marked.clear();
        self.state
            .tab_mut(PaneId::Left)
            .marked
            .insert(left.join("note.txt"));
        self.state
            .tab_mut(PaneId::Left)
            .marked
            .insert(left.join("sub"));
        self.sync();
        let tips = self.status_text();
        if !tips.contains("Pack here") || !tips.contains("Pack") {
            errors.push(format!("pack hint: {tips}"));
        }
        if Path::new(&self.pack_suggestion(false)).parent() != Some(right.as_path())
            || Path::new(&self.pack_suggestion(true)).parent() != Some(left.as_path())
        {
            errors.push("pack destination suggestion".into());
        }
        self.on_key(Key::F5, ModifierType::ALT_MASK, sender);
        if self.dialog.as_ref().and_then(|win| win.title()).as_deref() != Some("Pack") {
            errors.push("Alt+F5 pack dialog".into());
        }
        self.close_dialog();
        self.on_key(Key::p, ModifierType::ALT_MASK, sender);
        if self.dialog.is_none() {
            errors.push("Alt+P pack dialog".into());
        }
        self.close_dialog();
        self.on_key(
            Key::F5,
            ModifierType::CONTROL_MASK | ModifierType::SHIFT_MASK,
            sender,
        );
        if self.dialog.as_ref().and_then(|win| win.title()).as_deref() != Some("Pack here") {
            errors.push("Ctrl+Shift+F5 pack dialog".into());
        }
        self.close_dialog();
        let packed = right.join("smoke.zip");
        self.confirm_pack(
            packed.clone(),
            rust_commander::pack::Options {
                level: 9,
                password: Some("smoke".into()),
                volume: None,
            },
            sender,
        );
        if !self.wait_job(sender)
            || !rust_commander::archive::list(&packed, None)
                .is_ok_and(|listed| listed.needs_password)
        {
            errors.push("pack failed".into());
        }
        let _ = std::fs::remove_file(&packed);
        // Both panes in the same folder: pack and unpack still run.
        self.state.navigate(PaneId::Right, left.clone(), true);
        self.reload_pane(PaneId::Right);
        self.state.active = PaneId::Left;
        self.state.tab_mut(PaneId::Left).marked.clear();
        if !self.point_at(PaneId::Left, "note.txt") {
            errors.push("missing note for same-path pack".into());
        }
        if Path::new(&self.pack_suggestion(false)).parent() != Some(left.as_path())
            || Path::new(&self.archive_dest(&[left.join("note.txt")], true)).parent() != Some(left.as_path())
        {
            errors.push("same-path pack destination".into());
        }
        let here_zip = left.join("same-path.zip");
        self.confirm_pack(
            here_zip.clone(),
            rust_commander::pack::Options { level: 1, password: None, volume: None },
            sender,
        );
        if !self.wait_job(sender) || !here_zip.is_file() {
            errors.push("same-path pack failed".into());
        }
        self.reload_pane(PaneId::Left);
        self.reload_pane(PaneId::Right);
        if !self.point_at(PaneId::Left, "same-path.zip") {
            errors.push("missing same-path zip".into());
        }
        let _ = std::fs::remove_file(left.join("note.txt"));
        let cancel = std::sync::atomic::AtomicBool::new(false);
        if rust_commander::archive::extract(&here_zip, &left, None, None, &cancel, &mut |_| {}, &mut |_, _| rust_commander::ops::Choice::Overwrite).is_err()
            || !left.join("note.txt").is_file()
        {
            errors.push("same-path unpack failed".into());
        }
        let _ = std::fs::remove_file(&here_zip);
        self.state.navigate(PaneId::Right, right.clone(), true);
        self.reload_pane(PaneId::Right);
        self.state.active = PaneId::Left;
        self.reload_pane(PaneId::Left);
        self.state.tab_mut(PaneId::Left).marked.insert(left.join("note.txt"));
        self.state.tab_mut(PaneId::Left).marked.insert(left.join("sub"));
        self.on_fkey(5, false, sender);
        self.on_submit(&right.display().to_string(), sender);
        if !self.wait_job(sender)
            || !right.join("note.txt").is_file()
            || !right.join("sub/b.txt").is_file()
        {
            errors.push("copy failed".into());
        }
        self.reload_pane(PaneId::Left);
        self.reload_pane(PaneId::Right);
        self.state.tab_mut(PaneId::Left).marked.clear();
        self.sync();
        if self.status_text().contains("Pack") {
            errors.push("pack hint stays".into());
        }
        if !self.point_at(PaneId::Left, "move-me.txt") {
            errors.push("missing move-me".into());
        }
        self.on_fkey(6, false, sender);
        self.on_submit(&right.display().to_string(), sender);
        if !self.wait_job(sender)
            || left.join("move-me.txt").exists()
            || !right.join("move-me.txt").is_file()
        {
            errors.push("move failed".into());
        }
        self.reload_pane(PaneId::Right);
        self.state.tab_mut(PaneId::Right).marked.clear();
        if !self.point_at(PaneId::Right, "move-me.txt") {
            errors.push("missing moved file".into());
        }
        self.on_fkey(6, false, sender);
        self.on_submit(&left.display().to_string(), sender);
        if !self.wait_job(sender) || !left.join("move-me.txt").is_file() {
            errors.push("move back failed".into());
        }
        self.reload_pane(PaneId::Left);
        self.state.tab_mut(PaneId::Left).marked.clear();
        if !self.point_at(PaneId::Left, "move-me.txt") {
            errors.push("missing queued file".into());
        }
        self.on_fkey(5, false, sender);
        self.enqueue(&right.join("queued").display().to_string(), sender);
        if !self.wait_job(sender)
            || !right.join("queued/move-me.txt").is_file()
            || !left.join("move-me.txt").is_file()
        {
            errors.push("queued copy failed".into());
        }

        self.state.active = PaneId::Left;
        self.on_fkey(7, false, sender);
        self.on_submit("created", sender);
        if !left.join("created").is_dir() {
            errors.push("mkdir failed".into());
        }
        self.reload_pane(PaneId::Left);
        self.state.tab_mut(PaneId::Left).marked.clear();
        if !self.point_at(PaneId::Left, "created") {
            errors.push("missing created".into());
        }
        self.on_fkey(6, true, sender);
        self.on_submit("renamed", sender);
        if !left.join("renamed").is_dir() {
            errors.push("rename failed".into());
        }

        let trash_me = left.join("trash-me.txt");
        let _ = std::fs::write(&trash_me, b"trash");
        self.reload_pane(PaneId::Left);
        self.state.tab_mut(PaneId::Left).marked.clear();
        if !self.point_at(PaneId::Left, "trash-me.txt") {
            errors.push("missing trash file".into());
        }
        self.on_fkey(8, false, sender);
        self.on_submit("", sender);
        if !self.wait_job(sender) || trash_me.exists() {
            errors.push("trash failed".into());
        }

        self.reload_pane(PaneId::Left);
        if !self.point_at(PaneId::Left, "note.txt") {
            errors.push("missing note".into());
        }
        if let Some(path) = self.file_under_cursor() {
            self.show_lister(
                self.lister_gen,
                view::read_lister(&path, self.charset),
                sender,
            );
        }
        let lister_text = self.lister.as_ref().map(|ui| {
            let buf = ui.view.buffer();
            buf.text(&buf.start_iter(), &buf.end_iter(), false)
                .to_string()
        });
        if !lister_text
            .unwrap_or_default()
            .contains("hello rust-commander")
        {
            errors.push("lister text".into());
        }
        let lister_refs = self
            .lister
            .as_ref()
            .map(|ui| (ui.view.downgrade(), ui.view.buffer().downgrade()));
        self.close_lister();
        if lister_refs
            .is_some_and(|(view, buffer)| view.upgrade().is_some() || buffer.upgrade().is_some())
        {
            errors.push("lister view or buffer leaked after close".into());
        }

        self.state.quick_view = true;
        self.preview.generation = self.state.preview_gen;
        self.preview
            .set_body(PreviewBody::Text("hello rust-commander\n".into()));
        self.sync();
        if self.shell.panes[1].stack.visible_child_name().as_deref() != Some("preview") {
            errors.push("quick view hidden".into());
        }
        // A line wider than the pane must not scroll the left margin out of sight.
        {
            let long = format!("https://example.com/?nonce={}\nshort line\n", "a1b2c3d4".repeat(30));
            self.preview.set_body(PreviewBody::Text(long.into()));
            self.sync();
            // The pending scroll only lands when the view lays out and draws.
            let context = gtk::glib::MainContext::default();
            for _ in 0..100 {
                context.iteration(false);
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            let scrolled = self.shell.panes[1].preview.hadjustment().map(|adj| adj.value() - adj.lower());
            if scrolled.is_some_and(|x| x != 0.0) {
                errors.push(format!("a long line scrolled the quick view {scrolled:?} px sideways"));
            }
            self.preview.set_body(PreviewBody::Text("hello rust-commander\n".into()));
            self.sync();
        }
        let preview = self.shell.panes[1].preview.buffer();
        if !preview
            .text(&preview.start_iter(), &preview.end_iter(), false)
            .contains("hello rust-commander")
        {
            errors.push("quick view text".into());
        }
        let stale_gen = self.state.preview_gen;
        if !self.point_at(PaneId::Left, "move-me.txt") {
            errors.push("missing preview target".into());
        }
        let mut slot = lister::PreviewSlot {
            generation: self.state.preview_gen,
            ..lister::PreviewSlot::default()
        };
        if lister::apply_preview(&mut slot, stale_gen, PreviewBody::Text("stale".into())) {
            errors.push("stale preview applied".into());
        }
        self.preview.generation = self.state.preview_gen;
        self.preview.set_body(PreviewBody::Text("move\n".into()));
        self.sync();
        let preview = self.shell.panes[1].preview.buffer();
        if !preview
            .text(&preview.start_iter(), &preview.end_iter(), false)
            .contains("move")
        {
            errors.push("quick view follow".into());
        }
        self.state.quick_view = false;
        self.sync();
        if self.shell.panes[1].stack.visible_child_name().as_deref() != Some("list") {
            errors.push("quick view stayed".into());
        }
        self.smoke_music(&mut errors, sender);
        self.smoke_usage(&mut errors, sender);

        self.toggle_settings(sender);
        let shown = self
            .settings
            .as_ref()
            .map(|ui| ui.columns.text().to_string());
        if shown.as_deref() != Some("on") {
            errors.push("settings".into());
        }
        let hidden = self
            .settings
            .as_ref()
            .map(|ui| ui.hidden.text().to_string());
        if hidden.as_deref() != Some("off") {
            errors.push("hidden files".into());
        }
        let image = self.settings.as_ref().map(|ui| ui.image.text().to_string());
        if image.as_deref() != Some("none") {
            errors.push("background image".into());
        }
        self.toggle_auto_columns();
        if self.cfg.auto_columns {
            errors.push("auto columns stayed on".into());
        }
        self.toggle_auto_columns();
        if !self.cfg.auto_columns {
            errors.push("auto columns stayed off".into());
        }
        // A narrow pane drops the small columns before it cramps the names, and a wide one shows them all.
        let total = self.shell.paned.width();
        if total >= 800 {
            self.relayout_columns();
            self.shell.paned.set_position(240);
            self.refit_columns();
            let narrow = self.shown_columns(0);
            self.shell.paned.set_position(total - 20);
            self.refit_columns();
            let wide = self.shown_columns(0);
            if narrow.first() != Some(&true) || narrow.last() != Some(&false) {
                errors.push(format!("narrow pane columns {narrow:?}"));
            }
            if wide.is_empty() || !wide.iter().all(|shown| *shown) {
                errors.push(format!("wide pane columns {wide:?}"));
            }
            self.shell.paned.set_position(total / 2);
            self.refit_columns();
            println!("SMOKE_COLUMNS ran");
        } else {
            println!("SMOKE_COLUMNS skipped: window is only {total} px wide");
        }
        self.close_settings();

        self.on_key(
            Key::S,
            ModifierType::CONTROL_MASK | ModifierType::SHIFT_MASK,
            sender,
        );
        if self.search.is_none() {
            errors.push("search shortcut".into());
        }
        self.on_search_event(
            self.search_gen,
            rust_commander::search::Event::Matches(vec![left.join("note.txt")]),
        );
        self.close_search();
        if self.search_state() != Some((false, 1)) {
            errors.push("closed search lost its results".into());
        }
        self.on_key(
            Key::S,
            ModifierType::CONTROL_MASK | ModifierType::SHIFT_MASK,
            sender,
        );
        if self.search_state() != Some((true, 1)) {
            errors.push("reopened search lost its results".into());
        }
        self.close_search();

        self.state.active = PaneId::Left;
        self.on_key(Key::s, ModifierType::CONTROL_MASK, sender);
        self.sync();
        let filter = &self.shell.panes[0].filter;
        if !gtk::prelude::WidgetExt::is_visible(filter) {
            errors.push("quick filter hidden".into());
        }
        filter.set_text("note");
        self.on_msg(Msg::FilterChanged(0, "note".into()), sender);
        self.sync();
        if self
            .state
            .visible(PaneId::Left)
            .iter()
            .filter(|&&index| {
                self.state.tab(PaneId::Left).entries[index].name.as_ref() == "note.txt"
            })
            .count()
            != 1
            || self.state.visible(PaneId::Left).len() != 2
        {
            errors.push("quick filter matches".into());
        }

        // The nano-style editor: search with highlights and its looser steps, replace with confirm, go to line, cut and paste, mark, bracket and the options.
        {
            use super::textedit::Cmd;
            let pane = &self.shell.panes[1];
            let tools = &pane.tools;
            let buffer = pane.preview.buffer();
            let original = "one Two\nthree two\nfour";
            buffer.set_text(original);
            pane.preview.set_editable(true);
            tools.start();
            buffer.place_cursor(&buffer.start_iter());
            let text = || buffer.text(&buffer.start_iter(), &buffer.end_iter(), false).to_string();
            let picked = || buffer.selection_bounds().map(|(start, end)| (start.offset(), end.offset()));
            let at = || buffer.iter_at_mark(&buffer.get_insert()).offset();
            let painted = || buffer.tag_table().lookup("find-hit").is_some_and(|tag| buffer.start_iter().forward_to_tag_toggle(Some(&tag)));
            tools.run(Cmd::WhereIs);
            tools.type_prompt("two");
            if at() != 4 || !painted() {
                errors.push(format!("typing a search did not move to and paint the first match: {}", at()));
            }
            tools.accept();
            if !tools.message().contains("Match 1 of 2") {
                errors.push(format!("search message {:?}", tools.message()));
            }
            for (cmd, want) in [(Cmd::Next, (14, 17)), (Cmd::Next, (4, 7)), (Cmd::Previous, (14, 17))] {
                tools.run(cmd);
                if picked() != Some(want) {
                    errors.push(format!("{cmd:?} did not select {want:?}: {:?}", picked()));
                    break;
                }
            }
            tools.run(Cmd::WhereIs);
            tools.type_prompt("THRÉÉ");
            tools.accept();
            if picked() != Some((8, 13)) || !tools.message().contains("ignoring accents") {
                errors.push(format!("loose search gave {:?} {:?}", picked(), tools.message()));
            }
            buffer.place_cursor(&buffer.start_iter());
            tools.run(Cmd::WhereIs);
            tools.type_prompt("four");
            tools.run(Cmd::Cancel);
            if at() != 0 || painted() {
                errors.push("cancel did not put the cursor back and clear the matches".into());
            }
            // A search leaves its match selected; Replace must still cover the whole text.
            tools.run(Cmd::WhereIs);
            tools.type_prompt("two");
            tools.accept();
            if picked().is_none() {
                errors.push("a search did not leave its match selected".into());
            }
            tools.run(Cmd::Replace);
            tools.type_prompt("two");
            tools.accept();
            tools.type_prompt("2");
            tools.accept();
            tools.run(Cmd::All);
            if text() != "one 2\nthree 2\nfour" || !tools.message().contains("Replaced 2 occurrences") {
                errors.push(format!("replace all gave {:?} {:?}", text(), tools.message()));
            }
            buffer.undo();
            if text() != original {
                errors.push(format!("one undo did not bring back the text: {:?}", text()));
            }
            buffer.place_cursor(&buffer.start_iter());
            tools.run(Cmd::Replace);
            tools.type_prompt("two");
            tools.accept();
            tools.type_prompt("X");
            tools.accept();
            tools.run(Cmd::Yes);
            tools.run(Cmd::No);
            if text() != "one X\nthree two\nfour" || !tools.message().contains("Replaced 1 occurrence") {
                errors.push(format!("replace yes then no gave {:?} {:?}", text(), tools.message()));
            }
            buffer.undo();
            // The answers by keyboard: Enter takes the picked one, the arrows and Tab move the pick.
            buffer.place_cursor(&buffer.start_iter());
            tools.run(Cmd::Replace);
            tools.type_prompt("two");
            tools.accept();
            tools.type_prompt("X");
            tools.accept();
            let keys = gtk::EventControllerKey::new();
            let focus = Some(pane.preview.clone().upcast::<gtk::Widget>());
            let press = |key: Key| tools.key(&keys, key, ModifierType::empty(), focus.as_ref());
            let picked_label = || {
                let mut stack = vec![tools.root.clone().upcast::<gtk::Widget>()];
                while let Some(widget) = stack.pop() {
                    if widget.has_css_class("picked") {
                        return widget.last_child().and_then(|label| label.downcast::<gtk::Label>().ok()).map(|label| label.text().to_string());
                    }
                    let mut child = widget.first_child();
                    while let Some(next) = child {
                        child = next.next_sibling();
                        stack.push(next);
                    }
                }
                None
            };
            if picked_label().as_deref() != Some("Yes") {
                errors.push(format!("the replace question did not start on Yes: {:?}", picked_label()));
            }
            press(Key::Return);
            press(Key::Right);
            press(Key::Tab);
            press(Key::Down);
            press(Key::Left);
            if picked_label().as_deref() != Some("All") {
                errors.push(format!("the arrows did not walk to All: {:?}", picked_label()));
            }
            press(Key::Return);
            if text() != "one X\nthree X\nfour" || !tools.message().contains("Replaced 2 occurrences") {
                errors.push(format!("Enter on Yes, then on All gave {:?} {:?}", text(), tools.message()));
            }
            let replace_a = |input: &str, offset, backwards, with: &str| {
                buffer.set_text(input);
                buffer.place_cursor(&buffer.iter_at_offset(offset));
                tools.run(Cmd::Replace);
                if backwards {
                    tools.run(Cmd::Backwards);
                }
                tools.type_prompt("a");
                tools.accept();
                tools.type_prompt(with);
                tools.accept();
            };
            replace_a("aa", 1, false, "X");
            tools.run(Cmd::Yes);
            tools.run(Cmd::Yes);
            if text() != "XX" {
                errors.push(format!("adjacent replacements overlapped after wrapping: {:?}", text()));
            }
            replace_a("a a a", 3, true, "öö");
            if at() != 2 {
                errors.push("backwards replace did not start at the previous match".into());
            }
            tools.run(Cmd::Yes);
            if at() != 0 {
                errors.push("backwards replace did not continue towards the start".into());
            }
            tools.run(Cmd::No);
            tools.run(Cmd::All);
            if text() != "a öö öö" {
                errors.push(format!("backwards replace lost track of skipped or shifted matches: {:?}", text()));
            }
            replace_a(&"a\n".repeat(20_001), 0, true, "X");
            tools.run(Cmd::All);
            if text() != "X\n".repeat(20_001) || !tools.message().contains("Replaced 20001 occurrences") {
                errors.push(format!("replace all stopped at the highlight limit: {:?}", tools.message()));
            }
            buffer.set_text(original);
            tools.run(Cmd::GoTo);
            tools.type_prompt("3,2");
            tools.accept();
            let cursor = buffer.iter_at_mark(&buffer.get_insert());
            if (cursor.line(), cursor.line_offset()) != (2, 1) {
                errors.push(format!("go to 3,2 went to {:?}", (cursor.line(), cursor.line_offset())));
            }
            buffer.place_cursor(&buffer.start_iter());
            tools.run(Cmd::Cut);
            let flashing = |name: &str| {
                let mut stack = vec![tools.root.clone().upcast::<gtk::Widget>()];
                while let Some(widget) = stack.pop() {
                    if widget.has_css_class("nano-key") && widget.has_css_class("flash") && widget.downcast_ref::<gtk::Label>().is_some_and(|label| label.text() == name) {
                        return true;
                    }
                    let mut child = widget.first_child();
                    while let Some(next) = child {
                        child = next.next_sibling();
                        stack.push(next);
                    }
                }
                false
            };
            if !flashing("^K") {
                errors.push("the key of a command did not blink in the bar".into());
            }
            tools.run(Cmd::Cut);
            if text() != "four" {
                errors.push(format!("two cuts left {:?}", text()));
            }
            tools.run(Cmd::Paste);
            if text() != original {
                errors.push(format!("paste after two cuts gave {:?}", text()));
            }
            buffer.set_text("f(a[b])");
            buffer.place_cursor(&buffer.iter_at_offset(1));
            tools.run(Cmd::Bracket);
            if at() != 6 {
                errors.push(format!("to bracket went to {}", at()));
            }
            buffer.place_cursor(&buffer.start_iter());
            tools.run(Cmd::Mark);
            buffer.place_cursor(&buffer.iter_at_offset(3));
            if picked() != Some((0, 3)) {
                errors.push(format!("the mark did not select as the cursor moved: {:?}", picked()));
            }
            tools.run(Cmd::Copy);
            tools.run(Cmd::Paste);
            if text() != "f(af(a[b])" {
                errors.push(format!("copy and paste of the marked text gave {:?}", text()));
            }
            tools.run(Cmd::Wrap);
            tools.run(Cmd::Numbers);
            if !flashing("M-N") {
                errors.push("a toggle did not blink its key in the rebuilt bar".into());
            }
            if pane.preview.wrap_mode() != gtk::WrapMode::WordChar || pane.preview.gutter(gtk::TextWindowType::Left).is_none() {
                errors.push("soft wrap or line numbers did not turn on".into());
            }
            tools.run(Cmd::Wrap);
            tools.run(Cmd::Numbers);
            tools.run(Cmd::Help);
            if pane.preview.parent().is_some_and(|scroll| scroll.is_visible()) {
                errors.push("help did not cover the text".into());
            }
            tools.run(Cmd::Help);
            tools.stop();
            if pane.preview.parent().is_some_and(|scroll| !scroll.is_visible()) || pane.preview.gutter(gtk::TextWindowType::Left).is_some() {
                errors.push("leaving the editor did not restore the text view".into());
            }
            pane.preview.set_editable(false);
            buffer.set_text("");
        }
        if !self.shell.paned.is_wide_handle() {
            errors.push("the pane divider grabs clicks inside the panes".into());
        }

        // Last, since the guard queues a message that would run after this.
        self.shell.editing.set(true);
        self.shell.window.close();
        if !gtk::prelude::WidgetExt::is_visible(&self.shell.window) {
            errors.push("window closed during quick edit".into());
        }
        self.shell.editing.set(false);

        if errors.is_empty() {
            println!("SMOKE_OK");
            std::process::exit(0);
        }
        eprintln!("SMOKE_FAIL {}", errors.join("; "));
        std::process::exit(1);
    }

    fn wait_job(&mut self, sender: &ComponentSender<Self>) -> bool {
        for _ in 0..300 {
            self.poll_job(sender);
            self.poll_queue(sender);
            if self.job.is_none() && self.queue.is_none() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }

    fn reload_pane(&mut self, id: PaneId) {
        let (path, token) = self.state.refresh(id);
        let Ok(entries) = rust_commander::listing::read_dir(&path) else {
            return;
        };
        let tab = self.state.pane(id).active;
        self.state.apply_listing(id, tab, token, entries);
        self.touch(id);
    }

    fn paint_mark(&self, id: PaneId, index: usize) {
        let Some(obj) = self.shell.panes[id.index()]
            .store
            .item(index as u32)
            .and_then(|item| item.downcast::<EntryObject>().ok())
        else {
            return;
        };
        let on = self.state.visible(id).get(index).is_some_and(|&slot| {
            let entry = &self.state.tab(id).entries[slot];
            let path = rust_commander::state::AppState::entry_mark(self.state.tab(id), entry);
            self.state.tab(id).marked.contains(&path)
        });
        obj.set_marked(on);
    }

    fn pick_drive(&mut self, slot: usize, sender: &ComponentSender<Self>) {
        let Some(path) = self.shell.drives.get(slot).map(|(path, _)| path.clone()) else {
            return;
        };
        self.goto_mount(self.state.active.index(), path, sender);
    }

    // Resolving the path stats it, and a silent network mount would hold the window. The answer comes as PathResolved.
    fn go_typed_path(&mut self, pane: usize, text: &str) {
        let current = self.state.tab(PaneId::from_index(pane)).path.clone();
        let generation = self.wait_path(pane, &current, text);
        let (tx, text) = (self.tx.clone(), text.to_string());
        std::thread::spawn(move || tx.emit(Msg::PathResolved(generation, typed_dir(&current, &text))));
    }

    fn wait_path(&mut self, pane: usize, from: &Path, text: &str) -> u64 {
        self.read_gen = self.read_gen.wrapping_add(1);
        self.path_wait = Some(PathWait { generation: self.read_gen, pane, from: from.to_path_buf(), text: text.to_string() });
        self.paint_wait();
        self.read_gen
    }

    // Only the newest answer counts, and only while its pane is still in the folder it was typed from.
    fn path_answer(&mut self, generation: u64) -> Option<PathWait> {
        let wait = self.path_wait.take_if(|wait| wait.generation == generation)?;
        self.paint_wait();
        (self.state.tab(PaneId::from_index(wait.pane)).path == wait.from).then_some(wait)
    }

    // Work that may touch a silent network disk runs on a thread and answers with a message. The GUI smoke drives
    // the handlers without the message loop, so there it runs here; the netfs smoke covers the thread.
    fn background(&mut self, sender: &ComponentSender<Self>, work: impl FnOnce() -> Msg + Send + 'static) {
        if self.smoke {
            let msg = work();
            self.on_msg(msg, sender);
            return;
        }
        let tx = self.tx.clone();
        std::thread::spawn(move || tx.emit(work()));
    }

    // F7, a new file and Shift+F6 change the folder on screen, which may be on a disk that does not answer.
    fn made_in_background(
        &mut self,
        sender: &ComponentSender<Self>,
        work: impl FnOnce() -> Result<(), (Option<&'static str>, String)> + Send + 'static,
    ) {
        let pane = self.state.active.index();
        let folder = self.state.tab(self.state.active).path.clone();
        self.background(sender, move || Msg::Made(pane, folder, work()));
    }

    fn made(&mut self, pane: usize, folder: PathBuf, result: Result<(), (Option<&'static str>, String)>, sender: &ComponentSender<Self>) {
        match result {
            Ok(()) => {
                let id = PaneId::from_index(pane);
                if self.state.active == id && self.state.tab(id).path == folder {
                    self.refresh_active(sender);
                } else {
                    self.refresh_both(sender);
                }
            }
            // A dialog opened while the disk was slow stays; the reason goes to the status line instead.
            Err((Some(title), text)) if !self.dialog.as_ref().is_some_and(|win| win.is_visible()) => self.show_error(title, &text),
            Err((_, text)) => self.status = text,
        }
    }

    // Whether the trash can take the items stats each one. The question comes when the disk has answered.
    fn ask_delete(&mut self, paths: Vec<PathBuf>, what: String, permanent: bool, sender: &ComponentSender<Self>) {
        self.read_gen = self.read_gen.wrapping_add(1);
        let generation = self.read_gen;
        let pane = self.state.active;
        let probe = (!permanent).then(|| paths.clone());
        self.delete_wait = Some(DeleteWait {
            generation,
            paths,
            what,
            pane,
            from: self.state.tab(pane).path.clone(),
            dialog: self.dialog.clone(),
            asked: Instant::now(),
        });
        self.paint_wait();
        let Some(probe) = probe else {
            self.delete_target(generation, false);
            return;
        };
        self.background(sender, move || Msg::DeleteTarget(generation, probe.iter().all(|path| ops::on_home_disk(path))));
    }

    fn delete_target(&mut self, generation: u64, trash: bool) {
        let Some(wait) = self.delete_wait.take_if(|wait| wait.generation == generation) else { return };
        self.paint_wait();
        if self.state.active != wait.pane || self.state.tab(wait.pane).path != wait.from {
            return;
        }
        if self.dialog.as_ref().is_some_and(|win| win.is_visible() && Some(win) != wait.dialog.as_ref()) {
            return;
        }
        let what = wait.what;
        let title = if trash { format!("Move {what} to trash?") } else { format!("Delete {what} permanently?") };
        self.ask = Some(if trash { Ask::Trash(wait.paths) } else { Ask::Permanent(wait.paths) });
        // Enter pressed while a slow disk answered must not confirm a question that was not on screen yet.
        let late = wait.asked.elapsed() > Duration::from_millis(300);
        let (action, start) = match (trash, late) {
            (_, true) => (if trash { "Move to _Trash" } else { "_Delete" }, jobs::Start::Cancel),
            (true, false) => ("Move to _Trash", jobs::Start::Action),
            (false, false) => ("_Delete", jobs::Start::Permanent),
        };
        self.ask_confirm(&title, action, start, self.tx.clone());
    }

    fn path_resolved(&mut self, generation: u64, read: Result<PathBuf, String>, sender: &ComponentSender<Self>) {
        let Some(wait) = self.path_answer(generation) else { return };
        if self.shell.panes[wait.pane].path.text().as_str() != wait.text {
            return;
        }
        let path = match read {
            Ok(path) => path,
            Err(err) => {
                self.status = err;
                return;
            }
        };
        if path == wait.from {
            self.focus_list();
            return;
        }
        let id = PaneId::from_index(wait.pane);
        self.state.active = id;
        self.shell.active.set(wait.pane);
        let token = self.state.navigate(id, path.clone(), true);
        let tab = self.state.pane(id).active;
        self.spawn_load(sender, id, tab, path, token);
        self.focus_list();
    }

    fn dismiss(&mut self) {
        let had_overlay = self.image.is_some() || self.lister.is_some() || self.state.quick_view;
        self.close_image();
        self.close_lister();
        self.state.quick_view = false;
        let id = self.state.active;
        let open = gtk::prelude::WidgetExt::is_visible(&self.shell.panes[id.index()].filter);
        self.state.pane_mut(id).filter.clear();
        self.shell.panes[id.index()].filter.set_text("");
        self.shell.panes[id.index()].filter.set_visible(false);
        if open {
            self.focus_list();
        } else if !had_overlay && self.usage_valid(id.index()).is_some() {
            self.usage_off(id.index());
            self.status = "Disk usage off".into();
        }
        self.touch(id);
    }

    // State drops the filter when the folder changes. The box has to follow.
    fn drop_filter_box(&mut self, id: PaneId) {
        if !self.state.pane(id).filter.is_empty() {
            return;
        }
        let entry = &self.shell.panes[id.index()].filter;
        if entry.text().is_empty() && !gtk::prelude::WidgetExt::is_visible(entry) {
            return;
        }
        let focused = entry.has_focus();
        if !entry.text().is_empty() {
            entry.set_text("");
        }
        if !focused {
            entry.set_visible(false);
        }
    }

    // Ctrl+S opens the filter. A second press closes it only while it is empty.
    // With text, the same key moves between the filter and the file list.
    fn filter_shortcut(&mut self) {
        let id = self.state.active;
        let ui = &self.shell.panes[id.index()];
        let empty = ui.filter.text().is_empty() && self.state.pane(id).filter.is_empty();
        let open = gtk::prelude::WidgetExt::is_visible(&ui.filter);
        let focused = ui.filter.has_focus();
        if open && empty {
            ui.filter.set_visible(false);
            self.focus_list();
            return;
        }
        if open && focused {
            self.focus_list();
            return;
        }
        ui.filter.set_visible(true);
        ui.filter.grab_focus();
        self.dirs_soon();
    }

    fn focused_filter(&self) -> Option<usize> {
        self.shell
            .panes
            .iter()
            .position(|ui| self.focus_inside(&ui.filter))
    }

    fn focus_path(&mut self) {
        let ui = &self.shell.panes[self.state.active.index()];
        ui.path.grab_focus();
    }

    fn path_focused(&self) -> bool {
        self.shell
            .panes
            .iter()
            .any(|ui| self.focus_inside(&ui.path))
    }

    fn focus_inside(&self, ancestor: &impl IsA<gtk::Widget>) -> bool {
        let Some(focus) = gtk::prelude::GtkWindowExt::focus(&self.shell.window) else {
            return false;
        };
        let ancestor = ancestor.clone().upcast::<gtk::Widget>();
        let mut current: Option<gtk::Widget> = Some(focus);
        while let Some(widget) = current {
            if widget == ancestor {
                return true;
            }
            current = widget.parent();
        }
        false
    }

    fn complete_focused_path(&mut self) -> bool {
        let Some(pane) = self
            .shell
            .panes
            .iter()
            .position(|ui| self.focus_inside(&ui.path))
        else {
            return false;
        };
        let text = self.shell.panes[pane].path.text().to_string();
        self.complete_typed_path(pane, text);
        true
    }

    // Completion lists a folder, which can stall on a network mount. The answer comes as PathCompleted.
    fn complete_typed_path(&mut self, pane: usize, text: String) {
        let current = self.state.tab(PaneId::from_index(pane)).path.clone();
        let generation = self.wait_path(pane, &current, &text);
        let tx = self.tx.clone();
        std::thread::spawn(move || tx.emit(Msg::PathCompleted(generation, complete_path(&current, &text))));
    }

    fn path_completed(&mut self, generation: u64, read: Result<String, String>) {
        let Some(wait) = self.path_answer(generation) else { return };
        let ui = &self.shell.panes[wait.pane];
        if ui.path.text().as_str() != wait.text {
            return;
        }
        match read {
            Ok(next) => {
                ui.path.set_text(&next);
                ui.path.set_position(-1);
                self.status.clear();
            }
            Err(msg) => self.status = msg,
        }
    }

    fn cancel_path_edit(&mut self) {
        self.path_wait = None;
        self.paint_wait();
        for pane in 0..2 {
            let ui = &self.shell.panes[pane];
            if self.focus_inside(&ui.path) {
                let shown = self
                    .state
                    .tab(PaneId::from_index(pane))
                    .path
                    .display()
                    .to_string();
                ui.path.set_text(&shown);
            }
        }
        self.focus_list();
    }

    fn unreachable_note(&self, err: &str) -> Option<String> {
        let mut mounts: Vec<_> = self.shell.drive_snapshot.0.iter().filter(|mount| mount.network).collect();
        mounts.extend(self.shell.down.iter());
        mounts.sort_by_key(|mount| std::cmp::Reverse(mount.path.as_os_str().len()));
        mounts
            .into_iter()
            .find(|mount| rust_commander::places::link_lost(err, &mount.path))
            .map(|mount| unreachable(&mount.label))
    }

    fn goto_mount(&mut self, pane: usize, path: PathBuf, sender: &ComponentSender<Self>) {
        if let Some(label) = self.shell.down.iter().find(|mount| mount.path == path).map(|mount| mount.label.clone()) {
            self.status = unreachable(&label);
            if let Some((_, button)) = self.shell.drives.iter().find(|(mount, _)| mount == &path) {
                shell::blink_drive(button);
            }
            return;
        }
        let id = PaneId::from_index(pane);
        self.state.active = id;
        self.shell.active.set(pane);
        let token = self.state.navigate(id, path.clone(), true);
        let tab = self.state.pane(id).active;
        self.spawn_load(sender, id, tab, path.clone(), token);
        if let Some((_, button)) = self.shell.drives.iter().find(|(mount, _)| mount == &path) {
            shell::blink_drive(button);
        }
        self.focus_list();
    }

    fn refresh_drives(&mut self, sender: &ComponentSender<Self>) {
        let known: Vec<std::path::PathBuf> = self.shell.down.iter().map(|mount| mount.path.clone()).collect();
        let Some(gone) =
            shell::rebuild_drives(&mut self.shell, sender.input_sender(), &self.cfg.icon_pack)
        else {
            return;
        };
        for mount in &self.shell.down {
            if !known.iter().any(|path| path == &mount.path) {
                self.status = unreachable(&mount.label);
            }
        }
        // A pane left on a vanished mount would show a dead folder.
        for id in [PaneId::Left, PaneId::Right] {
            let path = self.state.tab(id).path.clone();
            if gone.iter().any(|mount| path.starts_with(mount)) {
                let home = home_dir();
                let token = self.state.navigate(id, home.clone(), true);
                let tab = self.state.pane(id).active;
                self.spawn_load(sender, id, tab, home, token);
            }
        }
    }

    fn mark_drives(&self) {
        let dir = &self.state.tab(self.state.active).path;
        let mounts: Vec<&Path> = self
            .shell
            .drives
            .iter()
            .map(|(path, _)| path.as_path())
            .collect();
        let hit = rust_commander::places::current_mount(&mounts, dir);
        for (index, (_, button)) in self.shell.drives.iter().enumerate() {
            let on = hit == Some(index);
            if button.has_css_class("current") != on {
                if on {
                    button.add_css_class("current");
                } else {
                    button.remove_css_class("current");
                }
            }
        }
    }

    fn touch(&mut self, id: PaneId) {
        self.dirty[id.index()] = true;
    }

    fn touch_both(&mut self) {
        self.dirty = [true, true];
    }

    fn show_active_on_other(&mut self, sender: &ComponentSender<Self>) {
        if self.hold_archive() {
            return;
        }
        let (dest, path, token) = self.state.mirror_to_other();
        let tab = self.state.pane(dest).active;
        self.spawn_load(sender, dest, tab, path, token);
        // Quick view keeps the other pane as its preview, so focus stays put there.
        if self.state.quick_view {
            shell::blink_frame(&self.shell.panes[dest.index()].frame, dest.index(), false);
            return;
        }
        // The keys point at the other pane, so focus follows. Sync blinks the pane as it takes the accent.
        self.state.active = dest;
        self.focus_list();
    }

    fn move_list(&mut self, delta: isize) {
        self.state.move_cursor(delta);
        self.focus_list();
    }

    // Shift+Up/Down: like Insert, the row under the cursor is marked or unmarked, then the cursor moves on.
    fn mark_and_move(&mut self, delta: isize) {
        let id = self.state.active;
        let index = self.state.tab(id).cursor;
        self.state.toggle_mark_stay();
        self.paint_mark(id, index);
        self.move_list(delta);
    }

    fn focus_list(&self) {
        let index = self.state.active.index();
        self.shell.active.set(index);
        if self.thumbs_shown() {
            self.shell.panes[index].grid.grab_focus();
        } else {
            self.shell.panes[index].list.grab_focus();
        }
    }

    fn thumbs_shown(&self) -> bool {
        self.state.pane(self.state.active).thumbs
    }

    // A grid row holds several files, so up and down jump by the column count.
    fn row_step(&self, page: bool) -> isize {
        if !self.thumbs_shown() {
            return if page { 20 } else { 1 };
        }
        let (cols, rows) = row::grid_shape(&self.shell.panes[self.state.active.index()].grid);
        (if page {
            cols * rows.saturating_sub(1).max(1)
        } else {
            cols
        }) as isize
    }

    fn toggle_thumbs(&mut self) {
        let id = self.state.active;
        let pane = self.state.pane_mut(id);
        pane.thumbs = !pane.thumbs;
        shell::blink_frame(&self.shell.panes[id.index()].frame, id.index(), false);
        // The grid cannot take focus until sync has shown it.
        self.sync();
        self.focus_list();
    }

    fn point_at(&mut self, id: PaneId, name: &str) -> bool {
        self.state.active = id;
        let pos = {
            let vis = self.state.visible(id);
            let entries = &self.state.tab(id).entries;
            vis.iter().position(|&i| entries[i].name.as_ref() == name)
        };
        let Some(pos) = pos else { return false };
        self.state.tab_mut(id).cursor = pos;
        self.state.preview_gen = self.state.preview_gen.wrapping_add(1);
        true
    }
}

fn launch_default(path: &Path) -> Result<(), String> {
    let file = gtk::gio::File::for_path(path);
    let mime = file
        .query_info(
            "standard::content-type",
            gtk::gio::FileQueryInfoFlags::NONE,
            gtk::gio::Cancellable::NONE,
        )
        .ok()
        .and_then(|info| info.content_type().map(|kind| kind.to_string()));
    let Some(mime) = mime else {
        return spawn_argv(&rust_commander::external::viewer_argv("", path));
    };
    let Some(app) = gtk::gio::AppInfo::default_for_type(&mime, false) else {
        return spawn_argv(&rust_commander::external::viewer_argv("", path));
    };
    let line = app
        .commandline()
        .map(|cmd| cmd.to_string_lossy().into_owned())
        .unwrap_or_default();
    if line.contains("--started-from-file") {
        let argv = rust_commander::external::desktop_argv(&line, path);
        if !argv.is_empty() {
            return spawn_argv(&argv);
        }
    }
    let ctx: Option<&gtk::gio::AppLaunchContext> = None;
    app.launch(&[file], ctx).map_err(|err| err.to_string())
}

fn spawn_argv(argv: &[std::ffi::OsString]) -> Result<(), String> {
    if argv.is_empty() {
        return Err("No application is configured for this file type.".into());
    }
    let mut cmd = std::process::Command::new(&argv[0]);
    cmd.args(&argv[1..]);
    cmd.stdin(std::process::Stdio::null());
    cmd.stdout(std::process::Stdio::null());
    cmd.stderr(std::process::Stdio::null());
    let mut child = cmd
        .spawn()
        .map_err(|err| format!("Cannot start {}: {err}", argv[0].to_string_lossy()))?;
    // Reap the child so it does not stay as a zombie until we exit.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

fn unreachable(label: &str) -> String {
    format!("{label} is not reachable")
}

// Rows live in the inner list, which owns list.scroll-to-item.
// Gives up when no new name arrived for this long. A slow read that still moves keeps going.
const STALL: Duration = Duration::from_secs(20);

// A read blocked in the kernel cannot be killed. The thread is left behind and its answer is dropped.
fn watch_load(
    tx: &relm4::Sender<Msg>,
    pane: usize,
    tab: usize,
    token: u64,
    path: &Path,
    stop: &Arc<AtomicBool>,
    seen: &Arc<AtomicU64>,
) {
    let (tx, stop, seen) = (tx.clone(), Arc::clone(stop), Arc::clone(seen));
    let shown = path.display().to_string();
    let mut last = 0;
    gtk::glib::timeout_add_local(STALL, move || {
        if stop.load(Ordering::Relaxed) {
            return gtk::glib::ControlFlow::Break;
        }
        let now = seen.load(Ordering::Relaxed);
        if now == last {
            let err = format!("No answer from {shown} in {}s, gave up", STALL.as_secs());
            tx.emit(Msg::Listed(pane, tab, token, Err(err), None));
            return gtk::glib::ControlFlow::Break;
        }
        last = now;
        gtk::glib::ControlFlow::Continue
    });
}

pub(super) fn shell_bin() -> String {
    let candidates = [
        std::env::var_os("SHELL").map(PathBuf::from),
        Some(PathBuf::from("/bin/bash")),
        Some(PathBuf::from("/bin/sh")),
    ];
    for path in candidates.into_iter().flatten() {
        if path.is_absolute() && std::fs::metadata(&path).is_ok() {
            return path.to_string_lossy().into_owned();
        }
    }
    "/bin/sh".into()
}

fn reveal_row(list: &gtk::ColumnView, pos: u32) {
    let arg = gtk::glib::Variant::from(pos);
    let mut child = list.first_child();
    while let Some(widget) = child {
        if widget
            .activate_action("list.scroll-to-item", Some(&arg))
            .is_ok()
        {
            return;
        }
        child = widget.next_sibling();
    }
}

// Tab fills the next directory name. One match is finished with a slash. Several matches share their prefix, or the names are shown.
fn complete_path(current: &Path, text: &str) -> Result<String, String> {
    let text = text.trim();
    if text == "~" {
        return Ok("~/".into());
    }
    let (base, prefix) = split_typed(text);
    let dir = listing_dir(current, &base)?;
    let mut names = dir_names(&dir, &prefix)?;
    names.sort();
    if names.is_empty() {
        return Err("No match".into());
    }
    if names.len() == 1 {
        return Ok(format!("{base}{}/", names[0]));
    }
    let shared = common_prefix(&names);
    if shared.chars().count() > prefix.chars().count() {
        return Ok(format!("{base}{shared}"));
    }
    let shown = if names.len() > 8 {
        format!("{}  …", names[..8].join("  "))
    } else {
        names.join("  ")
    };
    Err(shown)
}

fn split_typed(text: &str) -> (String, String) {
    if text.ends_with('/') {
        (text.to_string(), String::new())
    } else if let Some((dir, name)) = text.rsplit_once('/') {
        (format!("{dir}/"), name.to_string())
    } else {
        (String::new(), text.to_string())
    }
}

fn listing_dir(current: &Path, base: &str) -> Result<PathBuf, String> {
    if base.is_empty() {
        return Ok(current.to_path_buf());
    }
    let trimmed = base.trim_end_matches('/');
    if trimmed.is_empty() {
        return Ok(PathBuf::from("/"));
    }
    let raw = if trimmed == "~" {
        home_dir()
    } else if let Some(rest) = trimmed.strip_prefix("~/") {
        home_dir().join(rest)
    } else {
        let raw = PathBuf::from(trimmed);
        if raw.is_absolute() {
            raw
        } else {
            current.join(raw)
        }
    };
    if raw.is_dir() {
        Ok(raw)
    } else {
        Err("No match".into())
    }
}

fn dir_names(dir: &Path, prefix: &str) -> Result<Vec<String>, String> {
    let read = std::fs::read_dir(dir).map_err(|_| "No match".to_string())?;
    let mut names = Vec::new();
    for item in read.flatten() {
        let name = item.file_name().to_string_lossy().into_owned();
        if !name.starts_with(prefix) || (name.starts_with('.') && !prefix.starts_with('.')) {
            continue;
        }
        let linked = item.file_type().is_ok_and(|kind| kind.is_symlink());
        let is_dir = item.file_type().is_ok_and(|kind| kind.is_dir())
            || (linked && std::fs::metadata(item.path()).is_ok_and(|meta| meta.is_dir()));
        if is_dir {
            names.push(name);
        }
    }
    Ok(names)
}

fn common_prefix(names: &[String]) -> String {
    let mut prefix: Vec<char> = names[0].chars().collect();
    for name in &names[1..] {
        let chars: Vec<char> = name.chars().collect();
        let len = prefix
            .iter()
            .zip(chars.iter())
            .take_while(|(a, b)| a == b)
            .count();
        prefix.truncate(len);
    }
    prefix.into_iter().collect()
}

// ~ and ~/ expand to $HOME. A relative path is joined onto the pane's current directory.
fn typed_dir(current: &Path, text: &str) -> Result<PathBuf, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(current.to_path_buf());
    }
    let raw = if text == "~" {
        home_dir()
    } else if let Some(rest) = text.strip_prefix("~/") {
        home_dir().join(rest)
    } else {
        PathBuf::from(text)
    };
    let path = if raw.is_absolute() {
        raw
    } else {
        current.join(&raw)
    };
    let why = |err: std::io::Error| format!("Couldn’t open “{text}”: {err}");
    let path = std::fs::canonicalize(&path).map_err(why)?;
    if std::fs::metadata(&path).map_err(why)?.is_dir() {
        Ok(path)
    } else {
        Err(format!("“{text}” is not a folder. Enter a folder path instead."))
    }
}

fn tab_labels(titles: &[String], active: usize) -> Vec<String> {
    titles
        .iter()
        .enumerate()
        .map(|(i, title)| {
            if i == active {
                format!("[{title}]")
            } else {
                title.clone()
            }
        })
        .collect()
}

fn tabs_current(tabs: &gtk::Box) -> Vec<String> {
    let mut out = Vec::new();
    let mut child = tabs.first_child();
    while let Some(widget) = child {
        if let Some(button) = widget.downcast_ref::<gtk::Button>() {
            out.push(button.label().map(|s| s.to_string()).unwrap_or_default());
        }
        child = widget.next_sibling();
    }
    out
}

// What a copy or move acts on, as a short name for dialog headings.
fn describe(paths: &[PathBuf]) -> String {
    match paths {
        [one] => one
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default(),
        many => format!("{} items", many.len()),
    }
}

fn install_usr1() {
    unsafe {
        libc::signal(libc::SIGUSR1, on_usr1 as *const () as libc::sighandler_t);
    }
}

fn on_usr1(_: i32) {
    USR1.store(true, Ordering::Relaxed);
}

// Omarchy swaps its theme directory and then rewrites theme.name, so watch the parent.
fn watch_omarchy_theme() {
    let Some(dir) = theme::omarchy_current() else {
        return;
    };
    let file = gtk::gio::File::for_path(dir);
    let Ok(monitor) = file.monitor_directory(
        gtk::gio::FileMonitorFlags::NONE,
        gtk::gio::Cancellable::NONE,
    ) else {
        return;
    };
    monitor.connect_changed(|_, changed, _, _| {
        if changed
            .basename()
            .is_some_and(|name| name.to_str() == Some("theme.name"))
        {
            USR1.store(true, Ordering::Relaxed);
        }
    });
    // The watch ends when the monitor is dropped, and it should last as long as the window.
    std::mem::forget(monitor);
}

fn take_usr1() -> bool {
    USR1.swap(false, Ordering::Relaxed)
}

static USR1: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn drive_slot(key: Key) -> Option<usize> {
    Some(match key {
        Key::_1 | Key::KP_1 => 0,
        Key::_2 | Key::KP_2 => 1,
        Key::_3 | Key::KP_3 => 2,
        Key::_4 | Key::KP_4 => 3,
        Key::_5 | Key::KP_5 => 4,
        Key::_6 | Key::KP_6 => 5,
        Key::_7 | Key::KP_7 => 6,
        Key::_8 | Key::KP_8 => 7,
        Key::_9 | Key::KP_9 => 8,
        _ => return None,
    })
}

// Shift+Up/Down marks the row and moves: -1 up, 1 down. Caps Lock and Num Lock do not matter.
fn shift_arrow(key: Key, mods: ModifierType) -> Option<isize> {
    if !mods.contains(ModifierType::SHIFT_MASK)
        || mods.intersects(ModifierType::CONTROL_MASK | ModifierType::ALT_MASK | ModifierType::SUPER_MASK)
    {
        return None;
    }
    match key {
        Key::Up | Key::KP_Up => Some(-1),
        Key::Down | Key::KP_Down => Some(1),
        _ => None,
    }
}

fn released(name: &str, result: Result<(), String>) -> String {
    match result {
        Ok(()) => format!("{name} can be removed"),
        Err(err) => format!("{name}: {err}"),
    }
}

fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| p.exists())
        .unwrap_or_else(|| PathBuf::from("/"))
}

fn smoke_dirs() -> (PathBuf, PathBuf) {
    let base = home_dir().join("rust-commander-smoke");
    let left = base.join("left");
    let right = base.join("right");
    let _ = std::fs::remove_dir_all(&base);
    let _ = std::fs::create_dir_all(left.join("sub"));
    let _ = std::fs::create_dir_all(&right);
    let _ = std::fs::write(left.join("note.txt"), "hello rust-commander\n");
    let _ = std::fs::write(left.join("sub").join("b.txt"), "nested\n");
    let _ = std::fs::write(left.join("move-me.txt"), "move\n");
    let _ = std::fs::write(left.join("tone.wav"), tone_wav(1));
    let _ = std::fs::write(left.join("tone2.wav"), tone_wav(20));
    let _ = std::fs::write(left.join("tone3.wav"), tone_wav(20));
    let _ = std::fs::write(left.join("sub").join("other.wav"), tone_wav(20));
    let _ = std::fs::write(left.join("sub").join("other2.wav"), tone_wav(20));
    (left, right)
}

// Tenths of a second of 440 Hz as a mono 8 kHz WAV, for the music smoke test.
fn tone_wav(tenths: u32) -> Vec<u8> {
    let rate = 8000u32;
    let samples: Vec<u8> = (0..rate / 10 * tenths)
        .flat_map(|i| {
            (((i as f32 * 440.0 * std::f32::consts::TAU / rate as f32).sin() * 8000.0) as i16)
                .to_le_bytes()
        })
        .collect();
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + samples.len() as u32).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&rate.to_le_bytes());
    wav.extend_from_slice(&(rate * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(samples.len() as u32).to_le_bytes());
    wav.extend_from_slice(&samples);
    wav
}

#[cfg(test)]
mod path_complete {
    use super::complete_path;
    use std::fs;
    use std::path::PathBuf;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "rust-commander-complete-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("Documents")).unwrap();
        fs::create_dir_all(dir.join("Downloads")).unwrap();
        fs::create_dir_all(dir.join("notes")).unwrap();
        fs::write(dir.join("file.txt"), "x").unwrap();
        dir
    }

    #[test]
    fn unique_directory_gains_a_slash() {
        let dir = scratch("one");
        assert_eq!(complete_path(&dir, "Doc").unwrap(), "Documents/");
        assert_eq!(
            complete_path(&dir, &format!("{}/Doc", dir.display())).unwrap(),
            format!("{}/Documents/", dir.display())
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn several_matches_share_a_prefix_or_list() {
        let dir = scratch("many");
        assert_eq!(complete_path(&dir, "D").unwrap(), "Do");
        let listed = complete_path(&dir, "Do").unwrap_err();
        assert!(listed.contains("Documents"));
        assert!(listed.contains("Downloads"));
        assert!(!listed.contains("file.txt"));
        assert!(!listed.contains("notes"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tilde_opens_home() {
        assert_eq!(complete_path(std::path::Path::new("/"), "~").unwrap(), "~/");
    }
}

#[cfg(test)]
mod keys {
    use super::shift_arrow;
    use relm4::gtk::gdk::{Key, ModifierType};

    #[test]
    fn shift_arrows_mark_and_other_chords_do_not() {
        let shift = ModifierType::SHIFT_MASK;
        assert_eq!(shift_arrow(Key::Up, shift), Some(-1));
        assert_eq!(shift_arrow(Key::Down, shift), Some(1));
        assert_eq!(shift_arrow(Key::KP_Up, shift), Some(-1));
        assert_eq!(shift_arrow(Key::KP_Down, shift), Some(1));
        assert_eq!(shift_arrow(Key::Up, shift | ModifierType::LOCK_MASK), Some(-1));
        // Plain arrows only move, and the other chords keep their own meaning.
        assert_eq!(shift_arrow(Key::Up, ModifierType::empty()), None);
        assert_eq!(shift_arrow(Key::Down, shift | ModifierType::CONTROL_MASK), None);
        assert_eq!(shift_arrow(Key::Down, shift | ModifierType::ALT_MASK), None);
        assert_eq!(shift_arrow(Key::Up, shift | ModifierType::SUPER_MASK), None);
        assert_eq!(shift_arrow(Key::Left, shift), None);
    }
}
