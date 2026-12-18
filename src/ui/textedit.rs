// A nano-style editor around a text view, for the quick view pane and the F3 window.
// Under the text: a status line for messages and prompts, and nano's shortcut bar.
// The window's key handler asks `key` first while editing; keys it leaves go on to the app and the text.

mod widgets;

use std::cell::{Cell, RefCell};
use std::ops::Deref;
use std::rc::{Rc, Weak};

use regex::Regex;
use relm4::gtk;
use relm4::gtk::gdk::{Key, ModifierType};
use relm4::gtk::glib;
use relm4::gtk::prelude::*;
use rust_commander::textfind::{self, Options, Tier};

use widgets::{Gutter, KeyBar};

// What a shortcut, a click in the bar or a command from the app asks of the editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cmd {
    Help,
    Exit,
    Save,
    Discard,
    WhereIs,
    WhereWas,
    Replace,
    Cut,
    Paste,
    Copy,
    GoTo,
    Undo,
    Redo,
    Mark,
    Bracket,
    Previous,
    Next,
    Numbers,
    Wrap,
    Indent,
    Cancel,
    Case,
    Regexp,
    Backwards,
    SwapReplace,
    SwapGoTo,
    Older,
    Newer,
    Yes,
    No,
    All,
}

// The editor's commands that the app carries out: saving and leaving.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppCmd {
    Save,
    Discard,
    Exit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Main,
    Search,
    ReplaceSearch,
    ReplaceWith,
    Confirm,
    Line,
    Help,
}

impl Mode {
    fn prompt(self) -> bool {
        matches!(self, Mode::Search | Mode::ReplaceSearch | Mode::ReplaceWith | Mode::Line)
    }

    fn searching(self) -> bool {
        matches!(self, Mode::Search | Mode::ReplaceSearch)
    }
}

type Item = (&'static str, &'static str, Cmd);
type Column = (Item, Option<Item>);

// Nano's two-row bar: each column is a key above another. Columns that do not fit are left out from the right.
const MAIN: &[Column] = &[
    (("^G", "Help", Cmd::Help), Some(("Esc", "Exit", Cmd::Exit))),
    (("^S", "Save", Cmd::Save), Some(("^D", "Discard", Cmd::Discard))),
    (("^F", "Where Is", Cmd::WhereIs), Some(("^R", "Replace", Cmd::Replace))),
    (("^K", "Cut", Cmd::Cut), Some(("^U", "Paste", Cmd::Paste))),
    (("^/", "Go To Line", Cmd::GoTo), Some(("M-N", "Line Nums", Cmd::Numbers))),
    (("M-U", "Undo", Cmd::Undo), Some(("M-E", "Redo", Cmd::Redo))),
    (("M-A", "Set Mark", Cmd::Mark), Some(("M-6", "Copy", Cmd::Copy))),
    (("M-]", "To Bracket", Cmd::Bracket), Some(("^B", "Where Was", Cmd::WhereWas))),
    (("M-B", "Previous", Cmd::Previous), Some(("M-F", "Next", Cmd::Next))),
    (("M-S", "Soft Wrap", Cmd::Wrap), Some(("M-I", "Auto Indent", Cmd::Indent))),
];

const SEARCH: &[Column] = &[
    (("^G", "Help", Cmd::Help), Some(("^C", "Cancel", Cmd::Cancel))),
    (("M-C", "Case Sens", Cmd::Case), Some(("M-R", "Reg.exp.", Cmd::Regexp))),
    (("M-B", "Backwards", Cmd::Backwards), Some(("^R", "Replace", Cmd::SwapReplace))),
    (("^P", "Older", Cmd::Older), Some(("^N", "Newer", Cmd::Newer))),
    (("^T", "Go To Line", Cmd::SwapGoTo), None),
];

const REPLACE_SEARCH: &[Column] = &[
    (("^G", "Help", Cmd::Help), Some(("^C", "Cancel", Cmd::Cancel))),
    (("M-C", "Case Sens", Cmd::Case), Some(("M-R", "Reg.exp.", Cmd::Regexp))),
    (("M-B", "Backwards", Cmd::Backwards), Some(("^R", "No Replace", Cmd::SwapReplace))),
    (("^P", "Older", Cmd::Older), Some(("^N", "Newer", Cmd::Newer))),
];

const REPLACE_WITH: &[Column] = &[
    (("^G", "Help", Cmd::Help), Some(("^C", "Cancel", Cmd::Cancel))),
    (("^P", "Older", Cmd::Older), Some(("^N", "Newer", Cmd::Newer))),
];

const CONFIRM: &[Column] = &[
    ((" Y", "Yes", Cmd::Yes), Some((" N", "No", Cmd::No))),
    ((" A", "All", Cmd::All), Some(("^C", "Cancel", Cmd::Cancel))),
];
// The answers in the order the arrows walk them: down each column of the bar, then the next column.
const CHOICES: [Cmd; 4] = [Cmd::Yes, Cmd::No, Cmd::All, Cmd::Cancel];

const LINE: &[Column] = &[
    (("^G", "Help", Cmd::Help), Some(("^C", "Cancel", Cmd::Cancel))),
    (("^T", "Go To Text", Cmd::SwapGoTo), None),
];

const HELP_BAR: &[Column] = &[(("^X", "Close", Cmd::Help), Some(("Esc", "Close", Cmd::Help)))];

const HELP: &str = "\
Rust Commander editor help

This editor follows GNU nano. The two lines at the bottom show the most used keys; click one to run it. ^ means Ctrl and M- means Alt. Ctrl+C, Ctrl+X and Ctrl+V copy, cut and paste with the desktop clipboard as usual.

Edit and leave
  ^S          Save the file
  ^D          Discard the changes since the last save
  Esc         Close a prompt, unset the mark or clear highlights; then leave the editor
  ^G          Show or close this help
  M-U  ^Z     Undo
  M-E  ^⇧Z    Redo

Search
  ^F  ^W      Where Is: search forward from the cursor
  ^B          Where Was: search backward
  M-F  F3     Next match
  M-B  ⇧F3    Previous match
  ^R  ^\\      Replace, asking at each match: Y yes, N no, A all, ^C stop,
              or pick with the arrows or Tab and press Enter

All matches are highlighted while you type, and the one under the cursor shows in reverse colors. Search ignores case and finds text inside words. When nothing matches, it also ignores accents and separators (\"foobar\" finds \"foo_bar\" and \"FooBar\", \"sok\" finds \"sök\"), then accepts one or two wrong letters. Enter on an empty prompt repeats the last search.

In the search prompt
  M-C         Case sensitive
  M-R         Regular expression; $1 in the replacement is the first group
  M-B         Backwards
  ^P  ^N      Older and newer searches, also Up and Down
  ^R          Switch to replace
  ^T          Go to line instead

A marked region limits Replace to that region.

Move
  ^/  M-G     Go to line. Answer \"line\" or \"line,column\"; a negative line counts from the end.
  M-]         Jump to the matching bracket

Mark, cut and paste
  M-A         Set or unset the mark. Moving the cursor then marks text.
  ^K          Cut the marked text, or the current line. Cuts in a row add up.
  M-6         Copy the marked text, or the current line
  ^U          Paste what was cut or copied
  Tab         With text marked: indent the lines
  ⇧Tab        With text marked: unindent the lines

Options
  M-N         Line numbers
  M-S         Soft wrapping of long lines
  M-I         Auto indent: a new line starts with the indent of the line above

Press ^X, ^G, Esc or Q to close this help.
";

// Matches painted at most; more than this would slow typing in the prompt.
const LIMIT: usize = 20_000;
const HISTORY: usize = 50;

// Shared by both editors, as nano keeps them for the whole session.
#[derive(Default)]
struct Shared {
    searches: Vec<String>,
    replaces: Vec<String>,
    cut: String,
    options: Options,
    backwards: bool,
    numbers: bool,
    wrap: bool,
    indent: bool,
}

thread_local! {
    static SHARED: RefCell<Shared> = RefCell::new(Shared::default());
}

fn shared<R>(run: impl FnOnce(&mut Shared) -> R) -> R {
    SHARED.with(|cell| run(&mut cell.borrow_mut()))
}

fn remember(list: &mut Vec<String>, text: &str) {
    if text.is_empty() {
        return;
    }
    list.retain(|old| old != text);
    list.push(text.to_string());
    if list.len() > HISTORY {
        list.remove(0);
    }
}

// One replace session: the matches still to ask about, kept as marks so earlier replacements do not move them.
struct Confirm {
    hits: Vec<(gtk::TextMark, gtk::TextMark)>,
    at: usize,
    done: usize,
    with: String,
    regex: Option<Regex>,
}

struct State {
    mode: Mode,
    // Where the cursor was when the prompt opened. Cancel goes back there.
    origin: Option<gtk::TextMark>,
    // Nano's mark: the cursor's moves select from here.
    anchor: Option<gtk::TextMark>,
    // Replace stays inside the text marked when it began.
    region: Option<(gtk::TextMark, gtk::TextMark)>,
    needle: String,
    confirm: Option<Confirm>,
    history: Option<usize>,
    draft: String,
    // Cuts and copies in a row add up in the cut buffer.
    chain: bool,
    hits: bool,
    repaint: bool,
    // The answer Enter gives at "Replace this instance?", moved with the arrows or Tab.
    choice: usize,
}

// The widgets' own handlers hold only a weak reference, else they would keep a closed F3 window's text alive.
#[derive(Clone)]
pub struct EditTools(Rc<Parts>);

pub struct Parts {
    pub root: gtk::Box,
    view: gtk::TextView,
    help: gtk::TextView,
    help_scroll: gtk::ScrolledWindow,
    prompt_row: gtk::Box,
    prompt: gtk::Label,
    entry: gtk::Entry,
    count: gtk::Label,
    message: gtk::Label,
    position: gtk::Label,
    bar: KeyBar,
    // The key of each shortcut in the bar, to blink when its command runs.
    keys: RefCell<Vec<(Cmd, gtk::Label)>>,
    gutter: Gutter,
    state: RefCell<State>,
    // Set while the editor changes the text or the cursor itself, so the change handlers leave its state alone.
    quiet: Cell<bool>,
    app: RefCell<Option<Box<dyn Fn(AppCmd)>>>,
}

impl Deref for EditTools {
    type Target = Parts;
    fn deref(&self) -> &Parts {
        &self.0
    }
}

fn upgrade(weak: &Weak<Parts>) -> Option<EditTools> {
    weak.upgrade().map(EditTools)
}

impl EditTools {
    pub fn new(view: &gtk::TextView) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("nano");
        root.set_visible(false);

        let help = gtk::TextView::new();
        help.add_css_class("nano-help");
        help.set_editable(false);
        help.set_cursor_visible(false);
        help.set_monospace(true);
        help.set_right_margin(12);
        help.set_wrap_mode(gtk::WrapMode::WordChar);
        help.set_left_margin(12);
        help.set_top_margin(8);
        help.set_bottom_margin(8);
        help.buffer().set_text(HELP);
        let help_scroll = gtk::ScrolledWindow::new();
        help_scroll.set_child(Some(&help));
        help_scroll.set_vexpand(true);
        help_scroll.set_visible(false);

        let status = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        status.add_css_class("nano-status");
        let prompt_row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        prompt_row.set_hexpand(true);
        prompt_row.set_visible(false);
        let prompt = gtk::Label::new(None);
        prompt.add_css_class("nano-prompt");
        let entry = gtk::Entry::new();
        entry.add_css_class("nano-entry");
        entry.set_hexpand(true);
        entry.set_has_frame(false);
        let count = gtk::Label::new(None);
        count.add_css_class("nano-pos");
        count.set_ellipsize(gtk::pango::EllipsizeMode::End);
        prompt_row.append(&prompt);
        prompt_row.append(&entry);
        prompt_row.append(&count);
        let message = gtk::Label::new(None);
        message.add_css_class("nano-message");
        message.set_hexpand(true);
        message.set_halign(gtk::Align::Center);
        message.set_ellipsize(gtk::pango::EllipsizeMode::End);
        message.set_visible(false);
        let position = gtk::Label::new(None);
        position.add_css_class("nano-pos");
        position.set_halign(gtk::Align::End);
        position.set_hexpand(true);
        status.append(&prompt_row);
        status.append(&message);
        status.append(&position);

        let bar = KeyBar::new();
        root.append(&help_scroll);
        root.append(&status);
        root.append(&bar);

        let tools = EditTools(Rc::new(Parts {
            root,
            view: view.clone(),
            help,
            help_scroll,
            prompt_row,
            prompt,
            entry,
            count,
            message,
            position,
            bar,
            keys: RefCell::default(),
            gutter: Gutter::new(view),
            state: RefCell::new(State {
                mode: Mode::Main,
                origin: None,
                anchor: None,
                region: None,
                needle: String::new(),
                confirm: None,
                history: None,
                draft: String::new(),
                chain: false,
                hits: false,
                repaint: false,
                choice: 0,
            }),
            quiet: Cell::new(false),
            app: RefCell::new(None),
        }));
        tools.paint_bar();

        let weak = tools.weak();
        tools.entry.connect_changed(move |_| {
            let Some(t) = upgrade(&weak) else { return };
            if !t.quiet.get() && t.mode().searching() {
                t.live();
            }
        });
        let weak = tools.weak();
        view.buffer().connect_mark_set(move |buffer, _, mark| {
            if *mark != buffer.get_insert() {
                return;
            }
            if let Some(t) = upgrade(&weak) {
                t.moved();
            }
        });
        let weak = tools.weak();
        view.buffer().connect_changed(move |_| {
            if let Some(t) = upgrade(&weak) {
                t.changed();
            }
        });
        tools
    }

    fn weak(&self) -> Weak<Parts> {
        Rc::downgrade(&self.0)
    }

    fn mode(&self) -> Mode {
        self.state.borrow().mode
    }

    fn buffer(&self) -> gtk::TextBuffer {
        self.view.buffer()
    }

    fn cursor(&self) -> gtk::TextIter {
        let buffer = self.buffer();
        buffer.iter_at_mark(&buffer.get_insert())
    }

    fn text(&self) -> String {
        let buffer = self.buffer();
        buffer.text(&buffer.start_iter(), &buffer.end_iter(), false).to_string()
    }

    // Saving, discarding and leaving belong to the app; the pane and the F3 window each pass theirs.
    pub fn set_app(&self, app: impl Fn(AppCmd) + 'static) {
        self.app.replace(Some(Box::new(app)));
    }

    fn app(&self, cmd: AppCmd) {
        if let Some(app) = self.app.borrow().as_ref() {
            app(cmd);
        }
    }

    // Editing starts: the bar shows, with the options as last used.
    pub fn start(&self) {
        self.reset();
        self.root.set_visible(true);
        let (numbers, wrap) = shared(|s| (s.numbers, s.wrap));
        self.view.set_wrap_mode(if wrap { gtk::WrapMode::WordChar } else { gtk::WrapMode::None });
        self.view.set_gutter(gtk::TextWindowType::Left, numbers.then_some(&self.gutter));
        self.gutter.refresh();
        self.paint_bar();
        self.paint_position();
    }

    // Editing ends. Viewing never wraps and has no line numbers, so the next file looks as before.
    pub fn stop(&self) {
        self.reset();
        self.root.set_visible(false);
        self.view.set_wrap_mode(gtk::WrapMode::None);
        self.view.set_gutter(gtk::TextWindowType::Left, None::<&gtk::Widget>);
    }

    fn reset(&self) {
        if self.mode() == Mode::Help {
            self.show_help(false);
        }
        self.drop_confirm();
        self.drop_origin(false);
        self.drop_region();
        self.unset_mark();
        self.clear_hits();
        self.set_mode(Mode::Main);
        self.say("", false);
    }

    // Whether the keys belong to this editor: its text, its prompt or its help has the focus.
    pub fn owns(&self, focused: Option<&gtk::Widget>) -> bool {
        focused.is_some_and(|widget| widget == self.view.upcast_ref::<gtk::Widget>() || widget.is_ancestor(&self.root))
    }

    // Keys of the editor, asked first while editing. True when the key was used here.
    pub fn key(&self, controller: &gtk::EventControllerKey, key: Key, mods: ModifierType, focused: Option<&gtk::Widget>) -> bool {
        let used = self.take_key(controller, key, mods, focused);
        // Save, Discard and undo are run by the app or the text view; their keys in the bar blink all the same.
        if !used {
            if let Some(cmd) = outside_key(key, mods) {
                self.blink(cmd);
            }
        }
        used
    }

    fn take_key(&self, controller: &gtk::EventControllerKey, key: Key, mods: ModifierType, focused: Option<&gtk::Widget>) -> bool {
        let ctrl = mods.contains(ModifierType::CONTROL_MASK);
        let alt = mods.contains(ModifierType::ALT_MASK);
        let shift = mods.contains(ModifierType::SHIFT_MASK);
        let app_key = key != Key::Escape && super::shell::edit_command(key, mods);
        let mode = self.mode();
        match mode {
            Mode::Help => {
                if key == Key::Escape || (ctrl && matches!(key.to_lower(), Key::g | Key::x)) || (!ctrl && !alt && key.to_lower() == Key::q) {
                    self.run(Cmd::Help);
                    return true;
                }
                if app_key {
                    return false;
                }
                if let Some(widget) = focused {
                    controller.forward(widget);
                }
                true
            }
            Mode::Confirm => {
                let cmd = match key.to_lower() {
                    Key::y if !ctrl && !alt => Some(Cmd::Yes),
                    Key::n if !ctrl && !alt => Some(Cmd::No),
                    Key::a if !ctrl && !alt => Some(Cmd::All),
                    Key::c if ctrl && !alt => Some(Cmd::Cancel),
                    Key::Escape => Some(Cmd::Cancel),
                    Key::Return | Key::KP_Enter | Key::ISO_Enter if !ctrl && !alt => Some(CHOICES[self.state.borrow().choice]),
                    _ => None,
                };
                if let Some(cmd) = cmd {
                    self.run(cmd);
                } else if let Some(step) = choice_step(key, ctrl || alt) {
                    let choice = {
                        let mut state = self.state.borrow_mut();
                        state.choice = (state.choice + CHOICES.len()).wrapping_add_signed(step) % CHOICES.len();
                        state.choice
                    };
                    self.paint_bar();
                    self.blink(CHOICES[choice]);
                } else if app_key {
                    return false;
                }
                true
            }
            _ if mode.prompt() => {
                let in_entry = focused.is_some_and(|widget| widget == self.entry.upcast_ref::<gtk::Widget>() || widget.is_ancestor(&self.entry));
                if !in_entry {
                    // A click in the text leaves the prompt where nano would have kept it; the key then edits as usual.
                    self.drop_prompt(false);
                    return self.take_key(controller, key, mods, focused);
                }
                if let Some(cmd) = prompt_key(mode, key, ctrl, alt) {
                    self.run(cmd);
                    return true;
                }
                if !ctrl && !alt && matches!(key, Key::Return | Key::KP_Enter | Key::ISO_Enter) {
                    self.accept();
                    return true;
                }
                if !ctrl && !alt && matches!(key, Key::Up | Key::Down | Key::KP_Up | Key::KP_Down) {
                    self.run(if matches!(key, Key::Up | Key::KP_Up) { Cmd::Older } else { Cmd::Newer });
                    return true;
                }
                if app_key {
                    return false;
                }
                if let Some(widget) = focused {
                    controller.forward(widget);
                }
                true
            }
            _ => self.main_key(key, ctrl, alt, shift),
        }
    }

    fn main_key(&self, key: Key, ctrl: bool, alt: bool, shift: bool) -> bool {
        // A message stays until the next key, as in nano.
        if !is_modifier(key) {
            self.say("", false);
        }
        if let Some(cmd) = main_key(key, ctrl, alt, shift) {
            self.run(cmd);
            return true;
        }
        if self.state.borrow().anchor.is_some() && !shift && !alt {
            if let Some((step, count)) = movement(key, ctrl) {
                self.view.emit_move_cursor(step, count, true);
                return true;
            }
        }
        if ctrl || alt {
            return false;
        }
        match key {
            Key::Escape if self.state.borrow().anchor.is_some() => {
                self.unset_mark();
                self.say("Mark Unset", false);
                true
            }
            Key::Escape if self.state.borrow().hits => {
                self.clear_hits();
                true
            }
            Key::Return | Key::KP_Enter if !shift && shared(|s| s.indent) && self.view.is_editable() => {
                self.newline();
                true
            }
            Key::Tab if !shift && self.buffer().has_selection() => self.shift_lines(true),
            Key::ISO_Left_Tab => self.shift_lines(false),
            Key::Tab if shift => self.shift_lines(false),
            _ => false,
        }
    }

    // Runs the command, then blinks its key in the bar as it is now, so a toggle blinks in the bar it rebuilt.
    pub fn run(&self, cmd: Cmd) {
        if !self.root.is_visible() {
            return;
        }
        self.exec(cmd);
        self.blink(cmd);
    }

    fn blink(&self, cmd: Cmd) {
        for (_, key) in self.keys.borrow().iter().filter(|(have, _)| *have == cmd) {
            super::shell::blink_widget(key.upcast_ref());
        }
    }

    fn exec(&self, cmd: Cmd) {
        let mode = self.mode();
        let main = !matches!(
            cmd,
            Cmd::Help | Cmd::Cancel | Cmd::Case | Cmd::Regexp | Cmd::Backwards | Cmd::SwapReplace | Cmd::SwapGoTo | Cmd::Older | Cmd::Newer | Cmd::Yes | Cmd::No | Cmd::All
        );
        // A command of the main bar, from the app's menu say, first closes what is open.
        if main {
            match mode {
                Mode::Help => self.show_help(false),
                Mode::Confirm => self.finish_confirm(),
                _ if mode.prompt() => self.drop_prompt(true),
                _ => {}
            }
        }
        match cmd {
            Cmd::Help if mode == Mode::Help => self.show_help(false),
            Cmd::Help => {
                if mode == Mode::Confirm {
                    self.finish_confirm();
                } else if mode.prompt() {
                    self.drop_prompt(true);
                }
                self.show_help(true);
            }
            Cmd::Exit => self.app(AppCmd::Exit),
            Cmd::Save => self.app(AppCmd::Save),
            Cmd::Discard => self.app(AppCmd::Discard),
            Cmd::WhereIs | Cmd::WhereWas => {
                shared(|s| s.backwards = cmd == Cmd::WhereWas);
                self.open_prompt(Mode::Search);
            }
            Cmd::Replace => self.open_prompt(Mode::ReplaceSearch),
            Cmd::GoTo => self.open_prompt(Mode::Line),
            Cmd::Cut => self.cut(),
            Cmd::Paste => self.paste(),
            Cmd::Copy => self.copy(),
            Cmd::Undo | Cmd::Redo => self.undo(cmd == Cmd::Undo),
            Cmd::Mark => {
                if self.state.borrow().anchor.is_some() {
                    self.unset_mark();
                    self.say("Mark Unset", false);
                } else {
                    let buffer = self.buffer();
                    let anchor = buffer.create_mark(None, &self.cursor(), true);
                    self.state.borrow_mut().anchor = Some(anchor);
                    self.say("Mark Set", false);
                }
            }
            Cmd::Bracket => self.bracket(),
            Cmd::Next | Cmd::Previous => {
                self.step(cmd == Cmd::Next);
            }
            Cmd::Numbers => {
                let on = shared(|s| {
                    s.numbers = !s.numbers;
                    s.numbers
                });
                self.view.set_gutter(gtk::TextWindowType::Left, on.then_some(&self.gutter));
                self.gutter.refresh();
                self.say(if on { "Line numbering enabled" } else { "Line numbering disabled" }, false);
            }
            Cmd::Wrap => {
                let on = shared(|s| {
                    s.wrap = !s.wrap;
                    s.wrap
                });
                self.view.set_wrap_mode(if on { gtk::WrapMode::WordChar } else { gtk::WrapMode::None });
                self.say(if on { "Soft wrapping of overlong lines enabled" } else { "Soft wrapping of overlong lines disabled" }, false);
            }
            Cmd::Indent => {
                let on = shared(|s| {
                    s.indent = !s.indent;
                    s.indent
                });
                self.say(if on { "Auto indent enabled" } else { "Auto indent disabled" }, false);
            }
            Cmd::Cancel => match mode {
                Mode::Confirm => self.finish_confirm(),
                Mode::Help => self.show_help(false),
                _ if mode.prompt() => {
                    self.drop_prompt(true);
                    self.say("Cancelled", false);
                }
                _ => {}
            },
            Cmd::Case | Cmd::Regexp | Cmd::Backwards if mode.searching() => {
                shared(|s| match cmd {
                    Cmd::Case => s.options.case = !s.options.case,
                    Cmd::Regexp => s.options.regex = !s.options.regex,
                    _ => s.backwards = !s.backwards,
                });
                self.set_mode(mode);
                self.live();
            }
            Cmd::SwapReplace if mode.searching() => {
                let next = if mode == Mode::Search { Mode::ReplaceSearch } else { Mode::Search };
                if next == Mode::ReplaceSearch {
                    self.take_region();
                } else {
                    self.drop_region();
                }
                self.set_mode(next);
                self.live();
            }
            Cmd::SwapGoTo if mode == Mode::Search || mode == Mode::Line => {
                self.open_prompt(if mode == Mode::Search { Mode::Line } else { Mode::Search });
            }
            Cmd::Older | Cmd::Newer if mode.searching() || mode == Mode::ReplaceWith => self.history(cmd == Cmd::Older),
            Cmd::Yes | Cmd::No if mode == Mode::Confirm => {
                if cmd == Cmd::Yes {
                    self.replace_current();
                }
                if let Some(confirm) = self.state.borrow_mut().confirm.as_mut() {
                    confirm.at += 1;
                }
                self.show_current();
            }
            Cmd::All if mode == Mode::Confirm => {
                self.replace_rest();
                self.finish_confirm();
            }
            _ => {}
        }
    }

    fn set_mode(&self, mode: Mode) {
        self.state.borrow_mut().mode = mode;
        let prompt = match mode {
            Mode::Search | Mode::ReplaceSearch => {
                let (options, backwards, last) = shared(|s| (s.options, s.backwards, s.searches.last().cloned()));
                prompt_text(mode == Mode::ReplaceSearch, options, backwards, last.as_deref())
            }
            Mode::ReplaceWith => "Replace with:".to_string(),
            Mode::Confirm => "Replace this instance?".to_string(),
            Mode::Line => "Enter line number, column number:".to_string(),
            _ => String::new(),
        };
        self.prompt.set_text(&prompt);
        let asking = mode.prompt() || mode == Mode::Confirm;
        self.prompt_row.set_visible(asking);
        self.entry.set_visible(mode.prompt());
        self.message.set_visible(!asking && !self.message.text().is_empty());
        self.position.set_visible(!asking);
        self.paint_bar();
    }

    fn paint_bar(&self) {
        let mode = self.mode();
        let table = match mode {
            Mode::Main => MAIN,
            Mode::Search => SEARCH,
            Mode::ReplaceSearch => REPLACE_SEARCH,
            Mode::ReplaceWith => REPLACE_WITH,
            Mode::Confirm => CONFIRM,
            Mode::Line => LINE,
            Mode::Help => HELP_BAR,
        };
        let flags = shared(|s| [s.numbers, s.wrap, s.indent, s.options.case, s.options.regex, s.backwards]);
        let on = |cmd: Cmd| match cmd {
            Cmd::Numbers => flags[0],
            Cmd::Wrap => flags[1],
            Cmd::Indent => flags[2],
            Cmd::Case => flags[3],
            Cmd::Regexp => flags[4],
            Cmd::Backwards => flags[5],
            _ => false,
        };
        self.keys.borrow_mut().clear();
        let columns = table.iter().map(|(top, bottom)| (self.item(*top, on(top.2)), bottom.map(|bottom| self.item(bottom, on(bottom.2))))).collect();
        self.bar.set_columns(columns);
    }

    // A shortcut in the bar: the key in reverse video, then what it does. Not a button, as in nano.
    fn item(&self, (key, label, cmd): Item, on: bool) -> gtk::Widget {
        let item = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        item.add_css_class("nano-item");
        if on {
            item.add_css_class("on");
        }
        let state = self.state.borrow();
        if state.mode == Mode::Confirm && CHOICES[state.choice] == cmd {
            item.add_css_class("picked");
        }
        drop(state);
        let key = gtk::Label::new(Some(key));
        key.add_css_class("nano-key");
        self.keys.borrow_mut().push((cmd, key.clone()));
        let label = gtk::Label::new(Some(label));
        label.add_css_class("nano-label");
        label.set_xalign(0.0);
        label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        item.append(&key);
        item.append(&label);
        item.set_cursor_from_name(Some("pointer"));
        let click = gtk::GestureClick::new();
        let weak = self.weak();
        click.connect_released(move |gesture, _, _, _| {
            gesture.set_state(gtk::EventSequenceState::Claimed);
            if let Some(t) = upgrade(&weak) {
                t.run(cmd);
            }
        });
        item.add_controller(click);
        item.upcast()
    }

    // `[ text ]` in the status line until the next key.
    fn say(&self, text: &str, error: bool) {
        if text.is_empty() {
            self.message.set_text("");
            self.message.set_visible(false);
            return;
        }
        self.message.set_text(&format!("[ {text} ]"));
        if error {
            self.message.add_css_class("error");
        } else {
            self.message.remove_css_class("error");
        }
        let mode = self.mode();
        self.message.set_visible(!mode.prompt() && mode != Mode::Confirm);
    }

    pub fn message(&self) -> String {
        self.message.text().to_string()
    }

    fn paint_position(&self) {
        if !self.root.is_visible() {
            return;
        }
        let buffer = self.buffer();
        let at = self.cursor();
        let mut end = at.clone();
        if !end.ends_line() {
            end.forward_to_line_end();
        }
        self.position.set_text(&location(at.line() as usize, buffer.line_count().max(1) as usize, at.line_offset() as usize, end.line_offset() as usize));
    }

    fn moved(&self) {
        let anchor = self.state.borrow().anchor.clone();
        if let Some(anchor) = anchor {
            let buffer = self.buffer();
            let at = buffer.iter_at_mark(&anchor);
            if buffer.iter_at_mark(&buffer.selection_bound()) != at {
                buffer.move_mark(&buffer.selection_bound(), &at);
            }
        }
        if !self.quiet.get() {
            self.state.borrow_mut().chain = false;
        }
        self.paint_position();
        self.gutter.refresh();
    }

    fn changed(&self) {
        let quiet = self.quiet.get();
        let mode = {
            let mut state = self.state.borrow_mut();
            if !quiet {
                state.chain = false;
            }
            state.mode
        };
        // Typing replaces the marked text, as in nano's zap mode, and ends the mark.
        if !quiet && self.root.is_visible() {
            self.unset_mark();
        }
        match mode {
            // The app paints syntax after each change and that clears every tag; matches would be stale anyway.
            Mode::Main | Mode::Help => {
                self.state.borrow_mut().hits = false;
                if !quiet {
                    self.say("", false);
                }
            }
            _ => self.queue_repaint(),
        }
        self.paint_position();
        self.gutter.refresh();
    }

    // The app's syntax colors remove all tags on a change; the matches are painted again once that is done.
    fn queue_repaint(&self) {
        if std::mem::replace(&mut self.state.borrow_mut().repaint, true) {
            return;
        }
        let weak = self.weak();
        glib::idle_add_local_once(move || {
            let Some(t) = upgrade(&weak) else { return };
            t.state.borrow_mut().repaint = false;
            match t.mode() {
                Mode::Confirm => t.paint_confirm(),
                Mode::Search | Mode::ReplaceSearch => {
                    let needle = t.entry.text().to_string();
                    if let Ok(found) = t.find(&needle) {
                        t.paint_hits(&found.hits);
                        t.mark_selected(&found.hits);
                    }
                }
                Mode::ReplaceWith => {
                    let needle = t.state.borrow().needle.clone();
                    if let Ok(found) = t.find(&needle) {
                        let hits = t.in_region(found.hits);
                        t.paint_hits(&hits);
                        t.mark_selected(&hits);
                    }
                }
                _ => {}
            }
        });
    }

    fn hit_tag(&self) -> gtk::TextTag {
        let table = self.buffer().tag_table();
        let tag = table.lookup("find-hit").unwrap_or_else(|| {
            let tag = gtk::TextTag::new(Some("find-hit"));
            table.add(&tag);
            tag
        });
        tag.set_background(Some(&rust_commander::theme::find_hit(&rust_commander::theme::current())));
        // Above the syntax colors, which are added later.
        tag.set_priority(table.size() - 1);
        tag
    }

    // The match under the cursor in reverse colors, since the selection is not drawn while the prompt has the focus.
    fn mark_current(&self, start: usize, end: usize) {
        let buffer = self.buffer();
        let table = buffer.tag_table();
        let tag = table.lookup("find-current").unwrap_or_else(|| {
            let tag = gtk::TextTag::new(Some("find-current"));
            table.add(&tag);
            tag
        });
        let palette = rust_commander::theme::current();
        tag.set_background(Some(&palette.accent));
        tag.set_foreground(Some(&palette.background));
        tag.set_priority(table.size() - 1);
        buffer.remove_tag(&tag, &buffer.start_iter(), &buffer.end_iter());
        buffer.apply_tag(&tag, &buffer.iter_at_offset(start as i32), &buffer.iter_at_offset(end as i32));
    }

    fn clear_hits(&self) {
        let buffer = self.buffer();
        for name in ["find-hit", "find-current"] {
            if let Some(tag) = buffer.tag_table().lookup(name) {
                buffer.remove_tag(&tag, &buffer.start_iter(), &buffer.end_iter());
            }
        }
        self.state.borrow_mut().hits = false;
    }

    fn paint_hits(&self, hits: &[(usize, usize)]) {
        self.clear_hits();
        if hits.is_empty() {
            return;
        }
        let buffer = self.buffer();
        let tag = self.hit_tag();
        for &(start, end) in hits {
            buffer.apply_tag(&tag, &buffer.iter_at_offset(start as i32), &buffer.iter_at_offset(end as i32));
        }
        self.state.borrow_mut().hits = true;
    }

    fn mark_selected(&self, hits: &[(usize, usize)]) {
        let at = self.cursor().offset() as usize;
        if let Some(&(start, end)) = hits.iter().find(|hit| hit.0 == at) {
            self.mark_current(start, end);
        }
    }

    // While a prompt has the focus the cursor goes to the start of the match, as in nano, and the match shows in reverse colors.
    fn show_hit(&self, (start, end): (usize, usize)) {
        let buffer = self.buffer();
        self.quiet.set(true);
        buffer.place_cursor(&buffer.iter_at_offset(start as i32));
        self.quiet.set(false);
        self.mark_current(start, end);
        self.view.scroll_to_mark(&buffer.get_insert(), 0.1, false, 0.0, 0.0);
    }

    fn find(&self, needle: &str) -> Result<textfind::Found, String> {
        let options = shared(|s| s.options);
        textfind::find_all(&self.text(), needle, options, LIMIT)
    }

    // The match goes under the cursor, selected; with the mark set the cursor moves there and the region follows.
    fn select_hit(&self, (start, end): (usize, usize)) {
        let buffer = self.buffer();
        let (start, end) = (buffer.iter_at_offset(start as i32), buffer.iter_at_offset(end as i32));
        self.quiet.set(true);
        if self.state.borrow().anchor.is_some() {
            buffer.place_cursor(&start);
        } else {
            buffer.select_range(&start, &end);
        }
        self.quiet.set(false);
        self.mark_current(start.offset() as usize, end.offset() as usize);
        self.view.scroll_to_mark(&buffer.get_insert(), 0.1, false, 0.0, 0.0);
    }

    fn take_region(&self) {
        let buffer = self.buffer();
        if self.state.borrow().region.is_some() {
            return;
        }
        // As in nano only marked text limits Replace. A word left selected by a search would otherwise shrink "All" to that word.
        let marked = self.state.borrow().anchor.is_some();
        if let Some((start, end)) = buffer.selection_bounds().filter(|(start, end)| marked || start.line() != end.line()) {
            let region = (buffer.create_mark(None, &start, true), buffer.create_mark(None, &end, false));
            self.state.borrow_mut().region = Some(region);
        }
    }

    fn drop_region(&self) {
        if let Some((start, end)) = self.state.borrow_mut().region.take() {
            let buffer = self.buffer();
            buffer.delete_mark(&start);
            buffer.delete_mark(&end);
        }
    }

    fn in_region(&self, hits: Vec<(usize, usize)>) -> Vec<(usize, usize)> {
        let region = self.state.borrow().region.clone();
        let Some((start, end)) = region else { return hits };
        let buffer = self.buffer();
        let (start, end) = (buffer.iter_at_mark(&start).offset() as usize, buffer.iter_at_mark(&end).offset() as usize);
        hits.into_iter().filter(|&(from, to)| from >= start && to <= end).collect()
    }

    fn open_prompt(&self, mode: Mode) {
        let buffer = self.buffer();
        let fresh = !self.mode().prompt();
        if fresh {
            let origin = buffer.create_mark(None, &self.cursor(), true);
            self.state.borrow_mut().origin = Some(origin);
        }
        {
            let mut state = self.state.borrow_mut();
            state.history = None;
            state.draft.clear();
        }
        if mode == Mode::ReplaceSearch {
            self.take_region();
        } else if mode != Mode::ReplaceWith {
            self.drop_region();
        }
        // Text selected with the mouse is what you want to find, as long as it is one line.
        let picked = buffer
            .selection_bounds()
            .map(|(start, end)| buffer.text(&start, &end, false).to_string())
            .filter(|text| fresh && mode.searching() && self.state.borrow().anchor.is_none() && !text.is_empty() && !text.contains('\n'));
        self.set_mode(mode);
        self.count.set_text("");
        self.count.remove_css_class("error");
        self.quiet.set(true);
        self.entry.set_text(picked.as_deref().unwrap_or(""));
        self.quiet.set(false);
        self.entry.grab_focus();
        if picked.is_some() {
            self.entry.select_region(0, -1);
            self.live();
        } else if mode.searching() {
            self.clear_hits();
        }
    }

    fn drop_origin(&self, restore: bool) {
        let origin = self.state.borrow_mut().origin.take();
        if let Some(origin) = origin {
            let buffer = self.buffer();
            if restore {
                let at = buffer.iter_at_mark(&origin);
                self.quiet.set(true);
                buffer.place_cursor(&at);
                self.quiet.set(false);
                self.view.scroll_to_mark(&buffer.get_insert(), 0.1, false, 0.0, 0.0);
            }
            buffer.delete_mark(&origin);
        }
    }

    // Leaves the prompt. `restore` puts the cursor back where the prompt opened and clears the matches.
    fn drop_prompt(&self, restore: bool) {
        self.drop_origin(restore);
        self.drop_region();
        if restore {
            self.clear_hits();
        }
        self.set_mode(Mode::Main);
        self.view.grab_focus();
    }

    // Every match painted while typing, and the first one from where the prompt opened selected.
    fn live(&self) {
        let needle = self.entry.text().to_string();
        self.count.remove_css_class("error");
        let origin = self.origin_offset();
        if needle.is_empty() {
            self.count.set_text("");
            self.clear_hits();
            return;
        }
        match self.find(&needle) {
            Err(err) => {
                self.clear_hits();
                self.count.set_text(&err);
                self.count.add_css_class("error");
            }
            Ok(found) => {
                let hits = if self.mode() == Mode::ReplaceSearch { self.in_region(found.hits) } else { found.hits };
                if hits.is_empty() {
                    self.clear_hits();
                    self.count.set_text("not found");
                    self.count.add_css_class("error");
                    return;
                }
                self.paint_hits(&hits);
                let backwards = shared(|s| s.backwards);
                let (index, _) = pick(&hits, origin, backwards, true);
                self.show_hit(hits[index]);
                self.count.set_text(&count_text(index, hits.len(), found.tier));
            }
        }
    }

    fn origin_offset(&self) -> usize {
        let origin = self.state.borrow().origin.clone();
        let buffer = self.buffer();
        origin.map(|mark| buffer.iter_at_mark(&mark)).unwrap_or_else(|| self.cursor()).offset() as usize
    }

    // Enter in a prompt.
    pub fn accept(&self) {
        match self.mode() {
            Mode::Search | Mode::ReplaceSearch => self.accept_search(),
            Mode::ReplaceWith => self.start_confirm(),
            Mode::Line => self.accept_line(),
            _ => {}
        }
    }

    // What the smoke test types into the open prompt.
    pub fn type_prompt(&self, text: &str) {
        self.entry.set_text(text);
    }

    fn accept_search(&self) {
        let mode = self.mode();
        let typed = self.entry.text().to_string();
        let needle = if typed.is_empty() { shared(|s| s.searches.last().cloned()) } else { Some(typed) };
        let Some(needle) = needle else {
            self.drop_prompt(true);
            self.say("No current search pattern", true);
            return;
        };
        shared(|s| remember(&mut s.searches, &needle));
        let found = match self.find(&needle) {
            Ok(found) => found,
            Err(err) => {
                self.drop_prompt(true);
                self.say(&err, true);
                return;
            }
        };
        let tier = found.tier;
        let hits = if mode == Mode::ReplaceSearch { self.in_region(found.hits) } else { found.hits };
        if hits.is_empty() {
            self.drop_prompt(true);
            self.say(&format!("\"{}\" not found", short(&needle)), true);
            return;
        }
        self.paint_hits(&hits);
        if mode == Mode::ReplaceSearch {
            self.state.borrow_mut().needle = needle;
            self.open_prompt(Mode::ReplaceWith);
            self.count.set_text(&format!("{} {}", hits.len(), if hits.len() == 1 { "match" } else { "matches" }));
            return;
        }
        let (index, wrapped) = pick(&hits, self.origin_offset(), shared(|s| s.backwards), true);
        self.drop_prompt(false);
        self.select_hit(hits[index]);
        self.say(&found_text(index, hits.len(), tier, wrapped, false), false);
    }

    // Nano's Next and Previous: the last search again, from the cursor, round the end.
    fn step(&self, forward: bool) -> bool {
        let Some(needle) = shared(|s| s.searches.last().cloned()) else {
            self.say("No current search pattern", true);
            return false;
        };
        let found = match self.find(&needle) {
            Ok(found) => found,
            Err(err) => {
                self.say(&err, true);
                return false;
            }
        };
        if found.hits.is_empty() {
            self.clear_hits();
            self.say(&format!("\"{}\" not found", short(&needle)), true);
            return false;
        }
        let at = self.cursor().offset() as usize;
        let (index, wrapped) = pick(&found.hits, at, !forward, false);
        let only = found.hits.len() == 1 && found.hits[0].0 == at;
        self.paint_hits(&found.hits);
        self.select_hit(found.hits[index]);
        self.say(&found_text(index, found.hits.len(), found.tier, wrapped, only), false);
        true
    }

    fn history(&self, older: bool) {
        let mode = self.mode();
        let list = shared(|s| if mode == Mode::ReplaceWith { s.replaces.clone() } else { s.searches.clone() });
        if list.is_empty() {
            return;
        }
        let text = {
            let mut state = self.state.borrow_mut();
            let at = match (state.history, older) {
                (None, true) => {
                    state.draft = self.entry.text().to_string();
                    Some(list.len() - 1)
                }
                (None, false) => return,
                (Some(at), true) => Some(at.saturating_sub(1)),
                (Some(at), false) if at + 1 < list.len() => Some(at + 1),
                (Some(_), false) => None,
            };
            state.history = at;
            at.map(|at| list[at].clone()).unwrap_or_else(|| state.draft.clone())
        };
        self.entry.set_text(&text);
        self.entry.set_position(-1);
    }

    fn accept_line(&self) {
        let answer = self.entry.text().to_string();
        if answer.trim().is_empty() {
            self.drop_prompt(true);
            self.say("Cancelled", false);
            return;
        }
        let buffer = self.buffer();
        let Some((line, column)) = textfind::parse_goto(&answer, buffer.line_count().max(1) as usize) else {
            self.drop_prompt(true);
            self.say("Invalid line or column number", true);
            return;
        };
        let Some(mut at) = buffer.iter_at_line(line as i32) else { return };
        if let Some(column) = column {
            let mut end = at.clone();
            if !end.ends_line() {
                end.forward_to_line_end();
            }
            at.set_line_offset(column.min(end.line_offset() as usize) as i32);
        }
        self.drop_prompt(false);
        self.clear_hits();
        buffer.place_cursor(&at);
        self.view.scroll_to_mark(&buffer.get_insert(), 0.1, true, 0.0, 0.3);
    }

    fn start_confirm(&self) {
        let with = self.entry.text().to_string();
        shared(|s| remember(&mut s.replaces, &with));
        let needle = self.state.borrow().needle.clone();
        let found = match self.find(&needle) {
            Ok(found) => found,
            Err(err) => {
                self.drop_prompt(true);
                self.say(&err, true);
                return;
            }
        };
        let options = shared(|s| s.options);
        let regex = (options.regex && found.tier == Tier::Exact).then(|| textfind::compile(&needle, options).ok()).flatten();
        let mut hits = self.in_region(found.hits);
        // Nano asks from the cursor to the end, then from the top.
        let origin = self.origin_offset();
        let first = hits.iter().position(|hit| hit.0 >= origin).unwrap_or(0);
        hits.rotate_left(first);
        let buffer = self.buffer();
        let marks = hits
            .iter()
            .map(|&(start, end)| (buffer.create_mark(None, &buffer.iter_at_offset(start as i32), false), buffer.create_mark(None, &buffer.iter_at_offset(end as i32), false)))
            .collect();
        self.drop_origin(false);
        {
            let mut state = self.state.borrow_mut();
            state.confirm = Some(Confirm { hits: marks, at: 0, done: 0, with, regex });
            state.choice = 0;
        }
        self.set_mode(Mode::Confirm);
        self.view.grab_focus();
        self.show_current();
    }

    // The match being asked about is selected; the ones left are painted.
    fn show_current(&self) {
        let current = self.state.borrow().confirm.as_ref().map(|c| (c.hits.get(c.at).cloned(), c.at, c.hits.len()));
        let Some((hit, at, total)) = current else { return };
        let Some((start, end)) = hit else {
            self.finish_confirm();
            return;
        };
        let buffer = self.buffer();
        let (start, end) = (buffer.iter_at_mark(&start).offset() as usize, buffer.iter_at_mark(&end).offset() as usize);
        self.paint_confirm();
        self.show_hit((start, end));
        self.count.set_text(&format!("{} of {}", at + 1, total));
    }

    fn paint_confirm(&self) {
        let buffer = self.buffer();
        let hits: Vec<(usize, usize)> = match self.state.borrow().confirm.as_ref() {
            Some(confirm) => confirm.hits[confirm.at.min(confirm.hits.len())..]
                .iter()
                .map(|(start, end)| (buffer.iter_at_mark(start).offset() as usize, buffer.iter_at_mark(end).offset() as usize))
                .collect(),
            None => return,
        };
        self.paint_hits(&hits);
        if let Some(&(start, end)) = hits.first() {
            self.mark_current(start, end);
        }
    }

    fn replace_current(&self) {
        if !self.view.is_editable() {
            return;
        }
        let current = self.state.borrow().confirm.as_ref().and_then(|c| c.hits.get(c.at).cloned().map(|hit| (hit, c.with.clone(), c.regex.clone())));
        let Some(((start, end), with, regex)) = current else { return };
        let buffer = self.buffer();
        let (mut start, mut end) = (buffer.iter_at_mark(&start), buffer.iter_at_mark(&end));
        let new = expand(&buffer.text(&start, &end, false), &with, regex.as_ref());
        self.quiet.set(true);
        buffer.begin_user_action();
        buffer.delete(&mut start, &mut end);
        buffer.insert(&mut start, &new);
        buffer.end_user_action();
        self.quiet.set(false);
        if let Some(confirm) = self.state.borrow_mut().confirm.as_mut() {
            confirm.done += 1;
        }
    }

    // "All": the rest in one go, as one undo step. Replacing them one by one would repaint the syntax each time.
    fn replace_rest(&self) {
        if !self.view.is_editable() {
            return;
        }
        let buffer = self.buffer();
        let rest = match self.state.borrow().confirm.as_ref() {
            Some(c) => {
                let ranges: Vec<(usize, usize)> = c.hits[c.at.min(c.hits.len())..]
                    .iter()
                    .map(|(start, end)| (buffer.iter_at_mark(start).offset() as usize, buffer.iter_at_mark(end).offset() as usize))
                    .collect();
                (ranges, c.with.clone(), c.regex.clone())
            }
            None => return,
        };
        let (mut ranges, with, regex) = rest;
        if ranges.is_empty() {
            return;
        }
        ranges.sort_unstable();
        let (out, count, cursor) = rebuild(&self.text(), &ranges, |found| expand(found, &with, regex.as_ref()));
        self.quiet.set(true);
        buffer.begin_user_action();
        let (mut start, mut end) = (buffer.start_iter(), buffer.end_iter());
        buffer.delete(&mut start, &mut end);
        buffer.insert(&mut start, &out);
        buffer.end_user_action();
        buffer.place_cursor(&buffer.iter_at_offset(cursor as i32));
        self.quiet.set(false);
        if let Some(confirm) = self.state.borrow_mut().confirm.as_mut() {
            confirm.done += count;
            confirm.at = confirm.hits.len();
        }
    }

    fn drop_confirm(&self) -> Option<usize> {
        let confirm = self.state.borrow_mut().confirm.take()?;
        let buffer = self.buffer();
        for (start, end) in &confirm.hits {
            buffer.delete_mark(start);
            buffer.delete_mark(end);
        }
        Some(confirm.done)
    }

    fn finish_confirm(&self) {
        let done = self.drop_confirm().unwrap_or(0);
        self.drop_region();
        self.clear_hits();
        self.set_mode(Mode::Main);
        let buffer = self.buffer();
        let at = self.cursor();
        self.quiet.set(true);
        buffer.place_cursor(&at);
        self.quiet.set(false);
        self.view.grab_focus();
        self.say(&format!("Replaced {done} occurrence{}", if done == 1 { "" } else { "s" }), false);
    }

    fn show_help(&self, show: bool) {
        let text = self.view.parent();
        if let Some(text) = text.as_ref() {
            text.set_visible(!show);
        }
        self.help_scroll.set_visible(show);
        self.root.set_vexpand(show);
        if show {
            self.say("", false);
            self.set_mode(Mode::Help);
            self.help.buffer().place_cursor(&self.help.buffer().start_iter());
            self.help_scroll.vadjustment().set_value(0.0);
            self.help.grab_focus();
        } else {
            self.set_mode(Mode::Main);
            self.view.grab_focus();
        }
    }

    fn unset_mark(&self) {
        let anchor = self.state.borrow_mut().anchor.take();
        if let Some(anchor) = anchor {
            let buffer = self.buffer();
            buffer.delete_mark(&anchor);
            let at = self.cursor();
            self.quiet.set(true);
            buffer.select_range(&at, &at);
            self.quiet.set(false);
        }
    }

    // The marked text, or the whole line under the cursor with its line break.
    fn region_or_line(&self) -> Option<(gtk::TextIter, gtk::TextIter, bool)> {
        let buffer = self.buffer();
        if let Some((start, end)) = buffer.selection_bounds() {
            return Some((start, end, true));
        }
        let line = buffer.iter_at_line(self.cursor().line())?;
        let mut end = line.clone();
        end.forward_line();
        (line != end).then_some((line, end, false))
    }

    fn keep(&self, text: &str) {
        let chain = self.state.borrow().chain;
        let all = shared(|s| {
            if chain {
                s.cut.push_str(text);
            } else {
                s.cut = text.to_string();
            }
            s.cut.clone()
        });
        self.view.clipboard().set_text(&all);
    }

    fn cut(&self) {
        if !self.view.is_editable() {
            return;
        }
        let Some((mut start, mut end, _)) = self.region_or_line() else { return };
        let buffer = self.buffer();
        self.keep(&buffer.text(&start, &end, false));
        self.unset_mark_quietly();
        let (start_at, end_at) = (start.offset(), end.offset());
        start = buffer.iter_at_offset(start_at);
        end = buffer.iter_at_offset(end_at);
        self.quiet.set(true);
        buffer.begin_user_action();
        buffer.delete(&mut start, &mut end);
        buffer.end_user_action();
        self.quiet.set(false);
        self.view.scroll_mark_onscreen(&buffer.get_insert());
        self.state.borrow_mut().chain = true;
    }

    fn copy(&self) {
        let Some((start, end, marked)) = self.region_or_line() else { return };
        let buffer = self.buffer();
        self.keep(&buffer.text(&start, &end, false));
        self.unset_mark_quietly();
        if !marked {
            // Nano moves on, so the next M-6 copies the next line onto this one.
            self.quiet.set(true);
            buffer.place_cursor(&buffer.iter_at_offset(end.offset()));
            self.quiet.set(false);
            self.view.scroll_mark_onscreen(&buffer.get_insert());
        }
        self.state.borrow_mut().chain = true;
    }

    fn unset_mark_quietly(&self) {
        let anchor = self.state.borrow_mut().anchor.take();
        if let Some(anchor) = anchor {
            self.buffer().delete_mark(&anchor);
        }
    }

    fn paste(&self) {
        if !self.view.is_editable() {
            return;
        }
        let text = shared(|s| s.cut.clone());
        if text.is_empty() {
            self.say("Cutbuffer is empty", true);
            return;
        }
        self.unset_mark();
        let buffer = self.buffer();
        self.quiet.set(true);
        buffer.begin_user_action();
        buffer.insert_interactive_at_cursor(&text, true);
        buffer.end_user_action();
        self.quiet.set(false);
        self.state.borrow_mut().chain = false;
        self.view.scroll_mark_onscreen(&buffer.get_insert());
    }

    fn undo(&self, undo: bool) {
        let buffer = self.buffer();
        if undo && buffer.can_undo() {
            buffer.undo();
        } else if !undo && buffer.can_redo() {
            buffer.redo();
        } else {
            self.say(if undo { "Nothing to undo" } else { "Nothing to redo" }, true);
            return;
        }
        self.view.scroll_mark_onscreen(&buffer.get_insert());
    }

    fn bracket(&self) {
        let chars: Vec<char> = self.text().chars().collect();
        let at = self.cursor().offset() as usize;
        match textfind::matching_bracket(&chars, at) {
            Some(to) => {
                let buffer = self.buffer();
                buffer.place_cursor(&buffer.iter_at_offset(to as i32));
                self.view.scroll_mark_onscreen(&buffer.get_insert());
            }
            None if chars.get(at).is_some_and(|c| "()[]{}<>".contains(*c)) => self.say("No matching bracket", true),
            None => self.say("Not a bracket", true),
        }
    }

    // Enter with auto indent: the new line starts with the indent of this one.
    fn newline(&self) {
        let buffer = self.buffer();
        let at = self.cursor();
        let Some(start) = buffer.iter_at_line(at.line()) else { return };
        let lead: String = buffer.text(&start, &at, false).chars().take_while(|c| *c == ' ' || *c == '\t').collect();
        buffer.begin_user_action();
        buffer.delete_selection(true, true);
        buffer.insert_interactive_at_cursor(&format!("\n{lead}"), true);
        buffer.end_user_action();
        self.view.scroll_mark_onscreen(&buffer.get_insert());
    }

    // Tab and Shift+Tab over marked lines. Shift+Tab alone unindents the cursor's line.
    fn shift_lines(&self, indent: bool) -> bool {
        if !self.view.is_editable() {
            return false;
        }
        let buffer = self.buffer();
        let (start, end) = buffer.selection_bounds().unwrap_or_else(|| (self.cursor(), self.cursor()));
        let first = start.line();
        let mut last = end.line();
        if end.starts_line() && last > first {
            last -= 1;
        }
        let unit = textfind::indent_unit(&self.text());
        self.quiet.set(true);
        buffer.begin_user_action();
        for line in first..=last {
            let Some(mut from) = buffer.iter_at_line(line) else { continue };
            let mut line_end = from.clone();
            if !line_end.ends_line() {
                line_end.forward_to_line_end();
            }
            let text = buffer.text(&from, &line_end, false).to_string();
            if indent {
                if !text.trim().is_empty() {
                    buffer.insert(&mut from, &unit);
                }
            } else {
                let n = textfind::unindent_len(&text, &unit);
                if n > 0 {
                    let mut to = from.clone();
                    to.forward_chars(n as i32);
                    buffer.delete(&mut from, &mut to);
                }
            }
        }
        buffer.end_user_action();
        if self.state.borrow().anchor.is_none() && start != end {
            if let (Some(from), Some(mut to)) = (buffer.iter_at_line(first), buffer.iter_at_line(last)) {
                if !to.ends_line() {
                    to.forward_to_line_end();
                }
                buffer.select_range(&to, &from);
            }
        }
        self.quiet.set(false);
        true
    }
}

fn is_modifier(key: Key) -> bool {
    matches!(
        key,
        Key::Shift_L | Key::Shift_R | Key::Control_L | Key::Control_R | Key::Alt_L | Key::Alt_R | Key::Meta_L | Key::Meta_R | Key::Super_L | Key::Super_R | Key::ISO_Level3_Shift | Key::Caps_Lock
    )
}

// Nano's main keys. Ctrl+/ and Ctrl+_ need Shift on some layouts, so Shift is allowed there.
fn main_key(key: Key, ctrl: bool, alt: bool, shift: bool) -> Option<Cmd> {
    if alt && key == Key::bracketright {
        return Some(Cmd::Bracket);
    }
    if ctrl && !alt && matches!(key, Key::slash | Key::underscore | Key::backslash) {
        return Some(if key == Key::backslash { Cmd::Replace } else { Cmd::GoTo });
    }
    if !ctrl && !alt && key == Key::F3 {
        return Some(if shift { Cmd::Previous } else { Cmd::Next });
    }
    if ctrl && !alt && !shift {
        return match key.to_lower() {
            Key::g => Some(Cmd::Help),
            Key::f | Key::w => Some(Cmd::WhereIs),
            Key::b => Some(Cmd::WhereWas),
            Key::r => Some(Cmd::Replace),
            Key::k => Some(Cmd::Cut),
            Key::u => Some(Cmd::Paste),
            _ => None,
        };
    }
    if alt && !ctrl {
        return match key.to_lower() {
            Key::u => Some(Cmd::Undo),
            Key::e => Some(Cmd::Redo),
            Key::a => Some(Cmd::Mark),
            Key::_6 | Key::asciicircum => Some(Cmd::Copy),
            Key::b | Key::q => Some(Cmd::Previous),
            Key::f | Key::w => Some(Cmd::Next),
            Key::g => Some(Cmd::GoTo),
            Key::n => Some(Cmd::Numbers),
            Key::s => Some(Cmd::Wrap),
            Key::i => Some(Cmd::Indent),
            _ => None,
        };
    }
    None
}

// Arrows and Tab walk the answers of the replace question.
fn choice_step(key: Key, chord: bool) -> Option<isize> {
    if chord {
        return None;
    }
    match key {
        Key::Right | Key::Down | Key::KP_Right | Key::KP_Down | Key::Tab => Some(1),
        Key::Left | Key::Up | Key::KP_Left | Key::KP_Up | Key::ISO_Left_Tab => Some(-1),
        _ => None,
    }
}

fn outside_key(key: Key, mods: ModifierType) -> Option<Cmd> {
    if !mods.contains(ModifierType::CONTROL_MASK) || mods.contains(ModifierType::ALT_MASK) {
        return None;
    }
    match key.to_lower() {
        Key::s => Some(Cmd::Save),
        Key::d => Some(Cmd::Discard),
        Key::z if mods.contains(ModifierType::SHIFT_MASK) => Some(Cmd::Redo),
        Key::z => Some(Cmd::Undo),
        _ => None,
    }
}

fn prompt_key(mode: Mode, key: Key, ctrl: bool, alt: bool) -> Option<Cmd> {
    if key == Key::Escape {
        return Some(Cmd::Cancel);
    }
    let key = key.to_lower();
    match (ctrl, alt, key) {
        (true, false, Key::g) => Some(Cmd::Help),
        (true, false, Key::c) => Some(Cmd::Cancel),
        (true, false, Key::p) => Some(Cmd::Older),
        (true, false, Key::n) => Some(Cmd::Newer),
        (true, false, Key::t) if mode == Mode::Search || mode == Mode::Line => Some(Cmd::SwapGoTo),
        (true, false, Key::r) if mode.searching() => Some(Cmd::SwapReplace),
        (false, true, Key::c) if mode.searching() => Some(Cmd::Case),
        (false, true, Key::r) if mode.searching() => Some(Cmd::Regexp),
        (false, true, Key::b) if mode.searching() => Some(Cmd::Backwards),
        _ => None,
    }
}

// With the mark set, moving the cursor selects, as Shift does.
fn movement(key: Key, ctrl: bool) -> Option<(gtk::MovementStep, i32)> {
    use gtk::MovementStep as Step;
    Some(match key {
        Key::Left | Key::KP_Left => (if ctrl { Step::Words } else { Step::VisualPositions }, -1),
        Key::Right | Key::KP_Right => (if ctrl { Step::Words } else { Step::VisualPositions }, 1),
        Key::Up | Key::KP_Up => (if ctrl { Step::Paragraphs } else { Step::DisplayLines }, -1),
        Key::Down | Key::KP_Down => (if ctrl { Step::Paragraphs } else { Step::DisplayLines }, 1),
        Key::Home | Key::KP_Home => (if ctrl { Step::BufferEnds } else { Step::DisplayLineEnds }, -1),
        Key::End | Key::KP_End => (if ctrl { Step::BufferEnds } else { Step::DisplayLineEnds }, 1),
        Key::Page_Up | Key::KP_Page_Up => (Step::Pages, -1),
        Key::Page_Down | Key::KP_Page_Down => (Step::Pages, 1),
        _ => return None,
    })
}

// Nano's prompt, with the options that are on and the last search, which Enter on an empty answer repeats.
fn prompt_text(replace: bool, options: Options, backwards: bool, last: Option<&str>) -> String {
    let mut text = String::from(if replace { "Search (to replace)" } else { "Search" });
    if options.case {
        text.push_str(" [Case Sensitive]");
    }
    if options.regex {
        text.push_str(" [Regexp]");
    }
    if backwards {
        text.push_str(" [Backwards]");
    }
    if let Some(last) = last {
        text.push_str(&format!(" [{}]", short(last)));
    }
    text.push(':');
    text
}

fn short(text: &str) -> String {
    let first = text.lines().next().unwrap_or("");
    if first.chars().count() > 20 || first.len() < text.len() {
        format!("{}...", first.chars().take(20).collect::<String>())
    } else {
        first.to_string()
    }
}

// The match to go to from char `at`. Inclusive takes a match starting right at `at`. True when it went round the end.
fn pick(hits: &[(usize, usize)], at: usize, backwards: bool, inclusive: bool) -> (usize, bool) {
    if backwards {
        match hits.iter().rposition(|hit| hit.0 < at || (inclusive && hit.0 == at)) {
            Some(index) => (index, false),
            None => (hits.len() - 1, true),
        }
    } else {
        match hits.iter().position(|hit| hit.0 > at || (inclusive && hit.0 == at)) {
            Some(index) => (index, false),
            None => (0, true),
        }
    }
}

fn tier_note(tier: Tier) -> &'static str {
    match tier {
        Tier::Exact => "",
        Tier::Loose => ", ignoring accents and separators",
        Tier::Close => ", close match",
    }
}

fn count_text(index: usize, total: usize, tier: Tier) -> String {
    format!("{} of {}{}", index + 1, total, tier_note(tier))
}

fn found_text(index: usize, total: usize, tier: Tier, wrapped: bool, only: bool) -> String {
    let head = if only || total == 1 {
        "This is the only occurrence".to_string()
    } else if wrapped {
        format!("Search Wrapped, match {} of {}", index + 1, total)
    } else {
        format!("Match {} of {}", index + 1, total)
    };
    format!("{head}{}", tier_note(tier))
}

// Like nano's ^C location: lines and columns from 1, the column total one past the line's end.
fn location(line: usize, lines: usize, column: usize, width: usize) -> String {
    format!("line {}/{} ({}%), col {}/{}", line + 1, lines, (line + 1) * 100 / lines.max(1), column + 1, width + 1)
}

// The replacement for one match. With a regular expression, $1 and ${name} take the match's groups.
fn expand(found: &str, with: &str, regex: Option<&Regex>) -> String {
    match regex.and_then(|regex| regex.captures(found)) {
        Some(groups) => {
            let mut out = String::new();
            groups.expand(with, &mut out);
            out
        }
        None => with.to_string(),
    }
}

// `text` with the char ranges (sorted, not overlapping) replaced. Returns the text, the count and the char offset after the last replacement.
fn rebuild(text: &str, ranges: &[(usize, usize)], mut with: impl FnMut(&str) -> String) -> (String, usize, usize) {
    let bytes: Vec<usize> = text.char_indices().map(|(at, _)| at).chain(std::iter::once(text.len())).collect();
    let byte = |at: usize| bytes[at.min(bytes.len() - 1)];
    let (mut out, mut count, mut kept, mut cursor) = (String::with_capacity(text.len()), 0, 0, 0);
    for &(start, end) in ranges {
        if start < kept || end < start {
            continue;
        }
        out.push_str(&text[byte(kept)..byte(start)]);
        let new = with(&text[byte(start)..byte(end)]);
        out.push_str(&new);
        cursor = out.chars().count();
        kept = end;
        count += 1;
    }
    out.push_str(&text[byte(kept)..]);
    (out, count, cursor)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_next_match_and_goes_round() {
        let hits = [(2, 4), (10, 12), (20, 22)];
        assert_eq!(pick(&hits, 10, false, true), (1, false));
        assert_eq!(pick(&hits, 10, false, false), (2, false));
        assert_eq!(pick(&hits, 21, false, false), (0, true));
        assert_eq!(pick(&hits, 10, true, false), (0, false));
        assert_eq!(pick(&hits, 2, true, false), (2, true));
    }

    #[test]
    fn arrows_and_tab_walk_the_replace_answers() {
        assert_eq!(choice_step(Key::Right, false), Some(1));
        assert_eq!(choice_step(Key::Tab, false), Some(1));
        assert_eq!(choice_step(Key::ISO_Left_Tab, false), Some(-1));
        assert_eq!(choice_step(Key::Up, false), Some(-1));
        assert_eq!(choice_step(Key::Right, true), None);
        assert_eq!(choice_step(Key::y, false), None);
    }

    #[test]
    fn keys_run_elsewhere_still_name_their_command() {
        let ctrl = ModifierType::CONTROL_MASK;
        assert_eq!(outside_key(Key::s, ctrl), Some(Cmd::Save));
        assert_eq!(outside_key(Key::D, ctrl | ModifierType::SHIFT_MASK), Some(Cmd::Discard));
        assert_eq!(outside_key(Key::Z, ctrl | ModifierType::SHIFT_MASK), Some(Cmd::Redo));
        assert_eq!(outside_key(Key::s, ModifierType::empty()), None);
        assert_eq!(outside_key(Key::s, ctrl | ModifierType::ALT_MASK), None);
    }

    #[test]
    fn messages_follow_nano() {
        assert_eq!(found_text(0, 1, Tier::Exact, false, false), "This is the only occurrence");
        assert_eq!(found_text(0, 3, Tier::Exact, true, false), "Search Wrapped, match 1 of 3");
        assert_eq!(found_text(1, 3, Tier::Loose, false, false), "Match 2 of 3, ignoring accents and separators");
        assert_eq!(prompt_text(true, Options { case: true, regex: false }, true, Some("foo")), "Search (to replace) [Case Sensitive] [Backwards] [foo]:");
        assert_eq!(location(0, 3, 0, 11), "line 1/3 (33%), col 1/12");
    }

    #[test]
    fn replaces_ranges_in_one_pass() {
        assert_eq!(rebuild("åa åa", &[(1, 2), (4, 5)], |_| "bb".into()), ("åbb åbb".to_string(), 2, 7));
        assert_eq!(rebuild("abc", &[], |_| "x".into()), ("abc".to_string(), 0, 0));
    }

    #[test]
    fn regex_replacements_use_groups() {
        let regex = Regex::new(r"(\w+)@(\w+)").unwrap();
        assert_eq!(expand("bo@host", "$2:$1", Some(&regex)), "host:bo");
        assert_eq!(expand("bo@host", "$2:$1", None), "$2:$1");
    }
}
