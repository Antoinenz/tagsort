//! Turning metadata + rules into a list of moves, applying them, and undoing them.

use std::collections::HashMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde::{Deserialize, Serialize};

use crate::meta::FileMeta;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Field {
    None,
    Artist,
    AlbumArtist,
    Uploader,
    Album,
    Genre,
    Year,
}

impl Field {
    pub const ALL: [Field; 7] = [
        Field::None,
        Field::Artist,
        Field::AlbumArtist,
        Field::Uploader,
        Field::Album,
        Field::Genre,
        Field::Year,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Field::None => "(none)",
            Field::Artist => "Artist",
            Field::AlbumArtist => "Album artist",
            Field::Uploader => "Uploader / channel",
            Field::Album => "Album",
            Field::Genre => "Genre",
            Field::Year => "Year",
        }
    }

    pub fn get(self, m: &FileMeta) -> Option<&str> {
        match self {
            Field::None => None,
            Field::Artist => m.artist.as_deref(),
            Field::AlbumArtist => m.album_artist.as_deref(),
            Field::Uploader => m.uploader.as_deref(),
            Field::Album => m.album.as_deref(),
            Field::Genre => m.genre.as_deref(),
            Field::Year => m.year.as_deref(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Combine {
    Any,
    All,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    Move,
    Copy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Conflict {
    Skip,
    Rename,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rules {
    pub field: Field,
    pub fallback: Field,
    pub second_fallback: Field,
    pub first_artist_only: bool,
    pub subfolder: Field,
    pub dest_is_source: bool,
    pub dest: String,
    pub use_min_count: bool,
    pub min_count: usize,
    pub use_existing: bool,
    pub combine: Combine,
    pub unknown_to_folder: bool,
    pub unknown_name: String,
    pub action: Action,
    pub conflict: Conflict,
    pub companions: bool,
}

impl Default for Rules {
    fn default() -> Self {
        Rules {
            field: Field::Artist,
            fallback: Field::Uploader,
            second_fallback: Field::None,
            first_artist_only: true,
            subfolder: Field::None,
            dest_is_source: true,
            dest: String::new(),
            use_min_count: true,
            min_count: 3,
            use_existing: true,
            combine: Combine::Any,
            unknown_to_folder: false,
            unknown_name: "_Unknown".into(),
            action: Action::Move,
            conflict: Conflict::Rename,
            companions: true,
        }
    }
}

#[derive(Clone, Debug)]
pub enum Status {
    Sort(String),
    Hold(String),
}

#[derive(Clone, Debug)]
pub struct Group {
    pub key: String,
    pub folder: String,
    pub files: Vec<usize>,
    pub exists: bool,
    pub status: Status,
    /// Final decision after the user's per-group override.
    pub enabled: bool,
    pub unknown: bool,
}

#[derive(Clone, Debug)]
pub struct Op {
    pub src: PathBuf,
    pub dst: PathBuf,
    pub companions: Vec<(PathBuf, PathBuf)>,
}

#[derive(Default)]
pub struct Plan {
    pub dest_root: PathBuf,
    pub groups: Vec<Group>,
    pub ops: Vec<Op>,
    /// Per file (index into metas): the folder it will go to, relative to dest_root.
    pub target: Vec<Option<String>>,
}

/// Only separators that are never part of a real name ("AC/DC", "Simon & Garfunkel"
/// and "Tyler, The Creator" must stay whole).
const SPLITTERS: &[&str] = &[
    " feat. ",
    " feat ",
    " Feat. ",
    " Feat ",
    " ft. ",
    " Ft. ",
    " ft ",
    " featuring ",
    " Featuring ",
    " (feat",
    " (ft",
    ";",
    " / ",
    "\u{0}",
];

pub fn primary_artist(s: &str) -> &str {
    let mut end = s.len();
    for sp in SPLITTERS {
        if let Some(i) = s.find(sp)
            && i > 0
            && i < end
        {
            end = i;
        }
    }
    s[..end].trim()
}

pub fn sanitize(s: &str) -> String {
    let mut out: String = s
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    out = out.trim().trim_end_matches(['.', ' ']).to_string();
    if out.chars().count() > 120 {
        out = out
            .chars()
            .take(120)
            .collect::<String>()
            .trim_end()
            .to_string();
    }
    if out.is_empty() || out == "." || out == ".." {
        out = "_".into();
    }
    out
}

fn group_value(m: &FileMeta, r: &Rules) -> Option<String> {
    let v = [r.field, r.fallback, r.second_fallback]
        .into_iter()
        .find_map(|f| f.get(m).map(|v| (f, v)))?;
    let s = match v.0 {
        Field::Artist | Field::AlbumArtist | Field::Uploader if r.first_artist_only => {
            primary_artist(v.1)
        }
        _ => v.1,
    };
    let s = s.trim();
    (!s.is_empty()).then(|| s.to_string())
}

pub fn dest_root(source: &Path, r: &Rules) -> PathBuf {
    if r.dest_is_source || r.dest.trim().is_empty() {
        source.to_path_buf()
    } else {
        PathBuf::from(r.dest.trim())
    }
}

/// Existing subfolder names in `dir`, keyed by lowercase name.
fn existing_dirs(dir: &Path) -> HashMap<String, String> {
    let mut map = HashMap::new();
    if let Ok(rd) = fs::read_dir(dir) {
        for e in rd.flatten() {
            if e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                let n = e.file_name().to_string_lossy().into_owned();
                map.insert(n.to_lowercase(), n);
            }
        }
    }
    map
}

pub fn build(
    metas: &[FileMeta],
    source: &Path,
    r: &Rules,
    overrides: &HashMap<String, bool>,
) -> Plan {
    let root = dest_root(source, r);
    let existing = existing_dirs(&root);

    // Group case-insensitively, remembering every spelling.
    let mut order: Vec<String> = Vec::new();
    let mut members: HashMap<String, (Vec<usize>, HashMap<String, usize>)> = HashMap::new();
    let mut unknown: Vec<usize> = Vec::new();
    for (i, m) in metas.iter().enumerate() {
        match group_value(m, r) {
            Some(v) => {
                let key = sanitize(&v).to_lowercase();
                let e = members.entry(key.clone()).or_insert_with(|| {
                    order.push(key.clone());
                    (Vec::new(), HashMap::new())
                });
                e.0.push(i);
                *e.1.entry(v).or_default() += 1;
            }
            None => unknown.push(i),
        }
    }

    let mut groups = Vec::new();
    for key in order {
        let (files, spellings) = members.remove(&key).unwrap();
        let exists = existing.get(&key);
        let folder = match exists {
            Some(name) => name.clone(),
            None => {
                let best = spellings
                    .iter()
                    .max_by(|a, b| a.1.cmp(b.1).then_with(|| b.0.cmp(a.0)))
                    .map(|(s, _)| s.as_str())
                    .unwrap_or("_");
                sanitize(best)
            }
        };
        let n = files.len();
        let count_ok = n >= r.min_count.max(1);
        let mut checks: Vec<(bool, String)> = Vec::new();
        if r.use_min_count {
            checks.push((
                count_ok,
                if count_ok {
                    format!("{n} files (≥ {})", r.min_count)
                } else {
                    format!("only {n} of {}", r.min_count)
                },
            ));
        }
        if r.use_existing {
            checks.push((
                exists.is_some(),
                if exists.is_some() {
                    "folder exists".into()
                } else {
                    "no folder yet".into()
                },
            ));
        }
        let ok = if checks.is_empty() {
            true
        } else if r.combine == Combine::Any {
            checks.iter().any(|c| c.0)
        } else {
            checks.iter().all(|c| c.0)
        };
        let status = if checks.is_empty() {
            Status::Sort("no conditions".into())
        } else if ok {
            Status::Sort(
                checks
                    .iter()
                    .filter(|c| c.0)
                    .map(|c| c.1.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
            )
        } else {
            Status::Hold(
                checks
                    .iter()
                    .filter(|c| !c.0)
                    .map(|c| c.1.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
            )
        };
        let enabled = overrides.get(&key).copied().unwrap_or(ok);
        groups.push(Group {
            key,
            folder,
            files,
            exists: exists.is_some(),
            status,
            enabled,
            unknown: false,
        });
    }
    groups.sort_by(|a, b| {
        b.files
            .len()
            .cmp(&a.files.len())
            .then_with(|| a.key.cmp(&b.key))
    });

    if !unknown.is_empty() {
        let name = sanitize(if r.unknown_name.trim().is_empty() {
            "_Unknown"
        } else {
            &r.unknown_name
        });
        let key = "\u{0}unknown".to_string();
        let enabled = overrides.get(&key).copied().unwrap_or(r.unknown_to_folder);
        groups.push(Group {
            key,
            exists: existing.contains_key(&name.to_lowercase()),
            folder: name,
            files: unknown,
            status: if r.unknown_to_folder {
                Status::Sort("no value for the sort field".into())
            } else {
                Status::Hold("no value for the sort field".into())
            },
            enabled,
            unknown: true,
        });
    }

    // Turn enabled groups into ops.
    let mut ops = Vec::new();
    let mut target = vec![None; metas.len()];
    for g in &groups {
        if !g.enabled {
            continue;
        }
        for &i in &g.files {
            let m = &metas[i];
            let mut rel = PathBuf::from(&g.folder);
            if !g.unknown
                && let Some(sub) = r.subfolder.get(m)
            {
                let sub = if r.first_artist_only
                    && matches!(
                        r.subfolder,
                        Field::Artist | Field::AlbumArtist | Field::Uploader
                    ) {
                    primary_artist(sub)
                } else {
                    sub
                };
                rel.push(sanitize(sub));
            }
            let dir = root.join(&rel);
            target[i] = Some(rel.to_string_lossy().into_owned());
            if m.path.parent() == Some(dir.as_path()) {
                continue; // already where it belongs
            }
            let dst = dir.join(m.path.file_name().unwrap());
            let companions = if r.companions {
                m.companions
                    .iter()
                    .map(|c| (c.clone(), dir.join(c.file_name().unwrap())))
                    .collect()
            } else {
                Vec::new()
            };
            ops.push(Op {
                src: m.path.clone(),
                dst,
                companions,
            });
        }
    }

    Plan {
        dest_root: root,
        groups,
        ops,
        target,
    }
}

// ---------------------------------------------------------------- applying

#[derive(Default, Debug, Clone, Serialize, Deserialize)]
pub struct Undo {
    pub action: Option<Action>,
    /// (original, new) for moves; (original, copy) for copies.
    pub done: Vec<(PathBuf, PathBuf)>,
    pub created_dirs: Vec<PathBuf>,
}

/// One line of the undo journal. The journal is written as the run goes, one
/// line per file, so a crash or a dropped network share can still be undone.
#[derive(Serialize, Deserialize)]
enum Entry {
    Start(Action),
    Dir(PathBuf),
    Done(PathBuf, PathBuf),
}

/// Where the journal of the last run lives.
pub fn journal_path() -> Option<PathBuf> {
    dirs::data_dir().map(|d| d.join("Tagsort").join("last-run.jsonl"))
}

struct Journal(Option<fs::File>);

impl Journal {
    fn create(path: Option<&Path>, action: Action) -> Self {
        let file = path.and_then(|p| {
            fs::create_dir_all(p.parent()?).ok()?;
            fs::File::create(p).ok()
        });
        let mut j = Journal(file);
        j.write(&Entry::Start(action));
        j
    }

    fn write(&mut self, e: &Entry) {
        if let Some(f) = &mut self.0 {
            let mut line = serde_json::to_vec(e).unwrap_or_default();
            line.push(b'\n');
            // Unbuffered: each line reaches the disk before the next file is touched.
            let _ = f.write_all(&line);
        }
    }
}

/// Reads a journal back. Lines cut short by a crash are ignored.
pub fn load_journal(path: &Path) -> Option<Undo> {
    let text = fs::read_to_string(path).ok()?;
    let mut u = Undo::default();
    for line in text.lines() {
        match serde_json::from_str::<Entry>(line) {
            Ok(Entry::Start(a)) => u.action = Some(a),
            Ok(Entry::Dir(d)) => u.created_dirs.push(d),
            Ok(Entry::Done(a, b)) => u.done.push((a, b)),
            Err(_) => {}
        }
    }
    (u.action.is_some() && !u.done.is_empty()).then_some(u)
}

/// Rewrites the journal to hold `u` (what is left to undo), or removes it.
pub fn save_journal(path: &Path, u: &Undo) {
    if u.done.is_empty() {
        let _ = fs::remove_file(path);
        return;
    }
    let mut j = Journal::create(Some(path), u.action.unwrap_or(Action::Move));
    for d in &u.created_dirs {
        j.write(&Entry::Dir(d.clone()));
    }
    for (a, b) in &u.done {
        j.write(&Entry::Done(a.clone(), b.clone()));
    }
}

pub struct Outcome {
    pub undo: Undo,
    pub files: usize,
    pub skipped: usize,
    pub errors: Vec<String>,
}

/// Copies under a hidden temporary name and renames it into place once the copy
/// is complete, so a dropped connection never leaves a half file under the real
/// name. Keeps the modified time.
fn copy_file(src: &Path, dst: &Path) -> io::Result<()> {
    let name = dst.file_name().unwrap_or_default().to_string_lossy();
    let tmp = dst.with_file_name(format!(".{name}.tagsort-part"));
    let result = (|| {
        fs::copy(src, &tmp)?;
        if let Ok(modified) = fs::metadata(src).and_then(|m| m.modified()) {
            let f = fs::OpenOptions::new().write(true).open(&tmp)?;
            let _ = f.set_modified(modified);
        }
        if dst.exists() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "destination appeared during the copy",
            ));
        }
        fs::rename(&tmp, dst)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

fn move_file(src: &Path, dst: &Path) -> io::Result<()> {
    match fs::rename(src, dst) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Err(e),
        Err(_) => {
            // Usually a different drive or share: copy, then delete the original.
            copy_file(src, dst)?;
            fs::remove_file(src)
        }
    }
}

fn ensure_dir(dir: &Path, undo: &mut Undo, journal: &mut Journal) -> io::Result<()> {
    let mut missing = Vec::new();
    let mut d = Some(dir);
    while let Some(p) = d {
        if p.exists() {
            break;
        }
        missing.push(p.to_path_buf());
        d = p.parent();
    }
    fs::create_dir_all(dir)?;
    missing.reverse();
    for m in missing {
        journal.write(&Entry::Dir(m.clone()));
        undo.created_dirs.push(m);
    }
    Ok(())
}

/// "name (2).ext", keeping companions' suffixes ("name (2).info.json").
fn free_name(dst: &Path) -> Option<(PathBuf, String)> {
    let dir = dst.parent()?;
    let stem = dst.file_stem()?.to_string_lossy().into_owned();
    let ext = dst
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    (2..10_000).find_map(|n| {
        let new_stem = format!("{stem} ({n})");
        let p = dir.join(format!("{new_stem}{ext}"));
        (!p.exists()).then_some((p, new_stem))
    })
}

pub fn apply(
    ops: &[Op],
    action: Action,
    conflict: Conflict,
    progress: &Arc<AtomicUsize>,
    journal: Option<&Path>,
) -> Outcome {
    let mut journal = Journal::create(journal, action);
    let mut out = Outcome {
        undo: Undo {
            action: Some(action),
            ..Default::default()
        },
        files: 0,
        skipped: 0,
        errors: Vec::new(),
    };
    for op in ops {
        progress.fetch_add(1, Ordering::Relaxed);
        let dir = op.dst.parent().unwrap();
        if let Err(e) = ensure_dir(dir, &mut out.undo, &mut journal) {
            out.errors.push(format!("{}: {e}", dir.display()));
            continue;
        }
        let old_stem = op
            .src
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let (dst, new_stem) = if op.dst.exists() {
            match conflict {
                Conflict::Skip => {
                    out.skipped += 1;
                    continue;
                }
                Conflict::Rename => match free_name(&op.dst) {
                    Some((p, s)) => (p, Some(s)),
                    None => {
                        out.errors
                            .push(format!("{}: no free name", op.dst.display()));
                        continue;
                    }
                },
            }
        } else {
            (op.dst.clone(), None)
        };
        let mut pairs = vec![(op.src.clone(), dst)];
        for (c_src, c_dst) in &op.companions {
            let c_dst = match &new_stem {
                Some(s) => {
                    let name = c_src.file_name().unwrap().to_string_lossy().into_owned();
                    let rest = name.strip_prefix(&old_stem).unwrap_or(&name);
                    c_dst.with_file_name(format!("{s}{rest}"))
                }
                None => c_dst.clone(),
            };
            if c_dst.exists() {
                continue; // never overwrite a companion
            }
            pairs.push((c_src.clone(), c_dst));
        }
        for (i, (s, d)) in pairs.into_iter().enumerate() {
            let r = match action {
                Action::Move => move_file(&s, &d),
                Action::Copy => copy_file(&s, &d),
            };
            match r {
                Ok(()) => {
                    if i == 0 {
                        out.files += 1;
                    }
                    journal.write(&Entry::Done(s.clone(), d.clone()));
                    out.undo.done.push((s, d));
                }
                Err(e) => {
                    out.errors.push(format!("{}: {e}", s.display()));
                    if i == 0 {
                        break;
                    }
                }
            }
        }
    }
    out
}

/// Undoes a run. Returns the errors and what could not be undone (to retry).
pub fn undo(u: &Undo, progress: &Arc<AtomicUsize>) -> (Vec<String>, Undo) {
    let mut errors = Vec::new();
    let mut left = Undo {
        action: u.action,
        ..Default::default()
    };
    for (orig, new) in u.done.iter().rev() {
        progress.fetch_add(1, Ordering::Relaxed);
        let r = match u.action {
            Some(Action::Copy) => match fs::remove_file(new) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
                r => r,
            },
            _ => {
                if orig.exists() {
                    Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        "original path is taken again",
                    ))
                } else {
                    if let Some(p) = orig.parent() {
                        let _ = fs::create_dir_all(p);
                    }
                    move_file(new, orig)
                }
            }
        };
        if let Err(e) = r {
            errors.push(format!("{}: {e}", new.display()));
            left.done.insert(0, (orig.clone(), new.clone()));
        }
    }
    for d in u.created_dirs.iter().rev() {
        // Only succeeds when empty. Finder's .DS_Store would keep it alive: drop that first.
        let _ = fs::remove_file(d.join(".DS_Store"));
        if fs::remove_dir(d).is_err() && d.exists() {
            left.created_dirs.insert(0, d.clone());
        }
    }
    (errors, left)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn primary_artist_splits() {
        assert_eq!(primary_artist("Daft Punk feat. Pharrell"), "Daft Punk");
        assert_eq!(primary_artist("A; B"), "A");
        assert_eq!(primary_artist("AC/DC"), "AC/DC");
        assert_eq!(primary_artist("Simon & Garfunkel"), "Simon & Garfunkel");
        assert_eq!(primary_artist("Drake (feat. X)"), "Drake");
        assert_eq!(primary_artist("Solo"), "Solo");
    }

    #[test]
    fn sanitize_names() {
        assert_eq!(sanitize("a/b: c?"), "a_b_ c_");
        assert_eq!(sanitize(" ..."), "_");
    }
}

#[cfg(test)]
mod e2e {
    use super::*;
    use crate::meta;
    use std::process::Command;

    fn tone(path: &Path, tags: &[(&str, &str)]) {
        let mut c = Command::new("ffmpeg");
        c.args(["-v", "quiet", "-y", "-f", "lavfi", "-i", "sine=d=0.2"]);
        for (k, v) in tags {
            c.args(["-metadata", &format!("{k}={v}")]);
        }
        assert!(c.arg(path).status().unwrap().success());
    }

    #[test]
    fn scan_plan_apply_undo() {
        if !meta::ffprobe_available() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("tagsort-e2e-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("Solo")).unwrap();
        for i in 0..3 {
            tone(
                &dir.join(format!("a{i}.mp3")),
                &[("artist", "Big Band feat. Guest"), ("title", "T")],
            );
        }
        tone(&dir.join("s.mp3"), &[("artist", "solo")]); // matches existing "Solo" folder
        tone(&dir.join("lonely.flac"), &[("artist", "Lonely")]); // 1 file, no folder: stays
        tone(&dir.join("v.mkv"), &[("title", "x")]); // no artist; uploader from info.json
        fs::write(
            dir.join("v.info.json"),
            r#"{"uploader":"Some Channel","title":"Vid"}"#,
        )
        .unwrap();
        fs::write(dir.join("v.jpg"), b"x").unwrap();
        tone(&dir.join("Anon - Song [abc123].mp3"), &[]);

        let files = meta::list_media(&dir, false, &meta::Exclude::default());
        let metas: Vec<_> = files
            .into_iter()
            .map(|(p, c)| meta::read(&p, c, true, true))
            .collect();
        assert_eq!(metas.len(), 7);
        let v = metas.iter().find(|m| m.file_name() == "v.mkv").unwrap();
        assert_eq!(v.uploader.as_deref(), Some("Some Channel"));
        assert_eq!(v.companions.len(), 2);
        let anon = metas
            .iter()
            .find(|m| m.file_name().starts_with("Anon"))
            .unwrap();
        assert_eq!(anon.artist.as_deref(), Some("Anon"));

        let r = Rules {
            min_count: 3,
            ..Default::default()
        };
        let p = build(&metas, &dir, &r, &HashMap::new());
        let names: Vec<_> = p
            .groups
            .iter()
            .filter(|g| g.enabled)
            .map(|g| g.folder.as_str())
            .collect();
        assert!(
            names.contains(&"Big Band") && names.contains(&"Solo"),
            "{names:?}"
        );
        assert!(!names.contains(&"Lonely") && !names.contains(&"Some Channel"));
        assert_eq!(p.ops.len(), 4);

        // Override: force the channel group on.
        let mut ov = HashMap::new();
        ov.insert("some channel".to_string(), true);
        let p = build(&metas, &dir, &r, &ov);
        assert_eq!(p.ops.len(), 5);

        // Pre-existing name in target forces a rename.
        fs::create_dir_all(dir.join("Big Band")).unwrap();
        fs::write(dir.join("Big Band/a0.mp3"), b"old").unwrap();
        let p = build(&metas, &dir, &r, &ov);
        let journal = dir.join(".journal.jsonl");
        let out = apply(
            &p.ops,
            Action::Move,
            Conflict::Rename,
            &Arc::new(AtomicUsize::new(0)),
            Some(&journal),
        );
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert!(dir.join("Big Band/a0 (2).mp3").exists());
        assert!(dir.join("Solo/s.mp3").exists());
        assert!(dir.join("Some Channel/v.mkv").exists());
        assert!(dir.join("Some Channel/v.info.json").exists());
        assert!(dir.join("Some Channel/v.jpg").exists());
        assert!(dir.join("lonely.flac").exists());

        // Undo from the journal on disk, as after a restart.
        let loaded = load_journal(&journal).expect("journal");
        assert_eq!(loaded.done, out.undo.done);
        assert_eq!(loaded.created_dirs, out.undo.created_dirs);
        let (errs, left) = undo(&loaded, &Arc::new(AtomicUsize::new(0)));
        assert!(errs.is_empty(), "{errs:?}");
        assert!(left.done.is_empty());
        assert!(
            dir.join("a0.mp3").exists() && dir.join("v.jpg").exists() && dir.join("s.mp3").exists()
        );
        assert!(!dir.join("Some Channel").exists());
        assert!(dir.join("Big Band/a0.mp3").exists()); // pre-existing file untouched
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn copy_is_atomic_and_keeps_mtime() {
        let dir = std::env::temp_dir().join(format!("tagsort-copy-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let src = dir.join("a.mp3");
        fs::write(&src, b"data").unwrap();
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_500_000_000);
        fs::OpenOptions::new()
            .write(true)
            .open(&src)
            .unwrap()
            .set_modified(old)
            .unwrap();
        let dst = dir.join("b.mp3");
        copy_file(&src, &dst).unwrap();
        assert_eq!(fs::read(&dst).unwrap(), b"data");
        assert_eq!(fs::metadata(&dst).unwrap().modified().unwrap(), old);
        assert!(!dir.join(".b.mp3.tagsort-part").exists());
        // Never overwrites.
        assert!(copy_file(&src, &dst).is_err());
        assert!(!dir.join(".b.mp3.tagsort-part").exists());
        fs::remove_dir_all(&dir).unwrap();
    }
}
