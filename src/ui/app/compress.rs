use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use gtk::prelude::*;
use relm4::{RelmWidgetExt, gtk};
use rust_commander::compress::{self, Options, Preview};

use super::App;
use crate::ui::{msg::Msg, row, shell};

impl App {
    pub(super) fn compress_images(&mut self) {
        if self.hold_archive() || self.shell.editing.get() {
            return;
        }
        if self.job.is_some() {
            self.status = super::jobs::BUSY.into();
            return;
        }
        let paths = self.state.selected_paths(self.state.active);
        if !paths.iter().any(|path| compress::supported(path)) {
            self.show_error("Image Compress", "Mark images with Space or select one with the cursor.\n\nSupported: JPEG, PNG, WebP, BMP, TIFF and still GIF.");
            return;
        }
        let start = Options { quality: self.cfg.compress_quality.clamp(1, 100), webp: self.cfg.compress_webp };
        show(&self.shell.window, paths, start, self.cfg.compress_replace, self.tx.clone());
    }

    pub(super) fn remember_compress(&mut self, quality: u8, webp: bool, replace: Option<bool>) {
        let replace = replace.unwrap_or(self.cfg.compress_replace);
        let now = (quality, webp, replace);
        if now != (self.cfg.compress_quality, self.cfg.compress_webp, self.cfg.compress_replace) {
            (self.cfg.compress_quality, self.cfg.compress_webp, self.cfg.compress_replace) = now;
            self.save_settings();
        }
    }
}

struct Dialog {
    paths: Arc<Vec<PathBuf>>,
    quality: gtk::Scale,
    format: gtk::DropDown,
    copy: gtk::CheckButton,
    replace: gtk::CheckButton,
    status: gtk::Label,
    saving: gtk::Label,
    wait: gtk::DrawingArea,
    scroll: gtk::ScrolledWindow,
    rows: gtk::gio::ListStore,
    ok: gtk::Button,
    close: gtk::Button,
    preview: RefCell<Option<Preview>>,
    generation: Arc<AtomicU64>,
    running: Cell<bool>,
    placed: Cell<bool>,
    // False while the current batch can only make copies, so Replace is forced off.
    replaceable: Cell<bool>,
}

struct SizeRow {
    cells: [String; 6],
    tooltip: String,
    total: bool,
    // CSS class for the last column after saving: green for saved, red for failed.
    tone: &'static str,
}

const TONES: [&str; 2] = ["result-ok", "result-failed"];

impl SizeRow {
    fn measured(name: &str, from: u64, to: u64, action: Option<&str>) -> Self {
        let reduction = if to < from {
            format!("{} ({:.1}%)", gtk::glib::format_size(from - to), (from - to) as f64 * 100.0 / from as f64)
        } else {
            "Not smaller".into()
        };
        Self {
            cells: [name.into(), gtk::glib::format_size(from).into(), "→".into(), gtk::glib::format_size(to).into(), reduction, action.unwrap_or_default().into()],
            tooltip: format!("{name}\n{from} bytes → {to} bytes"),
            total: action.is_none(),
            tone: "",
        }
    }
}

fn size_table(rows: &gtk::gio::ListStore) -> gtk::ColumnView {
    let view = gtk::ColumnView::new(Some(gtk::NoSelection::new(Some(rows.clone()))));
    view.add_css_class("data-table");
    view.set_show_column_separators(false);
    view.set_show_row_separators(false);
    for (index, title) in ["Image", "From", "", "To", "Reduction", "Action"].into_iter().enumerate() {
        let factory = gtk::SignalListItemFactory::new();
        factory.connect_setup(move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
            let label = gtk::Label::new(None);
            label.set_xalign(if matches!(index, 1 | 3 | 4) { 1.0 } else { 0.0 });
            label.set_margin_vertical(4);
            if index == 0 {
                label.set_width_chars(14);
                label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
                label.set_single_line_mode(true);
            }
            item.set_child(Some(&label));
        });
        factory.connect_bind(move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
            let Some(label) = item.child().and_downcast::<gtk::Label>() else { return };
            let Some(data) = item.item().and_downcast::<gtk::glib::BoxedAnyObject>() else { return };
            let row = data.borrow::<SizeRow>();
            label.set_text(&row.cells[index]);
            label.set_tooltip_text(Some(&row.tooltip));
            if row.total {
                label.add_css_class("heading");
            } else {
                label.remove_css_class("heading");
            }
            if index == 5 {
                for tone in TONES {
                    label.remove_css_class(tone);
                }
                if !row.tone.is_empty() {
                    label.add_css_class(row.tone);
                }
            }
        });
        let column = gtk::ColumnViewColumn::new(Some(title), Some(factory));
        column.set_expand(index == 0);
        view.append_column(&column);
    }
    view
}

fn show(parent: &gtk::Window, paths: Vec<PathBuf>, start: Options, replacing: bool, tx: relm4::Sender<Msg>) -> gtk::Window {
    let win = gtk::Window::builder().title("Image Compress").modal(true).transient_for(parent)
        .destroy_with_parent(true).default_width(760).build();
    let column = gtk::Box::new(gtk::Orientation::Vertical, 10);
    column.set_margin_all(16);
    let format = gtk::DropDown::from_strings(&["Keep JPEG, PNG and WebP • Convert other images to WebP", "Convert all to WebP"]);
    format.set_selected(u32::from(start.webp));
    column.append(&format);
    let quality = gtk::Scale::with_range(gtk::Orientation::Horizontal, 1.0, 100.0, 1.0);
    quality.set_value(start.quality.into());
    quality.set_draw_value(true);
    quality.set_digits(0);
    quality.add_mark(compress::NORMAL.into(), gtk::PositionType::Bottom, Some("Normal"));
    quality.add_mark(compress::LOW_QUALITY.into(), gtk::PositionType::Bottom, Some("⚠ Low"));
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    row.append(&gtk::Label::new(Some("Smaller file")));
    quality.set_hexpand(true);
    row.append(&quality);
    row.append(&gtk::Label::new(Some("Higher quality")));
    column.append(&row);
    let low = gtk::Label::new(Some(&format!(
        "⚠ Below {}, JPEG and WebP images can get visible blocks and blur. PNG is not affected.", compress::LOW_QUALITY)));
    low.set_wrap(true);
    low.set_xalign(0.0);
    low.add_css_class("quality-warning");
    low.set_visible(start.quality < compress::LOW_QUALITY);
    let warn = low.clone();
    quality.connect_value_changed(move |scale| warn.set_visible((scale.value().round() as u8) < compress::LOW_QUALITY));
    column.append(&low);
    let info = gtk::Label::new(Some("JPEG and WebP are lossy. PNG stays lossless. EXIF and color profiles are kept where possible. Other metadata may be lost."));
    info.set_wrap(true);
    info.set_xalign(0.0);
    info.add_css_class("dim-label");
    column.append(&info);
    let copy = gtk::CheckButton::with_label("Create copies (name-compressed.ext)");
    let replace = gtk::CheckButton::with_label("Replace originals permanently (format changes always create copies)");
    replace.set_group(Some(&copy));
    copy.set_active(true);
    replace.set_active(replacing);
    column.append(&copy);
    column.append(&replace);
    let status = gtk::Label::new(None);
    status.set_xalign(0.0);
    status.set_wrap(true);
    status.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    status.add_css_class("heading");
    let status_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let wait = row::dot_spin();
    wait.set_content_width(16);
    wait.set_content_height(16);
    status_row.append(&wait);
    status_row.append(&status);
    column.append(&status_row);
    let rows = gtk::gio::ListStore::new::<gtk::glib::BoxedAnyObject>();
    let scroll = gtk::ScrolledWindow::builder().min_content_height(160).vexpand(true).child(&size_table(&rows)).build();
    column.append(&scroll);
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let saving = gtk::Label::new(None);
    saving.set_xalign(0.0);
    saving.set_hexpand(true);
    saving.set_ellipsize(gtk::pango::EllipsizeMode::End);
    saving.add_css_class("heading");
    let close = gtk::Button::with_label("Cancel");
    let ok = gtk::Button::with_label("OK");
    ok.add_css_class("suggested-action");
    buttons.append(&saving);
    buttons.append(&close);
    buttons.append(&ok);
    column.append(&buttons);
    win.set_child(Some(&column));

    let ui = Rc::new(Dialog {
        paths: Arc::new(paths), quality, format, copy, replace, status, saving, wait, scroll, rows, ok, close,
        preview: RefCell::new(None), generation: Arc::new(AtomicU64::new(0)), running: Cell::new(false),
        placed: Cell::new(false), replaceable: Cell::new(true),
    });
    let weak = Rc::downgrade(&ui);
    ui.quality.connect_value_changed(move |_| {
        if let Some(ui) = weak.upgrade() { ui.update(); }
    });
    let weak = Rc::downgrade(&ui);
    ui.format.connect_selected_notify(move |_| {
        if let Some(ui) = weak.upgrade() { ui.update(); }
    });
    let weak = Rc::downgrade(&ui);
    ui.replace.connect_toggled(move |_| {
        if let Some(ui) = weak.upgrade() { ui.summary(); }
    });
    let tx_close = tx.clone();
    let weak = Rc::downgrade(&ui);
    ui.ok.connect_clicked(move |button| {
        let Some(ui) = weak.upgrade() else { return };
        if !button.is_sensitive() { return; }
        // Freeze the approved settings before the button flash, not after it.
        button.set_sensitive(false);
        ui.quality.set_sensitive(false);
        ui.format.set_sensitive(false);
        ui.copy.set_sensitive(false);
        ui.replace.set_sensitive(false);
        let tx = tx.clone();
        shell::flash_then(button.upcast_ref(), move || {
            if ui.ok.is_mapped() && ui.generation.load(Ordering::Relaxed) != u64::MAX {
                ui.save(tx);
            }
        });
    });
    let weak = win.downgrade();
    let generation = ui.generation.clone();
    ui.close.connect_clicked(move |button| {
        generation.store(u64::MAX, Ordering::Relaxed);
        if let Some(win) = weak.upgrade() {
            shell::flash_then(button.upcast_ref(), move || win.close());
        }
    });
    let weak = win.downgrade();
    shell::on_escape(&win, move || {
        if let Some(win) = weak.upgrade() { win.close(); }
    });
    ui.update();
    let format = ui.format.clone();
    win.connect_close_request(move |_| {
        // A batch that can only make copies forces Replace off. That choice is not the user's.
        let replace = ui.replaceable.get().then(|| ui.replace.is_active());
        let quality = ui.quality.value().round() as u8;
        tx_close.emit(Msg::CompressChoices { quality, webp: ui.format.selected() == 1, replace });
        ui.generation.store(u64::MAX, Ordering::Relaxed);
        row::set_dot_spin(&ui.wait, false);
        gtk::glib::Propagation::Proceed
    });
    win.present();
    format.grab_focus();
    win
}

impl Dialog {
    fn update(self: &Rc<Self>) {
        if self.generation.load(Ordering::Relaxed) == u64::MAX {
            return;
        }
        self.generation.fetch_add(1, Ordering::Relaxed);
        self.preview.take();
        self.ok.set_sensitive(false);
        if let Some(win) = self.window() {
            win.set_default_widget(None::<&gtk::Widget>);
        }
        self.rows.remove_all();
        self.saving.set_text("");
        row::set_dot_spin(&self.wait, true);
        self.status.set_text(&format!("Calculating compressed sizes…   Selected: {}", self.paths.len()));
        if self.running.replace(true) {
            return;
        }
        // Debounce slider changes and keep at most one decoded image in flight.
        let ui = self.clone();
        gtk::glib::spawn_future_local(async move {
            loop {
                let id = ui.generation.load(Ordering::Relaxed);
                if id == u64::MAX { return; }
                // Only slider and format changes need debouncing.
                if id != 1 {
                    gtk::glib::timeout_future(Duration::from_millis(250)).await;
                }
                if id != ui.generation.load(Ordering::Relaxed) { continue; }
                let options = Options { quality: ui.quality.value().round() as u8, webp: ui.format.selected() == 1 };
                let paths = ui.paths.clone();
                let generation = ui.generation.clone();
                let result = gtk::gio::spawn_blocking(move || {
                    Preview::build(&paths, options, || generation.load(Ordering::Relaxed) != id)
                }).await;
                if id != ui.generation.load(Ordering::Relaxed) { continue; }
                ui.running.set(false);
                row::set_dot_spin(&ui.wait, false);
                match result {
                    Ok(Ok(preview)) => {
                        ui.ok.set_sensitive(preview.count() > 0);
                        if preview.replacements() == 0 {
                            ui.copy.set_active(true);
                        }
                        ui.replace.set_sensitive(preview.replacements() > 0);
                        ui.replaceable.set(preview.replacements() > 0);
                        ui.preview.replace(Some(preview));
                        ui.summary();
                    }
                    Ok(Err(err)) => ui.status.set_text(&format!("Couldn’t prepare the preview: {err}")),
                    Err(_) => ui.status.set_text("Preview stopped unexpectedly. Try another quality setting."),
                }
                ui.pick_default();
                break;
            }
        });
    }

    fn summary(&self) {
        let preview = self.preview.borrow();
        let Some(p) = preview.as_ref() else { return };
        let replacing = self.replace.is_active();
        let mut rows = Vec::with_capacity(p.details.len() + 1);
        if p.count() > 0 {
            rows.push(gtk::glib::BoxedAnyObject::new(SizeRow::measured("Total", p.before, p.after, None)));
        }
        for detail in &p.details {
            let row = match &detail.result {
                Ok(m) => {
                    let action = match (m.after >= m.before, m.converted, replacing) {
                        (true, _, _) => "Skip",
                        (_, true, _) => "WebP copy",
                        (_, _, true) => "Replace",
                        _ => "Copy",
                    };
                    SizeRow::measured(&detail.name, m.before, m.after, Some(action))
                }
                Err(err) => SizeRow {
                    cells: [detail.name.clone(), "—".into(), String::new(), "—".into(), "Unavailable".into(), "Skip".into()],
                    tooltip: format!("{}\n{err}", detail.name),
                    total: false,
                    tone: "",
                },
            };
            rows.push(gtk::glib::BoxedAnyObject::new(row));
        }
        self.rows.splice(0, self.rows.n_items(), &rows);
        self.saving.set_text(&reduction(p.before, p.after));
        let replace = if replacing { p.replacements() } else { 0 };
        let mut status = if p.count() == 0 {
            "Nothing to save. Try a lower quality or WebP.".to_string()
        } else {
            format!("Copies: {}     Replace: {}     Skip: {}", p.count() - replace, replace, self.paths.len() - p.count())
        };
        if let Some((name, err)) = p.details.iter().find_map(|row| row.result.as_ref().err().map(|err| (&row.name, err))) {
            if p.count() == 0 {
                status = "Nothing to save.".into();
            }
            status.push_str(&format!("\nSkipped {name}: {err}"));
        }
        self.status.set_text(&status);
        self.ok.set_label(if replace > 0 { "Replace originals" } else { "OK" });
    }

    fn window(&self) -> Option<gtk::Window> {
        self.ok.root().and_downcast::<gtk::Window>()
    }

    // Enter saves when there is something to save and closes when there is not. Replace is off until the user
    // picks it, and then OK replaces. The focus moves only for the first result, and only if the user has not moved it.
    fn pick_default(&self) {
        let Some(win) = self.window() else { return };
        let preview = self.preview.borrow();
        let button = match preview.as_ref() {
            Some(p) if p.count() > 0 => Some(&self.ok),
            _ => Some(&self.close),
        };
        win.set_default_widget(button);
        let untouched = gtk::prelude::GtkWindowExt::focus(&win).is_none_or(|at| at.is_ancestor(&self.format) || at == *self.format.upcast_ref::<gtk::Widget>());
        if !self.placed.replace(true) && untouched {
            if let Some(button) = button {
                button.grab_focus();
            }
        }
    }

    fn save(self: &Rc<Self>, tx: relm4::Sender<Msg>) {
        let Some(preview) = self.preview.take() else { return };
        let count = preview.count();
        let planned = preview.details.clone();
        let replace = self.replace.is_active();
        self.ok.set_visible(false);
        if let Some(win) = self.window() {
            win.set_default_widget(None::<&gtk::Widget>);
        }
        row::set_dot_spin(&self.wait, true);
        self.status.set_text("Saving images…");
        let ui = self.clone();
        let generation = self.generation.clone();
        gtk::glib::spawn_future_local(async move {
            let result = gtk::gio::spawn_blocking(move || {
                preview.save(replace, || generation.load(Ordering::Relaxed) == u64::MAX)
            }).await;
            let mut complete = false;
            let (status, failures) = match result {
                Ok(saved) => {
                    complete = saved.count == count;
                    ui.saving.set_text(&reduction(saved.before, saved.after));
                    let failures = ui.show_results(&planned, &saved);
                    let action = if ui.generation.load(Ordering::Relaxed) == u64::MAX && saved.count < count { "cancelled, saved" } else { "saved" };
                    let status = format!("Image Compress: {action} {} of {count}. Skipped in preview: {}.", saved.count, ui.paths.len() - count);
                    (status, failures)
                }
                Err(_) => ("Saving stopped unexpectedly. Check the output files before retrying.".into(), vec![String::new()]),
            };
            row::set_dot_spin(&ui.wait, false);
            let mut shown = status.clone();
            for failure in failures.iter().filter(|line| !line.is_empty()).take(3) {
                shown.push('\n');
                shown.push_str(failure);
            }
            if failures.len() > 3 {
                shown.push_str(&format!("\n…and {} more. Hover a red row for the reason.", failures.len() - 3));
            }
            ui.status.set_text(&shown);
            if !failures.is_empty() {
                ui.status.add_css_class(TONES[1]);
            } else if complete {
                ui.status.add_css_class(TONES[0]);
            }
            ui.close.set_label("Close");
            if let Some(win) = ui.window() {
                win.set_default_widget(Some(&ui.close));
            }
            ui.close.grab_focus();
            tx.emit(Msg::ImagesSaved(status));
        });
    }
}

impl Dialog {
    // The preview table again, with the outcome in the last column. Returns one line per failed image.
    fn show_results(&self, planned: &[compress::PreviewRow], saved: &compress::Saved) -> Vec<String> {
        let outcome: std::collections::HashMap<usize, &Result<PathBuf, String>> = saved.results.iter().map(|(row, result)| (*row, result)).collect();
        let mut rows = Vec::with_capacity(planned.len() + 1);
        let mut failures = Vec::new();
        if saved.count > 0 {
            let mut total = SizeRow::measured("Total", saved.before, saved.after, None);
            total.cells[5] = format!("{} saved", saved.count);
            total.tone = TONES[0];
            rows.push(total);
        }
        for (at, detail) in planned.iter().enumerate() {
            let row = match (&detail.result, outcome.get(&at)) {
                (Ok(m), Some(Ok(path))) => {
                    let mut row = SizeRow::measured(&detail.name, m.before, m.after, Some("Saved"));
                    row.tooltip = format!("{}\nSaved as {}\n{} bytes → {} bytes", detail.name, path.display(), m.before, m.after);
                    row.tone = TONES[0];
                    row
                }
                (Ok(m), Some(Err(err))) => {
                    failures.push(format!("Couldn’t save {}: {err}", detail.name));
                    let mut row = SizeRow::measured(&detail.name, m.before, m.after, Some("Failed"));
                    row.tooltip = format!("{}\n{err}", detail.name);
                    row.tone = TONES[1];
                    row
                }
                // Planned but not reached: saving was cancelled first.
                (Ok(m), None) if m.after < m.before => SizeRow::measured(&detail.name, m.before, m.after, Some("Not saved")),
                (Ok(m), None) => SizeRow::measured(&detail.name, m.before, m.after, Some("Skipped")),
                (Err(err), _) => SizeRow {
                    cells: [detail.name.clone(), "—".into(), String::new(), "—".into(), "Unavailable".into(), "Skipped".into()],
                    tooltip: format!("{}\n{err}", detail.name),
                    total: false,
                    tone: "",
                },
            };
            rows.push(row);
        }
        let rows: Vec<_> = rows.into_iter().map(gtk::glib::BoxedAnyObject::new).collect();
        self.rows.splice(0, self.rows.n_items(), &rows);
        if let Some(column) = self.scroll.child().and_downcast::<gtk::ColumnView>().and_then(|view| view.columns().item(5)).and_downcast::<gtk::ColumnViewColumn>() {
            column.set_title(Some("Result"));
        }
        failures
    }
}

// Shown under the table, so a long batch needs no scrolling to its Total row.
fn reduction(before: u64, after: u64) -> String {
    if after >= before {
        return String::new();
    }
    let saved = before - after;
    format!("Total reduction: {} of {} ({:.1}%)", gtk::glib::format_size(saved), gtk::glib::format_size(before), saved as f64 * 100.0 / before as f64)
}

#[test]
#[ignore = "requires a graphical session"]
fn compress_window_previews_before_saving() {
    gtk::init().unwrap();
    shell::set_flash_enabled(true);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("photo.bmp");
    image::RgbImage::new(120, 90).save(&path).unwrap();
    let dest = dir.path().join("photo-compressed.webp");
    let (tx, rx) = relm4::channel();
    let parent = gtk::Window::new();
    let win = show(&parent, vec![path.clone()], Options { quality: compress::NORMAL, webp: false }, false, tx);
    let column = win.child().unwrap();
    let row = column.first_child().unwrap().next_sibling().unwrap();
    let quality = row.first_child().unwrap().next_sibling().and_downcast::<gtk::Scale>().unwrap();
    let buttons = column.last_child().unwrap();
    let scroll = buttons.prev_sibling().and_downcast::<gtk::ScrolledWindow>().unwrap();
    let table = scroll.child().and_downcast::<gtk::ColumnView>().unwrap();
    let model = table.model().unwrap();
    let ok = buttons.last_child().and_downcast::<gtk::Button>().unwrap();
    let close = ok.prev_sibling().and_downcast::<gtk::Button>().unwrap();
    let saving = close.prev_sibling().and_downcast::<gtk::Label>().unwrap();
    let wait = |ready: &dyn Fn() -> bool| {
        let start = std::time::Instant::now();
        while !ready() {
            assert!(start.elapsed() < Duration::from_secs(8));
            gtk::glib::MainContext::default().iteration(false);
        }
    };
    wait(&|| ok.is_sensitive());
    assert_eq!(win.default_widget().as_ref(), Some(ok.upcast_ref()));
    assert_eq!(model.n_items(), 2);
    let total = model.item(0).and_downcast::<gtk::glib::BoxedAnyObject>().unwrap();
    let file = model.item(1).and_downcast::<gtk::glib::BoxedAnyObject>().unwrap();
    let total = total.borrow::<SizeRow>();
    let file = file.borrow::<SizeRow>();
    assert_eq!(file.cells[0], "photo.bmp");
    assert_eq!(file.cells[1], gtk::glib::format_size(std::fs::metadata(&path).unwrap().len()).as_str());
    assert_eq!(file.cells[1..5], total.cells[1..5]);
    assert!(file.cells[4].contains('%'));
    assert_eq!(file.cells[5], "WebP copy");
    assert!(saving.text().starts_with("Total reduction: "));
    quality.set_value(50.0);
    assert!(!ok.is_sensitive());
    assert!(win.default_widget().is_none());
    assert_eq!(model.n_items(), 0);
    wait(&|| ok.is_sensitive());
    assert!(!dest.exists());
    ok.emit_clicked();
    assert!(!quality.is_sensitive());
    assert!(!ok.is_sensitive());
    wait(&|| close.label().as_deref() == Some("Close"));
    assert!(matches!(rx.recv_sync(), Some(Msg::ImagesSaved(_))));
    let saved = model.item(1).and_downcast::<gtk::glib::BoxedAnyObject>().unwrap();
    let saved = saved.borrow::<SizeRow>();
    assert_eq!((saved.cells[5].as_str(), saved.tone), ("Saved", TONES[0]));
    drop(saved);
    assert_eq!(win.default_widget().as_ref(), Some(close.upcast_ref()));
    assert_eq!(image::image_dimensions(dest).unwrap(), (120, 90));
    assert!(path.exists());
    win.close();
    // A BMP can only become a copy, so the remembered Replace choice is left alone.
    assert!(matches!(rx.recv_sync(), Some(Msg::CompressChoices { quality: 50, webp: false, replace: None })));
}

