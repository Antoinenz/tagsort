# Tagsort

A small desktop app (macOS, Windows, Linux) that reads the metadata of the media files in a folder and sorts them into subfolders.

## Run

```sh
cargo run --release              # or: cargo run --release -- /path/to/folder
```

ffmpeg's `ffprobe` on the PATH is optional. With it, tags in mkv, webm, avi and similar files are read too.

## What it reads

1. Embedded tags (mp3, m4a, flac, ogg, opus, wav, mp4…): title, artist, album artist, album, genre, year.
2. `ffprobe`, for containers the tag reader does not handle.
3. yt-dlp `.info.json` files next to the media: uploader/channel, title, year.
4. The file name, `Artist - Title [id]`, when nothing else has a value.

## Rules

- Sort by artist, album artist, uploader, album, genre or year, with up to two fallbacks (e.g. artist, else uploader), and an optional subfolder (e.g. album).
- Only sort a group when it has at least N files, and/or when a folder with that name already exists (matched without regard to case).
- Untick or tick any group by hand.
- Files with no value stay put or go to a folder like `_Unknown`.
- Destination is the scanned folder or another one; move or copy; on a name clash add " (2)" or skip.
- Files with the same name (thumbnail, subtitles, `.info.json`) move with their media file.
- "Undo last run" puts everything back and removes the folders it created.

Settings are remembered between runs.
