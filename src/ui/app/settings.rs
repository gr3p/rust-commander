use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::Ordering;

use relm4::gtk;
use relm4::gtk::gdk::Key;
use relm4::gtk::prelude::*;
use relm4::prelude::*;

use rust_commander::config::{self};
use rust_commander::entry::Entry;
use rust_commander::state::PaneId;
use rust_commander::theme::{self, Palette};

use crate::ui::msg::Msg;

use super::{App, SettingsUi, SIZING, home_dir};

// What a cell needs beyond its text: the label's end margin, what the column adds around its cell, and a pixel of slack.
const CELL_EXTRA: i32 = 8 + 13 + 2;
// The file icon in front of a name.
const ICON_WIDTH: i32 = 20;
// A header button's padding and the room the column keeps beside it.
const HEADER_EXTRA: i32 = 33;
// The arrow of the column the list is sorted by.
const SORT_ARROW: i32 = 16;
// Names never get less than this many characters before the list scrolls sideways.
const NAME_FLOOR_CHARS: usize = 18;
const PANE_FRAME: i32 = 2;
const SCROLLBAR: i32 = 16;
const GLYPH_COLUMN: i32 = 12;
const PANED_HANDLE: i32 = 1;

fn is_data_column(col: &gtk::ColumnViewColumn) -> bool {
    col.title().is_some_and(|title| crate::ui::row::is_fitted_title(title.as_str()))
}

/// What the columns of one pane need: the width that shows the widest cell in each, and the least that Name gets.
#[derive(Clone, Copy, Debug)]
pub(in crate::ui::app) struct ColumnPlan {
    ideal: [i32; 5],
    name_floor: i32,
}

impl ColumnPlan {
    fn fit(&self, avail: i32) -> [i32; 5] {
        rust_commander::listing::fit_columns(self.ideal, self.name_floor, avail)
    }
}

impl App {
    pub(super) fn save_settings(&self) {
        match config::save(&self.cfg) {
            Ok(()) => self.config_save_failed.set(false),
            Err(err) => {
                let reason = format!("Couldn’t save {}: {err}", config::config_path().display());
                rust_commander::log::error(&reason);
                self.tx.emit(Msg::Status(reason.clone()));
                // Sliders and column drags may try to save repeatedly.
                if !self.config_save_failed.replace(true) {
                    let parent = self.settings.as_ref().map(|ui| &ui.window).unwrap_or(&self.shell.window);
                    gtk::AlertDialog::builder()
                        .message("Settings weren’t saved")
                        .detail(format!("{reason}\n\nChanges are still active in this window. Check folder permissions and free space before closing."))
                        .build()
                        .show(Some(parent));
                }
            }
        }
    }

    // The theme palette is the base. Whatever the user set in F12 comes after it and wins.
    pub(in crate::ui::app) fn apply_css(&self, palette: &Palette) {
        let image = self.background_path();
        let style = theme::ShellStyle::load();
        theme::set_current(palette);
        if let Some(settings) = gtk::Settings::default() {
            settings.set_gtk_application_prefer_dark_theme(!palette.light);
        }
        let px = style.font_px;
        let sheet = format!(
            "window, label, entry, button {{ font-family: monospace, \"JetBrainsMono Nerd Font\", \"JetBrains Mono\", \"Noto Sans CJK SC\"; font-size: {px}px; }}\ntextview, textview text {{ font-family: \"DejaVu Sans Mono\", \"JetBrains Mono\", monospace; font-size: {px}px; }}\n{}{}{}{}{}{}",
            theme::stylesheet(palette, &style),
            theme::list_background(
                palette,
                &self.cfg.background_color,
                &image,
                self.cfg.background_alpha,
                self.cfg.background_stretch,
            ),
            theme::cursor_bar(palette, &self.cfg.cursor_color, self.cfg.cursor_alpha, &self.cfg.cursor_text_color, self.cfg.cursor_frame),
            theme::archive_text(palette, &self.cfg.archive_color),
            theme::marked_text(palette, &self.cfg.mark_color),
            theme::blink(palette, &self.cfg.blink_color),
        );
        self.shell.css.load_from_data(&sheet);
        let name = theme::active_name(&self.cfg.theme, &config::active_theme_path());
        let terminal = theme::load_terminal(&name, &self.cfg.background_color);
        for shell in &self.shell.shells {
            crate::ui::shell::paint_terminal(&shell.term, &terminal);
        }
    }

    pub(in crate::ui::app) fn watch_columns(&self, sender: &ComponentSender<Self>) {
        for pane in 0..2 {
            let cols = self.shell.panes[pane].list.columns();
            for i in 0..cols.n_items() {
                let Some(col) = cols.item(i).and_then(|obj| obj.downcast::<gtk::ColumnViewColumn>().ok()) else { continue };
                let tx = sender.input_sender().clone();
                col.connect_fixed_width_notify(move |col| {
                    if SIZING.load(Ordering::Relaxed) {
                        return;
                    }
                    if !col.title().is_some_and(|title| crate::ui::row::is_fitted_title(title.as_str())) {
                        return;
                    }
                    tx.emit(Msg::ColumnSized(pane));
                });
            }
        }
    }

    // Pixels a text takes in the font of the file list.
    fn text_px(&self, pane: usize, text: &str) -> i32 {
        self.shell.panes[pane].list.create_pango_layout(Some(text)).pixel_size().0
    }

    fn widest_px(&self, pane: usize, texts: &[String]) -> i32 {
        texts.iter().map(|text| self.text_px(pane, text)).max().unwrap_or(0)
    }

    /// What the columns of a pane want to show its entries. Everything is measured in the font of the list, so a
    /// column is as wide as its widest cell and no wider: names get the rest of the pane.
    fn plan_columns(&self, pane: usize, entries: &[Entry]) -> ColumnPlan {
        use rust_commander::listing::SortKey;
        let texts = rust_commander::listing::column_texts(entries);
        let icon = if self.cfg.file_icons { ICON_WIDTH } else { 0 };
        let cell = |texts: &[String]| self.widest_px(pane, texts) + CELL_EXTRA;
        let content = [
            cell(&texts.name) + icon,
            cell(&texts.ext),
            cell(&texts.size),
            cell(&texts.date),
            cell(&texts.attr),
        ];
        // The header keeps its whole title, and the arrow when the list is sorted by it.
        let sorted = match self.state.pane(PaneId::from_index(pane)).sort {
            SortKey::Name => 0,
            SortKey::Ext => 1,
            SortKey::Size => 2,
            SortKey::Time => 3,
            SortKey::Attr => 4,
        };
        let mut ideal = content;
        for (i, title) in ["Name", "Ext", "Size", "Date", "Attr"].into_iter().enumerate() {
            let arrow = if i == sorted { SORT_ARROW } else { 0 };
            ideal[i] = content[i].max(self.text_px(pane, title) + HEADER_EXTRA + arrow);
        }
        let name_floor = self.text_px(pane, &"0".repeat(NAME_FLOOR_CHARS)) + icon + CELL_EXTRA;
        ColumnPlan { ideal, name_floor }
    }

    pub(in crate::ui::app) fn layout_columns(&mut self, pane: usize, entries: &[Entry]) {
        self.set_name_expand(pane, self.cfg.auto_columns);
        let widths = if self.cfg.auto_columns {
            let plan = self.plan_columns(pane, entries);
            self.wanted_widths[pane] = Some(plan);
            plan.fit(self.pane_width(pane))
        } else if self.cfg.column_widths.len() == 5 {
            let w = &self.cfg.column_widths;
            [w[0], w[1], w[2], w[3], w[4]]
        } else {
            return;
        };
        self.apply_widths(pane, widths);
    }

    // With auto sizing the Name column takes whatever the pane has left, so the other columns are never followed by
    // an empty strip, whatever the scrollbar does. Its fixed width is then only the least it gets.
    fn set_name_expand(&self, pane: usize, on: bool) {
        let cols = self.shell.panes[pane].list.columns();
        for i in 0..cols.n_items() {
            let Some(col) = cols.item(i).and_then(|obj| obj.downcast::<gtk::ColumnViewColumn>().ok()) else { continue };
            if col.title().is_some_and(|title| !title.is_empty()) {
                if col.expands() != on {
                    col.set_expand(on);
                }
                return;
            }
        }
    }

    // Room for the data columns: the pane minus its frame, the glyph column and a scrollbar that may come.
    fn pane_width(&self, pane: usize) -> i32 {
        let paned = &self.shell.paned;
        let total = paned.width();
        if total <= 0 {
            return 0;
        }
        let side = if pane == 0 { paned.position() } else { total - paned.position() - PANED_HANDLE };
        // The usage bar and the archive column come out of the same room, so Name and the small columns give way.
        let usage = if self.shell.panes[pane].usage_col.is_visible() { crate::ui::row::USAGE_WIDTH } else { 0 };
        let archive = if self.shell.panes[pane].archive_col.is_visible() { self.shell.panes[pane].archive_col.fixed_width() } else { 0 };
        side - PANE_FRAME - SCROLLBAR - GLYPH_COLUMN - usage - archive
    }

    // Info sits after the five fitted columns. Show it, at the width of the word, only inside an archive.
    pub(in crate::ui::app) fn paint_archive_column(&self, pane: usize) {
        let on = self.state.tab(PaneId::from_index(pane)).packed.is_some();
        let col = &self.shell.panes[pane].archive_col;
        if on {
            let width = (self.text_px(pane, "Archive").max(self.text_px(pane, "Info")) + HEADER_EXTRA).max(crate::ui::row::ARCHIVE_WIDTH);
            if col.fixed_width() != width {
                SIZING.store(true, Ordering::Relaxed);
                col.set_fixed_width(width);
                SIZING.store(false, Ordering::Relaxed);
            }
        }
        if col.is_visible() != on {
            col.set_visible(on);
            self.shell.panes[pane].list.queue_resize();
        }
    }

    pub(in crate::ui::app) fn refit_columns(&mut self) {
        if !self.cfg.auto_columns {
            return;
        }
        for pane in 0..2 {
            if let Some(plan) = self.wanted_widths[pane] {
                let widths = plan.fit(self.pane_width(pane));
                self.apply_widths(pane, widths);
            }
        }
    }

    // A width of 0 hides the column: with auto sizing it is dropped for want of room, and its fixed width is kept
    // for when the room is back.
    pub(in crate::ui::app) fn apply_widths(&mut self, pane: usize, widths: [i32; 5]) {
        SIZING.store(true, Ordering::Relaxed);
        let cols = self.shell.panes[pane].list.columns();
        let mut data = 0;
        for i in 0..cols.n_items() {
            let Some(col) = cols.item(i).and_then(|obj| obj.downcast::<gtk::ColumnViewColumn>().ok()) else { continue };
            if !is_data_column(&col) {
                continue;
            }
            let Some(width) = widths.get(data) else { break };
            data += 1;
            let shown = *width > 0;
            if col.is_visible() != shown {
                col.set_visible(shown);
            }
            if shown && col.fixed_width() != *width {
                col.set_fixed_width(*width);
            }
        }
        SIZING.store(false, Ordering::Relaxed);
    }

    // The fixed widths of the data columns. With auto sizing Name's is only the least it gets, so what it shows
    // is what the pane has left once the visible columns have theirs.
    pub(in crate::ui::app) fn pane_widths(&self, pane: usize) -> Vec<i32> {
        let cols = self.shell.panes[pane].list.columns();
        let mut out = Vec::new();
        let mut taken = 0;
        for i in 0..cols.n_items() {
            if let Some(col) = cols.item(i).and_then(|obj| obj.downcast::<gtk::ColumnViewColumn>().ok()) {
                if !is_data_column(&col) {
                    continue;
                }
                if !out.is_empty() && col.is_visible() {
                    taken += col.fixed_width();
                }
                out.push(col.fixed_width());
            }
        }
        if self.cfg.auto_columns && out.len() == 5 {
            out[0] = out[0].max(self.pane_width(pane) - taken);
        }
        out
    }

    // Which of the data columns of a pane are shown. Auto sizing hides the small ones when the pane is narrow.
    pub(in crate::ui::app) fn shown_columns(&self, pane: usize) -> Vec<bool> {
        let cols = self.shell.panes[pane].list.columns();
        (0..cols.n_items())
            .filter_map(|i| cols.item(i).and_then(|obj| obj.downcast::<gtk::ColumnViewColumn>().ok()))
            .filter(|col| is_data_column(col))
            .map(|col| col.is_visible())
            .collect()
    }

    fn fixed_data_widths(&self, pane: usize) -> Vec<i32> {
        let cols = self.shell.panes[pane].list.columns();
        let mut out = Vec::new();
        for i in 0..cols.n_items() {
            if let Some(col) = cols.item(i).and_then(|obj| obj.downcast::<gtk::ColumnViewColumn>().ok()) {
                if is_data_column(&col) {
                    out.push(col.fixed_width());
                }
            }
        }
        out
    }

    pub(in crate::ui::app) fn on_column_sized(&mut self, pane: usize) {
        if self.cfg.auto_columns {
            let Some(plan) = self.wanted_widths[pane] else { return };
            let fit = plan.fit(self.pane_width(pane));
            let now = self.fixed_data_widths(pane);
            // GTK writes the current width when a resize starts. That click was turning auto size off.
            let untouched = now.len() == 5 && now.iter().zip(fit).skip(1).all(|(have, want)| want == 0 || *have == want);
            if untouched {
                if now[0] != fit[0] {
                    self.apply_widths(pane, fit);
                }
                return;
            }
        }
        let widths = self.pane_widths(pane);
        if widths == self.cfg.column_widths {
            return;
        }
        let turned_off = self.cfg.auto_columns;
        self.cfg.auto_columns = false;
        self.cfg.column_widths = widths.clone();
        self.save_settings();
        if widths.len() == 5 {
            let fixed = [widths[0], widths[1], widths[2], widths[3], widths[4]];
            if turned_off {
                self.set_name_expand(0, false);
                self.set_name_expand(1, false);
                self.apply_widths(pane, fixed);
            }
            self.apply_widths(1 - pane, fixed);
        }
        if turned_off {
            self.status = "Column widths kept".into();
        }
        self.paint_settings_switch();
    }

    pub(in crate::ui::app) fn toggle_settings(&mut self, sender: &ComponentSender<Self>) {
        if self.settings.is_some() {
            self.close_settings();
            return;
        }
        self.open_settings(sender);
    }

    pub(in crate::ui::app) fn open_settings(&mut self, sender: &ComponentSender<Self>) {
        let tx = sender.input_sender().clone();
        let win = gtk::Window::new();
        win.set_title(Some("Settings"));
        win.add_css_class("settings-win");
        win.set_modal(true);
        win.set_transient_for(Some(&self.shell.window));
        win.set_default_width(540);
        let column = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let look = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let (editor_row, editor, editor_ids, editor_guard) = editor_picker(&self.cfg.editor, tx.clone());
        column.append(&editor_row);
        let active_theme = theme::active_name(&self.cfg.theme, &config::active_theme_path());
        let (theme_row, theme, theme_ids, theme_guard) = theme_picker(&active_theme, tx.clone());
        look.append(&theme_row);
        look.append(&note("The theme is the base look. Colors and style below are your own changes on top of it. They stay when you switch theme."));
        let (icon_row, icon_pack, icon_pack_ids, icon_pack_guard) = icon_picker(&self.cfg.icon_pack, tx.clone());
        let (columns_row, columns) = settings_row("Auto column size", self.cfg.auto_columns);
        let tx_columns = tx.clone();
        let flash = columns_row.clone();
        let click = gtk::GestureClick::new();
        click.connect_released(move |_, _, _, _| {
            crate::ui::shell::blink_widget(flash.upcast_ref());
            tx_columns.emit(Msg::ToggleAutoColumns);
        });
        columns_row.add_controller(click);
        let (hidden_row, hidden) = settings_row(
            &format!("Show hidden files    {}", rust_commander::commands::format_keys("Ctrl+H")),
            self.state.show_hidden,
        );
        let tx_hidden = tx.clone();
        let flash = hidden_row.clone();
        let click = gtk::GestureClick::new();
        click.connect_released(move |_, _, _, _| {
            crate::ui::shell::blink_widget(flash.upcast_ref());
            tx_hidden.emit(Msg::ToggleHidden);
        });
        hidden_row.add_controller(click);
        let (hints_row, hints) = settings_row("Mode buttons", self.cfg.mode_buttons);
        let tx_hints = tx.clone();
        let flash = hints_row.clone();
        let click = gtk::GestureClick::new();
        click.connect_released(move |_, _, _, _| {
            crate::ui::shell::blink_widget(flash.upcast_ref());
            tx_hints.emit(Msg::ToggleModeButtons);
        });
        hints_row.add_controller(click);
        let (commands_bar_row, commands) = settings_row("Command bar", self.cfg.command_bar);
        let tx_commands = tx.clone();
        let flash = commands_bar_row.clone();
        let click = gtk::GestureClick::new();
        click.connect_released(move |_, _, _, _| {
            crate::ui::shell::blink_widget(flash.upcast_ref());
            tx_commands.emit(Msg::ToggleCommandBar);
        });
        commands_bar_row.add_controller(click);
        let (icons_row, icons) = settings_row("File icons", self.cfg.file_icons);
        let tx_icons = tx.clone();
        let flash = icons_row.clone();
        let click = gtk::GestureClick::new();
        click.connect_released(move |_, _, _, _| {
            crate::ui::shell::blink_widget(flash.upcast_ref());
            tx_icons.emit(Msg::ToggleFileIcons);
        });
        icons_row.add_controller(click);
        let (syntax_row, syntax) = settings_row(
            &format!("Syntax highlight    {}", rust_commander::commands::format_keys("Ctrl+Y")),
            self.cfg.syntax_highlight,
        );
        let tx_syntax = tx.clone();
        let flash = syntax_row.clone();
        let click = gtk::GestureClick::new();
        click.connect_released(move |_, _, _, _| {
            crate::ui::shell::blink_widget(flash.upcast_ref());
            tx_syntax.emit(Msg::ToggleSyntax);
        });
        syntax_row.add_controller(click);
        let (flash_row, flash_switch) = settings_row("Confirmation flash", self.cfg.flash_feedback);
        let tx_flash = tx.clone();
        let flash_widget = flash_row.clone();
        let click = gtk::GestureClick::new();
        click.connect_released(move |_, _, _, _| {
            crate::ui::shell::blink_widget(flash_widget.upcast_ref());
            tx_flash.emit(Msg::ToggleFlashFeedback);
        });
        flash_row.add_controller(click);
        column.append(&columns_row);
        column.append(&hidden_row);
        column.append(&hints_row);
        column.append(&commands_bar_row);
        column.append(&icons_row);
        column.append(&syntax_row);
        column.append(&flash_row);
        let palette = self.theme_palette();
        look.append(&section("Colors"));
        look.append(&note("A color you have not touched follows the theme. Reset puts a color back on the theme."));
        let overrides = note(&overrides_text(&self.cfg));
        overrides.add_css_class("settings-on");
        look.append(&overrides);
        let (background_row, background_color) =
            color_picker("Background color", &palette.background, &self.cfg.background_color, Msg::BackgroundColor, tx.clone());
        let image_row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        image_row.add_css_class("settings-row");
        let pick = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        pick.set_hexpand(true);
        let image_name = gtk::Label::new(Some("Background image"));
        image_name.set_xalign(0.0);
        image_name.set_hexpand(true);
        let image = gtk::Label::new(Some(&image_caption(&self.cfg.background)));
        image.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        image.set_max_width_chars(18);
        pick.append(&image_name);
        pick.append(&image);
        let tx_image = tx.clone();
        let flash = pick.clone();
        let click = gtk::GestureClick::new();
        click.connect_released(move |_, _, _, _| {
            crate::ui::shell::blink_widget(flash.upcast_ref());
            tx_image.emit(Msg::PickBackground);
        });
        pick.add_controller(click);
        let clear = gtk::Button::with_label("Remove");
        clear.set_sensitive(!self.cfg.background.trim().is_empty());
        let tx_clear = tx.clone();
        crate::ui::shell::on_click(&clear, move || tx_clear.emit(Msg::ClearBackground));
        image_row.append(&pick);
        image_row.append(&clear);
        let (stretch_row, stretch) = settings_row("Stretch background", self.cfg.background_stretch);
        let tx_stretch = tx.clone();
        let flash = stretch_row.clone();
        let click = gtk::GestureClick::new();
        click.connect_released(move |_, _, _, _| {
            crate::ui::shell::blink_widget(flash.upcast_ref());
            tx_stretch.emit(Msg::ToggleBackgroundStretch);
        });
        stretch_row.add_controller(click);
        let strength_row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        strength_row.add_css_class("settings-row");
        let strength_label = if self.background_path().is_empty() { "Opacity" } else { "Image strength" };
        let strength_name = gtk::Label::new(Some(strength_label));
        strength_name.set_xalign(0.0);
        let strength = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 100.0, 1.0);
        strength.set_value(f64::from(self.cfg.background_alpha));
        strength.set_digits(0);
        strength.set_hexpand(true);
        strength.set_draw_value(true);
        strength.set_value_pos(gtk::PositionType::Right);
        let tx_strength = tx.clone();
        strength.connect_value_changed(move |scale| tx_strength.emit(Msg::BackgroundAlpha(scale.value().round() as u8)));
        strength_row.append(&strength_name);
        strength_row.append(&strength);
        let (cursor_row, cursor_color) =
            color_picker("Cursor color", &palette.cursor, &self.cfg.cursor_color, Msg::CursorColor, tx.clone());
        let (cursor_frame_row, cursor_frame) = settings_row("Frame cursor", self.cfg.cursor_frame);
        let tx_cursor_frame = tx.clone();
        let flash = cursor_frame_row.clone();
        let click = gtk::GestureClick::new();
        click.connect_released(move |_, _, _, _| {
            crate::ui::shell::blink_widget(flash.upcast_ref());
            tx_cursor_frame.emit(Msg::ToggleCursorFrame);
        });
        cursor_frame_row.add_controller(click);
        let (mark_row, mark_color) = color_picker("Mark color (Space)", &palette.mark, &self.cfg.mark_color, Msg::MarkColor, tx.clone());
        let (archive_row, archive_color) = color_picker("Archive color", &palette.yellow, &self.cfg.archive_color, Msg::ArchiveColor, tx.clone());
        let blink_theme = theme::blink_color(&palette);
        let (blink_row, blink_color) = color_picker("Blink color", &blink_theme, &self.cfg.blink_color, Msg::BlinkColor, tx.clone());
        let blink_speed_row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        blink_speed_row.add_css_class("settings-row");
        let blink_speed_name = gtk::Label::new(Some("Blink speed"));
        blink_speed_name.set_xalign(0.0);
        blink_speed_name.set_tooltip_text(Some("50 is the original speed. Higher is faster."));
        let blink_speed = gtk::Scale::with_range(gtk::Orientation::Horizontal, 10.0, 100.0, 1.0);
        blink_speed.set_value(f64::from(self.cfg.blink_speed.clamp(10, 100)));
        blink_speed.set_digits(0);
        blink_speed.set_hexpand(true);
        blink_speed.set_draw_value(true);
        blink_speed.set_value_pos(gtk::PositionType::Right);
        blink_speed.set_tooltip_text(Some("50 is the original speed. Higher is faster."));
        let tx_blink_speed = tx.clone();
        blink_speed.connect_value_changed(move |scale| tx_blink_speed.emit(Msg::BlinkSpeed(scale.value().round() as u8)));
        blink_speed_row.append(&blink_speed_name);
        blink_speed_row.append(&blink_speed);
        let blink_count_row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        blink_count_row.add_css_class("settings-row");
        let blink_count_name = gtk::Label::new(Some("Blinks"));
        blink_count_name.set_xalign(0.0);
        blink_count_name.set_tooltip_text(Some("3 is the original."));
        let blink_count = gtk::Scale::with_range(gtk::Orientation::Horizontal, 1.0, 8.0, 1.0);
        blink_count.set_value(f64::from(self.cfg.blink_count.clamp(1, 8)));
        blink_count.set_digits(0);
        blink_count.set_hexpand(true);
        blink_count.set_draw_value(true);
        blink_count.set_value_pos(gtk::PositionType::Right);
        blink_count.set_tooltip_text(Some("3 is the original."));
        let tx_blink_count = tx.clone();
        blink_count.connect_value_changed(move |scale| tx_blink_count.emit(Msg::BlinkCount(scale.value().round() as u8)));
        blink_count_row.append(&blink_count_name);
        blink_count_row.append(&blink_count);
        let (cursor_text_row, cursor_text_color) =
            color_picker("Cursor text color", &palette.cursor_text, &self.cfg.cursor_text_color, Msg::CursorTextColor, tx.clone());
        let cursor_alpha_row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        cursor_alpha_row.add_css_class("settings-row");
        let cursor_alpha_name = gtk::Label::new(Some("Cursor opacity"));
        cursor_alpha_name.set_xalign(0.0);
        let cursor_alpha = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 100.0, 1.0);
        cursor_alpha.set_value(f64::from(self.cfg.cursor_alpha));
        cursor_alpha.set_digits(0);
        cursor_alpha.set_hexpand(true);
        cursor_alpha.set_draw_value(true);
        cursor_alpha.set_value_pos(gtk::PositionType::Right);
        let tx_cursor_alpha = tx.clone();
        cursor_alpha.connect_value_changed(move |scale| tx_cursor_alpha.emit(Msg::CursorAlpha(scale.value().round() as u8)));
        cursor_alpha_row.append(&cursor_alpha_name);
        cursor_alpha_row.append(&cursor_alpha);
        look.append(&background_row);
        look.append(&cursor_row);
        look.append(&cursor_frame_row);
        look.append(&cursor_text_row);
        look.append(&mark_row);
        look.append(&archive_row);
        look.append(&blink_row);
        look.append(&blink_speed_row);
        look.append(&blink_count_row);
        look.append(&section("Style"));
        look.append(&icon_row);
        look.append(&image_row);
        look.append(&stretch_row);
        look.append(&strength_row);
        look.append(&cursor_alpha_row);
        column.append(&pack_format_row(&self.cfg.pack_format, tx.clone()));
        column.append(&tool_row("7-Zip", rust_commander::pack::SEVEN_ZIP_HINT, &self.cfg.seven_zip, "/usr/bin/7z", tx.clone(), true));
        column.append(&tool_row("RAR", rust_commander::pack::RAR_HINT, &self.cfg.rar, "/usr/bin/rar", tx.clone(), false));
        column.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        column.append(&commands_row(tx.clone()));
        let about = about_page();
        let (music, music_ui) = super::music::music_page(&self.cfg, &tx);
        let tabs = gtk::Notebook::new();
        for (title, page) in [("General", &column), ("Theme and colors", &look), ("Music", &music), ("About", &about)] {
            let label = gtk::Label::new(Some(title));
            let flash = label.clone();
            let click = gtk::GestureClick::new();
            click.connect_released(move |_, _, _, _| crate::ui::shell::blink_tab(flash.upcast_ref()));
            label.add_controller(click);
            tabs.append_page(&scrolled(page), Some(&label));
        }
        // A click on the open tab does not switch page, so the tab blinks on click as well.
        tabs.connect_switch_page(|tabs, page, _| {
            if let Some(tab) = tabs.tab_label(page) {
                crate::ui::shell::blink_tab(&tab);
            }
        });
        win.set_child(Some(&tabs));
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let keys_win = win.clone();
        keys.connect_key_pressed(move |_, key, _, mods| {
            let on_control = focused_control(&keys_win);
            match key {
                Key::F1 => tx.emit(Msg::ShowCommands),
                Key::F12 if crate::ui::shell::claim_f12(key, mods) => return gtk::glib::Propagation::Stop,
                Key::Escape | Key::F12 => tx.emit(Msg::CloseSettings),
                Key::Return | Key::KP_Enter | Key::space | Key::KP_Space if !on_control => tx.emit(Msg::ToggleAutoColumns),
                Key::h | Key::H if !on_control => tx.emit(Msg::ToggleHidden),
                Key::y | Key::Y if !on_control => tx.emit(Msg::ToggleSyntax),
                _ if on_control => return gtk::glib::Propagation::Proceed,
                _ => {}
            }
            gtk::glib::Propagation::Stop
        });
        keys.connect_key_released(|_, key, _, _| crate::ui::shell::release_f12(key));
        win.add_controller(keys);
        win.present();
        win.grab_focus();
        self.settings = Some(SettingsUi {
            window: win,
            columns,
            hidden,
            hints,
            commands,
            icons,
            syntax,
            flash: flash_switch,
            overrides,
            background_color,
            cursor_color,
            cursor_text_color,
            cursor_frame,
            mark_color,
            archive_color,
            blink_color,
            image,
            clear,
            stretch,
            strength_name,
            strength,
            editor,
            editor_ids,
            editor_guard,
            theme,
            theme_ids,
            theme_guard,
            icon_pack,
            icon_pack_ids,
            icon_pack_guard,
            music: music_ui,
        });
    }

    pub(in crate::ui::app) fn set_pack_format(&mut self, name: String) {
        let name = match rust_commander::pack::format_from_name(&name) {
            rust_commander::pack::Format::SevenZ => "7z",
            rust_commander::pack::Format::Rar => "rar",
            rust_commander::pack::Format::Zip => "zip",
        };
        if self.cfg.pack_format == name {
            return;
        }
        self.cfg.pack_format = name.into();
        self.save_settings();
    }

    pub(in crate::ui::app) fn set_editor(&mut self, id: String) {
        if id == rust_commander::external::EDITOR_BROWSE {
            return;
        }
        if self.cfg.editor != id {
            self.cfg.editor = id;
            self.save_settings();
        }
        self.paint_editor();
    }

    pub(in crate::ui::app) fn paint_editor(&self) {
        let Some(ui) = &self.settings else { return };
        fill_editor(&ui.editor, &ui.editor_ids, &ui.editor_guard, &self.cfg.editor);
    }

    // Written next to the config so an external `omarchy/theme-set` and this picker agree on the last choice.
    pub(in crate::ui::app) fn set_theme(&mut self, name: String, sender: &ComponentSender<Self>) {
        let before = theme::active_name(&self.cfg.theme, &config::active_theme_path());
        if self.cfg.theme != name {
            self.cfg.theme = name.clone();
            self.save_settings();
        }
        let path = config::active_theme_path();
        if let Err(err) = std::fs::write(&path, format!("{name}\n")) {
            let msg = format!("Couldn’t update the active theme in {}: {err}", path.display());
            rust_commander::log::error(&msg);
            self.tx.emit(Msg::Status(msg));
        }
        self.restyle();
        self.paint_theme();
        self.paint_colors();
        self.note_preview_target();
        if before != name {
            self.warn_kept_colors(&name, sender);
        }
    }

    // Custom colors are not touched by a theme switch. Say so, and offer to drop them.
    fn warn_kept_colors(&self, name: &str, sender: &ComponentSender<Self>) {
        let kept = self.cfg.color_overrides();
        let Some(parent) = self.settings.as_ref().map(|ui| ui.window.clone()).filter(|_| !kept.is_empty()) else { return };
        let dialog = gtk::AlertDialog::builder()
            .modal(true)
            .message(format!("Theme changed to {}", theme::label(name)))
            .detail(format!("Your own colors still apply on top of it: {}.", kept.join(", ")))
            .buttons(["Keep my colors", "Use the theme's colors"])
            .default_button(0)
            .cancel_button(0)
            .build();
        let tx = sender.input_sender().clone();
        dialog.choose(Some(&parent), None::<&gtk::gio::Cancellable>, move |choice| {
            if matches!(choice, Ok(1)) {
                tx.emit(Msg::BackgroundColor(String::new()));
                tx.emit(Msg::CursorColor(String::new()));
                tx.emit(Msg::CursorTextColor(String::new()));
                tx.emit(Msg::MarkColor(String::new()));
                tx.emit(Msg::ArchiveColor(String::new()));
                tx.emit(Msg::BlinkColor(String::new()));
            }
        });
    }

    pub(in crate::ui::app) fn theme_palette(&self) -> Palette {
        theme::load_named(&theme::active_name(&self.cfg.theme, &config::active_theme_path()))
    }

    // Shows the override when there is one, else the theme's color, and which colors are overridden.
    pub(in crate::ui::app) fn paint_colors(&self) {
        let Some(ui) = &self.settings else { return };
        let palette = self.theme_palette();
        for ((button, reset), theme_color, custom) in [
            (&ui.background_color, &palette.background, &self.cfg.background_color),
            (&ui.cursor_color, &palette.cursor, &self.cfg.cursor_color),
            (&ui.cursor_text_color, &palette.cursor_text, &self.cfg.cursor_text_color),
            (&ui.mark_color, &palette.mark, &self.cfg.mark_color),
            (&ui.archive_color, &palette.yellow, &self.cfg.archive_color),
        ] {
            paint_color(button, reset, theme_color, custom);
        }
        let blink_theme = theme::blink_color(&palette);
        paint_color(&ui.blink_color.0, &ui.blink_color.1, &blink_theme, &self.cfg.blink_color);
        ui.overrides.set_text(&overrides_text(&self.cfg));
    }

    pub(in crate::ui::app) fn paint_theme(&self) {
        let Some(ui) = &self.settings else { return };
        let active = theme::active_name(&self.cfg.theme, &config::active_theme_path());
        fill_theme(&ui.theme, &ui.theme_ids, &ui.theme_guard, &active);
    }

    pub(in crate::ui::app) fn set_icon_pack(&mut self, id: String) {
        if self.cfg.icon_pack != id {
            self.cfg.icon_pack = id;
            self.save_settings();
        }
        crate::ui::shell::repaint_drives(&self.shell.drives, &self.cfg.icon_pack);
        self.touch_both();
        self.paint_icon_pack();
    }

    pub(in crate::ui::app) fn paint_icon_pack(&self) {
        let Some(ui) = &self.settings else { return };
        fill_icon_pack(&ui.icon_pack, &ui.icon_pack_ids, &ui.icon_pack_guard, &self.cfg.icon_pack);
    }

    pub(in crate::ui::app) fn pick_editor(&mut self, sender: &ComponentSender<Self>) {
        let Some(parent) = self.settings.as_ref().map(|ui| ui.window.clone()) else { return };
        let dialog = gtk::FileDialog::new();
        dialog.set_title("Editor program");
        dialog.set_modal(true);
        dialog.set_accept_label(Some("Choose"));
        let bin = PathBuf::from("/usr/bin");
        if bin.is_dir() {
            dialog.set_initial_folder(Some(&gtk::gio::File::for_path(&bin)));
        }
        let tx = sender.input_sender().clone();
        dialog.open(Some(&parent), None::<&gtk::gio::Cancellable>, move |result| match result {
            Ok(file) => {
                if let Some(path) = file.path() {
                    tx.emit(Msg::SetEditor(rust_commander::external::editor_id_for_path(&path)));
                }
            }
            Err(_) => tx.emit(Msg::EditorPickCancelled),
        });
    }

    pub(in crate::ui::app) fn close_settings(&mut self) {
        if let Some(ui) = self.settings.take() {
            ui.window.close();
        }
    }

    pub(in crate::ui::app) fn toggle_auto_columns(&mut self) {
        if self.cfg.auto_columns {
            // Manual widths start from what the list shows now.
            self.cfg.column_widths = self.pane_widths(self.state.active.index());
            self.cfg.auto_columns = false;
        } else {
            self.cfg.auto_columns = true;
            self.cfg.column_widths.clear();
        }
        self.relayout_columns();
        self.save_settings();
        self.paint_settings_switch();
    }

    pub(in crate::ui::app) fn toggle_hidden(&mut self) {
        self.state.show_hidden = !self.state.show_hidden;
        self.cfg.show_hidden = self.state.show_hidden;
        self.save_settings();
        self.touch_both();
        self.paint_settings_switch();
    }

    pub(in crate::ui::app) fn toggle_file_icons(&mut self) {
        self.cfg.file_icons = !self.cfg.file_icons;
        self.save_settings();
        self.touch_both();
        self.paint_settings_switch();
    }

    pub(in crate::ui::app) fn toggle_syntax(&mut self) {
        self.cfg.syntax_highlight = !self.cfg.syntax_highlight;
        self.syntax_on.set(self.cfg.syntax_highlight);
        self.save_settings();
        self.status = if self.cfg.syntax_highlight { "Syntax on".into() } else { "Syntax off".into() };
        self.paint_settings_switch();
        if let Some(edit) = &self.quick_edit {
            let preview = self.shell.panes[edit.pane].preview.clone();
            let name = self.edit_name.borrow().clone();
            super::view::paint_syntax(&preview, &name, self.cfg.syntax_highlight);
        }
        self.paint_preview();
        self.paint_lister_syntax();
    }

    pub(in crate::ui::app) fn toggle_command_bar(&mut self) {
        self.cfg.command_bar = !self.cfg.command_bar;
        self.save_settings();
        self.shell.mode_bar.set_visible(self.cfg.command_bar);
        self.paint_settings_switch();
    }

    pub(in crate::ui::app) fn toggle_mode_buttons(&mut self) {
        self.cfg.mode_buttons = !self.cfg.mode_buttons;
        self.save_settings();
        if let Some(ui) = &self.image {
            ui.bar.set_visible(self.cfg.mode_buttons);
        }
        if let Some(ui) = &self.lister {
            ui.modes.bar.set_visible(self.cfg.mode_buttons);
        }
        self.paint_settings_switch();
    }

    pub(in crate::ui::app) fn toggle_flash_feedback(&mut self) {
        self.cfg.flash_feedback = !self.cfg.flash_feedback;
        crate::ui::shell::set_flash_enabled(self.cfg.flash_feedback);
        self.save_settings();
        self.paint_settings_switch();
    }

    pub(in crate::ui::app) fn toggle_background_stretch(&mut self) {
        self.cfg.background_stretch = !self.cfg.background_stretch;
        self.save_settings();
        self.restyle();
        self.paint_settings_switch();
    }

    pub(in crate::ui::app) fn relayout_columns(&mut self) {
        for pane in 0..2 {
            let id = PaneId::from_index(pane);
            let entries: Vec<Entry> = self
                .state
                .visible(id)
                .into_iter()
                .map(|i| self.state.tab(id).entries[i].clone())
                .collect();
            self.layout_columns(pane, &entries);
        }
    }

    pub(in crate::ui::app) fn paint_settings_switch(&self) {
        let Some(ui) = &self.settings else { return };
        paint_switch(&ui.columns, self.cfg.auto_columns);
        paint_switch(&ui.hidden, self.state.show_hidden);
        paint_switch(&ui.hints, self.cfg.mode_buttons);
        paint_switch(&ui.commands, self.cfg.command_bar);
        paint_switch(&ui.icons, self.cfg.file_icons);
        paint_switch(&ui.syntax, self.cfg.syntax_highlight);
        paint_switch(&ui.flash, self.cfg.flash_feedback);
        paint_switch(&ui.stretch, self.cfg.background_stretch);
        paint_switch(&ui.cursor_frame, self.cfg.cursor_frame);
        ui.image.set_text(&image_caption(&self.cfg.background));
        ui.clear.set_sensitive(!self.cfg.background.trim().is_empty());
        let label = if self.background_path().is_empty() { "Opacity" } else { "Image strength" };
        ui.strength_name.set_text(label);
    }

    pub(in crate::ui::app) fn background_path(&self) -> String {
        let path = self.cfg.background.trim();
        if Path::new(path).is_file() { path.to_string() } else { String::new() }
    }

    pub(in crate::ui::app) fn restyle(&self) {
        let name = theme::active_name(&self.cfg.theme, &config::active_theme_path());
        self.apply_css(&theme::load_named(&name));
    }

    pub(in crate::ui::app) fn pick_background(&mut self, sender: &ComponentSender<Self>) {
        let Some(parent) = self.settings.as_ref().map(|ui| ui.window.clone()) else { return };
        let dialog = gtk::FileDialog::new();
        dialog.set_title("Background image");
        dialog.set_modal(true);
        dialog.set_accept_label(Some("Open"));
        let filter = gtk::FileFilter::new();
        filter.set_name(Some("Images"));
        filter.add_mime_type("image/png");
        filter.add_mime_type("image/jpeg");
        filter.add_mime_type("image/webp");
        filter.add_mime_type("image/gif");
        dialog.set_default_filter(Some(&filter));
        let path = PathBuf::from(&self.cfg.background);
        if path.is_file() {
            dialog.set_initial_file(Some(&gtk::gio::File::for_path(&path)));
        } else {
            let pictures = home_dir().join("Pictures");
            if pictures.is_dir() {
                dialog.set_initial_folder(Some(&gtk::gio::File::for_path(&pictures)));
            }
        }
        let tx = sender.input_sender().clone();
        dialog.open(Some(&parent), None::<&gtk::gio::Cancellable>, move |result| {
            if let Ok(file) = result {
                if let Some(path) = file.path() {
                    tx.emit(Msg::BackgroundImage(path));
                }
            }
        });
    }

    pub(in crate::ui::app) fn clear_background(&mut self) {
        if self.cfg.background.is_empty() {
            return;
        }
        self.cfg.background.clear();
        // Image strength does not map to opacity. Land on a solid color.
        self.cfg.background_alpha = 100;
        if let Some(ui) = &self.settings {
            ui.strength.set_value(100.0);
        }
        self.save_settings();
        self.restyle();
        self.paint_settings_switch();
    }

    pub(in crate::ui::app) fn set_background_image(&mut self, path: PathBuf) {
        self.cfg.background = path.display().to_string();
        if self.cfg.background_alpha == 0 {
            self.cfg.background_alpha = 70;
            if let Some(ui) = &self.settings {
                ui.strength.set_value(70.0);
            }
        }
        self.save_settings();
        self.restyle();
        self.paint_settings_switch();
    }

    pub(in crate::ui::app) fn set_background_color(&mut self, color: String) {
        if same_color(&self.cfg.background_color, &self.theme_palette().background, &color) {
            return;
        }
        self.cfg.background_color = color;
        self.colors_changed();
    }

    pub(in crate::ui::app) fn set_cursor_color(&mut self, color: String) {
        if same_color(&self.cfg.cursor_color, &self.theme_palette().cursor, &color) {
            return;
        }
        self.cfg.cursor_color = color;
        self.colors_changed();
    }

    pub(in crate::ui::app) fn set_cursor_text_color(&mut self, color: String) {
        if same_color(&self.cfg.cursor_text_color, &self.theme_palette().cursor_text, &color) {
            return;
        }
        self.cfg.cursor_text_color = color;
        self.colors_changed();
    }

    pub(in crate::ui::app) fn set_mark_color(&mut self, color: String) {
        if same_color(&self.cfg.mark_color, &self.theme_palette().mark, &color) {
            return;
        }
        self.cfg.mark_color = color;
        self.colors_changed();
    }

    pub(in crate::ui::app) fn set_archive_color(&mut self, color: String) {
        if same_color(&self.cfg.archive_color, &self.theme_palette().yellow, &color) {
            return;
        }
        self.cfg.archive_color = color;
        self.colors_changed();
    }

    pub(in crate::ui::app) fn set_blink_color(&mut self, color: String) {
        let theme = theme::blink_color(&self.theme_palette());
        if same_color(&self.cfg.blink_color, &theme, &color) {
            return;
        }
        self.cfg.blink_color = color;
        self.colors_changed();
    }

    pub(in crate::ui::app) fn set_blink_speed(&mut self, speed: u8) {
        let speed = speed.clamp(10, 100);
        if self.cfg.blink_speed == speed {
            return;
        }
        self.cfg.blink_speed = speed;
        self.save_settings();
        crate::ui::shell::set_blink_speed(speed);
    }

    pub(in crate::ui::app) fn set_blink_count(&mut self, count: u8) {
        let count = count.clamp(1, 8);
        if self.cfg.blink_count == count {
            return;
        }
        self.cfg.blink_count = count;
        self.save_settings();
        crate::ui::shell::set_blink_count(count);
    }

    fn colors_changed(&self) {
        self.save_settings();
        self.restyle();
        self.paint_colors();
    }

    pub(in crate::ui::app) fn toggle_cursor_frame(&mut self) {
        self.cfg.cursor_frame = !self.cfg.cursor_frame;
        self.save_settings();
        self.restyle();
        self.paint_settings_switch();
    }

    pub(in crate::ui::app) fn set_cursor_alpha(&mut self, alpha: u8) {
        let alpha = alpha.min(100);
        if self.cfg.cursor_alpha == alpha {
            return;
        }
        self.cfg.cursor_alpha = alpha;
        self.save_settings();
        self.restyle();
    }

    pub(in crate::ui::app) fn set_background_alpha(&mut self, alpha: u8) {
        let alpha = alpha.min(100);
        if self.cfg.background_alpha == alpha {
            return;
        }
        self.cfg.background_alpha = alpha;
        self.save_settings();
        self.restyle();
    }
}

pub(in crate::ui::app) fn image_caption(path: &str) -> String {
    let path = path.trim();
    if path.is_empty() {
        return "none".into();
    }
    Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string())
}

pub(in crate::ui::app) fn hex_rgb(rgba: &gtk::gdk::RGBA) -> String {
    format!(
        "#{:02x}{:02x}{:02x}",
        (rgba.red() * 255.0).round() as u8,
        (rgba.green() * 255.0).round() as u8,
        (rgba.blue() * 255.0).round() as u8,
    )
}

// A pick equal to what the row already shows is the repaint echo, not a new override.
fn same_color(custom: &str, theme_color: &str, picked: &str) -> bool {
    picked.eq_ignore_ascii_case(custom) || (custom.is_empty() && picked.eq_ignore_ascii_case(theme_color))
}

fn overrides_text(cfg: &config::Config) -> String {
    let own = cfg.color_overrides();
    if own.is_empty() { "No custom colors. Everything follows the theme.".into() } else { format!("Your own colors on top of the theme: {}.", own.join(", ")) }
}

pub(in crate::ui::app) fn note(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.set_wrap(true);
    label.set_xalign(0.0);
    label.set_max_width_chars(60);
    label.set_margin_start(12);
    label.set_margin_end(12);
    label.set_margin_top(4);
    label
}

fn about_page() -> gtk::Box {
    let page = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let bytes = gtk::glib::Bytes::from_static(crate::ui::shell::LOGO_PNG);
    if let Ok(texture) = gtk::gdk::Texture::from_bytes(&bytes) {
        let logo = gtk::Picture::for_paintable(&texture);
        logo.set_can_shrink(true);
        logo.set_content_fit(gtk::ContentFit::Contain);
        logo.set_halign(gtk::Align::Center);
        logo.set_height_request(300);
        logo.set_margin_top(8);
        page.append(&logo);
    }
    let title = gtk::Label::new(Some("Rust Commander"));
    title.add_css_class("about-title");
    title.set_halign(gtk::Align::Center);
    title.set_margin_top(4);
    page.append(&title);
    let version = gtk::Label::new(Some(rust_commander::version()));
    version.add_css_class("about-version");
    version.set_halign(gtk::Align::Center);
    version.set_margin_bottom(8);
    page.append(&version);
    page.append(&note(
        "Dual-pane file manager for Linux. The panel with focus is the source. It copies and moves files, views and edits text, shows images, and packs and unpacks archives.",
    ));
    page.append(&section("License"));
    page.append(&note("MIT License. Copyright (c) 2026 Marcus Wallén."));
    page.append(&note("Free to use, copy, modify and share. The program is provided as is, without warranty."));
    page.set_margin_bottom(24);
    page
}

pub(in crate::ui::app) fn section(title: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(title));
    label.add_css_class("dialog-title");
    label.set_xalign(0.0);
    label.set_margin_start(12);
    label.set_margin_top(16);
    label
}

fn scrolled(page: &gtk::Box) -> gtk::ScrolledWindow {
    let scroll = gtk::ScrolledWindow::new();
    scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroll.set_propagate_natural_height(true);
    scroll.set_max_content_height(640);
    scroll.set_child(Some(page));
    scroll
}

// A color row with a Reset that hands the color back to the theme.
fn color_picker(
    title: &str,
    theme_color: &str,
    custom: &str,
    msg: fn(String) -> Msg,
    tx: relm4::Sender<Msg>,
) -> (gtk::Box, (gtk::ColorDialogButton, gtk::Button)) {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    row.add_css_class("settings-row");
    let name = gtk::Label::new(Some(title));
    name.set_xalign(0.0);
    name.set_hexpand(true);
    let button = gtk::ColorDialogButton::new(Some(gtk::ColorDialog::new()));
    let reset = gtk::Button::with_label("Reset");
    paint_color(&button, &reset, theme_color, custom);
    let tx_pick = tx.clone();
    button.connect_rgba_notify(move |btn| {
        crate::ui::shell::blink_widget(btn.upcast_ref());
        tx_pick.emit(msg(hex_rgb(&btn.rgba())));
    });
    crate::ui::shell::on_click(&reset, move || tx.emit(msg(String::new())));
    row.append(&name);
    row.append(&button);
    row.append(&reset);
    (row, (button, reset))
}

fn paint_color(button: &gtk::ColorDialogButton, reset: &gtk::Button, theme_color: &str, custom: &str) {
    let shown = if custom.is_empty() { theme_color } else { custom };
    if let Ok(rgba) = gtk::gdk::RGBA::parse(shown) {
        button.set_rgba(&rgba);
    }
    reset.set_sensitive(!custom.is_empty());
}

pub(in crate::ui::app) fn editor_picker(configured: &str, tx: relm4::Sender<Msg>) -> (gtk::Box, gtk::DropDown, Rc<RefCell<Vec<String>>>, Rc<Cell<bool>>) {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    row.add_css_class("settings-row");
    let name = gtk::Label::new(Some("Editor    F4"));
    name.set_xalign(0.0);
    let choices = rust_commander::external::editor_choices(configured);
    let labels: Vec<&str> = choices.iter().map(|choice| choice.label.as_str()).collect();
    let drop = gtk::DropDown::from_strings(&labels);
    drop.add_css_class("editor-pick");
    drop.set_hexpand(true);
    let ids = Rc::new(RefCell::new(choices.iter().map(|choice| choice.id.clone()).collect::<Vec<_>>()));
    let guard = Rc::new(Cell::new(false));
    let selected = choices.iter().position(|choice| choice.id == configured).unwrap_or(0) as u32;
    drop.set_selected(selected);
    let ids_notify = ids.clone();
    let guard_notify = guard.clone();
    drop.connect_selected_notify(move |drop| {
        if guard_notify.get() {
            return;
        }
        let id = ids_notify.borrow().get(drop.selected() as usize).cloned().unwrap_or_default();
        if id == rust_commander::external::EDITOR_BROWSE {
            tx.emit(Msg::PickEditor);
            return;
        }
        tx.emit(Msg::SetEditor(id));
    });
    row.append(&name);
    row.append(&drop);
    (row, drop, ids, guard)
}

pub(in crate::ui::app) fn fill_editor(drop: &gtk::DropDown, ids: &Rc<RefCell<Vec<String>>>, guard: &Rc<Cell<bool>>, configured: &str) {
    let choices = rust_commander::external::editor_choices(configured);
    let labels: Vec<&str> = choices.iter().map(|choice| choice.label.as_str()).collect();
    let selected = choices.iter().position(|choice| choice.id == configured).unwrap_or(0) as u32;
    guard.set(true);
    drop.set_model(Some(&gtk::StringList::new(&labels)));
    drop.set_selected(selected);
    *ids.borrow_mut() = choices.into_iter().map(|choice| choice.id).collect();
    guard.set(false);
}

pub(in crate::ui::app) fn theme_picker(active: &str, tx: relm4::Sender<Msg>) -> (gtk::Box, gtk::DropDown, Rc<RefCell<Vec<String>>>, Rc<Cell<bool>>) {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    row.add_css_class("settings-row");
    let name = gtk::Label::new(Some("Theme"));
    name.set_xalign(0.0);
    let names = theme::available_themes();
    let shown: Vec<String> = names.iter().map(|n| theme::label(n)).collect();
    let labels: Vec<&str> = shown.iter().map(String::as_str).collect();
    let drop = gtk::DropDown::from_strings(&labels);
    drop.add_css_class("editor-pick");
    drop.set_hexpand(true);
    let ids = Rc::new(RefCell::new(names.clone()));
    let guard = Rc::new(Cell::new(false));
    let selected = names.iter().position(|n| n == active).unwrap_or(0) as u32;
    drop.set_selected(selected);
    let ids_notify = ids.clone();
    let guard_notify = guard.clone();
    drop.connect_selected_notify(move |drop| {
        if guard_notify.get() {
            return;
        }
        let Some(name) = ids_notify.borrow().get(drop.selected() as usize).cloned() else { return };
        tx.emit(Msg::SetTheme(name));
    });
    row.append(&name);
    row.append(&drop);
    (row, drop, ids, guard)
}

pub(in crate::ui::app) fn icon_picker(active: &str, tx: relm4::Sender<Msg>) -> (gtk::Box, gtk::DropDown, Rc<RefCell<Vec<String>>>, Rc<Cell<bool>>) {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    row.add_css_class("settings-row");
    let name = gtk::Label::new(Some("Icons"));
    name.set_xalign(0.0);
    let choices = crate::ui::iconpack::choices();
    let labels: Vec<&str> = choices.iter().map(|(_, label)| label.as_str()).collect();
    let drop = gtk::DropDown::from_strings(&labels);
    drop.add_css_class("editor-pick");
    drop.set_hexpand(true);
    let ids = Rc::new(RefCell::new(choices.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>()));
    let guard = Rc::new(Cell::new(false));
    let selected = choices.iter().position(|(id, _)| id == active).unwrap_or(0) as u32;
    drop.set_selected(selected);
    let ids_notify = ids.clone();
    let guard_notify = guard.clone();
    drop.connect_selected_notify(move |drop| {
        if guard_notify.get() {
            return;
        }
        let Some(id) = ids_notify.borrow().get(drop.selected() as usize).cloned() else { return };
        tx.emit(Msg::SetIconPack(id));
    });
    row.append(&name);
    row.append(&drop);
    (row, drop, ids, guard)
}

pub(in crate::ui::app) fn fill_icon_pack(drop: &gtk::DropDown, ids: &Rc<RefCell<Vec<String>>>, guard: &Rc<Cell<bool>>, active: &str) {
    let choices = crate::ui::iconpack::choices();
    let labels: Vec<&str> = choices.iter().map(|(_, label)| label.as_str()).collect();
    let selected = choices.iter().position(|(id, _)| id == active).unwrap_or(0) as u32;
    guard.set(true);
    drop.set_model(Some(&gtk::StringList::new(&labels)));
    drop.set_selected(selected);
    *ids.borrow_mut() = choices.into_iter().map(|(id, _)| id).collect();
    guard.set(false);
}

pub(in crate::ui::app) fn fill_theme(drop: &gtk::DropDown, ids: &Rc<RefCell<Vec<String>>>, guard: &Rc<Cell<bool>>, active: &str) {
    let names = theme::available_themes();
    let shown: Vec<String> = names.iter().map(|n| theme::label(n)).collect();
    let labels: Vec<&str> = shown.iter().map(String::as_str).collect();
    let selected = names.iter().position(|n| n == active).unwrap_or(0) as u32;
    guard.set(true);
    drop.set_model(Some(&gtk::StringList::new(&labels)));
    drop.set_selected(selected);
    *ids.borrow_mut() = names;
    guard.set(false);
}

pub(in crate::ui::app) fn focused_control(win: &gtk::Window) -> bool {
    let Some(mut widget) = relm4::gtk::prelude::GtkWindowExt::focus(win) else { return false };
    // Focus on the tab strip itself: arrows switch tab. Only checked here, since every control is inside the notebook.
    if widget.is::<gtk::Notebook>() {
        return true;
    }
    loop {
        if widget.downcast_ref::<gtk::Scale>().is_some()
            || widget.downcast_ref::<gtk::ColorDialogButton>().is_some()
            || widget.downcast_ref::<gtk::DropDown>().is_some()
            || widget.downcast_ref::<gtk::Entry>().is_some()
            || widget.downcast_ref::<gtk::Button>().is_some()
        {
            return true;
        }
        match widget.parent() {
            Some(parent) => widget = parent,
            None => return false,
        }
    }
}

pub(in crate::ui::app) fn commands_row(tx: relm4::Sender<Msg>) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    row.add_css_class("settings-row");
    let name = gtk::Label::new(Some("Keyboard"));
    name.set_xalign(0.0);
    name.set_hexpand(true);
    let open = gtk::Button::with_label("Commands");
    open.add_css_class("fkey");
    open.add_css_class("dialog-button");
    crate::ui::shell::on_click(&open, move || tx.emit(Msg::ShowCommands));
    row.append(&name);
    row.append(&open);
    row
}

pub(in crate::ui::app) fn show_commands(parent: &gtk::Window, cue: rust_commander::commands::Cue, tx: relm4::Sender<Msg>) -> gtk::Window {
    let win = gtk::Window::new();
    win.set_title(Some("Commands"));
    win.set_modal(true);
    win.set_transient_for(Some(parent));
    win.set_default_width(560);
    win.set_default_height(640);
    let search = gtk::Entry::new();
    search.set_placeholder_text(Some("Search commands"));
    let list = gtk::Box::new(gtk::Orientation::Vertical, 2);
    let scroll = gtk::ScrolledWindow::new();
    scroll.set_child(Some(&list));
    scroll.set_vexpand(true);
    let column = gtk::Box::new(gtk::Orientation::Vertical, 8);
    column.set_margin_all(12);
    column.append(&search);
    column.append(&scroll);
    win.set_child(Some(&column));
    let list_fill = list.clone();
    let win_fill = win.clone();
    let fill = Rc::new(move |query: String| {
        while let Some(child) = list_fill.first_child() {
            list_fill.remove(&child);
        }
        for group in rust_commander::commands::Group::ALL {
            let rows: Vec<_> = rust_commander::commands::catalog()
                .iter()
                .filter(|item| item.group == group && rust_commander::commands::matches(&query, item))
                .collect();
            if rows.is_empty() {
                continue;
            }
            let head = gtk::Label::new(Some(group.name()));
            head.set_xalign(0.0);
            head.add_css_class("cmd-head");
            list_fill.append(&head);
            for item in rows {
                list_fill.append(&command_button(item, cue, tx.clone(), win_fill.clone()));
            }
        }
    });
    fill(String::new());
    let fill_changed = Rc::clone(&fill);
    search.connect_changed(move |entry| fill_changed(entry.text().to_string()));
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let close = win.clone();
    keys.connect_key_pressed(move |_, key, _, mods| {
        let plain = !mods.contains(gtk::gdk::ModifierType::CONTROL_MASK)
            && !mods.contains(gtk::gdk::ModifierType::ALT_MASK)
            && !mods.contains(gtk::gdk::ModifierType::SHIFT_MASK);
        if plain && matches!(key, Key::Escape | Key::F1) {
            close.close();
            return gtk::glib::Propagation::Stop;
        }
        gtk::glib::Propagation::Proceed
    });
    win.add_controller(keys);
    win.present();
    search.grab_focus();
    win
}

fn command_button(
    item: &rust_commander::commands::Item,
    cue: rust_commander::commands::Cue,
    tx: relm4::Sender<Msg>,
    win: gtk::Window,
) -> gtk::Button {
    let button = gtk::Button::new();
    button.add_css_class("command");
    button.set_hexpand(true);
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 16);
    let label = gtk::Label::new(Some(item.label));
    label.set_xalign(0.0);
    label.set_hexpand(true);
    let key = gtk::Label::new(Some(&rust_commander::commands::format_keys(item.keys)));
    key.add_css_class("cmd-key");
    key.set_xalign(1.0);
    key.set_width_chars(16);
    row.append(&label);
    row.append(&key);
    button.set_child(Some(&row));
    let act = item.act;
    let on = rust_commander::commands::applies(act, &cue);
    if on {
        button.add_css_class("command-on");
        crate::ui::shell::on_click(&button, move || {
            win.close();
            if act != rust_commander::commands::Act::Commands {
                tx.emit(Msg::Run(act));
            }
        });
    } else {
        button.add_css_class("command-idle");
    }
    button
}

pub(in crate::ui::app) fn pack_format_row(current: &str, tx: relm4::Sender<Msg>) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    row.add_css_class("settings-row");
    let name = gtk::Label::new(Some("Preferred archive"));
    name.set_xalign(0.0);
    name.set_hexpand(true);
    name.set_tooltip_text(Some("The pack dialog starts on this format."));
    let drop = gtk::DropDown::from_strings(&["ZIP", "7z", "RAR"]);
    let selected = match rust_commander::pack::format_from_name(current) {
        rust_commander::pack::Format::Zip => 0,
        rust_commander::pack::Format::SevenZ => 1,
        rust_commander::pack::Format::Rar => 2,
    };
    drop.set_selected(selected);
    drop.connect_selected_notify(move |drop| {
        let name = ["zip", "7z", "rar"].get(drop.selected() as usize).copied().unwrap_or("zip");
        tx.emit(Msg::SetPackFormat(name.into()));
    });
    row.append(&name);
    row.append(&drop);
    row
}

pub(in crate::ui::app) fn tool_row(title: &str, hint: &str, value: &str, placeholder: &str, tx: relm4::Sender<Msg>, seven: bool) -> gtk::Box {
    let column = gtk::Box::new(gtk::Orientation::Vertical, 4);
    column.add_css_class("settings-row");
    let name = gtk::Label::new(Some(title));
    name.set_xalign(0.0);
    let entry = gtk::Entry::new();
    entry.set_text(value);
    entry.set_placeholder_text(Some(placeholder));
    entry.connect_changed(move |entry| {
        let path = entry.text().to_string();
        if seven {
            tx.emit(Msg::SetSevenZip(path));
        } else {
            tx.emit(Msg::SetRar(path));
        }
    });
    let help = gtk::Label::new(Some(hint));
    help.set_wrap(true);
    help.set_xalign(0.0);
    help.set_max_width_chars(72);
    column.append(&name);
    column.append(&entry);
    column.append(&help);
    column
}

pub(in crate::ui::app) fn settings_row(title: &str, on: bool) -> (gtk::Box, gtk::Label) {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    let name = gtk::Label::new(Some(title));
    name.set_xalign(0.0);
    name.set_hexpand(true);
    let value = gtk::Label::new(Some(if on { "on" } else { "off" }));
    if on {
        value.add_css_class("settings-on");
    }
    row.append(&name);
    row.append(&value);
    row.add_css_class("settings-row");
    (row, value)
}

pub(in crate::ui::app) fn paint_switch(label: &gtk::Label, on: bool) {
    label.set_text(if on { "on" } else { "off" });
    if on {
        label.add_css_class("settings-on");
    } else {
        label.remove_css_class("settings-on");
    }
}
