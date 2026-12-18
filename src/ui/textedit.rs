// Find, replace, go to line, word wrap and the cursor position for a text view being edited.
// The quick view pane and the F3 window each own one. The window's key handler asks it first.

use std::cell::Cell;
use std::ops::Deref;
use std::rc::{Rc, Weak};

use relm4::gtk;
use relm4::gtk::gdk::{Key, ModifierType};
use relm4::gtk::prelude::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Bar {
    Find,
    Replace,
    Line,
}

// The widgets' own handlers hold only a weak reference, else the bar would keep a closed F3 window's text alive.
#[derive(Clone)]
pub struct EditTools(Rc<Parts>);

pub struct Parts {
    pub root: gtk::Box,
    view: gtk::TextView,
    find_row: gtk::Box,
    replace_row: gtk::Box,
    line_row: gtk::Box,
    find: gtk::Entry,
    replace: gtk::Entry,
    line: gtk::Entry,
    case: gtk::CheckButton,
    wrap: gtk::ToggleButton,
    note: gtk::Label,
    position: gtk::Label,
    // Typing in the find field selects as it goes. A jump made by the tools does not count as typing.
    quiet: Cell<bool>,
}

impl Deref for EditTools {
    type Target = Parts;
    fn deref(&self) -> &Parts {
        &self.0
    }
}

fn tool_button(label: &str) -> gtk::Button {
    let button = gtk::Button::with_label(label);
    button.set_focus_on_click(false);
    button.add_css_class("edit-tool");
    button
}

fn row() -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    row.set_visible(false);
    row
}

impl EditTools {
    pub fn new(view: &gtk::TextView) -> Self {
        let caption = rust_commander::commands::caption;
        let root = gtk::Box::new(gtk::Orientation::Vertical, 4);
        root.add_css_class("edit-tools");
        root.set_margin_start(4);
        root.set_margin_end(4);
        root.set_margin_top(4);
        root.set_margin_bottom(4);
        root.set_visible(false);

        let find_row = row();
        let find = gtk::Entry::new();
        find.set_hexpand(true);
        find.set_placeholder_text(Some("Find"));
        let prev = tool_button(&caption("Shift+F3", "Previous"));
        let next = tool_button(&caption("F3", "Next"));
        let case = gtk::CheckButton::with_label("Match case");
        case.set_focus_on_click(false);
        let close = tool_button("✕");
        close.set_tooltip_text(Some("Close (Escape)"));
        find_row.append(&find);
        find_row.append(&prev);
        find_row.append(&next);
        find_row.append(&case);
        find_row.append(&close);

        let replace_row = row();
        let replace = gtk::Entry::new();
        replace.set_hexpand(true);
        replace.set_placeholder_text(Some("Replace with"));
        let one = tool_button("Replace");
        let all = tool_button("Replace all");
        replace_row.append(&replace);
        replace_row.append(&one);
        replace_row.append(&all);

        let line_row = row();
        let line = gtk::Entry::new();
        line.set_hexpand(true);
        line.set_input_purpose(gtk::InputPurpose::Digits);
        line.set_placeholder_text(Some("Go to line, then Enter"));
        let line_close = tool_button("✕");
        line_close.set_tooltip_text(Some("Close (Escape)"));
        line_row.append(&line);
        line_row.append(&line_close);

        let status_row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        let note = gtk::Label::new(None);
        note.set_xalign(0.0);
        note.set_hexpand(true);
        note.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let open_find = tool_button(&caption("Ctrl+F", "Find"));
        let open_replace = tool_button(&caption("Ctrl+H", "Replace"));
        let open_line = tool_button(&caption("Ctrl+G", "Line"));
        let wrap = gtk::ToggleButton::with_label(&caption("Alt+Z", "Wrap"));
        wrap.set_focus_on_click(false);
        wrap.add_css_class("edit-tool");
        let position = gtk::Label::new(Some("Ln 1, Col 1"));
        position.set_margin_start(8);
        status_row.append(&note);
        status_row.append(&open_find);
        status_row.append(&open_replace);
        status_row.append(&open_line);
        status_row.append(&wrap);
        status_row.append(&position);

        root.append(&find_row);
        root.append(&replace_row);
        root.append(&line_row);
        root.append(&status_row);

        let tools = EditTools(Rc::new(Parts {
            root,
            view: view.clone(),
            find_row,
            replace_row,
            line_row,
            find,
            replace,
            line,
            case,
            wrap,
            note,
            position,
            quiet: Cell::new(false),
        }));

        let t = tools.weak();
        prev.connect_clicked(move |_| {
            let Some(t) = upgrade(&t) else { return };
            t.find_step(false);
        });
        let t = tools.weak();
        next.connect_clicked(move |_| {
            let Some(t) = upgrade(&t) else { return };
            t.find_step(true);
        });
        let t = tools.weak();
        close.connect_clicked(move |_| {
            if let Some(t) = upgrade(&t) {
                t.close_bar();
            }
        });
        let t = tools.weak();
        line_close.connect_clicked(move |_| {
            if let Some(t) = upgrade(&t) {
                t.close_bar();
            }
        });
        let t = tools.weak();
        one.connect_clicked(move |_| {
            if let Some(t) = upgrade(&t) {
                t.replace_one();
            }
        });
        let t = tools.weak();
        all.connect_clicked(move |_| {
            let Some(t) = upgrade(&t) else { return };
            t.replace_all();
        });
        let t = tools.weak();
        open_find.connect_clicked(move |_| {
            if let Some(t) = upgrade(&t) {
                t.open(Bar::Find);
            }
        });
        let t = tools.weak();
        open_replace.connect_clicked(move |_| {
            if let Some(t) = upgrade(&t) {
                t.open(Bar::Replace);
            }
        });
        let t = tools.weak();
        open_line.connect_clicked(move |_| {
            if let Some(t) = upgrade(&t) {
                t.open(Bar::Line);
            }
        });
        let t = tools.weak();
        tools.wrap.connect_toggled(move |button| {
            let Some(t) = upgrade(&t) else { return };
            t.view.set_wrap_mode(if button.is_active() { gtk::WrapMode::WordChar } else { gtk::WrapMode::None });
        });
        let t = tools.weak();
        tools.find.connect_changed(move |_| {
            let Some(t) = upgrade(&t) else { return };
            if !t.quiet.get() {
                t.find_typed();
            }
        });
        let t = tools.weak();
        tools.case.connect_toggled(move |_| {
            if let Some(t) = upgrade(&t) {
                t.find_typed();
            }
        });
        // The buffer outlives nothing here: weak references, so closing the F3 window frees the view and its text.
        let (position, root) = (tools.position.downgrade(), tools.root.downgrade());
        view.buffer().connect_mark_set(move |buffer, _, mark| {
            if let (Some(position), Some(root), true) = (position.upgrade(), root.upgrade(), *mark == buffer.get_insert()) {
                paint_position(buffer, &position, &root);
            }
        });
        let (position, root) = (tools.position.downgrade(), tools.root.downgrade());
        view.buffer().connect_changed(move |buffer| {
            if let (Some(position), Some(root)) = (position.upgrade(), root.upgrade()) {
                paint_position(buffer, &position, &root);
            }
        });
        tools
    }

    fn weak(&self) -> Weak<Parts> {
        Rc::downgrade(&self.0)
    }

    // Editing starts: the status row shows, the bars stay closed.
    pub fn start(&self) {
        self.hide_bars();
        self.note.set_text("");
        self.root.set_visible(true);
        self.view.set_wrap_mode(if self.wrap.is_active() { gtk::WrapMode::WordChar } else { gtk::WrapMode::None });
        self.paint_position();
    }

    // Editing ends. Viewing never wraps, so the next file looks as before.
    pub fn stop(&self) {
        self.hide_bars();
        self.root.set_visible(false);
        self.view.set_wrap_mode(gtk::WrapMode::None);
    }

    pub fn is_open(&self) -> bool {
        self.find_row.is_visible() || self.line_row.is_visible()
    }

    fn hide_bars(&self) {
        self.find_row.set_visible(false);
        self.replace_row.set_visible(false);
        self.line_row.set_visible(false);
        self.find.remove_css_class("error");
        self.line.remove_css_class("error");
    }

    pub fn open(&self, bar: Bar) {
        if !self.root.is_visible() {
            return;
        }
        self.note.set_text("");
        match bar {
            Bar::Find | Bar::Replace => {
                self.line_row.set_visible(false);
                self.find_row.set_visible(true);
                self.replace_row.set_visible(bar == Bar::Replace);
                // A one-line selection is what you want to find, as in Notepad.
                let buffer = self.view.buffer();
                if let Some((start, end)) = buffer.selection_bounds() {
                    let picked = buffer.text(&start, &end, false);
                    if !picked.is_empty() && !picked.contains('\n') {
                        self.quiet.set(true);
                        self.find.set_text(&picked);
                        self.quiet.set(false);
                    }
                }
                self.find.grab_focus();
            }
            Bar::Line => {
                self.find_row.set_visible(false);
                self.replace_row.set_visible(false);
                self.line_row.set_visible(true);
                self.line.remove_css_class("error");
                let here = self.view.buffer().iter_at_mark(&self.view.buffer().get_insert());
                self.line.set_text(&(here.line() + 1).to_string());
                self.line.grab_focus();
            }
        }
    }

    pub fn close_bar(&self) {
        self.hide_bars();
        self.view.grab_focus();
    }

    pub fn toggle_wrap(&self) {
        self.wrap.set_active(!self.wrap.is_active());
    }

    fn flags(&self) -> gtk::TextSearchFlags {
        if self.case.is_active() {
            gtk::TextSearchFlags::TEXT_ONLY
        } else {
            gtk::TextSearchFlags::TEXT_ONLY | gtk::TextSearchFlags::CASE_INSENSITIVE
        }
    }

    fn pick(&self, start: &gtk::TextIter, end: &gtk::TextIter) {
        let buffer = self.view.buffer();
        buffer.select_range(start, end);
        self.view.scroll_to_mark(&buffer.get_insert(), 0.1, false, 0.0, 0.0);
    }

    // Typing in the find field keeps the match under the cursor and grows it, instead of jumping on.
    fn find_typed(&self) {
        let needle = self.find.text();
        self.find.remove_css_class("error");
        self.note.set_text("");
        if needle.is_empty() {
            return;
        }
        let buffer = self.view.buffer();
        let from = buffer.selection_bounds().map(|(start, _)| start).unwrap_or_else(|| buffer.iter_at_mark(&buffer.get_insert()));
        let hit = from.forward_search(&needle, self.flags(), None).or_else(|| buffer.start_iter().forward_search(&needle, self.flags(), None));
        match hit {
            Some((start, end)) => self.pick(&start, &end),
            None => self.not_found(&needle),
        }
    }

    // The next or previous match, round the end of the text. False when there is none.
    pub fn find_step(&self, forward: bool) -> bool {
        let needle = self.find.text();
        if needle.is_empty() {
            self.open(Bar::Find);
            return false;
        }
        self.find.remove_css_class("error");
        self.note.set_text("");
        let buffer = self.view.buffer();
        let cursor = buffer.iter_at_mark(&buffer.get_insert());
        let (start, end) = buffer.selection_bounds().unwrap_or((cursor, cursor));
        let flags = self.flags();
        let hit = if forward {
            end.forward_search(&needle, flags, None).or_else(|| buffer.start_iter().forward_search(&needle, flags, None))
        } else {
            start.backward_search(&needle, flags, None).or_else(|| buffer.end_iter().backward_search(&needle, flags, None))
        };
        match hit {
            Some((start, end)) => {
                self.pick(&start, &end);
                true
            }
            None => {
                self.not_found(&needle);
                false
            }
        }
    }

    fn not_found(&self, needle: &str) {
        self.find.add_css_class("error");
        self.note.set_text(&format!("“{needle}” not found"));
    }

    // Replaces the selection when it is a match, then goes to the next one.
    pub fn replace_one(&self) {
        let needle = self.find.text().to_string();
        if needle.is_empty() || !self.view.is_editable() {
            return;
        }
        let buffer = self.view.buffer();
        if let Some((mut start, mut end)) = buffer.selection_bounds() {
            if same_text(&buffer.text(&start, &end, false), &needle, self.case.is_active()) {
                buffer.begin_user_action();
                buffer.delete(&mut start, &mut end);
                buffer.insert(&mut start, &self.replace.text());
                buffer.end_user_action();
            }
        }
        self.find_step(true);
    }

    // One undo step brings every replacement back.
    pub fn replace_all(&self) -> usize {
        let needle = self.find.text().to_string();
        if needle.is_empty() || !self.view.is_editable() {
            return 0;
        }
        let buffer = self.view.buffer();
        let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false).to_string();
        let (out, count) = replace_text(&text, &needle, &self.replace.text(), self.case.is_active());
        if count == 0 {
            self.not_found(&needle);
            return 0;
        }
        let line = buffer.iter_at_mark(&buffer.get_insert()).line();
        buffer.begin_user_action();
        let (mut start, mut end) = (buffer.start_iter(), buffer.end_iter());
        buffer.delete(&mut start, &mut end);
        buffer.insert(&mut start, &out);
        buffer.end_user_action();
        let back = buffer.iter_at_line(line).unwrap_or_else(|| buffer.end_iter());
        buffer.place_cursor(&back);
        self.view.scroll_to_mark(&buffer.get_insert(), 0.1, false, 0.0, 0.0);
        self.find.remove_css_class("error");
        self.note.set_text(&format!("Replaced {count}"));
        count
    }

    // Line numbers start at 1. One past the end goes to the last line.
    pub fn go_to_line(&self) -> bool {
        let buffer = self.view.buffer();
        let Some(wanted) = parse_line(&self.line.text()) else {
            self.line.add_css_class("error");
            return false;
        };
        let line = wanted.min(buffer.line_count().max(1) as usize) - 1;
        let Some(at) = buffer.iter_at_line(line as i32) else {
            self.line.add_css_class("error");
            return false;
        };
        buffer.place_cursor(&at);
        self.view.scroll_to_mark(&buffer.get_insert(), 0.1, true, 0.0, 0.3);
        self.close_bar();
        true
    }

    // The smoke test fills the fields as typing would.
    pub fn fill(&self, find: &str, with: &str, line: &str) {
        self.quiet.set(true);
        self.find.set_text(find);
        self.quiet.set(false);
        self.replace.set_text(with);
        self.line.set_text(line);
    }

    fn paint_position(&self) {
        paint_position(&self.view.buffer(), &self.position, &self.root);
    }

    fn in_bar(&self, widget: &gtk::Widget) -> bool {
        widget.is_ancestor(&self.root)
    }

    // Whether the keys belong to this editor: its text or its bars has the focus.
    pub fn owns(&self, focused: Option<&gtk::Widget>) -> bool {
        focused.is_some_and(|widget| widget == self.view.upcast_ref::<gtk::Widget>() || self.in_bar(widget))
    }

    // Keys of the editor. Called only while editing. True when the key was used here.
    pub fn key(&self, controller: &gtk::EventControllerKey, key: Key, mods: ModifierType, focused: Option<&gtk::Widget>) -> bool {
        let ctrl = mods.contains(ModifierType::CONTROL_MASK);
        let alt = mods.contains(ModifierType::ALT_MASK);
        let shift = mods.contains(ModifierType::SHIFT_MASK);
        match key {
            Key::f | Key::F if ctrl && !alt && !shift => {
                self.open(Bar::Find);
                return true;
            }
            Key::h | Key::H if ctrl && !alt && !shift => {
                self.open(Bar::Replace);
                return true;
            }
            Key::g | Key::G if ctrl && !alt && !shift => {
                self.open(Bar::Line);
                return true;
            }
            Key::F3 if !ctrl && !alt => {
                self.find_step(!shift);
                return true;
            }
            Key::z | Key::Z if alt && !ctrl && !shift => {
                self.toggle_wrap();
                return true;
            }
            Key::Escape if self.is_open() => {
                self.close_bar();
                return true;
            }
            _ => {}
        }
        let Some(widget) = focused.filter(|widget| self.in_bar(widget)) else { return false };
        if !ctrl && !alt && matches!(key, Key::Return | Key::KP_Enter | Key::ISO_Enter) {
            if widget.is_ancestor(&self.line) || widget == self.line.upcast_ref::<gtk::Widget>() {
                self.go_to_line();
            } else if (widget.is_ancestor(&self.replace) || widget == self.replace.upcast_ref::<gtk::Widget>()) && !shift {
                self.replace_one();
            } else {
                self.find_step(!shift);
            }
            return true;
        }
        if !ctrl && !alt && matches!(key, Key::Tab | Key::ISO_Left_Tab) {
            // Tab steps between the find and replace fields. The window would otherwise take it.
            if self.replace_row.is_visible() {
                if widget.is_ancestor(&self.find) || widget == self.find.upcast_ref::<gtk::Widget>() {
                    self.replace.grab_focus();
                } else {
                    self.find.grab_focus();
                }
            }
            return true;
        }
        // Save, discard, leave, F1 and F12 work from the bar as from the text.
        if super::shell::edit_command(key, mods) {
            return false;
        }
        controller.forward(widget);
        true
    }
}

fn upgrade(weak: &Weak<Parts>) -> Option<EditTools> {
    weak.upgrade().map(EditTools)
}

fn paint_position(buffer: &gtk::TextBuffer, position: &gtk::Label, root: &gtk::Box) {
    if !root.is_visible() {
        return;
    }
    let at = buffer.iter_at_mark(&buffer.get_insert());
    position.set_text(&format!("Ln {}, Col {}", at.line() + 1, at.line_offset() + 1));
}

fn same_text(found: &str, needle: &str, case: bool) -> bool {
    if case {
        found == needle
    } else {
        found.chars().count() == needle.chars().count() && found.chars().zip(needle.chars()).all(|(a, b)| same_char(a, b))
    }
}

fn same_char(a: char, b: char) -> bool {
    a == b || a.to_lowercase().eq(b.to_lowercase())
}

// Every match of `needle` in `text`, left to right, without overlaps. Returns the new text and the count.
fn replace_text(text: &str, needle: &str, with: &str, case: bool) -> (String, usize) {
    if needle.is_empty() {
        return (text.to_string(), 0);
    }
    if case {
        let count = text.matches(needle).count();
        return (text.replace(needle, with), count);
    }
    let wanted: Vec<char> = needle.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut count = 0;
    let mut rest = text;
    while !rest.is_empty() {
        let mut chars = rest.char_indices();
        let mut matched = None;
        for (n, want) in wanted.iter().enumerate() {
            match chars.next() {
                Some((_, have)) if same_char(have, *want) => {
                    if n + 1 == wanted.len() {
                        matched = Some(chars.next().map(|(at, _)| at).unwrap_or(rest.len()));
                    }
                }
                _ => break,
            }
        }
        if let Some(len) = matched {
            out.push_str(with);
            rest = &rest[len..];
            count += 1;
        } else {
            let step = rest.chars().next().map(char::len_utf8).unwrap_or(1);
            out.push_str(&rest[..step]);
            rest = &rest[step..];
        }
    }
    (out, count)
}

fn parse_line(text: &str) -> Option<usize> {
    text.trim().parse::<usize>().ok().filter(|line| *line > 0)
}

#[cfg(test)]
mod tests {
    use super::{parse_line, replace_text, same_text};

    #[test]
    fn replace_all_ignores_case_unless_asked() {
        assert_eq!(replace_text("Foo foo FOO", "foo", "x", false), ("x x x".to_string(), 3));
        assert_eq!(replace_text("Foo foo FOO", "foo", "x", true), ("Foo x FOO".to_string(), 1));
        assert_eq!(replace_text("Åsa åsa", "åSA", "Bo", false), ("Bo Bo".to_string(), 2));
    }

    #[test]
    fn replace_all_does_not_run_into_its_own_replacement() {
        assert_eq!(replace_text("aaa", "a", "aa", false), ("aaaaaa".to_string(), 3));
        assert_eq!(replace_text("aaaa", "aa", "b", false), ("bb".to_string(), 2));
        assert_eq!(replace_text("abc", "", "x", false), ("abc".to_string(), 0));
        assert_eq!(replace_text("ab", "abc", "x", false), ("ab".to_string(), 0));
    }

    #[test]
    fn a_selection_matches_the_find_text_by_case_choice() {
        assert!(same_text("Hello", "hello", false));
        assert!(!same_text("Hello", "hello", true));
        assert!(!same_text("Hell", "hello", false));
    }

    #[test]
    fn line_numbers_start_at_one() {
        assert_eq!(parse_line(" 12 "), Some(12));
        assert_eq!(parse_line("0"), None);
        assert_eq!(parse_line("x"), None);
    }
}
