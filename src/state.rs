use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

// Unique across all tabs, so a late listing can never land in a tab that moved after a close.
static TOKENS: AtomicU64 = AtomicU64::new(1);

fn fresh_token() -> u64 {
    TOKENS.fetch_add(1, Ordering::Relaxed)
}

use crate::entry::Entry;
use crate::listing::{self, SortKey};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaneId {
    Left = 0,
    Right = 1,
}

impl PaneId {
    pub fn other(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
        }
    }

    pub fn index(self) -> usize {
        self as usize
    }

    pub fn from_index(i: usize) -> Self {
        if i == 0 { Self::Left } else { Self::Right }
    }
}

#[derive(Clone, Copy, Debug)]
enum Step {
    Record,
    Replace,
    Back,
    Forward,
}

/// The panel is showing the inside of an archive. `path` stays the real folder that holds `file`.
#[derive(Clone, Debug)]
pub struct Packed {
    pub file: PathBuf,
    pub prefix: String,
    pub members: Vec<crate::archive::Member>,
}

#[derive(Clone, Debug)]
pub struct Tab {
    pub path: PathBuf,
    pub entries: Vec<Entry>,
    pub cursor: usize,
    pub marked: HashSet<PathBuf>,
    pub back: Vec<PathBuf>,
    pub forward: Vec<PathBuf>,
    pub token: u64,
    /// Flat hit list. Entry paths are absolute (`FEED`), not children of `path`.
    pub feed: bool,
    pub packed: Option<Packed>,
    // The tab stays in the old folder until the listing for `token` arrives.
    pending: Option<(PathBuf, Step)>,
    // File the cursor lands on when the pending listing arrives.
    aim: Option<String>,
}

impl Tab {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            entries: Vec::new(),
            cursor: 0,
            marked: HashSet::new(),
            back: Vec::new(),
            forward: Vec::new(),
            token: fresh_token(),
            feed: false,
            packed: None,
            pending: None,
            aim: None,
        }
    }

    fn wait_for(&mut self, path: PathBuf, step: Step) -> u64 {
        self.pending = Some((path, step));
        self.aim = None;
        self.token = fresh_token();
        self.token
    }

    fn commit(&mut self, path: PathBuf, step: Step) {
        match step {
            Step::Record if self.path != path => {
                self.back.push(self.path.clone());
                self.forward.clear();
            }
            Step::Record | Step::Replace => {}
            Step::Back => {
                self.back.pop();
                self.forward.push(self.path.clone());
            }
            Step::Forward => {
                self.forward.pop();
                self.back.push(self.path.clone());
            }
        }
        self.path = path;
        self.cursor = 0;
        self.marked.clear();
    }
}

#[derive(Clone, Debug)]
pub struct Pane {
    pub tabs: Vec<Tab>,
    pub active: usize,
    pub filter: String,
    pub sort: SortKey,
    pub ascending: bool,
    pub thumbs: bool,
}

impl Pane {
    fn new(path: PathBuf) -> Self {
        Self {
            tabs: vec![Tab::new(path)],
            active: 0,
            filter: String::new(),
            sort: SortKey::Name,
            ascending: true,
            thumbs: false,
        }
    }

    pub fn tab(&self) -> &Tab {
        &self.tabs[self.active]
    }

    pub fn tab_mut(&mut self) -> &mut Tab {
        let i = self.active;
        &mut self.tabs[i]
    }
}

#[derive(Clone, Debug)]
pub struct AppState {
    pub panes: [Pane; 2],
    pub active: PaneId,
    pub show_hidden: bool,
    pub quick_view: bool,
    pub panel_terminal: bool,
    pub preview_gen: u64,
    pub bookmarks: Vec<(String, PathBuf)>,
}

impl AppState {
    pub fn new(left: PathBuf, right: PathBuf) -> Self {
        Self {
            panes: [Pane::new(left), Pane::new(right)],
            active: PaneId::Left,
            show_hidden: false,
            quick_view: false,
            panel_terminal: false,
            preview_gen: 0,
            bookmarks: Vec::new(),
        }
    }

    pub fn pane(&self, id: PaneId) -> &Pane {
        &self.panes[id.index()]
    }

    pub fn pane_mut(&mut self, id: PaneId) -> &mut Pane {
        &mut self.panes[id.index()]
    }

    pub fn tab(&self, id: PaneId) -> &Tab {
        self.pane(id).tab()
    }

    pub fn tab_mut(&mut self, id: PaneId) -> &mut Tab {
        self.pane_mut(id).tab_mut()
    }

    pub fn visible(&self, id: PaneId) -> Vec<usize> {
        let pane = self.pane(id);
        listing::visible_indices(
            &pane.tab().entries,
            pane.sort,
            pane.ascending,
            self.show_hidden,
            &pane.filter,
        )
    }

    fn visible_count(&self, id: PaneId) -> usize {
        let pane = self.pane(id);
        listing::visible_count(&pane.tab().entries, self.show_hidden, &pane.filter)
    }

    pub fn cursor_entry(&self, id: PaneId) -> Option<&Entry> {
        let pane = self.pane(id);
        let tab = pane.tab();
        listing::visible_entry(&tab.entries, pane.sort, pane.ascending, self.show_hidden, &pane.filter, tab.cursor)
    }

    pub fn show_hits(&mut self, id: PaneId, paths: &[PathBuf]) {
        let entries = paths.iter().filter_map(|path| hit_entry(path)).collect();
        let tab = self.tab_mut(id);
        // A folder load still on its way must not replace the hits.
        tab.token = fresh_token();
        tab.pending = None;
        tab.aim = None;
        tab.feed = true;
        tab.packed = None;
        tab.entries = entries;
        tab.cursor = 0;
        tab.marked.clear();
    }

    /// After a job the hits are looked up again. Gone ones drop out and the list stays a search result.
    pub fn refresh_hits(&mut self, id: PaneId) {
        let dir = self.tab(id).path.clone();
        let tab = self.tab_mut(id);
        tab.entries = tab.entries.iter().filter_map(|entry| hit_entry(&listing::entry_path(&dir, entry))).collect();
        tab.marked.retain(|path| fs::symlink_metadata(path).is_ok());
        let len = self.visible_count(id);
        let tab = self.tab_mut(id);
        tab.cursor = tab.cursor.min(len.saturating_sub(1));
    }

    pub fn location(&self, id: PaneId) -> String {
        let tab = self.tab(id);
        if let Some(packed) = &tab.packed {
            crate::archive::location(&packed.file, &packed.prefix)
        } else {
            tab.path.display().to_string()
        }
    }

    /// Mark key for a row. Inside an archive it is not a file in the real folder.
    pub fn entry_mark(tab: &Tab, entry: &Entry) -> PathBuf {
        if let Some(packed) = &tab.packed {
            if entry.name.as_ref() != ".." {
                return crate::archive::mark_path(&packed.file, &packed.prefix, entry.name.as_ref());
            }
        }
        listing::entry_path(&tab.path, entry)
    }

    pub fn show_archive(
        &mut self,
        id: PaneId,
        token: u64,
        file: PathBuf,
        members: Vec<crate::archive::Member>,
        prefix: String,
        aim: Option<String>,
        readme: bool,
    ) -> bool {
        let show_hidden = self.show_hidden;
        let pane = self.pane_mut(id);
        let sort = pane.sort;
        let ascending = pane.ascending;
        if readme {
            pane.filter.clear();
        }
        let filter = if readme { String::new() } else { pane.filter.clone() };
        let entries = crate::archive::browse_entries(&members, &prefix);
        let visible = listing::visible_indices(&entries, sort, ascending, show_hidden, &filter);
        let cursor = if let Some(name) = aim.as_deref() {
            visible.iter().position(|&slot| entries[slot].name.as_ref() == name).unwrap_or(0)
        } else if readme {
            visible.iter().position(|&slot| crate::archive::is_readme(entries[slot].name.as_ref())).unwrap_or(0)
        } else {
            0
        };
        let Some(tab) = pane.tabs.iter_mut().find(|tab| tab.token == token) else {
            return false;
        };
        tab.token = fresh_token();
        tab.pending = None;
        tab.aim = None;
        tab.feed = false;
        tab.packed = Some(Packed { file, prefix, members });
        tab.entries = entries;
        tab.cursor = cursor;
        tab.marked.clear();
        true
    }

    pub fn open_archive_dir(&mut self, id: PaneId, folder: &str) -> bool {
        let prefix = {
            let Some(packed) = &self.tab(id).packed else { return false };
            format!("{}/", crate::archive::member_name(&packed.prefix, folder))
        };
        self.retarget_archive(id, prefix, None)
    }

    /// `Some(true)` moved up inside the archive. `Some(false)` is the root, so the caller leaves.
    pub fn climb_archive(&mut self, id: PaneId) -> Option<bool> {
        let next = {
            let packed = self.tab(id).packed.as_ref()?;
            crate::archive::prefix_up(&packed.prefix)
        };
        let Some(prefix) = next else { return Some(false) };
        self.retarget_archive(id, prefix, None).then_some(true)
    }

    fn retarget_archive(&mut self, id: PaneId, prefix: String, aim: Option<String>) -> bool {
        let show_hidden = self.show_hidden;
        let pane = self.pane_mut(id);
        let sort = pane.sort;
        let ascending = pane.ascending;
        let tab = pane.tab_mut();
        let entries = {
            let Some(packed) = tab.packed.as_ref() else { return false };
            crate::archive::browse_entries(&packed.members, &prefix)
        };
        // Another folder starts unfiltered, as outside the archive.
        let visible = listing::visible_indices(&entries, sort, ascending, show_hidden, "");
        let cursor = aim
            .as_deref()
            .and_then(|name| visible.iter().position(|&slot| entries[slot].name.as_ref() == name))
            .unwrap_or(0);
        let Some(packed) = tab.packed.as_mut() else { return false };
        packed.prefix = prefix;
        tab.entries = entries;
        tab.cursor = cursor;
        tab.marked.clear();
        self.pane_mut(id).filter.clear();
        true
    }

    /// Drops the archive view and aims the cursor at the archive file when the folder reloads.
    pub fn close_archive(&mut self, id: PaneId) -> bool {
        let tab = self.tab_mut(id);
        let Some(packed) = tab.packed.take() else { return false };
        tab.marked.clear();
        // The archive rows would read as files in the folder until its listing arrives.
        tab.entries.clear();
        tab.cursor = 0;
        if let Some(name) = packed.file.file_name() {
            tab.aim = Some(name.to_string_lossy().into_owned());
        }
        true
    }

    pub fn selected_paths(&self, id: PaneId) -> Vec<PathBuf> {
        let tab = self.tab(id);
        if tab.packed.is_some() {
            return Vec::new();
        }
        if tab.marked.is_empty() {
            return self.cursor_entry(id)
                .filter(|e| e.name.as_ref() != "..")
                .map(|e| listing::entry_path(&tab.path, e))
                .into_iter()
                .collect();
        }
        let vis = self.visible(id);
        let mut marked = Vec::new();
        let mut current = None;
        for (row, i) in vis.into_iter().enumerate() {
            let entry = &tab.entries[i];
            if entry.name.as_ref() == ".." {
                continue;
            }
            let path = listing::entry_path(&tab.path, entry);
            if tab.marked.contains(&path) {
                marked.push(path);
            } else if row == tab.cursor {
                current = Some(path);
            }
        }
        if marked.is_empty() {
            marked.extend(current);
        }
        marked
    }

    pub fn toggle_mark(&mut self) {
        self.toggle_at_cursor(true);
    }

    pub fn mark_pattern(&mut self, pattern: &str, mark: bool) -> usize {
        let pattern: Vec<_> = pattern.to_lowercase().chars().collect();
        let id = self.active;
        let visible = self.visible(id);
        let tab = self.tab_mut(id);
        let mut changed = 0;
        for i in visible {
            let entry = &tab.entries[i];
            if entry.is_dir() || !listing::wildcard_match(&pattern, &entry.name.to_lowercase()) {
                continue;
            }
            let path = Self::entry_mark(tab, entry);
            changed += usize::from(if mark { tab.marked.insert(path) } else { tab.marked.remove(&path) });
        }
        changed
    }

    pub fn marked_pair(&self) -> Option<[PathBuf; 2]> {
        let marked = |id| {
            let tab = self.tab(id);
            if tab.packed.is_some() || tab.marked.len() != 1 {
                return None;
            }
            let path = tab.marked.iter().next()?;
            self.visible(id).into_iter().any(|i| {
                let e = &tab.entries[i];
                !e.is_dir() && !e.is_symlink() && Self::entry_mark(tab, e) == *path
            }).then(|| path.clone())
        };
        Some([marked(PaneId::Left)?, marked(PaneId::Right)?])
    }

    // First press marks every visible row except `..`. When those are already
    // marked, the next press clears the whole set, including filtered rows.
    pub fn toggle_visible_marks(&mut self) -> bool {
        let id = self.active;
        let vis = self.visible(id);
        let paths: Vec<PathBuf> = vis
            .iter()
            .filter_map(|&i| {
                let tab = self.tab(id);
                let entry = &tab.entries[i];
                if entry.name.as_ref() == ".." {
                    return None;
                }
                Some(Self::entry_mark(tab, entry))
            })
            .collect();
        if paths.is_empty() {
            return false;
        }
        let all = paths.iter().all(|path| self.tab(id).marked.contains(path));
        let tab = self.tab_mut(id);
        if all {
            tab.marked.clear();
            false
        } else {
            for path in paths {
                tab.marked.insert(path);
            }
            true
        }
    }

    pub fn toggle_mark_stay(&mut self) {
        self.toggle_at_cursor(false);
    }

    fn toggle_at_cursor(&mut self, advance: bool) {
        let id = self.active;
        let vis = self.visible(id);
        let cursor = self.tab(id).cursor;
        let Some(&idx) = vis.get(cursor) else {
            return;
        };
        let path = {
            let tab = self.tab(id);
            let entry = &tab.entries[idx];
            if entry.name.as_ref() == ".." {
                return;
            }
            Self::entry_mark(tab, entry)
        };
        let tab = self.tab_mut(id);
        if !tab.marked.insert(path.clone()) {
            tab.marked.remove(&path);
        }
        if advance && cursor + 1 < vis.len() {
            tab.cursor = cursor + 1;
        }
        if advance && cursor + 1 < vis.len() {
            self.preview_gen = self.preview_gen.wrapping_add(1);
        }
    }

    pub fn mirror_to_other(&mut self) -> (PaneId, PathBuf, u64) {
        let src = self.active;
        let current = self.tab(src).path.clone();
        // The folder under the cursor. A file keeps this panel's own directory, and the other cursor follows it.
        let under = self.cursor_entry(src).filter(|entry| entry.name.as_ref() != "..");
        let file = under.filter(|entry| !entry.is_dir() && !self.tab(src).feed).map(|entry| entry.name.to_string());
        let path = under
            .filter(|entry| entry.is_dir())
            .map(|entry| listing::entry_path(&current, entry))
            .unwrap_or(current);
        let dest = src.other();
        let token = self.navigate(dest, path.clone(), true);
        if let Some(name) = file {
            self.tab_mut(dest).aim = Some(name);
        }
        (dest, path, token)
    }

    pub fn navigate(&mut self, id: PaneId, path: PathBuf, record: bool) -> u64 {
        self.tab_mut(id).wait_for(path, if record { Step::Record } else { Step::Replace })
    }

    pub fn enter(&mut self) -> Option<(PaneId, PathBuf, u64)> {
        let id = self.active;
        let next = {
            let entry = self.cursor_entry(id)?;
            if !entry.is_dir() && entry.name.as_ref() != ".." {
                return None;
            }
            listing::entry_path(&self.tab(id).path, entry)
        };
        let token = self.navigate(id, next.clone(), true);
        Some((id, next, token))
    }

    pub fn up(&mut self) -> Option<(PaneId, PathBuf, u64)> {
        let id = self.active;
        let parent = self.tab(id).path.parent()?.to_path_buf();
        let token = self.navigate(id, parent.clone(), true);
        Some((id, parent, token))
    }

    // A refresh during a pending move reloads the target, not the folder on screen.
    pub fn refresh(&mut self, id: PaneId) -> (PathBuf, u64) {
        let tab = self.tab_mut(id);
        tab.token = fresh_token();
        let path = tab.pending.as_ref().map_or(&tab.path, |(path, _)| path).clone();
        (path, tab.token)
    }

    pub fn go_back(&mut self, id: PaneId) -> Option<(PathBuf, u64)> {
        let tab = self.tab_mut(id);
        let prev = tab.back.last()?.clone();
        Some((prev.clone(), tab.wait_for(prev, Step::Back)))
    }

    pub fn go_forward(&mut self, id: PaneId) -> Option<(PathBuf, u64)> {
        let tab = self.tab_mut(id);
        let next = tab.forward.last()?.clone();
        Some((next.clone(), tab.wait_for(next, Step::Forward)))
    }

    pub fn apply_listing(&mut self, id: PaneId, tab_index: usize, token: u64, entries: Vec<Entry>) -> bool {
        let show_hidden = self.show_hidden;
        let pane = self.pane_mut(id);
        let sort = pane.sort;
        let ascending = pane.ascending;
        let filter = pane.filter.clone();
        let Some(tab) = pane.tabs.iter_mut().find(|tab| tab.token == token) else {
            return false;
        };
        let _ = tab_index;
        let aim = tab.aim.take();
        // A reload of the same folder keeps the cursor on its file, not on its row number.
        let kept = tab.pending.is_none().then(|| {
            listing::visible_entry(&tab.entries, sort, ascending, show_hidden, &filter, tab.cursor).map(|entry| entry.name.clone())
        });
        // The filter belongs to the folder on screen. A new folder starts unfiltered.
        let left = tab.pending.as_ref().is_some_and(|(next, _)| next != &tab.path);
        if let Some((path, step)) = tab.pending.take() {
            tab.commit(path, step);
        }
        tab.feed = false;
        tab.packed = None;
        tab.entries = entries;
        let shown = if left { "" } else { filter.as_str() };
        let visible = listing::visible_indices(&tab.entries, sort, ascending, show_hidden, shown);
        let aimed = aim.and_then(|name| visible.iter().position(|&slot| tab.entries[slot].name.as_ref() == name));
        if let Some(at) = aimed {
            tab.cursor = at;
        } else if let Some(at) = kept.flatten().and_then(|name| visible.iter().position(|&slot| tab.entries[slot].name == name)) {
            tab.cursor = at;
        } else if visible.is_empty() {
            tab.cursor = 0;
        } else if tab.cursor >= visible.len() {
            tab.cursor = visible.len() - 1;
        }
        if left {
            pane.filter.clear();
        }
        true
    }

    // Failed or timed out: stay in the old folder. A fresh token makes a late answer miss.
    pub fn cancel_load(&mut self, id: PaneId, token: u64) -> bool {
        let Some(tab) = self.pane_mut(id).tabs.iter_mut().find(|tab| tab.token == token) else {
            return false;
        };
        tab.pending = None;
        tab.aim = None;
        tab.token = fresh_token();
        true
    }

    pub fn new_tab(&mut self, id: PaneId) -> (usize, PathBuf, u64) {
        let path = self.tab(id).path.clone();
        let pane = self.pane_mut(id);
        pane.tabs.push(Tab::new(path.clone()));
        pane.active = pane.tabs.len() - 1;
        let token = pane.tab().token;
        (pane.active, path, token)
    }

    pub fn close_tab(&mut self, id: PaneId) {
        let pane = self.pane_mut(id);
        if pane.tabs.len() == 1 {
            return;
        }
        pane.tabs.remove(pane.active);
        if pane.active >= pane.tabs.len() {
            pane.active = pane.tabs.len() - 1;
        }
    }

    pub fn next_tab(&mut self, id: PaneId, back: bool) {
        let pane = self.pane_mut(id);
        let n = pane.tabs.len();
        if n <= 1 {
            return;
        }
        if back {
            pane.active = (pane.active + n - 1) % n;
        } else {
            pane.active = (pane.active + 1) % n;
        }
    }

    pub fn move_cursor(&mut self, delta: isize) {
        let id = self.active;
        let len = self.visible_count(id) as isize;
        if len == 0 {
            return;
        }
        let cur = self.tab(id).cursor as isize;
        let next = (cur + delta).clamp(0, len - 1) as usize;
        self.tab_mut(id).cursor = next;
        self.preview_gen = self.preview_gen.wrapping_add(1);
    }

    pub fn set_cursor(&mut self, index: usize) {
        let id = self.active;
        let len = self.visible_count(id);
        if len == 0 {
            return;
        }
        self.tab_mut(id).cursor = index.min(len - 1);
        self.preview_gen = self.preview_gen.wrapping_add(1);
    }

    pub fn transfer_items(&self, same_dir_name: Option<&str>) -> Vec<(PathBuf, PathBuf)> {
        let sources = self.selected_paths(self.active);
        if let Some(name) = same_dir_name {
            return sources
                .into_iter()
                .take(1)
                .map(|src| {
                    let parent = src.parent().unwrap_or(Path::new(".")).to_path_buf();
                    (src, parent.join(name))
                })
                .collect();
        }
        let dest_dir = self.tab(self.active.other()).path.clone();
        sources
            .into_iter()
            .map(|src| {
                let name = src.file_name().unwrap_or_default().to_os_string();
                (src, dest_dir.join(name))
            })
            .collect()
    }
}

fn hit_entry(path: &Path) -> Option<Entry> {
    use std::os::unix::fs::MetadataExt;
    let name = path.file_name()?.to_string_lossy().into_owned();
    let meta = fs::symlink_metadata(path).ok()?;
    let mut flags = crate::entry::FEED;
    if meta.is_dir() && !meta.file_type().is_symlink() {
        flags |= crate::entry::DIR;
    }
    if meta.file_type().is_symlink() {
        flags |= crate::entry::LINK;
    }
    let mtime = meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|dur| dur.as_secs() as i64)
        .unwrap_or(0);
    Some(Entry {
        name: name.into(),
        raw: Some(path.as_os_str().into()),
        size: meta.len(),
        mtime,
        mode: meta.mode(),
        flags,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::{Entry, DIR};

    fn file(name: &str) -> Entry {
        Entry {
            name: name.into(),
            raw: None,
            size: 1,
            mtime: 0,
            mode: 0o644,
            flags: 0,
        }
    }

    #[test]
    fn cursor_matches_display_order_with_ties_filters_and_hidden_files() {
        let mut state = AppState::new("/left".into(), "/right".into());
        let id = PaneId::Left;
        let mut hidden = file(".hidden.txt");
        hidden.flags |= crate::entry::HIDDEN;
        state.tab_mut(id).entries = vec![Entry::dotdot(), dir("sub"), hidden, file("z.rs"), file("Å.txt"), file("å.txt")];
        for sort in [SortKey::Name, SortKey::Size, SortKey::Ext, SortKey::Time, SortKey::Attr] {
            state.pane_mut(id).sort = sort;
            for ascending in [false, true] {
                state.pane_mut(id).ascending = ascending;
                for filter in ["", "*.TXT", "å", "missing"] {
                    state.pane_mut(id).filter = filter.into();
                    for show_hidden in [true, false] {
                        state.show_hidden = show_hidden;
                        let visible = state.visible(id);
                        state.set_cursor(usize::MAX);
                        assert_eq!(state.tab(id).cursor, visible.len() - 1);
                        for (row, &slot) in visible.iter().enumerate() {
                            state.set_cursor(row);
                            assert!(std::ptr::eq(state.cursor_entry(id).unwrap(), &state.tab(id).entries[slot]));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn back_returns_to_the_folder_before() {
        let mut state = AppState::new("/left".into(), "/right".into());
        state.tab_mut(PaneId::Left).entries = vec![Entry::dotdot(), dir("sub")];
        state.set_cursor(1);
        let (_, path, token) = state.enter().unwrap();
        assert_eq!(path, PathBuf::from("/left/sub"));
        assert!(state.apply_listing(PaneId::Left, 0, token, vec![Entry::dotdot(), file("a.txt")]));
        let (prev, token) = state.go_back(PaneId::Left).unwrap();
        assert_eq!(prev, PathBuf::from("/left"));
        assert!(state.apply_listing(PaneId::Left, 0, token, vec![Entry::dotdot(), dir("sub")]));
        assert_eq!(state.tab(PaneId::Left).path, PathBuf::from("/left"));
        assert!(state.go_back(PaneId::Left).is_none());
    }

    #[test]
    fn filtered_marks_fall_back_to_the_cursor_but_not_the_parent() {
        let mut state = AppState::new("/left".into(), "/right".into());
        let id = PaneId::Left;
        state.tab_mut(id).entries = vec![Entry::dotdot(), file("a.txt"), file("b.rs")];
        state.tab_mut(id).marked.insert("/left/a.txt".into());
        state.pane_mut(id).filter = "*.rs".into();
        assert!(state.selected_paths(id).is_empty());
        state.move_cursor(1);
        assert_eq!(state.selected_paths(id), [PathBuf::from("/left/b.rs")]);
    }

    #[test]
    fn pattern_marks_only_visible_files_and_diff_never_uses_the_cursor() {
        let mut state = AppState::new("/left".into(), "/right".into());
        let (left, right) = (PaneId::Left, PaneId::Right);
        let mut hidden = file(".a.txt");
        hidden.flags |= crate::entry::HIDDEN;
        state.tab_mut(left).entries = vec![Entry::dotdot(), dir("d.txt"), file("Ö.TXT"), file("other.txt"), hidden];
        state.tab_mut(right).entries = vec![file("test")];
        state.pane_mut(left).filter = "ö".into();
        assert_eq!(state.mark_pattern("*.txt", true), 1);
        state.pane_mut(left).filter.clear();
        assert_eq!(state.mark_pattern("?.txt", true), 0);
        state.set_cursor(1);
        assert!(state.marked_pair().is_none());
        state.active = right;
        assert_eq!(state.mark_pattern("*", true), 1);
        assert_eq!(state.marked_pair(), Some([PathBuf::from("/left/Ö.TXT"), PathBuf::from("/right/test")]));
        state.active = left;
        assert_eq!(state.mark_pattern("*", true), 1);
        assert!(state.marked_pair().is_none());
        state.pane_mut(left).filter = "other".into();
        assert_eq!(state.mark_pattern("*", false), 1);
        assert!(state.tab(left).marked.contains(Path::new("/left/Ö.TXT")));
    }

    #[test]
    fn ctrl_a_marks_visible_then_clears_all() {
        let mut state = AppState::new("/left".into(), "/right".into());
        state.tab_mut(PaneId::Left).entries = vec![Entry::dotdot(), file("a.txt"), file("b.txt")];
        assert!(state.toggle_visible_marks());
        let marked = &state.tab(PaneId::Left).marked;
        assert!(marked.contains(&PathBuf::from("/left/a.txt")));
        assert!(marked.contains(&PathBuf::from("/left/b.txt")));
        assert!(!marked.iter().any(|path| path.ends_with("..")));
        assert!(!state.toggle_visible_marks());
        assert!(state.tab(PaneId::Left).marked.is_empty());
    }

    #[test]
    fn ctrl_a_respects_the_filter() {
        let mut state = AppState::new("/left".into(), "/right".into());
        state.tab_mut(PaneId::Left).entries = vec![Entry::dotdot(), file("a.txt"), file("b.txt")];
        state.pane_mut(PaneId::Left).filter = "a".into();
        assert!(state.toggle_visible_marks());
        let marked = &state.tab(PaneId::Left).marked;
        assert!(marked.contains(&PathBuf::from("/left/a.txt")));
        assert!(!marked.contains(&PathBuf::from("/left/b.txt")));
    }

    fn dir(name: &str) -> Entry {
        Entry { flags: DIR, ..file(name) }
    }

    #[test]
    fn ctrl_arrow_opens_the_folder_under_the_cursor() {
        let mut state = AppState::new("/left".into(), "/right".into());
        state.tab_mut(PaneId::Left).entries = vec![Entry::dotdot(), dir("tmp"), file("swap.img")];
        state.set_cursor(1);
        let (dest, path, token) = state.mirror_to_other();
        assert_eq!(dest, PaneId::Right);
        assert_eq!(path, PathBuf::from("/left/tmp"));
        assert_eq!(state.tab(PaneId::Left).cursor, 1);
        assert!(state.tab(PaneId::Left).marked.is_empty());
        assert!(state.apply_listing(dest, 0, token, vec![Entry::dotdot()]));
        assert_eq!(state.tab(PaneId::Right).path, PathBuf::from("/left/tmp"));

        state.set_cursor(2);
        let (_, path, _) = state.mirror_to_other();
        assert_eq!(path, PathBuf::from("/left"));

        let mut state = AppState::new("/left".into(), "/home".into());
        state.active = PaneId::Right;
        state.tab_mut(PaneId::Right).entries = vec![Entry::dotdot(), dir("marcus")];
        state.set_cursor(1);
        let (dest, path, _) = state.mirror_to_other();
        assert_eq!(dest, PaneId::Left);
        assert_eq!(path, PathBuf::from("/home/marcus"));
    }

    #[test]
    fn ctrl_arrow_on_a_file_puts_the_other_cursor_on_it() {
        let mut state = AppState::new("/left".into(), "/right".into());
        let listing = || vec![Entry::dotdot(), file("a.png"), file("b.png"), file("c.png")];
        state.tab_mut(PaneId::Left).entries = listing();
        state.set_cursor(2);
        let (dest, path, token) = state.mirror_to_other();
        assert_eq!(path, PathBuf::from("/left"));
        assert!(state.apply_listing(dest, 0, token, listing()));
        assert_eq!(state.tab(dest).cursor, 2);
        assert_eq!(state.tab(PaneId::Left).cursor, 2);
    }

    #[test]
    fn directory_change_drops_the_filter() {
        let mut state = AppState::new("/left".into(), "/right".into());
        state.tab_mut(PaneId::Left).entries = vec![Entry::dotdot(), dir("Documents"), file("notes.txt")];
        state.pane_mut(PaneId::Left).filter = "d".into();
        state.set_cursor(1);
        let (_, path, token) = state.enter().unwrap();
        assert_eq!(path, PathBuf::from("/left/Documents"));
        assert!(state.apply_listing(
            PaneId::Left,
            0,
            token,
            vec![Entry::dotdot(), file("budget.txt"), file("draft.txt")]
        ));
        assert!(state.pane(PaneId::Left).filter.is_empty());
        assert_eq!(state.visible(PaneId::Left).len(), 3);

        state.pane_mut(PaneId::Left).filter = "b".into();
        let (_, token) = state.refresh(PaneId::Left);
        assert!(state.apply_listing(
            PaneId::Left,
            0,
            token,
            vec![Entry::dotdot(), file("budget.txt"), file("draft.txt")]
        ));
        assert_eq!(state.pane(PaneId::Left).filter, "b");
        assert_eq!(state.visible(PaneId::Left).len(), 2);
    }

    #[test]
    fn failed_enter_keeps_the_filter() {
        let mut state = AppState::new("/left".into(), "/right".into());
        state.tab_mut(PaneId::Left).entries = vec![Entry::dotdot(), dir("Documents")];
        state.pane_mut(PaneId::Left).filter = "d".into();
        state.set_cursor(1);
        let (_, _, token) = state.enter().unwrap();
        assert!(state.cancel_load(PaneId::Left, token));
        assert_eq!(state.pane(PaneId::Left).filter, "d");
    }

    #[test]
    fn ctrl_a_clears_marks_hidden_by_the_filter() {
        let mut state = AppState::new("/left".into(), "/right".into());
        state.tab_mut(PaneId::Left).entries = vec![Entry::dotdot(), file("a.txt"), file("b.txt")];
        state.toggle_visible_marks();
        state.pane_mut(PaneId::Left).filter = "a".into();
        assert!(!state.toggle_visible_marks());
        assert!(state.tab(PaneId::Left).marked.is_empty());
    }

    #[test]
    fn archive_rows_are_not_files_in_the_folder() {
        let mut state = AppState::new("/left".into(), "/right".into());
        let token = state.tab(PaneId::Left).token;
        let members = vec![
            crate::archive::Member { name: "README.md".into(), size: 5, dir: false },
            crate::archive::Member { name: "src/main.rs".into(), size: 2, dir: false },
        ];
        assert!(state.show_archive(PaneId::Left, token, "/left/notes.zip".into(), members, String::new(), None, true));
        let cursor = state.tab(PaneId::Left).cursor;
        let slot = state.visible(PaneId::Left)[cursor];
        assert_eq!(state.tab(PaneId::Left).entries[slot].name.as_ref(), "README.md");
        state.toggle_mark();
        assert!(state.tab(PaneId::Left).marked.contains(&PathBuf::from("/left/notes.zip/README.md")));
        assert!(state.selected_paths(PaneId::Left).is_empty());
        let src = state.visible(PaneId::Left).iter().position(|&slot| state.tab(PaneId::Left).entries[slot].name.as_ref() == "src").unwrap();
        state.set_cursor(src);
        assert!(state.open_archive_dir(PaneId::Left, "src"));
        assert!(state.tab(PaneId::Left).entries.iter().any(|entry| entry.name.as_ref() == "main.rs"));
        assert_eq!(state.climb_archive(PaneId::Left), Some(true));
        assert_eq!(state.climb_archive(PaneId::Left), Some(false));
        assert_eq!(state.location(PaneId::Left), "/left/notes.zip/");
        // A filter is for the folder it was typed in, and leaving drops the archive rows at once.
        state.pane_mut(PaneId::Left).filter = "src".into();
        assert!(state.open_archive_dir(PaneId::Left, "src"));
        assert!(state.pane(PaneId::Left).filter.is_empty());
        assert!(state.close_archive(PaneId::Left));
        assert!(state.tab(PaneId::Left).entries.is_empty());
        assert!(state.selected_paths(PaneId::Left).is_empty());
    }
}
