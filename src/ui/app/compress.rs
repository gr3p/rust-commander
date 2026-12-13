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
        show(&self.shell.window, paths, self.tx.clone());
    }
}

struct Dialog {
    paths: Arc<Vec<PathBuf>>,
    quality: gtk::Scale,
    format: gtk::DropDown,
    copy: gtk::CheckButton,
    replace: gtk::CheckButton,
    status: gtk::Label,
    wait: gtk::DrawingArea,
    details: gtk::TextBuffer,
    ok: gtk::Button,
    close: gtk::Button,
    preview: RefCell<Option<Preview>>,
    generation: Arc<AtomicU64>,
    running: Cell<bool>,
}

fn show(parent: &gtk::Window, paths: Vec<PathBuf>, tx: relm4::Sender<Msg>) -> gtk::Window {
    let win = gtk::Window::builder().title("Image Compress").modal(true).transient_for(parent)
        .destroy_with_parent(true).default_width(550).build();
    let column = gtk::Box::new(gtk::Orientation::Vertical, 10);
    column.set_margin_all(16);
    let format = gtk::DropDown::from_strings(&["Keep JPEG, PNG and WebP • Convert other images to WebP", "Convert all to WebP"]);
    column.append(&format);
    let quality = gtk::Scale::with_range(gtk::Orientation::Horizontal, 1.0, 100.0, 1.0);
    quality.set_value(compress::NORMAL.into());
    quality.set_draw_value(true);
    quality.set_digits(0);
    quality.add_mark(compress::NORMAL.into(), gtk::PositionType::Bottom, Some("Normal"));
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    row.append(&gtk::Label::new(Some("Smaller file")));
    quality.set_hexpand(true);
    row.append(&quality);
    row.append(&gtk::Label::new(Some("Higher quality")));
    column.append(&row);
    let info = gtk::Label::new(Some("JPEG and WebP are lossy. PNG stays lossless. EXIF and color profiles are kept where possible. Other metadata may be lost."));
    info.set_wrap(true);
    info.set_xalign(0.0);
    info.add_css_class("dim-label");
    column.append(&info);
    let copy = gtk::CheckButton::with_label("Create copies (name-compressed.ext)");
    let replace = gtk::CheckButton::with_label("Replace originals permanently (format changes always create copies)");
    replace.set_group(Some(&copy));
    copy.set_active(true);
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
    let list = gtk::TextView::builder().editable(false).cursor_visible(false).wrap_mode(gtk::WrapMode::WordChar)
        .left_margin(8).right_margin(8).top_margin(8).bottom_margin(8).pixels_below_lines(4).build();
    let scroll = gtk::ScrolledWindow::builder().min_content_height(130).vexpand(true).child(&list).build();
    column.append(&scroll);
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    buttons.set_halign(gtk::Align::End);
    let close = gtk::Button::with_label("Cancel");
    let ok = gtk::Button::with_label("OK");
    ok.add_css_class("suggested-action");
    buttons.append(&close);
    buttons.append(&ok);
    column.append(&buttons);
    win.set_child(Some(&column));

    let ui = Rc::new(Dialog {
        paths: Arc::new(paths), quality, format, copy, replace, status, wait, details: list.buffer(), ok, close,
        preview: RefCell::new(None), generation: Arc::new(AtomicU64::new(0)), running: Cell::new(false),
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
    let weak = Rc::downgrade(&ui);
    shell::on_click(&ui.ok, move || {
        if let Some(ui) = weak.upgrade() { ui.save(tx.clone()); }
    });
    let weak = win.downgrade();
    shell::on_click(&ui.close, move || {
        if let Some(win) = weak.upgrade() { win.close(); }
    });
    let weak = win.downgrade();
    shell::on_escape(&win, move || {
        if let Some(win) = weak.upgrade() { win.close(); }
    });
    ui.update();
    win.connect_close_request(move |_| {
        ui.generation.store(u64::MAX, Ordering::Relaxed);
        row::set_dot_spin(&ui.wait, false);
        gtk::glib::Propagation::Proceed
    });
    win.present();
    win
}

impl Dialog {
    fn update(self: &Rc<Self>) {
        self.generation.fetch_add(1, Ordering::Relaxed);
        self.preview.take();
        self.ok.set_sensitive(false);
        self.details.set_text("");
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
                gtk::glib::timeout_future(Duration::from_millis(250)).await;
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
                        ui.details.set_text(&preview.details.join("\n"));
                        ui.ok.set_sensitive(preview.count() > 0);
                        if preview.replacements() == 0 {
                            ui.copy.set_active(true);
                        }
                        ui.replace.set_sensitive(preview.replacements() > 0);
                        ui.preview.replace(Some(preview));
                        ui.summary();
                    }
                    Ok(Err(err)) => ui.status.set_text(&format!("Couldn’t prepare the preview: {err}")),
                    Err(_) => ui.status.set_text("Preview stopped unexpectedly. Try another quality setting."),
                }
                break;
            }
        });
    }

    fn summary(&self) {
        let preview = self.preview.borrow();
        let Some(p) = preview.as_ref() else { return };
        if p.count() == 0 {
            self.status.set_text("Nothing to save. Try a lower quality or WebP.");
            return;
        }
        let replace = if self.replace.is_active() { p.replacements() } else { 0 };
        let smaller = p.before - p.after;
        self.status.set_text(&format!("{} → {}   •   {} smaller ({:.1}%)\nCopies: {}   •   Replace: {}   •   Skip: {}",
            gtk::glib::format_size(p.before), gtk::glib::format_size(p.after), gtk::glib::format_size(smaller),
            smaller as f64 * 100.0 / p.before as f64, p.count() - replace, replace, self.paths.len() - p.count()));
        self.ok.set_label(if replace > 0 { "Replace originals" } else { "OK" });
    }

    fn save(self: &Rc<Self>, tx: relm4::Sender<Msg>) {
        let Some(preview) = self.preview.take() else { return };
        let count = preview.count();
        let replace = self.replace.is_active();
        self.quality.set_sensitive(false);
        self.format.set_sensitive(false);
        self.copy.set_sensitive(false);
        self.replace.set_sensitive(false);
        self.ok.set_visible(false);
        row::set_dot_spin(&self.wait, true);
        self.status.set_text("Saving images…");
        let ui = self.clone();
        let generation = self.generation.clone();
        gtk::glib::spawn_future_local(async move {
            let result = gtk::gio::spawn_blocking(move || {
                preview.save(replace, || generation.load(Ordering::Relaxed) == u64::MAX)
            }).await;
            let status = match result {
                Ok((saved, details)) => {
                    ui.details.set_text(&details.join("\n"));
                    format!("Image Compress: saved {saved} of {count}. Skipped in preview: {}.", ui.paths.len() - count)
                }
                Err(_) => "Saving stopped unexpectedly. Check the output files before retrying.".into(),
            };
            row::set_dot_spin(&ui.wait, false);
            ui.status.set_text(&status);
            ui.close.set_label("Close");
            tx.emit(Msg::ImagesSaved(status));
        });
    }
}

#[test]
#[ignore = "requires a graphical session"]
fn compress_window_previews_before_saving() {
    gtk::init().unwrap();
    shell::set_flash_enabled(false);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("photo.bmp");
    image::RgbImage::new(120, 90).save(&path).unwrap();
    let dest = dir.path().join("photo-compressed.webp");
    let (tx, rx) = relm4::channel();
    let parent = gtk::Window::new();
    let win = show(&parent, vec![path.clone()], tx);
    let column = win.child().unwrap();
    let row = column.first_child().unwrap().next_sibling().unwrap();
    let quality = row.first_child().unwrap().next_sibling().and_downcast::<gtk::Scale>().unwrap();
    let buttons = column.last_child().unwrap();
    let ok = buttons.last_child().and_downcast::<gtk::Button>().unwrap();
    let close = buttons.first_child().and_downcast::<gtk::Button>().unwrap();
    let wait = |ready: &dyn Fn() -> bool| {
        let start = std::time::Instant::now();
        while !ready() {
            assert!(start.elapsed() < Duration::from_secs(8));
            gtk::glib::MainContext::default().iteration(false);
        }
    };
    wait(&|| ok.is_sensitive());
    quality.set_value(50.0);
    assert!(!ok.is_sensitive());
    wait(&|| ok.is_sensitive());
    assert!(!dest.exists());
    ok.emit_clicked();
    wait(&|| close.label().as_deref() == Some("Close"));
    assert!(matches!(rx.recv_sync(), Some(Msg::ImagesSaved(_))));
    assert_eq!(image::image_dimensions(dest).unwrap(), (120, 90));
    assert!(path.exists());
    win.close();
}
