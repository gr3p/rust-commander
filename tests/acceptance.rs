use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use rust_commander::config::{self, Bookmark, Config};
use rust_commander::entry::{Entry, DIR, HIDDEN};
use rust_commander::external;
use rust_commander::imageview;
use rust_commander::lister::{self, Charset, PreviewBody, ViewMode};
use rust_commander::listing::{self, SortKey};
use rust_commander::mount;
use rust_commander::ops::{self, Choice, Kind};
use rust_commander::search::{self, Event, Options};
use rust_commander::sfv;
use rust_commander::sizes;
use rust_commander::state::{AppState, PaneId};
use rust_commander::sum;
use rust_commander::theme;
use rust_commander::usage;

fn main() {
    if let Some(name) = case_arg() {
        let fixture = PathBuf::from(std::env::var("FIXTURE").expect("FIXTURE"));
        if let Err(err) = rust_commander::sandbox::restrict(&fixture) {
            eprintln!("landlock failed: {err}");
            std::process::exit(2);
        }
        if let Err(err) = dispatch(&name, &fixture) {
            eprintln!("{name}: {err}");
            std::process::exit(1);
        }
        return;
    }

    if std::env::var_os("RUST_COMMANDER_REQUIRE_SANDBOX").is_some() {
        if let Ok(real) = std::env::var("RUST_COMMANDER_REAL_HOME") {
            if !real.is_empty() && Path::new(&real).exists() {
                eprintln!("refusing to run: {real} is visible");
                std::process::exit(1);
            }
        }
    }

    let mut failed = 0;
    for (name, test) in MEMORY {
        if let Err(err) = test() {
            eprintln!("FAIL {name}: {err}");
            failed += 1;
        } else {
            println!("ok {name}");
        }
    }
    for name in FS {
        if !spawn(name) {
            failed += 1;
        }
    }
    if failed > 0 {
        eprintln!("{failed} failed");
        std::process::exit(1);
    }
    println!("acceptance ok");
}

fn case_arg() -> Option<String> {
    let mut args = std::env::args().skip(1);
    match (args.next().as_deref(), args.next()) {
        (Some("--case"), Some(name)) => Some(name),
        _ => None,
    }
}

fn spawn(name: &str) -> bool {
    let dir = std::env::temp_dir().join(format!("rust-commander-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    if fs::create_dir_all(&dir).is_err() {
        eprintln!("FAIL {name}: fixture");
        return false;
    }
    let ok = Command::new(std::env::current_exe().unwrap())
        .arg("--case")
        .arg(name)
        .env("FIXTURE", &dir)
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    let _ = fs::remove_dir_all(&dir);
    if ok {
        println!("ok {name}");
    } else {
        eprintln!("FAIL {name}");
    }
    ok
}

const MEMORY: &[(&str, fn() -> Result<(), String>)] = &[
    ("visible_keeps_raw_order", visible_keeps_raw_order),
    ("hidden_files_follow_toggle", hidden_files_follow_toggle),
    ("sort_keys_order_entries", sort_keys_order_entries),
    ("pane_sort_is_independent", pane_sort_is_independent),
    ("columns_ext_date_attr", columns_ext_date_attr),
    ("file_icons_by_kind", file_icons_by_kind),
    ("icon_packs_cover_roles", icon_packs_cover_roles),
    ("column_widths_follow_text", column_widths_follow_text),
    ("columns_fit_pane", columns_fit_pane),
    ("filter_keeps_substring", filter_keeps_substring),
    ("insert_mark_is_used", insert_mark_is_used),
    ("space_marks_without_moving_cursor", space_marks_without_moving_cursor),
    ("colors_toml_overrides_palette", colors_toml_overrides_palette),
    ("colors_toml_resolves_legacy_names", colors_toml_resolves_legacy_names),
    ("light_theme_is_detected", light_theme_is_detected),
    ("shell_style_reads_tokens", shell_style_reads_tokens),
    ("omarchy_style_changes_rows", omarchy_style_changes_rows),
    ("disk_info_reads_mount_and_space", disk_info_reads_mount_and_space),
    ("list_background_color_and_image", list_background_color_and_image),
    ("cursor_text_follows_theme_until_overridden", cursor_text_follows_theme_until_overridden),
    ("enter_opens_directory", enter_opens_directory),
    ("up_goes_to_parent", up_goes_to_parent),
    ("refresh_bumps_token", refresh_bumps_token),
    ("empty_mark_uses_cursor", empty_mark_uses_cursor),
    ("history_back", history_back),
    ("navigate_waits_for_listing", navigate_waits_for_listing),
    ("failed_listing_keeps_folder", failed_listing_keeps_folder),
    ("new_tab_has_own_listing", new_tab_has_own_listing),
    ("theme_fallback_without_file", theme_fallback_without_file),
    ("places_include_home_and_root", places_include_home_and_root),
    ("mounts_lists_disks", mounts_lists_disks),
    ("external_argv", external_argv),
    ("ctrl_arrow_shows_active_dir_on_other_pane", ctrl_arrow_shows_active_dir_on_other_pane),
    ("terminal_argv_without_starting", terminal_argv_without_starting),
    ("quick_view_ignores_stale_generation", quick_view_ignores_stale_generation),
    ("image_list_skips_other_files", image_list_skips_other_files),
    ("image_step_stops_at_end", image_step_stops_at_end),
    ("image_decode_png_and_scales", image_decode_png_and_scales),
    ("heic_container_says_no_decoder", heic_container_says_no_decoder),
    ("psd_container_says_no_decoder", psd_container_says_no_decoder),
    ("lister_ansi_and_ascii", lister_ansi_and_ascii),
    ("lister_pretty_json", lister_pretty_json),
    ("hotlist_accel_submenu", hotlist_accel_submenu),
    ("mount_point_only_under_mnt", mount_point_only_under_mnt),
    ("mount_names_refuse_tricks", mount_names_refuse_tricks),
    ("point_name_is_always_valid", point_name_is_always_valid),
    ("usage_sort_orders_folders_by_size", usage_sort_orders_folders_by_size),
    ("disk_usage_command_has_its_own_key", disk_usage_command_has_its_own_key),
];

const FS: &[&str] = &[
    "landlock_blocks_outside_write",
    "list_dir_reads_names",
    "search_nested_names",
    "search_cancelled",
    "search_stops_at_limit",
    "f5_copies_tree_to_other_pane",
    "shift_f5_copies_with_new_name",
    "f6_moves_file",
    "shift_f6_renames",
    "f7_makes_directory",
    "shift_f4_creates_file",
    "f8_calls_trash",
    "shift_f8_deletes",
    "conflict_overwrite_rest",
    "cancel_removes_partial",
    "pause_closes_files_and_keeps_one_writer",
    "symlink_copied_as_link",
    "copy_into_itself_aborts",
    "lister_text_hex_binary_window",
    "lister_large_file_reads_window_only",
    "bookmark_roundtrip_config",
    "copy_onto_itself_keeps_source",
    "rename_refuses_existing",
    "file_never_replaces_folder",
    "bad_config_value_keeps_bookmarks",
    "copy_keeps_mode_and_time",
    "non_utf8_name_is_kept",
    "cancelled_folder_copy_stays_private",
    "unreadable_entry_keeps_listing",
    "delete_symlink_keeps_target",
    "delete_tree_keeps_outside_and_siblings",
    "new_names_are_checked",
    "folder_bytes_skips_symlinks",
    "checksum_detects_change_and_missing",
    "checksum_refuses_paths_outside_folder",
    "sfv_roundtrip_and_symlink_outside",
    "atomic_write_keeps_mode_and_link",
    "usage_counts_inside_the_sandbox",
    "usage_rows_match_listing_names",
];

fn dispatch(name: &str, dir: &Path) -> Result<(), String> {
    match name {
        "landlock_blocks_outside_write" => landlock_blocks_outside_write(dir),
        "list_dir_reads_names" => list_dir_reads_names(dir),
        "search_nested_names" => search_nested_names(dir),
        "search_cancelled" => search_cancelled(dir),
        "search_stops_at_limit" => search_stops_at_limit(dir),
        "f5_copies_tree_to_other_pane" => f5_copies_tree_to_other_pane(dir),
        "shift_f5_copies_with_new_name" => shift_f5_copies_with_new_name(dir),
        "f6_moves_file" => f6_moves_file(dir),
        "shift_f6_renames" => shift_f6_renames(dir),
        "f7_makes_directory" => f7_makes_directory(dir),
        "shift_f4_creates_file" => shift_f4_creates_file(dir),
        "f8_calls_trash" => f8_calls_trash(dir),
        "shift_f8_deletes" => shift_f8_deletes(dir),
        "conflict_overwrite_rest" => conflict_overwrite_rest(dir),
        "cancel_removes_partial" => cancel_removes_partial(dir),
        "pause_closes_files_and_keeps_one_writer" => pause_closes_files_and_keeps_one_writer(dir),
        "symlink_copied_as_link" => symlink_copied_as_link(dir),
        "copy_into_itself_aborts" => copy_into_itself_aborts(dir),
        "lister_text_hex_binary_window" => lister_text_hex_binary_window(dir),
        "lister_large_file_reads_window_only" => lister_large_file_reads_window_only(dir),
        "bookmark_roundtrip_config" => bookmark_roundtrip_config(dir),
        "copy_onto_itself_keeps_source" => copy_onto_itself_keeps_source(dir),
        "rename_refuses_existing" => rename_refuses_existing(dir),
        "file_never_replaces_folder" => file_never_replaces_folder(dir),
        "bad_config_value_keeps_bookmarks" => bad_config_value_keeps_bookmarks(dir),
        "copy_keeps_mode_and_time" => copy_keeps_mode_and_time(dir),
        "non_utf8_name_is_kept" => non_utf8_name_is_kept(dir),
        "cancelled_folder_copy_stays_private" => cancelled_folder_copy_stays_private(dir),
        "unreadable_entry_keeps_listing" => unreadable_entry_keeps_listing(dir),
        "delete_symlink_keeps_target" => delete_symlink_keeps_target(dir),
        "delete_tree_keeps_outside_and_siblings" => delete_tree_keeps_outside_and_siblings(dir),
        "new_names_are_checked" => new_names_are_checked(dir),
        "folder_bytes_skips_symlinks" => folder_bytes_skips_symlinks(dir),
        "checksum_detects_change_and_missing" => checksum_detects_change_and_missing(dir),
        "checksum_refuses_paths_outside_folder" => checksum_refuses_paths_outside_folder(dir),
        "sfv_roundtrip_and_symlink_outside" => sfv_roundtrip_and_symlink_outside(dir),
        "atomic_write_keeps_mode_and_link" => atomic_write_keeps_mode_and_link(dir),
        "usage_counts_inside_the_sandbox" => usage_counts_inside_the_sandbox(dir),
        "usage_rows_match_listing_names" => usage_rows_match_listing_names(dir),
        other => Err(format!("unknown case {other}")),
    }
}

fn visible_keeps_raw_order() -> Result<(), String> {
    let entries = vec![file("b", 2), file("a", 1)];
    let before: Vec<_> = entries.iter().map(|e| e.name.clone()).collect();
    let _ = listing::visible_indices(&entries, SortKey::Name, true, true, "");
    let after: Vec<_> = entries.iter().map(|e| e.name.clone()).collect();
    eq(before, after, "raw order changed")
}

fn hidden_files_follow_toggle() -> Result<(), String> {
    let mut secret = file(".secret", 1);
    secret.flags |= HIDDEN;
    let entries = vec![file("a", 1), secret];
    let shown = listing::visible_indices(&entries, SortKey::Name, true, false, "");
    if shown.len() != 1 {
        return Err(format!("hidden visible: {}", shown.len()));
    }
    let all = listing::visible_indices(&entries, SortKey::Name, true, true, "");
    eq(all.len(), 2, "dotfile hidden while shown")
}

fn sort_keys_order_entries() -> Result<(), String> {
    let entries = vec![
        Entry { name: "b.txt".into(), raw: None, size: 2, mtime: 20, mode: 0, flags: 0 },
        Entry { name: "a.md".into(), raw: None, size: 9, mtime: 10, mode: 0, flags: 0 },
    ];
    let name = listing::visible_indices(&entries, SortKey::Name, true, true, "");
    eq(entries[name[0]].name.as_ref(), "a.md", "name")?;
    let ext = listing::visible_indices(&entries, SortKey::Ext, true, true, "");
    eq(entries[ext[0]].name.as_ref(), "a.md", "ext")?;
    let time = listing::visible_indices(&entries, SortKey::Time, true, true, "");
    eq(entries[time[0]].name.as_ref(), "a.md", "time")?;
    let size = listing::visible_indices(&entries, SortKey::Size, true, true, "");
    eq(entries[size[0]].name.as_ref(), "b.txt", "size")
}

fn columns_ext_date_attr() -> Result<(), String> {
    eq(listing::extension("a.md"), "md", "ext")?;
    eq(listing::extension(".."), "", "dot ext")?;
    eq(listing::format_attr(0o100644), "-rw-r--r--".into(), "file attr")?;
    eq(listing::format_attr(0o040755), "drwxr-xr-x".into(), "dir attr")?;
    let entries = vec![
        Entry { name: "a".into(), raw: None, size: 1, mtime: 1, mode: 0o100644, flags: 0 },
        Entry { name: "b".into(), raw: None, size: 1, mtime: 1, mode: 0o100755, flags: 0 },
    ];
    let vis = listing::visible_indices(&entries, SortKey::Attr, true, true, "");
    eq(entries[vis[0]].name.as_ref(), "a", "attr sort")
}

fn file_icons_by_kind() -> Result<(), String> {
    eq(listing::file_icon("docs", true, false), "folder-symbolic", "dir")?;
    eq(listing::file_icon("note.txt", false, false), "text-x-generic-symbolic", "txt")?;
    eq(listing::file_icon("song.mp3", false, false), "audio-x-generic-symbolic", "mp3")?;
    eq(listing::file_icon("song.opus", false, false), "audio-x-generic-symbolic", "opus")?;
    eq(listing::file_icon("clip.mov", false, false), "video-x-generic-symbolic", "mov")?;
    eq(listing::file_icon("shot.jfif", false, false), "image-x-generic-symbolic", "jfif")?;
    eq(imageview::is_image("shot.JFIF"), true, "jfif image")?;
    eq(imageview::is_image("photo.heic"), true, "heic image")?;
    eq(listing::file_icon("photo.heic", false, false), "image-x-generic-symbolic", "heic icon")?;
    eq(imageview::is_image("layer.psd"), true, "psd image")?;
    eq(listing::file_icon("layer.psb", false, false), "image-x-generic-symbolic", "psb icon")?;
    eq(listing::file_icon("doc.pdf", false, false), "application-pdf", "pdf")?;
    eq(listing::is_pdf("doc.PDF"), true, "pdf kind")?;
    eq(listing::file_icon("data.bin", false, false), "text-x-generic-symbolic", "other")
}

fn icon_packs_cover_roles() -> Result<(), String> {
    use rust_commander::icons::{self, AWESOME, SYSTEM};
    eq(icons::file_token(SYSTEM, "docs", true, false), "folder-symbolic".into(), "sys dir")?;
    eq(icons::file_token(SYSTEM, "note.txt", false, false), "text-x-generic-symbolic".into(), "sys txt")?;
    eq(icons::file_token(AWESOME, "docs", true, false), "\u{f07b}".into(), "aw dir")?;
    eq(icons::file_token(AWESOME, "song.mp3", false, false), "\u{f1c7}".into(), "aw audio")?;
    eq(icons::file_token(AWESOME, "shot.png", false, false), "\u{f1c5}".into(), "aw image")?;
    eq(icons::file_token(AWESOME, "clip.avi", false, false), "\u{f1c8}".into(), "aw video")?;
    let palette = rust_commander::theme::builtin();
    let svg = icons::art_svg(icons::Art::Video, &palette);
    if !svg.contains(&palette.foreground) || !svg.contains(&palette.accent) {
        return Err("video svg colors".into());
    }
    let art = imageview::render_svg(&icons::art_svg(icons::Art::Audio, &palette), 128)?;
    if art.width != 128 || art.pixels.len() != 128 * 128 * 4 || !art.pixels.chunks(4).any(|px| px[3] > 0) {
        return Err("audio svg render".into());
    }
    let pdf = imageview::render_svg(&icons::art_svg(icons::Art::Pdf, &palette), 128)?;
    if pdf.pixels.len() != 128 * 128 * 4 || !pdf.pixels.chunks(4).any(|px| px[3] > 0) {
        return Err("pdf svg render".into());
    }
    eq(icons::art_for("a.pdf"), Some(icons::Art::Pdf), "pdf art")?;
    eq(icons::art_for("a.zip"), None, "archives list their contents instead")?;
    eq(icons::file_token(AWESOME, "a.rs", false, false), "\u{f1c9}".into(), "aw code")?;
    eq(icons::file_token(AWESOME, "a.pdf", false, false), "\u{f1c1}".into(), "aw pdf")?;
    eq(icons::file_token(AWESOME, "..", true, false), String::new(), "up")?;
    eq(icons::drive_token(AWESOME, false, false, false), "\u{f0a0}".into(), "aw disk")?;
    eq(icons::drive_token(AWESOME, true, false, false), "\u{f287}".into(), "aw usb")?;
    eq(icons::drive_token(AWESOME, false, true, false), "\u{f233}".into(), "aw net")?;
    eq(icons::drive_token(SYSTEM, false, false, false), "drive-harddisk-symbolic".into(), "sys disk")?;
    eq(icons::file_token("Yaru", "pic.png", false, false), "@Yaru/image-x-generic".into(), "theme file")?;
    eq(icons::drive_token("Adwaita", false, false, false), "@Adwaita/drive-harddisk".into(), "theme disk")?;
    eq(icons::drive_token(AWESOME, true, false, true), "\u{f192}".into(), "aw disc")?;
    eq(icons::drive_token(SYSTEM, true, false, true), "media-optical-symbolic".into(), "sys disc")
}

fn columns_fit_pane() -> Result<(), String> {
    let ideal = [300, 57, 59, 126, 91];
    // Room to spare: the small columns keep their width and Name takes the rest.
    eq(listing::fit_columns(ideal, 170, 1000), [667, 57, 59, 126, 91], "wide")?;
    // Names would get less than their floor, so Attr goes first, then Ext, Date and Size.
    eq(listing::fit_columns(ideal, 170, 450), [208, 57, 59, 126, 0], "no attr")?;
    eq(listing::fit_columns(ideal, 170, 360), [175, 0, 59, 126, 0], "no ext")?;
    eq(listing::fit_columns(ideal, 170, 250), [191, 0, 59, 0, 0], "no date")?;
    // Name alone does not fit: it keeps its floor and the list scrolls.
    eq(listing::fit_columns(ideal, 170, 150), [170, 0, 0, 0, 0], "name only")?;
    eq(listing::fit_columns(ideal, 170, 0), ideal, "unknown width")
}

fn column_widths_follow_text() -> Result<(), String> {
    let file = |name: &str, size: u64, flags: u8| Entry { name: name.into(), raw: None, size, mtime: 1_700_000_000, mode: 0o100644, flags };
    let entries = [
        file("a.md", 12, 0),
        file("readme.markdown", 3_000_000_000, 0),
        file("movie.torrent", 12, 0),
        file("a-longer-folder-name", 0, DIR),
        file("link", 12, rust_commander::entry::LINK),
        file("..", 0, DIR),
    ];
    let texts = listing::column_texts(&entries);
    if texts.name.last().map(String::as_str) != Some("a-longer-folder-name/") || !texts.name.contains(&"link@".to_string()) {
        return Err(format!("name {:?}", texts.name));
    }
    if texts.name.iter().any(|name| name.starts_with("..")) {
        return Err(format!("dotdot counted: {:?}", texts.name));
    }
    // Extensions are cut to what the Ext column makes room for.
    eq(texts.ext.clone(), vec!["mark".to_string(), "md".to_string(), "torr".to_string()], "ext")?;
    if !texts.size.contains(&"<DIR>".to_string()) || !texts.size.contains(&"2.8 G".to_string()) {
        return Err(format!("size {:?}", texts.size));
    }
    eq(texts.date.len(), 1, "one date stands for all")?;
    eq(texts.attr.clone(), vec!["-rw-r--r--".to_string()], "attr")?;
    // Nothing to measure in an empty folder, or when the dates are unknown.
    let bare = Entry { name: "x".into(), raw: None, size: 0, mtime: 0, mode: 0, flags: 0 };
    let texts = listing::column_texts(&[bare]);
    if !texts.date.is_empty() || !texts.attr.is_empty() || !texts.ext.is_empty() {
        return Err(format!("bare {texts:?}"));
    }
    Ok(())
}

fn pane_sort_is_independent() -> Result<(), String> {
    let mut state = AppState::new(pb("/left"), pb("/right"));
    let entries = vec![file("b.txt", 1), file("a.txt", 2)];
    state.tab_mut(PaneId::Left).entries = entries.clone();
    state.tab_mut(PaneId::Right).entries = entries;
    state.pane_mut(PaneId::Left).sort = SortKey::Name;
    state.pane_mut(PaneId::Right).sort = SortKey::Size;
    let left: Vec<_> = state
        .visible(PaneId::Left)
        .into_iter()
        .map(|i| state.tab(PaneId::Left).entries[i].name.to_string())
        .collect();
    let right: Vec<_> = state
        .visible(PaneId::Right)
        .into_iter()
        .map(|i| state.tab(PaneId::Right).entries[i].name.to_string())
        .collect();
    eq(left, vec!["a.txt".to_string(), "b.txt".to_string()], "left name")?;
    eq(right, vec!["b.txt".to_string(), "a.txt".to_string()], "right size")
}

fn filter_keeps_substring() -> Result<(), String> {
    let entries = vec![
        file("notes.txt", 1), file("other.bin", 2), file("edit.txt", 3), file("edit.md", 4),
        file("draft.MD", 5), file("old.md.bak", 6), file("möte.md", 7),
    ];
    let vis = listing::visible_indices(&entries, SortKey::Name, true, true, "note");
    if vis.len() != 1 {
        return Err(format!("filter {}", vis.len()));
    }
    eq(entries[vis[0]].name.as_ref(), "notes.txt", "filter")?;
    for query in ["e", "ed", "edi", "edit", "edit.", "edit.t", "edit.tx", "edit.txt"] {
        let matches = listing::visible_indices(&entries, SortKey::Name, true, true, query);
        if !matches.iter().any(|&index| entries[index].name.as_ref() == "edit.txt") {
            return Err(format!("missing edit.txt while filtering {query}"));
        }
        if query == "edit.txt" {
            eq(matches.len(), 1, "full name with extension")?;
        }
    }
    let markdown = listing::visible_indices(&entries, SortKey::Name, true, true, "*.md");
    let names: Vec<_> = markdown.iter().map(|&index| entries[index].name.as_ref()).collect();
    eq(names, vec!["draft.MD", "edit.md", "möte.md"], "markdown extension mask")?;
    let single = listing::visible_indices(&entries, SortKey::Name, true, true, "m?te.md");
    eq(single.len(), 1, "single Unicode character wildcard")?;
    eq(entries[single[0]].name.as_ref(), "möte.md", "single wildcard result")?;
    Ok(())
}

fn insert_mark_is_used() -> Result<(), String> {
    let mut state = AppState::new(pb("/left"), pb("/right"));
    state.tab_mut(PaneId::Left).entries = vec![Entry::dotdot(), file("a.txt", 1), file("b.txt", 1)];
    state.tab_mut(PaneId::Left).cursor = 1;
    state.toggle_mark();
    eq(state.selected_paths(PaneId::Left), vec![pb("/left/a.txt")], "mark")
}

fn space_marks_without_moving_cursor() -> Result<(), String> {
    let mut state = AppState::new(pb("/left"), pb("/right"));
    state.tab_mut(PaneId::Left).entries = vec![Entry::dotdot(), file("a.txt", 1), file("b.txt", 1)];
    state.tab_mut(PaneId::Left).cursor = 1;
    state.toggle_mark_stay();
    if state.tab(PaneId::Left).cursor != 1 {
        return Err("cursor moved".into());
    }
    eq(state.selected_paths(PaneId::Left), vec![pb("/left/a.txt")], "space")
}

fn colors_toml_overrides_palette() -> Result<(), String> {
    let text = "\
mode = \"dark\"
background = \"#111111\"
foreground = \"#eeeeee\"
accent = \"#222222\"
selection = \"#333333\"
muted = \"#444444\"
bright_foreground = \"#555555\"
";
    let palette = theme::from_colors_toml(text).ok_or("parse")?;
    eq(palette.background.as_str(), "#111111", "colors")
}

fn colors_toml_resolves_legacy_names() -> Result<(), String> {
    let text = "\
bg = \"#101010\"
fg = \"#e0e0e0\"
color1 = \"#aa0000\"
color2 = \"#00aa00\"
color4 = \"#0000aa\"
color8 = \"#666\"
selection = \"#222222\"
";
    let palette = theme::from_colors_toml(text).ok_or("parse")?;
    eq(palette.background.as_str(), "#101010", "bg alias")?;
    eq(palette.foreground.as_str(), "#e0e0e0", "fg alias")?;
    eq(palette.red.as_str(), "#aa0000", "red from color1")?;
    eq(palette.green.as_str(), "#00aa00", "green from color2")?;
    eq(palette.accent.as_str(), "#0000aa", "accent from blue")?;
    eq(palette.muted.as_str(), "#666666", "muted from color8, short hex widened")?;
    eq(palette.bright.as_str(), "#e0e0e0", "bright falls back to foreground")
}

fn light_theme_is_detected() -> Result<(), String> {
    let base = "background = \"#ffffff\"\nforeground = \"#000000\"\naccent = \"#333333\"\nselection = \"#cccccc\"\nmuted = \"#888888\"\n";
    let derived = theme::from_colors_toml(base).ok_or("parse")?;
    eq(derived.light, true, "luminance")?;
    let forced = theme::from_colors_toml(&format!("mode = \"dark\"\n{base}")).ok_or("parse")?;
    eq(forced.light, false, "explicit mode")
}

fn shell_style_reads_tokens() -> Result<(), String> {
    let none = theme::ShellStyle::from_text("", 0);
    eq(none, theme::ShellStyle::default(), "defaults without shell.toml")?;
    let text = "\
[hyprland]
active-border = \"rgba(33ccffee) rgba(00ff99ee) 45deg\"

[controls]
selected-fill-alpha = 0.18
hover-cursor-fill-alpha = 0.08 # inline comment

[spacing]
scale = 1.0
scale-with-font = true

[font]
base-size = 16
";
    let style = theme::ShellStyle::from_text(text, 8);
    eq(style.active_border.clone(), Some("#33ccff".to_string()), "gradient first stop")?;
    eq(style.selected_alpha, Some(0.18), "selected alpha")?;
    eq(style.hover_alpha, Some(0.08), "hover alpha")?;
    eq(style.font_px, 17, "font px")?;
    eq(style.space(6), 8, "spacing follows font")?;
    eq(style.radius, 8, "radius")
}

fn omarchy_style_changes_rows() -> Result<(), String> {
    let plain = theme::builtin();
    let style = theme::ShellStyle::from_text("[controls]\nselected-fill-alpha = 0.5\n", 6);
    let styled = plain.clone().styled(&style);
    if styled.row_selected == plain.row_selected {
        return Err("selected row unchanged".into());
    }
    eq(styled.row_hover.as_str(), plain.row_hover.as_str(), "hover untouched without a token")?;
    let sheet = theme::stylesheet(&styled, &style);
    if !sheet.contains(&styled.row_selected) || !sheet.contains("border-radius: 6px") {
        return Err("stylesheet ignores style".into());
    }
    Ok(())
}

fn disk_info_reads_mount_and_space() -> Result<(), String> {
    use rust_commander::places;
    let text = "/dev/sda1 / ext4 rw,relatime 0 0\n/dev/sdb1 /mnt/My\\040Disk exfat rw,nosuid 0 0\n";
    let (mount, device, fstype, options) = places::mount_entry(text, Path::new("/mnt/My Disk/photos")).ok_or("entry")?;
    eq(mount, PathBuf::from("/mnt/My Disk"), "deepest mount wins")?;
    eq(device.as_str(), "/dev/sdb1", "device")?;
    eq(fstype.as_str(), "exfat", "fs type")?;
    eq(options.as_str(), "rw,nosuid", "options")?;
    let root = places::mount_entry(text, Path::new("/home/me")).ok_or("root")?;
    eq(root.0, PathBuf::from("/"), "falls back to root")?;
    let info = places::disk_info(Path::new("/")).map_err(|e| e.to_string())?;
    if info.total == 0 || info.free > info.total || info.avail > info.free {
        return Err(format!("space {} {} {}", info.total, info.free, info.avail));
    }
    if info.used_percent() > 100 || !places::summary(&info).contains("free of") {
        return Err("summary".into());
    }
    Ok(())
}

fn cursor_text_follows_theme_until_overridden() -> Result<(), String> {
    let palette = theme::builtin();
    let themed = theme::cursor_bar(&palette, "", 70, "", false);
    let (idle, active) = themed.split_once("frame.pane-active").ok_or("no active rule")?;
    if !active.contains(&format!("color: {};", palette.cursor_text)) || !active.contains(&palette.cursor) {
        return Err(format!("theme cursor {active}"));
    }
    let own = theme::cursor_bar(&palette, "#112233", 70, "#ffffff", false);
    let (idle_own, active_own) = own.split_once("frame.pane-active").ok_or("no active rule")?;
    if !active_own.contains("color: #ffffff;") || !active_own.contains("#112233") {
        return Err(format!("override {active_own}"));
    }
    // The other pane keeps the theme's text, whatever the override is.
    if idle_own != idle || !idle.contains(&format!("color: {};", palette.foreground)) {
        return Err(format!("idle pane {idle_own}"));
    }
    let bad = theme::cursor_bar(&palette, "", 70, "white", false);
    eq(bad.contains("white"), false, "invalid text color ignored")?;
    let marked = theme::marked_text(&palette, "");
    let own_mark = theme::marked_text(&palette, "#ff8800");
    if !marked.contains(&palette.mark) || !own_mark.contains("#ff8800") || own_mark.contains(&palette.mark) {
        return Err(format!("mark color {marked} {own_mark}"));
    }
    let archives = theme::archive_text(&palette, "");
    let own_archive = theme::archive_text(&palette, "#ccaa00");
    if !archives.contains(&palette.yellow) || !archives.contains(".archive") || !own_archive.contains("#ccaa00") {
        return Err(format!("archive color {archives} {own_archive}"));
    }
    let cfg = config::Config { cursor_color: "#112233".into(), ..config::Config::default() };
    eq(cfg.color_overrides(), vec!["cursor color"], "overrides")?;
    let framed = theme::cursor_bar(&palette, "#112233", 70, "#ffffff", true);
    let active_frame = framed.split_once("frame.pane-active").ok_or("no frame rule")?.1;
    if !active_frame.contains("alpha(#112233, 0.70)") || !active_frame.contains("background-position: top, bottom") {
        return Err(format!("frame cursor {active_frame}"));
    }
    if !active_frame.contains("color: #ffffff;") {
        return Err(format!("frame text {active_frame}"));
    }
    let themed_blink = theme::blink(&palette, "");
    let own_blink = theme::blink(&palette, "#ff00aa");
    if !themed_blink.contains(&theme::blink_color(&palette)) || !themed_blink.contains(".pane-blink") {
        return Err(format!("theme blink {themed_blink}"));
    }
    if !own_blink.contains("#ff00aa") || own_blink.contains(&theme::blink_color(&palette)) {
        return Err(format!("blink override {own_blink}"));
    }
    let bad_blink = theme::blink(&palette, "red");
    eq(bad_blink.contains("red"), false, "invalid blink color ignored")?;
    let blink_cfg = config::Config { blink_color: "#ff00aa".into(), ..config::Config::default() };
    eq(blink_cfg.color_overrides(), vec!["blink color"], "blink override")?;
    let archive_cfg = config::Config { archive_color: "#ccaa00".into(), ..config::Config::default() };
    eq(archive_cfg.color_overrides(), vec!["archive color"], "archive override")
}

fn list_background_color_and_image() -> Result<(), String> {
    let palette = theme::builtin();
    let plain = theme::list_background(&palette, "", "", 100, true);
    if !plain.is_empty() {
        return Err(format!("plain {plain}"));
    }
    let color = theme::list_background(&palette, "#abcdef", "", 100, true);
    if !color.contains("#abcdef") || color.contains("url(") || color.contains("alpha(") {
        return Err(format!("color {color}"));
    }
    let glass = theme::list_background(&palette, "#abcdef", "", 40, true);
    if !glass.contains("alpha(#abcdef, 0.40)") || glass.contains("url(") {
        return Err(format!("glass {glass}"));
    }
    let clear = theme::list_background(&palette, "", "", 0, true);
    if !clear.contains("alpha(") || clear.contains("url(") {
        return Err(format!("clear {clear}"));
    }
    eq(theme::css_file_url("/My Pictures/a.png").as_str(), "file:///My%20Pictures/a.png", "url")?;
    let image = theme::list_background(&palette, "#abcdef", "/My Pictures/a.png", 70, true);
    if !image.contains("paned.panes") || !image.contains("file:///My%20Pictures/a.png") || !image.contains("0.30") || !image.contains("100% 100%") {
        return Err(format!("image {image}"));
    }
    let cover = theme::list_background(&palette, "#abcdef", "/My Pictures/a.png", 100, false);
    if !cover.contains("background-size: cover") || cover.contains("100% 100%") {
        return Err(format!("cover {cover}"));
    }
    Ok(())
}

fn enter_opens_directory() -> Result<(), String> {
    let mut state = AppState::new(pb("/left"), pb("/right"));
    let mut dir = file("sub", 0);
    dir.flags |= DIR;
    state.tab_mut(PaneId::Left).entries = vec![Entry::dotdot(), dir];
    state.tab_mut(PaneId::Left).cursor = 1;
    let (_, path, _) = state.enter().ok_or("enter returned none")?;
    eq(path, pb("/left/sub"), "enter path")
}

fn up_goes_to_parent() -> Result<(), String> {
    let mut state = AppState::new(pb("/left/sub"), pb("/right"));
    let (_, path, _) = state.up().ok_or("up returned none")?;
    eq(path, pb("/left"), "parent")
}

fn refresh_bumps_token() -> Result<(), String> {
    let mut state = AppState::new(pb("/left"), pb("/right"));
    let before = state.tab(PaneId::Left).token;
    let _ = state.refresh(PaneId::Left);
    if state.tab(PaneId::Left).token <= before {
        return Err("token".into());
    }
    Ok(())
}

fn empty_mark_uses_cursor() -> Result<(), String> {
    let mut state = AppState::new(pb("/left"), pb("/right"));
    state.tab_mut(PaneId::Left).entries = vec![Entry::dotdot(), file("a.txt", 1)];
    state.tab_mut(PaneId::Left).cursor = 1;
    let paths = state.selected_paths(PaneId::Left);
    eq(paths, vec![pb("/left/a.txt")], "cursor selection")
}

fn history_back() -> Result<(), String> {
    let mut state = AppState::new(pb("/left"), pb("/right"));
    let token = state.navigate(PaneId::Left, pb("/left/child"), true);
    state.apply_listing(PaneId::Left, 0, token, Vec::new());
    let (path, token) = state.go_back(PaneId::Left).ok_or("no history")?;
    eq(path, pb("/left"), "history")?;
    state.apply_listing(PaneId::Left, 0, token, Vec::new());
    eq(state.tab(PaneId::Left).path.clone(), pb("/left"), "back committed")?;
    eq(state.tab(PaneId::Left).forward.clone(), vec![pb("/left/child")], "forward")
}

fn navigate_waits_for_listing() -> Result<(), String> {
    let mut state = AppState::new(pb("/left"), pb("/right"));
    state.tab_mut(PaneId::Left).entries = vec![Entry::dotdot(), file("a.txt", 1), file("b.txt", 1)];
    state.tab_mut(PaneId::Left).cursor = 2;
    let token = state.navigate(PaneId::Left, pb("/left/sub"), true);
    eq(state.tab(PaneId::Left).path.clone(), pb("/left"), "path while loading")?;
    eq(state.tab(PaneId::Left).cursor, 2, "cursor while loading")?;
    eq(state.tab(PaneId::Left).entries.len(), 3, "rows while loading")?;
    if !state.apply_listing(PaneId::Left, 0, token, vec![Entry::dotdot()]) {
        return Err("listing ignored".into());
    }
    eq(state.tab(PaneId::Left).path.clone(), pb("/left/sub"), "path after listing")?;
    eq(state.tab(PaneId::Left).cursor, 0, "cursor after listing")?;
    eq(state.tab(PaneId::Left).back.clone(), vec![pb("/left")], "history after listing")
}

fn failed_listing_keeps_folder() -> Result<(), String> {
    let mut state = AppState::new(pb("/left"), pb("/right"));
    state.tab_mut(PaneId::Left).entries = vec![Entry::dotdot(), file("a.txt", 1)];
    state.tab_mut(PaneId::Left).cursor = 1;
    let token = state.navigate(PaneId::Left, pb("/net/dead"), true);
    if !state.cancel_load(PaneId::Left, token) {
        return Err("cancel missed".into());
    }
    if state.apply_listing(PaneId::Left, 0, token, Vec::new()) {
        return Err("late listing applied".into());
    }
    eq(state.tab(PaneId::Left).path.clone(), pb("/left"), "path")?;
    eq(state.tab(PaneId::Left).cursor, 1, "cursor")?;
    eq(state.tab(PaneId::Left).back.len(), 0, "history")?;
    let (path, _) = state.refresh(PaneId::Left);
    eq(path, pb("/left"), "refresh after cancel")
}

fn new_tab_has_own_listing() -> Result<(), String> {
    let mut state = AppState::new(pb("/left"), pb("/right"));
    state.tab_mut(PaneId::Left).entries = vec![file("only-old", 1)];
    state.new_tab(PaneId::Left);
    if !state.tab(PaneId::Left).entries.is_empty() {
        return Err("new tab copied listing".into());
    }
    eq(
        state.pane(PaneId::Left).tabs[0].entries[0].name.as_ref(),
        "only-old",
        "old tab",
    )
}

fn theme_fallback_without_file() -> Result<(), String> {
    let palette = theme::palette_from_optional(None);
    eq(palette.background.as_str(), "#1a1b26", "fallback")
}

fn places_include_home_and_root() -> Result<(), String> {
    let home = pb("/home/example");
    let places = rust_commander::places::places(&home, &[]);
    if !places.iter().any(|(_, path)| path == &home) || !places.iter().any(|(_, path)| path == Path::new("/")) {
        return Err("places".into());
    }
    Ok(())
}

fn mounts_lists_disks() -> Result<(), String> {
    let text = "\
/dev/nvme0n1p2 / ext4 rw 0 0
tmpfs /run tmpfs rw 0 0
/dev/sda1 /media/marcus/USB vfat rw 0 0
/dev/nvme0n1p1 /boot/efi vfat rw 0 0
/dev/sdb1 /run/media/marcus/Stick exfat rw 0 0
systemd-1 /proc/sys/fs/binfmt_misc autofs rw 0 0
systemd-1 /mnt/wd4tb autofs rw 0 0
systemd-1 /mnt/seagate12tb autofs rw 0 0
//smb.lan/seagate12tb /mnt/seagate12tb cifs rw 0 0
/dev/sr0 /run/media/marcus/MY_DISC iso9660 ro 0 0
";
    let mounts = rust_commander::places::parse_mounts(text);
    let disc = mounts.iter().find(|m| m.path == pb("/run/media/marcus/MY_DISC")).ok_or("disc")?;
    if !disc.optical || !disc.removable || mounts.iter().any(|m| m.path == pb("/media/marcus/USB") && m.optical) {
        return Err("optical flag".into());
    }
    let paths: Vec<_> = mounts.iter().map(|m| m.path.clone()).collect();
    eq(paths.first().cloned().unwrap_or_default(), pb("/"), "root first")?;
    if paths.iter().any(|p| p.starts_with("/run") && !p.starts_with("/run/media")) {
        return Err("tmp run listed".into());
    }
    if !paths.iter().any(|p| p == Path::new("/media/marcus/USB")) || !paths.iter().any(|p| p == Path::new("/run/media/marcus/Stick")) {
        return Err("usb missing".into());
    }
    let usb = mounts.iter().find(|m| m.path == pb("/media/marcus/USB")).ok_or("usb")?;
    if !usb.removable || usb.label != "USB" {
        return Err("usb label".into());
    }
    if paths.iter().any(|p| p.starts_with("/boot")) {
        return Err("efi listed".into());
    }
    let share = mounts.iter().find(|m| m.path == pb("/mnt/seagate12tb")).ok_or("share")?;
    if !share.network || share.removable || share.label != "seagate12tb" {
        return Err("share".into());
    }
    let idle = mounts.iter().find(|m| m.path == pb("/mnt/wd4tb")).ok_or("wd")?;
    if idle.network || idle.label != "wd4tb" {
        return Err("idle automount".into());
    }
    if paths.iter().any(|p| p.starts_with("/proc")) {
        return Err("binfmt listed".into());
    }
    let refs: Vec<&Path> = paths.iter().map(PathBuf::as_path).collect();
    let usb = rust_commander::places::current_mount(&refs, Path::new("/media/marcus/USB/dcim")).ok_or("usb slot")?;
    if paths[usb] != pb("/media/marcus/USB") {
        return Err("usb prefix".into());
    }
    let share_i = rust_commander::places::current_mount(&refs, Path::new("/mnt/seagate12tb/foto")).ok_or("share slot")?;
    if paths[share_i] != pb("/mnt/seagate12tb") {
        return Err("share prefix".into());
    }
    let root = rust_commander::places::current_mount(&refs, Path::new("/home/marcus")).ok_or("root slot")?;
    if paths[root] != pb("/") {
        return Err("root prefix".into());
    }
    Ok(())
}

fn ctrl_arrow_shows_active_dir_on_other_pane() -> Result<(), String> {
    let mut state = AppState::new(pb("/left"), pb("/right"));
    state.tab_mut(PaneId::Left).entries = vec![
        Entry::dotdot(),
        Entry { name: "tmp".into(), raw: None, size: 0, mtime: 0, mode: 0, flags: DIR },
        Entry { name: "swap.img".into(), raw: None, size: 1, mtime: 0, mode: 0, flags: 0 },
    ];
    state.tab_mut(PaneId::Left).cursor = 1;
    let (dest, path, token) = state.mirror_to_other();
    if dest != PaneId::Right || state.tab(PaneId::Left).cursor != 1 {
        return Err("source moved".into());
    }
    eq(path, pb("/left/tmp"), "folder under cursor")?;
    state.apply_listing(dest, 0, token, Vec::new());
    eq(state.tab(PaneId::Right).path.clone(), pb("/left/tmp"), "other pane")?;
    state.tab_mut(PaneId::Left).cursor = 2;
    let (_, path, _) = state.mirror_to_other();
    eq(path, pb("/left"), "file keeps the current folder")
}

fn terminal_argv_without_starting() -> Result<(), String> {
    let dir = pb("/work");
    let foot = external::terminal_start_with(Some("foot"), |_| false, &dir).ok_or("foot")?;
    eq(foot, vec!["foot".to_string()], "env")?;
    let gnome = external::terminal_start_with(None, |name| name == "gnome-terminal", &dir).ok_or("gnome")?;
    eq(
        gnome,
        vec!["gnome-terminal".to_string(), "--working-directory".into(), "/work".into()],
        "gnome",
    )?;
    if external::terminal_start_with(None, |_| false, &dir).is_some() {
        return Err("missing terminal started".into());
    }
    Ok(())
}

fn external_argv() -> Result<(), String> {
    let editor = external::editor_argv("", Some("nvim"), Path::new("/tmp/a"));
    eq(editor, vec!["nvim".into(), "/tmp/a".into()], "editor")?;
    let viewer = external::viewer_argv("less -N", Path::new("/tmp/a"));
    eq(viewer[0].to_str(), Some("less"), "viewer")?;
    eq(viewer[1].to_str(), Some("-N"), "viewer arg")?;
    let has = |name: &str| matches!(name, "gnome-text-editor" | "code" | "gnome-terminal" | "nvim");
    let auto = external::editor_argv_with("", None, has, Path::new("/tmp/a"));
    eq(
        auto,
        vec!["gnome-text-editor".into(), "--standalone".into(), "/tmp/a".into()],
        "auto editor",
    )?;
    let code = external::editor_argv_with("code", Some("nvim"), has, Path::new("/tmp/a"));
    eq(code, vec!["code".into(), "/tmp/a".into()], "code")?;
    let nvim = external::editor_argv_with("nvim", None, has, Path::new("/tmp/a"));
    eq(
        nvim,
        vec!["gnome-terminal".into(), "--".into(), "nvim".into(), "/tmp/a".into()],
        "nvim",
    )?;
    let custom = external::editor_argv_with("/opt/ed --wait", None, |_| false, Path::new("/tmp/a"));
    eq(custom, vec!["/opt/ed".into(), "--wait".into(), "/tmp/a".into()], "custom")?;
    if !external::editor_argv_with("", None, |_| false, Path::new("/tmp/a")).is_empty() {
        return Err("xdg-open used".into());
    }
    eq(external::editor_id_for_path(Path::new("/usr/bin/code")), "code".into(), "code id")?;
    let choices = external::editor_choices_with("", None, has);
    let labeled = external::editor_choices_with("", Some("nvim"), |_| false);
    if !labeled[0].label.contains("nvim") {
        return Err("editor env label".into());
    }
    if !choices.iter().any(|choice| choice.id == "code" && choice.label.contains("Visual Studio Code")) {
        return Err("code missing from choices".into());
    }
    eq(choices.last().map(|choice| choice.id.as_str()), Some(external::EDITOR_BROWSE), "other")?;
    let vlc = "/usr/bin/flatpak run --file-forwarding org.videolan.VLC --started-from-file @@u %U @@";
    let argv = external::desktop_argv(vlc, Path::new("/tmp/a b.mkv"));
    if argv.iter().any(|arg| arg == "--started-from-file") {
        return Err("started-from-file kept".into());
    }
    eq(argv.last().and_then(|arg| arg.to_str()), Some("@@"), "flatpak end")?;
    if !argv.iter().any(|arg| arg == "file:///tmp/a%20b.mkv") {
        return Err(format!("uri {argv:?}"));
    }
    Ok(())
}

fn lister_ansi_and_ascii() -> Result<(), String> {
    let ansi = lister::render(ViewMode::Text, Charset::Ansi, &[0x84], 0);
    if ansi != "\u{201e}" {
        return Err(format!("ansi {ansi}"));
    }
    let dos = lister::render(ViewMode::Text, Charset::Ascii, &[0x84, b'\n', 0xC4], 0);
    if dos != "ä\n\u{2500}" {
        return Err(format!("dos {dos}"));
    }
    let hex = lister::render(ViewMode::Hex, Charset::Ascii, &[0xC4], 0);
    if !hex.contains('\u{2500}') {
        return Err("hex dos".into());
    }
    let text = lister::format_text(b"a\0b\xff");
    if text.contains('\0') || text != "a.b\u{FFFD}" {
        return Err(format!("nul {text}"));
    }
    let frame = lister::render(ViewMode::Text, Charset::Ascii, b"\xc9\xcd\xbb\r\n\xdd", 0);
    if frame != "╔═╗\n▌" {
        return Err(format!("nfo {frame}"));
    }
    if lister::choose_charset("movie.nfo", b"\xef\xbb\xbf<?xml", Charset::Utf8) != Charset::Utf8 {
        return Err("utf8 nfo".into());
    }
    if lister::choose_charset("scene.nfo", b"\xc9\xcd", Charset::Utf8) != Charset::Ascii {
        return Err("cp437 nfo".into());
    }
    if lister::choose_charset("scene.nfo", b"\xc9\xcd", Charset::Ansi) != Charset::Ansi {
        return Err("ansi stays".into());
    }
    Ok(())
}

fn lister_pretty_json() -> Result<(), String> {
    let pretty = lister::render(ViewMode::Text, Charset::Json, br#"{"a":1,"b":[true,{"c":"}]","n":-1.5e+10}]}"#, 0);
    let expect = "{\n  \"a\": 1,\n  \"b\": [\n    true,\n    {\n      \"c\": \"}]\",\n      \"n\": -1.5e+10\n    }\n  ]\n}";
    if pretty != expect {
        return Err(format!("json {pretty}"));
    }
    let bom = lister::render(ViewMode::Text, Charset::Json, b"\xef\xbb\xbf{}", 0);
    if bom != "{}" {
        return Err(format!("bom {bom}"));
    }
    let bad = lister::render(ViewMode::Text, Charset::Json, b"{", 0);
    if !bad.starts_with("Not valid JSON") {
        return Err(format!("bad {bad}"));
    }
    if lister::choose_charset("a.json", b"{}", Charset::Json) != Charset::Json {
        return Err("json stays".into());
    }
    Ok(())
}

fn quick_view_ignores_stale_generation() -> Result<(), String> {
    let mut slot = lister::PreviewSlot { generation: 2, ..lister::PreviewSlot::default() };
    if lister::apply_preview(&mut slot, 1, PreviewBody::Text("stale".into())) {
        return Err("stale applied".into());
    }
    eq(slot.text(), "", "stale text")
}

fn image_list_skips_other_files() -> Result<(), String> {
    let mut folder = file("photo.jpg", 1);
    folder.flags |= DIR;
    let entries = vec![Entry::dotdot(), file("a.txt", 1), file("b.JPG", 1), folder, file("c.png", 1)];
    let order: Vec<usize> = (0..entries.len()).collect();
    let paths = imageview::image_paths(Path::new("/pics"), &entries, &order);
    eq(paths, vec![pb("/pics/b.JPG"), pb("/pics/c.png")], "images")
}

fn image_step_stops_at_end() -> Result<(), String> {
    eq(imageview::step_index(3, 0, -1), None, "step back")?;
    eq(imageview::step_index(3, 2, 1), None, "step forward")?;
    eq(imageview::step_index(3, 1, 1), Some(2), "step mid")
}

fn heic_container_says_no_decoder() -> Result<(), String> {
    let dir = std::env::temp_dir().join(format!("rust-commander-heic-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).map_err(s)?;
    let heic = dir.join("image.jpg");
    // Same ftyp box as a mislabeled HEIC still.
    fs::write(&heic, [0, 0, 0, 24, b'f', b't', b'y', b'p', b'h', b'e', b'i', b'c', 0, 0, 0, 0, b'h', b'e', b'i', b'c', b'm', b'i', b'f', b'1']).map_err(s)?;
    let err = match imageview::decode(&heic, imageview::MAX_EDGE) {
        Err(err) => err,
        Ok(_) => return Err("heic decoded".into()),
    };
    let junk = dir.join("junk.jpg");
    fs::write(&junk, b"not a jpeg").map_err(s)?;
    let junk_err = match imageview::decode(&junk, 64) {
        Err(err) => err,
        Ok(_) => return Err("junk decoded".into()),
    };
    let _ = fs::remove_dir_all(&dir);
    eq(err, "HEIC image, no decoder".into(), "heic message")?;
    if junk_err.contains("HEIC") {
        return Err(junk_err);
    }
    Ok(())
}

fn psd_container_says_no_decoder() -> Result<(), String> {
    let dir = std::env::temp_dir().join(format!("rust-commander-psd-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).map_err(s)?;
    let psd = dir.join("flat.jpg");
    // Mislabeled Photoshop document. Version 1 is PSD.
    fs::write(&psd, b"8BPS\x00\x01rest-of-header").map_err(s)?;
    let err = match imageview::decode(&psd, imageview::MAX_EDGE) {
        Err(err) => err,
        Ok(_) => return Err("psd decoded".into()),
    };
    let psb = dir.join("big.psb");
    fs::write(&psb, b"8BPS\x00\x02rest-of-header").map_err(s)?;
    let psb_err = match imageview::decode(&psb, imageview::MAX_EDGE) {
        Err(err) => err,
        Ok(_) => return Err("psb decoded".into()),
    };
    let _ = fs::remove_dir_all(&dir);
    eq(err, "PSD image, no decoder".into(), "psd message")?;
    eq(psb_err, "PSB image, no decoder".into(), "psb message")
}

fn image_decode_png_and_scales() -> Result<(), String> {
    let dir = std::env::temp_dir().join(format!("rust-commander-img-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).map_err(s)?;
    let png = dir.join("dot.png");
    fs::write(&png, TINY_PNG).map_err(s)?;
    let small = imageview::decode(&png, imageview::MAX_EDGE).map_err(|err| format!("png {err}"))?;
    if small.width != 1 || small.height != 1 {
        let _ = fs::remove_dir_all(&dir);
        return Err(format!("png {}x{}", small.width, small.height));
    }
    let wide = dir.join("wide.bmp");
    fs::write(&wide, bmp24(3000, 2)).map_err(s)?;
    let scaled = imageview::decode(&wide, 2048).map_err(|err| format!("bmp {err}"))?;
    let _ = fs::remove_dir_all(&dir);
    if scaled.width != 2048 || scaled.height != 1 {
        return Err(format!("scaled {}x{}", scaled.width, scaled.height));
    }
    Ok(())
}

const TINY_PNG: &[u8] = &[
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0, 31, 21, 196, 137, 0, 0, 0, 13, 73, 68, 65, 84, 120, 218, 99, 252, 207, 192, 80, 15, 0, 4, 133, 1, 128, 132, 169, 140, 33, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];

fn bmp24(w: u32, h: u32) -> Vec<u8> {
    let stride = (w as usize * 3 + 3) & !3;
    let size = (54 + stride * h as usize) as u32;
    let mut out = vec![0u8; size as usize];
    out[0] = b'B';
    out[1] = b'M';
    out[2..6].copy_from_slice(&size.to_le_bytes());
    out[10..14].copy_from_slice(&54u32.to_le_bytes());
    out[14..18].copy_from_slice(&40u32.to_le_bytes());
    out[18..22].copy_from_slice(&w.to_le_bytes());
    out[22..26].copy_from_slice(&h.to_le_bytes());
    out[26..28].copy_from_slice(&1u16.to_le_bytes());
    out[28..30].copy_from_slice(&24u16.to_le_bytes());
    out
}

fn landlock_blocks_outside_write(dir: &Path) -> Result<(), String> {
    let outside = dir.parent().unwrap().join(format!("rust-commander-escape-{}", std::process::id()));
    match File::create(&outside) {
        Ok(_) => {
            let _ = fs::remove_file(&outside);
            Err("wrote outside the fixture".into())
        }
        Err(_) => Ok(()),
    }
}

fn list_dir_reads_names(dir: &Path) -> Result<(), String> {
    fs::write(dir.join("a.txt"), "hi").map_err(s)?;
    fs::create_dir(dir.join("sub")).map_err(s)?;
    let entries = listing::read_dir(dir).map_err(s)?;
    let before: Vec<_> = entries.iter().map(|e| e.name.clone()).collect();
    let _ = listing::visible_indices(&entries, SortKey::Name, true, true, "");
    let after: Vec<_> = entries.iter().map(|e| e.name.clone()).collect();
    if before != after {
        return Err("listing mutated".into());
    }
    if !entries.iter().any(|e| e.name.as_ref() == "a.txt") {
        return Err("missing a.txt".into());
    }
    Ok(())
}

fn search_nested_names(dir: &Path) -> Result<(), String> {
    fs::create_dir_all(dir.join("nested")).map_err(s)?;
    fs::create_dir_all(dir.join(".private")).map_err(s)?;
    fs::write(dir.join("nested/report.txt"), "one").map_err(s)?;
    fs::write(dir.join(".private/Report.txt"), "two").map_err(s)?;
    std::os::unix::fs::symlink(dir.join("nested"), dir.join("shortcut")).map_err(s)?;
    let options = |query: &str| Options {
        root: dir.to_path_buf(), query: query.into(), recursive: true,
        hidden: false, files_only: false, case_sensitive: false,
        text: String::new(), min_size: None, max_size: None, min_mtime: None, max_mtime: None,
        duplicates: false, in_archives: false,
    };
    let collect = |options| {
        let mut found = Vec::new();
        let mut finished = None;
        search::run(options, || false, |event| match event {
            Event::Matches(paths) => found.extend(paths),
            Event::Finished { errors, cancelled, .. } => finished = Some((errors, cancelled)),
        });
        (found, finished)
    };
    let (found, finished) = collect(options("report"));
    eq(found, vec![dir.join("nested/report.txt")], "recursive visible names")?;
    eq(finished, Some((0, false)), "search completed")?;
    let (found, _) = collect(Options { recursive: false, ..options("report") });
    eq(found.len(), 0, "nonrecursive search")?;
    let (found, _) = collect(Options { hidden: true, ..options("report") });
    eq(found.len(), 2, "hidden result or symlink traversal")?;
    let (found, _) = collect(Options { case_sensitive: true, ..options("Report") });
    eq(found.len(), 0, "case-sensitive search")?;
    let (found, _) = collect(options("nested"));
    eq(found, vec![dir.join("nested")], "directory match")?;
    let (found, _) = collect(Options { files_only: true, ..options("nested") });
    eq(found.len(), 0, "files only")?;
    let (found, _) = collect(options("*.TXT"));
    eq(found, vec![dir.join("nested/report.txt")], "wildcard extension")?;
    let (found, _) = collect(Options { case_sensitive: true, ..options("*.TXT") });
    eq(found.len(), 0, "wildcard case-sensitive")?;
    let (found, _) = collect(options("rep?rt.*"));
    eq(found, vec![dir.join("nested/report.txt")], "wildcard question mark")?;
    let (found, _) = collect(options("*.tx"));
    eq(found.len(), 0, "wildcard matches the whole name")
}

fn search_cancelled(dir: &Path) -> Result<(), String> {
    for index in 0..90 {
        fs::write(dir.join(format!("result-{index}")), "").map_err(s)?;
    }
    let stopped = std::cell::Cell::new(false);
    let mut batches = 0;
    let mut finished = None;
    search::run(Options {
        root: dir.to_path_buf(), query: "result".into(), recursive: true,
        hidden: false, files_only: true, case_sensitive: false,
        text: String::new(), min_size: None, max_size: None, min_mtime: None, max_mtime: None,
        duplicates: false, in_archives: false,
    }, || stopped.get(), |event| match event {
        Event::Matches(_) => {
            batches += 1;
            stopped.set(true);
        }
        Event::Finished { errors, cancelled, .. } => finished = Some((errors, cancelled)),
    });
    eq(batches, 1, "stopped after the first batch")?;
    eq(finished, Some((0, true)), "cancelled status")
}

fn search_stops_at_limit(dir: &Path) -> Result<(), String> {
    for index in 0..search::MAX_RESULTS + 5 {
        fs::write(dir.join(format!("hit-{index}")), "").map_err(s)?;
    }
    let mut found = 0;
    let mut finished = None;
    search::run(Options {
        root: dir.to_path_buf(), query: "hit".into(), recursive: true,
        hidden: false, files_only: true, case_sensitive: false,
        text: String::new(), min_size: None, max_size: None, min_mtime: None, max_mtime: None,
        duplicates: false, in_archives: false,
    }, || false, |event| match event {
        Event::Matches(paths) => found += paths.len(),
        Event::Finished { errors, cancelled, .. } => finished = Some((errors, cancelled)),
    });
    eq(found, search::MAX_RESULTS, "results past the limit")?;
    eq(finished, Some((0, false)), "search finished")
}

fn f5_copies_tree_to_other_pane(dir: &Path) -> Result<(), String> {
    let src = dir.join("src");
    let dst = dir.join("dst");
    fs::create_dir_all(src.join("sub")).map_err(s)?;
    fs::create_dir_all(&dst).map_err(s)?;
    fs::write(src.join("a.txt"), "A").map_err(s)?;
    fs::write(src.join("sub/b.txt"), "B").map_err(s)?;
    copy(&[(src.clone(), dst.join("src"))])?;
    eq(fs::read(dst.join("src/sub/b.txt")).map_err(s)?, b"B".to_vec(), "tree")
}

fn shift_f5_copies_with_new_name(dir: &Path) -> Result<(), String> {
    fs::write(dir.join("a.txt"), "A").map_err(s)?;
    copy(&[(dir.join("a.txt"), dir.join("b.txt"))])?;
    eq(fs::read(dir.join("b.txt")).map_err(s)?, b"A".to_vec(), "copy as")
}

fn f6_moves_file(dir: &Path) -> Result<(), String> {
    let src = dir.join("src");
    let dst = dir.join("dst");
    fs::create_dir_all(&src).map_err(s)?;
    fs::create_dir_all(&dst).map_err(s)?;
    fs::write(src.join("f"), "x").map_err(s)?;
    transfer(&[(src.join("f"), dst.join("f"))], Kind::Move)?;
    if src.join("f").exists() || fs::read(dst.join("f")).map_err(s)? != b"x" {
        return Err("move".into());
    }
    Ok(())
}

fn shift_f6_renames(dir: &Path) -> Result<(), String> {
    fs::write(dir.join("old"), "z").map_err(s)?;
    ops::rename_in_place(&dir.join("old"), "new").map_err(s)?;
    if dir.join("old").exists() || !dir.join("new").is_file() {
        return Err("rename".into());
    }
    Ok(())
}

fn f7_makes_directory(dir: &Path) -> Result<(), String> {
    ops::make_dir(dir, "folder").map_err(s)?;
    if dir.join("folder").is_dir() { Ok(()) } else { Err("mkdir".into()) }
}

fn shift_f4_creates_file(dir: &Path) -> Result<(), String> {
    ops::make_file(dir, "note.txt").map_err(s)?;
    if fs::read(dir.join("note.txt")).map_err(s)? != b"" {
        return Err("not empty".into());
    }
    if ops::make_file(dir, "note.txt").is_ok() {
        return Err("overwrite".into());
    }
    if ops::make_file(dir, "../escape").is_ok() || ops::make_file(dir, "").is_ok() {
        return Err("bad name".into());
    }
    Ok(())
}

fn f8_calls_trash(dir: &Path) -> Result<(), String> {
    let file = dir.join("gone.txt");
    fs::write(&file, "t").map_err(s)?;
    let seen = AtomicUsize::new(0);
    ops::delete_paths(&[file.clone()], false, &mut |path| {
        if path == file {
            seen.fetch_add(1, Ordering::Relaxed);
        }
        fs::remove_file(path)
    })
    .map_err(s)?;
    if seen.load(Ordering::Relaxed) != 1 || file.exists() {
        return Err("trash".into());
    }
    Ok(())
}

fn shift_f8_deletes(dir: &Path) -> Result<(), String> {
    fs::create_dir(dir.join("d")).map_err(s)?;
    fs::write(dir.join("d/a"), "a").map_err(s)?;
    ops::delete_paths(&[dir.join("d")], true, &mut |_| Err(io::Error::other("trash called"))).map_err(s)?;
    if dir.join("d").exists() { Err("still there".into()) } else { Ok(()) }
}

fn conflict_overwrite_rest(dir: &Path) -> Result<(), String> {
    let src = dir.join("src");
    let dst = dir.join("dst");
    fs::create_dir_all(&src).map_err(s)?;
    fs::create_dir_all(&dst).map_err(s)?;
    fs::write(src.join("a"), "new-a").map_err(s)?;
    fs::write(src.join("b"), "new-b").map_err(s)?;
    fs::write(dst.join("a"), "old-a").map_err(s)?;
    fs::write(dst.join("b"), "old-b").map_err(s)?;
    let asks = AtomicUsize::new(0);
    ops::transfer(
        &[(src.join("a"), dst.join("a")), (src.join("b"), dst.join("b"))],
        Kind::Copy,
        &AtomicBool::new(false),
        &AtomicBool::new(false),
        &mut |_| {},
        &mut |_, _| {
            asks.fetch_add(1, Ordering::Relaxed);
            Choice::OverwriteAll
        },
    )
    .map_err(s)?;
    if asks.load(Ordering::Relaxed) != 1 {
        return Err(format!("asks {}", asks.load(Ordering::Relaxed)));
    }
    eq(fs::read(dst.join("b")).map_err(s)?, b"new-b".to_vec(), "rest")
}

fn cancel_removes_partial(dir: &Path) -> Result<(), String> {
    let src = dir.join("big");
    let dest = dir.join("big-out");
    let mut file = File::create(&src).map_err(s)?;
    let byte = [1u8; 64 * 1024];
    let chunks = (ops::CHUNK * 2 / byte.len()) + 2;
    for _ in 0..chunks {
        file.write_all(&byte).map_err(s)?;
    }
    drop(file);
    let cancel = AtomicBool::new(false);
    let mut seen = 0u32;
    let _ = ops::transfer(
        &[(src, dest.clone())],
        Kind::Copy,
        &cancel,
        &AtomicBool::new(false),
        &mut |_| {
            seen += 1;
            if seen == 1 {
                cancel.store(true, Ordering::Relaxed);
            }
        },
        &mut |_, _| Choice::Overwrite,
    );
    if dest.exists() || !partial_files(dir)?.is_empty() {
        return Err("partial left behind".into());
    }
    Ok(())
}

fn pause_closes_files_and_keeps_one_writer(dir: &Path) -> Result<(), String> {
    let src = dir.join("big");
    let dest = dir.join("big-out");
    let data: Vec<u8> = (0..ops::CHUNK * 3 + 7).map(|i| (i % 251) as u8).collect();
    fs::write(&src, &data).map_err(s)?;
    let real_dir = fs::canonicalize(dir).map_err(s)?;
    let real_src = fs::canonicalize(&src).map_err(s)?;
    let (cancel, pause, armed) = (AtomicBool::new(false), AtomicBool::new(false), AtomicBool::new(false));
    std::thread::scope(|scope| {
        let job = scope.spawn(|| {
            ops::transfer(
                &[(src.clone(), dest.clone())],
                Kind::Copy,
                &cancel,
                &pause,
                &mut |_| {
                    if !armed.swap(true, Ordering::Relaxed) {
                        pause.store(true, Ordering::Relaxed);
                    }
                },
                &mut |_, _| Choice::Overwrite,
            )
        });
        for _ in 0..50 {
            if armed.load(Ordering::Relaxed) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        std::thread::sleep(std::time::Duration::from_millis(300));
        // A reflink copies the whole file in one step, so there is no pause inside it.
        let partials = partial_files(&real_dir)?;
        let held = if dest.exists() {
            Ok(())
        } else if partials.len() != 1 {
            Err("partial missing while paused".to_string())
        } else if open_fds().iter().any(|path| partials.contains(path) || *path == real_src) {
            Err("file still open while paused".to_string())
        } else if copy(&[(src.clone(), dest.clone())]).is_ok() || dest.exists() {
            Err("second writer allowed on the same target".to_string())
        } else {
            Ok(())
        };
        pause.store(false, Ordering::Relaxed);
        let done = job.join().map_err(|_| "worker panicked".to_string())?;
        held?;
        done.map_err(s)?;
        if !partial_files(dir)?.is_empty() {
            return Err("partial left behind".into());
        }

        eq(fs::read(&dest).map_err(s)?, data, "resumed content")
    })
}

fn partial_files(dir: &Path) -> Result<Vec<PathBuf>, String> {
    fs::read_dir(dir).map_err(s)?
        .filter_map(|entry| match entry {
            Ok(entry) if entry.file_name().to_string_lossy().starts_with(".rust-commander-partial-") => Some(Ok(entry.path())),
            Ok(_) => None,
            Err(err) => Some(Err(s(err))),
        })
        .collect()
}

fn open_fds() -> Vec<PathBuf> {
    fs::read_dir("/proc/self/fd")
        .map(|dir| dir.flatten().filter_map(|fd| fs::read_link(fd.path()).ok()).collect())
        .unwrap_or_default()
}

fn symlink_copied_as_link(dir: &Path) -> Result<(), String> {
    let src = dir.join("src");
    let dst = dir.join("dst");
    fs::create_dir_all(&src).map_err(s)?;
    fs::create_dir_all(&dst).map_err(s)?;
    std::os::unix::fs::symlink("missing-target", src.join("link")).map_err(s)?;
    copy(&[(src.join("link"), dst.join("link"))])?;
    let meta = fs::symlink_metadata(dst.join("link")).map_err(s)?;
    if !meta.file_type().is_symlink() {
        return Err("followed symlink".into());
    }
    eq(fs::read_link(dst.join("link")).map_err(s)?, pb("missing-target"), "link text")
}

fn copy_into_itself_aborts(dir: &Path) -> Result<(), String> {
    let src = dir.join("tree");
    fs::create_dir_all(src.join("nested")).map_err(s)?;
    fs::write(src.join("a"), "a").map_err(s)?;
    let err = ops::transfer(
        &[(src.clone(), src.join("nested/tree"))],
        Kind::Copy,
        &AtomicBool::new(false),
        &AtomicBool::new(false),
        &mut |_| {},
        &mut |_, _| Choice::Overwrite,
    );
    if err.is_ok() {
        return Err("inside copy allowed".into());
    }
    if !src.join("a").is_file() {
        return Err("source damaged".into());
    }
    // The same copy through a symlinked folder, as when a pane was entered via a link.
    std::os::unix::fs::symlink(&src, dir.join("alias")).map_err(s)?;
    let err = ops::transfer(
        &[(src.clone(), dir.join("alias/nested/tree"))],
        Kind::Copy,
        &AtomicBool::new(false),
        &AtomicBool::new(false),
        &mut |_| {},
        &mut |_, _| Choice::Overwrite,
    );
    if err.is_ok() || src.join("nested/tree").exists() {
        return Err("inside copy through a symlink allowed".into());
    }
    Ok(())
}

fn lister_text_hex_binary_window(dir: &Path) -> Result<(), String> {
    let path = dir.join("note.txt");
    fs::write(&path, "hello\nrust-commander").map_err(s)?;
    let mut reader = lister::Reader::open(&path).map_err(s)?;
    let bytes = reader.read_window().map_err(s)?;
    let text = lister::render(ViewMode::Text, Charset::Utf8, &bytes, 0);
    if !text.contains("hello") {
        return Err("text".into());
    }
    let hex = lister::render(ViewMode::Hex, Charset::Utf8, &bytes, 0);
    if !hex.contains("68") {
        return Err("hex".into());
    }
    let binary = lister::render(ViewMode::Binary, Charset::Utf8, &bytes, 0);
    if !binary.contains("hello") {
        return Err("binary".into());
    }
    Ok(())
}

fn lister_large_file_reads_window_only(dir: &Path) -> Result<(), String> {
    let path = dir.join("sparse");
    let file = File::create(&path).map_err(s)?;
    file.set_len(32 * 1024 * 1024).map_err(s)?;
    drop(file);
    let mut reader = lister::Reader::open(&path).map_err(s)?;
    let bytes = reader.read_window().map_err(s)?;
    if bytes.len() > lister::WINDOW || reader.bytes_read > lister::WINDOW as u64 {
        return Err(format!("read {} bytes", reader.bytes_read));
    }
    if bytes.len() != lister::WINDOW {
        return Err(format!("short window {}", bytes.len()));
    }
    Ok(())
}

fn hotlist_accel_submenu() -> Result<(), String> {
    let (label, accel) = rust_commander::hotlist::split_accel("Dropbox &d");
    eq(label, "Dropbox d".into(), "label")?;
    eq(accel, Some('d'), "accel")?;
    let (label, accel) = rust_commander::hotlist::split_accel("A && B");
    eq(label, "A & B".into(), "amp")?;
    eq(accel, None, "no accel")?;
    let marks = vec![
        Bookmark { name: "Dropbox &d".into(), path: pb("/drop"), target: PathBuf::new(), kind: String::new() },
        Bookmark { name: "Work".into(), path: PathBuf::new(), target: PathBuf::new(), kind: "menu".into() },
        Bookmark { name: "Projects &p".into(), path: pb("/proj"), target: PathBuf::new(), kind: String::new() },
        Bookmark { name: "--".into(), path: PathBuf::new(), target: PathBuf::new(), kind: "end".into() },
        Bookmark { name: "-".into(), path: PathBuf::new(), target: PathBuf::new(), kind: "sep".into() },
    ];
    let root = rust_commander::hotlist::rows(&marks, None);
    if root.len() != 3 {
        return Err(format!("root {}", root.len()));
    }
    let kids = rust_commander::hotlist::rows(&marks, Some(1));
    if kids.len() != 1 {
        return Err(format!("submenu {}", kids.len()));
    }
    if rust_commander::hotlist::dir_index(&marks, Path::new("/drop")) != Some(0) {
        return Err("index".into());
    }
    Ok(())
}

fn bookmark_roundtrip_config(dir: &Path) -> Result<(), String> {
    let path = dir.join("config.toml");
    let mut cfg = Config::default();
    cfg.bookmarks.push(Bookmark {
        name: "Work".into(),
        path: pb("/work"),
        target: pb("/other"),
        kind: String::new(),
    });
    cfg.auto_columns = false;
    cfg.column_widths = vec![10, 20, 30, 40, 50];
    cfg.icon_pack = "Yaru".into();
    config::save_to(&path, &cfg).map_err(s)?;
    let loaded = config::load_from(&path);
    if loaded.bookmarks.len() != 1 || loaded.bookmarks[0].name != "Work" || loaded.bookmarks[0].target != pb("/other") {
        return Err("bookmark".into());
    }
    if loaded.auto_columns || loaded.column_widths != vec![10, 20, 30, 40, 50] {
        return Err("columns".into());
    }
    if !loaded.mode_buttons {
        return Err("mode buttons".into());
    }
    if loaded.icon_pack != "Yaru" {
        return Err("icon pack".into());
    }
    fs::write(&path, "show_hidden = true\n").map_err(s)?;
    let loaded = config::load_from(&path);
    if !loaded.mode_buttons {
        return Err("mode buttons default".into());
    }
    if !loaded.command_bar {
        return Err("command bar default".into());
    }
    if loaded.cursor_alpha != 70 {
        return Err("cursor alpha default".into());
    }
    if loaded.cursor_frame {
        return Err("cursor frame default".into());
    }
    if !loaded.file_icons {
        return Err("file icons default".into());
    }
    if loaded.icon_pack != theme::OMARCHY {
        return Err("icon pack default".into());
    }
    Ok(())
}

fn copy_onto_itself_keeps_source(dir: &Path) -> Result<(), String> {
    let file = dir.join("a.txt");
    fs::write(&file, b"keep").map_err(s)?;
    let folder = dir.join("tree");
    fs::create_dir(&folder).map_err(s)?;
    fs::write(folder.join("b.txt"), b"keep").map_err(s)?;
    if copy(&[(file.clone(), file.clone())]).is_ok() || copy(&[(folder.clone(), folder.clone())]).is_ok() {
        return Err("self copy accepted".into());
    }
    if transfer(&[(file.clone(), file.clone())], Kind::Move).is_ok() {
        return Err("self move accepted".into());
    }
    eq(fs::read(&file).map_err(s)?, b"keep".to_vec(), "file")?;
    eq(fs::read(folder.join("b.txt")).map_err(s)?, b"keep".to_vec(), "folder file")
}

fn rename_refuses_existing(dir: &Path) -> Result<(), String> {
    let old = dir.join("old.txt");
    let other = dir.join("existing");
    fs::write(&old, b"old").map_err(s)?;
    fs::write(&other, b"other").map_err(s)?;
    if ops::rename_in_place(&old, "existing").is_ok() || ops::rename_in_place(&old, "../x").is_ok() {
        return Err("rename accepted".into());
    }
    eq(fs::read(&old).map_err(s)?, b"old".to_vec(), "old")?;
    eq(fs::read(&other).map_err(s)?, b"other".to_vec(), "existing")?;
    ops::rename_in_place(&old, "new.txt").map_err(s)?;
    eq(fs::read(dir.join("new.txt")).map_err(s)?, b"old".to_vec(), "renamed")
}

fn file_never_replaces_folder(dir: &Path) -> Result<(), String> {
    let src = dir.join("src");
    let dest = dir.join("dest");
    fs::create_dir_all(&dest).map_err(s)?;
    fs::write(&src, b"file").map_err(s)?;
    fs::create_dir_all(dest.join("src")).map_err(s)?;
    fs::write(dest.join("src/inner.txt"), b"inner").map_err(s)?;
    if copy(&[(src.clone(), dest.join("src"))]).is_ok() {
        return Err("folder replaced".into());
    }
    eq(fs::read(dest.join("src/inner.txt")).map_err(s)?, b"inner".to_vec(), "inner")
}

fn bad_config_value_keeps_bookmarks(dir: &Path) -> Result<(), String> {
    let path = dir.join("config.toml");
    let mut cfg = Config::default();
    cfg.bookmarks.push(Bookmark { name: "Work".into(), path: dir.join("work"), target: PathBuf::new(), kind: String::new() });
    config::save_to(&path, &cfg).map_err(s)?;
    let text = fs::read_to_string(&path).map_err(s)?;
    if !text.contains("show_hidden = false") {
        return Err("unexpected config text".into());
    }
    fs::write(&path, text.replace("show_hidden = false", "show_hidden = \"x\"")).map_err(s)?;
    let loaded = config::load_from(&path);
    eq(loaded.bookmarks.len(), 1, "bookmarks")?;
    if !dir.join("config.toml.bad").is_file() {
        return Err("no backup".into());
    }
    Ok(())
}

fn copy_keeps_mode_and_time(dir: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let when = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000);
    let tree = dir.join("tree");
    fs::create_dir(&tree).map_err(s)?;
    let script = tree.join("run.sh");
    fs::write(&script, b"#!/bin/sh\n").map_err(s)?;
    fs::set_permissions(&script, fs::Permissions::from_mode(0o4750)).map_err(s)?;
    File::options().write(true).open(&script).and_then(|f| f.set_modified(when)).map_err(s)?;
    fs::set_permissions(&tree, fs::Permissions::from_mode(0o700)).map_err(s)?;
    File::open(&tree).and_then(|f| f.set_modified(when)).map_err(s)?;
    let dest = dir.join("copy");
    copy(&[(tree, dest.clone())])?;
    let copied = fs::metadata(dest.join("run.sh")).map_err(s)?;
    eq(copied.permissions().mode() & 0o7777, 0o750, "file mode without setuid")?;
    eq(copied.modified().map_err(s)?, when, "file time")?;
    let folder = fs::metadata(&dest).map_err(s)?;
    eq(folder.permissions().mode() & 0o7777, 0o700, "folder mode")?;
    eq(folder.modified().map_err(s)?, when, "folder time")
}

fn non_utf8_name_is_kept(dir: &Path) -> Result<(), String> {
    use std::os::unix::ffi::OsStrExt;
    let name = std::ffi::OsStr::from_bytes(b"caf\xe9.txt");
    fs::write(dir.join(name), b"latin1").map_err(s)?;
    let entries = listing::read_dir(dir).map_err(s)?;
    let entry = entries.iter().find(|e| e.raw.is_some()).ok_or("raw name missing")?;
    eq(entry.name.as_ref(), "caf\u{fffd}.txt", "shown name")?;
    let path = listing::entry_path(dir, entry);
    eq(path.clone(), dir.join(name), "path")?;
    let argv = external::desktop_argv("app %f %u", &path);
    eq(argv[1].as_os_str(), path.as_os_str(), "argv path")?;
    if !argv[2].to_string_lossy().ends_with("/caf%E9.txt") {
        return Err(format!("uri {argv:?}"));
    }
    let dest = dir.join("out");
    fs::create_dir(&dest).map_err(s)?;
    copy(&[(path, dest.join(name))])?;
    eq(fs::read(dest.join(name)).map_err(s)?, b"latin1".to_vec(), "copied")
}

fn cancelled_folder_copy_stays_private(dir: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let src = dir.join("private");
    fs::create_dir(&src).map_err(s)?;
    for name in ["a", "b", "c"] {
        fs::write(src.join(name), b"secret").map_err(s)?;
    }
    fs::set_permissions(&src, fs::Permissions::from_mode(0o700)).map_err(s)?;
    let dest = dir.join("copy");
    let cancel = AtomicBool::new(false);
    let mut mid_copy = None;
    ops::transfer(
        &[(src, dest.clone())],
        Kind::Copy,
        &cancel,
        &AtomicBool::new(false),
        &mut |p| {
            if p.done == 1 {
                mid_copy = fs::metadata(&dest).ok().map(|meta| meta.permissions().mode() & 0o777);
                cancel.store(true, Ordering::Relaxed);
            }
        },
        &mut |_, _| Choice::Cancel,
    )
    .map_err(s)?;
    eq(mid_copy, Some(0o700), "mode while copying")?;
    eq(fs::metadata(&dest).map_err(s)?.permissions().mode() & 0o777, 0o700, "mode after cancel")
}

fn unreadable_entry_keeps_listing(dir: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let locked = dir.join("locked");
    fs::create_dir(&locked).map_err(s)?;
    fs::create_dir(locked.join("sub")).map_err(s)?;
    fs::write(locked.join("note"), b"x").map_err(s)?;
    // Names readable, but no x: every stat inside fails, as on a dead network mount.
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o600)).map_err(s)?;
    let listed = listing::read_dir(&locked);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).map_err(s)?;
    let mut names: Vec<(String, bool)> = listed
        .map_err(s)?
        .into_iter()
        .filter(|e| e.name.as_ref() != "..")
        .map(|e| (e.name.to_string(), e.is_dir()))
        .collect();
    names.sort();
    eq(names, vec![("note".into(), false), ("sub".into(), true)], "entries")
}

fn delete_symlink_keeps_target(dir: &Path) -> Result<(), String> {
    let target = dir.join("target");
    fs::create_dir(&target).map_err(s)?;
    fs::write(target.join("keep.txt"), b"keep").map_err(s)?;
    let link = dir.join("link");
    std::os::unix::fs::symlink(&target, &link).map_err(s)?;
    let dangling = dir.join("dangling");
    std::os::unix::fs::symlink(dir.join("nowhere"), &dangling).map_err(s)?;
    ops::remove_paths(&[link.clone(), dangling.clone()], &AtomicBool::new(false), &mut |_| {}).map_err(s)?;
    if fs::symlink_metadata(&link).is_ok() || fs::symlink_metadata(&dangling).is_ok() {
        return Err("link remains".into());
    }
    eq(fs::read(target.join("keep.txt")).map_err(s)?, b"keep".to_vec(), "target file")
}

fn delete_tree_keeps_outside_and_siblings(dir: &Path) -> Result<(), String> {
    let outside = dir.join("outside");
    fs::create_dir(&outside).map_err(s)?;
    fs::write(outside.join("keep.txt"), b"outside").map_err(s)?;
    fs::write(dir.join("sibling.txt"), b"sibling").map_err(s)?;
    let tree = dir.join("tree");
    fs::create_dir_all(tree.join("deep/er")).map_err(s)?;
    fs::write(tree.join("deep/er/f.txt"), b"gone").map_err(s)?;
    std::os::unix::fs::symlink(&outside, tree.join("deep/to_outside")).map_err(s)?;
    let report = ops::remove_paths(&[tree.clone()], &AtomicBool::new(false), &mut |_| {}).map_err(s)?;
    if report.cancelled || tree.exists() {
        return Err("tree remains".into());
    }
    eq(fs::read(outside.join("keep.txt")).map_err(s)?, b"outside".to_vec(), "outside file")?;
    eq(fs::read(dir.join("sibling.txt")).map_err(s)?, b"sibling".to_vec(), "sibling")
}

fn new_names_are_checked(dir: &Path) -> Result<(), String> {
    let sub = dir.join("sub");
    fs::create_dir(&sub).map_err(s)?;
    for bad in ["", ".", "..", "a/b", "../escape", "a\\b"] {
        if ops::make_file(&sub, bad).is_ok() {
            return Err(format!("make_file accepted {bad:?}"));
        }
    }
    for bad in ["..", "../escape", "a/b"] {
        if ops::make_dir(&sub, bad).is_ok() {
            return Err(format!("make_dir accepted {bad:?}"));
        }
    }
    if dir.join("escape").exists() || fs::read_dir(&sub).map_err(s)?.next().is_some() {
        return Err("a rejected name created something".into());
    }
    let file = ops::make_file(&sub, "f.txt").map_err(s)?;
    fs::write(&file, b"keep").map_err(s)?;
    let folder = ops::make_dir(&sub, "d").map_err(s)?;
    fs::write(folder.join("inner"), b"keep").map_err(s)?;
    if ops::make_file(&sub, "f.txt").is_ok() || ops::make_dir(&sub, "d").is_ok() || ops::make_dir(&sub, "f.txt").is_ok() {
        return Err("existing name accepted".into());
    }
    eq(fs::read(&file).map_err(s)?, b"keep".to_vec(), "file")?;
    eq(fs::read(folder.join("inner")).map_err(s)?, b"keep".to_vec(), "folder file")
}

fn folder_bytes_skips_symlinks(dir: &Path) -> Result<(), String> {
    let none = AtomicBool::new(false);
    let outside = dir.join("outside");
    fs::create_dir(&outside).map_err(s)?;
    fs::write(outside.join("big"), vec![0u8; 100]).map_err(s)?;
    let tree = dir.join("tree");
    fs::create_dir_all(tree.join("sub")).map_err(s)?;
    fs::write(tree.join("a"), b"123").map_err(s)?;
    fs::write(tree.join("sub/b"), b"4567").map_err(s)?;
    std::os::unix::fs::symlink(&outside, tree.join("link")).map_err(s)?;
    eq(sizes::folder_bytes(&tree, &none).map_err(s)?, 7, "tree")?;
    eq(sizes::folder_bytes(&tree.join("a"), &none).map_err(s)?, 3, "file")?;
    if sizes::folder_bytes(&tree.join("link"), &none).is_ok() {
        return Err("symlink root accepted".into());
    }
    if sizes::folder_bytes(&tree, &AtomicBool::new(true)).is_ok() {
        return Err("cancel ignored".into());
    }
    Ok(())
}

const ABC_SHA256: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

fn checksum_detects_change_and_missing(dir: &Path) -> Result<(), String> {
    let none = AtomicBool::new(false);
    fs::write(dir.join("a.txt"), b"abc").map_err(s)?;
    fs::create_dir(dir.join("sub")).map_err(s)?;
    fs::write(dir.join("sub/b.txt"), b"def").map_err(s)?;
    let sums = dir.join("SUMS.sha256");
    let sources = [dir.join("a.txt"), dir.join("sub")];
    let made = sum::create(sum::Kind::Sha256, dir, &sources, &sums, &none, &mut |_| {}).map_err(|e| e.to_string())?;
    eq(made.files, 2, "files hashed")?;
    let text = fs::read_to_string(&sums).map_err(s)?;
    if !text.contains(&format!("{ABC_SHA256}  a.txt\n")) || !text.contains("  sub/b.txt\n") {
        return Err(format!("checksum file: {text:?}"));
    }
    let checked = sum::verify(&sums, &none, &mut |_| {}).map_err(|e| e.to_string())?;
    eq(checked.files, 2, "files verified")?;
    fs::write(dir.join("a.txt"), b"abd").map_err(s)?;
    let err = sum::verify(&sums, &none, &mut |_| {}).err().ok_or("changed file passed")?.to_string();
    if !err.contains("mismatch  a.txt") {
        return Err(format!("mismatch message: {err}"));
    }
    fs::remove_file(dir.join("sub/b.txt")).map_err(s)?;
    let err = sum::verify(&sums, &none, &mut |_| {}).err().ok_or("missing file passed")?.to_string();
    if !err.contains("missing  sub/b.txt") {
        return Err(format!("missing message: {err}"));
    }
    fs::write(&sums, b"not a checksum line\n").map_err(s)?;
    if sum::verify(&sums, &none, &mut |_| {}).is_ok() {
        return Err("garbage file passed".into());
    }
    Ok(())
}

fn checksum_refuses_paths_outside_folder(dir: &Path) -> Result<(), String> {
    let none = AtomicBool::new(false);
    let inner = dir.join("inner");
    fs::create_dir(&inner).map_err(s)?;
    fs::write(dir.join("secret.txt"), b"abc").map_err(s)?;
    std::os::unix::fs::symlink(dir.join("secret.txt"), inner.join("link")).map_err(s)?;
    for name in ["../secret.txt", "link", dir.join("secret.txt").to_str().ok_or("path")?] {
        let sums = inner.join("x.sha256");
        fs::write(&sums, format!("{ABC_SHA256}  {name}\n")).map_err(s)?;
        if let Ok(report) = sum::verify(&sums, &none, &mut |_| {}) {
            return Err(format!("{name} was read: {report:?}"));
        }
    }
    for name in ["../secret.txt", "link"] {
        let sfv_file = inner.join("x.sfv");
        fs::write(&sfv_file, format!("{name} 352441C2\n")).map_err(s)?;
        if let Ok(report) = sfv::verify(&sfv_file, &none, &mut |_| {}) {
            return Err(format!("sfv {name} was read: {report:?}"));
        }
    }
    Ok(())
}

fn sfv_roundtrip_and_symlink_outside(dir: &Path) -> Result<(), String> {
    let none = AtomicBool::new(false);
    fs::write(dir.join("a.txt"), b"abc").map_err(s)?;
    let list = dir.join("files.sfv");
    let made = sfv::create(dir, &[dir.join("a.txt")], &list, &none, &mut |_| {}).map_err(|e| e.to_string())?;
    eq(made.files, 1, "files hashed")?;
    let text = fs::read_to_string(&list).map_err(s)?;
    if !text.contains("a.txt 352441C2\n") {
        return Err(format!("sfv text: {text:?}"));
    }
    eq(sfv::verify(&list, &none, &mut |_| {}).map_err(|e| e.to_string())?.files, 1, "verified")?;
    fs::write(dir.join("a.txt"), b"abd").map_err(s)?;
    let err = sfv::verify(&list, &none, &mut |_| {}).err().ok_or("changed file passed")?.to_string();
    if !err.contains("CRC mismatch  a.txt") {
        return Err(format!("mismatch message: {err}"));
    }
    let root = dir.join("root");
    fs::create_dir(&root).map_err(s)?;
    std::os::unix::fs::symlink(dir.join("a.txt"), root.join("link")).map_err(s)?;
    let out = root.join("out.sfv");
    if sfv::create(&root, &[root.join("link")], &out, &none, &mut |_| {}).is_ok() || out.exists() {
        return Err("symlink outside the folder was hashed".into());
    }
    Ok(())
}

fn atomic_write_keeps_mode_and_link(dir: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let file = dir.join("f");
    fs::write(&file, b"old").map_err(s)?;
    fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).map_err(s)?;
    ops::write_atomic(&file, b"new").map_err(s)?;
    eq(fs::read(&file).map_err(s)?, b"new".to_vec(), "content")?;
    eq(fs::metadata(&file).map_err(s)?.permissions().mode() & 0o7777, 0o640, "mode")?;
    let link = dir.join("link");
    std::os::unix::fs::symlink(&file, &link).map_err(s)?;
    ops::write_atomic(&link, b"via link").map_err(s)?;
    if !fs::symlink_metadata(&link).map_err(s)?.file_type().is_symlink() {
        return Err("link was replaced by a file".into());
    }
    eq(fs::read(&file).map_err(s)?, b"via link".to_vec(), "target content")?;
    ops::write_atomic(&dir.join("fresh"), b"created").map_err(s)?;
    let mut names: Vec<String> = fs::read_dir(dir).map_err(s)?.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    eq(names, vec!["f".to_string(), "fresh".into(), "link".into()], "no temp files left")
}

fn mount_point_only_under_mnt() -> Result<(), String> {
    for good in ["/mnt/disk", " /mnt/usb-1 ", "/mnt/a.b_c"] {
        if mount::check_point(good).is_err() {
            return Err(format!("{good:?} refused"));
        }
    }
    for bad in ["", "/", "/mnt", "/mnt/", "/etc", "/home/x", "mnt/disk", "/mnt/a/b", "/mnt/..", "/mnt/../etc", "/mnt/.hidden", "/mnt/a b", "/mnt/a;b"] {
        if let Ok(path) = mount::check_point(bad) {
            return Err(format!("{bad:?} accepted as {}", path.display()));
        }
    }
    Ok(())
}

fn mount_names_refuse_tricks() -> Result<(), String> {
    eq(mount::check_unc(" nas.local ", "share"), Ok("//nas.local/share".to_string()), "unc")?;
    eq(mount::check_nfs("nas", "/data/x"), Ok("nas:/data/x".to_string()), "nfs")?;
    for (server, share) in [("", "s"), ("nas", ""), ("nas;reboot", "s"), ("-oevil", "s"), ("a..b", "s"), ("nas", ".."), ("nas", "a/b"), ("nas", "a\\b"), ("nas", "a\nb")] {
        if mount::check_unc(server, share).is_ok() {
            return Err(format!("unc accepted {server:?} {share:?}"));
        }
    }
    for (server, export) in [("", "/d"), ("nas", ""), ("nas", "data"), ("nas", "/a/../b"), ("nas", "/a\nb"), ("nas host", "/d"), ("-oevil", "/d")] {
        if mount::check_nfs(server, export).is_ok() {
            return Err(format!("nfs accepted {server:?} {export:?}"));
        }
    }
    Ok(())
}

fn point_name_is_always_valid() -> Result<(), String> {
    let long = "x".repeat(300);
    for raw in ["My Disk (2)", "../../etc", "", "   ", "a/b", ".hidden", "ÅÄÖ", "..", "a;rm -rf /", long.as_str()] {
        let name = mount::point_name(raw);
        if mount::check_point(&format!("/mnt/{name}")).is_err() {
            return Err(format!("{raw:?} gave unusable {name:?}"));
        }
    }
    eq(mount::point_name("").as_str(), "disk", "empty name")
}

fn copy(items: &[(PathBuf, PathBuf)]) -> Result<(), String> {
    transfer(items, Kind::Copy)
}

fn transfer(items: &[(PathBuf, PathBuf)], kind: Kind) -> Result<(), String> {
    ops::transfer(items, kind, &AtomicBool::new(false), &AtomicBool::new(false), &mut |_| {}, &mut |_, _| Choice::Overwrite)
        .map_err(s)?;
    Ok(())
}

fn usage_sort_orders_folders_by_size() -> Result<(), String> {
    let folder = |name: &str, size: u64| Entry { name: name.into(), raw: None, size, mtime: 1, mode: 0, flags: DIR };
    let mut state = AppState::new(pb("/left"), pb("/right"));
    // What the count writes into the entries: folders keep their sizes, files theirs.
    state.tab_mut(PaneId::Left).entries = vec![folder("small", 10), file("huge.bin", 9_999), folder("big", 5_000), folder("empty", 0)];
    state.pane_mut(PaneId::Left).sort = SortKey::Size;
    let names: Vec<_> = state
        .visible(PaneId::Left)
        .into_iter()
        .map(|i| state.tab(PaneId::Left).entries[i].name.to_string())
        .collect();
    eq(names, vec!["empty".to_string(), "small".into(), "big".into(), "huge.bin".into()], "folders by size, then files")
}

fn disk_usage_command_has_its_own_key() -> Result<(), String> {
    use rust_commander::commands::{Act, catalog};
    let own: Vec<_> = catalog().iter().filter(|item| item.act == Act::DiskUsage).collect();
    eq(own.len(), 1, "catalog entries")?;
    eq(own[0].keys, "Ctrl+U", "key")?;
    let shared = catalog().iter().filter(|item| item.keys == "Ctrl+U").count();
    eq(shared, 1, "Ctrl+U is used once")?;
    let follow: Vec<_> = catalog().iter().filter(|item| item.act == Act::DiskUsageFollow).collect();
    eq(follow.len(), 1, "follow in F1")?;
    eq(follow[0].keys, "Ctrl+U+R", "follow key")?;
    // The text editor takes its own keys first, so its Ctrl+R (replace) never reaches the panes.
    eq(catalog().iter().filter(|item| item.act != Act::EditReplace && (item.keys.contains("Ctrl+R") || item.keys == "Ctrl+U+R")).count(), 1, "Ctrl+R is free")
}

fn usage_counts_inside_the_sandbox(dir: &Path) -> Result<(), String> {
    let tree = dir.join("tree");
    fs::create_dir_all(tree.join("a/b")).map_err(s)?;
    fs::write(tree.join("a/b/f"), vec![1u8; 300]).map_err(s)?;
    fs::write(tree.join("top"), vec![1u8; 20]).map_err(s)?;
    std::os::unix::fs::symlink("/etc", tree.join("out")).map_err(s)?;
    let opts = usage::Options { root: tree.clone(), mode: usage::Mode { apparent: true, same_device: true }, threads: 4 };
    let report = usage::run(&opts, &|| false, &mut |_| {}).map_err(s)?;
    eq(report.total, 320, "total")?;
    eq(report.unreadable, 0, "nothing unreadable")?;
    // The folder above is only partly readable here. Counting it must end with a report, not a panic or a hang.
    let above = usage::Options { root: dir.to_path_buf(), ..opts.clone() };
    usage::run(&above, &|| false, &mut |_| {}).map_err(s)?;
    // A path the sandbox hides is an error for the root, never a crash.
    let hidden = usage::Options { root: PathBuf::from("/root"), ..opts };
    let _ = usage::run(&hidden, &|| false, &mut |_| {});
    Ok(())
}

// A row finds its number by name. Names that are not UTF-8 must come out the same on both sides.
fn usage_rows_match_listing_names(dir: &Path) -> Result<(), String> {
    use std::os::unix::ffi::OsStrExt;
    let odd = std::ffi::OsStr::from_bytes(b"caf\xe9");
    fs::create_dir_all(dir.join(odd)).map_err(s)?;
    fs::write(dir.join(odd).join("f"), vec![0u8; 64]).map_err(s)?;
    let other = std::ffi::OsStr::from_bytes(b"caf\xff");
    fs::create_dir_all(dir.join(other)).map_err(s)?;
    fs::write(dir.join(other).join("f"), vec![0u8; 16]).map_err(s)?;
    fs::create_dir_all(dir.join("plain")).map_err(s)?;
    fs::write(dir.join("plain/f"), vec![0u8; 32]).map_err(s)?;
    let mode = usage::Mode { apparent: true, same_device: true };
    let report = usage::run(&usage::Options { root: dir.to_path_buf(), mode, threads: 2 }, &|| false, &mut |_| {}).map_err(s)?;
    let view = usage::View::from_counts(dir, mode, &report.children, &report.bytes, &[], false);
    for entry in listing::read_dir(dir).map_err(s)?.iter().filter(|e| e.name.as_ref() != "..") {
        let cell = view.cell(entry.os_name()).ok_or_else(|| format!("no number for {}", entry.name))?;
        let want = if entry.os_name() == other { 16 } else if entry.os_name() == odd { 64 } else { 32 };
        eq(cell.bytes, want, &entry.name)?;
    }
    Ok(())
}

fn file(name: &str, size: u64) -> Entry {
    Entry { name: name.into(), raw: None, size, mtime: 1, mode: 0, flags: 0 }
}

fn pb(path: &str) -> PathBuf {
    PathBuf::from(path)
}

fn s(err: io::Error) -> String {
    err.to_string()
}

fn eq<T: PartialEq + std::fmt::Debug>(got: T, want: T, what: &str) -> Result<(), String> {
    if got == want { Ok(()) } else { Err(format!("{what}: {got:?} != {want:?}")) }
}
