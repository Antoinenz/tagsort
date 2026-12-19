# Changelog

## [0.4.0] - 2026-12-20

- **Skip folders…** next to the scan options leaves chosen subfolders out of the scan: pick a folder (it and everything inside it are skipped), or type a name such as `Extras` to skip every folder with that name. Kept between launches.

## [0.3.3] - 2026-12-14

- macOS: Cmd+C, Cmd+V, Cmd+X and Cmd+A work in text boxes again (the Edit menu used to take those keys without passing them on).
- Update and Restart opens the new version reliably on macOS; before, the app sometimes stayed closed after updating.

## [0.3.2] - 2026-12-14

- macOS: the Dock shows Tagsort's own icon instead of a generic one while it runs.

## [0.3.1] - 2026-12-14

- ffprobe is found when Tagsort is opened from the Finder (Homebrew and other usual install folders are searched, not only PATH).

## 0.3.0 (2026-12-14)

### Added
- Installers: a disk image for macOS, a Windows installer (installs for your user only, no administrator prompt; Start menu entry, optional desktop shortcut, uninstaller) and `.deb` packages for Linux.
- Built-in updater: checks GitHub once a day (or from **Check for Updates…**), shows what's new, then downloads, installs and restarts in one click. Every download is checked against a signed list of checksums, so a damaged or tampered file is refused. Automatic checks can be turned off, and a version can be skipped.
- `tagsort --update` updates from the command line.

### Changed
- The repository is now public.

## 0.2.0 (2026-12-14)

### Added
- App icon (Icon Composer, with Liquid Glass on macOS 26+), also on the Windows .exe and the window on Linux.
- Menus: the native menu bar on macOS (File, Edit, View, Sort, Window, Help, with shortcuts such as ⌘O, ⌘R, ⌘1/⌘2, ⌘F, ⌘↩) and a menu bar in the window on Windows and Linux (Ctrl shortcuts).
- The last run is written to an undo journal on disk, file by file: it can be undone after quitting the app, a crash or a dropped network share. Files that could not be put back stay in the journal to retry.

### Changed
- Copies (and moves between drives or shares) are written under a hidden temporary name and renamed into place when complete, so a dropped connection never leaves a half file under the real name. They keep the original modified date.
- Undo runs in the background with a progress bar.
- Only tags are read (no duration scan, no cover art), so scanning a network share fetches much less of each file.

## 0.1.0 (2026-12-14)

First release.

### Added
- Reads metadata from embedded tags (mp3, m4a, flac, ogg, opus, wav, mp4…), from `ffprobe` for other containers (mkv, webm, avi…), from yt-dlp `.info.json` files and from file names (`Artist - Title [id]`).
- Sorts files into folders by artist, album artist, uploader, album, genre or year, with up to two fallbacks and an optional subfolder level.
- Only sorts a group when it has at least N files and/or a folder with its name already exists (matched without regard to case); any group can be ticked or unticked by hand.
- Files with no value stay put or go to a folder of your choice.
- Destination in the scanned folder or elsewhere; move or copy; on a name clash add " (2)" or skip.
- Same-name files (thumbnails, subtitles, `.info.json`) move with their media file.
- Undo of the last run, which also removes the folders it created.
- Files tab with every file's details and where it will go; settings remembered between runs.
