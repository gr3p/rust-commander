use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gtk::prelude::*;
use relm4::{RelmWidgetExt, gtk};
use rust_commander::compare::{self, Comparison, Difference};
use rust_commander::state::PaneId;

use super::App;
use crate::ui::{msg::Msg, shell};

impl App {
    pub(super) fn compare_panels(&mut self, folders: bool) {
        let paths = if folders {
            let tabs = [self.state.tab(PaneId::Left), self.state.tab(PaneId::Right)];
            if tabs.iter().any(|tab| tab.feed || tab.packed.is_some()) {
                self.status = "Open a folder in both panels first".into();
                return;
            }
            tabs.map(|tab| tab.path.clone())
        } else if let Some(pair) = self.state.marked_pair() {
            pair
        } else {
            self.show_error("Compare files", "Mark exactly one visible regular file in each panel with Space or Insert.");
            return;
        };
        show_comparison(&self.shell.window, paths, folders, self.state.show_hidden, self.tx.clone());
    }
}

fn show_comparison(
    parent: &impl IsA<gtk::Window>,
    paths: [PathBuf; 2],
    folders: bool,
    hidden: bool,
    tx: relm4::Sender<Msg>,
) -> gtk::Window {
    let window = gtk::Window::builder()
        .title(if folders { "Compare and synchronize folders" } else { "Compare marked files" })
        .transient_for(parent)
        .modal(true)
        .destroy_with_parent(true)
        .default_width(920)
        .default_height(550)
        .build();
    let column = gtk::Box::new(gtk::Orientation::Vertical, 8);
    column.set_margin_all(12);
    let headers = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    headers.set_homogeneous(true);
    for (side, path) in ["Left", "Right"].iter().zip(&paths) {
        let text = format!("{side}: {}", path.display());
        let label = gtk::Label::new(Some(&text));
        label.set_xalign(0.0);
        label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        label.set_tooltip_text(Some(&text));
        headers.append(&label);
    }
    column.append(&headers);
    let status = gtk::Label::new(Some("Comparing contents…"));
    status.set_xalign(0.0);
    status.set_wrap(true);
    column.append(&status);
    let close = gtk::Button::with_label("Cancel");
    close.set_halign(gtk::Align::End);
    let weak = window.downgrade();
    shell::on_click(&close, move || {
        if let Some(win) = weak.upgrade() {
            win.close();
        }
    });
    let weak = window.downgrade();
    shell::on_escape(&window, move || {
        if let Some(win) = weak.upgrade() {
            win.close();
        }
    });
    column.append(&close);
    window.set_child(Some(&column));
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    window.connect_close_request(move |_| {
        flag.store(true, Ordering::Relaxed);
        gtk::glib::Propagation::Proceed
    });
    window.present();

    let weak = window.downgrade();
    gtk::glib::spawn_future_local(async move {
        let roots = paths.clone();
        let flag = stop.clone();
        let result = gtk::gio::spawn_blocking(move || {
            if folders {
                compare::folders(&paths, hidden, &flag).map(ResultView::Folders)
            } else {
                compare::files(&paths, &flag).map(ResultView::Files)
            }
        })
        .await;
        let Some(win) = weak.upgrade().filter(|_| !stop.load(Ordering::Relaxed)) else { return };
        column.remove(&close);
        match result {
            Ok(Ok(ResultView::Files(diff))) => show_diff(&column, &status, diff),
            Ok(Ok(ResultView::Folders(rows))) => show_folders(&win, &column, &status, roots, rows, tx),
            Ok(Err(err)) => status.set_text(&format!("Comparison failed: {err}")),
            Err(_) => status.set_text("Comparison stopped unexpectedly"),
        }
        close.set_label("Close");
        column.append(&close);
    });
    window
}

enum ResultView {
    Files(Comparison),
    Folders(Vec<Difference>),
}

fn show_diff(column: &gtk::Box, status: &gtk::Label, diff: Comparison) {
    let Some(text) = diff.text else {
        status.set_text(&format!("Binary comparison · {}", diff.summary));
        return;
    };
    status.set_text(&format!("{} · − left only / + right only · ␍ CRLF", diff.summary));
    let panes = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    panes.set_homogeneous(true);
    let vertical = gtk::Adjustment::default();
    for body in text {
        let view = gtk::TextView::new();
        view.set_editable(false);
        view.set_monospace(true);
        view.set_wrap_mode(gtk::WrapMode::None);
        view.buffer().set_text(&body);
        let scroll = gtk::ScrolledWindow::new();
        scroll.set_vadjustment(Some(&vertical));
        scroll.set_child(Some(&view));
        scroll.set_vexpand(true);
        panes.append(&scroll);
    }
    column.append(&panes);
}

fn show_folders(
    win: &gtk::Window,
    column: &gtk::Box,
    status: &gtk::Label,
    roots: [PathBuf; 2],
    rows: Vec<Difference>,
    tx: relm4::Sender<Msg>,
) {
    if rows.is_empty() {
        status.set_text("No differences at this level. Subfolder contents were not compared.");
        return;
    }
    status.set_text(&format!(
        "{} differences · Current level only. Select rows with Ctrl or Shift, then choose a copy direction.",
        rows.len()
    ));
    let labels: Vec<_> = rows.iter().map(|row| format!("{:?}    —    {}", row.name, row.detail)).collect();
    let strings: Vec<_> = labels.iter().map(String::as_str).collect();
    let model = gtk::StringList::new(&strings);
    let selection = gtk::MultiSelection::new(Some(model));
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
        let label = gtk::Label::new(None);
        label.set_xalign(0.0);
        label.set_margin_all(5);
        item.set_child(Some(&label));
    });
    factory.connect_bind(|_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
        let Some(label) = item.child().and_downcast::<gtk::Label>() else { return };
        if let Some(text) = item.item().and_downcast::<gtk::StringObject>() {
            label.set_text(&text.string());
        }
    });
    let list = gtk::ListView::new(Some(selection.clone()), Some(factory));
    list.add_css_class("search-results");
    let scroll = gtk::ScrolledWindow::new();
    scroll.set_vexpand(true);
    scroll.set_child(Some(&list));
    column.append(&scroll);
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let rows = Rc::new(rows);
    for (from, title) in ["Copy left → right", "Copy right → left"].into_iter().enumerate() {
        let button = gtk::Button::with_label(title);
        let (selection, rows, roots) = (selection.clone(), rows.clone(), roots.clone());
        let (weak, status, tx) = (win.downgrade(), status.clone(), tx.clone());
        shell::on_click(&button, move || {
            let Some(win) = weak.upgrade() else { return };
            let mut items = Vec::new();
            for (i, row) in rows.iter().enumerate() {
                if selection.is_selected(i as u32) {
                    let Some(pair) = row.pair(&roots, from) else {
                        status.set_text(&format!("Cannot copy {} in this direction. Deselect it first.", row.name.display()));
                        return;
                    };
                    items.push(pair);
                }
            }
            if items.is_empty() {
                status.set_text("Select at least one row to copy.");
                return;
            }
            win.close();
            tx.emit(Msg::SyncFiles(items));
        });
        buttons.append(&button);
    }
    column.append(&buttons);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires a graphical session"]
    fn compare_windows_align_text_and_send_only_selected_rows() {
        gtk::init().unwrap();
        shell::set_flash_enabled(false);
        let parent = gtk::Window::new();
        let tmp = tempfile::tempdir().unwrap();
        let roots = [tmp.path().join("a"), tmp.path().join("b")];
        let paths = roots.each_ref().map(|root| root.join("note.txt"));
        for (i, root) in roots.iter().enumerate() {
            std::fs::create_dir(root).unwrap();
            std::fs::write(&paths[i], ["first\nlast", "first\nextra\nlast"][i]).unwrap();
        }
        std::fs::write(roots[0].join("other"), "unselected").unwrap();
        let (tx, rx) = relm4::channel();
        let ready = |win: &gtk::Window| {
            let status = win.child().unwrap().first_child().unwrap().next_sibling().and_downcast::<gtk::Label>().unwrap();
            let start = std::time::Instant::now();
            while status.text().starts_with("Comparing") {
                assert!(start.elapsed() < std::time::Duration::from_secs(5));
                gtk::glib::MainContext::default().iteration(false);
            }
            status.next_sibling().unwrap()
        };
        let files = show_comparison(&parent, paths.clone(), false, false, tx.clone());
        let panes = ready(&files);
        let left = panes.first_child().and_downcast::<gtk::ScrolledWindow>().unwrap();
        let right = panes.last_child().and_downcast::<gtk::ScrolledWindow>().unwrap();
        assert_eq!(left.vadjustment(), right.vadjustment());
        assert!(left.child().unwrap().is::<gtk::TextView>());
        files.close();
        let folders = show_comparison(&parent, roots, true, false, tx);
        let scroll = ready(&folders).downcast::<gtk::ScrolledWindow>().unwrap();
        let list = scroll.child().and_downcast::<gtk::ListView>().unwrap();
        let model = list.model().unwrap();
        assert_eq!(model.n_items(), 2);
        model.select_item(0, true);
        let button = scroll.next_sibling().unwrap().last_child().and_downcast::<gtk::Button>().unwrap();
        button.emit_clicked();
        assert!(!folders.is_visible());
        let Some(Msg::SyncFiles(items)) = rx.recv_sync() else { panic!("no copy request") };
        assert_eq!(items, [(paths[1].clone(), paths[0].clone())]);
    }
}
