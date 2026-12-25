use std::path::PathBuf;

use relm4::gtk;
use relm4::gtk::prelude::*;
use relm4::prelude::*;

use rust_commander::places::{self, DiskInfo};

use super::App;
use crate::ui::msg::Msg;

impl App {
    // `None` is the disk under the active panel, which is what the hotkey asks for.
    // The disk is asked on a thread: a silent network mount must not hold the window.
    pub(in crate::ui::app) fn show_disk_info(&mut self, path: Option<PathBuf>, sender: &ComponentSender<Self>) {
        let dir = path.unwrap_or_else(|| self.state.tab(self.state.active).path.clone());
        self.read_gen = self.read_gen.wrapping_add(1);
        let generation = self.read_gen;
        self.disk_wait = Some(super::DiskWait { generation, dialog: self.dialog.clone() });
        self.paint_wait();
        let tx = sender.input_sender().clone();
        std::thread::spawn(move || {
            let info = places::disk_info(&dir).map_err(|err| format!("Couldn’t read disk information for {}: {err}", dir.display()));
            tx.emit(Msg::DiskInfoRead(generation, info));
        });
    }

    pub(in crate::ui::app) fn disk_info_read(&mut self, generation: u64, read: Result<DiskInfo, String>) {
        let Some(wait) = self.disk_wait.take_if(|wait| wait.generation == generation) else { return };
        self.paint_wait();
        if self.dialog.as_ref().is_some_and(|win| win.is_visible() && Some(win) != wait.dialog.as_ref()) {
            return;
        }
        let info = match read {
            Ok(info) => info,
            Err(err) => {
                self.status = err;
                return;
            }
        };
        self.close_dialog();
        let win = gtk::Window::new();
        win.set_title(Some("Disk info"));
        win.set_modal(true);
        win.set_transient_for(Some(&self.shell.window));
        win.set_default_width(480);
        let heading = gtk::Label::new(Some(&heading_of(&info)));
        heading.set_xalign(0.0);
        heading.add_css_class("cmd-head");
        let bar = gtk::ProgressBar::new();
        bar.set_fraction(f64::from(info.used_percent()) / 100.0);
        let summary = gtk::Label::new(Some(&places::summary(&info)));
        summary.set_xalign(0.0);
        let grid = rows(&info);
        let ok = gtk::Button::with_mnemonic("_OK");
        ok.add_css_class("fkey");
        ok.add_css_class("dialog-button");
        ok.set_halign(gtk::Align::End);
        let column = gtk::Box::new(gtk::Orientation::Vertical, 8);
        column.set_margin_all(12);
        column.append(&heading);
        column.append(&bar);
        column.append(&summary);
        column.append(&grid);
        column.append(&ok);
        win.set_child(Some(&column));
        win.set_default_widget(Some(&ok));
        let win_ok = win.clone();
        let win_esc = win.clone();
        crate::ui::shell::on_escape(&win, move || win_esc.close());
        crate::ui::shell::on_close_click(&ok, move || win_ok.close());
        win.present();
        ok.grab_focus();
        self.dialog = Some(win);
    }
}

// Disk info, Edit, the path field, the drive tip, F8, a file name check, F7 and Properties on a mount that goes silent, through the real message loop. The silence lasts while the file
// named by RUST_COMMANDER_SMOKE_NETFS_HANG exists (scripts/slowfs.py --hang-file); each call must return at once,
// and its answer must still arrive once the mount speaks again.
static SMOKE_PHASE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

thread_local! {
    static SMOKE_TIP: crate::ui::shell::SpaceTip = crate::ui::shell::SpaceTip::default();
}

impl App {
    pub(in crate::ui::app) fn smoke_net_ui(&mut self, step: u32, mount: &std::path::Path, sender: &ComponentSender<Self>) {
        use std::sync::atomic::Ordering;
        use std::time::{Duration, Instant};
        let fail = |why: &str| -> ! {
            eprintln!("SMOKE_NET_FAIL {why}");
            // A thread still waiting on the silent mount would keep the process from exiting until the mount speaks.
            if let Some(marker) = std::env::var_os("RUST_COMMANDER_SMOKE_NETFS_HANG") {
                let _ = std::fs::remove_file(marker);
            }
            std::process::exit(1)
        };
        let Some(marker) = std::env::var_os("RUST_COMMANDER_SMOKE_NETFS_HANG").map(PathBuf::from) else { fail("no hang file named") };
        // The mount is quiet for a while. A window that waits on it would be stuck as long.
        let hang = |marker: &PathBuf| {
            if std::fs::write(marker, b"").is_err() {
                fail("cannot make the hang file");
            }
            let marker = marker.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(3));
                let _ = std::fs::remove_file(marker);
            });
        };
        let quick = |what: &str, start: Instant| {
            if start.elapsed() > Duration::from_secs(1) {
                fail(&format!("{what} held the window for {:?}", start.elapsed()));
            }
        };
        let id = rust_commander::state::PaneId::Left;
        let preview_text = |app: &Self| {
            let buffer = app.shell.panes[id.other().index()].preview.buffer();
            buffer.text(&buffer.start_iter(), &buffer.end_iter(), false).to_string()
        };
        if step > 80 {
            fail(&format!("nothing happened in time, phase {}", SMOKE_PHASE.load(Ordering::Relaxed)));
        }
        match SMOKE_PHASE.load(Ordering::Relaxed) {
            0 => {
                let token = self.state.navigate(id, mount.to_path_buf(), true);
                let Ok(entries) = rust_commander::listing::read_dir(mount) else { fail("cannot list the mount") };
                self.state.apply_listing(id, self.state.pane(id).active, token, entries);
                self.state.active = id;
                let Some(pos) = self.state.visible(id).iter().position(|&i| self.state.tab(id).entries[i].name.as_ref() == "note.txt") else {
                    fail("note.txt is not listed")
                };
                self.state.set_cursor(pos);
                self.state.quick_view = true;
                self.touch(id);
                SMOKE_PHASE.store(1, Ordering::Relaxed);
            }
            1 => {
                hang(&marker);
                let start = Instant::now();
                self.show_disk_info(Some(mount.to_path_buf()), sender);
                quick("Disk info", start);
                let start = Instant::now();
                self.toggle_quick_edit(sender);
                quick("Edit in quick view", start);
                SMOKE_PHASE.store(2, Ordering::Relaxed);
            }
            2 => {
                let info = self.dialog.as_ref().and_then(|win| win.title()).is_some_and(|title| title == "Disk info");
                if !(info && self.shell.editing.get() && preview_text(self) == "hello\n") {
                    return;
                }
                self.close_dialog();
                self.stop_quick_edit(false, sender);
                self.open_lister(sender);
                SMOKE_PHASE.store(3, Ordering::Relaxed);
            }
            3 => {
                if self.lister.is_none() {
                    return;
                }
                hang(&marker);
                let start = Instant::now();
                self.start_lister_edit(sender);
                quick("Edit in the viewer", start);
                SMOKE_PHASE.store(4, Ordering::Relaxed);
            }
            4 => {
                let Some(lister) = self.lister.as_ref() else { fail("the viewer closed") };
                let buffer = lister.view.buffer();
                if !(self.lister_editing() && buffer.text(&buffer.start_iter(), &buffer.end_iter(), false) == "hello\n") {
                    return;
                }
                if !self.close_lister() {
                    fail("the unchanged viewer would not close");
                }
                // Tab in the path field lists the folder, and only d9 starts with "d9". The field keeps its text while focused.
                let field = self.shell.panes[id.index()].path.clone();
                field.grab_focus();
                field.set_text("d9");
                if !self.focus_inside(&field) {
                    fail("the path field did not take the focus");
                }
                hang(&marker);
                let start = Instant::now();
                self.complete_typed_path(id.index(), "d9".into());
                quick("Path completion", start);
                SMOKE_PHASE.store(5, Ordering::Relaxed);
            }
            5 => {
                if self.shell.panes[id.index()].path.text().as_str() != "d9/" {
                    return;
                }
                hang(&marker);
                let start = Instant::now();
                self.go_typed_path(id.index(), "d9/");
                quick("Opening a typed path", start);
                SMOKE_PHASE.store(6, Ordering::Relaxed);
            }
            6 => {
                if !self.state.tab(id).path.ends_with("d9") {
                    return;
                }
                // A drive button's tip asks for free space each time it opens.
                hang(&marker);
                let start = Instant::now();
                SMOKE_TIP.with(|tip| tip.text(mount, || {}));
                quick("The drive tip", start);
                SMOKE_PHASE.store(7, Ordering::Relaxed);
            }
            7 => {
                if SMOKE_TIP.with(|tip| tip.text(mount, || {})).is_empty() {
                    return;
                }
                // F8 asks whether the trash can take the folder, which stats it on the silent mount.
                if !self.point_at(id, "s") {
                    fail("no folder s in d9");
                }
                hang(&marker);
                let start = Instant::now();
                self.on_fkey(8, false, sender);
                quick("F8", start);
                SMOKE_PHASE.store(8, Ordering::Relaxed);
            }
            8 => {
                let Some(win) = self.dialog.clone().filter(|win| win.title().as_deref() == Some("Delete s permanently?")) else {
                    return;
                };
                // The answer came seconds late, so Enter must not delete.
                let enter = win.default_widget().and_downcast::<gtk::Button>().and_then(|button| button.label());
                if enter.as_deref() != Some("_Cancel") {
                    fail(&format!("a late delete question starts on {enter:?}"));
                }
                self.ask = None;
                self.close_dialog();
                // A new checksum file named like a folder already there. d8 was not looked at lately, so the kernel
                // has nothing cached and the name check must wait for the silent mount.
                hang(&marker);
                let start = Instant::now();
                self.check_target(super::Queued::Checksum(super::Checksum {
                    root: self.state.tab(id).path.clone(),
                    sources: self.state.selected_paths(id),
                    dest: mount.join("d8"),
                    kind: Some(rust_commander::sum::Kind::Md5),
                }), sender);
                quick("The checksum name check", start);
                SMOKE_PHASE.store(9, Ordering::Relaxed);
            }
            9 => {
                let Some(win) = self.dialog.clone().filter(|win| win.title().as_deref() == Some("Overwrite checksum?")) else {
                    return;
                };
                let enter = win.default_widget().and_downcast::<gtk::Button>().and_then(|button| button.label());
                if enter.as_deref() != Some("_Cancel") {
                    fail(&format!("the overwrite question starts on {enter:?}"));
                }
                self.ask = None;
                self.queued = None;
                self.close_dialog();
                // F7 looks the new name up on the silent mount. slowfs makes no folders, so the answer is an error.
                hang(&marker);
                let start = Instant::now();
                self.ask = Some(super::Ask::Mkdir);
                self.on_submit("x", sender);
                quick("F7", start);
                SMOKE_PHASE.store(10, Ordering::Relaxed);
            }
            10 => {
                if !self.dialog.as_ref().is_some_and(|win| win.title().as_deref() == Some("New folder")) {
                    return;
                }
                self.close_dialog();
                // Properties stat the item under the cursor, still the folder s.
                hang(&marker);
                let start = Instant::now();
                self.show_properties(sender);
                quick("Properties", start);
                SMOKE_PHASE.store(11, Ordering::Relaxed);
            }
            11 => {
                if !self.dialog.as_ref().is_some_and(|win| win.title().as_deref() == Some("Properties")) {
                    return;
                }
                self.close_dialog();
                SMOKE_PHASE.store(12, Ordering::Relaxed);
            }
            _ => {
                // Threads still asking the mount hold the exit until it speaks again.
                if marker.exists() {
                    return;
                }
                println!("SMOKE_NET_OK disk info, Edit, the path field, the drive tip, F8, the checksum name check, F7 and Properties answered while the mount was silent");
                std::process::exit(0);
            }
        }
    }
}

fn heading_of(info: &DiskInfo) -> String {
    match &info.label {
        Some(label) => format!("{label}  ({})", info.mount.display()),
        None => info.mount.display().to_string(),
    }
}

fn rows(info: &DiskInfo) -> gtk::Grid {
    let size = |n: u64| rust_commander::props::size_line(n);
    let mut rows = vec![
        ("Mount point", info.mount.display().to_string()),
        ("Device", info.device.clone()),
        ("File system", info.fstype.clone()),
    ];
    if let Some(label) = &info.label {
        rows.push(("Label", label.clone()));
    }
    if let Some(uuid) = &info.uuid {
        rows.push(("UUID", uuid.clone()));
    }
    rows.push(("Mount options", info.options.replace(',', ", ")));
    rows.push(("Size", size(info.total)));
    rows.push(("Used", format!("{}  ({}%)", size(info.used()), info.used_percent())));
    rows.push(("Free", size(info.free)));
    if info.avail != info.free {
        rows.push(("Available to you", size(info.avail)));
    }
    if info.files > 0 {
        rows.push(("Inodes", format!("{} used of {}", info.files - info.files_free.min(info.files), info.files)));
    }
    let grid = gtk::Grid::new();
    grid.set_column_spacing(18);
    grid.set_row_spacing(6);
    grid.set_margin_top(8);
    for (row, (name, value)) in rows.iter().enumerate() {
        let name_label = gtk::Label::new(Some(name));
        name_label.set_xalign(0.0);
        name_label.set_yalign(0.0);
        name_label.add_css_class("dim-label");
        let value_label = gtk::Label::new(Some(value));
        value_label.set_xalign(0.0);
        value_label.set_wrap(true);
        value_label.set_hexpand(true);
        value_label.set_selectable(true);
        grid.attach(&name_label, 0, row as i32, 1, 1);
        grid.attach(&value_label, 1, row as i32, 1, 1);
    }
    grid
}
