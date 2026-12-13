use relm4::gtk;
use relm4::gtk::gdk::prelude::DisplayExt;
use relm4::gtk::gio::prelude::InputStreamExt;
use relm4::ComponentSender;

use rust_commander::clipboard::desktop_files;
use rust_commander::ops::Kind;

use crate::ui::msg::Msg;

use super::{jobs, App};

const FILE_CLIP: &[&str] = &[
    "x-special/gnome-copied-files",
    "x-special/mate-copied-files",
    "text/uri-list",
];

impl App {
    // The folder the list is showing. A file copied in Files lands here.
    pub(in crate::ui::app) fn paste_desktop(&mut self, sender: &ComponentSender<Self>) {
        if self.hold_archive() {
            return;
        }
        let dest = self.state.tab(self.state.active).path.clone();
        let Some(clipboard) = gtk::gdk::Display::default().map(|display| display.clipboard()) else {
            self.status = "Can’t paste files. The desktop clipboard is unavailable.".into();
            return;
        };
        let formats = clipboard.formats();
        if !FILE_CLIP.iter().any(|mime| formats.contain_mime_type(mime)) {
            self.status = "Copy or cut files in a file manager before pasting here.".into();
            return;
        }
        let tx = sender.input_sender().clone();
        clipboard.read_async(FILE_CLIP, gtk::glib::Priority::DEFAULT, gtk::gio::Cancellable::NONE, move |result| {
            let msg = match result {
                Ok((stream, mime)) => match read_clipboard(&stream) {
                    Ok(bytes) => Msg::DesktopPaste { mime: mime.to_string(), bytes, dest },
                    Err(err) => Msg::Status(err),
                },
                Err(err) => Msg::Status(format!("Couldn’t read the clipboard: {err}")),
            };
            tx.emit(msg);
        });
    }

    pub(in crate::ui::app) fn paste_desktop_files(
        &mut self,
        mime: &str,
        bytes: &[u8],
        dest: &std::path::Path,
        sender: &ComponentSender<Self>,
    ) {
        let files = desktop_files(mime, bytes);
        if files.paths.is_empty() {
            self.status = "No local file paths found on the clipboard. Copy the files again.".into();
            return;
        }
        let items: Vec<_> = jobs::items_into(files.paths, dest).into_iter().filter(|(src, dst)| src != dst).collect();
        if items.is_empty() {
            self.status = "Nothing pasted. The selected items are already in this folder.".into();
            return;
        }
        let cut = files.cut;
        let kind = if cut { Kind::Move } else { Kind::Copy };
        let started = self.job.is_none();
        self.spawn_transfer(items, kind, sender);
        // A cut is one paste. Leaving it would move the same files again.
        if cut && started && self.job.is_some() {
            if let Some(clipboard) = gtk::gdk::Display::default().map(|display| display.clipboard()) {
                if clipboard.set_content(None::<&gtk::gdk::ContentProvider>).is_err() {
                    clipboard.set_text("");
                }
            }
        }
    }
}

fn read_clipboard(stream: &gtk::gio::InputStream) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    loop {
        let chunk = stream.read_bytes(64 * 1024, gtk::gio::Cancellable::NONE)
            .map_err(|err| format!("Couldn’t read the file list from the clipboard: {err}"))?;
        if chunk.is_empty() {
            break;
        }
        out.extend_from_slice(&chunk);
        if out.len() > 1024 * 1024 {
            return Err("The clipboard file list exceeds 1 MiB. Copy fewer items at a time.".into());
        }
    }
    let _ = stream.close(gtk::gio::Cancellable::NONE);
    Ok(out)
}
