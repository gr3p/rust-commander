<p align="center"><img src="img/rust-commander.png" alt="" height="120"></p>
<h1 align="center">Rust Commander</h1>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/github/license/gr3p/rust-commander" alt="License: MIT"></a>
  <a href="https://github.com/gr3p/rust-commander/releases/latest"><img src="https://img.shields.io/github/v/release/gr3p/rust-commander" alt="Release"></a>
</p>

A dual-pane file manager for Linux, in the tradition of Total Commander on Windows and Midnight Commander in the terminal. It keeps the keyboard-driven F-key workflow and adds a native GTK4 window written in Rust, built-in terminals, image and text viewers, and themes that follow your desktop. On [Omarchy](https://omarchy.org) it restyles itself when you change theme.

Early release (0.2): expect rough edges, and please [report them](https://github.com/gr3p/rust-commander/issues).

<table>
  <tr>
    <td><img src="img/screenshot.png" alt="Two file panels"></td>
    <td><img src="img/quick-view.png" alt="Quick view of an image in the other panel"></td>
    <td><img src="img/thumbnails.jpg" alt="Thumbnail grid with the About window"></td>
  </tr>
  <tr align="center">
    <td>Two panels</td>
    <td>Quick view</td>
    <td>Thumbnails</td>
  </tr>
</table>

## Features

- **Built for the keyboard.** Two panels and the F-key workflow you know from Total Commander, so everyday file work takes a few keystrokes.

- **Fast and native.** Written in Rust as a single binary of about 10 MB, with no runtime to start. The first folder is listed in about a tenth of a second, folders load in the background, and copy and move keep running while you work.

- **Easy on memory with big files.** Files are streamed in 1 MiB chunks and the viewer reads only the part on screen, so a multi-gigabyte file costs no more memory than a small one.

- **Find anything.** Search by name or by what is inside your files, and filter the list as you type. If a file or folder can’t be read, the search keeps the matches it found and shows the first error and its path.

- **See what takes the space.** Press Ctrl+U and every row gets a size bar and a percentage, counted on all cores without leaving the disk. Press Ctrl+R and the counting follows you as you open folders, so you can dig down to the big ones.

- **See before you open.** Preview text, images and thumbnails right next to your files. Press Ctrl+E to edit text in place with the built-in nano-style editor.

- **Shrink your images.** Mark a batch of photos, press Ctrl+Shift+I and see what each one would save before anything is written. JPEG, PNG and WebP keep their format, BMP, GIF and TIFF become WebP, and you choose between compressed copies or replacing the originals. Afterwards every image shows green for saved or red for failed, with the total saved at the bottom.

- **Music built in.** Press Ctrl+Q on a song and it plays in the other panel, with its cover, tags, a seek bar, volume and a visualizer in your theme's colors. The playlist is the folder, or the songs you marked and sent from the right-click menu, with next, previous, shuffle and repeat. Fold it into a small player under a panel and keep working. mp3, flac, ogg, opus, wav, aac, m4a and aiff are decoded by the program itself and played through ALSA, so PipeWire and PulseAudio work. The keys are under Music below.

- **Archives without the fuss.** Pack and unpack zip, 7z, rar and tar, and verify files with checksums.

- **A terminal at hand.** Open real shells beside your files and jump between them.

- **A command bar that adapts.** It offers the commands that fit what is under the cursor.

- **Looks like your desktop.** Ships with popular themes, and follows Omarchy when you change theme.

## Edit support

<img src="img/quick-edit.png" alt="Quick view editing a JSON file next to the file panel" width="900">

<br>

## Music Player support

A music player that lives in your file manager. Press Ctrl+Q on a song and keep working while it plays. mp3, flac, ogg, opus, wav, aac, m4a and aiff are decoded by the program itself, with no extra player to install. You get the cover from the tags or from a `cover.jpg` in the folder, a visualizer in your theme's colors (bars, wave, radial or ribbon), and playlists from the folder or from the songs you mark. Shuffle, repeat and the media keys work, and the small player stays under a panel while you copy, move and browse.

<img src="img/music-player.png" alt="The built-in music player in the quick view, with the visualizer behind the cover, title and controls" width="900">

<br>

## Install

**Arch and Omarchy** (x86_64)

Add the repository once. pacman then installs Rust Commander, and later system updates, including `omarchy update`, keep it current.

```bash
curl -fsSL https://gr3p.github.io/rust-commander/pubkey.asc | sudo pacman-key --add -
sudo pacman-key --lsign-key 0803B713F76C8CFB8CBD3C95B203CAEB2B841D3A
curl -fsSL https://gr3p.github.io/rust-commander/arch/rust-commander.conf | sudo tee -a /etc/pacman.conf >/dev/null
sudo pacman -Sy
sudo pacman -S rust-commander
```

**Ubuntu 26.04** (amd64)

Add the repository once. apt then installs Rust Commander and pulls in GTK4 and VTE.

```bash
sudo install -d -m 0755 /etc/apt/keyrings
curl -fsSL https://gr3p.github.io/rust-commander/rust-commander.gpg | sudo tee /etc/apt/keyrings/rust-commander.gpg >/dev/null
sudo tee /etc/apt/sources.list.d/rust-commander.sources >/dev/null <<'EOF'
Types: deb
URIs: https://gr3p.github.io/rust-commander
Suites: resolute
Components: main
Architectures: amd64
Signed-By: /etc/apt/keyrings/rust-commander.gpg
EOF
sudo apt update
sudo apt install rust-commander
```

Without the repository, download the `.deb` from the [Releases page](https://github.com/gr3p/rust-commander/releases/latest) and run `sudo apt install ./rust-commander_*_amd64.deb`.

**Fedora 44** (x86_64)

Add the repository once. dnf then installs Rust Commander and pulls in GTK4 and VTE.

```bash
sudo dnf config-manager addrepo --from-repofile=https://gr3p.github.io/rust-commander/rpm/rust-commander.repo
sudo dnf install rust-commander
```

Start it from the application menu, or run `rust-commander`. To remove it: `sudo pacman -R rust-commander`, `sudo apt remove rust-commander` or `sudo dnf remove rust-commander`.

Music plays through ALSA, which PipeWire and PulseAudio answer to, so it works with the sound setup you already have. The package asks for `libasound2` and, for Opus files, `libopus0`. Without them the player says so and everything else works as before.

For `.7z` and `.rar` archives, also install 7-Zip (`p7zip-full` on Ubuntu, `p7zip` on Arch) and RARLAB `rar`. `.zip` works without them.

## Usage

The panel with focus is the source, the other is the target. Press F1 for all commands and F12 for settings.

| Panels | |
| --- | --- |
| Tab | Switch panel |
| Space / Insert | Mark / mark and move on |
| Shift+Up / Shift+Down | Mark or unmark the row and move up or down |
| + / − | Mark / unmark visible files in the active panel. `*` matches any sequence and `?` one character. Patterns match the whole name, ignoring case. Folders and filtered-out marks are untouched. |
| Ctrl+B | Compare exactly one marked regular file in each panel, without falling back to the cursor |
| Ctrl+Shift+I | Image Compress: preview size savings, then create copies or replace images |
| Ctrl+Shift+B | Compare the two folders and copy selected differences in one direction |
| Ctrl+Right (left panel), Ctrl+Left (right panel) | Open the folder under the cursor in the other panel |
| Ctrl+S | Filter, plain text or wildcards such as `*.md` and `edit?.txt` |
| Ctrl+Shift+S | Search names through all subfolders, also file text, size, date, duplicates and archives |
| Ctrl+F3 to Ctrl+F6 | Sort |
| Ctrl+H | Show or hide dotfiles |
| Ctrl+U | Disk usage: count folder sizes and show a bar per row. Press again while counting to cancel, and once more to switch it off. F2 counts again |
| Ctrl+U+R | Disk usage that follows you: hold Ctrl and press U, then R (or just Ctrl+R), and every folder you open is counted, so you can follow a big folder down the tree. Ctrl+R again stops following |
| Ctrl+Shift+F1 | Thumbnail grid |
| Super+Up / Super+Down | Maximize the window / restore it, as in other GNOME windows. If your window manager already has its own binding for these keys, it handles them first |

| Files | |
| --- | --- |
| F5 / F6 | Copy / move to the other panel |
| Shift+F5 / Shift+F6 | Copy under a new name / rename |
| F7 / Shift+F7 | Make a folder / make a symbolic or hard link |
| F8 / Delete | Send to the trash |
| Ctrl+Delete / Shift+F8 | Delete for good |
| Ctrl+Shift+Delete | Overwrite once, then delete |
| Alt+Enter | Properties and permissions, and folder size |

| View and edit | |
| --- | --- |
| F3 | View text, binary, hex, or pretty JSON in UTF-8, ANSI or ASCII. Images open in their own window |
| Ctrl+E | Edit in place, with keys after GNU nano. The two lines at the bottom show the main keys (^ is Ctrl, M- is Alt), and the status line shows the line and column. Ctrl+G lists every key |
| Ctrl+F / Ctrl+B | While editing: search forward / backward. The prompt sits at the bottom, up to 20,000 matches light up as you type, and the one under the cursor shows in reverse colors. The search ignores case and finds text inside words; with no match it also ignores accents and separators, then allows a letter or two wrong. Alt+C, Alt+R and Alt+B in the prompt turn on case, regular expressions and backwards |
| Alt+F, F3 / Alt+B, Shift+F3 | While editing: the next or previous match, round the ends |
| Ctrl+R | While editing: replace in search order (Alt+B for backwards). Choose Y, N, A for all remaining matches, or Ctrl+C to stop, or pick with the arrows or Tab and press Enter. Ctrl+Z undoes All in one step. Marked text limits the replacement to that region. Only highlighting is capped at 20,000 matches |
| Ctrl+/ or Alt+G | While editing: go to a line, or "line,column" |
| Ctrl+K / Alt+6 / Ctrl+U | While editing: cut the line or the marked text (cuts in a row add up) / copy it / paste. Alt+A sets the mark, Alt+] jumps to the matching bracket |
| Alt+N / Alt+S / Alt+I | While editing: line numbers / soft wrap / auto indent |
| Ctrl+Z / Ctrl+Shift+Z | While editing: undo / redo, also Alt+U / Alt+E |
| Ctrl+Q | Quick view in the other panel, editable |
| Ctrl+Up / Ctrl+Down | Scroll the text in the quick view, while the cursor stays in the list. Ctrl+Page Up / Page Down scroll a page, Ctrl+Home jumps to the top |
| L / R | In the quick view of an image, rotate it a quarter turn left or right. Only the view turns, the file is untouched |
| F4 | Open the editor you pick in F12 |

| Music (the big player in the quick view) | |
| --- | --- |
| Ctrl+Q on a song | The song starts playing in the other panel at once, and the playlist is the music files of that folder in the order the list shows them. Ctrl+Q again folds the player into the small one, which plays on, and the quick view shows the file under the cursor (on a song the quick view closes instead). Ctrl+Shift+Q, or the cross in the player's corner, stops the music and closes the player |
| Enter on a song | Plays that song. With nothing playing it starts the big player, and the quick view opens with it. With the quick view on a song and nothing playing, the player waits for Enter |
| Tab | The keys go to the player, and Tab again hands them back to the file panel. The player is outlined while it has them |
| Space (or the media key) | Play or pause. Press it after the song has ended to play it again |
| Ctrl+Left / Ctrl+Right | Seek 5 seconds back or forward, 30 seconds with Shift. The seek bar and volume also work with the mouse |
| N / P (or the next and previous media keys) | Next and previous song. The cursor moves to it. P inside the first 3 seconds goes to the song before, later it starts the song again |
| S / R | Shuffle on or off. Repeat off, all, one. Both are remembered |
| + / − | Volume |
| M | Mute |
| Ctrl+M | Minimize the player (see below) |
| Escape | Hand the keys back to the file panel |
| Ctrl+Enter | Open In External Player: your default player opens the file and the built-in one pauses. A format the built-in player cannot read, such as WMA, says so and waits for Ctrl+Enter |

The player keys (Space, the letters, +/− and the arrows) work while the player has the keys, so Space marks files as usual while the file panel has them. The media keys work all the time.

Moving the cursor never changes the song. It changes when you press Enter on another song, when you press N or P, and when a song ends. The big player keeps the quick view pane even if the cursor goes to a text file, until you press Ctrl+Q, which folds it into the small player and shows that file, or minimize it. Closing the quick view with Escape, or turning the pane into an editor or a shell, folds it too. Only Ctrl+Shift+Q and the cross stop the music.

The cover is the one inside the file. Without one, the player looks for a picture in the folder called `cover`, `folder`, `front`, `albumart`, `album` or `poster` (jpg, png and so on), and shows it for every song there. `back`, `inlay` and `disc` pictures are skipped.

The cover is shown square and never larger than about 38 % of the window's shorter side, and it shrinks to fit when there is little room.

The visualizer plays behind the whole player and follows the sound itself. The small buttons in the top corner switch it on or off, open the cogwheel to pick a style (Bars, Wave, Radial or Ribbon), minimize the player and close it. The same choices are in F12 on the Music tab.

| Playlists from marked songs | |
| --- | --- |
| Right-click, Send and replace music in player (or Ctrl+P) | The marked songs of the panel become the playlist, in the order the list shows them, and the first one plays. With nothing marked, the song under the cursor is sent. A right-click on a row that is not marked sends only that row and leaves the marks |
| Right-click, Add to current playlist (or Ctrl+Shift+P) | The songs go last in the playlist that is playing. Songs already in it are not added twice. With nothing playing they start a playlist |

The songs go to the player that is open: the small one if the small player is up, the big one if it is. With none open they go to the big one, and the quick view opens for it (an editor or a shell in the other panel leaves no room, so the small one starts then). A picked playlist stays as it is, whatever the list shows.

| Small player | |
| --- | --- |
| Minimize button or Ctrl+M | The player folds into a bar under the list it started from, the quick view closes and both lists work as usual. The music plays on, to the end of the folder, and the cursor follows it unless you have moved it away |
| Enter on a song | Plays it in the small player, in any folder and in either panel |
| Ctrl+Q on a song | While the small player is up, a song under the cursor plays there instead of opening the quick view. Ctrl+Q on anything else is the quick view as usual |
| Tab | Left panel, right panel, small player, and round again. The small player blinks when it gets the keys, and the panel blinks when they come back |
| Ctrl+M | Jump to the small player. Ctrl+M again, with the keys in it, makes it big. In the big player Ctrl+M folds it, so Ctrl+M toggles between the two. Escape and any list key give the keys back to the list. Space, Ctrl+Left / Right, N / P (or Up / Down), R, S, + / − and M work on it while it has them |
| X or Delete | Stops the music and closes the small player, while it has the keys |
| Ctrl+Shift+Q | Stops the music and closes the player, big or small, whoever has the keys |
| Expand button | Back to the big player, in the panel you are not working in. If you are in the panel the music started from, its list shows the folder with the cursor on the song first. From the other panel nothing changes there. The X button stops the music and closes the player |

| Archives and checksums | |
| --- | --- |
| Alt+F5 | Pack the selection to `.zip`, `.7z` or `.rar` |
| Alt+F9 / Shift+Alt+F9 | Unpack into the other panel / where the archive is |
| Ctrl+Shift+F2 | Test an archive without unpacking |
| Shift+F9 | Write a `.sfv`, `.md5`, `.sha1` or `.sha256`. Enter on one checks it |
| Ctrl+Shift+F7 | Encode or decode Base64, UUE and MIME into the other panel |

| Terminal | |
| --- | --- |
| F9 | Open a terminal in the other panel at the active panel's directory. F9 again hides it without stopping it |
| Ctrl+F9 | Open another terminal |
| Alt+1 to Alt+9 | Switch between terminals |

Broken files are skipped and listed when unpacking finishes, and a missing rar volume is named. An archive is unpacked, it is not opened as a folder.

Any job that runs longer than half a second opens a progress window with a Cancel button, also while it is still counting or reading one large file, and so does reading a large archive before it is unpacked. Copying, moving and delete for good count the selection first, and the bar pulses meanwhile. Checksum files and secure delete show their progress in bytes. Delete for good refuses a folder with another disk mounted inside before anything is removed, and secure delete checks the whole selection before the first overwrite.

File writes use uniquely named temporary files. Concurrent jobs cannot write the same destination, and a copy or cross-filesystem move stops with an error if it detects that its source or destination changed. On filesystems without atomic no-replace renames (NFS, NTFS-3g and other FUSE mounts), a file is placed with a hard link and a folder replaces a freshly made empty folder, so a newly created destination is still never overwritten. If the filesystem has no hard links either, an error is returned.

Replacing a file with a folder asks separately, even after **Overwrite All**. Choose **Overwrite**, **Skip** (the default) or **Cancel**. The folder must be ready before the file is replaced. If the filesystem cannot swap the two names atomically, the operation stops and keeps the file. A move leaves skipped items in place and reports unexpected errors removing source folders.

Checksum jobs keep the selection and folder they started with, even if you switch panels. SFV verification reports malformed rows as errors. SFV lists use `./` before names starting with `;` so they are not mistaken for comments.

The built-in editor refuses to save a file with multiple hard links or a different owner, or when it cannot create a temporary file beside it. This keeps the original intact instead of falling back to a destructive in-place write. Use a separate copy to edit such a file.

## Configuration

Settings (F12) has two tabs: General, and Theme and colors. The log is written to `~/.local/state/rust-commander/rust-commander.log`.

Auto column size is on by default and fits the columns to the panel as it is resized. Size, Date and Attr are only as wide as their text, Ext shows at most four characters, and Name gets everything that is left. When a panel is too narrow for that, the columns drop out in the order Attr, Ext, Date and Size, so names keep room. Only when names alone do not fit does the list scroll sideways. Dragging a column header turns auto sizing off and keeps your widths; switch it on again in F12.

### Image Compress

Mark images with Space or Insert, or place the cursor on one image. Press **Ctrl+Shift+I** or choose **Image Compress** in F1. The preview shows the original size, compressed size, reduction and planned action for each image. Hover over a row for exact byte counts or the reason it was skipped. Move the slider left for smaller files (normal quality: 82). Below 40 the slider warns that JPEG and WebP can get visible blocks and blur. The totals cover only images that will shrink, and the total reduction is shown at the bottom left. Copies use extra disk space because you keep both versions. Enter runs OK when there is something to save and closes the dialog when there is not. The dialog remembers the quality, the format choice and Copy or Replace from the last time it was closed. It starts on Create copies until you pick Replace yourself.

JPEG and WebP use lossy compression. PNG stays lossless; the slider changes compression effort. BMP, still GIF and single-page TIFF are converted to WebP. You can also choose WebP for the whole selection. Image dimensions are preserved, as are EXIF and ICC profiles where supported. Other metadata may be lost. Animated images, multi-page TIFFs and inputs over 48 MiB are skipped.

**Create copies** is the default. Copies go beside the source as `name-compressed.ext`. If several images in the same batch would produce the same name, the next copies get `-2`, `-3` and so on. A file already on disk is never overwritten or numbered around: that copy is reported as a conflict. **Replace originals** is permanent and applies only when the format stays the same. Every compressed image is opened again and checked for the same size before it can be used, and it is written to a temporary file next to the original, then swapped in with one rename. If anything fails, the original stays untouched. A format change always creates a copy. Escape cancels pending work; files already saved remain in place. When saving is done, the same table shows the result per image: **Saved** in green, **Failed** in red with the reason on hover.

### Comparing and synchronizing

**Ctrl+Shift+B** compares the current level of both folders, including dotfiles if Ctrl+H is on. Panel text filters do not restrict this comparison. It shows names present on only one side, newer timestamps, different sizes and byte differences even when size and time match. Links are compared by target, not followed. A missing folder can be created empty. Subfolders are never scanned or copied recursively.

Select rows with Ctrl or Shift and choose **Copy left → right** or **Copy right → left**. Every selected item must exist on the source side. Type conflicts and special files cannot be copied. Existing files use the normal overwrite prompt. Synchronization never deletes unmatched items.

**Ctrl+B** compares one visible marked file per panel. UTF-8 text without NUL bytes up to 2 MiB and 30,000 lines per file is shown side by side with synchronized scrolling and aligned line numbers. `−` and `+` mark changed lines. The byte comparison reports equality or the first differing offset (starting at zero) and byte values, including end-of-file differences. Larger or binary files use just the byte comparison. Escape closes or cancels either comparison.

### Disk usage

Ctrl+U counts the folder on screen and shows how much of it each row takes. Folders are counted by the space they use on disk, as `du` does, hard links once, symbolic links never followed, and other mounts are left out and marked `<MNT>`. Sort by Size to put the big folders together. While it counts, a folder whose count is not done has a spinner in the Size column, and the bars grow as the numbers come in. A pane that shows bars counts again after Refresh (F2) and after your own copies, moves and deletes. Numbers from an earlier count stay on screen dimmed, with a `~` before the size, until the new count replaces them. Counted folders are kept in memory for ten minutes (thirty on a network disk), so a folder below one you have counted already has its numbers when you press Ctrl+U in it.

While the mode is on, the status line below the panels offers the next steps: Follow folders, Disk usage off, and Stop following once it follows. Ctrl+U+R (or Ctrl+R) makes the pane follow you: every folder you open, down or up, is counted at once, and the folders counted before show their numbers from memory while it runs. Ctrl+R again stops following and keeps the bars, Ctrl+U or Escape ends the mode. Following never starts a count on a network disk by itself, unless you chose "Always for this disk" there.

On a network disk (SMB, NFS, sshfs and other FUSE mounts) the program asks first, because every folder is a question to the server. The answer "Always for this disk" is kept in `usage_network_ok` in the config file. A count that gets no answer for ten seconds says so, and Cancel gives the window back at once. `usage_apparent = true` in the config counts file lengths instead of space on disk.

### Themes

If settings can’t be saved, changes remain active in the current window. On startup, Rust Commander tries to back up invalid settings as `config.toml.bad` and recover valid entries. It won’t overwrite a damaged file without a matching backup. Hover over the status line to read long messages in full.

The theme is the base for fonts and colors. The Theme dropdown starts with `omarchy`, the default, then the built-in themes, then any theme under `~/.config/omarchy/themes` or `/usr/share/omarchy/themes` (a user theme with the same name wins). Picking one saves it to `config.toml` and to `~/.config/rust-commander/active-theme`. Adding a built-in theme is one entry in `src/theme.rs`.

Under Colors you can override the background color, the cursor color, the cursor text color (the text on the cursor bar only) and the mark color (files marked with Space). Each has a Reset that hands it back to the theme. Your own colors stay when you switch theme; a dialog says so and lets you drop them.

### Music

The player needs no setup. To play through a particular sound card, name its ALSA device in `RUST_COMMANDER_AUDIO_DEVICE`, for example `plughw:1,0` (see `aplay -L`). It starts at 80 % volume, which is a gentle level on the curve the volume follows, and the volume is not saved between runs. Shuffle, repeat, and the visualizer's on/off and style are saved in `config.toml` (`player_shuffle`, `player_repeat`, `player_visual_on`, `player_visual`).

### Omarchy

With `omarchy` selected the window reads `~/.local/state/omarchy/current/theme/colors.toml` (the same names, aliases and light/dark mode as `omarchy-theme-color`) and restyles by itself when `omarchy theme set` rewrites `current/theme.name`. No hook is needed. It also follows:

- `current/theme/shell.toml`: selected and hover row fills (`[controls]`), the active pane border (`[hyprland] active-border`), font size (`[font] base-size`) and padding (`[spacing]`).
- Hyprland's `decoration:rounding` for corner radius, and the `monospace` fontconfig alias that `omarchy font set` writes.
- `current/theme/icons.theme` through the "Omarchy (follows theme)" icon pack.

`omarchy/theme-set` is an optional hook that only sends SIGUSR1 to force a reload.

## Build from source

Install the build dependencies. Omarchy is Arch-based and needs no extra packages.

```bash
# Ubuntu / Debian
sudo apt install build-essential pkg-config libgtk-4-dev libvte-2.91-gtk4-dev

# Arch / Omarchy
sudo pacman -S --needed base-devel pkgconf gtk4 vte4

# Fedora
sudo dnf install cargo rust pkgconf-pkg-config gcc gtk4-devel vte291-gtk4-devel
```

```bash
cargo run --release
```

The music player needs nothing extra to build: it loads ALSA and libopus when it first plays. If `cargo build` fails on `vte-2.91-gtk4`, install the VTE GTK4 package from the commands above. Packing `.7z` and `.rar` needs 7-Zip and RARLAB `rar` (`unrar` does not pack). The `.desktop` file is in `data/rust-commander.desktop`.

See [CONTRIBUTING.md](CONTRIBUTING.md) for how to test a change.

## License

[MIT](LICENSE)

The music player builds on [Symphonia](https://github.com/pdeljanov/Symphonia) (MPL-2.0, used unchanged, source on crates.io and at that link), which decodes mp3, flac, ogg vorbis, wav, aac, m4a and aiff. At run time it loads ALSA (LGPL-2.1) and libopus (BSD-3-Clause) from your system, so neither is part of the binary.
