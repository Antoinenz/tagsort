<div align="center">

<img src="assets/icon-256.png" width="112" height="112" alt="Tagsort icon" />

# Tagsort

**A small desktop app, written in Rust, that sorts media files into folders by their metadata.**

Choose a folder and it reads each file's artist, uploader, album, etc. Then pick the rules and it moves the files into subfolders. Undo is one click.

<br>

<img src="docs/screenshots/main.png" width="760" alt="Tagsort main window" />

</div>

## Features

- **Reads metadata from**: embedded tags (mp3, m4a, flac, ogg, opus, wav, mp4…), `ffprobe` for mkv, webm, avi and similar files, yt-dlp `.info.json` files, and the file name (`Artist - Title [id]`)
- **Sort by**: artist, album artist, uploader, album, genre or year, with fallbacks (e.g. artist, else uploader) and an optional subfolder (e.g. album)
- **Only when it makes sense**: sort a group only when it has at least N files and/or its folder already exists (matched without regard to case); tick or untick any group by hand
- **Main artist only**: "X feat. Y" goes into X's folder
- **Keeps files together**: thumbnails, subtitles and `.info.json` move with their media file
- **Safe**: preview of every move, " (2)" or skip on name clashes, move or copy; the last run is journalled to disk as it goes, so it can be undone even after a crash or a dropped network share
- **Good on network shares**: reads only the tags, copies under a temporary name and renames it into place, keeps modified dates
- **Cross-platform**: native menu bar on macOS, in-window menus with Ctrl shortcuts on Windows and Linux

## Installation

Download the latest build from the [Releases](https://github.com/Antoinenz/tagsort/releases/latest) page.

| Platform | Installer | Portable |
|----------|-----------|----------|
| macOS (Apple silicon and Intel) | `Tagsort-macos-universal.dmg` | `Tagsort-macos-universal.zip` |
| Windows | `tagsort-setup-windows-x86_64.exe` | `tagsort-windows-x86_64.zip` |
| Linux | `tagsort_<version>_amd64.deb` / `_arm64.deb` | `tagsort-linux-x86_64.tar.gz` / `-aarch64` |

Tagsort keeps itself up to date: it checks for a new release once a day and updates in one click (Tagsort → **Check for Updates…** on macOS, **Help** elsewhere). Updates are verified against a signed checksum list before they are installed. Installs from the `.deb` are updated with the next `.deb` instead.

The macOS app is not notarized: the first time, right-click it and choose **Open**, or run `xattr -dr com.apple.quarantine /Applications/Tagsort.app`. Put it in Applications (or any folder you can write to) so it can update itself.

Optional: install ffmpeg (`brew install ffmpeg`, `winget install ffmpeg`, `apt install ffmpeg`) so `ffprobe` can read tags from video containers.

To build from source: `cargo run --release -- /path/to/folder` (the folder argument is optional).

## Usage

1. Choose a folder (tick **Include subfolders** to scan deeper; **Skip folders…** leaves some of them out, by path or by name).
2. Set the rules on the left. The **Folders** tab shows which groups will be sorted and why; **Files** shows every file's details and where it goes.
3. Click **Move N files** (⌘↩ / Ctrl+Enter). **Undo last run** (Sort menu) puts everything back, even after restarting the app.

## License

[MIT](LICENSE) © Antoine Rossi
