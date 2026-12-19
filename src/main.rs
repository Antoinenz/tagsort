#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod menu;
mod meta;
mod plan;
mod update;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::thread;

use eframe::egui::{self, Color32, RichText};
use egui_extras::{Column, TableBuilder};
use serde::{Deserialize, Serialize};

use menu::{Cmd, MenuState};
use meta::FileMeta;
use plan::{Action, Combine, Conflict, Field, Outcome, Plan, Rules, Status};

fn main() -> eframe::Result {
    env_logger::init();
    update::init_tls();
    if std::env::args().nth(1).as_deref() == Some("--update") {
        std::process::exit(update_from_cli());
    }
    #[allow(unused_mut)]
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1280.0, 800.0])
        .with_min_inner_size([900.0, 500.0])
        .with_title("Tagsort");
    // macOS takes the icon from the app bundle (Liquid Glass); elsewhere the window carries it.
    #[cfg(not(target_os = "macos"))]
    if let Ok(icon) = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon-256.png")) {
        viewport = viewport.with_icon(icon);
    }
    // An empty icon stops eframe from putting its own default logo in the
    // Dock at runtime, which would hide the bundle's icon.
    #[cfg(target_os = "macos")]
    {
        viewport = viewport.with_icon(egui::IconData::default());
    }
    let options = eframe::NativeOptions {
        viewport,
        // OpenGL: the wgpu backend draws a blank window on current macOS.
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    eframe::run_native(
        "Tagsort",
        options,
        Box::new(|cc| Ok(Box::new(App::new(cc)))),
    )
}

/// `tagsort --update`: the same check, download, verification and install as
/// the app's banner, without a window. Returns the exit code.
fn update_from_cli() -> i32 {
    println!(
        "Tagsort {}: checking for updates…",
        update::current_version()
    );
    let rel = match update::check() {
        Ok(Some(rel)) => rel,
        Ok(None) => {
            println!("Already up to date.");
            return 0;
        }
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    let method = update::method();
    if let update::Method::Manual(reason) = &method {
        eprintln!("Tagsort {} is available, but {reason}", rel.version);
        eprintln!("Download it from {}", rel.page);
        return 1;
    }
    println!("Installing Tagsort {}…", rel.version);
    match update::install(&rel, &method, &update::Progress::new(), false) {
        Ok(()) => {
            println!("Updated to {}.", rel.version);
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    source: String,
    recursive: bool,
    /// Folders the scan leaves out: full paths, or bare names.
    exclude: Vec<String>,
    use_ffprobe: bool,
    from_filename: bool,
    rules: Rules,
    auto_update: bool,
    last_update_check: u64,
    skipped_version: String,
}

impl Default for Saved {
    fn default() -> Self {
        Saved {
            source: String::new(),
            recursive: false,
            exclude: Vec::new(),
            use_ffprobe: true,
            from_filename: true,
            rules: Rules::default(),
            auto_update: true,
            last_update_check: 0,
            skipped_version: String::new(),
        }
    }
}

/// A media file and its same-name companion files.
type MediaEntry = (PathBuf, Vec<PathBuf>);

struct Job<T> {
    done: Arc<AtomicUsize>,
    total: usize,
    rx: Receiver<T>,
}

#[derive(PartialEq, Clone, Copy)]
enum Tab {
    Plan,
    Files,
}

#[derive(PartialEq, Clone, Copy)]
enum GroupFilter {
    All,
    Sorting,
    Held,
}

enum Upd {
    Idle,
    Checking {
        manual: bool,
        rx: Receiver<Result<Option<update::Release>, String>>,
    },
    Available(update::Release),
    UpToDate,
    Installing {
        version: String,
        progress: Arc<update::Progress>,
        rx: Receiver<Result<(), String>>,
    },
    Failed(String),
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

struct App {
    upd: Upd,
    upd_method: update::Method,
    show_notes: Option<update::Release>,
    saved: Saved,
    ffprobe: bool,
    exclude_name: String,
    metas: Vec<FileMeta>,
    scanned_root: Option<PathBuf>,
    scan: Option<Job<Vec<FileMeta>>>,
    apply_job: Option<Job<Outcome>>,
    undo_job: Option<Job<(Vec<String>, plan::Undo)>>,
    focus_search: bool,
    show_about: bool,
    #[cfg(target_os = "macos")]
    native_menu: menu::NativeMenu,
    plan: Plan,
    plan_dirty: bool,
    planned_rules: Option<Rules>,
    overrides: HashMap<String, bool>,
    tab: Tab,
    group_filter: GroupFilter,
    search: String,
    last_undo: Option<plan::Undo>,
    status: String,
    errors: Vec<String>,
    confirm_apply: bool,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let mut saved: Saved = cc
            .storage
            .and_then(|s| eframe::get_value(s, eframe::APP_KEY))
            .unwrap_or_default();
        let arg = std::env::args().nth(1).filter(|a| Path::new(a).is_dir());
        if let Some(a) = &arg {
            saved.source = a.clone();
        }
        let mut app = App {
            upd: Upd::Idle,
            upd_method: update::method(),
            show_notes: None,
            saved,
            ffprobe: meta::ffprobe_available(),
            exclude_name: String::new(),
            metas: Vec::new(),
            scanned_root: None,
            scan: None,
            apply_job: None,
            undo_job: None,
            focus_search: false,
            show_about: false,
            #[cfg(target_os = "macos")]
            native_menu: menu::NativeMenu::install(&cc.egui_ctx),
            plan: Plan::default(),
            plan_dirty: true,
            planned_rules: None,
            overrides: HashMap::new(),
            tab: Tab::Plan,
            group_filter: GroupFilter::All,
            search: String::new(),
            // A run from an earlier session (or one cut short) can still be undone.
            last_undo: plan::journal_path().and_then(|p| plan::load_journal(&p)),
            status: "Choose a folder to start.".into(),
            errors: Vec::new(),
            confirm_apply: false,
        };
        if arg.is_some() {
            app.start_scan();
        }
        if app.saved.auto_update && now_secs().saturating_sub(app.saved.last_update_check) > 86_400
        {
            app.start_update_check(&cc.egui_ctx, false);
        }
        app
    }

    fn busy(&self) -> bool {
        self.scan.is_some() || self.apply_job.is_some() || self.undo_job.is_some()
    }

    fn start_scan(&mut self) {
        let root = PathBuf::from(self.saved.source.trim());
        if !root.is_dir() {
            self.status = "That folder does not exist.".into();
            return;
        }
        let (recursive, ffprobe, from_name) = (
            self.saved.recursive,
            self.saved.use_ffprobe && self.ffprobe,
            self.saved.from_filename,
        );
        let files = meta::list_media(&root, recursive, &meta::Exclude::new(&self.saved.exclude));
        let done = Arc::new(AtomicUsize::new(0));
        let (tx, rx) = channel();
        let total = files.len();
        let d = done.clone();
        thread::spawn(move || {
            // A few threads: ffprobe calls are slow, tag reads are disk bound.
            let n = thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(4)
                .min(8);
            let chunks: Vec<Vec<(usize, MediaEntry)>> = {
                let mut c = vec![Vec::new(); n];
                for (i, f) in files.into_iter().enumerate() {
                    c[i % n].push((i, f));
                }
                c
            };
            let mut results: Vec<(usize, FileMeta)> = thread::scope(|s| {
                let handles: Vec<_> = chunks
                    .into_iter()
                    .map(|chunk| {
                        let d = &d;
                        s.spawn(move || {
                            chunk
                                .into_iter()
                                .map(|(i, (p, comps))| {
                                    let m = meta::read(&p, comps, ffprobe, from_name);
                                    d.fetch_add(1, Ordering::Relaxed);
                                    (i, m)
                                })
                                .collect::<Vec<_>>()
                        })
                    })
                    .collect();
                handles
                    .into_iter()
                    .flat_map(|h| h.join().unwrap_or_default())
                    .collect()
            });
            results.sort_by_key(|r| r.0);
            let _ = tx.send(results.into_iter().map(|r| r.1).collect());
        });
        self.scan = Some(Job { done, total, rx });
        self.scanned_root = Some(root);
        self.status = format!("Reading {total} files…");
    }

    fn start_apply(&mut self) {
        let ops = self.plan.ops.clone();
        let (action, conflict) = (self.saved.rules.action, self.saved.rules.conflict);
        let done = Arc::new(AtomicUsize::new(0));
        let (tx, rx) = channel();
        let total = ops.len();
        let d = done.clone();
        thread::spawn(move || {
            let journal = plan::journal_path();
            let _ = tx.send(plan::apply(&ops, action, conflict, &d, journal.as_deref()));
        });
        self.apply_job = Some(Job { done, total, rx });
    }

    fn start_undo(&mut self) {
        let Some(u) = self.last_undo.take() else {
            return;
        };
        let done = Arc::new(AtomicUsize::new(0));
        let (tx, rx) = channel();
        let total = u.done.len();
        let d = done.clone();
        thread::spawn(move || {
            let result = plan::undo(&u, &d);
            if let Some(p) = plan::journal_path() {
                plan::save_journal(&p, &result.1);
            }
            let _ = tx.send(result);
        });
        self.undo_job = Some(Job { done, total, rx });
        self.status = format!("Undoing {total} files…");
    }

    fn start_update_check(&mut self, ctx: &egui::Context, manual: bool) {
        if matches!(self.upd, Upd::Checking { .. } | Upd::Installing { .. }) {
            return;
        }
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let _ = tx.send(update::check());
            ctx.request_repaint();
        });
        self.upd = Upd::Checking { manual, rx };
    }

    fn start_update_install(&mut self, ctx: &egui::Context, rel: update::Release) {
        let progress = Arc::new(update::Progress::new());
        let (tx, rx) = channel();
        let (p, m, c) = (progress.clone(), self.upd_method.clone(), ctx.clone());
        let version = rel.version.clone();
        thread::spawn(move || {
            let _ = tx.send(update::install(&rel, &m, &p, true));
            c.request_repaint();
        });
        self.upd = Upd::Installing {
            version,
            progress,
            rx,
        };
    }

    fn poll_update(&mut self, ctx: &egui::Context) {
        match &self.upd {
            Upd::Checking { manual, rx } => match rx.try_recv() {
                Ok(result) => {
                    let manual = *manual;
                    if result.is_ok() {
                        self.saved.last_update_check = now_secs();
                    }
                    self.upd = match result {
                        Ok(Some(rel)) if manual || rel.version != self.saved.skipped_version => {
                            Upd::Available(rel)
                        }
                        Ok(None) if manual => Upd::UpToDate,
                        Err(e) if manual => Upd::Failed(e),
                        _ => Upd::Idle,
                    };
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
                Err(_) => self.upd = Upd::Idle,
            },
            Upd::Installing { rx, .. } => match rx.try_recv() {
                Ok(Ok(())) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                Ok(Err(e)) => self.upd = Upd::Failed(e),
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(std::time::Duration::from_millis(100))
                }
                Err(_) => self.upd = Upd::Idle,
            },
            _ => {}
        }
    }

    fn update_banner(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let mut next: Option<Upd> = None;
        let mut install: Option<update::Release> = None;
        ui.add_space(4.0);
        ui.horizontal(|ui| match &self.upd {
            Upd::Checking { manual: true, .. } => {
                ui.spinner();
                ui.label("Checking for updates…");
            }
            Upd::Available(rel) => {
                ui.label(RichText::new(format!("Tagsort {} is available", rel.version)).strong());
                ui.label(RichText::new(format!("(you have {})", update::current_version())).weak());
                if ui.button("What’s New").clicked() {
                    self.show_notes = Some(rel.clone());
                }
                if self.upd_method.automatic() {
                    if ui
                        .button(RichText::new("Update and Restart").strong())
                        .clicked()
                    {
                        install = Some(rel.clone());
                    }
                } else {
                    if let update::Method::Manual(reason) = &self.upd_method {
                        ui.label(RichText::new(reason).weak());
                    }
                    if ui.button("Download…").clicked() {
                        open_path(&rel.page);
                    }
                }
                if ui.button("Skip This Version").clicked() {
                    self.saved.skipped_version = rel.version.clone();
                    next = Some(Upd::Idle);
                }
                if ui.button("Later").clicked() {
                    next = Some(Upd::Idle);
                }
            }
            Upd::Installing {
                version, progress, ..
            } => {
                let done = progress.done.load(Ordering::Relaxed);
                let total = progress.total.load(Ordering::Relaxed);
                ui.label(format!("Updating to Tagsort {version}…"));
                ui.add(
                    egui::ProgressBar::new(if total == 0 {
                        0.0
                    } else {
                        done as f32 / total as f32
                    })
                    .desired_width(240.0)
                    .text(format!("{:.1} MB", done as f64 / 1e6)),
                );
            }
            Upd::UpToDate => {
                ui.label(format!(
                    "Tagsort {} is the latest version.",
                    update::current_version()
                ));
                if ui.button("OK").clicked() {
                    next = Some(Upd::Idle);
                }
            }
            Upd::Failed(e) => {
                ui.label(RichText::new(format!("Update failed: {e}")).color(Color32::LIGHT_RED));
                if ui.button("Try Again").clicked() {
                    next = Some(Upd::Idle);
                    self.start_update_check(&ctx, true);
                }
                if ui.button("Dismiss").clicked() {
                    next = Some(Upd::Idle);
                }
            }
            _ => {}
        });
        ui.add_space(4.0);
        if let Some(rel) = install {
            self.start_update_install(&ctx, rel);
        } else if let Some(n) = next
            && !matches!(self.upd, Upd::Checking { .. })
        {
            self.upd = n;
        }
    }

    /// "Skip folders" menu: folders the scan leaves out.
    fn exclude_ui(&mut self, ui: &mut egui::Ui, busy: bool) {
        let label = match self.saved.exclude.len() {
            0 => "Skip folders…".to_string(),
            n => format!("Skipping {n} folder{}…", if n == 1 { "" } else { "s" }),
        };
        let mut rescan = false;
        let button = ui.add_enabled_ui(self.saved.recursive && !busy, |ui| {
            egui::containers::menu::MenuButton::new(label)
                .config(
                    egui::containers::menu::MenuConfig::new()
                        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside),
                )
                .ui(ui, |ui| {
                    ui.set_min_width(320.0);
                    ui.label("Subfolders left out of the scan:");
                    let mut remove = None;
                    for (i, e) in self.saved.exclude.iter().enumerate() {
                        ui.horizontal(|ui| {
                            if ui
                                .small_button("✕")
                                .on_hover_text("Stop skipping")
                                .clicked()
                            {
                                remove = Some(i);
                            }
                            let shown = Path::new(e)
                                .strip_prefix(self.saved.source.trim())
                                .map(|r| r.display().to_string())
                                .unwrap_or_else(|_| e.clone());
                            if e.contains(['/', '\\']) {
                                ui.label(shown).on_hover_text(e);
                            } else {
                                ui.label(format!("any folder named \"{e}\""));
                            }
                        });
                    }
                    if let Some(i) = remove {
                        self.saved.exclude.remove(i);
                        rescan = true;
                    }
                    if self.saved.exclude.is_empty() {
                        ui.weak("None yet.");
                    }
                    ui.separator();
                    if ui.button("Add a folder…").clicked()
                        && let Some(p) = pick_folder(&self.saved.source)
                        && !self.saved.exclude.contains(&p)
                    {
                        self.saved.exclude.push(p);
                        rescan = true;
                    }
                    ui.horizontal(|ui| {
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut self.exclude_name)
                                .desired_width(180.0)
                                .hint_text("or a folder name, e.g. Extras"),
                        );
                        let enter =
                            resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        let name = self.exclude_name.trim().to_string();
                        if (ui
                            .add_enabled(!name.is_empty(), egui::Button::new("Add"))
                            .clicked()
                            || enter)
                            && !name.is_empty()
                        {
                            if !self.saved.exclude.contains(&name) {
                                self.saved.exclude.push(name);
                                rescan = true;
                            }
                            self.exclude_name.clear();
                        }
                    });
                })
                .0
        });
        button
            .response
            .on_disabled_hover_text("Turn on Include subfolders to skip some of them")
            .on_hover_text("Leave some subfolders out of the scan");
        if rescan && Path::new(self.saved.source.trim()).is_dir() {
            self.start_scan();
        }
    }

    fn menu_state(&self) -> MenuState {
        let verb = if self.saved.rules.action == Action::Copy {
            "Copy"
        } else {
            "Move"
        };
        MenuState {
            busy: self.busy(),
            has_folder: Path::new(self.saved.source.trim()).is_dir(),
            apply_label: format!("{verb} {} Files", self.plan.ops.len()),
            can_apply: !self.busy() && !self.plan.ops.is_empty(),
            can_undo: !self.busy() && self.last_undo.is_some(),
            has_overrides: !self.overrides.is_empty(),
            files_tab: self.tab == Tab::Files,
            subfolders: self.saved.recursive,
            auto_update: self.saved.auto_update,
            checking: matches!(self.upd, Upd::Checking { .. } | Upd::Installing { .. }),
        }
    }

    fn run(&mut self, ctx: &egui::Context, cmd: Cmd) {
        let s = self.menu_state();
        match cmd {
            Cmd::OpenFolder if !s.busy => {
                if let Some(p) = pick_folder(&self.saved.source) {
                    self.saved.source = p;
                    self.start_scan();
                }
            }
            Cmd::Rescan if !s.busy => self.start_scan(),
            Cmd::ChooseDestination if !s.busy => {
                let start = if self.saved.rules.dest.is_empty() {
                    self.saved.source.clone()
                } else {
                    self.saved.rules.dest.clone()
                };
                if let Some(p) = pick_folder(&start) {
                    self.saved.rules.dest = p;
                    self.saved.rules.dest_is_source = false;
                }
            }
            Cmd::Reveal => reveal(Path::new(self.saved.source.trim())),
            Cmd::Close => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Cmd::ShowFolders => self.tab = Tab::Plan,
            Cmd::ShowFiles => self.tab = Tab::Files,
            Cmd::Find => self.focus_search = true,
            Cmd::ToggleSubfolders if !s.busy => {
                self.saved.recursive = !self.saved.recursive;
                if s.has_folder {
                    self.start_scan();
                }
            }
            Cmd::Apply if s.can_apply => self.confirm_apply = true,
            Cmd::UndoLastRun if s.can_undo => self.start_undo(),
            Cmd::ResetOverrides => {
                self.overrides.clear();
                self.plan_dirty = true;
            }
            Cmd::About => self.show_about = true,
            Cmd::Website => open_path("https://github.com/Antoinenz/tagsort"),
            Cmd::CheckUpdates => self.start_update_check(ctx, true),
            Cmd::ToggleAutoUpdate => self.saved.auto_update = !self.saved.auto_update,
            _ => {}
        }
    }

    fn poll_jobs(&mut self, ctx: &egui::Context) {
        if let Some(job) = &self.scan {
            if let Ok(metas) = job.rx.try_recv() {
                let tagged = metas
                    .iter()
                    .filter(|m| !m.sources.is_empty() && m.sources != ["filename"])
                    .count();
                self.status = format!(
                    "{} media files, {} with tags or info.json.",
                    metas.len(),
                    tagged
                );
                self.metas = metas;
                self.scan = None;
                self.plan_dirty = true;
            } else {
                ctx.request_repaint();
            }
        }
        if let Some(job) = &self.apply_job {
            if let Ok(out) = job.rx.try_recv() {
                let verb = if self.saved.rules.action == Action::Copy {
                    "Copied"
                } else {
                    "Moved"
                };
                self.status = format!(
                    "{verb} {} files{}{}.",
                    out.files,
                    if out.skipped > 0 {
                        format!(", skipped {} (name taken)", out.skipped)
                    } else {
                        String::new()
                    },
                    if out.errors.is_empty() {
                        String::new()
                    } else {
                        format!(", {} errors", out.errors.len())
                    },
                );
                self.errors = out.errors;
                self.last_undo = (!out.undo.done.is_empty()).then_some(out.undo);
                self.apply_job = None;
                self.overrides.clear();
                self.start_scan();
            } else {
                ctx.request_repaint();
            }
        }
    }

    fn poll_undo(&mut self, ctx: &egui::Context) {
        let Some(job) = &self.undo_job else {
            return;
        };
        match job.rx.try_recv() {
            Ok((errors, left)) => {
                self.status = if errors.is_empty() {
                    "Undone.".into()
                } else {
                    format!(
                        "Undone, but {} files could not be put back. Try Undo again later.",
                        errors.len()
                    )
                };
                self.errors = errors;
                self.last_undo = (!left.done.is_empty()).then_some(left);
                self.undo_job = None;
                self.start_scan();
            }
            Err(_) => ctx.request_repaint(),
        }
    }

    fn refresh_plan(&mut self) {
        let rules_changed = self.planned_rules.as_ref() != Some(&self.saved.rules);
        if !(self.plan_dirty || rules_changed) || self.scan.is_some() {
            return;
        }
        if let Some(root) = &self.scanned_root {
            self.plan = plan::build(&self.metas, root, &self.saved.rules, &self.overrides);
        }
        self.planned_rules = Some(self.saved.rules.clone());
        self.plan_dirty = false;
    }
}

fn field_combo(ui: &mut egui::Ui, id: &str, f: &mut Field, allow_none: bool) {
    egui::ComboBox::from_id_salt(id)
        .selected_text(f.label())
        .width(170.0)
        .show_ui(ui, |ui| {
            for opt in Field::ALL {
                if opt == Field::None && !allow_none {
                    continue;
                }
                ui.selectable_value(f, opt, opt.label());
            }
        });
}

fn pick_folder(start: &str) -> Option<String> {
    let mut d = rfd::FileDialog::new();
    if Path::new(start).is_dir() {
        d = d.set_directory(start);
    }
    d.pick_folder().map(|p| p.to_string_lossy().into_owned())
}

/// Opens a folder in the file manager, or a URL in the browser.
fn open_path(target: &str) {
    let program = if cfg!(target_os = "macos") {
        "open"
    } else if cfg!(windows) {
        "explorer"
    } else {
        "xdg-open"
    };
    let _ = std::process::Command::new(program).arg(target).spawn();
}

fn reveal(dir: &Path) {
    if dir.is_dir() {
        open_path(&dir.to_string_lossy());
    }
}

const GREEN: Color32 = Color32::from_rgb(90, 180, 110);
const AMBER: Color32 = Color32::from_rgb(210, 160, 60);

impl eframe::App for App {
    /// The native Edit menu's Cut, Copy, Paste and Select All become egui
    /// events here, before the frame, so text boxes handle them as keys.
    #[cfg(target_os = "macos")]
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        raw_input.events.extend(self.native_menu.edit_events());
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, eframe::APP_KEY, &self.saved);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = &ui.ctx().clone();
        self.poll_jobs(ctx);
        self.poll_undo(ctx);
        self.poll_update(ctx);
        self.refresh_plan();

        // ------------------------------------------------------------- menus
        let state = self.menu_state();
        #[allow(unused_mut)]
        let mut cmds = menu::shortcuts(ctx, &state);
        #[cfg(target_os = "macos")]
        {
            self.native_menu.sync(&state);
            cmds.extend(self.native_menu.commands());
        }
        #[cfg(not(target_os = "macos"))]
        egui::Panel::top("menu").show(ui, |ui| {
            cmds.extend(menu::menu_bar(ui, &state));
        });
        for c in cmds {
            self.run(ctx, c);
        }
        let banner = match &self.upd {
            Upd::Idle => false,
            Upd::Checking { manual, .. } => *manual,
            _ => true,
        };
        if banner {
            egui::Panel::top("update").show(ui, |ui| self.update_banner(ui));
        }
        let busy = self.busy();

        // ------------------------------------------------------------ top bar
        egui::Panel::top("top").show(ui, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label("Folder");
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut self.saved.source)
                        .desired_width(ui.available_width() - 330.0)
                        .hint_text("/path/to/music"),
                );
                if ui
                    .add_enabled(!busy, egui::Button::new("Choose…"))
                    .clicked()
                    && let Some(p) = pick_folder(&self.saved.source)
                {
                    self.saved.source = p;
                    self.start_scan();
                }
                ui.checkbox(&mut self.saved.recursive, "Include subfolders");
                let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if ui.add_enabled(!busy, egui::Button::new("Scan")).clicked() || (enter && !busy) {
                    self.start_scan();
                }
            });
            ui.horizontal(|ui| {
                ui.add_enabled(
                    self.ffprobe,
                    egui::Checkbox::new(&mut self.saved.use_ffprobe, "Use ffprobe for video files"),
                )
                .on_disabled_hover_text("ffprobe was not found on PATH (install ffmpeg)");
                ui.checkbox(
                    &mut self.saved.from_filename,
                    "Guess from file name (\"Artist - Title\")",
                );
                self.exclude_ui(ui, busy);
            });
            ui.add_space(4.0);
        });

        // --------------------------------------------------------- status bar
        egui::Panel::bottom("bottom").show(ui, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let progress = self
                    .scan
                    .as_ref()
                    .map(|j| (j.done.load(Ordering::Relaxed), j.total))
                    .or_else(|| {
                        self.apply_job
                            .as_ref()
                            .map(|j| (j.done.load(Ordering::Relaxed), j.total))
                    })
                    .or_else(|| {
                        self.undo_job
                            .as_ref()
                            .map(|j| (j.done.load(Ordering::Relaxed), j.total))
                    });
                if let Some((d, total)) = progress {
                    ui.add(
                        egui::ProgressBar::new(if total == 0 {
                            1.0
                        } else {
                            d as f32 / total as f32
                        })
                        .desired_width(200.0)
                        .text(format!("{d} / {total}")),
                    );
                }
                ui.label(&self.status);
                if !self.errors.is_empty() {
                    ui.menu_button(
                        RichText::new(format!("{} errors", self.errors.len()))
                            .color(Color32::LIGHT_RED),
                        |ui| {
                            egui::ScrollArea::vertical()
                                .max_height(300.0)
                                .show(ui, |ui| {
                                    for e in &self.errors {
                                        ui.label(e);
                                    }
                                });
                        },
                    );
                }
            });
            ui.add_space(4.0);
        });

        // ------------------------------------------------------------- rules
        egui::Panel::left("rules")
            .resizable(true)
            .default_size(330.0)
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| self.rules_ui(ui, busy));
            });

        // -------------------------------------------------------------- main
        egui::CentralPanel::default().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.tab, Tab::Plan, "Folders");
                ui.selectable_value(
                    &mut self.tab,
                    Tab::Files,
                    format!("Files ({})", self.metas.len()),
                );
                ui.separator();
                let search = ui.add(
                    egui::TextEdit::singleline(&mut self.search)
                        .hint_text("Search…")
                        .desired_width(220.0),
                );
                if std::mem::take(&mut self.focus_search) {
                    search.request_focus();
                }
                if self.tab == Tab::Plan {
                    ui.separator();
                    ui.selectable_value(&mut self.group_filter, GroupFilter::All, "All");
                    ui.selectable_value(&mut self.group_filter, GroupFilter::Sorting, "Sorting");
                    ui.selectable_value(&mut self.group_filter, GroupFilter::Held, "Staying");
                }
            });
            ui.separator();
            if self.metas.is_empty() {
                ui.centered_and_justified(|ui| {
                    ui.label(if self.scan.is_some() {
                        "Reading metadata…"
                    } else {
                        "No media files scanned yet."
                    });
                });
                return;
            }
            match self.tab {
                Tab::Plan => self.groups_ui(ui, busy),
                Tab::Files => self.files_ui(ui),
            }
        });

        // ---------------------------------------------------- release notes
        if let Some(rel) = self.show_notes.clone() {
            let mut open = true;
            egui::Window::new(format!("What’s New in Tagsort {}", rel.version))
                .open(&mut open)
                .collapsible(false)
                .default_width(520.0)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(420.0)
                        .show(ui, |ui| {
                            ui.label(if rel.notes.is_empty() {
                                "No release notes."
                            } else {
                                &rel.notes
                            });
                        });
                    if ui.link("Open the release page").clicked() {
                        open_path(&rel.page);
                    }
                });
            if !open {
                self.show_notes = None;
            }
        }

        // ------------------------------------------------------- about window
        if self.show_about {
            egui::Window::new("About Tagsort")
                .open(&mut self.show_about)
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.vertical_centered(|ui| {
                        if let Ok(icon) = eframe::icon_data::from_png_bytes(include_bytes!(
                            "../assets/icon-256.png"
                        )) {
                            let tex = ctx.load_texture(
                                "about-icon",
                                egui::ColorImage::from_rgba_unmultiplied(
                                    [icon.width as usize, icon.height as usize],
                                    &icon.rgba,
                                ),
                                Default::default(),
                            );
                            ui.add(egui::Image::new(&tex).max_width(96.0));
                        }
                        ui.heading("Tagsort");
                        ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
                        ui.label(RichText::new("© 2026 Antoine Rossi · MIT License").weak());
                    });
                });
        }

        // ---------------------------------------------------- confirm window
        if self.confirm_apply {
            let verb = if self.saved.rules.action == Action::Copy {
                "Copy"
            } else {
                "Move"
            };
            egui::Window::new("Confirm")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.label(format!(
                        "{verb} {} files into {} folders under\n{}?",
                        self.plan.ops.len(),
                        self.plan.groups.iter().filter(|g| g.enabled).count(),
                        self.plan.dest_root.display()
                    ));
                    ui.label(
                        RichText::new("You can undo the last run from the left panel.").weak(),
                    );
                    ui.horizontal(|ui| {
                        if ui.button(verb).clicked() {
                            self.confirm_apply = false;
                            self.start_apply();
                        }
                        if ui.button("Cancel").clicked() {
                            self.confirm_apply = false;
                        }
                    });
                });
        }
    }
}

impl App {
    fn rules_ui(&mut self, ui: &mut egui::Ui, busy: bool) {
        let r = &mut self.saved.rules;
        ui.add_space(6.0);
        ui.heading("Sort into folders by");
        egui::Grid::new("by")
            .num_columns(2)
            .spacing([8.0, 6.0])
            .show(ui, |ui| {
                ui.label("Field");
                field_combo(ui, "field", &mut r.field, false);
                ui.end_row();
                ui.label("If empty, use");
                field_combo(ui, "fb1", &mut r.fallback, true);
                ui.end_row();
                ui.label("Then");
                field_combo(ui, "fb2", &mut r.second_fallback, true);
                ui.end_row();
                ui.label("Subfolder");
                field_combo(ui, "sub", &mut r.subfolder, true);
                ui.end_row();
            });
        ui.checkbox(
            &mut r.first_artist_only,
            "Main artist only (drop \"feat. …\")",
        );
        ui.checkbox(
            &mut r.companions,
            "Bring along same-name files (thumbnails, subtitles, .info.json)",
        );

        ui.add_space(10.0);
        ui.heading("Only sort a group when");
        ui.horizontal(|ui| {
            ui.checkbox(&mut r.use_min_count, "it has at least");
            ui.add_enabled(
                r.use_min_count,
                egui::DragValue::new(&mut r.min_count).range(1..=10_000),
            );
            ui.label("files");
        });
        ui.checkbox(
            &mut r.use_existing,
            "a folder with that name already exists",
        );
        ui.add_enabled_ui(r.use_min_count && r.use_existing, |ui| {
            ui.horizontal(|ui| {
                ui.radio_value(&mut r.combine, Combine::Any, "either is true");
                ui.radio_value(&mut r.combine, Combine::All, "both are true");
            });
        });
        if !r.use_min_count && !r.use_existing {
            ui.label(RichText::new("No conditions: every group is sorted.").weak());
        }
        ui.horizontal(|ui| {
            ui.checkbox(&mut r.unknown_to_folder, "Files with no value go to");
            ui.add_enabled(
                r.unknown_to_folder,
                egui::TextEdit::singleline(&mut r.unknown_name).desired_width(90.0),
            );
        });
        ui.label(RichText::new("Folder names match existing folders case-insensitively. Tick or untick any group on the right to override.").weak().small());

        ui.add_space(10.0);
        ui.heading("Destination");
        ui.radio_value(
            &mut r.dest_is_source,
            true,
            "Subfolders of the scanned folder",
        );
        ui.radio_value(&mut r.dest_is_source, false, "Another folder:");
        ui.add_enabled_ui(!r.dest_is_source, |ui| {
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut r.dest)
                        .desired_width(ui.available_width() - 80.0),
                );
                if ui.button("Choose…").clicked()
                    && let Some(p) = pick_folder(&r.dest)
                {
                    r.dest = p;
                }
            });
        });
        ui.horizontal(|ui| {
            ui.radio_value(&mut r.action, Action::Move, "Move");
            ui.radio_value(&mut r.action, Action::Copy, "Copy");
        });
        ui.horizontal(|ui| {
            ui.label("If the name is taken:");
            ui.radio_value(&mut r.conflict, Conflict::Rename, "add (2)");
            ui.radio_value(&mut r.conflict, Conflict::Skip, "skip");
        });

        ui.add_space(12.0);
        ui.separator();
        let sorting = self.plan.groups.iter().filter(|g| g.enabled).count();
        let staying: usize = self
            .plan
            .groups
            .iter()
            .filter(|g| !g.enabled)
            .map(|g| g.files.len())
            .sum();
        ui.label(format!(
            "{} files → {} folders. {} files stay put.",
            self.plan.ops.len(),
            sorting,
            staying
        ));
        if !self.overrides.is_empty() {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("{} manual overrides", self.overrides.len())).weak(),
                );
                if ui.small_button("Reset").clicked() {
                    self.overrides.clear();
                    self.plan_dirty = true;
                }
            });
        }
        let verb = if self.saved.rules.action == Action::Copy {
            "Copy"
        } else {
            "Move"
        };
        let can = !busy && !self.plan.ops.is_empty();
        if ui
            .add_enabled(
                can,
                egui::Button::new(
                    RichText::new(format!("{verb} {} files", self.plan.ops.len())).strong(),
                )
                .min_size([200.0, 32.0].into()),
            )
            .clicked()
        {
            self.confirm_apply = true;
        }
        if let Some(u) = &self.last_undo
            && ui
                .add_enabled(
                    !busy,
                    egui::Button::new(format!("Undo last run ({} files)", u.done.len())),
                )
                .clicked()
        {
            self.start_undo();
        }
    }

    fn groups_ui(&mut self, ui: &mut egui::Ui, busy: bool) {
        let q = self.search.to_lowercase();
        let metas = &self.metas;
        let mut toggled: Option<(String, bool)> = None;
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                for g in &self.plan.groups {
                    match self.group_filter {
                        GroupFilter::Sorting if !g.enabled => continue,
                        GroupFilter::Held if g.enabled => continue,
                        _ => {}
                    }
                    if !q.is_empty()
                        && !g.folder.to_lowercase().contains(&q)
                        && !g
                            .files
                            .iter()
                            .any(|&i| metas[i].file_name().to_lowercase().contains(&q))
                    {
                        continue;
                    }
                    ui.horizontal(|ui| {
                        let mut on = g.enabled;
                        if ui
                            .add_enabled(!busy, egui::Checkbox::without_text(&mut on))
                            .changed()
                        {
                            toggled = Some((g.key.clone(), on));
                        }
                        let title = format!("{}   ({})", g.folder, g.files.len());
                        egui::CollapsingHeader::new(RichText::new(title).strong())
                            .id_salt(&g.key)
                            .show(ui, |ui| {
                                for &i in &g.files {
                                    let m = &metas[i];
                                    let t = self.plan.target.get(i).cloned().flatten();
                                    ui.horizontal(|ui| {
                                        ui.label(m.file_name());
                                        if let Some(t) = t {
                                            ui.label(RichText::new(format!("→ {t}/")).weak());
                                        }
                                    });
                                }
                            });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let (txt, col) = match &g.status {
                                Status::Sort(r) => (r.clone(), GREEN),
                                Status::Hold(r) => (r.clone(), AMBER),
                            };
                            let manual = g.enabled != matches!(g.status, Status::Sort(_));
                            ui.label(
                                RichText::new(if manual {
                                    format!("{txt} · manual")
                                } else {
                                    txt
                                })
                                .color(col)
                                .small(),
                            );
                            if g.exists {
                                ui.label(RichText::new("existing").small().weak());
                            }
                        });
                    });
                }
            });
        if let Some((k, v)) = toggled {
            self.overrides.insert(k, v);
            self.plan_dirty = true;
        }
    }

    fn files_ui(&mut self, ui: &mut egui::Ui) {
        let q = self.search.to_lowercase();
        let rows: Vec<usize> = (0..self.metas.len())
            .filter(|&i| {
                if q.is_empty() {
                    return true;
                }
                let m = &self.metas[i];
                [
                    Some(m.file_name()),
                    m.title.clone(),
                    m.artist.clone(),
                    m.uploader.clone(),
                    m.album.clone(),
                ]
                .into_iter()
                .flatten()
                .any(|s| s.to_lowercase().contains(&q))
            })
            .collect();
        let root = self.scanned_root.clone().unwrap_or_default();
        let dash = |s: &Option<String>| s.clone().unwrap_or_else(|| "–".into());
        TableBuilder::new(ui)
            .striped(true)
            .resizable(true)
            .auto_shrink(false)
            .column(Column::initial(260.0).at_least(60.0).clip(true))
            .column(Column::initial(200.0).at_least(60.0).clip(true))
            .column(Column::initial(150.0).at_least(60.0).clip(true))
            .column(Column::initial(130.0).at_least(60.0).clip(true))
            .column(Column::initial(150.0).at_least(60.0).clip(true))
            .column(Column::initial(50.0).at_least(40.0).clip(true))
            .column(Column::initial(110.0).at_least(60.0).clip(true))
            .column(Column::remainder().at_least(80.0).clip(true))
            .header(22.0, |mut h| {
                for t in [
                    "File", "Title", "Artist", "Uploader", "Album", "Year", "Source", "Goes to",
                ] {
                    h.col(|ui| {
                        ui.strong(t);
                    });
                }
            })
            .body(|body| {
                body.rows(20.0, rows.len(), |mut row| {
                    let i = rows[row.index()];
                    let m = &self.metas[i];
                    let rel = m
                        .path
                        .strip_prefix(&root)
                        .unwrap_or(&m.path)
                        .to_string_lossy()
                        .into_owned();
                    row.col(|ui| {
                        ui.label(rel).on_hover_text(m.path.to_string_lossy());
                    });
                    row.col(|ui| {
                        ui.label(dash(&m.title));
                    });
                    row.col(|ui| {
                        ui.label(dash(&m.artist));
                    });
                    row.col(|ui| {
                        ui.label(dash(&m.uploader));
                    });
                    row.col(|ui| {
                        ui.label(dash(&m.album));
                    });
                    row.col(|ui| {
                        ui.label(dash(&m.year));
                    });
                    row.col(|ui| {
                        ui.label(RichText::new(m.sources.join(" + ")).weak());
                    });
                    row.col(|ui| match self.plan.target.get(i).cloned().flatten() {
                        Some(t) => {
                            ui.label(RichText::new(format!("{t}/")).color(GREEN));
                        }
                        None => {
                            ui.label(RichText::new("stays").weak());
                        }
                    });
                });
            });
    }
}
