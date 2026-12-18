use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use relm4::gtk;
use relm4::gtk::prelude::*;
use relm4::prelude::*;
use relm4::RelmWidgetExt;

use rust_commander::imageview;
use rust_commander::lister::{self, Charset, PreviewBody, ViewMode};
use rust_commander::state::PaneId;

use crate::ui::msg::Msg;

use super::{App, ImageUi, ListerUi, QuickEdit};

impl App {
    pub(in crate::ui::app) fn open_viewer(&mut self, sender: &ComponentSender<Self>) {
        if self.inside_archive() {
            self.open_member(sender);
            return;
        }
        let image = self
            .state
            .cursor_entry(self.state.active)
            .is_some_and(|entry| !entry.is_dir() && imageview::is_image(&entry.name));
        if image {
            self.open_image(sender);
        } else {
            self.open_lister(sender);
        }
    }

    pub(in crate::ui::app) fn open_image(&mut self, sender: &ComponentSender<Self>) {
        let Some(path) = self.file_under_cursor() else { return };
        let id = self.state.active;
        let files = self.image_files(id);
        let Some(index) = files.iter().position(|item| item == &path) else { return };
        self.present_image(files, index, None, sender);
    }

    fn present_image(&mut self, files: Vec<PathBuf>, index: usize, held: Option<Vec<u8>>, sender: &ComponentSender<Self>) {
        let Some(path) = files.get(index).cloned() else { return };
        if !self.close_lister() {
            return;
        }
        self.close_image();
        self.image_token = self.image_token.wrapping_add(1);
        let token = self.image_token;
        let window = gtk::Window::new();
        window.set_title(Some(&path.display().to_string()));
        window.set_transient_for(Some(&self.shell.window));
        window.set_default_width(800);
        window.set_default_height(600);
        let picture = gtk::Picture::new();
        let wait = crate::ui::row::dot_spin();
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&picture));
        overlay.add_overlay(&wait);
        let scroll = gtk::ScrolledWindow::new();
        scroll.set_child(Some(&overlay));
        scroll.set_hexpand(true);
        scroll.set_vexpand(true);
        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        bar.add_css_class("fbar");
        bar.set_margin_all(4);
        let scale = gtk::Button::with_label("S Fit");
        scale.add_css_class("fkey");
        scale.set_hexpand(true);
        let tx_scale = sender.input_sender().clone();
        crate::ui::shell::on_click(&scale, move || tx_scale.emit(Msg::ToggleImageScale));
        bar.append(&scale);
        bar.set_visible(self.cfg.mode_buttons);
        let column = gtk::Box::new(gtk::Orientation::Vertical, 0);
        column.append(&scroll);
        column.append(&bar);
        window.set_child(Some(&column));
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let tx = sender.input_sender().clone();
        keys.connect_key_pressed(move |_, key, _, mods| {
            if crate::ui::shell::claim_f12(key, mods) {
                return gtk::glib::Propagation::Stop;
            }
            tx.emit(Msg::Key(key, mods));
            gtk::glib::Propagation::Stop
        });
        keys.connect_key_released(|_, key, _, _| crate::ui::shell::release_f12(key));
        window.add_controller(keys);
        let tx = sender.input_sender().clone();
        window.connect_close_request(move |_| {
            tx.emit(Msg::ImageClosed(token));
            gtk::glib::Propagation::Proceed
        });
        window.present();
        let ui = ImageUi { window, picture, scroll, bar, scale, files, index, generation: 0, token, fit: true, wait, held };
        apply_image_scale(&ui);
        self.image = Some(ui);
        self.load_image(sender);
    }

    pub(in crate::ui::app) fn load_image(&mut self, sender: &ComponentSender<Self>) {
        self.image_gen = self.image_gen.wrapping_add(1);
        let generation = self.image_gen;
        let Some(ui) = self.image.as_mut() else { return };
        ui.generation = generation;
        let held = ui.held.clone();
        let fit = ui.fit;
        if let Some(bytes) = held {
            let title = ui.files.get(ui.index).map(|path| path.display().to_string()).unwrap_or_default();
            ui.window.set_title(Some(&title));
            crate::ui::row::set_dot_spin(&ui.wait, true);
            let live = Arc::clone(&self.image_live);
            live.store(generation, Ordering::Relaxed);
            let tx = sender.input_sender().clone();
            std::thread::spawn(move || {
                if live.load(Ordering::Relaxed) != generation {
                    return;
                }
                let edge = if fit { imageview::MAX_EDGE } else { u32::MAX };
                let body = match imageview::decode_bytes(&bytes, edge) {
                    Ok(img) => PreviewBody::Image { width: img.width, height: img.height, pixels: img.pixels },
                    Err(err) => PreviewBody::Text(err),
                };
                if live.load(Ordering::Relaxed) != generation {
                    return;
                }
                tx.emit(Msg::ImageReady { generation, body });
            });
            return;
        }
        let Some(path) = ui.files.get(ui.index).cloned() else { return };
        let fit = ui.fit;
        crate::ui::row::set_dot_spin(&ui.wait, true);
        ui.window.set_title(Some(&path.display().to_string()));
        let live = Arc::clone(&self.image_live);
        live.store(generation, Ordering::Relaxed);
        let tx = sender.input_sender().clone();
        std::thread::spawn(move || {
            if live.load(Ordering::Relaxed) != generation {
                return;
            }
            let edge = if fit { imageview::MAX_EDGE } else { u32::MAX };
            let body = preview_body(&path, edge);
            if live.load(Ordering::Relaxed) != generation {
                return;
            }
            tx.emit(Msg::ImageReady { generation, body });
        });
    }

    pub(in crate::ui::app) fn show_image(&mut self, generation: u64, body: PreviewBody) {
        let picture = self
            .image
            .as_ref()
            .filter(|ui| ui.generation == generation)
            .map(|ui| ui.picture.clone());
        let Some(picture) = picture else { return };
        if let Some(ui) = self.image.as_ref().filter(|ui| ui.generation == generation) {
            crate::ui::row::set_dot_spin(&ui.wait, false);
        }
        let fit = self.image.as_ref().is_some_and(|ui| ui.fit);
        match body {
            PreviewBody::Image { width, height, pixels } => {
                set_texture(&picture, width, height, &pixels);
                picture.set_size_request(if fit { -1 } else { width as i32 }, if fit { -1 } else { height as i32 });
            }
            PreviewBody::Text(err) => self.status = err,
            // The F3 window only ever shows an image or an error.
            PreviewBody::Audio => {}
        }
    }

    pub(in crate::ui::app) fn step_image(&mut self, delta: isize, sender: &ComponentSender<Self>) {
        let Some(ui) = self.image.as_mut() else { return };
        let Some(next) = imageview::step_index(ui.files.len(), ui.index, delta) else { return };
        ui.index = next;
        self.load_image(sender);
    }

    pub(in crate::ui::app) fn close_image(&mut self) {
        self.image_gen = self.image_gen.wrapping_add(1);
        self.image_live.store(self.image_gen, Ordering::Relaxed);
        if let Some(ui) = self.image.take() {
            ui.window.close();
        }
    }

    pub(in crate::ui::app) fn step_quick_image(&mut self, delta: isize) {
        if !self.state.quick_view {
            return;
        }
        let id = self.state.active;
        let Some(entry) = self.state.cursor_entry(id) else { return };
        if entry.is_dir() || !imageview::is_image(&entry.name) {
            return;
        }
        let Some(path) = self.file_under_cursor() else { return };
        let files = self.image_files(id);
        let Some(index) = files.iter().position(|item| item == &path) else { return };
        let Some(next) = imageview::step_index(files.len(), index, delta) else { return };
        let Some(name) = files[next].file_name().and_then(|name| name.to_str()) else { return };
        let name = name.to_string();
        if self.point_at(id, &name) {
            self.focus_list();
        }
    }

    pub(in crate::ui::app) fn image_files(&self, id: PaneId) -> Vec<PathBuf> {
        let dir = &self.state.tab(id).path;
        let entries = &self.state.tab(id).entries;
        let order = self.state.visible(id);
        imageview::image_paths(dir, entries, &order)
    }

    // The file is read on a thread, so a hung network mount cannot freeze the window.
    pub(in crate::ui::app) fn open_lister(&mut self, sender: &ComponentSender<Self>) {
        self.close_image();
        let Some(path) = self.file_under_cursor() else { return };
        if self.lister.as_ref().is_some_and(|ui| ui.reader.path() == path) {
            return;
        }
        if self.lister_dirty_blocked() {
            return;
        }
        self.lister_gen = self.lister_gen.wrapping_add(1);
        let generation = self.lister_gen;
        let charset = self.charset;
        self.lister_wait = true;
        self.paint_wait();
        let tx = sender.input_sender().clone();
        std::thread::spawn(move || {
            let opened = read_lister(&path, charset);
            tx.emit(Msg::ListerOpened { generation, opened });
        });
    }

    pub(in crate::ui::app) fn show_lister(
        &mut self,
        generation: u64,
        opened: Result<(lister::Reader, String), String>,
        sender: &ComponentSender<Self>,
    ) {
        if generation != self.lister_gen {
            return;
        }
        self.lister_wait = false;
        self.paint_wait();
        let (reader, text) = match opened {
            Ok(opened) => opened,
            Err(err) => {
                self.status = err;
                return;
            }
        };
        let path = reader.path().to_path_buf();
        if !self.close_lister() {
            return;
        }
        let window = gtk::Window::new();
        window.set_title(Some(&path.display().to_string()));
        window.set_transient_for(Some(&self.shell.window));
        window.set_default_width(800);
        window.set_default_height(600);
        let view = gtk::TextView::new();
        view.set_editable(false);
        view.set_monospace(true);
        view.set_left_margin(8);
        view.set_right_margin(8);
        view.set_top_margin(8);
        view.set_bottom_margin(8);
        view.buffer().set_text(&text);
        place_at_start(&view);
        let name = path.file_name().and_then(|name| name.to_str()).unwrap_or("file").to_string();
        if self.cfg.syntax_highlight && self.charset == Charset::Utf8 {
            paint_syntax(&view, &name, true);
        }
        let scroll = gtk::ScrolledWindow::new();
        scroll.set_child(Some(&view));
        scroll.set_vexpand(true);
        let modes = crate::ui::shell::charset_bar(sender.input_sender());
        modes.bar.set_visible(self.cfg.mode_buttons);
        paint_charset(&modes, self.charset);
        let edit_button = lister_key("Ctrl+E", "Edit", || Msg::ToggleQuickEdit, sender.input_sender());
        let save_button = lister_key("Ctrl+S", "Save", || Msg::SaveQuick, sender.input_sender());
        let discard_button = lister_key("Ctrl+D", "Discard", || Msg::DiscardQuick, sender.input_sender());
        discard_button.set_visible(false);
        modes.bar.append(&edit_button);
        modes.bar.append(&save_button);
        modes.bar.append(&discard_button);
        let tools = crate::ui::textedit::EditTools::new(&view);
        let tx_tools = sender.input_sender().clone();
        tools.set_app(move |cmd| {
            use crate::ui::textedit::AppCmd;
            tx_tools.emit(match cmd {
                AppCmd::Save => Msg::SaveQuick,
                AppCmd::Discard => Msg::DiscardQuick,
                AppCmd::Exit => Msg::Key(gtk::gdk::Key::Escape, gtk::gdk::ModifierType::empty()),
            })
        });
        let column = gtk::Box::new(gtk::Orientation::Vertical, 0);
        column.append(&scroll);
        column.append(&tools.root);
        column.append(&modes.bar);
        window.set_child(Some(&column));
        let editing = Rc::new(Cell::new(false));
        let quiet = Rc::new(Cell::new(false));
        let changes = Rc::new(Cell::new(0u64));
        let editing_keys = Rc::clone(&editing);
        let quiet_changed = Rc::clone(&quiet);
        let changes_changed = Rc::clone(&changes);
        let editing_changed = Rc::clone(&editing);
        let window_changed = window.downgrade();
        let view_changed = view.downgrade();
        let name_changed = name.clone();
        let syntax = self.cfg.syntax_highlight;
        view.buffer().connect_changed(move |_| {
            if quiet_changed.get() || !editing_changed.get() {
                return;
            }
            let (Some(window_changed), Some(view_changed)) = (window_changed.upgrade(), view_changed.upgrade()) else { return };
            changes_changed.set(changes_changed.get() + 1);
            window_changed.set_title(Some(&format!("{name_changed}*")));
            paint_syntax(&view_changed, &name_changed, syntax);
        });
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let tx = sender.input_sender().clone();
        let view_keys = view.clone();
        let tools_keys = tools.clone();
        let window_keys = window.downgrade();
        keys.connect_key_pressed(move |controller, key, _, mods| {
            if crate::ui::shell::claim_f12(key, mods) {
                return gtk::glib::Propagation::Stop;
            }
            if editing_keys.get() {
                use gtk::gdk::Key;
                let focused = window_keys.upgrade().and_then(|window| gtk::prelude::GtkWindowExt::focus(&window));
                if tools_keys.owns(focused.as_ref()) && tools_keys.key(controller, key, mods, focused.as_ref()) {
                    return gtk::glib::Propagation::Stop;
                }
                if crate::ui::shell::clipboard_edit(key, mods) {
                    match key {
                        Key::c | Key::C => view_keys.emit_copy_clipboard(),
                        Key::x | Key::X => view_keys.emit_cut_clipboard(),
                        _ => view_keys.emit_paste_clipboard(),
                    }
                    return gtk::glib::Propagation::Stop;
                }
                if !crate::ui::shell::edit_command(key, mods) {
                    controller.forward(&view_keys);
                    return gtk::glib::Propagation::Stop;
                }
            }
            tx.emit(Msg::Key(key, mods));
            gtk::glib::Propagation::Stop
        });
        keys.connect_key_released(|_, key, _, _| crate::ui::shell::release_f12(key));
        window.add_controller(keys);
        let editing_close = Rc::clone(&editing);
        let tx_close = sender.input_sender().clone();
        window.connect_close_request(move |_| {
            if editing_close.get() {
                tx_close.emit(Msg::CloseLister);
                return gtk::glib::Propagation::Stop;
            }
            gtk::glib::Propagation::Proceed
        });
        window.present();
        self.lister = Some(ListerUi {
            window,
            view,
            tools,
            reader,
            mode: ViewMode::Text,
            modes,
            edit_button,
            discard_button,
            editing,
            quiet,
            changes,
            form: lister::TextForm::default(),
            saved: 0,
            armed: None,
        });
    }

    // The find and line tools of the text being edited, in the F3 window or in the quick view.
    pub(in crate::ui::app) fn edit_tool(&self, run: impl FnOnce(&crate::ui::textedit::EditTools)) {
        if let Some(lister) = self.lister.as_ref().filter(|ui| ui.editing.get()) {
            run(&lister.tools);
        } else if let Some(edit) = self.quick_edit.as_ref().filter(|_| self.shell.editing.get()) {
            run(&self.shell.panes[edit.pane].tools);
        }
    }

    pub(in crate::ui::app) fn lister_editing(&self) -> bool {
        self.lister.as_ref().is_some_and(|ui| ui.editing.get())
    }

    pub(in crate::ui::app) fn toggle_lister_edit(&mut self, sender: &ComponentSender<Self>) {
        if self.lister_editing() {
            if !self.lister_dirty_blocked() {
                self.stop_lister_edit(sender);
            }
            return;
        }
        self.start_lister_edit(sender);
    }

    pub(in crate::ui::app) fn start_lister_edit(&mut self, sender: &ComponentSender<Self>) {
        let Some(lister) = self.lister.as_ref() else { return };
        if lister.reader.is_memory() {
            self.status = "Cannot edit a file inside an archive".into();
            return;
        }
        if lister.mode != ViewMode::Text {
            self.status = "Switch to text view before editing.".into();
            return;
        }
        let path = lister.reader.path().to_path_buf();
        self.read_for_edit(path, None, sender);
    }

    // The file is read on a thread, so a silent network mount cannot hold the window.
    fn read_for_edit(&mut self, path: PathBuf, pane: Option<usize>, sender: &ComponentSender<Self>) {
        self.read_gen = self.read_gen.wrapping_add(1);
        let generation = self.read_gen;
        let charset = self.charset;
        self.edit_wait = Some(super::EditWait { generation, path: path.clone(), charset, pane });
        self.paint_wait();
        let tx = sender.input_sender().clone();
        std::thread::spawn(move || {
            let read = lister::read_for_edit(&path, charset).map_err(|err| format!("Can’t edit {}: {err}", path.display()));
            tx.emit(Msg::EditRead(generation, read));
        });
    }

    // The text arrives. It is used only if the same file is still where Edit was asked for.
    pub(in crate::ui::app) fn edit_read(&mut self, generation: u64, read: Result<(String, lister::TextForm), String>) {
        let Some(wait) = self.edit_wait.take_if(|wait| wait.generation == generation) else { return };
        self.paint_wait();
        if wait.charset != self.charset {
            return;
        }
        match wait.pane {
            None => {
                let fits = self.lister.as_ref().is_some_and(|ui| ui.reader.path() == wait.path && ui.mode == ViewMode::Text && !ui.editing.get());
                if !fits {
                    return;
                }
                match read {
                    Ok((text, form)) => self.begin_lister_edit(wait.path, text, form),
                    Err(err) => {
                        gtk::AlertDialog::builder().message("Can’t start editing").detail(&err).build()
                            .show(self.lister.as_ref().map(|ui| &ui.window));
                        self.status = err;
                    }
                }
            }
            Some(pane) => {
                let fits = !self.shell.editing.get()
                    && self.state.quick_view
                    && !self.state.panel_terminal
                    && self.state.active.other().index() == pane
                    && self.file_under_cursor().is_some_and(|path| path == wait.path);
                if !fits {
                    return;
                }
                match read {
                    Ok((text, form)) => self.begin_pane_edit(wait.path, pane, text, form),
                    Err(err) => self.note_quick(&err),
                }
            }
        }
    }

    fn begin_lister_edit(&mut self, path: PathBuf, text: String, form: lister::TextForm) {
        let Some(lister) = self.lister.as_mut() else { return };
        lister.quiet.set(true);
        lister.view.buffer().set_text(&text);
        lister.quiet.set(false);
        paint_syntax(&lister.view, lister.reader.file_name(), self.cfg.syntax_highlight);
        place_at_start(&lister.view);
        lister.form = form;
        lister.saved = lister.changes.get();
        lister.armed = None;
        lister.editing.set(true);
        lister.view.set_hexpand(true);
        lister.view.set_vexpand(true);
        lister.view.set_editable(true);
        lister.view.set_cursor_visible(true);
        lister.tools.start();
        lister.view.grab_focus();
        lister.discard_button.set_visible(true);
        paint_edit(&lister.edit_button, true);
        lister.window.set_title(Some(&path.display().to_string()));
        self.status = "VIEW: edit".into();
    }

    pub(in crate::ui::app) fn save_lister(&mut self, sender: &ComponentSender<Self>) {
        let Some(lister) = self.lister.as_ref() else { return };
        if !lister.editing.get() {
            return;
        }
        let path = lister.reader.path().to_path_buf();
        let form = lister.form;
        let changes = lister.changes.get();
        let text = {
            let buffer = lister.view.buffer();
            buffer.text(&buffer.start_iter(), &buffer.end_iter(), false).to_string()
        };
        self.save_text(path, text, form, changes, false, sender);
    }

    pub(in crate::ui::app) fn discard_lister(&mut self, sender: &ComponentSender<Self>) {
        if !self.lister_editing() {
            return;
        }
        let dirty = self.lister.as_ref().is_some_and(|ui| ui.saved != ui.changes.get());
        self.stop_lister_edit(sender);
        if dirty {
            self.status = "Discarded".into();
        }
    }

    fn lister_dirty_blocked(&mut self) -> bool {
        let Some(lister) = self.lister.as_mut() else { return false };
        if !lister.editing.get() {
            return false;
        }
        let changes = lister.changes.get();
        if lister.saved != changes && lister.armed != Some(changes) {
            lister.armed = Some(changes);
            let message = format!(
                "Unsaved changes: {} saves, {} discards, or press again",
                rust_commander::commands::format_keys("Ctrl+S"),
                rust_commander::commands::format_keys("Ctrl+D"),
            );
            lister.window.set_title(Some(&message));
            self.status = message;
            return true;
        }
        false
    }

    fn stop_lister_edit(&mut self, sender: &ComponentSender<Self>) {
        let Some(lister) = self.lister.as_mut() else { return };
        if !lister.editing.get() {
            return;
        }
        let title = lister.reader.path().display().to_string();
        lister.editing.set(false);
        lister.view.set_editable(false);
        lister.view.set_hexpand(false);
        lister.view.set_vexpand(false);
        lister.tools.stop();
        lister.discard_button.set_visible(false);
        paint_edit(&lister.edit_button, false);
        lister.window.set_title(Some(&title));
        self.lister_redraw(sender);
    }

    pub(in crate::ui::app) fn toggle_quick_edit(&mut self, sender: &ComponentSender<Self>) {
        if self.lister.is_some() {
            self.toggle_lister_edit(sender);
            return;
        }
        self.toggle_pane_edit(sender);
    }

    // The quick view pane only. An open F3 window is a different file.
    fn toggle_pane_edit(&mut self, sender: &ComponentSender<Self>) {
        if self.shell.editing.get() {
            self.leave_quick_edit(sender);
            return;
        }
        if self.inside_archive() {
            self.note_quick("Cannot edit a file inside an archive");
            return;
        }
        if !self.state.quick_view || self.cursor_is_image() || self.file_under_cursor().is_some_and(|path| rust_commander::archive::is_archive(&path)) {
            self.note_quick("Open a text file in Quick View before editing.");
            return;
        }
        let Some(path) = self.file_under_cursor() else {
            self.note_quick("Select a text file to edit.");
            return;
        };
        let pane = self.state.active.other().index();
        self.read_for_edit(path, Some(pane), sender);
    }

    fn begin_pane_edit(&mut self, path: PathBuf, pane: usize, text: String, form: lister::TextForm) {
        let name = path.file_name().and_then(|name| name.to_str()).unwrap_or("file").to_string();
        *self.edit_name.borrow_mut() = name.clone();
        self.shell.window.set_title(Some(&name));
        let preview = &self.shell.panes[pane].preview;
        self.edit_quiet.set(true);
        preview.buffer().set_text(&text);
        self.edit_quiet.set(false);
        paint_syntax(preview, &name, self.cfg.syntax_highlight);
        self.quick_edit = Some(QuickEdit { path, pane, form, saved: self.edit_changes.get(), armed: None });
        self.shell.editing.set(true);
        // An empty file has no lines to click. The view fills the pane so the cursor is there.
        preview.set_hexpand(true);
        preview.set_vexpand(true);
        preview.set_editable(true);
        preview.set_cursor_visible(true);
        self.shell.panes[pane].tools.start();
        // The pane may still show an image from the last quick view.
        self.shell.panes[pane].preview_kind.set_visible_child_name("text");
        preview.grab_focus();
        // set_text leaves the cursor at the end. Editing starts on the first line.
        place_at_start(preview);
        paint_edit(&self.shell.edit_button, true);
        // A preview load for this file may still be due. The editor already holds the text.
        self.preview_sent = self.state.preview_gen;
        self.status = "QUICKVIEW: edit".into();
    }

    pub(in crate::ui::app) fn show_quick_view(&mut self, sender: &ComponentSender<Self>) {
        if self.shell.editing.get() && !self.leave_quick_edit(sender) {
            return;
        }
        self.state.panel_terminal = false;
        self.state.quick_view = true;
        self.status = "QUICKVIEW: view".into();
        self.note_preview_target();
        self.focus_list();
    }

    pub(in crate::ui::app) fn edit_quick_file(&mut self, sender: &ComponentSender<Self>) {
        if self.cursor_is_image() || self.file_under_cursor().is_none() {
            self.note_quick("Select a text file to edit.");
            return;
        }
        if self.shell.editing.get() && !self.leave_quick_edit(sender) {
            return;
        }
        self.state.panel_terminal = false;
        self.state.quick_view = true;
        self.toggle_pane_edit(sender);
    }

    pub(in crate::ui::app) fn toggle_quick_view(&mut self, sender: &ComponentSender<Self>) {
        // The small player is up and the cursor is on a song: the song plays there instead of opening the quick view.
        if self.audio_quick_over_mini(sender) {
            return;
        }
        // The big player in the pane steps aside and goes on playing, instead of being stopped with the quick view.
        if self.audio_full() && self.state.quick_view && !self.shell.editing.get() {
            self.audio_quick_aside(sender);
            return;
        }
        if self.shell.editing.get() && !self.leave_quick_edit(sender) {
            return;
        }
        self.state.panel_terminal = false;
        self.state.quick_view = !self.state.quick_view;
        if self.state.quick_view {
            self.status = "QUICKVIEW: view".into();
            self.note_preview_target();
            self.focus_list();
            self.audio_quick_start(sender);
        } else {
            for pane in &self.shell.panes {
                crate::ui::row::set_dot_spin(&pane.preview_wait, false);
            }
        }
    }

    pub(in crate::ui::app) fn quick_status_idle(&self) -> String {
        if self.shell.editing.get() {
            "QUICKVIEW: edit".into()
        } else if self.state.quick_view {
            "QUICKVIEW: view".into()
        } else {
            "QUICKVIEW".into()
        }
    }

    fn note_quick(&mut self, text: &str) {
        self.status = if self.state.quick_view {
            format!("QUICKVIEW: {text}")
        } else {
            text.into()
        };
    }

    // Returns false when unsaved text stopped the leave. The next try discards it.
    pub(in crate::ui::app) fn leave_quick_edit(&mut self, sender: &ComponentSender<Self>) -> bool {
        let changes = self.edit_changes.get();
        if let Some(edit) = self.quick_edit.as_mut() {
            if edit.saved != changes && edit.armed != Some(changes) {
                edit.armed = Some(changes);
                self.note_quick(&format!(
                    "Unsaved changes: {} saves, {} discards, or press again",
                    rust_commander::commands::format_keys("Ctrl+S"),
                    rust_commander::commands::format_keys("Ctrl+D"),
                ));
                return false;
            }
        }
        self.stop_quick_edit(true, sender);
        true
    }

    pub(in crate::ui::app) fn stop_quick_edit(&mut self, reload: bool, sender: &ComponentSender<Self>) {
        if !self.shell.editing.get() {
            return;
        }
        self.shell.editing.set(false);
        self.quick_edit = None;
        for pane in &self.shell.panes {
            pane.preview.set_editable(false);
            pane.preview.set_hexpand(false);
            pane.preview.set_vexpand(false);
            pane.tools.stop();
        }
        paint_edit(&self.shell.edit_button, false);
        self.shell.window.set_title(Some(rust_commander::app_title()));
        if reload {
            self.note_preview_target();
            self.kick_preview(sender);
        }
        if self.state.quick_view {
            self.status = "QUICKVIEW: view".into();
        }
        self.focus_list();
    }

    pub(in crate::ui::app) fn discard_quick(&mut self, sender: &ComponentSender<Self>) {
        if !self.shell.editing.get() {
            return;
        }
        let dirty = self.quick_edit.as_ref().is_some_and(|edit| edit.saved != self.edit_changes.get());
        self.stop_quick_edit(true, sender);
        if dirty {
            self.note_quick("Discarded");
        }
    }

    pub(in crate::ui::app) fn save_quick(&mut self, sender: &ComponentSender<Self>) {
        if !self.shell.editing.get() {
            return;
        }
        let Some(edit) = self.quick_edit.as_ref() else { return };
        let path = edit.path.clone();
        let form = edit.form;
        let changes = self.edit_changes.get();
        let text = {
            let buffer = self.shell.panes[edit.pane].preview.buffer();
            buffer.text(&buffer.start_iter(), &buffer.end_iter(), false).to_string()
        };
        self.save_text(path, text, form, changes, true, sender);
    }

    // The write can stall on a silent network disk, so it leaves the window thread. One save at a time.
    fn save_text(
        &mut self,
        path: PathBuf,
        text: String,
        form: lister::TextForm,
        changes: u64,
        quick: bool,
        sender: &ComponentSender<Self>,
    ) {
        if self.save_wait.is_some() {
            self.status = "Still saving. Press Ctrl+S again when it is done.".into();
            return;
        }
        self.read_gen = self.read_gen.wrapping_add(1);
        let generation = self.read_gen;
        self.save_wait = Some(super::SaveWait { generation, path: path.clone(), changes, quick });
        self.paint_wait();
        self.background(sender, move || {
            let result = lister::write_text(&path, &text, form).map_err(|err| err.to_string());
            Msg::TextSaved(generation, result)
        });
    }

    pub(in crate::ui::app) fn text_saved(&mut self, generation: u64, result: Result<(), String>) {
        let Some(wait) = self.save_wait.take_if(|wait| wait.generation == generation) else { return };
        self.paint_wait();
        let Err(err) = result else {
            if wait.quick {
                let still = self.shell.editing.get() && self.quick_edit.as_ref().is_some_and(|edit| edit.path == wait.path);
                if still {
                    if let Some(edit) = self.quick_edit.as_mut() {
                        edit.saved = wait.changes;
                        edit.armed = None;
                    }
                    self.shell.window.set_title(Some(&self.edit_name.borrow()));
                    self.status = "QUICKVIEW: SAVED".into();
                }
            } else if self.lister.as_ref().is_some_and(|ui| ui.editing.get() && ui.reader.path() == wait.path) {
                let lister = self.lister.as_mut().unwrap();
                lister.saved = wait.changes;
                lister.armed = None;
                lister.window.set_title(Some(&wait.path.display().to_string()));
                self.status = "VIEW: SAVED".into();
            }
            return;
        };
        if wait.quick {
            self.note_quick(&format!("Changes not saved to {}: {err}", wait.path.display()));
            return;
        }
        self.status = format!("Couldn’t save {}: {err}", wait.path.display());
        if let Some(lister) = self.lister.as_ref().filter(|ui| ui.editing.get() && ui.reader.path() == wait.path) {
            gtk::AlertDialog::builder().message("Changes not saved").detail(&self.status).build().show(Some(&lister.window));
        }
    }

    pub(in crate::ui::app) fn lister_set_mode(&mut self, mode: ViewMode, sender: &ComponentSender<Self>) {
        if self.lister_editing() {
            self.status = "Leave edit first".into();
            return;
        }
        if let Some(lister) = self.lister.as_mut() {
            lister.mode = mode;
        }
        self.lister_redraw(sender);
    }

    pub(in crate::ui::app) fn lister_scroll(&mut self, delta: i64, sender: &ComponentSender<Self>) {
        let json = self.charset == Charset::Json;
        if let Some(lister) = self.lister.as_mut() {
            if json && lister.mode == ViewMode::Text {
                scroll_text(&lister.view, delta);
                return;
            }
            if delta != 0 {
                lister.reader.scroll(delta);
            } else {
                lister.reader.offset = lister.reader.offset.min(lister.reader.len);
            }
        }
        self.lister_redraw(sender);
    }

    pub(in crate::ui::app) fn lister_redraw(&mut self, sender: &ComponentSender<Self>) {
        let charset = self.charset;
        let Some(lister) = self.lister.as_ref() else { return };
        let mode = lister.mode;
        let mut reader = lister.reader.clone();
        self.lister_draw = self.lister_draw.wrapping_add(1);
        let generation = self.lister_draw;
        let tx = sender.input_sender().clone();
        std::thread::spawn(move || {
            let text = lister::render_reader(&mut reader, mode, charset)
                .unwrap_or_else(|err| format!("Couldn’t read {}: {err}", reader.path().display()));
            tx.emit(Msg::ListerText { generation, text });
        });
    }

    pub(in crate::ui::app) fn show_lister_text(&mut self, generation: u64, text: String) {
        if generation != self.lister_draw {
            return;
        }
        if self.lister_editing() {
            return;
        }
        let Some(lister) = self.lister.as_ref() else { return };
        lister.view.buffer().set_text(&text);
        place_at_start(&lister.view);
        self.paint_lister_syntax();
    }

    pub(in crate::ui::app) fn paint_lister_syntax(&self) {
        let Some(lister) = self.lister.as_ref() else { return };
        let on = self.cfg.syntax_highlight && lister.mode == ViewMode::Text && self.charset == Charset::Utf8;
        paint_syntax(&lister.view, lister.reader.file_name(), on);
    }

    pub(in crate::ui::app) fn set_charset(&mut self, charset: Charset, sender: &ComponentSender<Self>) {
        if self.shell.editing.get() || self.lister_editing() {
            self.note_quick("Leave edit first");
            return;
        }
        self.charset = charset;
        let name = match charset {
            Charset::Utf8 => "UTF-8",
            Charset::Ansi => "ANSI",
            Charset::Ascii => "ASCII",
            Charset::Json => "JSON",
        };
        self.note_quick(name);
        self.lister_redraw(sender);
        if let Some(ui) = &self.lister {
            paint_charset(&ui.modes, charset);
        }
        paint_charset(&self.shell.text_modes, charset);
        if self.state.quick_view {
            self.note_preview_target();
            self.kick_preview(sender);
        }
    }

    pub(in crate::ui::app) fn close_lister(&mut self) -> bool {
        if self.lister_dirty_blocked() {
            return false;
        }
        // A member still being read out of an archive must not open a viewer after this one closed.
        self.member_cancel.store(true, Ordering::Relaxed);
        self.member_gen = self.member_gen.wrapping_add(1);
        self.lister_wait = false;
        self.paint_wait();
        if let Some(lister) = self.lister.take() {
            lister.editing.set(false);
            lister.window.close();
        }
        true
    }

    pub(in crate::ui::app) fn note_preview_target(&mut self) {
        if self.state.quick_view {
            self.state.preview_gen = self.state.preview_gen.wrapping_add(1);
        }
    }

    pub(in crate::ui::app) fn kick_preview(&mut self, sender: &ComponentSender<Self>) {
        if !self.state.quick_view {
            self.preview_cancel.store(true, Ordering::Relaxed);
            return;
        }
        if self.preview_sent == self.state.preview_gen {
            return;
        }
        let cancel = self.fresh_preview_cancel();
        let preview_pane = self.state.active.other().index();
        for pane in &self.shell.panes {
            crate::ui::row::set_dot_spin(&pane.preview_wait, false);
        }
        let generation = self.state.preview_gen;
        self.preview.generation = generation;
        self.preview_sent = generation;
        // The big player keeps the pane whatever the cursor is on.
        if self.audio_full() {
            self.preview.set_body(PreviewBody::Audio);
            self.paint_preview();
            return;
        }
        if self.inside_archive() {
            self.preview_member(sender, generation, preview_pane, cancel);
            return;
        }
        let Some(path) = self.file_under_cursor() else {
            let text = self
                .state
                .cursor_entry(self.state.active)
                .filter(|entry| entry.is_dir())
                .map(|entry| format!("{}/", entry.name))
                .unwrap_or_default();
            self.preview.set_body(PreviewBody::Text(text));
            self.paint_preview();
            return;
        };
        let charset = self.charset;
        let name = path.file_name().and_then(|name| name.to_str()).unwrap_or("");
        if rust_commander::audio::can_try(name) && !self.audio_is_mini() {
            // The player fills the pane and waits for Enter. Ctrl+Q on a song starts it, see toggle_quick_view.
            self.preview.set_body(PreviewBody::Audio);
            self.paint_preview();
            return;
        }
        if let Some(art) = rust_commander::icons::art_for(name) {
            let palette = rust_commander::theme::load_named(&rust_commander::theme::active_name(
                &self.cfg.theme,
                &rust_commander::config::active_theme_path(),
            ));
            let svg = rust_commander::icons::art_svg(art, &palette);
            let stack = &self.shell.panes[self.state.active.other().index()].stack;
            let edge = stack.width().min(stack.height()).clamp(64, 512) as u32;
            let body = imageview::render_svg(&svg, edge)
                .map_or_else(PreviewBody::Text, |img| PreviewBody::Image { width: img.width, height: img.height, pixels: img.pixels });
            self.preview.set_body(body);
            self.paint_preview();
            return;
        }
        if imageview::is_image(name) {
            let tx = sender.input_sender().clone();
            let live = Arc::clone(&self.preview_live);
            live.store(generation, Ordering::Relaxed);
            crate::ui::row::set_dot_spin(&self.shell.panes[preview_pane].preview_wait, true);
            let edge = if self.quick_fit { imageview::MAX_EDGE } else { u32::MAX };
            let cancel = Arc::clone(&cancel);
            std::thread::spawn(move || {
                if live.load(Ordering::Relaxed) != generation || cancel.load(Ordering::Relaxed) {
                    return;
                }
                let body = preview_body(&path, edge);
                if live.load(Ordering::Relaxed) != generation || cancel.load(Ordering::Relaxed) {
                    return;
                }
                tx.emit(Msg::Preview { generation, body });
            });
            return;
        }
        let tx = sender.input_sender().clone();
        let live = Arc::clone(&self.preview_live);
        live.store(generation, Ordering::Relaxed);
        crate::ui::row::set_dot_spin(&self.shell.panes[preview_pane].preview_wait, true);
        let seven = self.seven_zip();
        let cancel = Arc::clone(&cancel);
        std::thread::spawn(move || {
            if live.load(Ordering::Relaxed) != generation || cancel.load(Ordering::Relaxed) {
                return;
            }
            let seven_zip = rust_commander::archive::is_seven_zip(&path);
            let text = if seven_zip || rust_commander::archive::is_archive(&path) {
                let listed = if seven_zip {
                    rust_commander::archive::list_seven(&path, None, seven.as_deref(), &cancel)
                } else {
                    rust_commander::archive::list_until(&path, None, &cancel)
                };
                match listed {
                    Ok(listed) => rust_commander::archive::format_listed(&path, &listed),
                    Err(rust_commander::archive::Fail::Cancelled) => return,
                    Err(err) => format!("{}\n\n{err}\n", path.file_name().and_then(|name| name.to_str()).unwrap_or("archive")),
                }
            } else {
                read_lister(&path, charset).map(|(_, text)| text).unwrap_or_else(|err| err)
            };
            if live.load(Ordering::Relaxed) == generation && !cancel.load(Ordering::Relaxed) {
                tx.emit(Msg::Preview { generation, body: PreviewBody::Text(text) });
            }
        });
    }

    // The previous preview's flag is set, so a 7z it started is killed. The new flag belongs to this preview.
    fn fresh_preview_cancel(&mut self) -> Arc<std::sync::atomic::AtomicBool> {
        self.preview_cancel.store(true, Ordering::Relaxed);
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.preview_cancel = Arc::clone(&cancel);
        cancel
    }

    pub(in crate::ui::app) fn paint_preview(&mut self) {
        if self.shell.editing.get() {
            return;
        }
        let pane = self.state.active.other().index();
        let ui = &self.shell.panes[pane];
        let (syntax, name) = self.preview_syntax();
        if let Some(rev) = show_slot(ui, &self.preview, self.preview_shown[pane], self.quick_fit, syntax, &name) {
            self.preview_shown[pane] = rev;
        }
    }

    pub(in crate::ui::app) fn preview_syntax(&self) -> (bool, String) {
        let name = self
            .state
            .cursor_entry(self.state.active)
            .filter(|entry| entry.name.as_ref() != "..")
            .map(|entry| entry.name.to_string())
            .unwrap_or_default();
        (self.cfg.syntax_highlight && self.charset == Charset::Utf8, name)
    }

    pub(in crate::ui::app) fn open_member(&mut self, sender: &ComponentSender<Self>) {
        let id = self.state.active;
        let (file, prefix) = {
            let Some(packed) = self.state.tab(id).packed.as_ref() else { return };
            (packed.file.clone(), packed.prefix.clone())
        };
        let Some(entry) = self.state.cursor_entry(id) else { return };
        if entry.is_dir() || entry.name.as_ref() == ".." {
            return;
        }
        if rust_commander::archive::can_browse(std::path::Path::new(entry.name.as_ref())) {
            self.status = "Unpack to open an archive inside".into();
            return;
        }
        let label = entry.name.to_string();
        let name = rust_commander::archive::member_name(&prefix, &label);
        let image = imageview::is_image(&label);
        let seven = self.seven_zip();
        self.member_gen = self.member_gen.wrapping_add(1);
        let generation = self.member_gen;
        self.member_cancel.store(true, Ordering::Relaxed);
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.member_cancel = Arc::clone(&cancel);
        self.lister_wait = true;
        self.paint_wait();
        let tx = sender.input_sender().clone();
        std::thread::spawn(move || {
            let read = rust_commander::archive::read_member(&file, &name, seven.as_deref(), &cancel)
                .map(|piece| (piece.bytes, piece.truncated))
                .map_err(|err| err.to_string());
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            tx.emit(Msg::MemberView { generation, name: label, image, read });
        });
    }

    pub(in crate::ui::app) fn show_member(
        &mut self,
        generation: u64,
        name: &str,
        image: bool,
        read: Result<(Vec<u8>, bool), String>,
        sender: &ComponentSender<Self>,
    ) {
        if generation != self.member_gen {
            return;
        }
        self.lister_wait = false;
        self.paint_wait();
        let (bytes, truncated) = match read {
            Ok(read) => read,
            Err(err) => {
                self.status = format!("Couldn’t read “{name}” from the archive: {err}");
                return;
            }
        };
        if image {
            self.present_image(vec![PathBuf::from(name)], 0, Some(bytes), sender);
            return;
        }
        let mut reader = lister::Reader::from_bytes(name, bytes);
        let mut text = lister::render_reader(&mut reader, ViewMode::Text, self.charset).unwrap_or_else(|err| err.to_string());
        if truncated {
            text.push_str("\n\nStopped at 8 MB. Alt+F9 unpacks the whole file.\n");
        }
        self.lister_gen = self.lister_gen.wrapping_add(1);
        let generation = self.lister_gen;
        self.show_lister(generation, Ok((reader, text)), sender);
    }

    fn preview_member(&mut self, sender: &ComponentSender<Self>, generation: u64, preview_pane: usize, cancel: Arc<std::sync::atomic::AtomicBool>) {
        let id = self.state.active;
        let (file, prefix) = {
            let Some(packed) = self.state.tab(id).packed.as_ref() else { return };
            (packed.file.clone(), packed.prefix.clone())
        };
        let Some(entry) = self.state.cursor_entry(id).cloned() else { return };
        if entry.name.as_ref() == ".." || entry.is_dir() {
            let text = if entry.is_dir() && entry.name.as_ref() != ".." {
                format!("{}/", entry.name)
            } else {
                String::new()
            };
            self.preview.set_body(PreviewBody::Text(text));
            self.paint_preview();
            return;
        }
        let label = entry.name.to_string();
        let member = rust_commander::archive::member_name(&prefix, &label);
        let charset = self.charset;
        let seven = self.seven_zip();
        let image = imageview::is_image(&label);
        let edge = if self.quick_fit { imageview::MAX_EDGE } else { u32::MAX };
        let tx = sender.input_sender().clone();
        let live = Arc::clone(&self.preview_live);
        live.store(generation, Ordering::Relaxed);
        crate::ui::row::set_dot_spin(&self.shell.panes[preview_pane].preview_wait, true);
        std::thread::spawn(move || {
            if live.load(Ordering::Relaxed) != generation || cancel.load(Ordering::Relaxed) {
                return;
            }
            let body = match rust_commander::archive::read_member(&file, &member, seven.as_deref(), &cancel) {
                Ok(piece) if image => match imageview::decode_bytes(&piece.bytes, edge) {
                    Ok(img) => PreviewBody::Image { width: img.width, height: img.height, pixels: img.pixels },
                    Err(err) => PreviewBody::Text(err),
                },
                Ok(piece) => {
                    let shown = &piece.bytes[..piece.bytes.len().min(lister::WINDOW)];
                    let chosen = lister::choose_charset(&label, shown, charset);
                    let mut text = lister::render(ViewMode::Text, chosen, shown, 0);
                    if piece.truncated || piece.bytes.len() > lister::WINDOW {
                        text.push_str("\n\nF3 reads more of this file.\n");
                    }
                    PreviewBody::Text(text)
                }
                Err(rust_commander::archive::Fail::Cancelled) => return,
                Err(err) => PreviewBody::Text(err.to_string()),
            };
            if live.load(Ordering::Relaxed) == generation && !cancel.load(Ordering::Relaxed) {
                tx.emit(Msg::Preview { generation, body });
            }
        });
    }

    pub(in crate::ui::app) fn file_under_cursor(&self) -> Option<PathBuf> {
        if self.inside_archive() {
            return None;
        }
        let entry = self.state.cursor_entry(self.state.active)?;
        if entry.is_dir() {
            return None;
        }
        Some(rust_commander::listing::entry_path(&self.state.tab(self.state.active).path, entry))
    }

    pub(in crate::ui::app) fn preview_image_focused(&self) -> bool {
        if !self.state.quick_view || self.shell.editing.get() {
            return false;
        }
        let ui = &self.shell.panes[self.state.active.other().index()];
        ui.preview_kind.visible_child_name().as_deref() == Some("image") && ui.picture.has_focus()
    }

    // Ctrl+Up/Down scrolls the text preview in the other pane, so the cursor stays in the active list.
    pub(in crate::ui::app) fn scroll_preview(&mut self, delta: i64) -> bool {
        if !self.state.quick_view || self.shell.editing.get() {
            return false;
        }
        let ui = &self.shell.panes[self.state.active.other().index()];
        if ui.preview_kind.visible_child_name().as_deref() != Some("text") {
            return false;
        }
        scroll_text(&ui.preview, delta);
        true
    }

    pub(in crate::ui::app) fn copy_preview_path(&mut self) {
        let Some(path) = self.file_under_cursor() else { return };
        let Some(display) = gtk::gdk::Display::default() else { return };
        display.clipboard().set_text(&path.display().to_string());
        self.status = "Path copied".into();
    }

    pub(in crate::ui::app) fn copy_preview_image(&mut self, sender: &ComponentSender<Self>) {
        let Some(path) = self.file_under_cursor() else { return };
        if !path.file_name().and_then(|name| name.to_str()).is_some_and(imageview::is_image) {
            return;
        }
        self.copy_gen = self.copy_gen.wrapping_add(1);
        let generation = self.copy_gen;
        let tx = sender.input_sender().clone();
        std::thread::spawn(move || {
            let image = imageview::decode(&path, u32::MAX).map(|rgba| (rgba.width, rgba.height, rgba.pixels));
            tx.emit(Msg::PreviewImageCopied { generation, image });
        });
    }

    pub(in crate::ui::app) fn finish_image_copy(&mut self, generation: u64, image: Result<(u32, u32, Vec<u8>), String>) {
        if generation != self.copy_gen {
            return;
        }
        let (width, height, pixels) = match image {
            Ok(image) => image,
            Err(err) => {
                self.status = format!("Couldn’t copy the image: {err}");
                return;
            }
        };
        let stride = width as usize * 4;
        if height == 0 || stride == 0 || pixels.len() < stride * height as usize {
            self.status = "Couldn’t copy the image. The pixel data is incomplete.".into();
            return;
        }
        let Some(display) = gtk::gdk::Display::default() else {
            self.status = "Couldn’t copy the image. The desktop clipboard is unavailable.".into();
            return;
        };
        let bytes = gtk::glib::Bytes::from(&pixels);
        let texture = gtk::gdk::MemoryTexture::new(width as i32, height as i32, gtk::gdk::MemoryFormat::R8g8b8a8, &bytes, stride);
        display.clipboard().set_texture(&texture);
        self.status = "Image copied".into();
    }

    pub(in crate::ui::app) fn toggle_image_scale(&mut self, sender: &ComponentSender<Self>) {
        let Some(ui) = self.image.as_mut() else { return };
        ui.fit = !ui.fit;
        apply_image_scale(ui);
        self.load_image(sender);
    }

    pub(in crate::ui::app) fn toggle_shown_scale(&mut self, sender: &ComponentSender<Self>) {
        if self.image.is_some() {
            self.toggle_image_scale(sender);
        } else {
            self.toggle_quick_scale();
        }
    }

    pub(in crate::ui::app) fn rotate_quick_image(&mut self, clockwise: bool) {
        if self.state.quick_view && self.cursor_is_image() && self.preview.rotate_image(clockwise) {
            self.paint_preview();
        }
    }

    pub(in crate::ui::app) fn toggle_quick_scale(&mut self) {
        if !self.cursor_is_image() {
            return;
        }
        self.quick_fit = !self.quick_fit;
        self.note_preview_target();
    }

    pub(in crate::ui::app) fn step_shown_image(&mut self, delta: i32, sender: &ComponentSender<Self>) {
        if self.image.is_some() {
            self.step_image(delta as isize, sender);
        } else {
            self.step_quick_image(delta as isize);
        }
    }

    pub(in crate::ui::app) fn cursor_is_image(&self) -> bool {
        self.state
            .cursor_entry(self.state.active)
            .is_some_and(|entry| !entry.is_dir() && imageview::is_image(&entry.name))
    }

    pub(in crate::ui::app) fn cursor_is_media(&self) -> bool {
        self.state
            .cursor_entry(self.state.active)
            .is_some_and(|entry| !entry.is_dir() && rust_commander::listing::is_icon_preview(&entry.name))
    }

    pub(in crate::ui::app) fn paint_mode_bar(&self) {
        let image = self.cfg.mode_buttons && self.lister.is_none() && (self.image.is_some() || (self.state.quick_view && self.cursor_is_image()));
        let text = self.cfg.mode_buttons && (self.lister.is_some() || (self.state.quick_view && self.cursor_is_file() && !self.cursor_is_image() && !self.cursor_is_media()));
        let page = if image { "image" } else if text { "text" } else { "files" };
        if self.shell.mode_bar.visible_child_name().as_deref() != Some(page) {
            self.shell.mode_bar.set_visible_child_name(page);
        }
        let fit = self.image.as_ref().map(|ui| ui.fit).unwrap_or(self.quick_fit);
        let label = if fit { "S Fit" } else { "S 1:1" };
        if self.shell.image_scale.label().as_deref() != Some(label) {
            self.shell.image_scale.set_label(label);
        }
        self.shell.image_turn.set_visible(self.image.is_none());
        paint_charset(&self.shell.text_modes, self.charset);
        let quick_text = self.cfg.mode_buttons
            && self.lister.is_none()
            && self.state.quick_view
            && self.cursor_is_file()
            && !self.cursor_is_image()
            && !self.cursor_is_media();
        self.shell.edit_button.set_visible(quick_text);
        self.shell.save_button.set_visible(quick_text);
        self.shell.discard_button.set_visible(quick_text && self.shell.editing.get());
    }

    pub(in crate::ui::app) fn cursor_is_file(&self) -> bool {
        self.state.cursor_entry(self.state.active).is_some_and(|entry| !entry.is_dir())
    }
}

pub(in crate::ui::app) fn read_lister(path: &Path, charset: Charset) -> Result<(lister::Reader, String), String> {
    let mut reader = lister::Reader::open(path).map_err(|err| format!("Couldn’t open {}: {err}", path.display()))?;
    let text = lister::render_reader(&mut reader, ViewMode::Text, charset).map_err(|err| format!("Couldn’t read {}: {err}", path.display()))?;
    Ok((reader, text))
}

pub(in crate::ui::app) fn preview_body(path: &Path, max_edge: u32) -> PreviewBody {
    match imageview::decode(path, max_edge) {
        Ok(img) => PreviewBody::Image { width: img.width, height: img.height, pixels: img.pixels },
        Err(err) => PreviewBody::Text(err),
    }
}

fn lister_key(keys: &str, label: &str, make: impl Fn() -> Msg + 'static, sender: &relm4::Sender<Msg>) -> gtk::Button {
    let button = gtk::Button::with_label(&rust_commander::commands::caption(keys, label));
    button.add_css_class("fkey");
    button.set_hexpand(true);
    button.set_focus_on_click(false);
    let tx = sender.clone();
    crate::ui::shell::on_click(&button, move || tx.emit(make()));
    button
}

fn place_at_start(view: &gtk::TextView) {
    let buffer = view.buffer();
    buffer.place_cursor(&buffer.start_iter());
    // Not scroll_to_mark: it aligns the first character itself, so a line wider than the view scrolls the left margin away.
    for adj in [view.hadjustment(), view.vadjustment()].into_iter().flatten() {
        adj.set_value(adj.lower());
    }
}

fn paint_edit(button: &gtk::Button, on: bool) {
    button.set_label(&if on {
        rust_commander::commands::caption("Escape", "View")
    } else {
        rust_commander::commands::caption("Ctrl+E", "Edit")
    });
    mark_button(button, on);
}

pub(in crate::ui::app) fn paint_charset(bar: &crate::ui::shell::CharsetBar, charset: Charset) {
    mark_button(&bar.ansi, charset == Charset::Ansi);
    mark_button(&bar.ascii, charset == Charset::Ascii);
    mark_button(&bar.json, charset == Charset::Json);
}

fn scroll_text(view: &gtk::TextView, delta: i64) {
    let Some(adj) = view.vadjustment() else { return };
    if delta == 0 {
        adj.set_value(adj.lower());
        return;
    }
    let page = adj.page_size();
    let step = if delta.abs() >= 4096 { page } else { (page / 16.0).max(16.0) };
    let sign = if delta < 0 { -1.0 } else { 1.0 };
    let max = (adj.upper() - page).max(adj.lower());
    adj.set_value((adj.value() + sign * step).clamp(adj.lower(), max));
}

pub(in crate::ui::app) fn mark_button(button: &gtk::Button, on: bool) {
    if on {
        button.add_css_class("hot-on");
    } else {
        button.remove_css_class("hot-on");
    }
}

pub(in crate::ui::app) fn apply_image_scale(ui: &ImageUi) {
    let fit = ui.fit;
    ui.picture.set_content_fit(if fit { gtk::ContentFit::Contain } else { gtk::ContentFit::ScaleDown });
    ui.picture.set_can_shrink(fit);
    ui.picture.set_hexpand(fit);
    ui.picture.set_vexpand(fit);
    ui.picture.set_halign(if fit { gtk::Align::Fill } else { gtk::Align::Center });
    ui.picture.set_valign(if fit { gtk::Align::Fill } else { gtk::Align::Center });
    if fit {
        ui.picture.set_size_request(-1, -1);
    }
    let policy = if fit { gtk::PolicyType::Never } else { gtk::PolicyType::Automatic };
    ui.scroll.set_policy(policy, policy);
    ui.scale.set_label(if fit { "S Fit" } else { "S 1:1" });
}

pub(in crate::ui::app) fn show_slot(ui: &crate::ui::shell::PaneUi, slot: &lister::PreviewSlot, shown: u64, fit: bool, syntax: bool, name: &str) -> Option<u64> {
    match &slot.body {
        PreviewBody::Text(text) => {
            if ui.preview_kind.visible_child_name().as_deref() != Some("text") {
                ui.preview_kind.set_visible_child_name("text");
            }
            let buf = ui.preview.buffer();
            let current = buf.text(&buf.start_iter(), &buf.end_iter(), false);
            if current.as_str() != text {
                buf.set_text(text);
                place_at_start(&ui.preview);
            }
            paint_syntax(&ui.preview, name, syntax);
            None
        }
        PreviewBody::Audio => {
            if ui.preview_kind.visible_child_name().as_deref() != Some("player") {
                ui.preview_kind.set_visible_child_name("player");
            }
            None
        }
        PreviewBody::Image { width, height, pixels } => {
            if ui.preview_kind.visible_child_name().as_deref() != Some("image") {
                ui.preview_kind.set_visible_child_name("image");
            }
            ui.picture.set_content_fit(if fit { gtk::ContentFit::Contain } else { gtk::ContentFit::ScaleDown });
            ui.picture.set_can_shrink(fit);
            ui.picture.set_size_request(if fit { -1 } else { *width as i32 }, if fit { -1 } else { *height as i32 });
            let policy = if fit { gtk::PolicyType::Never } else { gtk::PolicyType::Automatic };
            ui.picture_scroll.set_policy(policy, policy);
            if shown == slot.rev {
                return None;
            }
            set_texture(&ui.picture, *width, *height, pixels);
            Some(slot.rev)
        }
    }
}

pub(in crate::ui::app) fn paint_syntax(view: &gtk::TextView, name: &str, on: bool) {
    let buf = view.buffer();
    let start = buf.start_iter();
    let end = buf.end_iter();
    buf.remove_all_tags(&start, &end);
    if !on {
        return;
    }
    let text = buf.text(&buf.start_iter(), &buf.end_iter(), false);
    let spans = rust_commander::syntax::highlight(name, text.as_str());
    if spans.is_empty() {
        return;
    }
    let palette = rust_commander::theme::current();
    for (tag, color) in [("syn-comment", &palette.dim), ("syn-string", &palette.green), ("syn-keyword", &palette.blue)] {
        match buf.tag_table().lookup(tag) {
            Some(mark) => mark.set_foreground(Some(color)),
            None => {
                let mark = gtk::TextTag::new(Some(tag));
                mark.set_foreground(Some(color));
                buf.tag_table().add(&mark);
            }
        }
    }
    for span in spans {
        let start = buf.iter_at_offset(span.start as i32);
        let end = buf.iter_at_offset(span.end as i32);
        let tag = match span.kind {
            rust_commander::syntax::Kind::Comment => "syn-comment",
            rust_commander::syntax::Kind::String => "syn-string",
            rust_commander::syntax::Kind::Keyword => "syn-keyword",
        };
        buf.apply_tag_by_name(tag, &start, &end);
    }
}

pub(in crate::ui::app) fn set_texture(picture: &gtk::Picture, width: u32, height: u32, pixels: &[u8]) {
    let stride = width as usize * 4;
    if height == 0 || stride == 0 || pixels.len() < stride * height as usize {
        return;
    }
    let bytes = gtk::glib::Bytes::from(pixels);
    let texture = gtk::gdk::MemoryTexture::new(
        width as i32,
        height as i32,
        gtk::gdk::MemoryFormat::R8g8b8a8,
        &bytes,
        stride,
    );
    picture.set_paintable(Some(&texture));
}
