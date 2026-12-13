# Changelog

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
