//! Reading metadata from media files: embedded tags (lofty), ffprobe as a
//! fallback for containers lofty does not read, yt-dlp `.info.json` sidecars,
//! and finally the file name ("Artist - Title").

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use lofty::file::TaggedFileExt;
use lofty::prelude::{Accessor, ItemKey};

pub const MEDIA_EXTS: &[&str] = &[
    "mp3", "m4a", "m4b", "aac", "flac", "ogg", "oga", "opus", "wav", "aiff", "aif", "wma", "ape",
    "wv", "mpc", "alac", "mp4", "m4v", "mkv", "webm", "mov", "avi", "wmv", "flv", "ts",
];

#[derive(Clone, Debug, Default)]
pub struct FileMeta {
    pub path: PathBuf,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album_artist: Option<String>,
    pub album: Option<String>,
    pub genre: Option<String>,
    pub year: Option<String>,
    pub uploader: Option<String>,
    /// Where the metadata came from, e.g. "tags + info.json".
    pub sources: Vec<&'static str>,
    /// Files next to this one with the same stem (thumbnail, subtitles, info.json).
    pub companions: Vec<PathBuf>,
}

impl FileMeta {
    pub fn file_name(&self) -> String {
        self.path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    }
}

pub fn is_media(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| MEDIA_EXTS.contains(&e.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

/// Where ffprobe is. Apps opened from the Finder do not get the shell's PATH,
/// so the usual install folders are searched too.
fn ffprobe_path() -> &'static std::path::Path {
    static P: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    P.get_or_init(|| {
        let file = if cfg!(windows) {
            "ffprobe.exe"
        } else {
            "ffprobe"
        };
        let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
            .map(|p| std::env::split_paths(&p).collect())
            .unwrap_or_default();
        for d in [
            "/opt/homebrew/bin",
            "/usr/local/bin",
            "/opt/local/bin",
            "/usr/bin",
            "/snap/bin",
        ] {
            dirs.push(d.into());
        }
        if let Some(h) = dirs::home_dir() {
            dirs.push(h.join(".local").join("bin"));
            dirs.push(h.join("scoop").join("shims"));
            dirs.push(h.join("AppData/Local/Microsoft/WinGet/Links"));
        }
        dirs.into_iter()
            .map(|d| d.join(file))
            .find(|p| p.is_file())
            .unwrap_or_else(|| PathBuf::from(file))
    })
}

pub fn ffprobe_available() -> bool {
    Command::new(ffprobe_path())
        .arg("-version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Lists media files (optionally recursive) and attaches companions.
/// Folders left out of a scan. An entry with a path separator is a folder (and
/// everything under it); a bare name skips every folder with that name.
#[derive(Default)]
pub struct Exclude {
    paths: Vec<PathBuf>,
    names: Vec<String>,
}

impl Exclude {
    pub fn new(entries: &[String]) -> Self {
        let mut ex = Exclude::default();
        for e in entries.iter().map(|e| e.trim()).filter(|e| !e.is_empty()) {
            if e.contains('/') || e.contains('\\') {
                ex.paths
                    .push(PathBuf::from(e.trim_end_matches(['/', '\\'])));
            } else {
                ex.names.push(e.to_lowercase());
            }
        }
        ex
    }

    pub fn skips(&self, dir: &Path) -> bool {
        if self.paths.iter().any(|p| dir.starts_with(p)) {
            return true;
        }
        let name = dir
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        self.names.contains(&name)
    }
}

pub fn list_media(root: &Path, recursive: bool, exclude: &Exclude) -> Vec<(PathBuf, Vec<PathBuf>)> {
    let mut out = Vec::new();
    let mut dirs = vec![root.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        let mut files = Vec::new();
        for entry in rd.flatten() {
            let p = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            match entry.file_type() {
                Ok(t) if t.is_dir() => {
                    if recursive && !exclude.skips(&p) {
                        dirs.push(p);
                    }
                }
                Ok(t) if t.is_file() => files.push(p),
                _ => {}
            }
        }
        files.sort();
        let media: Vec<&PathBuf> = files.iter().filter(|p| is_media(p)).collect();
        for m in &media {
            let stem = m
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let prefix = format!("{stem}.");
            let companions = files
                .iter()
                .filter(|f| f != m && !is_media(f))
                .filter(|f| {
                    f.file_name()
                        .map(|n| n.to_string_lossy().starts_with(&prefix))
                        .unwrap_or(false)
                })
                .cloned()
                .collect();
            out.push(((*m).clone(), companions));
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn clean(s: impl AsRef<str>) -> Option<String> {
    let s = s.as_ref().trim();
    if s.is_empty() {
        None
    } else {
        Some(s.to_string())
    }
}

fn fill(slot: &mut Option<String>, v: Option<String>) -> bool {
    if slot.is_none()
        && let Some(v) = v
    {
        *slot = Some(v);
        return true;
    }
    false
}

pub fn read(
    path: &Path,
    companions: Vec<PathBuf>,
    use_ffprobe: bool,
    from_filename: bool,
) -> FileMeta {
    let mut m = FileMeta {
        path: path.to_path_buf(),
        companions,
        ..Default::default()
    };

    // 1. Embedded tags.
    // Tags only: no duration/bitrate scan and no cover art, so little of each
    // file has to come over the network on a share.
    let opts = lofty::config::ParseOptions::new()
        .read_properties(false)
        .read_cover_art(false);
    if let Ok(tagged) = lofty::probe::Probe::open(path).and_then(|p| p.options(opts).read())
        && let Some(tag) = tagged.primary_tag().or_else(|| tagged.first_tag())
    {
        let mut any = false;
        any |= fill(&mut m.title, tag.title().and_then(clean));
        any |= fill(&mut m.artist, tag.artist().and_then(clean));
        any |= fill(&mut m.album, tag.album().and_then(clean));
        any |= fill(&mut m.genre, tag.genre().and_then(clean));
        any |= fill(
            &mut m.album_artist,
            tag.get_string(ItemKey::AlbumArtist).and_then(clean),
        );
        let year = tag
            .get_string(ItemKey::Year)
            .or_else(|| tag.get_string(ItemKey::RecordingDate))
            .or_else(|| tag.get_string(ItemKey::ReleaseDate))
            .and_then(|y| clean(y.chars().take(4).collect::<String>()));
        any |= fill(&mut m.year, year);
        if any {
            m.sources.push("tags");
        }
    }

    // 2. ffprobe for what lofty could not read (mkv, webm, avi...).
    if use_ffprobe
        && m.title.is_none()
        && m.artist.is_none()
        && let Some(tags) = ffprobe_tags(path)
    {
        let get = |k: &str| tags.get(k).and_then(clean);
        let mut any = false;
        any |= fill(&mut m.title, get("title"));
        any |= fill(&mut m.artist, get("artist").or_else(|| get("author")));
        any |= fill(&mut m.album_artist, get("album_artist"));
        any |= fill(&mut m.album, get("album"));
        any |= fill(&mut m.genre, get("genre"));
        any |= fill(
            &mut m.year,
            get("date")
                .or_else(|| get("year"))
                .map(|y| y.chars().take(4).collect()),
        );
        if any {
            m.sources.push("ffprobe");
        }
    }

    // 3. yt-dlp .info.json sidecar.
    if let Some(info) = m
        .companions
        .iter()
        .find(|c| c.to_string_lossy().ends_with(".info.json"))
        .and_then(|p| fs::read(p).ok())
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
    {
        let s = |k: &str| info.get(k).and_then(|v| v.as_str()).and_then(clean);
        let mut any = false;
        any |= fill(&mut m.uploader, s("uploader").or_else(|| s("channel")));
        any |= fill(&mut m.title, s("track").or_else(|| s("title")));
        any |= fill(&mut m.artist, s("artist").or_else(|| s("creator")));
        any |= fill(&mut m.album, s("album"));
        any |= fill(
            &mut m.year,
            info.get("release_year")
                .and_then(|v| v.as_u64())
                .map(|y| y.to_string())
                .or_else(|| s("upload_date").map(|d| d.chars().take(4).collect())),
        );
        if any {
            m.sources.push("info.json");
        }
    }

    // 4. File name, "Artist - Title [id]".
    if from_filename && (m.artist.is_none() || m.title.is_none()) {
        let stem = path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let stem = strip_bracket_suffix(&stem);
        let mut any = false;
        if let Some((a, t)) = stem.split_once(" - ") {
            any |= fill(&mut m.artist, clean(a));
            any |= fill(&mut m.title, clean(t));
        } else {
            any |= fill(&mut m.title, clean(stem));
        }
        if any {
            m.sources.push("filename");
        }
    }

    m
}

/// Removes a trailing " [abc123]" (yt-dlp video id) from a file stem.
fn strip_bracket_suffix(s: &str) -> &str {
    let t = s.trim_end();
    if t.ends_with(']')
        && let Some(i) = t.rfind(" [")
    {
        return &t[..i];
    }
    t
}

fn ffprobe_tags(path: &Path) -> Option<HashMap<String, String>> {
    let out = Command::new(ffprobe_path())
        .args(["-v", "quiet", "-print_format", "json", "-show_format"])
        .arg(path)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    let tags = v.get("format")?.get("tags")?.as_object()?;
    Some(
        tags.iter()
            .filter_map(|(k, v)| v.as_str().map(|s| (k.to_ascii_lowercase(), s.to_string())))
            .collect(),
    )
}

#[cfg(test)]
mod exclude_tests {
    use super::*;

    #[test]
    fn skips_paths_and_names() {
        let root = std::env::temp_dir().join(format!("tagsort-ex-{}", std::process::id()));
        for d in ["a", "a/deep", "Extras", "b", "b/extras", "c"] {
            fs::create_dir_all(root.join(d)).unwrap();
            fs::write(root.join(d).join("x.mp3"), b"").unwrap();
        }
        let a = root.join("a").to_string_lossy().into_owned();
        let ex = Exclude::new(&[a, "extras".into(), "  ".into()]);
        let mut got: Vec<String> = list_media(&root, true, &ex)
            .into_iter()
            .map(|(p, _)| {
                p.parent()
                    .unwrap()
                    .strip_prefix(&root)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        got.sort();
        assert_eq!(got, ["b", "c"]);
        assert_eq!(list_media(&root, true, &Exclude::default()).len(), 6);
        fs::remove_dir_all(&root).unwrap();
    }
}
