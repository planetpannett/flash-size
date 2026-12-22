//! The main window: ribbon, address bar, folder tree with drive list,
//! and the Chart / Details / Extensions / Age of files / Top files views.

use super::cleanup_view::{CleanupOutcome, CleanupView};
use super::options::{OptionsOutcome, OptionsView};
use super::theme::{self, glyph, icon_font, Pal};
use super::tools_view::{DupesView, EmptyView, ScansView, ToolOutcome};
use super::unlock_view::{UnlockMode, UnlockOutcome, UnlockView};
use super::widgets::{big_button, group, icon, logo_texture, pct_bar, small_button, text_button, title_bar, window_frame};
use crate::filters::{self, Age, Filters, Kind, Show};
use crate::scan::{self, Node, Progress, Raw, ScanCtx, ScanEvent, Tree, NONE};
use crate::settings::{Settings, SizeMode, ThemeMode, Unit};
use crate::treemap::{self, Block, R};
use crate::drives::DriveRow;
use crate::watch::WatchMsg;
use crate::{dupes, export, fileops, fmt, platform, shell, snapshot, update, watch};
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, RichText, Sense, Stroke};
use egui_extras::{Column, TableBuilder};
use std::cell::{Cell, RefCell};
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const MAX_RESULTS: usize = 10_000;

enum Msg {
    Scan(ScanEvent),
    Rescanned { node: u32, children: Vec<Raw> },
    Deleted { node: u32, result: Result<(), String> },
    Watch(WatchMsg),
    Loaded {
        purpose: LoadFor,
        result: Result<(snapshot::Header, Tree), String>,
    },
    Bulk {
        ok: Vec<(PathBuf, u64)>,
        failed: Vec<(PathBuf, String)>,
        moved_to: Option<PathBuf>,
    },
    Saved(Result<PathBuf, String>, bool),
    /// Answer from GitHub; `true` when the person asked for the check.
    Update(Result<update::Release, String>, bool),
    UpdateDownloaded(Result<PathBuf, String>),
}

/// The "Check for updates" window.
enum UpdateView {
    Checking,
    UpToDate,
    Available(update::Release),
    Downloading(update::Release),
    Failed(String),
}

#[derive(Clone, Copy, PartialEq)]
enum LoadFor {
    /// The last scan, shown while a fresh one runs.
    Startup,
    Compare,
    Open,
}

enum Job {
    Idle,
    /// `background`: a refresh; the tree on screen stays until it finishes.
    Scanning { progress: Arc<Progress>, started: Instant, fast: bool, background: bool },
    Rescanning { progress: Arc<Progress> },
    Deleting { name: String },
    Loading { what: String },
    Bulk { label: String },
}

/// What a scan covers: one folder, or every drive letter of a storage pool.
#[derive(Clone, PartialEq)]
enum Target {
    Path(PathBuf),
    Pool { name: String, roots: Vec<PathBuf> },
}

impl Target {
    fn key(&self) -> String {
        match self {
            Target::Path(p) => snapshot::key_for_path(p),
            Target::Pool { roots, .. } => snapshot::key_for_pool(roots),
        }
    }
    fn label(&self) -> String {
        match self {
            Target::Path(p) => p.display().to_string(),
            Target::Pool { name, roots } => {
                let letters: Vec<String> = roots
                    .iter()
                    .map(|r| r.display().to_string().trim_end_matches('\\').to_string())
                    .collect();
                format!("{name} ({})", letters.join(" "))
            }
        }
    }
    fn disk_path(&self) -> PathBuf {
        match self {
            Target::Path(p) => p.clone(),
            Target::Pool { roots, .. } => roots.first().cloned().unwrap_or_default(),
        }
    }
    /// For settings.ini (`|` separates list items there, so use `>`).
    fn to_setting(&self) -> String {
        match self {
            Target::Path(p) => p.display().to_string(),
            Target::Pool { name, roots } => {
                let mut s = format!("pool>{}", name.replace(['>', '|'], " "));
                for r in roots {
                    s.push('>');
                    s.push_str(&r.display().to_string());
                }
                s
            }
        }
    }
    fn from_setting(s: &str) -> Target {
        if let Some(rest) = s.strip_prefix("pool>") {
            let mut parts = rest.split('>');
            let name = parts.next().unwrap_or("Pool").to_string();
            let roots: Vec<PathBuf> = parts.filter(|p| !p.is_empty()).map(PathBuf::from).collect();
            if !roots.is_empty() {
                return Target::Pool { name, roots };
            }
        }
        Target::Path(PathBuf::from(platform::normalize(s)))
    }
    fn from_header(h: &snapshot::Header) -> Target {
        if h.roots.is_empty() {
            Target::Path(h.root_path.clone())
        } else {
            Target::Pool {
                name: h.label.clone(),
                roots: h.roots.clone(),
            }
        }
    }
}

/// A comparison with an earlier saved scan.
struct CompareState {
    old: Tree,
    created: i64,
    /// For each node of the current tree, its size then (u64::MAX = new).
    matched: Vec<u64>,
    gone: u64,
    gen: u64,
    computed: Instant,
}

#[derive(Clone, Copy, PartialEq)]
enum ExportKind {
    Csv,
    Excel,
    Html,
}

enum BulkOp {
    Delete(bool),
    Move(PathBuf),
}

struct BulkAsk {
    ids: Vec<u32>,
    permanent: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum RTab {
    Home,
    Scan,
    Tools,
    View,
    Help,
    Details,
}

#[derive(Clone, Copy, PartialEq)]
enum VTab {
    Chart,
    Details,
    Extensions,
    Age,
    Top,
}

#[derive(Clone, Copy, PartialEq)]
enum SortBy {
    Name,
    Size,
    Alloc,
    Files,
    Modified,
    Change,
}

#[derive(Clone, Copy, PartialEq)]
enum ChartColour {
    Type,
    Level,
}

enum Action {
    Select(u32),
    Click { id: u32, ctrl: bool, shift: bool },
    SelectAll,
    ClearSelection,
    AskBulk(bool),
    MoveSelection,
    CopyPaths,
    ScanPool(String, Vec<PathBuf>),
    FindDuplicates,
    FindDuplicatesIn(u32),
    MoveOne(u32),
    FindEmpty,
    OpenScans,
    SaveScan,
    StopCompare,
    Navigate(u32),
    Back,
    Forward,
    Up,
    Open(u32),
    Reveal(u32),
    CopyPath(u32),
    Properties(u32),
    Cmd(u32),
    Rescan(u32),
    RefreshAll,
    RemoveScan,
    ScanHere(u32),
    ScanPath(PathBuf),
    Browse,
    Stop,
    AskDelete(u32, bool),
    ToggleExpand(u32),
    ExpandAll,
    CollapseAll,
    FilterExt(String),
    RunAsAdmin,
    Unlock(u32, UnlockMode),
    OpenOptions,
    OpenCleanup,
    EmptyRecycleBin,
    Export(ExportKind),
    CopyList,
    SetSort(SortBy),
    SetRTab(RTab),
    SetVTab(VTab),
    SetChart(ChartColour, u8),
    TogglePool(String),
    ToggleFileMenu,
    About,
    Shortcuts,
    CheckUpdates,
    ShowUpdate,
    Report(u32),
    Exit,
}

/// The "Details as text" window.
struct ReportState {
    id: u32,
    types: bool,
    folders: bool,
    top: bool,
    top_n: usize,
    text: String,
    dirty: bool,
}

struct ScanStats {
    files: u64,
    dirs: u64,
    errors: u64,
    secs: f64,
    cancelled: bool,
    fast: bool,
}

struct PendingDelete {
    node: u32,
    permanent: bool,
}

struct TypeRow {
    ext: String,
    kind: &'static str,
    size: u64,
    count: u64,
}

struct AgeRow {
    label: &'static str,
    size: u64,
    count: u64,
}

struct SearchCache {
    key: (Filters, u32, u64),
    rows: Vec<u32>,
    total: usize,
}


type MapKey = (u32, u64, i32, i32, u8, u8);

pub struct App {
    settings: Settings,
    pal: Pal,
    dark_now: bool,
    last_theme_check: Instant,
    is_admin: bool,

    tree: Option<Tree>,
    current: u32,
    selected: Option<u32>,
    expanded: HashSet<u32>,
    pending: HashSet<u32>,
    back: Vec<u32>,
    fwd: Vec<u32>,
    cluster: u64,

    path_input: String,
    drives: Vec<DriveRow>,
    rtab: RTab,
    vtab: VTab,
    file_menu: bool,
    show_filters: bool,
    filters: Filters,
    sort: SortBy,
    sort_desc: bool,
    chart_colour: ChartColour,
    chart_depth: u8,

    job: Job,
    tx: mpsc::Sender<Msg>,
    rx: mpsc::Receiver<Msg>,
    stats: Option<ScanStats>,
    message: Option<(String, bool)>,
    disk: Option<(u64, u64)>,

    search: Option<SearchCache>,
    types: Option<((u32, u64), Vec<TypeRow>)>,
    largest: Option<((u32, u64, usize), Vec<u32>)>,
    ages: Option<((u32, u64), Vec<AgeRow>)>,
    map_cache: RefCell<Option<(MapKey, Vec<Block>)>>,
    chart_menu_node: RefCell<Option<u32>>,
    /// Where each folder's list was scrolled to (top row) and which item
    /// was selected, so going back returns to the same spot.
    view_pos: HashMap<u32, (usize, Option<u32>)>,
    /// Top visible row of the Details list last frame, and its folder.
    seen_row: Cell<(u32, usize)>,
    /// Scroll the Details list to this row once, for this folder.
    restore_row: Cell<Option<(u32, usize)>>,

    open_pools: HashSet<String>,
    pending_delete: Option<PendingDelete>,
    options: Option<OptionsView>,
    unlock: Option<UnlockView>,
    cleanup: Option<CleanupView>,
    about: bool,
    shortcuts: bool,
    report: Option<ReportState>,
    logo: Option<egui::TextureHandle>,

    egui_ctx: egui::Context,
    target: Option<Target>,
    watcher: Option<watch::Watcher>,
    /// Size of each scan target the first time it was fully scanned since
    /// Flash Size opened: (size, allocated).
    baseline: HashMap<String, (u64, u64)>,
    /// A refresh being built while the old tree stays on screen.
    incoming: Option<Tree>,
    /// Showing a saved scan from this time (not a live one).
    cached_from: Option<i64>,
    multi: HashSet<u32>,
    anchor: Option<u32>,
    last_rows: RefCell<Vec<u32>>,
    compare: Option<CompareState>,
    owners: RefCell<(u64, HashMap<u32, Option<String>>)>,
    owner_budget: Cell<u32>,
    owner_waiting: Cell<bool>,
    dupes: Option<DupesView>,
    dupes_ask: Option<String>,
    empty: Option<EmptyView>,
    scans: Option<ScansView>,
    bulk_ask: Option<BulkAsk>,
    /// Changes seen on disk, applied every few seconds so big trees
    /// aren't re-laid-out constantly.
    watch_buf: Vec<watch::Change>,
    watch_applied: Instant,
    update_view: Option<UpdateView>,
    /// A newer version found by the check at startup.
    update_notice: Option<update::Release>,
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// "+1.2 GB" (grown), "−300 MB" (shrunk), "new", with a colour.
fn delta_text(d: Option<i128>, p: &Pal) -> (String, Color32) {
    match d {
        None => ("new".into(), p.accent),
        Some(0) => ("—".into(), p.muted),
        Some(d) if d > 0 => (format!("+{}", fmt::size(d as u64)), p.warn),
        Some(d) => (format!("−{}", fmt::size(d.unsigned_abs() as u64)), p.ok),
    }
}

fn load_drives(s: &Settings) -> Vec<DriveRow> {
    crate::drives::rows(platform::drive_infos(), s.group_pools, s.hide_no_media)
}

pub fn resolve_dark(s: &Settings) -> bool {
    match s.theme {
        ThemeMode::Dark => true,
        ThemeMode::Light => false,
        ThemeMode::Auto => !platform::system_light_theme().unwrap_or(false),
    }
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, start: Option<PathBuf>, settings: Settings) -> Self {
        theme::setup_fonts(&cc.egui_ctx);
        let dark = resolve_dark(&settings);
        let pal = theme::palette(dark, settings.accent);
        theme::apply(&cc.egui_ctx, &pal, settings.compact, settings.animations);

        let is_admin = platform::is_admin();
        let title = if is_admin {
            "Flash Size (Administrator)"
        } else {
            "Flash Size"
        };
        cc.egui_ctx
            .send_viewport_cmd(egui::ViewportCommand::Title(title.into()));

        let drives = load_drives(&settings);
        let default_path = drives
            .iter()
            .find(|d| d.first_root().starts_with('C'))
            .or(drives.first())
            .map(|d| d.first_root().to_string())
            .unwrap_or_else(|| "C:\\".into());
        let (tx, rx) = mpsc::channel();

        let start_target: Option<Target> = match start {
            Some(p) => Some(Target::Path(PathBuf::from(platform::normalize(&p.to_string_lossy())))),
            None => {
                use crate::settings::StartAction;
                let list = match settings.start_action {
                    StartAction::Nothing => Vec::new(),
                    StartAction::LastPaths => settings.last_paths.clone(),
                    StartAction::Fixed => settings.start_paths.clone(),
                };
                list.first().map(|s| Target::from_setting(s))
            }
        };

        let mut app = Self {
            pal,
            dark_now: dark,
            last_theme_check: Instant::now(),
            is_admin,
            tree: None,
            current: NONE,
            selected: None,
            expanded: HashSet::new(),
            pending: HashSet::new(),
            back: Vec::new(),
            fwd: Vec::new(),
            cluster: 4096,
            path_input: start_target.as_ref().map(|t| t.label()).unwrap_or(default_path),
            drives,
            open_pools: HashSet::new(),
            rtab: RTab::Home,
            vtab: VTab::Details,
            file_menu: false,
            show_filters: false,
            filters: Filters::default(),
            sort: SortBy::Size,
            sort_desc: true,
            chart_colour: ChartColour::Type,
            chart_depth: 3,
            job: Job::Idle,
            tx,
            rx,
            stats: None,
            message: None,
            disk: None,
            search: None,
            types: None,
            largest: None,
            ages: None,
            map_cache: RefCell::new(None),
            chart_menu_node: RefCell::new(None),
            view_pos: HashMap::new(),
            seen_row: Cell::new((NONE, 0)),
            restore_row: Cell::new(None),
            pending_delete: None,
            options: None,
            unlock: None,
            cleanup: None,
            about: false,
            shortcuts: false,
            report: None,
            logo: logo_texture(&cc.egui_ctx),
            settings,
            egui_ctx: cc.egui_ctx.clone(),
            target: None,
            watcher: None,
            baseline: HashMap::new(),
            incoming: None,
            cached_from: None,
            multi: HashSet::new(),
            anchor: None,
            last_rows: RefCell::new(Vec::new()),
            compare: None,
            owners: RefCell::new((0, HashMap::new())),
            owner_budget: Cell::new(0),
            owner_waiting: Cell::new(false),
            dupes: None,
            dupes_ask: None,
            empty: None,
            scans: None,
            bulk_ask: None,
            watch_buf: Vec::new(),
            watch_applied: Instant::now(),
            update_view: None,
            update_notice: None,
        };
        if app.settings.check_updates {
            app.check_updates(false);
        }
        if app.settings.size_mode == SizeMode::Allocated {
            app.sort = SortBy::Alloc;
        }
        if let Some(tg) = start_target {
            app.start_target(tg, false);
        }
        app
    }

    /// Show results now? (With live results off, wait for the scan to finish.)
    fn show_tree(&self) -> bool {
        self.tree.is_some() && (self.settings.live_results || !self.scanning() || self.background())
    }

    /// A refresh is running behind the tree on screen.
    fn background(&self) -> bool {
        matches!(self.job, Job::Scanning { background: true, .. })
    }

    fn busy(&self) -> bool {
        !matches!(self.job, Job::Idle)
    }

    fn scanning(&self) -> bool {
        matches!(self.job, Job::Scanning { .. })
    }

    fn invalidate(&mut self) {
        self.search = None;
        self.types = None;
        self.largest = None;
        self.ages = None;
        *self.map_cache.borrow_mut() = None;
        self.owners.borrow_mut().1.clear();
    }

    /// Forget everything about the view of the old tree.
    fn reset_view(&mut self) {
        self.selected = None;
        self.pending.clear();
        self.back.clear();
        self.fwd.clear();
        self.view_pos.clear();
        self.restore_row.set(None);
        self.multi.clear();
        self.anchor = None;
        self.invalidate();
    }

    /// After items were added or removed: move off anything that's gone.
    fn fix_ids(&mut self) {
        let Some(t) = &self.tree else { return };
        let mut cur = self.current;
        while !t.is_live(cur) {
            let p = t.nodes.get(cur as usize).map(|n| n.parent).unwrap_or(NONE);
            if p == NONE {
                cur = t.root;
                break;
            }
            cur = p;
        }
        self.current = cur;
        if let Some(s) = self.selected {
            if !t.is_live(s) {
                self.selected = None;
            }
        }
        self.multi.retain(|&m| t.is_live(m));
        self.back.retain(|&b| t.is_live(b));
        self.fwd.retain(|&f| t.is_live(f));
        let report_gone = self.report.as_ref().map(|r| !t.is_live(r.id)).unwrap_or(false);
        if report_gone {
            self.report = None;
        }
    }

    /// The items the next action applies to: the ticked set, or the selection.
    fn selection(&self) -> Vec<u32> {
        if self.multi.len() > 1 {
            let mut v: Vec<u32> = self.multi.iter().copied().collect();
            v.sort_unstable();
            v
        } else {
            self.selected.into_iter().collect()
        }
    }

    fn refresh_disk(&mut self) {
        self.disk = self.tree.as_ref().and_then(|t| platform::disk_space(&t.disk_path()));
    }

    fn save_settings(&mut self) {
        if let Err(e) = self.settings.save() {
            self.message = Some((format!("Couldn't save settings: {e}"), true));
        }
    }

    fn apply_theme(&mut self, ctx: &egui::Context) {
        self.dark_now = resolve_dark(&self.settings);
        self.pal = theme::palette(self.dark_now, self.settings.accent);
        theme::apply(ctx, &self.pal, self.settings.compact, self.settings.animations);
    }

    fn apply_settings(&mut self, s: Settings, ctx: &egui::Context) {
        let ctx_changed = s.ctx_folders != self.settings.ctx_folders
            || s.ctx_drives != self.settings.ctx_drives
            || s.ctx_background != self.settings.ctx_background
            || s.ctx_unlock != self.settings.ctx_unlock
            || s.ctx_force != self.settings.ctx_force;
        let drives_changed = s.group_pools != self.settings.group_pools
            || s.hide_no_media != self.settings.hide_no_media;
        self.settings = s;
        if drives_changed {
            self.drives = load_drives(&self.settings);
        }
        self.save_settings();
        self.apply_theme(ctx);
        self.invalidate();
        if ctx_changed {
            match shell::apply(&self.settings) {
                Ok(()) => self.message = Some(("Right-click menu updated".into(), false)),
                Err(e) => {
                    self.message = Some((format!("Couldn't update the right-click menu: {e}"), true))
                }
            }
        }
    }

    fn path(&self, id: u32) -> Option<PathBuf> {
        self.tree
            .as_ref()
            .map(|t| t.path_of(id))
            .filter(|p| !p.as_os_str().is_empty())
    }

    // ---------- values shown in the size column ----------

    fn bytes_of(&self, n: &Node) -> u64 {
        match self.settings.size_mode {
            SizeMode::Allocated => n.alloc,
            _ => n.size,
        }
    }

    fn weight(&self, n: &Node) -> u64 {
        match self.settings.size_mode {
            SizeMode::Files => {
                if n.is_dir {
                    n.files
                } else {
                    1
                }
            }
            _ => self.bytes_of(n),
        }
    }

    fn size_text(&self, b: u64) -> String {
        fmt::size_in(b, self.settings.unit, self.settings.decimals)
    }

    fn value_text(&self, t: &Tree, id: u32) -> String {
        let n = &t.nodes[id as usize];
        match self.settings.size_mode {
            SizeMode::Size | SizeMode::Allocated => self.size_text(self.bytes_of(n)),
            SizeMode::Files => {
                if n.is_dir {
                    fmt::count(n.files)
                } else {
                    "1".into()
                }
            }
            SizeMode::Percent => {
                let p = if n.parent == NONE {
                    100.0
                } else {
                    let pv = self.bytes_of(&t.nodes[n.parent as usize]);
                    if pv > 0 {
                        self.bytes_of(n) as f64 * 100.0 / pv as f64
                    } else {
                        0.0
                    }
                };
                format!("{p:.1} %")
            }
        }
    }

    fn frac_of_parent(&self, t: &Tree, id: u32) -> f32 {
        let n = &t.nodes[id as usize];
        if n.parent == NONE {
            return 1.0;
        }
        let pv = self.weight(&t.nodes[n.parent as usize]);
        if pv == 0 {
            0.0
        } else {
            (self.weight(n) as f64 / pv as f64) as f32
        }
    }

    fn is_bold(&self, t: &Tree, id: u32) -> bool {
        if self.settings.bold_threshold <= 0.0 {
            return false;
        }
        let root = self.bytes_of(&t.nodes[t.root as usize]);
        root > 0
            && self.bytes_of(&t.nodes[id as usize]) as f64 * 100.0 / root as f64
                >= self.settings.bold_threshold as f64
    }

    fn name_colour(&self, t: &Tree, id: u32) -> Color32 {
        let n = &t.nodes[id as usize];
        if self.settings.long_paths_red && t.path_of(id).as_os_str().len() > 260 {
            return self.pal.red;
        }
        if (self.settings.system_blue && n.is_system())
            || (self.settings.compressed_blue && n.is_compressed())
        {
            return self.pal.sys;
        }
        self.pal.text
    }

    fn sort_ids(&self, t: &Tree, ids: &mut [u32], by: SortBy, desc: bool) {
        ids.sort_by(|&a, &b| {
            let (na, nb) = (&t.nodes[a as usize], &t.nodes[b as usize]);
            let o = match by {
                SortBy::Name => na
                    .name
                    .to_lowercase()
                    .cmp(&nb.name.to_lowercase()),
                SortBy::Size => na.size.cmp(&nb.size),
                SortBy::Alloc => na.alloc.cmp(&nb.alloc),
                SortBy::Files => na.files.cmp(&nb.files),
                SortBy::Modified => na.modified.cmp(&nb.modified),
                SortBy::Change => self.change_key(a, na).cmp(&self.change_key(b, nb)),
            };
            if desc {
                o.reverse()
            } else {
                o
            }
        });
    }

    /// Growth since the compared scan (new items count as all growth).
    fn change_key(&self, id: u32, n: &Node) -> i128 {
        match self.change_of(id, n) {
            Some(Some(d)) => d,
            Some(None) => n.size as i128,
            None => 0,
        }
    }

    /// None: not comparing. Some(None): new since then. Some(Some(d)): change.
    fn change_of(&self, id: u32, n: &Node) -> Option<Option<i128>> {
        let c = self.compare.as_ref()?;
        let old = c.matched.get(id as usize).copied().unwrap_or(u64::MAX);
        Some(if old == u64::MAX {
            None
        } else {
            Some(n.size as i128 - old as i128)
        })
    }

    /// Children shown for a folder, after "hide" options and sorting.
    fn visible_children(&self, t: &Tree, id: u32, dirs_only: bool) -> Vec<u32> {
        let below = self.settings.hide_below();
        let mut v: Vec<u32> = t.nodes[id as usize]
            .children
            .iter()
            .copied()
            .filter(|&c| {
                let n = &t.nodes[c as usize];
                if dirs_only && !n.is_dir {
                    return false;
                }
                if below > 0 && self.bytes_of(n) < below {
                    return false;
                }
                if self.settings.hide_empty && n.is_dir && n.files == 0 && !self.pending.contains(&c) {
                    return false;
                }
                true
            })
            .collect();
        if self.settings.sort_by_name {
            self.sort_ids(t, &mut v, SortBy::Name, false);
        } else {
            let by = if self.settings.size_mode == SizeMode::Allocated {
                SortBy::Alloc
            } else if self.settings.size_mode == SizeMode::Files {
                SortBy::Files
            } else {
                SortBy::Size
            };
            self.sort_ids(t, &mut v, by, true);
        }
        v
    }

    // ---------- background jobs ----------

    fn start_scan(&mut self, path: PathBuf, _ctx: &egui::Context) {
        let path = PathBuf::from(platform::normalize(&path.to_string_lossy()));
        self.start_target(Target::Path(path), false);
    }

    fn scan_ctx(&self, progress: Arc<Progress>, hardlinks: bool) -> ScanCtx {
        let mut c = ScanCtx::new(progress, self.cluster, scan::compile_excludes(&self.settings.excludes));
        c.hardlinks = hardlinks;
        c
    }

    /// Scan a folder or pool. If it was scanned before (and the option is
    /// on), show that saved scan at once and refresh it in the background.
    fn start_target(&mut self, target: Target, background: bool) {
        if self.busy() {
            return;
        }
        if !background && self.settings.instant_reopen {
            if let Some(h) = snapshot::list(&target.key()).into_iter().next() {
                self.watcher = None;
                self.watch_buf.clear();
                self.compare = None;
                self.target = Some(target);
                self.load_saved(h.file, LoadFor::Startup);
                return;
            }
        }
        self.scan_now(target, background);
    }

    /// Scan a folder or pool. With `background`, the tree on screen stays
    /// until the new one is complete.
    fn scan_now(&mut self, target: Target, background: bool) {
        if self.busy() {
            return;
        }
        match &target {
            Target::Path(p) => {
                if !p.is_dir() {
                    self.message = Some((format!("Folder not found: {}", p.display()), true));
                    return;
                }
            }
            Target::Pool { roots, .. } => {
                if !roots.iter().any(|r| r.is_dir()) {
                    self.message = Some(("None of the pool's drives can be read".into(), true));
                    return;
                }
            }
        }
        let background = background && self.tree.is_some();
        self.watcher = None;
        self.watch_buf.clear();
        self.path_input = target.label();
        self.message = None;
        if !background {
            self.tree = None;
            self.cached_from = None;
            self.compare = None;
            self.reset_view();
        }
        self.incoming = None;

        let progress = Arc::new(Progress::default());
        self.cluster = platform::cluster_size(&target.disk_path());
        let fast = match &target {
            Target::Path(p) => self.settings.fast_ntfs && self.is_admin && crate::mft::drive_letter(p).is_some(),
            Target::Pool { .. } => false,
        };
        let sctx = Arc::new(self.scan_ctx(progress.clone(), self.settings.hardlinks_once && !fast));
        let tx = self.tx.clone();
        let ctx2 = self.egui_ctx.clone();
        let t2 = target.clone();
        let spawned = std::thread::Builder::new()
            .name("scan".into())
            .stack_size(64 << 20)
            .spawn(move || {
                let send = move |ev| {
                    let _ = tx.send(Msg::Scan(ev));
                    ctx2.request_repaint();
                };
                match t2 {
                    Target::Path(p) => scan::run_scan(p, sctx, fast, send),
                    Target::Pool { name, roots } => scan::run_pool_scan(name, roots, sctx, send),
                }
            });
        if spawned.is_ok() {
            self.job = Job::Scanning {
                progress,
                started: Instant::now(),
                fast,
                background,
            };
            self.settings.last_paths = vec![target.to_setting()];
            self.save_settings();
            self.target = Some(target);
        }
    }

    fn start_rescan(&mut self, id: u32, ctx: &egui::Context) {
        if self.busy() {
            return;
        }
        let Some(t) = &self.tree else { return };
        if !t.nodes[id as usize].is_dir {
            return;
        }
        if id == t.root {
            if let Some(tg) = self.target.clone() {
                self.start_target(tg, true);
            }
            return;
        }
        let path = t.path_of(id);
        let progress = Arc::new(Progress::default());
        let sctx = Arc::new(self.scan_ctx(progress.clone(), self.settings.hardlinks_once));
        let tx = self.tx.clone();
        let ctx2 = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("rescan".into())
            .stack_size(64 << 20)
            .spawn(move || {
                let children = scan::scan_children(&path, &sctx);
                let _ = tx.send(Msg::Rescanned { node: id, children });
                ctx2.request_repaint();
            });
        if spawned.is_ok() {
            self.job = Job::Rescanning { progress };
        }
    }

    /// Ask GitHub for the latest release in the background.
    fn check_updates(&mut self, manual: bool) {
        if manual {
            self.update_view = Some(UpdateView::Checking);
        }
        let tx = self.tx.clone();
        let ctx = self.egui_ctx.clone();
        let _ = std::thread::Builder::new().name("update".into()).spawn(move || {
            let r = update::latest();
            let _ = tx.send(Msg::Update(r, manual));
            ctx.request_repaint();
        });
    }

    fn download_update(&mut self, r: update::Release) {
        let Some((url, name)) = r.installer.clone() else {
            platform::open(Path::new(&r.page));
            return;
        };
        let sha256 = r.sha256.clone();
        self.update_view = Some(UpdateView::Downloading(r));
        let tx = self.tx.clone();
        let ctx = self.egui_ctx.clone();
        let _ = std::thread::Builder::new().name("download".into()).spawn(move || {
            let res = update::download(&url, &name, &sha256);
            let _ = tx.send(Msg::UpdateDownloaded(res));
            ctx.request_repaint();
        });
    }

    fn update_window(&mut self, ctx: &egui::Context) {
        let p = self.pal;
        let Some(view) = &self.update_view else { return };
        let mut open = true;
        let mut close = false;
        let mut get: Option<update::Release> = None;
        let mut again = false;
        egui::Window::new("Check for updates")
            .id(egui::Id::new("update_window"))
            .collapsible(false)
            .resizable(false)
            .default_width(520.0)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .open(&mut open)
            .show(ctx, |ui| {
                ui.set_width(520.0);
                ui.label(RichText::new(format!("You have version {}", update::current())).color(p.muted));
                ui.add_space(6.0);
                match view {
                    UpdateView::Checking => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Checking GitHub for a newer version…");
                        });
                    }
                    UpdateView::UpToDate => {
                        ui.horizontal(|ui| {
                            icon(ui, glyph::CHECK, 16.0, p.ok);
                            ui.label(RichText::new("Flash Size is up to date.").font(theme::bold_font(14.0)));
                        });
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui.button("Check again").clicked() {
                                again = true;
                            }
                            if ui.button("Close").clicked() {
                                close = true;
                            }
                        });
                    }
                    UpdateView::Failed(e) => {
                        ui.horizontal(|ui| {
                            icon(ui, glyph::WARNING, 16.0, p.warn);
                            ui.label(RichText::new("Couldn't check for updates").font(theme::bold_font(14.0)));
                        });
                        ui.label(RichText::new(e).color(p.muted));
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui.button("Try again").clicked() {
                                again = true;
                            }
                            if ui.button("Open releases page").clicked() {
                                platform::open(Path::new(&format!("https://github.com/{}/releases", update::REPO)));
                            }
                        });
                    }
                    UpdateView::Available(r) | UpdateView::Downloading(r) => {
                        let downloading = matches!(view, UpdateView::Downloading(_));
                        ui.horizontal(|ui| {
                            icon(ui, glyph::REFRESH, 16.0, p.accent);
                            ui.label(
                                RichText::new(format!("Version {} is available", r.version))
                                    .font(theme::bold_font(15.0)),
                            );
                        });
                        if !r.notes.trim().is_empty() {
                            ui.add_space(6.0);
                            egui::Frame::none()
                                .fill(p.card)
                                .rounding(6.0)
                                .stroke(Stroke::new(1.0_f32, p.border))
                                .inner_margin(egui::Margin::same(10.0))
                                .show(ui, |ui| {
                                    egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                                        for line in r.notes.lines() {
                                            let l = line.trim_end();
                                            if let Some(h) = l.strip_prefix("## ").or_else(|| l.strip_prefix("# ")) {
                                                ui.label(RichText::new(h).font(theme::bold_font(13.5)));
                                            } else if let Some(b) = l.strip_prefix("- ").or_else(|| l.strip_prefix("* ")) {
                                                ui.label(format!("•  {}", b.replace("**", "").replace('*', "")));
                                            } else if !l.is_empty() {
                                                ui.label(l.replace("**", ""));
                                            }
                                        }
                                    });
                                });
                        }
                        ui.add_space(8.0);
                        if downloading {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label("Downloading the installer…");
                            });
                        } else {
                            ui.horizontal(|ui| {
                                let label = if r.installer.is_some() { "Download and install" } else { "Open download page" };
                                let b = egui::Button::new(RichText::new(label).color(p.on_accent)).fill(p.accent);
                                if ui.add(b).clicked() {
                                    get = Some(r.clone());
                                }
                                if ui.button("Release page").clicked() {
                                    platform::open(Path::new(&r.page));
                                }
                                if ui.button("Later").clicked() {
                                    close = true;
                                }
                            });
                            if r.installer.is_some() {
                                ui.label(
                                    RichText::new("The installer opens and Flash Size closes so it can be updated. Your settings are kept.")
                                        .color(p.muted)
                                        .size(11.5),
                                );
                            }
                        }
                    }
                }
            });
        if !open || close {
            self.update_view = None;
        }
        if again {
            self.check_updates(true);
        }
        if let Some(r) = get {
            self.download_update(r);
        }
    }

    /// Read a saved scan in the background.
    fn load_saved(&mut self, file: PathBuf, purpose: LoadFor) {
        if self.busy() {
            self.message = Some(("Wait for the current task to finish first".into(), true));
            return;
        }
        let tx = self.tx.clone();
        let ctx = self.egui_ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("load".into())
            .stack_size(64 << 20)
            .spawn(move || {
                let result = snapshot::load(&file).map_err(|e| e.to_string());
                let _ = tx.send(Msg::Loaded { purpose, result });
                ctx.request_repaint();
            });
        if spawned.is_ok() {
            self.job = Job::Loading {
                what: match purpose {
                    LoadFor::Startup => "Opening the last scan…",
                    LoadFor::Compare => "Loading the earlier scan…",
                    LoadFor::Open => "Opening the saved scan…",
                }
                .into(),
            };
        }
    }

    /// Put a saved scan on screen.
    fn show_loaded(&mut self, h: &snapshot::Header, tree: Tree) {
        self.watcher = None;
        self.reset_view();
        self.cluster = platform::cluster_size(&tree.disk_path());
        self.current = tree.root;
        self.expanded.clear();
        self.expanded.insert(tree.root);
        self.path_input = Target::from_header(h).label();
        self.tree = Some(tree);
        self.cached_from = Some(h.created);
        self.stats = None;
        self.refresh_disk();
        self.recompute_compare(true);
    }

    /// Swap in a finished background refresh, staying in the same folder.
    fn swap_in(&mut self, new: Tree) {
        let old_cur = self.tree.as_ref().map(|t| t.path_of(self.current));
        let old_sel = match (&self.tree, self.selected) {
            (Some(t), Some(s)) => Some(t.path_of(s)),
            _ => None,
        };
        self.reset_view();
        let cur = old_cur.and_then(|p| new.find_path(&p)).unwrap_or(new.root);
        self.selected = old_sel.and_then(|p| new.find_path(&p));
        self.expanded.clear();
        let mut a = cur;
        while a != NONE {
            self.expanded.insert(a);
            a = new.nodes[a as usize].parent;
        }
        self.current = cur;
        self.tree = Some(new);
        self.cached_from = None;
        self.refresh_disk();
        self.recompute_compare(true);
    }

    /// A full scan finished: remember its size, save it, start watching.
    fn after_full_scan(&mut self) {
        let Some(t) = &self.tree else { return };
        let key = snapshot::key_of(t);
        let root = &t.nodes[t.root as usize];
        self.baseline.entry(key).or_insert((root.size, root.alloc));
        if self.settings.save_scans {
            self.save_now(false);
        }
        self.start_watcher();
    }

    fn save_now(&mut self, manual: bool) {
        let Some(t) = &self.tree else { return };
        let key = snapshot::key_of(t);
        let created = now_secs();
        let bytes = snapshot::to_bytes(t, created);
        let keep = self.settings.keep_scans;
        let tx = self.tx.clone();
        let ctx = self.egui_ctx.clone();
        let _ = std::thread::Builder::new().name("save".into()).spawn(move || {
            let r = snapshot::save_bytes(&key, created, &bytes, keep).map_err(|e| e.to_string());
            let _ = tx.send(Msg::Saved(r, manual));
            ctx.request_repaint();
        });
    }

    fn start_watcher(&mut self) {
        self.watcher = None;
        if !self.settings.watch_changes || self.cached_from.is_some() {
            return;
        }
        let Some(t) = &self.tree else { return };
        let roots = if t.is_pool() { t.roots.clone() } else { vec![t.root_path.clone()] };
        let c = Arc::new(self.scan_ctx(Arc::new(Progress::default()), false));
        let tx = self.tx.clone();
        let ctx = self.egui_ctx.clone();
        self.watcher = watch::start(roots, c, move |m| {
            let _ = tx.send(Msg::Watch(m));
            ctx.request_repaint();
        });
    }

    /// Apply changes the watcher saw on disk.
    fn apply_changes(&mut self, list: Vec<watch::Change>) {
        let Some(t) = self.tree.as_mut() else { return };
        let mut any = false;
        for c in list {
            match (t.find_path(&c.path), c.entry) {
                (Some(id), None) => {
                    if !t.is_protected(id) {
                        t.remove(id);
                        any = true;
                    }
                }
                (Some(id), Some(raw)) => {
                    let (is_dir, attrs, size, alloc, modified) = {
                        let n = &t.nodes[id as usize];
                        (n.is_dir, n.attrs, n.size, n.alloc, n.modified)
                    };
                    if is_dir && raw.is_dir {
                        // Contents are reported one by one.
                    } else if !is_dir && !raw.is_dir {
                        if attrs & scan::ATTR_HARDLINK == 0
                            && (size != raw.size || alloc != raw.alloc || modified != raw.modified)
                        {
                            t.update_file(id, raw.size, raw.alloc, raw.modified, raw.attrs);
                            any = true;
                        }
                    } else if !t.is_protected(id) {
                        let parent = t.nodes[id as usize].parent;
                        t.remove(id);
                        t.add_child(parent, raw);
                        any = true;
                    }
                }
                (None, Some(raw)) => {
                    if let Some(pid) = c.path.parent().and_then(|pp| t.find_path(pp)) {
                        if t.nodes[pid as usize].is_dir {
                            t.add_child(pid, raw);
                            any = true;
                        }
                    }
                }
                (None, None) => {}
            }
        }
        if any {
            self.fix_ids();
            self.invalidate();
            self.refresh_disk();
        }
    }

    /// Items deleted or moved elsewhere: take them out of the tree.
    fn remove_paths(&mut self, paths: &[PathBuf]) {
        let Some(t) = self.tree.as_mut() else { return };
        for p in paths {
            if let Some(id) = t.find_path(p) {
                if !t.is_protected(id) {
                    t.remove(id);
                }
            }
        }
        self.fix_ids();
        self.invalidate();
        self.refresh_disk();
    }

    fn recompute_compare(&mut self, force: bool) {
        let (Some(t), Some(c)) = (&self.tree, self.compare.as_mut()) else { return };
        if !force && (c.gen == t.generation || c.computed.elapsed() < Duration::from_secs(5)) {
            return;
        }
        let (m, g) = snapshot::match_old(&c.old, t);
        c.matched = m;
        c.gone = g;
        c.gen = t.generation;
        c.computed = Instant::now();
    }

    /// Delete or move several items in the background.
    fn start_bulk(&mut self, ids: Vec<u32>, op: BulkOp) {
        if self.busy() {
            return;
        }
        let Some(t) = &self.tree else { return };
        let set: HashSet<u32> = ids.iter().copied().collect();
        let items: Vec<(PathBuf, bool, u64)> = ids
            .iter()
            .copied()
            .filter(|&id| {
                if t.is_protected(id) {
                    return false;
                }
                // Skip items inside another chosen folder.
                let mut p = t.nodes[id as usize].parent;
                while p != NONE {
                    if set.contains(&p) {
                        return false;
                    }
                    p = t.nodes[p as usize].parent;
                }
                true
            })
            .map(|id| {
                let n = &t.nodes[id as usize];
                (t.path_of(id), n.is_dir, n.size)
            })
            .collect();
        if items.is_empty() {
            return;
        }
        let label = match &op {
            BulkOp::Delete(_) => format!("Deleting {} items…", items.len()),
            BulkOp::Move(d) => format!("Moving {} items to {}…", items.len(), d.display()),
        };
        let tx = self.tx.clone();
        let ctx = self.egui_ctx.clone();
        let spawned = std::thread::Builder::new().name("bulk".into()).spawn(move || {
            let mut ok = Vec::new();
            let mut failed = Vec::new();
            for (p, is_dir, size) in items {
                let r = match &op {
                    BulkOp::Delete(permanent) => crate::unlock::delete(&p, is_dir, *permanent),
                    BulkOp::Move(dest) => fileops::move_into(&p, dest).map(|_| ()),
                };
                match r {
                    Ok(()) => ok.push((p, size)),
                    Err(e) => failed.push((p, e)),
                }
            }
            let moved_to = match op {
                BulkOp::Move(d) => Some(d),
                BulkOp::Delete(_) => None,
            };
            let _ = tx.send(Msg::Bulk { ok, failed, moved_to });
            ctx.request_repaint();
        });
        if spawned.is_ok() {
            self.job = Job::Bulk { label };
        }
    }

    fn start_delete(&mut self, id: u32, permanent: bool, ctx: &egui::Context) {
        if self.busy() {
            return;
        }
        let Some(t) = &self.tree else { return };
        if id == t.root {
            return;
        }
        let n = &t.nodes[id as usize];
        let is_dir = n.is_dir;
        let name = n.name.clone();
        let path = t.path_of(id);
        let tx = self.tx.clone();
        let ctx2 = ctx.clone();
        let spawned = std::thread::Builder::new().name("delete".into()).spawn(move || {
            let result = crate::unlock::delete(&path, is_dir, permanent);
            let _ = tx.send(Msg::Deleted { node: id, result });
            ctx2.request_repaint();
        });
        if spawned.is_ok() {
            self.job = Job::Deleting { name };
        }
    }

    fn remap(&mut self, old: u32, new: u32) {
        if self.current == old {
            self.current = new;
        }
        if let Some(v) = self.view_pos.remove(&old) {
            self.view_pos.insert(new, v);
        }
        if self.selected == Some(old) {
            self.selected = Some(new);
        }
        if self.expanded.remove(&old) {
            self.expanded.insert(new);
        }
        if let Some(r) = self.report.as_mut() {
            if r.id == old {
                r.id = new;
                r.dirty = true;
            }
        }
        for v in self.back.iter_mut().chain(self.fwd.iter_mut()) {
            if *v == old {
                *v = new;
            }
        }
    }

    fn poll(&mut self) {
        let mut changed = false;
        while let Ok(msg) = self.rx.try_recv() {
            changed = true;
            match msg {
                Msg::Scan(ScanEvent::Root { tree, pending }) => {
                    if self.background() {
                        self.incoming = Some(tree);
                        continue;
                    }
                    self.disk = platform::disk_space(&tree.disk_path());
                    self.current = tree.root;
                    self.expanded.clear();
                    self.expanded.insert(tree.root);
                    self.pending = pending.into_iter().collect();
                    self.tree = Some(tree);
                }
                Msg::Scan(ScanEvent::Dir { node, children }) => {
                    if self.background() {
                        if let Some(t) = self.incoming.as_mut() {
                            t.replace(node, children);
                        }
                        continue;
                    }
                    let new = match self.tree.as_mut() {
                        Some(t) => t.replace(node, children),
                        None => continue,
                    };
                    self.pending.remove(&node);
                    self.remap(node, new);
                }
                Msg::Scan(ScanEvent::Done { secs, fast, note }) => {
                    let mut cancelled = false;
                    let mut background = false;
                    if let Job::Scanning { progress, background: bg, .. } = &self.job {
                        cancelled = progress.cancel.load(Ordering::Relaxed);
                        background = *bg;
                        self.stats = Some(ScanStats {
                            files: progress.files.load(Ordering::Relaxed),
                            dirs: progress.dirs.load(Ordering::Relaxed),
                            errors: progress.errors.load(Ordering::Relaxed),
                            secs,
                            cancelled,
                            fast,
                        });
                    }
                    self.pending.clear();
                    self.job = Job::Idle;
                    if background {
                        match self.incoming.take() {
                            Some(t) if !cancelled => {
                                self.swap_in(t);
                                self.message = Some(("Updated to the latest scan".into(), false));
                            }
                            _ => {}
                        }
                    }
                    if let Some(n) = note {
                        self.message = Some((n, false));
                    }
                    self.drives = load_drives(&self.settings);
                    if !cancelled {
                        self.after_full_scan();
                    }
                }
                Msg::Rescanned { node, children } => {
                    if let Some(t) = self.tree.as_mut() {
                        let new = t.replace(node, children);
                        self.remap(node, new);
                    }
                    self.refresh_disk();
                    self.job = Job::Idle;
                    self.message = Some(("Folder rescanned".into(), false));
                }
                Msg::Deleted { node, result } => {
                    match result {
                        Ok(()) => {
                            if let Some(t) = self.tree.as_mut() {
                                let freed = t.nodes[node as usize].size;
                                t.remove(node);
                                self.fwd.clear();
                                self.message = Some((format!("Deleted, {} freed", fmt::size(freed)), false));
                            }
                            self.fix_ids();
                            self.refresh_disk();
                        }
                        Err(e) => {
                            self.message = Some((
                                format!("Couldn't delete: {e}. Try Unlock… from the right-click menu."),
                                true,
                            ));
                        }
                    }
                    self.job = Job::Idle;
                }
                Msg::Watch(WatchMsg::Changes(list)) => {
                    if self.cached_from.is_none() && !self.scanning() && self.incoming.is_none() {
                        self.watch_buf.extend(list);
                    }
                }
                Msg::Watch(WatchMsg::Overflow) => {
                    self.message = Some((
                        "Lots of changes at once; some may be missing. Refresh to be sure.".into(),
                        false,
                    ));
                }
                Msg::Watch(WatchMsg::Stopped(m)) => {
                    self.watcher = None;
                    self.message = Some((m, false));
                }
                Msg::Loaded { purpose, result } => {
                    if matches!(self.job, Job::Loading { .. }) {
                        self.job = Job::Idle;
                    }
                    match (purpose, result) {
                        (LoadFor::Startup, Ok((h, tree))) => {
                            self.show_loaded(&h, tree);
                            if let Some(tg) = self.target.clone() {
                                self.scan_now(tg, true);
                            }
                        }
                        (LoadFor::Startup, Err(_)) => {
                            if let Some(tg) = self.target.clone() {
                                self.scan_now(tg, false);
                            }
                        }
                        (LoadFor::Open, Ok((h, tree))) => {
                            self.compare = None;
                            self.target = Some(Target::from_header(&h));
                            self.show_loaded(&h, tree);
                        }
                        (LoadFor::Compare, Ok((h, old))) => {
                            self.compare = Some(CompareState {
                                old,
                                created: h.created,
                                matched: Vec::new(),
                                gone: 0,
                                gen: 0,
                                computed: Instant::now(),
                            });
                            self.recompute_compare(true);
                            self.vtab = VTab::Details;
                            self.sort = SortBy::Change;
                            self.sort_desc = true;
                        }
                        (_, Err(e)) => {
                            self.message = Some((format!("Couldn't open the saved scan: {e}"), true));
                        }
                    }
                }
                Msg::Bulk { ok, failed, moved_to } => {
                    self.job = Job::Idle;
                    let freed: u64 = ok.iter().map(|(_, s)| *s).sum();
                    let paths: Vec<PathBuf> = ok.iter().map(|(p, _)| p.clone()).collect();
                    self.remove_paths(&paths);
                    self.multi.clear();
                    let mut m = match &moved_to {
                        Some(d) => format!("Moved {} items ({}) to {}", ok.len(), fmt::size(freed), d.display()),
                        None => format!("Deleted {} items, {} freed", ok.len(), fmt::size(freed)),
                    };
                    if let Some((p, e)) = failed.first() {
                        m.push_str(&format!(" · {} failed, e.g. {}: {e}", failed.len(), p.display()));
                    }
                    self.message = Some((m, !failed.is_empty()));
                }
                Msg::Update(r, manual) => match r {
                    Ok(rel) if update::newer(&rel.version, update::current()) => {
                        if manual || self.update_view.is_some() {
                            self.update_view = Some(UpdateView::Available(rel.clone()));
                        }
                        self.update_notice = Some(rel);
                    }
                    Ok(_) => {
                        self.update_notice = None;
                        if manual {
                            self.update_view = Some(UpdateView::UpToDate);
                        }
                    }
                    Err(e) => {
                        if manual {
                            self.update_view = Some(UpdateView::Failed(e));
                        }
                    }
                },
                Msg::UpdateDownloaded(r) => match r {
                    Ok(path) => {
                        platform::open(&path);
                        self.egui_ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    Err(e) => self.update_view = Some(UpdateView::Failed(format!("Download failed: {e}"))),
                },
                Msg::Saved(r, manual) => match r {
                    Ok(_) => {
                        if manual {
                            self.message = Some(("Scan saved".into(), false));
                        }
                        if let Some(v) = self.scans.as_mut() {
                            v.refresh();
                        }
                    }
                    Err(e) => self.message = Some((format!("Couldn't save the scan: {e}"), true)),
                },
            }
        }
        if changed {
            self.invalidate();
        }
    }

    // ---------- cached views ----------

    fn ensure_search(&mut self) {
        let Some(t) = &self.tree else { return };
        let key = (self.filters.clone(), self.current, t.generation);
        if self.search.as_ref().map(|s| s.key == key).unwrap_or(false) {
            return;
        }
        let c = self.filters.compile(now_secs());
        let mut matches: Vec<u32> = Vec::new();
        let mut stack: Vec<u32> = t.nodes[self.current as usize].children.clone();
        while let Some(i) = stack.pop() {
            let n = &t.nodes[i as usize];
            if c.matches(n) {
                matches.push(i);
            }
            if n.is_dir && self.filters.subfolders {
                stack.extend(n.children.iter().copied());
            }
        }
        let total = matches.len();
        if total > MAX_RESULTS {
            matches.select_nth_unstable_by(MAX_RESULTS, |a, b| {
                t.nodes[*b as usize].size.cmp(&t.nodes[*a as usize].size)
            });
            matches.truncate(MAX_RESULTS);
        }
        self.search = Some(SearchCache {
            key,
            rows: matches,
            total,
        });
    }

    fn ensure_types(&mut self) {
        let Some(t) = &self.tree else { return };
        let key = (self.current, t.generation);
        if matches!(&self.types, Some((k, _)) if *k == key) {
            return;
        }
        let mut map: HashMap<String, (u64, u64)> = HashMap::new();
        let mut stack = vec![self.current];
        while let Some(i) = stack.pop() {
            let n = &t.nodes[i as usize];
            if n.is_dir {
                stack.extend(n.children.iter().copied());
            } else {
                let e = map.entry(filters::ext_of(&n.name)).or_insert((0, 0));
                e.0 += n.size;
                e.1 += 1;
            }
        }
        let mut rows: Vec<TypeRow> = map
            .into_iter()
            .map(|(ext, (size, count))| {
                let kind = if ext.is_empty() {
                    "Other"
                } else {
                    filters::category_of(&ext)
                };
                TypeRow {
                    ext,
                    kind,
                    size,
                    count,
                }
            })
            .collect();
        rows.sort_by(|a, b| b.size.cmp(&a.size));
        self.types = Some((key, rows));
    }

    fn ensure_largest(&mut self) {
        let Some(t) = &self.tree else { return };
        let n_top = self.settings.top_files;
        let key = (self.current, t.generation, n_top);
        if matches!(&self.largest, Some((k, _)) if *k == key) {
            return;
        }
        let mut heap: BinaryHeap<Reverse<(u64, u32)>> = BinaryHeap::with_capacity(n_top + 1);
        let mut stack = vec![self.current];
        while let Some(i) = stack.pop() {
            let n = &t.nodes[i as usize];
            if n.is_dir {
                stack.extend(n.children.iter().copied());
            } else {
                heap.push(Reverse((n.size, i)));
                if heap.len() > n_top {
                    heap.pop();
                }
            }
        }
        let mut rows: Vec<u32> = heap.into_iter().map(|Reverse((_, i))| i).collect();
        rows.sort_by(|a, b| t.nodes[*b as usize].size.cmp(&t.nodes[*a as usize].size));
        self.largest = Some((key, rows));
    }

    fn ensure_ages(&mut self) {
        let Some(t) = &self.tree else { return };
        let key = (self.current, t.generation);
        if matches!(&self.ages, Some((k, _)) if *k == key) {
            return;
        }
        let now = now_secs();
        let day = 86_400i64;
        let bounds: [(i64, &'static str); 6] = [
            (7 * day, "Last 7 days"),
            (31 * day, "1 week to 1 month"),
            (183 * day, "1 to 6 months"),
            (365 * day, "6 months to 1 year"),
            (730 * day, "1 to 2 years"),
            (i64::MAX, "Over 2 years"),
        ];
        let mut rows: Vec<AgeRow> = bounds
            .iter()
            .map(|b| AgeRow {
                label: b.1,
                size: 0,
                count: 0,
            })
            .collect();
        let mut stack = vec![self.current];
        while let Some(i) = stack.pop() {
            let n = &t.nodes[i as usize];
            if n.is_dir {
                stack.extend(n.children.iter().copied());
            } else {
                let age = (now - n.modified).max(0);
                let idx = bounds.iter().position(|b| age < b.0).unwrap_or(5);
                rows[idx].size += n.size;
                rows[idx].count += 1;
            }
        }
        self.ages = Some((key, rows));
    }

    // ---------- actions ----------

    /// Remember the current folder's scroll position and selection, switch to
    /// `id`, and put back whatever was remembered for it (top of the list for
    /// a folder not opened before).
    fn switch_folder(&mut self, id: u32) {
        let (seen_dir, seen) = self.seen_row.get();
        let row = if seen_dir == self.current {
            seen
        } else {
            self.view_pos.get(&self.current).map(|v| v.0).unwrap_or(0)
        };
        let came_from = self.current;
        self.view_pos.insert(came_from, (row, self.selected));
        self.multi.clear();
        self.anchor = None;
        self.current = id;
        let (row, sel) = self.view_pos.get(&id).copied().unwrap_or((0, None));
        self.selected = sel;
        // Coming back out of a subfolder: highlight the folder we were in.
        if let Some(t) = &self.tree {
            if t.nodes.get(came_from as usize).map(|n| n.parent) == Some(id) {
                self.selected = Some(came_from);
            }
        }
        self.restore_row.set(Some((id, row)));
    }

    fn go_to(&mut self, id: u32) {
        let Some(t) = &self.tree else { return };
        if !t.nodes[id as usize].is_dir || id == self.current {
            return;
        }
        self.back.push(self.current);
        self.fwd.clear();
        self.switch_folder(id);
        let Some(t) = &self.tree else { return };
        let mut p = id;
        while p != NONE {
            self.expanded.insert(p);
            p = t.nodes[p as usize].parent;
        }
    }

    fn apply(&mut self, a: Action, ctx: &egui::Context) {
        match a {
            Action::Select(id) => {
                self.selected = Some(id);
                self.multi.clear();
                self.anchor = Some(id);
            }
            Action::Click { id, ctrl, shift } => {
                let rows = self.last_rows.borrow().clone();
                let range = match (shift, self.anchor) {
                    (true, Some(a)) => match (rows.iter().position(|&r| r == a), rows.iter().position(|&r| r == id)) {
                        (Some(i), Some(j)) => Some((i.min(j), i.max(j))),
                        _ => None,
                    },
                    _ => None,
                };
                if let Some((lo, hi)) = range {
                    self.multi = rows[lo..=hi].iter().copied().collect();
                    self.selected = Some(id);
                } else if ctrl {
                    if self.multi.is_empty() {
                        if let Some(s) = self.selected {
                            self.multi.insert(s);
                        }
                    }
                    if !self.multi.insert(id) {
                        self.multi.remove(&id);
                    }
                    self.selected = Some(id);
                    self.anchor = Some(id);
                } else {
                    self.multi.clear();
                    self.selected = Some(id);
                    self.anchor = Some(id);
                }
            }
            Action::SelectAll => {
                self.multi = self.last_rows.borrow().iter().copied().collect();
            }
            Action::ClearSelection => {
                self.multi.clear();
            }
            Action::AskBulk(permanent) => {
                let ids = self.selection();
                if !ids.is_empty() && !self.busy() {
                    if ids.len() == 1 {
                        let protected = self.tree.as_ref().map(|t| t.is_protected(ids[0])).unwrap_or(true);
                        if !protected {
                            self.pending_delete = Some(PendingDelete { node: ids[0], permanent });
                        }
                    } else {
                        self.bulk_ask = Some(BulkAsk { ids, permanent });
                    }
                }
            }
            Action::MoveSelection => {
                let ids = self.selection();
                if !ids.is_empty() && !self.busy() {
                    if let Some(dest) = rfd::FileDialog::new().set_title("Move to folder").pick_folder() {
                        self.start_bulk(ids, BulkOp::Move(dest));
                    }
                }
            }
            Action::CopyPaths => {
                if let Some(t) = &self.tree {
                    let ids = self.selection();
                    let text: Vec<String> = ids.iter().map(|&i| t.path_of(i).display().to_string()).collect();
                    let n = text.len();
                    ctx.output_mut(|o| o.copied_text = text.join("\r\n"));
                    self.message = Some((format!("Copied {n} paths"), false));
                }
            }
            Action::ScanPool(name, roots) => self.start_target(Target::Pool { name, roots }, false),
            Action::FindDuplicates => {
                if self.tree.is_some() {
                    self.dupes_ask = Some("1".into());
                }
            }
            Action::FindDuplicatesIn(id) => {
                if self.tree.is_some() {
                    self.go_to(id);
                    self.dupes_ask = Some("1".into());
                }
            }
            Action::MoveOne(id) => {
                if !self.busy() {
                    if let Some(dest) = rfd::FileDialog::new().set_title("Move to folder").pick_folder() {
                        self.start_bulk(vec![id], BulkOp::Move(dest));
                    }
                }
            }
            Action::FindEmpty => self.open_empty(ctx),
            Action::OpenScans => {
                let (key, label) = match &self.tree {
                    Some(t) => (Some(snapshot::key_of(t)), t.display_path(t.root)),
                    None => (None, String::new()),
                };
                self.scans = Some(ScansView::new(key, label, self.tree.is_some()));
            }
            Action::SaveScan => self.save_now(true),
            Action::StopCompare => {
                self.compare = None;
                if self.sort == SortBy::Change {
                    self.sort = SortBy::Size;
                }
            }
            Action::Navigate(id) => self.go_to(id),
            Action::Back => {
                if let Some(b) = self.back.pop() {
                    self.fwd.push(self.current);
                    self.switch_folder(b);
                }
            }
            Action::Forward => {
                if let Some(f) = self.fwd.pop() {
                    self.back.push(self.current);
                    self.switch_folder(f);
                }
            }
            Action::Up => {
                if let Some(t) = &self.tree {
                    let p = t.nodes[self.current as usize].parent;
                    if p != NONE {
                        self.go_to(p);
                    }
                }
            }
            Action::Open(id) => {
                if let Some(p) = self.path(id) {
                    platform::open(&p);
                }
            }
            Action::Reveal(id) => {
                if let Some(p) = self.path(id) {
                    platform::reveal(&p);
                }
            }
            Action::CopyPath(id) => {
                if let Some(p) = self.path(id) {
                    let s = p.display().to_string();
                    ctx.output_mut(|o| o.copied_text = s.clone());
                    self.message = Some((format!("Copied: {s}"), false));
                }
            }
            Action::Properties(id) => {
                if let Some(p) = self.path(id) {
                    platform::properties(&p);
                }
            }
            Action::Cmd(id) => {
                if let Some(t) = &self.tree {
                    let dir = if t.nodes[id as usize].is_dir {
                        t.path_of(id)
                    } else {
                        t.path_of(t.nodes[id as usize].parent)
                    };
                    platform::open_cmd(&dir);
                }
            }
            Action::Rescan(id) => self.start_rescan(id, ctx),
            Action::RefreshAll => match self.target.clone() {
                Some(tg) if self.tree.is_some() => self.start_target(tg, true),
                _ => {
                    let p = PathBuf::from(self.path_input.trim());
                    self.start_scan(p, ctx);
                }
            },
            Action::RemoveScan => {
                if !self.busy() {
                    self.tree = None;
                    self.stats = None;
                    self.watcher = None;
                    self.compare = None;
                    self.cached_from = None;
                    self.reset_view();
                }
            }
            Action::ScanHere(id) => {
                if let Some(p) = self.path(id) {
                    self.start_scan(p, ctx);
                }
            }
            Action::ScanPath(p) => self.start_scan(p, ctx),
            Action::Browse => {
                if let Some(p) = rfd::FileDialog::new().pick_folder() {
                    self.start_scan(p, ctx);
                }
            }
            Action::Stop => {
                if let Job::Scanning { progress, .. } = &self.job {
                    progress.cancel.store(true, Ordering::Relaxed);
                }
            }
            Action::AskDelete(id, permanent) => {
                let is_root = self.tree.as_ref().map(|t| t.is_protected(id)).unwrap_or(true);
                if !self.busy() && !is_root {
                    self.pending_delete = Some(PendingDelete { node: id, permanent });
                    self.selected = Some(id);
                }
            }
            Action::ToggleExpand(id) => {
                if !self.expanded.remove(&id) {
                    self.expanded.insert(id);
                }
            }
            Action::ExpandAll => {
                if let Some(t) = &self.tree {
                    let mut add = Vec::new();
                    let mut stack = vec![(self.current, 0u8)];
                    while let Some((i, d)) = stack.pop() {
                        add.push(i);
                        if d < 2 {
                            for &c in &t.nodes[i as usize].children {
                                if t.nodes[c as usize].is_dir {
                                    stack.push((c, d + 1));
                                }
                            }
                        }
                    }
                    self.expanded.extend(add);
                }
            }
            Action::CollapseAll => {
                if let Some(t) = &self.tree {
                    self.expanded.clear();
                    let mut p = self.current;
                    while p != NONE {
                        self.expanded.insert(p);
                        p = t.nodes[p as usize].parent;
                    }
                }
            }
            Action::FilterExt(ext) => {
                self.filters = Filters::default();
                self.filters.kind = Kind::Custom;
                self.filters.custom = ext;
                self.show_filters = true;
                self.vtab = VTab::Details;
            }
            Action::RunAsAdmin => {
                let target = match &self.tree {
                    Some(t) => Some(t.path_of(self.current)),
                    None => None,
                };
                if platform::restart_as_admin(target.as_deref()) {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                } else {
                    self.message = Some(("Administrator restart was cancelled".into(), true));
                }
            }
            Action::Unlock(id, mode) => {
                if let Some(p) = self.path(id) {
                    self.unlock = Some(UnlockView::new(vec![p], mode, ctx));
                }
            }
            Action::OpenOptions => {
                self.options = Some(OptionsView::new(self.settings.clone()));
            }
            Action::OpenCleanup => {
                self.cleanup = Some(CleanupView::new(self.is_admin, ctx));
            }
            Action::EmptyRecycleBin => {
                let (size, _) = platform::recycle_bin_size();
                if platform::empty_recycle_bin() {
                    self.message = Some((format!("Recycle Bin emptied, {} freed", fmt::size(size)), false));
                } else {
                    self.message = Some(("The Recycle Bin is already empty".into(), false));
                }
            }
            Action::Export(ExportKind::Csv) => self.export_csv(),
            Action::Export(kind) => self.export_report(kind),
            Action::CopyList => {
                let text = self.list_as_text('\t');
                ctx.output_mut(|o| o.copied_text = text);
                self.message = Some(("List copied to the clipboard".into(), false));
            }
            Action::SetSort(by) => {
                if self.sort == by {
                    self.sort_desc = !self.sort_desc;
                } else {
                    self.sort = by;
                    self.sort_desc = by != SortBy::Name;
                }
            }
            Action::SetRTab(t) => self.rtab = t,
            Action::SetVTab(t) => self.vtab = t,
            Action::TogglePool(k) => {
                if !self.open_pools.remove(&k) {
                    self.open_pools.insert(k);
                }
            }
            Action::SetChart(c, d) => {
                self.chart_colour = c;
                self.chart_depth = d;
                *self.map_cache.borrow_mut() = None;
                *self.chart_menu_node.borrow_mut() = None;
            }
            Action::ToggleFileMenu => self.file_menu = !self.file_menu,
            Action::About => self.about = true,
            Action::Shortcuts => self.shortcuts = true,
            Action::CheckUpdates => self.check_updates(true),
            Action::ShowUpdate => {
                if let Some(r) = self.update_notice.clone() {
                    self.update_view = Some(UpdateView::Available(r));
                }
            }
            Action::Report(id) => {
                self.report = Some(ReportState {
                    id,
                    types: true,
                    folders: true,
                    top: true,
                    top_n: 25,
                    text: String::new(),
                    dirty: true,
                });
            }
            Action::Exit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
        }
    }

    /// Rows of the current Details list (or search results).
    fn list_rows(&self) -> Vec<u32> {
        let Some(t) = &self.tree else { return Vec::new() };
        if self.show_filters && self.filters.is_search() {
            if let Some(s) = &self.search {
                return s.rows.clone();
            }
        }
        let show = self.filters.show;
        self.visible_children(t, self.current, false)
            .into_iter()
            .filter(|&c| match show {
                Show::Both => true,
                Show::Folders => t.nodes[c as usize].is_dir,
                Show::Files => !t.nodes[c as usize].is_dir,
            })
            .collect()
    }

    fn list_as_text(&self, sep: char) -> String {
        let Some(t) = &self.tree else { return String::new() };
        let mut rows = self.list_rows();
        self.sort_ids(t, &mut rows, self.sort, self.sort_desc);
        let q = |s: String| {
            if sep == ',' && (s.contains(',') || s.contains('"')) {
                format!("\"{}\"", s.replace('"', "\"\""))
            } else {
                s
            }
        };
        let mut out = format!(
            "Name{sep}Path{sep}Size (bytes){sep}Allocated (bytes){sep}Files{sep}Folders{sep}Last modified\n"
        );
        for id in rows {
            let n = &t.nodes[id as usize];
            out.push_str(&format!(
                "{}{sep}{}{sep}{}{sep}{}{sep}{}{sep}{}{sep}{}\n",
                q(n.name.clone()),
                q(t.path_of(id).display().to_string()),
                n.size,
                n.alloc,
                if n.is_dir { n.files } else { 1 },
                n.dirs,
                fmt::date(n.modified)
            ));
        }
        out
    }

    fn export_csv(&mut self) {
        if self.tree.is_none() {
            return;
        }
        let Some(p) = rfd::FileDialog::new()
            .set_file_name("Flash Size export.csv")
            .add_filter("CSV", &["csv"])
            .save_file()
        else {
            return;
        };
        let text = self.list_as_text(',');
        match std::fs::write(&p, text) {
            Ok(()) => self.message = Some((format!("Exported to {}", p.display()), false)),
            Err(e) => self.message = Some((format!("Couldn't export: {e}"), true)),
        }
    }

    // ---------- top of the window ----------

    fn tab_bar(&self, ctx: &egui::Context, acts: &mut Vec<Action>) -> egui::Rect {
        let p = self.pal;
        let mut file_rect = egui::Rect::NOTHING;
        egui::TopBottomPanel::top("tabs")
            .exact_height(26.0)
            .show_separator_line(false)
            .frame(egui::Frame::none().fill(p.tabbar))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    let (r, resp) = ui.allocate_exact_size(vec2(58.0, 26.0), Sense::click());
                    ui.painter().rect_filled(r, 0.0, p.accent);
                    ui.painter().text(
                        r.center(),
                        Align2::CENTER_CENTER,
                        "File",
                        theme::bold_font(12.5),
                        p.on_accent,
                    );
                    if resp.clicked() {
                        acts.push(Action::ToggleFileMenu);
                    }
                    file_rect = r;
                    let tabs = [
                        (RTab::Home, "Home"),
                        (RTab::Scan, "Scan"),
                        (RTab::Tools, "Tools"),
                        (RTab::View, "View"),
                        (RTab::Help, "Help"),
                    ];
                    for (t, label) in tabs {
                        self.tab_button(ui, label, self.rtab == t, false, || acts.push(Action::SetRTab(t)));
                    }
                    let has_sel = self.selected.is_some();
                    if has_sel || self.rtab == RTab::Details {
                        self.tab_button(ui, "Details", self.rtab == RTab::Details, true, || {
                            acts.push(Action::SetRTab(RTab::Details))
                        });
                    }
                });
            });
        file_rect
    }

    fn tab_button(&self, ui: &mut egui::Ui, label: &str, on: bool, contextual: bool, mut click: impl FnMut()) {
        let p = self.pal;
        let font = FontId::proportional(12.5);
        let w = ui.fonts(|f| f.layout_no_wrap(label.to_owned(), font.clone(), p.text).size().x) + 28.0;
        let (r, resp) = ui.allocate_exact_size(vec2(w, 26.0), Sense::click());
        let orange = Color32::from_rgb(229, 128, 61);
        if on {
            ui.painter().rect_filled(r, 0.0, p.ribbon);
            ui.painter().hline(
                r.x_range(),
                r.top() + 1.0,
                Stroke::new(2.0_f32, if contextual { orange } else { p.accent }),
            );
        } else if contextual {
            ui.painter().rect_filled(
                r,
                0.0,
                if p.dark {
                    Color32::from_rgb(58, 42, 34)
                } else {
                    Color32::from_rgb(253, 236, 224)
                },
            );
        } else if resp.hovered() {
            ui.painter().rect_filled(r, 0.0, p.hover);
        }
        ui.painter()
            .text(r.center(), Align2::CENTER_CENTER, label, font, p.text);
        if resp.clicked() {
            click();
        }
    }

    fn ribbon(&mut self, ctx: &egui::Context, acts: &mut Vec<Action>) {
        let p = self.pal;
        let tab = self.rtab;
        let mut s = self.settings.clone();
        egui::TopBottomPanel::top("ribbon")
            .exact_height(92.0)
            .show_separator_line(false)
            .frame(
                egui::Frame::none()
                    .fill(p.ribbon)
                    .inner_margin(egui::Margin::symmetric(6.0, 2.0))
                    .stroke(Stroke::new(1.0_f32, p.border)),
            )
            .show(ctx, |ui| {
                egui::ScrollArea::horizontal()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.horizontal_top(|ui| match tab {
                            RTab::Home => self.ribbon_home(ui, &mut s, acts),
                            RTab::Scan => self.ribbon_scan(ui, acts),
                            RTab::Tools => self.ribbon_tools(ui, acts),
                            RTab::View => self.ribbon_view(ui, &mut s),
                            RTab::Help => self.ribbon_help(ui, acts),
                            RTab::Details => self.ribbon_details(ui, acts),
                        });
                    });
            });
        if s != self.settings {
            let resort = s.size_mode != self.settings.size_mode;
            let rethemed = s.compact != self.settings.compact;
            self.settings = s;
            if resort {
                self.sort = match self.settings.size_mode {
                    SizeMode::Allocated => SortBy::Alloc,
                    SizeMode::Files => SortBy::Files,
                    _ => SortBy::Size,
                };
                self.sort_desc = true;
            }
            if rethemed {
                self.apply_theme(ctx);
            }
            *self.map_cache.borrow_mut() = None;
            self.save_settings();
        }
    }

    fn mode_group(&self, ui: &mut egui::Ui, s: &mut Settings) {
        let p = self.pal;
        group(ui, &p, "Mode", |ui| {
            for (m, g, c, l) in [
                (SizeMode::Size, glyph::SORT, p.muted, "Size"),
                (SizeMode::Allocated, glyph::DRIVE, p.file, "Allocated space"),
                (SizeMode::Files, glyph::PAGE, p.accent, "Number of files"),
                (SizeMode::Percent, glyph::PIE, p.accent, "Percent"),
            ] {
                if big_button(ui, &p, g, c, l, true, s.size_mode == m).clicked() {
                    s.size_mode = m;
                }
            }
        });
    }

    fn unit_group(&self, ui: &mut egui::Ui, s: &mut Settings, full: bool) {
        let p = self.pal;
        group(ui, &p, "Unit", |ui| {
            if big_button(ui, &p, glyph::REFRESH, p.accent, "Auto", true, s.unit == Unit::Auto).clicked() {
                s.unit = Unit::Auto;
            }
            let units: &[Unit] = if full {
                &[Unit::TB, Unit::GB, Unit::MB, Unit::KB, Unit::B]
            } else {
                &[Unit::GB, Unit::MB, Unit::KB]
            };
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                for chunk in units.chunks(if full { 2 } else { 1 }) {
                    ui.horizontal(|ui| {
                        for u in chunk {
                            if text_button(ui, &p, u.label(), s.unit == *u).clicked() {
                                s.unit = *u;
                            }
                        }
                    });
                }
            });
            if full {
                ui.vertical(|ui| {
                    ui.label(RichText::new("Decimals").color(p.muted).size(11.0));
                    ui.horizontal(|ui| {
                        for d in 0..=2u8 {
                            if text_button(ui, &p, &d.to_string(), s.decimals == d).clicked() {
                                s.decimals = d;
                            }
                        }
                    });
                });
            }
        });
    }

    fn ribbon_home(&self, ui: &mut egui::Ui, s: &mut Settings, acts: &mut Vec<Action>) {
        let p = self.pal;
        let busy = self.busy();
        let has_tree = self.tree.is_some();
        group(ui, &p, "Scan", |ui| {
            if big_button(ui, &p, glyph::FOLDER_OPEN, p.folder, "Select scan target", !busy, false).clicked() {
                acts.push(Action::Browse);
            }
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                if small_button(ui, &p, glyph::STOP, p.red, "Stop", self.scanning(), false).clicked() {
                    acts.push(Action::Stop);
                }
                if small_button(ui, &p, glyph::REFRESH, p.accent, "Refresh scan", !busy, false).clicked() {
                    acts.push(Action::RefreshAll);
                }
                if small_button(ui, &p, glyph::CANCEL, p.red, "Remove scan", has_tree && !busy, false).clicked() {
                    acts.push(Action::RemoveScan);
                }
            });
        });
        self.mode_group(ui, s);
        self.unit_group(ui, s, false);
        group(ui, &p, "Directory tree", |ui| {
            if big_button(ui, &p, glyph::EXPAND, p.ok, "Expand", has_tree, false).clicked() {
                acts.push(Action::ExpandAll);
            }
            if big_button(ui, &p, glyph::COLLAPSE, p.red, "Collapse", has_tree, false).clicked() {
                acts.push(Action::CollapseAll);
            }
        });
        group(ui, &p, "Scan result", |ui| {
            if big_button(ui, &p, glyph::EXPORT, p.accent, "Export CSV", has_tree, false).clicked() {
                acts.push(Action::Export(ExportKind::Csv));
            }
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                if small_button(ui, &p, glyph::TABLE, p.ok, "Excel", has_tree, false).clicked() {
                    acts.push(Action::Export(ExportKind::Excel));
                }
                if small_button(ui, &p, glyph::GLOBE, p.accent, "HTML report", has_tree, false).clicked() {
                    acts.push(Action::Export(ExportKind::Html));
                }
                if small_button(ui, &p, glyph::HISTORY, p.accent, "Saved scans", true, false).clicked() {
                    acts.push(Action::OpenScans);
                }
            });
        });
        group(ui, &p, "Tools", |ui| {
            if big_button(ui, &p, glyph::BROOM, p.ok, "Cleanup", true, false).clicked() {
                acts.push(Action::OpenCleanup);
            }
            if big_button(ui, &p, glyph::COPY, p.warn, "Duplicates", has_tree && !busy, false).clicked() {
                acts.push(Action::FindDuplicates);
            }
            if big_button(ui, &p, glyph::SETTINGS, p.muted, "Options", true, false).clicked() {
                acts.push(Action::OpenOptions);
            }
        });
    }

    fn ribbon_scan(&self, ui: &mut egui::Ui, acts: &mut Vec<Action>) {
        let p = self.pal;
        let busy = self.busy();
        let has_tree = self.tree.is_some();
        group(ui, &p, "Operations", |ui| {
            if big_button(ui, &p, glyph::STOP, p.red, "Stop", self.scanning(), false).clicked() {
                acts.push(Action::Stop);
            }
            if big_button(ui, &p, glyph::REFRESH, p.accent, "Refresh scan", !busy, false).clicked() {
                acts.push(Action::RefreshAll);
            }
            if big_button(ui, &p, glyph::FOLDER, p.folder, "Rescan this folder", has_tree && !busy, false).clicked() {
                acts.push(Action::Rescan(self.current));
            }
            if big_button(ui, &p, glyph::CANCEL, p.red, "Remove scan", has_tree && !busy, false).clicked() {
                acts.push(Action::RemoveScan);
            }
        });
        group(ui, &p, "Directory tree", |ui| {
            if big_button(ui, &p, glyph::EXPAND, p.ok, "Expand", has_tree, false).clicked() {
                acts.push(Action::ExpandAll);
            }
            if big_button(ui, &p, glyph::COLLAPSE, p.red, "Collapse", has_tree, false).clicked() {
                acts.push(Action::CollapseAll);
            }
            if big_button(ui, &p, glyph::SEARCH, p.ok, "Find", has_tree, self.show_filters).clicked() {
                acts.push(Action::SetVTab(VTab::Details));
                acts.push(Action::FilterExt(String::new()));
            }
            if big_button(ui, &p, glyph::EXPORT, p.accent, "Export CSV", has_tree, false).clicked() {
                acts.push(Action::Export(ExportKind::Csv));
            }
        });
        group(ui, &p, "Saved scans", |ui| {
            if big_button(ui, &p, glyph::HISTORY, p.accent, "Save scan", has_tree && self.cached_from.is_none(), false).clicked() {
                acts.push(Action::SaveScan);
            }
            if big_button(ui, &p, glyph::COMPARE, p.warn, "Compare with earlier", has_tree, self.compare.is_some()).clicked() {
                acts.push(Action::OpenScans);
            }
        });
        group(ui, &p, "Access", |ui| {
            if big_button(ui, &p, glyph::SHIELD, p.accent, "Run as admin", !self.is_admin, self.is_admin).clicked() {
                acts.push(Action::RunAsAdmin);
            }
        });
    }

    fn ribbon_tools(&self, ui: &mut egui::Ui, acts: &mut Vec<Action>) {
        let p = self.pal;
        group(ui, &p, "Options", |ui| {
            if big_button(ui, &p, glyph::SETTINGS, p.muted, "Options", true, false).clicked() {
                acts.push(Action::OpenOptions);
            }
        });
        group(ui, &p, "Disk space management", |ui| {
            if big_button(ui, &p, glyph::BROOM, p.ok, "Cleanup suggestions", true, false).clicked() {
                acts.push(Action::OpenCleanup);
            }
            if big_button(ui, &p, glyph::DELETE, p.accent, "Empty Recycle Bin", true, false).clicked() {
                acts.push(Action::EmptyRecycleBin);
            }
            if big_button(ui, &p, glyph::APPS, p.red, "Remove unused apps", true, false).clicked() {
                platform::open_apps_settings();
            }
        });
        let has_tree = self.tree.is_some();
        let busy = self.busy();
        group(ui, &p, "Find", |ui| {
            if big_button(ui, &p, glyph::COPY, p.warn, "Duplicate files", has_tree && !busy, false).clicked() {
                acts.push(Action::FindDuplicates);
            }
            if big_button(ui, &p, glyph::FOLDER, p.folder, "Empty folders", has_tree && !busy, false).clicked() {
                acts.push(Action::FindEmpty);
            }
            if big_button(ui, &p, glyph::COMPARE, p.accent, "Saved scans", true, self.compare.is_some()).clicked() {
                acts.push(Action::OpenScans);
            }
        });
        group(ui, &p, "System tools", |ui| {
            if big_button(ui, &p, glyph::MAP_DRIVE, p.accent, "Map network drive", true, false).clicked() {
                platform::map_network_drive();
            }
            if big_button(ui, &p, glyph::SHIELD, p.accent, "Run as admin", !self.is_admin, self.is_admin).clicked() {
                acts.push(Action::RunAsAdmin);
            }
            let target = self.selected.unwrap_or(self.current);
            if big_button(ui, &p, glyph::CMD, p.text, "Command prompt", self.tree.is_some(), false).clicked() {
                acts.push(Action::Cmd(target));
            }
        });
    }

    fn ribbon_view(&self, ui: &mut egui::Ui, s: &mut Settings) {
        let p = self.pal;
        self.mode_group(ui, s);
        self.unit_group(ui, s, true);
        group(ui, &p, "Sort", |ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                if small_button(ui, &p, glyph::SORT, p.accent, "Sort by size", true, !s.sort_by_name).clicked() {
                    s.sort_by_name = false;
                }
                if small_button(ui, &p, glyph::LIST, p.accent, "Sort by name", true, s.sort_by_name).clicked() {
                    s.sort_by_name = true;
                }
            });
        });
        group(ui, &p, "Show or hide", |ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.checkbox(&mut s.show_drives, "Drive list");
                ui.checkbox(&mut s.show_status, "Status bar");
                ui.checkbox(&mut s.compact, "Compact rows");
                ui.checkbox(&mut s.show_owner, "Owner column");
            });
            ui.add_space(10.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.checkbox(&mut s.hide_empty, "Hide empty folders");
                ui.checkbox(&mut s.hide_smaller, "Hide items smaller than:");
                ui.horizontal(|ui| {
                    ui.add_space(20.0);
                    let mut txt = format!("{}", s.hide_smaller_value);
                    if ui
                        .add(egui::TextEdit::singleline(&mut txt).desired_width(44.0))
                        .changed()
                    {
                        if let Ok(v) = txt.trim().parse::<f64>() {
                            s.hide_smaller_value = v.max(0.0);
                        }
                    }
                    egui::ComboBox::from_id_salt("hide_unit")
                        .selected_text(s.hide_smaller_unit.label())
                        .width(52.0)
                        .show_ui(ui, |ui| {
                            for u in [Unit::KB, Unit::MB, Unit::GB] {
                                ui.selectable_value(&mut s.hide_smaller_unit, u, u.label());
                            }
                        });
                });
            });
        });
    }

    fn ribbon_help(&self, ui: &mut egui::Ui, acts: &mut Vec<Action>) {
        let p = self.pal;
        group(ui, &p, "Help", |ui| {
            if big_button(ui, &p, glyph::KEYBOARD, p.accent, "Keyboard shortcuts", true, false).clicked() {
                acts.push(Action::Shortcuts);
            }
            if big_button(ui, &p, glyph::REFRESH, p.ok, "Check for updates", true, self.update_notice.is_some())
                .clicked()
            {
                acts.push(Action::CheckUpdates);
            }
        });
        group(ui, &p, "About", |ui| {
            if big_button(ui, &p, glyph::INFO, p.accent, "About Flash Size", true, false).clicked() {
                acts.push(Action::About);
            }
        });
    }

    fn ribbon_details(&self, ui: &mut egui::Ui, acts: &mut Vec<Action>) {
        let p = self.pal;
        let sel = self.selected;
        let has = sel.is_some();
        let id = sel.unwrap_or(self.current);
        let is_root = self.tree.as_ref().map(|t| t.is_protected(id)).unwrap_or(true);
        group(ui, &p, "Export", |ui| {
            if big_button(ui, &p, glyph::EXPORT, p.accent, "Export details", self.tree.is_some(), false).clicked() {
                acts.push(Action::Export(ExportKind::Csv));
            }
            if big_button(ui, &p, glyph::TABLE, p.ok, "Excel", self.tree.is_some(), false).clicked() {
                acts.push(Action::Export(ExportKind::Excel));
            }
            if big_button(ui, &p, glyph::GLOBE, p.accent, "HTML report", self.tree.is_some(), false).clicked() {
                acts.push(Action::Export(ExportKind::Html));
            }
            if big_button(ui, &p, glyph::COPY, p.accent, "Copy list", self.tree.is_some(), false).clicked() {
                acts.push(Action::CopyList);
            }
            if big_button(ui, &p, glyph::DOCUMENT, p.text, "Details as text", self.tree.is_some(), false).clicked() {
                acts.push(Action::Report(id));
            }
        });
        group(ui, &p, "Organise", |ui| {
            let many = self.multi.len() > 1;
            if big_button(ui, &p, glyph::DELETE, p.red, "Delete", (has && !is_root) || many, false).clicked() {
                acts.push(Action::AskBulk(false));
            }
            if big_button(ui, &p, glyph::MOVE, p.accent, "Move to…", (has && !is_root) || many, false).clicked() {
                acts.push(Action::MoveSelection);
            }
            if big_button(ui, &p, glyph::UNLOCK, p.warn, "Unlock", has, false).clicked() {
                acts.push(Action::Unlock(id, UnlockMode::Unlock));
            }
            if big_button(ui, &p, glyph::SHIELD, p.red, "Force delete", has && !is_root, false).clicked() {
                acts.push(Action::Unlock(id, UnlockMode::ForceDelete));
            }
        });
        group(ui, &p, "Open", |ui| {
            if big_button(ui, &p, glyph::OPEN, p.accent, "Open", has, false).clicked() {
                acts.push(Action::Open(id));
            }
            if big_button(ui, &p, glyph::FOLDER, p.folder, "Open in Explorer", has, false).clicked() {
                acts.push(Action::Reveal(id));
            }
            if big_button(ui, &p, glyph::INFO, p.muted, "Properties", has, false).clicked() {
                acts.push(Action::Properties(id));
            }
            if big_button(ui, &p, glyph::CMD, p.text, "Command prompt", has, false).clicked() {
                acts.push(Action::Cmd(id));
            }
        });
        group(ui, &p, "Tools", |ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                if small_button(ui, &p, glyph::COPY, p.accent, "Copy as path", has, false).clicked() {
                    acts.push(Action::CopyPath(id));
                }
                if small_button(ui, &p, glyph::REFRESH, p.accent, "Rescan folder", has && !self.busy(), false).clicked() {
                    acts.push(Action::Rescan(id));
                }
                if small_button(ui, &p, glyph::SEARCH, p.ok, "Scan from here", has && !self.busy(), false).clicked() {
                    acts.push(Action::ScanHere(id));
                }
            });
        });
    }

    fn address_bar(&mut self, ctx: &egui::Context, acts: &mut Vec<Action>) {
        let p = self.pal;
        let stats = self.tree.as_ref().map(|t| {
            let n = &t.nodes[self.current as usize];
            (
                self.size_text(n.size),
                self.size_text(n.alloc),
                n.files,
                n.dirs,
                n.modified,
            )
        });
        let can_up = self
            .tree
            .as_ref()
            .map(|t| t.nodes[self.current as usize].parent != NONE)
            .unwrap_or(false);
        let busy = self.busy();
        egui::TopBottomPanel::top("address")
            .show_separator_line(false)
            .frame(
                egui::Frame::none()
                    .fill(p.header)
                    .inner_margin(egui::Margin::symmetric(8.0, 4.0))
                    .stroke(Stroke::new(1.0_f32, p.border)),
            )
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let nav = |ui: &mut egui::Ui, g: char, on: bool, tip: &str| -> bool {
                        let r = ui.add_enabled(
                            on,
                            egui::Button::new(RichText::new(g.to_string()).font(icon_font(13.0)))
                                .frame(false),
                        );
                        r.on_hover_text(tip).clicked()
                    };
                    if nav(ui, glyph::BACK, !self.back.is_empty(), "Back") {
                        acts.push(Action::Back);
                    }
                    if nav(ui, glyph::FORWARD, !self.fwd.is_empty(), "Forward") {
                        acts.push(Action::Forward);
                    }
                    if nav(ui, glyph::UP, can_up, "Up one level (Backspace)") {
                        acts.push(Action::Up);
                    }
                    let mut picked: Option<String> = None;
                    egui::ComboBox::from_id_salt("drive_pick")
                        .selected_text("Drive")
                        .width(64.0)
                        .show_ui(ui, |ui| {
                            for d in &self.drives {
                                if d.is_pool()
                                    && ui
                                        .selectable_label(false, format!("{}  (all: {})", d.name, d.letters()))
                                        .clicked()
                                {
                                    acts.push(Action::ScanPool(
                                        d.name.clone(),
                                        d.members.iter().map(|m| PathBuf::from(&m.root)).collect(),
                                    ));
                                }
                                for m in &d.members {
                                    let label = if d.is_pool() {
                                        format!("{}  {}  ({} free)", m.root, d.name, fmt::size(d.free))
                                    } else {
                                        format!("{}  {} free", m.root, fmt::size(d.free))
                                    };
                                    if ui.selectable_label(false, label).clicked() {
                                        picked = Some(m.root.clone());
                                    }
                                }
                            }
                        });
                    if let Some(d) = picked {
                        acts.push(Action::ScanPath(PathBuf::from(d)));
                    }
                    let edit = ui.add(
                        egui::TextEdit::singleline(&mut self.path_input)
                            .desired_width(260.0)
                            .font(egui::TextStyle::Monospace)
                            .hint_text("Folder or drive to scan"),
                    );
                    if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        acts.push(Action::ScanPath(PathBuf::from(self.path_input.trim())));
                    }
                    let go = ui.add_enabled(
                        !busy,
                        egui::Button::new(
                            RichText::new(glyph::PLAY.to_string())
                                .font(icon_font(13.0))
                                .color(p.ok),
                        )
                        .frame(false),
                    );
                    if go.on_hover_text("Scan").clicked() {
                        acts.push(Action::ScanPath(PathBuf::from(self.path_input.trim())));
                    }
                    if let Some((size, alloc, files, dirs, modified)) = &stats {
                        ui.add_space(10.0);
                        let kv = |ui: &mut egui::Ui, k: &str, v: String| {
                            ui.label(RichText::new(k).color(p.muted));
                            ui.label(RichText::new(v).font(theme::bold_font(12.5)));
                            ui.add_space(8.0);
                        };
                        kv(ui, "Size:", size.clone());
                        kv(ui, "Allocated:", alloc.clone());
                        kv(ui, "Files:", fmt::count(*files));
                        kv(ui, "Folders:", fmt::count(*dirs));
                        kv(ui, "Last modified:", fmt::date(*modified));
                    }
                });
            });
    }

    fn filter_bar(&mut self, ctx: &egui::Context) {
        let p = self.pal;
        egui::TopBottomPanel::top("filters")
            .show_separator_line(false)
            .frame(
                egui::Frame::none()
                    .fill(p.ribbon)
                    .inner_margin(egui::Margin::symmetric(8.0, 4.0))
                    .stroke(Stroke::new(1.0_f32, p.border)),
            )
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let f = &mut self.filters;
                    ui.label(RichText::new("Name").color(p.muted));
                    ui.add(
                        egui::TextEdit::singleline(&mut f.name)
                            .desired_width(170.0)
                            .hint_text("e.g. *.log, backup"),
                    );
                    ui.label(RichText::new("Type").color(p.muted));
                    egui::ComboBox::from_id_salt("kind")
                        .selected_text(f.kind.label())
                        .show_ui(ui, |ui| {
                            for k in Kind::ALL {
                                ui.selectable_value(&mut f.kind, k, k.label());
                            }
                        });
                    if f.kind == Kind::Custom {
                        ui.add(
                            egui::TextEdit::singleline(&mut f.custom)
                                .desired_width(90.0)
                                .hint_text("mkv, mp4"),
                        );
                    }
                    ui.label(RichText::new("Size").color(p.muted));
                    ui.add(egui::TextEdit::singleline(&mut f.min).desired_width(64.0).hint_text("min"));
                    ui.label("to");
                    ui.add(egui::TextEdit::singleline(&mut f.max).desired_width(64.0).hint_text("max"));
                    ui.label(RichText::new("Modified").color(p.muted));
                    egui::ComboBox::from_id_salt("age")
                        .selected_text(f.age.label())
                        .show_ui(ui, |ui| {
                            for a in Age::ALL {
                                ui.selectable_value(&mut f.age, a, a.label());
                            }
                        });
                    ui.separator();
                    ui.selectable_value(&mut f.show, Show::Both, "Both");
                    ui.selectable_value(&mut f.show, Show::Folders, "Folders");
                    ui.selectable_value(&mut f.show, Show::Files, "Files");
                    ui.checkbox(&mut f.subfolders, "Include subfolders");
                    if ui.button("Clear").clicked() {
                        *f = Filters::default();
                    }
                    if ui.button("Close").clicked() {
                        *f = Filters::default();
                        self.show_filters = false;
                    }
                });
            });
    }

    fn status_bar(&self, ctx: &egui::Context, acts: &mut Vec<Action>) {
        let p = self.pal;
        egui::TopBottomPanel::bottom("status")
            .show_separator_line(false)
            .frame(
                egui::Frame::none()
                    .fill(p.tabbar)
                    .inner_margin(egui::Margin::symmetric(8.0, 3.0)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if let Some((total, free)) = self.disk {
                        ui.label(format!(
                            "Free space: {} (of {})",
                            fmt::size(free),
                            fmt::size(total)
                        ));
                        ui.separator();
                    }
                    self.since_opened(ui);
                    match &self.job {
                        Job::Scanning {
                            progress,
                            started,
                            fast,
                            background,
                        } => {
                            ui.spinner();
                            let f = progress.files.load(Ordering::Relaxed);
                            let mode = if *fast { " · Fast NTFS mode" } else { "" };
                            if let Some(frac) = progress.fraction() {
                                ui.add(
                                    egui::ProgressBar::new(frac)
                                        .desired_width(140.0)
                                        .text(format!("{:.0}%", frac * 100.0)),
                                );
                            }
                            ui.label(format!(
                                "{}… {} files · {:.1} s{mode}",
                                if *background { "Refreshing" } else { "Scanning" },
                                fmt::count(f),
                                started.elapsed().as_secs_f32()
                            ));
                            if !self.pending.is_empty() {
                                ui.label(
                                    RichText::new(format!("{} folders to go", self.pending.len()))
                                        .color(p.muted),
                                );
                            }
                        }
                        Job::Rescanning { progress } => {
                            ui.spinner();
                            ui.label(format!(
                                "Rescanning… {} files",
                                fmt::count(progress.files.load(Ordering::Relaxed))
                            ));
                        }
                        Job::Deleting { name } => {
                            ui.spinner();
                            ui.label(format!("Deleting {name}…"));
                        }
                        Job::Loading { what } | Job::Bulk { label: what } => {
                            ui.spinner();
                            ui.label(what.as_str());
                        }
                        Job::Idle => {
                            if let Some(s) = &self.stats {
                                ui.label(format!(
                                    "{} files, {} folders · scanned in {:.1} s{}{}",
                                    fmt::count(s.files),
                                    fmt::count(s.dirs),
                                    s.secs,
                                    if s.fast { " (fast NTFS mode)" } else { "" },
                                    if s.cancelled { " · stopped early" } else { "" }
                                ));
                                if s.errors > 0 {
                                    ui.label(
                                        RichText::new(format!(
                                            "· {} folders couldn't be read",
                                            fmt::count(s.errors)
                                        ))
                                        .color(p.muted),
                                    );
                                    if !self.is_admin && ui.link("Run as admin to include them").clicked() {
                                        acts.push(Action::RunAsAdmin);
                                    }
                                }
                            }
                        }
                    }
                    if self.cluster > 0 && self.tree.is_some() {
                        ui.separator();
                        ui.label(format!("{} bytes per cluster", fmt::count(self.cluster)));
                    }
                    if let Some((m, err)) = &self.message {
                        ui.separator();
                        ui.label(RichText::new(m).color(if *err { p.red } else { p.accent }));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if self.is_admin {
                            ui.label(RichText::new("Administrator").color(p.accent));
                        }
                        if let Some(r) = &self.update_notice {
                            if ui
                                .link(RichText::new(format!("Update available: {}", r.version)).color(p.accent))
                                .clicked()
                            {
                                acts.push(Action::ShowUpdate);
                            }
                        }
                        if self.watcher.is_some() {
                            icon(ui, glyph::EYE, 12.0, p.ok)
                                .on_hover_text("Watching for changes: the results update by themselves");
                        }
                    });
                });
            });
    }

    /// "Freed since opened": how much smaller the scanned folder is now
    /// than at its first full scan after Flash Size was opened.
    fn since_opened(&self, ui: &mut egui::Ui) {
        let p = self.pal;
        let Some(t) = &self.tree else { return };
        if self.cached_from.is_some() {
            return;
        }
        let Some(&(bs, ba)) = self.baseline.get(&snapshot::key_of(t)) else { return };
        let root = &t.nodes[t.root as usize];
        let (now, base) = if self.settings.size_mode == SizeMode::Allocated {
            (root.alloc, ba)
        } else {
            (root.size, bs)
        };
        let r = if now < base {
            ui.label(
                RichText::new(format!("Freed since opened: {}", fmt::size(base - now)))
                    .color(p.ok)
                    .font(theme::bold_font(12.0)),
            )
        } else if now > base {
            ui.label(RichText::new(format!("Grown since opened: {}", fmt::size(now - base))).color(p.warn))
        } else {
            ui.label(RichText::new("Freed since opened: 0 B").color(p.muted))
        };
        r.on_hover_text(format!(
            "{} was {} when first scanned after Flash Size opened, and is {} now.",
            t.display_path(t.root),
            fmt::size(base),
            fmt::size(now)
        ));
        ui.separator();
    }

    /// Clickable path: folders above the scan (click to scan them) and
    /// folders down to the current one (click to go there).
    fn breadcrumbs(&self, ui: &mut egui::Ui, t: &Tree, acts: &mut Vec<Action>) {
        let p = self.pal;
        let mut chain = Vec::new();
        let mut c = self.current;
        while c != NONE {
            chain.push(c);
            c = t.nodes[c as usize].parent;
        }
        chain.reverse();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let sep = |ui: &mut egui::Ui| {
                ui.label(RichText::new(glyph::CHEVRON_RIGHT.to_string()).font(icon_font(8.0)).color(p.muted));
            };
            let crumb = |ui: &mut egui::Ui, text: String, col: Color32, bold: bool| -> egui::Response {
                let f = if bold { theme::bold_font(12.5) } else { FontId::proportional(12.5) };
                ui.add(egui::Button::new(RichText::new(text).font(f).color(col)).frame(false))
            };
            if !t.is_pool() {
                let mut ups: Vec<PathBuf> = Vec::new();
                let mut up = t.root_path.parent();
                while let Some(u) = up {
                    ups.push(u.to_path_buf());
                    up = u.parent();
                }
                ups.reverse();
                for u in ups {
                    let label = u
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| u.display().to_string());
                    if crumb(ui, label, p.muted, false)
                        .on_hover_text(format!("Scan {}", u.display()))
                        .clicked()
                    {
                        acts.push(Action::ScanPath(u.clone()));
                    }
                    sep(ui);
                }
            }
            let n = chain.len();
            for (i, &id) in chain.iter().enumerate() {
                let last = i + 1 == n;
                let label = if id == t.root {
                    if t.is_pool() {
                        t.nodes[id as usize].name.clone()
                    } else {
                        t.root_path
                            .file_name()
                            .map(|x| x.to_string_lossy().into_owned())
                            .unwrap_or_else(|| t.root_path.display().to_string())
                    }
                } else {
                    t.nodes[id as usize].name.clone()
                };
                let r = crumb(ui, label, if last { p.text } else { p.accent }, last);
                if r.clicked() && !last {
                    acts.push(Action::Navigate(id));
                }
                if !last {
                    sep(ui);
                }
            }
        });
    }

    /// Notes above the views: comparing, or showing a saved scan.
    fn banners(&self, ui: &mut egui::Ui, t: &Tree, acts: &mut Vec<Action>) {
        let p = self.pal;
        let banner = |ui: &mut egui::Ui, add: &mut dyn FnMut(&mut egui::Ui)| {
            egui::Frame::none()
                .fill(p.card)
                .rounding(6.0)
                .stroke(Stroke::new(1.0_f32, p.border))
                .inner_margin(egui::Margin::symmetric(10.0, 5.0))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| add(ui));
                });
            ui.add_space(4.0);
        };
        if let Some(d) = self.cached_from {
            banner(ui, &mut |ui: &mut egui::Ui| {
                icon(ui, glyph::HISTORY, 14.0, p.accent);
                ui.label(format!("Showing the saved scan from {}.", fmt::date(d)));
                if self.background() {
                    ui.spinner();
                    ui.label(RichText::new("Getting the latest…").color(p.muted));
                } else if !self.busy() && ui.link("Scan again").clicked() {
                    acts.push(Action::RefreshAll);
                }
            });
        }
        if let Some(c) = &self.compare {
            let now = t.nodes[t.root as usize].size;
            let then = c.old.nodes[c.old.root as usize].size;
            let d = now as i128 - then as i128;
            banner(ui, &mut |ui: &mut egui::Ui| {
                icon(ui, glyph::COMPARE, 14.0, p.warn);
                ui.label(format!("Comparing with the scan from {}:", fmt::date(c.created)));
                ui.label(RichText::new(format!("{} then, {} now", fmt::size(then), fmt::size(now))).color(p.muted));
                let (txt, col) = delta_text(Some(d), &p);
                ui.label(RichText::new(txt).color(col).font(theme::bold_font(12.5)));
                if c.gone > 0 {
                    ui.label(RichText::new(format!("· {} in items removed since", fmt::size(c.gone))).color(p.muted));
                }
                if ui.link("Stop comparing").clicked() {
                    acts.push(Action::StopCompare);
                }
            });
        }
    }

    // ---------- left side: folder tree and drives ----------

    fn collect_tree(&self, t: &Tree, id: u32, depth: u16, out: &mut Vec<(u32, u16, bool)>) {
        out.push((id, depth, false));
        if self.expanded.contains(&id) {
            for c in self.visible_children(t, id, true) {
                self.collect_tree(t, c, depth + 1, out);
            }
            if t.direct_files(id).0 > 0 {
                out.push((id, depth + 1, true));
            }
        }
    }

    fn left_panel(&self, ctx: &egui::Context, acts: &mut Vec<Action>) {
        let p = self.pal;
        egui::SidePanel::left("tree")
            .resizable(true)
            .default_width(400.0)
            .width_range(220.0..=900.0)
            .frame(egui::Frame::none().fill(p.panel).stroke(Stroke::new(1.0_f32, p.border)))
            .show(ctx, |ui| {
                let Some(t) = &self.tree else { return };
                let rh = theme::row_h(self.settings.compact);
                let drives_h = if self.settings.show_drives {
                    let open: usize = self
                        .drives
                        .iter()
                        .filter(|d| d.is_pool() && self.open_pools.contains(&d.key))
                        .map(|d| d.members.len())
                        .sum();
                    ((self.drives.len() + open) as f32 + 1.0) * 21.0 + 10.0
                } else {
                    0.0
                };
                let mut rows: Vec<(u32, u16, bool)> = Vec::new();
                self.collect_tree(t, t.root, 0, &mut rows);
                let tree_h = (ui.available_height() - drives_h).max(80.0);
                ui.push_id("tree_scroll", |ui| {
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .max_height(tree_h)
                        .show_rows(ui, rh, rows.len(), |ui, range| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            for i in range {
                                let (id, depth, files_row) = rows[i];
                                self.tree_row(ui, t, id, depth, files_row, rh, acts);
                            }
                        });
                });
                if self.settings.show_drives {
                    ui.separator();
                    self.drive_list(ui, acts);
                }
            });
    }

    #[allow(clippy::too_many_arguments)]
    fn tree_row(
        &self,
        ui: &mut egui::Ui,
        t: &Tree,
        id: u32,
        depth: u16,
        files_row: bool,
        rh: f32,
        acts: &mut Vec<Action>,
    ) {
        let p = self.pal;
        let width = ui.available_width();
        let (rect, resp) = ui.allocate_exact_size(vec2(width, rh), Sense::click());
        let painter = ui.painter_at(rect);
        let x0 = rect.left() + 4.0 + depth as f32 * 14.0;
        let cy = rect.center().y;
        let size_w = 74.0;
        let font = FontId::proportional(12.5);

        if files_row {
            let (count, size, alloc) = t.direct_files(id);
            let shown = match self.settings.size_mode {
                SizeMode::Allocated => self.size_text(alloc),
                SizeMode::Files => fmt::count(count),
                _ => self.size_text(size),
            };
            painter.text(pos2(x0 + 14.0 + size_w, cy), Align2::RIGHT_CENTER, shown, font.clone(), p.muted);
            painter.text(
                pos2(x0 + 14.0 + size_w + 8.0, cy),
                Align2::LEFT_CENTER,
                glyph::PAGE.to_string(),
                icon_font(13.0),
                p.file,
            );
            painter.text(
                pos2(x0 + 14.0 + size_w + 28.0, cy),
                Align2::LEFT_CENTER,
                format!("[{} Files]", fmt::count(count)),
                font,
                p.muted,
            );
            return;
        }

        let n = &t.nodes[id as usize];
        let is_current = self.current == id;
        if is_current {
            painter.rect_filled(rect, 0.0, p.sel);
        } else if resp.hovered() {
            painter.rect_filled(rect, 0.0, p.hover);
        }
        if self.settings.tree_bars && n.parent != NONE {
            let frac = self.frac_of_parent(t, id).clamp(0.0, 1.0);
            let bar = egui::Rect::from_min_size(
                pos2(x0 + 14.0, rect.top() + 2.0),
                vec2(size_w * frac, rh - 4.0),
            );
            painter.rect_filled(bar, 2.0, p.bar);
        }
        let has_kids = n.children.iter().any(|&c| t.nodes[c as usize].is_dir) || t.direct_files(id).0 > 0;
        let chevron = egui::Rect::from_min_size(pos2(x0, rect.top()), vec2(14.0, rh));
        if has_kids {
            let g = if self.expanded.contains(&id) {
                glyph::EXPAND
            } else {
                glyph::CHEVRON_RIGHT
            };
            painter.text(chevron.center(), Align2::CENTER_CENTER, g.to_string(), icon_font(9.0), p.muted);
        }
        let bold = self.is_bold(t, id);
        let vfont = if bold { theme::bold_font(12.5) } else { font.clone() };
        let text_col = if bold { p.text } else { p.muted };
        painter.text(
            pos2(x0 + 14.0 + size_w, cy),
            Align2::RIGHT_CENTER,
            self.value_text(t, id),
            vfont.clone(),
            text_col,
        );
        let ic = if id == t.root { glyph::DRIVE } else { glyph::FOLDER };
        painter.text(
            pos2(x0 + 14.0 + size_w + 8.0, cy),
            Align2::LEFT_CENTER,
            ic.to_string(),
            icon_font(14.0),
            if id == t.root { p.file } else { p.folder },
        );
        let name = if id == t.root { t.display_path(id) } else { n.name.clone() };
        let nfont = if bold { theme::bold_font(12.5) } else { font.clone() };
        painter.text(
            pos2(x0 + 14.0 + size_w + 28.0, cy),
            Align2::LEFT_CENTER,
            &name,
            nfont,
            self.name_colour(t, id),
        );
        if self.pending.contains(&id) {
            let nw = ui.fonts(|f| f.layout_no_wrap(name.clone(), font.clone(), p.text).size().x);
            painter.text(
                pos2(x0 + 14.0 + size_w + 34.0 + nw, cy),
                Align2::LEFT_CENTER,
                "scanning…",
                FontId::proportional(11.0),
                p.accent,
            );
        }

        let resp = if self.settings.tooltips {
            let path = t.path_of(id).display().to_string();
            let (size, alloc, files, dirs, modified) = (n.size, n.alloc, n.files, n.dirs, n.modified);
            let st = self.size_text(size);
            let at = self.size_text(alloc);
            resp.on_hover_ui(move |ui| {
                ui.label(RichText::new(&path).monospace());
                ui.label(format!("Size: {st}   Allocated: {at}"));
                ui.label(format!(
                    "{} files, {} folders · modified {}",
                    fmt::count(files),
                    fmt::count(dirs),
                    fmt::date(modified)
                ));
            })
        } else {
            resp
        };
        if resp.clicked() {
            let on_chevron = resp
                .interact_pointer_pos()
                .map(|pt| chevron.contains(pt))
                .unwrap_or(false);
            if on_chevron && has_kids {
                acts.push(Action::ToggleExpand(id));
            } else {
                acts.push(Action::Navigate(id));
            }
        }
        if resp.double_clicked() {
            acts.push(Action::ToggleExpand(id));
        }
        resp.context_menu(|ui| self.item_menu(ui, t, id, acts));
    }

    fn drive_list(&self, ui: &mut egui::Ui, acts: &mut Vec<Action>) {
        let p = self.pal;
        egui::Grid::new("drives")
            .num_columns(4)
            .spacing([10.0, 3.0])
            .striped(false)
            .show(ui, |ui| {
                ui.label(RichText::new("Name").color(p.muted));
                ui.label(RichText::new("Total size").color(p.muted));
                ui.label(RichText::new("Free").color(p.muted));
                ui.label(RichText::new("% Free").color(p.muted));
                ui.end_row();
                for d in &self.drives {
                    let frac = if d.total > 0 {
                        d.free as f32 / d.total as f32
                    } else {
                        0.0
                    };
                    let glyph_for = if d.network { glyph::MAP_DRIVE } else { glyph::DRIVE };
                    if d.is_pool() {
                        let open = self.open_pools.contains(&d.key);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            let arrow = if open { glyph::EXPAND } else { glyph::CHEVRON_RIGHT };
                            let tip: String = d
                                .members
                                .iter()
                                .map(|m| match &m.share {
                                    Some(s) => format!("{}  {}", m.root, s),
                                    None => m.root.clone(),
                                })
                                .collect::<Vec<_>>()
                                .join("\n");
                            let toggled = ui
                                .add(
                                    egui::Label::new(RichText::new(arrow.to_string()).font(icon_font(9.0)).color(p.muted))
                                        .sense(Sense::click()),
                                )
                                .clicked();
                            icon(ui, glyph_for, 13.0, p.file);
                            let name = ui.link(&d.name).on_hover_text(format!(
                                "One storage pool on {} drive letters - click to show them\n{tip}",
                                d.members.len()
                            ));
                            ui.label(RichText::new(d.letters()).color(p.muted).size(11.0));
                            if toggled || name.clicked() {
                                acts.push(Action::TogglePool(d.key.clone()));
                            }
                            if ui
                                .small_button("Scan all")
                                .on_hover_text("Scan every drive letter of this pool together, as one tree")
                                .clicked()
                            {
                                acts.push(Action::ScanPool(
                                    d.name.clone(),
                                    d.members.iter().map(|m| PathBuf::from(&m.root)).collect(),
                                ));
                            }
                        });
                    } else {
                        ui.horizontal(|ui| {
                            ui.add_space(12.0);
                            icon(ui, glyph_for, 13.0, p.file);
                            let tip = match &d.members[0].share {
                                Some(s) => format!("Scan this drive\n{s}"),
                                None => "Scan this drive".to_string(),
                            };
                            if ui.link(&d.name).on_hover_text(tip).clicked() {
                                acts.push(Action::ScanPath(PathBuf::from(d.first_root())));
                            }
                        });
                    }
                    ui.label(fmt::size(d.total));
                    ui.label(fmt::size(d.free));
                    pct_bar(ui, &p, frac, Color32::from_rgb(25, 181, 74), 80.0);
                    ui.end_row();
                    if d.is_pool() && self.open_pools.contains(&d.key) {
                        for m in &d.members {
                            ui.horizontal(|ui| {
                                ui.add_space(30.0);
                                icon(ui, glyph::FOLDER, 12.0, p.folder);
                                if ui.link(&m.root).on_hover_text("Scan this drive letter").clicked() {
                                    acts.push(Action::ScanPath(PathBuf::from(&m.root)));
                                }
                                if let Some(sh) = &m.share {
                                    let short = sh.rsplit('\\').next().unwrap_or(sh);
                                    ui.label(RichText::new(short).color(p.muted).size(11.0)).on_hover_text(sh.as_str());
                                }
                            });
                            ui.label("");
                            ui.label("");
                            ui.label("");
                            ui.end_row();
                        }
                    }
                }
            });
    }

    fn item_menu(&self, ui: &mut egui::Ui, t: &Tree, id: u32, acts: &mut Vec<Action>) {
        let p = self.pal;
        let n = &t.nodes[id as usize];
        let mut entry = |ui: &mut egui::Ui, g: char, c: Color32, text: &str, a: Action| {
            let clicked = ui
                .horizontal(|ui| {
                    icon(ui, g, 13.0, c);
                    ui.add(egui::Button::new(text).frame(false)).clicked()
                })
                .inner;
            if clicked {
                acts.push(a);
                ui.close_menu();
            }
        };
        let many = self.multi.len() > 1 && self.multi.contains(&id);
        if many {
            let k = self.multi.len();
            entry(ui, glyph::DELETE, p.red, &format!("Move {k} items to Recycle Bin"), Action::AskBulk(false));
            entry(ui, glyph::DELETE, p.red, &format!("Delete {k} items permanently…"), Action::AskBulk(true));
            entry(ui, glyph::MOVE, p.accent, &format!("Move {k} items to…"), Action::MoveSelection);
            entry(ui, glyph::COPY, p.accent, &format!("Copy {k} paths"), Action::CopyPaths);
            ui.separator();
        }
        if n.is_dir {
            entry(ui, glyph::FOLDER_OPEN, p.folder, "Open here", Action::Navigate(id));
        }
        entry(ui, glyph::OPEN, p.accent, "Open", Action::Open(id));
        entry(ui, glyph::FOLDER, p.folder, "Open folder location", Action::Reveal(id));
        entry(ui, glyph::COPY, p.accent, "Copy path", Action::CopyPath(id));
        entry(ui, glyph::INFO, p.muted, "Properties", Action::Properties(id));
        entry(ui, glyph::DOCUMENT, p.text, "Details as text…", Action::Report(id));
        if n.is_dir {
            ui.separator();
            entry(ui, glyph::REFRESH, p.accent, "Rescan this folder", Action::Rescan(id));
            entry(ui, glyph::SEARCH, p.ok, "Scan from here", Action::ScanHere(id));
        }
        if n.is_dir && !many {
            entry(ui, glyph::COPY, p.warn, "Find duplicates in here…", Action::FindDuplicatesIn(id));
        }
        if !t.is_protected(id) && !many {
            ui.separator();
            entry(ui, glyph::UNLOCK, p.warn, "Unlock…", Action::Unlock(id, UnlockMode::Unlock));
            entry(ui, glyph::MOVE, p.accent, "Move to…", Action::MoveOne(id));
            entry(ui, glyph::DELETE, p.red, "Move to Recycle Bin", Action::AskDelete(id, false));
            entry(ui, glyph::DELETE, p.red, "Delete permanently…", Action::AskDelete(id, true));
            entry(
                ui,
                glyph::SHIELD,
                p.red,
                "Force delete (admin)…",
                Action::Unlock(id, UnlockMode::ForceDelete),
            );
        }
    }

    // ---------- right side ----------

    fn view_tabs(&self, ui: &mut egui::Ui, acts: &mut Vec<Action>) {
        let p = self.pal;
        ui.horizontal(|ui| {
            for (t, g, c, label) in [
                (VTab::Chart, glyph::PIE, Color32::from_rgb(229, 128, 61), "Chart"),
                (VTab::Details, glyph::LIST, p.text, "Details"),
                (VTab::Extensions, glyph::DOCUMENT, p.red, "Extensions"),
                (VTab::Age, glyph::CALENDAR, p.accent, "Age of files"),
                (VTab::Top, glyph::UP, p.red, "Top files"),
            ] {
                let on = self.vtab == t;
                let r = ui
                    .horizontal(|ui| {
                        icon(ui, g, 13.0, c);
                        ui.selectable_label(on, label)
                    })
                    .inner;
                if r.clicked() {
                    acts.push(Action::SetVTab(t));
                }
                ui.add_space(6.0);
            }
        });
    }

    fn central(&self, ctx: &egui::Context, acts: &mut Vec<Action>) {
        let p = self.pal;
        egui::CentralPanel::default()
            .frame(
                egui::Frame::none()
                    .fill(p.panel)
                    .inner_margin(egui::Margin::symmetric(8.0, 6.0)),
            )
            .show(ctx, |ui| {
                if !self.show_tree() {
                    self.welcome(ui);
                    return;
                }
                if let Some(t) = &self.tree {
                    self.banners(ui, t, acts);
                    self.breadcrumbs(ui, t, acts);
                }
                self.view_tabs(ui, acts);
                ui.separator();
                match self.vtab {
                    VTab::Chart => self.chart(ui, acts),
                    VTab::Details => self.details(ui, acts),
                    VTab::Extensions => self.extensions(ui, acts),
                    VTab::Age => self.age_view(ui),
                    VTab::Top => self.top_files(ui, acts),
                }
            });
    }

    fn welcome(&self, ui: &mut egui::Ui) {
        let p = self.pal;
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.28);
            match &self.job {
                Job::Loading { what } => {
                    ui.spinner();
                    ui.add_space(8.0);
                    ui.heading(what.as_str());
                }
                Job::Scanning {
                    progress,
                    started,
                    fast,
                    ..
                } => {
                    ui.spinner();
                    ui.add_space(8.0);
                    ui.heading(format!("Scanning {}", self.path_input));
                    if *fast {
                        ui.label(RichText::new("Fast NTFS mode").color(p.accent));
                    }
                    if let Some(f) = progress.fraction() {
                        ui.add(egui::ProgressBar::new(f).desired_width(300.0).show_percentage());
                    }
                    ui.label(
                        RichText::new(format!(
                            "{} files · {} folders · {:.1} s",
                            fmt::count(progress.files.load(Ordering::Relaxed)),
                            fmt::count(progress.dirs.load(Ordering::Relaxed)),
                            started.elapsed().as_secs_f32()
                        ))
                        .color(p.muted),
                    );
                }
                _ => {
                    icon(ui, glyph::DRIVE, 40.0, p.accent);
                    ui.heading("Pick a drive or folder and press Scan");
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(
                            "Tip: right-click a folder or drive in File Explorer and choose Scan with Flash Size.",
                        )
                        .color(p.muted),
                    );
                    if !self.is_admin {
                        ui.label(
                            RichText::new(
                                "Run as admin for fast NTFS scanning and to include protected folders.",
                            )
                            .color(p.muted),
                        );
                    }
                }
            }
        });
    }

    fn sort_header(&self, ui: &mut egui::Ui, label: &str, by: SortBy, acts: &mut Vec<Action>) {
        let arrow = if self.sort == by {
            if self.sort_desc {
                " ▾"
            } else {
                " ▴"
            }
        } else {
            ""
        };
        if ui
            .add(egui::Button::new(RichText::new(format!("{label}{arrow}"))).frame(false))
            .clicked()
        {
            acts.push(Action::SetSort(by));
        }
    }

    fn details(&self, ui: &mut egui::Ui, acts: &mut Vec<Action>) {
        let Some(t) = &self.tree else { return };
        let p = self.pal;
        let searching = self.show_filters && self.filters.is_search();
        let mut rows = self.list_rows();
        self.sort_ids(t, &mut rows, self.sort, self.sort_desc);
        if searching {
            if let Some(s) = &self.search {
                let extra = if s.total > rows.len() {
                    format!(" (showing the largest {})", fmt::count(rows.len() as u64))
                } else {
                    String::new()
                };
                ui.label(
                    RichText::new(format!("{} matches{extra}", fmt::count(s.total as u64)))
                        .color(p.accent),
                );
            }
        }
        if rows.is_empty() {
            ui.add_space(16.0);
            ui.label(
                RichText::new(if searching { "No matches" } else { "This folder is empty" })
                    .color(p.muted),
            );
            return;
        }
        let rh = theme::row_h(self.settings.compact);
        let base = self.weight(&t.nodes[self.current as usize]).max(1);
        *self.last_rows.borrow_mut() = rows.clone();
        let comparing = self.compare.is_some();
        let owners = self.settings.show_owner;
        if self.multi.len() > 1 {
            let mut total = 0u64;
            for &m in &self.multi {
                if let Some(n) = t.nodes.get(m as usize) {
                    total += n.size;
                }
            }
            egui::Frame::none()
                .fill(p.sel)
                .rounding(6.0)
                .inner_margin(egui::Margin::symmetric(8.0, 3.0))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("{} selected · {}", self.multi.len(), fmt::size(total)))
                                .font(theme::bold_font(12.5)),
                        );
                        ui.separator();
                        let busy = self.busy();
                        if ui.add_enabled(!busy, egui::Button::new("Move to Recycle Bin")).clicked() {
                            acts.push(Action::AskBulk(false));
                        }
                        if ui
                            .add_enabled(!busy, egui::Button::new(RichText::new("Delete permanently…").color(p.red)))
                            .clicked()
                        {
                            acts.push(Action::AskBulk(true));
                        }
                        if ui.add_enabled(!busy, egui::Button::new("Move to…")).clicked() {
                            acts.push(Action::MoveSelection);
                        }
                        if ui.button("Copy paths").clicked() {
                            acts.push(Action::CopyPaths);
                        }
                        if ui.button("Clear").clicked() {
                            acts.push(Action::ClearSelection);
                        }
                        ui.label(RichText::new("Ctrl+click to add · Shift+click for a range").color(p.muted).size(11.0));
                    });
                });
            ui.add_space(2.0);
        }
        ui.push_id("details_table", |ui| {
            let mut tb = TableBuilder::new(ui)
                .striped(true)
                .resizable(true)
                .sense(Sense::click())
                .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                .column(Column::initial(300.0).at_least(140.0).clip(true));
            if let Some((dir, row)) = self.restore_row.get() {
                if dir == self.current && !searching {
                    self.restore_row.set(None);
                    tb = tb.scroll_to_row(row.min(rows.len() - 1), Some(egui::Align::TOP));
                }
            }
            if searching {
                tb = tb.column(Column::initial(240.0).at_least(80.0).clip(true));
            }
            tb = tb.column(Column::initial(90.0).clip(true));
            if comparing {
                tb = tb.column(Column::initial(90.0).clip(true));
            }
            tb = tb
                .column(Column::initial(90.0).clip(true))
                .column(Column::initial(70.0).clip(true))
                .column(Column::initial(64.0).clip(true))
                .column(Column::initial(96.0).clip(true));
            if owners {
                tb = tb.column(Column::initial(130.0).clip(true));
            }
            tb = tb.column(Column::remainder().at_least(120.0).clip(true));
            tb.header(22.0, |mut h| {
                h.col(|ui| self.sort_header(ui, "Name", SortBy::Name, acts));
                if searching {
                    h.col(|ui| {
                        ui.label("Location");
                    });
                }
                h.col(|ui| self.sort_header(ui, "Size", SortBy::Size, acts));
                if comparing {
                    h.col(|ui| self.sort_header(ui, "Change", SortBy::Change, acts));
                }
                h.col(|ui| self.sort_header(ui, "Allocated", SortBy::Alloc, acts));
                h.col(|ui| self.sort_header(ui, "Files", SortBy::Files, acts));
                h.col(|ui| {
                    ui.label("Folders");
                });
                h.col(|ui| {
                    ui.label("% of parent");
                });
                if owners {
                    h.col(|ui| {
                        ui.label("Owner");
                    });
                }
                h.col(|ui| self.sort_header(ui, "Last modified", SortBy::Modified, acts));
            })
            .body(|body| {
                let top = Cell::new(usize::MAX);
                body.rows(rh, rows.len(), |mut row| {
                    top.set(top.get().min(row.index()));
                    let id = rows[row.index()];
                    let n = &t.nodes[id as usize];
                    let picked = if self.multi.is_empty() {
                        self.selected == Some(id)
                    } else {
                        self.multi.contains(&id)
                    };
                    row.set_selected(picked);
                    let bold = self.is_bold(t, id);
                    let nf = if bold { theme::bold_font(12.5) } else { FontId::proportional(12.5) };
                    row.col(|ui| {
                        let (g, c) = if n.is_dir {
                            (glyph::FOLDER, p.folder)
                        } else {
                            (glyph::PAGE, p.file)
                        };
                        icon(ui, g, 14.0, c);
                        ui.label(RichText::new(&n.name).font(nf.clone()).color(self.name_colour(t, id)));
                        if self.pending.contains(&id) {
                            ui.label(RichText::new("scanning…").size(11.0).color(p.accent));
                        }
                        if n.attrs & scan::ATTR_HARDLINK != 0 {
                            ui.label(RichText::new("hard link").size(11.0).color(p.muted))
                                .on_hover_text("Another name for a file counted elsewhere, so it isn't counted again");
                        }
                    });
                    if searching {
                        row.col(|ui| {
                            let loc = if n.parent == NONE {
                                String::new()
                            } else {
                                t.path_of(n.parent).display().to_string()
                            };
                            ui.label(RichText::new(loc).color(p.muted));
                        });
                    }
                    let right = |ui: &mut egui::Ui, text: String, f: FontId, c: Color32| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(RichText::new(text).font(f).color(c));
                        });
                    };
                    row.col(|ui| right(ui, self.size_text(n.size), nf.clone(), p.text));
                    if comparing {
                        row.col(|ui| {
                            let (txt, col) = delta_text(self.change_of(id, n).flatten(), &p);
                            right(ui, txt, FontId::proportional(12.5), col)
                        });
                    }
                    row.col(|ui| right(ui, self.size_text(n.alloc), nf.clone(), p.text));
                    row.col(|ui| {
                        let s = if n.is_dir { fmt::count(n.files) } else { "1".into() };
                        right(ui, s, FontId::proportional(12.5), p.muted)
                    });
                    row.col(|ui| {
                        let s = if n.is_dir { fmt::count(n.dirs) } else { "—".into() };
                        right(ui, s, FontId::proportional(12.5), p.muted)
                    });
                    row.col(|ui| {
                        let frac = self.weight(n) as f32 / base as f32;
                        pct_bar(ui, &p, frac, p.accent, 86.0);
                    });
                    if owners {
                        row.col(|ui| {
                            ui.label(RichText::new(self.owner_text(t, id)).color(p.muted));
                        });
                    }
                    row.col(|ui| {
                        ui.label(RichText::new(fmt::date(n.modified)).color(p.muted));
                    });
                    let resp = row.response();
                    if resp.clicked() {
                        let m = resp.ctx.input(|i| i.modifiers);
                        acts.push(Action::Click {
                            id,
                            ctrl: m.ctrl || m.command,
                            shift: m.shift,
                        });
                    } else if resp.secondary_clicked() && !self.multi.contains(&id) {
                        acts.push(Action::Select(id));
                    }
                    if resp.double_clicked() {
                        acts.push(if n.is_dir {
                            Action::Navigate(id)
                        } else {
                            Action::Open(id)
                        });
                    }
                    resp.context_menu(|ui| self.item_menu(ui, t, id, acts));
                });
                if !searching && top.get() != usize::MAX {
                    self.seen_row.set((self.current, top.get()));
                }
            });
        });
    }

    /// Owner of an item, looked up a few per frame and remembered.
    fn owner_text(&self, t: &Tree, id: u32) -> String {
        let mut cache = self.owners.borrow_mut();
        if cache.0 != t.generation {
            cache.0 = t.generation;
            cache.1.clear();
        }
        if let Some(v) = cache.1.get(&id) {
            return v.clone().unwrap_or_default();
        }
        let left = self.owner_budget.get();
        if left == 0 {
            self.owner_waiting.set(true);
            return "…".into();
        }
        self.owner_budget.set(left - 1);
        let v = crate::unlock::owner_of(&t.path_of(id));
        cache.1.insert(id, v.clone());
        v.unwrap_or_default()
    }

    fn open_empty(&mut self, ctx: &egui::Context) {
        let Some(t) = &self.tree else { return };
        let mut out: Vec<(PathBuf, u64)> = Vec::new();
        let mut stack: Vec<u32> = t.nodes[self.current as usize].children.clone();
        while let Some(i) = stack.pop() {
            let n = &t.nodes[i as usize];
            if !n.is_dir {
                continue;
            }
            if n.files == 0 && !t.is_protected(i) && !self.pending.contains(&i) {
                out.push((t.path_of(i), n.dirs));
            } else {
                stack.extend(n.children.iter().copied());
            }
        }
        out.sort();
        let label = t.display_path(self.current);
        self.empty = Some(EmptyView::new(out, label, ctx));
    }

    fn start_duplicates(&mut self, min: u64, ctx: &egui::Context) {
        let Some(t) = &self.tree else { return };
        // Only files that share their size with another file can be duplicates.
        let mut files: Vec<u32> = Vec::new();
        let mut stack = vec![self.current];
        while let Some(i) = stack.pop() {
            let n = &t.nodes[i as usize];
            if n.is_dir {
                stack.extend(n.children.iter().copied());
            } else if n.size >= min.max(1) && n.attrs & scan::ATTR_HARDLINK == 0 {
                files.push(i);
            }
        }
        let mut count: HashMap<u64, u32> = HashMap::new();
        for &f in &files {
            *count.entry(t.nodes[f as usize].size).or_default() += 1;
        }
        let cands: Vec<dupes::Candidate> = files
            .into_iter()
            .filter(|&f| count.get(&t.nodes[f as usize].size).copied().unwrap_or(0) > 1)
            .map(|f| {
                let n = &t.nodes[f as usize];
                dupes::Candidate {
                    path: t.path_of(f),
                    size: n.size,
                    modified: n.modified,
                }
            })
            .collect();
        let label = t.display_path(self.current);
        self.dupes = Some(DupesView::new(cands, label, ctx));
    }

    fn build_export(&self, t: &Tree, id: u32) -> export::Report {
        let row = |i: u32| {
            let n = &t.nodes[i as usize];
            export::Row {
                name: n.name.clone(),
                path: t.path_of(i).display().to_string(),
                is_dir: n.is_dir,
                size: n.size,
                alloc: n.alloc,
                files: n.files,
                dirs: n.dirs,
                modified: n.modified,
            }
        };
        let mut ids = if id == self.current { self.list_rows() } else { t.nodes[id as usize].children.clone() };
        self.sort_ids(t, &mut ids, self.sort, self.sort_desc);
        let mut map: HashMap<String, (u64, u64)> = HashMap::new();
        let mut heap: BinaryHeap<Reverse<(u64, u32)>> = BinaryHeap::new();
        let mut stack = vec![id];
        while let Some(i) = stack.pop() {
            let n = &t.nodes[i as usize];
            if n.is_dir {
                stack.extend(n.children.iter().copied());
            } else {
                let e = map.entry(filters::ext_of(&n.name)).or_insert((0, 0));
                e.0 += n.size;
                e.1 += 1;
                heap.push(Reverse((n.size, i)));
                if heap.len() > 100 {
                    heap.pop();
                }
            }
        }
        let mut types: Vec<export::TypeRow> = map
            .into_iter()
            .map(|(ext, (size, count))| export::TypeRow {
                kind: if ext.is_empty() { "Other".into() } else { filters::category_of(&ext).to_string() },
                ext,
                count,
                size,
            })
            .collect();
        types.sort_by(|a, b| b.size.cmp(&a.size));
        let mut largest: Vec<u32> = heap.into_iter().map(|Reverse((_, i))| i).collect();
        largest.sort_by(|a, b| t.nodes[*b as usize].size.cmp(&t.nodes[*a as usize].size));
        let n = &t.nodes[id as usize];
        export::Report {
            path: t.display_path(id),
            created: now_secs(),
            size: n.size,
            alloc: n.alloc,
            files: n.files,
            dirs: n.dirs,
            free: self.disk,
            rows: ids.into_iter().map(row).collect(),
            types,
            largest: largest.into_iter().map(row).collect(),
        }
    }

    fn export_report(&mut self, kind: ExportKind) {
        let Some(t) = &self.tree else { return };
        let report = self.build_export(t, self.current);
        let (name, ext, what) = match kind {
            ExportKind::Excel => ("Flash Size report.xlsx", "xlsx", "Excel workbook"),
            _ => ("Flash Size report.html", "html", "Web page"),
        };
        let Some(path) = rfd::FileDialog::new().set_file_name(name).add_filter(what, &[ext]).save_file() else {
            return;
        };
        let bytes = match kind {
            ExportKind::Excel => export::xlsx(&report),
            _ => export::html(&report).into_bytes(),
        };
        match std::fs::write(&path, bytes) {
            Ok(()) => {
                self.message = Some((format!("Exported to {}", path.display()), false));
                if kind == ExportKind::Html {
                    platform::open(&path);
                }
            }
            Err(e) => self.message = Some((format!("Couldn't export: {e}"), true)),
        }
    }

    fn extensions(&self, ui: &mut egui::Ui, acts: &mut Vec<Action>) {
        let Some(t) = &self.tree else { return };
        let Some((_, rows)) = &self.types else { return };
        let p = self.pal;
        let base = t.nodes[self.current as usize].size.max(1);
        let rh = theme::row_h(self.settings.compact);
        ui.label(RichText::new("Double-click a type to list those files").color(p.muted));
        ui.push_id("types_table", |ui| {
            TableBuilder::new(ui)
                .striped(true)
                .resizable(true)
                .sense(Sense::click())
                .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                .column(Column::initial(150.0).clip(true))
                .column(Column::initial(140.0).clip(true))
                .column(Column::initial(100.0).clip(true))
                .column(Column::initial(110.0).clip(true))
                .column(Column::remainder().at_least(80.0).clip(true))
                .header(22.0, |mut h| {
                    for s in ["Extension", "Type", "Size", "% of folder", "Files"] {
                        h.col(|ui| {
                            ui.label(s);
                        });
                    }
                })
                .body(|body| {
                    body.rows(rh, rows.len(), |mut row| {
                        let r = &rows[row.index()];
                        row.col(|ui| {
                            icon(ui, glyph::PAGE, 13.0, theme::category_colour(r.kind));
                            ui.label(if r.ext.is_empty() {
                                "(no extension)".to_string()
                            } else {
                                format!(".{}", r.ext)
                            });
                        });
                        row.col(|ui| {
                            ui.label(RichText::new(r.kind).color(p.muted));
                        });
                        row.col(|ui| {
                            ui.label(RichText::new(self.size_text(r.size)).font(theme::bold_font(12.5)));
                        });
                        row.col(|ui| pct_bar(ui, &p, r.size as f32 / base as f32, theme::category_colour(r.kind), 96.0));
                        row.col(|ui| {
                            ui.label(RichText::new(fmt::count(r.count)).color(p.muted));
                        });
                        let resp = row.response();
                        if !r.ext.is_empty() && resp.double_clicked() {
                            acts.push(Action::FilterExt(r.ext.clone()));
                        }
                    });
                });
        });
    }

    fn age_view(&self, ui: &mut egui::Ui) {
        let Some((_, rows)) = &self.ages else { return };
        let p = self.pal;
        let total: u64 = rows.iter().map(|r| r.size).sum::<u64>().max(1);
        ui.label(RichText::new("How old the files in this folder are (by last modified date)").color(p.muted));
        ui.add_space(6.0);
        egui::Grid::new("ages")
            .num_columns(4)
            .spacing([16.0, 6.0])
            .show(ui, |ui| {
                ui.label(RichText::new("Age").color(p.muted));
                ui.label(RichText::new("Size").color(p.muted));
                ui.label(RichText::new("Share").color(p.muted));
                ui.label(RichText::new("Files").color(p.muted));
                ui.end_row();
                for (i, r) in rows.iter().enumerate() {
                    ui.label(r.label);
                    ui.label(RichText::new(self.size_text(r.size)).font(theme::bold_font(12.5)));
                    pct_bar(ui, &p, r.size as f32 / total as f32, theme::depth_colour(i as u8), 260.0);
                    ui.label(RichText::new(fmt::count(r.count)).color(p.muted));
                    ui.end_row();
                }
            });
    }

    fn top_files(&self, ui: &mut egui::Ui, acts: &mut Vec<Action>) {
        let Some(t) = &self.tree else { return };
        let Some((_, rows)) = &self.largest else { return };
        let p = self.pal;
        let rh = theme::row_h(self.settings.compact);
        let mut rows = rows.clone();
        self.sort_ids(t, &mut rows, self.sort, self.sort_desc);
        ui.label(RichText::new(format!("The {} biggest files in this folder", rows.len())).color(p.muted));
        ui.push_id("top_table", |ui| {
            TableBuilder::new(ui)
                .striped(true)
                .resizable(true)
                .sense(Sense::click())
                .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                .column(Column::initial(260.0).clip(true))
                .column(Column::initial(300.0).clip(true))
                .column(Column::initial(90.0).clip(true))
                .column(Column::initial(90.0).clip(true))
                .column(Column::remainder().at_least(110.0).clip(true))
                .header(22.0, |mut h| {
                    h.col(|ui| self.sort_header(ui, "Name", SortBy::Name, acts));
                    h.col(|ui| {
                        ui.label("Folder");
                    });
                    h.col(|ui| self.sort_header(ui, "Size", SortBy::Size, acts));
                    h.col(|ui| self.sort_header(ui, "Allocated", SortBy::Alloc, acts));
                    h.col(|ui| self.sort_header(ui, "Last modified", SortBy::Modified, acts));
                })
                .body(|body| {
                    body.rows(rh, rows.len(), |mut row| {
                        let id = rows[row.index()];
                        let n = &t.nodes[id as usize];
                        row.set_selected(self.selected == Some(id));
                        row.col(|ui| {
                            let cat = filters::category_of(&filters::ext_of(&n.name));
                            icon(ui, glyph::PAGE, 13.0, theme::category_colour(cat));
                            ui.label(&n.name);
                        });
                        row.col(|ui| {
                            ui.label(RichText::new(t.path_of(n.parent).display().to_string()).color(p.muted));
                        });
                        row.col(|ui| {
                            ui.label(RichText::new(self.size_text(n.size)).font(theme::bold_font(12.5)));
                        });
                        row.col(|ui| {
                            ui.label(self.size_text(n.alloc));
                        });
                        row.col(|ui| {
                            ui.label(RichText::new(fmt::date(n.modified)).color(p.muted));
                        });
                        let resp = row.response();
                        if resp.clicked() || resp.secondary_clicked() {
                            acts.push(Action::Select(id));
                        }
                        if resp.double_clicked() {
                            acts.push(Action::Open(id));
                        }
                        resp.context_menu(|ui| self.item_menu(ui, t, id, acts));
                    });
                });
        });
    }

    fn chart(&self, ui: &mut egui::Ui, acts: &mut Vec<Action>) {
        let Some(t) = &self.tree else { return };
        let p = self.pal;
        let mut colour = self.chart_colour;
        let mut depth = self.chart_depth;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Colour by").color(p.muted));
            ui.selectable_value(&mut colour, ChartColour::Type, "File type");
            ui.selectable_value(&mut colour, ChartColour::Level, "Folder level");
            ui.separator();
            ui.label(RichText::new("Depth").color(p.muted));
            for (d, l) in [(1u8, "1"), (2, "2"), (3, "3"), (8, "All")] {
                ui.selectable_value(&mut depth, d, l);
            }
            ui.separator();
            ui.label(RichText::new("Click a block to open it · right-click for actions").color(p.muted));
        });
        if colour != self.chart_colour || depth != self.chart_depth {
            acts.push(Action::SetChart(colour, depth));
        }

        let avail = ui.available_size();
        let (rect, resp) = ui.allocate_exact_size(avail, Sense::click());
        let r = R {
            x: rect.left(),
            y: rect.top(),
            w: rect.width(),
            h: rect.height() - 26.0,
        };
        let key: MapKey = (
            self.current,
            t.generation,
            r.w as i32,
            r.h as i32,
            depth,
            match self.settings.size_mode {
                SizeMode::Files => 1,
                SizeMode::Allocated => 2,
                _ => 0,
            },
        );
        {
            let mut cache = self.map_cache.borrow_mut();
            if cache.as_ref().map(|c| c.0 != key).unwrap_or(true) {
                let weight = |n: &Node| self.weight(n);
                let blocks = treemap::layout(t, self.current, r, &weight, depth, 40_000);
                *cache = Some((key, blocks));
            }
        }
        let cache = self.map_cache.borrow();
        let Some((_, blocks)) = cache.as_ref() else { return };
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, if p.dark { Color32::from_rgb(20, 20, 20) } else { Color32::from_rgb(235, 237, 240) });
        let dark_line = Color32::from_black_alpha(110);
        for b in blocks {
            let n = &t.nodes[b.node as usize];
            let br = egui::Rect::from_min_size(pos2(b.r.x, b.r.y), vec2(b.r.w, b.r.h));
            let fill = if n.is_dir {
                if b.framed {
                    if p.dark {
                        Color32::from_rgb(32, 32, 32)
                    } else {
                        Color32::from_rgb(210, 214, 220)
                    }
                } else {
                    theme::depth_colour(b.depth).gamma_multiply(0.75)
                }
            } else {
                match colour {
                    ChartColour::Type => {
                        theme::category_colour(filters::category_of(&filters::ext_of(&n.name)))
                    }
                    ChartColour::Level => theme::depth_colour(b.depth),
                }
            };
            let fill = if self.pending.contains(&b.node) {
                fill.gamma_multiply(0.5)
            } else {
                fill
            };
            painter.rect_filled(br, 1.0, fill);
            painter.rect_stroke(br, 1.0, Stroke::new(1.0_f32, dark_line));
            if b.framed {
                let head = egui::Rect::from_min_size(br.min, vec2(br.width(), 16.0));
                painter.rect_filled(head, 1.0, if p.dark { Color32::from_rgb(20, 20, 20) } else { Color32::from_rgb(196, 200, 207) });
                painter.text(
                    pos2(head.left() + 5.0, head.center().y),
                    Align2::LEFT_CENTER,
                    format!("{}  {}", n.name, self.value_text(t, b.node)),
                    FontId::proportional(11.0),
                    p.text,
                );
            } else if b.r.w > 70.0 && b.r.h > 30.0 {
                painter.text(
                    pos2(br.left() + 4.0, br.top() + 3.0),
                    Align2::LEFT_TOP,
                    fmt::short(&n.name, (b.r.w / 6.5) as usize),
                    theme::bold_font(11.0),
                    Color32::from_rgb(13, 15, 19),
                );
                painter.text(
                    pos2(br.left() + 4.0, br.top() + 16.0),
                    Align2::LEFT_TOP,
                    self.value_text(t, b.node),
                    FontId::proportional(11.0),
                    Color32::from_rgb(29, 34, 41),
                );
            }
        }

        // Legend
        let mut cats: Vec<(&'static str, u64)> = Vec::new();
        if colour == ChartColour::Type {
            if let Some((_, rows)) = &self.types {
                let mut m: HashMap<&'static str, u64> = HashMap::new();
                for r in rows {
                    *m.entry(r.kind).or_insert(0) += r.size;
                }
                cats = m.into_iter().collect();
                cats.sort_by(|a, b| b.1.cmp(&a.1));
            }
        }
        let mut x = rect.left();
        let y = rect.bottom() - 12.0;
        for (c, s) in cats.iter().take(8) {
            painter.rect_filled(
                egui::Rect::from_center_size(pos2(x + 6.0, y), vec2(10.0, 10.0)),
                2.0,
                theme::category_colour(c),
            );
            let label = format!("{c} {}", fmt::size(*s));
            painter.text(pos2(x + 14.0, y), Align2::LEFT_CENTER, &label, FontId::proportional(11.5), p.text);
            x += 24.0 + ui.fonts(|f| f.layout_no_wrap(label.clone(), FontId::proportional(11.5), p.text).size().x);
        }

        // Hover, click and right-click.
        let hovered = resp.hover_pos().and_then(|pt| {
            blocks
                .iter()
                .rev()
                .find(|b| b.r.contains(pt.x, pt.y))
                .map(|b| b.node)
        });
        if let Some(h) = hovered {
            let n = &t.nodes[h as usize];
            let path = t.path_of(h).display().to_string();
            let size = self.size_text(n.size);
            let is_dir = n.is_dir;
            let files = n.files;
            let modified = n.modified;
            let resp2 = resp.clone().on_hover_ui_at_pointer(move |ui| {
                ui.label(RichText::new(&path).monospace());
                ui.label(format!("Size: {size}"));
                if is_dir {
                    ui.label(format!("{} files", fmt::count(files)));
                }
                ui.label(format!("Modified {}", fmt::date(modified)));
            });
            let _ = resp2;
            if resp.clicked() {
                if n.is_dir {
                    acts.push(Action::Navigate(h));
                } else {
                    acts.push(Action::Select(h));
                }
            }
            if resp.double_clicked() && !n.is_dir {
                acts.push(Action::Open(h));
            }
            if resp.secondary_clicked() {
                *self.chart_menu_node.borrow_mut() = Some(h);
                acts.push(Action::Select(h));
            }
        }
        let menu_node = *self.chart_menu_node.borrow();
        if let Some(m) = menu_node {
            resp.context_menu(|ui| self.item_menu(ui, t, m, acts));
        }
    }

    // ---------- File menu and dialogs ----------

    fn file_menu(&mut self, ctx: &egui::Context, anchor: egui::Rect, acts: &mut Vec<Action>) {
        if !self.file_menu {
            return;
        }
        let p = self.pal;
        let area = egui::Area::new(egui::Id::new("file_menu"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos2(anchor.left(), anchor.bottom()))
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_max_width(260.0);
                    ui.spacing_mut().item_spacing.y = 0.0;
                    // Fixed-width rows: icon, label, shortcut on the right.
                    let mut entry = |ui: &mut egui::Ui, g: char, c: Color32, text: &str, key: &str, a: Action| {
                        let (r, resp) = ui.allocate_exact_size(vec2(250.0, 28.0), Sense::click());
                        if resp.hovered() {
                            ui.painter().rect_filled(r, 4.0, p.hover);
                        }
                        ui.painter().text(
                            pos2(r.left() + 16.0, r.center().y),
                            Align2::CENTER_CENTER,
                            g.to_string(),
                            icon_font(14.0),
                            c,
                        );
                        ui.painter().text(
                            pos2(r.left() + 34.0, r.center().y),
                            Align2::LEFT_CENTER,
                            text,
                            FontId::proportional(13.0),
                            p.text,
                        );
                        ui.painter().text(
                            pos2(r.right() - 10.0, r.center().y),
                            Align2::RIGHT_CENTER,
                            key,
                            FontId::proportional(11.5),
                            p.muted,
                        );
                        if resp.clicked() {
                            acts.push(a);
                            acts.push(Action::ToggleFileMenu);
                        }
                    };
                    entry(ui, glyph::FOLDER_OPEN, p.folder, "New scan…", "Ctrl+N", Action::Browse);
                    entry(ui, glyph::REFRESH, p.accent, "Refresh scan", "F5", Action::RefreshAll);
                    ui.separator();
                    entry(ui, glyph::EXPORT, p.accent, "Export to CSV…", "Ctrl+S", Action::Export(ExportKind::Csv));
                    entry(ui, glyph::TABLE, p.ok, "Export to Excel…", "", Action::Export(ExportKind::Excel));
                    entry(ui, glyph::GLOBE, p.accent, "Export HTML report…", "", Action::Export(ExportKind::Html));
                    entry(ui, glyph::COPY, p.accent, "Copy list", "", Action::CopyList);
                    ui.separator();
                    entry(ui, glyph::HISTORY, p.accent, "Saved scans…", "", Action::OpenScans);
                    entry(ui, glyph::BROOM, p.ok, "Cleanup suggestions…", "", Action::OpenCleanup);
                    entry(ui, glyph::COPY, p.warn, "Duplicate files…", "", Action::FindDuplicates);
                    entry(ui, glyph::FOLDER, p.folder, "Empty folders…", "", Action::FindEmpty);
                    entry(ui, glyph::SETTINGS, p.muted, "Options…", "Ctrl+,", Action::OpenOptions);
                    ui.separator();
                    entry(ui, glyph::CANCEL, p.muted, "Exit", "Alt+F4", Action::Exit);
                });
            });
        let rect = area.response.rect;
        let clicked_outside = ctx.input(|i| {
            i.pointer.any_pressed()
                && i
                    .pointer
                    .interact_pos()
                    .map(|pt| !rect.contains(pt) && !anchor.contains(pt))
                    .unwrap_or(false)
        });
        if clicked_outside || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.file_menu = false;
        }
    }

    fn delete_dialog(&mut self, ctx: &egui::Context) {
        let p = self.pal;
        let (Some(pd), Some(t)) = (self.pending_delete.as_mut(), self.tree.as_ref()) else {
            return;
        };
        let n = &t.nodes[pd.node as usize];
        let name = n.name.clone();
        let path = t.path_of(pd.node).display().to_string();
        let detail = if n.is_dir {
            format!(
                "This removes {} files and {} folders, freeing {}.",
                fmt::count(n.files),
                fmt::count(n.dirs),
                fmt::size(n.size)
            )
        } else {
            format!("This frees {}.", fmt::size(n.size))
        };
        let mut confirm = false;
        let mut cancel = false;
        egui::Window::new("Confirm delete")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label(RichText::new(format!("Delete \"{name}\"?")).font(theme::bold_font(15.0)));
                ui.label(RichText::new(path).monospace().color(p.muted));
                ui.label(detail);
                ui.add_space(6.0);
                ui.radio_value(&mut pd.permanent, false, "Move to Recycle Bin (can be restored)");
                ui.radio_value(
                    &mut pd.permanent,
                    true,
                    RichText::new("Delete permanently").color(p.red),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                    let del = egui::Button::new(RichText::new("Delete").color(Color32::WHITE))
                        .fill(Color32::from_rgb(196, 66, 58));
                    if ui.add(del).clicked() {
                        confirm = true;
                    }
                });
            });
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            cancel = true;
        }
        let (node, permanent) = (pd.node, pd.permanent);
        if cancel {
            self.pending_delete = None;
        } else if confirm {
            self.pending_delete = None;
            self.start_delete(node, permanent, ctx);
        }
    }

    fn bulk_dialog(&mut self, ctx: &egui::Context) {
        let p = self.pal;
        let (Some(ask), Some(t)) = (self.bulk_ask.as_mut(), self.tree.as_ref()) else { return };
        let total: u64 = ask.ids.iter().filter_map(|&i| t.nodes.get(i as usize)).map(|n| n.size).sum();
        let n = ask.ids.len();
        let mut confirm = false;
        let mut cancel = false;
        egui::Window::new("Confirm delete")
            .id(egui::Id::new("bulk_delete"))
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label(RichText::new(format!("Delete {n} items?")).font(theme::bold_font(15.0)));
                ui.label(format!("Together they take up {}.", fmt::size(total)));
                ui.add_space(6.0);
                ui.radio_value(&mut ask.permanent, false, "Move to Recycle Bin (can be restored)");
                ui.radio_value(&mut ask.permanent, true, RichText::new("Delete permanently").color(p.red));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                    let del = egui::Button::new(RichText::new(format!("Delete {n} items")).color(Color32::WHITE))
                        .fill(Color32::from_rgb(196, 66, 58));
                    if ui.add(del).clicked() {
                        confirm = true;
                    }
                });
            });
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            cancel = true;
        }
        if cancel {
            self.bulk_ask = None;
        } else if confirm {
            if let Some(a) = self.bulk_ask.take() {
                self.start_bulk(a.ids, BulkOp::Delete(a.permanent));
            }
        }
    }

    fn dupes_dialog(&mut self, ctx: &egui::Context) {
        let p = self.pal;
        let Some(text) = self.dupes_ask.as_mut() else { return };
        let label = self.tree.as_ref().map(|t| t.display_path(self.current)).unwrap_or_default();
        let mut start = false;
        let mut cancel = false;
        egui::Window::new("Find duplicate files")
            .id(egui::Id::new("dupes_ask"))
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label(RichText::new("Look for files with the same contents in:").color(p.muted));
                ui.label(RichText::new(&label).monospace());
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label("Skip files smaller than");
                    ui.add(egui::TextEdit::singleline(text).desired_width(50.0));
                    ui.label("MB");
                });
                ui.label(
                    RichText::new("Only files that share their exact size are read, so this is quick on most drives.")
                        .color(p.muted)
                        .size(11.5),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                    let go = egui::Button::new(RichText::new("Find duplicates").color(p.on_accent)).fill(p.accent);
                    if ui.add(go).clicked() {
                        start = true;
                    }
                });
            });
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            cancel = true;
        }
        if cancel {
            self.dupes_ask = None;
        } else if start {
            let mb: f64 = self
                .dupes_ask
                .take()
                .and_then(|t| t.trim().replace(',', ".").parse().ok())
                .unwrap_or(1.0);
            let min = (mb.max(0.0) * 1_048_576.0) as u64;
            self.start_duplicates(min, ctx);
        }
    }

    /// Handle what a tool window asked for. Returns true to close it.
    fn tool_outcome(&mut self, out: ToolOutcome) -> bool {
        match out {
            ToolOutcome::None => false,
            ToolOutcome::Close => true,
            ToolOutcome::Removed { paths, freed } => {
                self.remove_paths(&paths);
                self.message = Some((
                    if freed > 0 {
                        format!("Deleted {} files, {} freed", paths.len(), fmt::size(freed))
                    } else {
                        format!("Removed {} folders", paths.len())
                    },
                    false,
                ));
                false
            }
            ToolOutcome::Message(m, err) => {
                self.message = Some((m, err));
                false
            }
            ToolOutcome::Compare(f) => {
                self.load_saved(f, LoadFor::Compare);
                matches!(self.job, Job::Loading { .. })
            }
            ToolOutcome::Open(f) => {
                self.load_saved(f, LoadFor::Open);
                matches!(self.job, Job::Loading { .. })
            }
            ToolOutcome::SaveNow => {
                self.save_now(true);
                false
            }
        }
    }

    fn tool_windows(&mut self, ctx: &egui::Context) {
        let pal = self.pal;
        if let Some(view) = self.dupes.as_mut() {
            let mut open = true;
            let mut out = ToolOutcome::None;
            egui::Window::new("Duplicate files")
                .id(egui::Id::new("dupes_window"))
                .collapsible(false)
                .resizable(true)
                .default_size([920.0, 620.0])
                .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                .open(&mut open)
                .show(ctx, |ui| out = view.ui(ui, &pal));
            if self.tool_outcome(out) {
                open = false;
            }
            if !open {
                if let Some(v) = self.dupes.take() {
                    v.stop();
                }
            }
        }
        if let Some(view) = self.empty.as_mut() {
            let mut open = true;
            let mut out = ToolOutcome::None;
            egui::Window::new("Empty folders")
                .id(egui::Id::new("empty_window"))
                .collapsible(false)
                .resizable(true)
                .default_size([820.0, 560.0])
                .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                .open(&mut open)
                .show(ctx, |ui| out = view.ui(ui, &pal));
            if self.tool_outcome(out) {
                open = false;
            }
            if !open {
                self.empty = None;
            }
        }
        if let Some(view) = self.scans.as_mut() {
            let mut open = true;
            let mut out = ToolOutcome::None;
            egui::Window::new("Saved scans")
                .id(egui::Id::new("scans_window"))
                .collapsible(false)
                .resizable(true)
                .default_size([760.0, 540.0])
                .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                .open(&mut open)
                .show(ctx, |ui| out = view.ui(ui, &pal));
            if self.tool_outcome(out) {
                open = false;
            }
            if !open {
                self.scans = None;
            }
        }
    }

    fn info_windows(&mut self, ctx: &egui::Context) {
        let p = self.pal;
        if self.about {
            let mut open = true;
            let mut check = false;
            egui::Window::new("About Flash Size")
                .collapsible(false)
                .resizable(false)
                .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                .open(&mut open)
                .show(ctx, |ui| {
                    ui.heading("Flash Size");
                    ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
                    ui.label(RichText::new("A fast disk space analyser for Windows, written in Rust.").color(p.muted));
                    ui.add_space(6.0);
                    ui.label(format!(
                        "Running as {}",
                        if self.is_admin { "administrator" } else { "a standard user" }
                    ));
                    ui.label(format!("Settings: {}", Settings::file_path().display()));
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if ui.button("Check for updates").clicked() {
                            check = true;
                        }
                        if ui.link("Flash Size on GitHub").clicked() {
                            platform::open(Path::new(&format!("https://github.com/{}", update::REPO)));
                        }
                    });
                });
            if check {
                self.check_updates(true);
            }
            self.about = open;
        }
        if self.shortcuts {
            let mut open = true;
            egui::Window::new("Keyboard shortcuts")
                .collapsible(false)
                .resizable(false)
                .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                .open(&mut open)
                .show(ctx, |ui| {
                    egui::Grid::new("keys").num_columns(2).spacing([20.0, 4.0]).show(ui, |ui| {
                        for (k, v) in [
                            ("Enter", "Open the selected folder or file"),
                            ("Backspace", "Up one level"),
                            ("Alt+Left / Alt+Right", "Back / Forward"),
                            ("Delete", "Move to Recycle Bin (asks first)"),
                            ("Shift+Delete", "Delete permanently (asks first)"),
                            ("Ctrl+U", "Unlock the selected item"),
                            ("Alt+Enter", "Windows Properties"),
                            ("Ctrl+Shift+C", "Copy path"),
                            ("F5", "Rescan the current folder"),
                            ("Ctrl+F", "Find / filter"),
                            ("Ctrl+N", "New scan"),
                            ("Ctrl+S", "Export to CSV"),
                            ("Ctrl+,", "Options"),
                        ] {
                            ui.label(RichText::new(k).font(theme::bold_font(12.5)));
                            ui.label(v);
                            ui.end_row();
                        }
                    });
                });
            self.shortcuts = open;
        }
    }

    /// A plain-text summary of a folder or file.
    fn build_report(&self, id: u32, types: bool, folders: bool, top: bool, top_n: usize) -> String {
        use std::fmt::Write;
        let Some(t) = &self.tree else { return String::new() };
        if id as usize >= t.nodes.len() {
            return String::new();
        }
        let n = &t.nodes[id as usize];
        let path = t.path_of(id).display().to_string();
        let line = "-".repeat(78);
        let mut o = String::new();
        let bytes = |b: u64| format!("{} ({} bytes)", fmt::size(b), fmt::count(b));
        let _ = writeln!(o, "Flash Size report · {}", fmt::date(now_secs()));
        let _ = writeln!(o, "{}", "=".repeat(78));
        let name = if id == t.root { path.clone() } else { n.name.clone() };
        let _ = writeln!(o, "{:<14}{}", "Name:", name);
        let _ = writeln!(o, "{:<14}{}", "Path:", path);
        let _ = writeln!(o, "{:<14}{}", "Size:", bytes(n.size));
        let _ = writeln!(o, "{:<14}{}", "Allocated:", bytes(n.alloc));
        let _ = writeln!(o, "{:<14}{}", "Modified:", fmt::date(n.modified));
        let mut attrs = Vec::new();
        if n.attrs & scan::ATTR_READONLY != 0 {
            attrs.push("read-only");
        }
        if n.attrs & scan::ATTR_HIDDEN != 0 {
            attrs.push("hidden");
        }
        if n.attrs & scan::ATTR_SYSTEM != 0 {
            attrs.push("system");
        }
        if n.is_compressed() {
            attrs.push("compressed");
        }
        if !attrs.is_empty() {
            let _ = writeln!(o, "{:<14}{}", "Attributes:", attrs.join(", "));
        }

        if !n.is_dir {
            let ext = filters::ext_of(&n.name);
            let _ = writeln!(
                o,
                "{:<14}{}",
                "Type:",
                if ext.is_empty() {
                    "File (no extension)".to_string()
                } else {
                    format!(".{ext} · {}", filters::category_of(&ext))
                }
            );
            return o;
        }

        let (dcount, dsize, _) = t.direct_files(id);
        let _ = writeln!(o, "{:<14}{}", "Files:", fmt::count(n.files));
        let _ = writeln!(o, "{:<14}{}", "Folders:", fmt::count(n.dirs));
        let _ = writeln!(
            o,
            "{:<14}{} files, {} (directly in this folder)",
            "Loose files:",
            fmt::count(dcount),
            fmt::size(dsize)
        );

        if types {
            let mut map: HashMap<String, (u64, u64)> = HashMap::new();
            let mut stack = vec![id];
            while let Some(i) = stack.pop() {
                let x = &t.nodes[i as usize];
                if x.is_dir {
                    stack.extend(x.children.iter().copied());
                } else {
                    let e = map.entry(filters::ext_of(&x.name)).or_insert((0, 0));
                    e.0 += x.size;
                    e.1 += 1;
                }
            }
            let mut rows: Vec<(String, u64, u64)> = map.into_iter().map(|(k, (s, c))| (k, s, c)).collect();
            rows.sort_by(|a, b| b.1.cmp(&a.1));
            let total = n.size.max(1);
            let _ = writeln!(o, "\nFILE TYPES ({})\n{line}", rows.len());
            let _ = writeln!(o, "{:<18}{:<16}{:>10}{:>14}{:>9}", "Extension", "Type", "Files", "Size", "Share");
            for (ext, size, count) in &rows {
                let label = if ext.is_empty() { "(none)".to_string() } else { format!(".{}", fmt::short(ext, 15)) };
                let kind = if ext.is_empty() { "Other" } else { filters::category_of(ext) };
                let _ = writeln!(
                    o,
                    "{:<18}{:<16}{:>10}{:>14}{:>8.1}%",
                    label,
                    kind,
                    fmt::count(*count),
                    fmt::size(*size),
                    *size as f64 * 100.0 / total as f64
                );
            }
        }

        if folders {
            let mut dirs: Vec<u32> = n
                .children
                .iter()
                .copied()
                .filter(|&c| t.nodes[c as usize].is_dir)
                .collect();
            dirs.sort_by(|a, b| t.nodes[*b as usize].size.cmp(&t.nodes[*a as usize].size));
            let _ = writeln!(o, "\nSUBFOLDERS ({})\n{line}", dirs.len());
            let _ = writeln!(o, "{:<40}{:>14}{:>12}{:>12}", "Name", "Size", "Files", "Folders");
            for c in dirs {
                let x = &t.nodes[c as usize];
                let _ = writeln!(
                    o,
                    "{:<40}{:>14}{:>12}{:>12}",
                    fmt::short(&x.name, 38),
                    fmt::size(x.size),
                    fmt::count(x.files),
                    fmt::count(x.dirs)
                );
            }
            if dcount > 0 {
                let _ = writeln!(
                    o,
                    "{:<40}{:>14}{:>12}{:>12}",
                    format!("[{} files]", fmt::count(dcount)),
                    fmt::size(dsize),
                    fmt::count(dcount),
                    "-"
                );
            }
        }

        if top {
            let mut heap: BinaryHeap<Reverse<(u64, u32)>> = BinaryHeap::new();
            let mut stack = vec![id];
            while let Some(i) = stack.pop() {
                let x = &t.nodes[i as usize];
                if x.is_dir {
                    stack.extend(x.children.iter().copied());
                } else {
                    heap.push(Reverse((x.size, i)));
                    if heap.len() > top_n {
                        heap.pop();
                    }
                }
            }
            let mut files: Vec<u32> = heap.into_iter().map(|Reverse((_, i))| i).collect();
            files.sort_by(|a, b| t.nodes[*b as usize].size.cmp(&t.nodes[*a as usize].size));
            let base = t.path_of(id);
            let _ = writeln!(o, "\nLARGEST FILES ({})\n{line}", files.len());
            for f in files {
                let x = &t.nodes[f as usize];
                let full = t.path_of(f);
                let rel = full.strip_prefix(&base).map(|r| r.display().to_string()).unwrap_or_else(|_| full.display().to_string());
                let _ = writeln!(o, "{:>12}  {:<18}{}", fmt::size(x.size), fmt::date(x.modified), rel);
            }
        }
        o
    }

    fn report_window(&mut self, ctx: &egui::Context) {
        let Some(r) = self.report.as_ref() else { return };
        if r.dirty {
            let text = self.build_report(r.id, r.types, r.folders, r.top, r.top_n);
            if let Some(r) = self.report.as_mut() {
                r.text = text;
                r.dirty = false;
            }
        }
        let title = match (&self.tree, self.report.as_ref()) {
            (Some(t), Some(r)) if (r.id as usize) < t.nodes.len() => {
                if r.id == t.root {
                    format!("Details: {}", t.display_path(r.id))
                } else {
                    format!("Details: {}", t.nodes[r.id as usize].name)
                }
            }
            _ => "Details".to_string(),
        };
        let p = self.pal;
        let mut open = true;
        let mut message = None;
        if let Some(r) = self.report.as_mut() {
            egui::Window::new(title)
                .id(egui::Id::new("report_window"))
                .collapsible(false)
                .resizable(true)
                .default_size([820.0, 580.0])
                .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                .open(&mut open)
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        let mut changed = false;
                        changed |= ui.checkbox(&mut r.types, "File types").changed();
                        changed |= ui.checkbox(&mut r.folders, "Subfolders").changed();
                        changed |= ui.checkbox(&mut r.top, "Largest files").changed();
                        ui.label(RichText::new("Show").color(p.muted));
                        for n in [10usize, 25, 100] {
                            if ui.selectable_label(r.top_n == n, n.to_string()).clicked() {
                                r.top_n = n;
                                changed = true;
                            }
                        }
                        if changed {
                            r.dirty = true;
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("Save as .txt…").clicked() {
                                if let Some(f) = rfd::FileDialog::new()
                                    .set_file_name("Flash Size details.txt")
                                    .add_filter("Text", &["txt"])
                                    .save_file()
                                {
                                    message = Some(match std::fs::write(&f, r.text.replace('\n', "\r\n")) {
                                        Ok(()) => (format!("Saved to {}", f.display()), false),
                                        Err(e) => (format!("Couldn't save: {e}"), true),
                                    });
                                }
                            }
                            if ui.button("Copy all").clicked() {
                                let t = r.text.clone();
                                ui.ctx().output_mut(|o| o.copied_text = t);
                                message = Some(("Details copied to the clipboard".to_string(), false));
                            }
                        });
                    });
                    ui.separator();
                    egui::ScrollArea::both()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            let mut view: &str = r.text.as_str();
                            ui.add(
                                egui::TextEdit::multiline(&mut view)
                                    .font(egui::TextStyle::Monospace)
                                    .desired_width(f32::INFINITY),
                            );
                        });
                });
        }
        if let Some(m) = message {
            self.message = Some(m);
        }
        if !open {
            self.report = None;
        }
    }

    fn keyboard(&self, ctx: &egui::Context, acts: &mut Vec<Action>) {
        if !acts.is_empty() || self.pending_delete.is_some() || ctx.wants_keyboard_input() {
            return;
        }
        let sel = self.selected;
        let multi = self.multi.len() > 1;
        let current = self.current;
        let is_dir = |id: u32| {
            self.tree
                .as_ref()
                .map(|t| t.nodes[id as usize].is_dir)
                .unwrap_or(false)
        };
        ctx.input(|i| {
            let m = i.modifiers;
            if i.key_pressed(egui::Key::Delete) {
                if sel.is_some() || multi {
                    acts.push(Action::AskBulk(m.shift));
                }
            } else if m.ctrl && i.key_pressed(egui::Key::A) {
                acts.push(Action::SelectAll);
            } else if i.key_pressed(egui::Key::Escape) && multi {
                acts.push(Action::ClearSelection);
            } else if i.key_pressed(egui::Key::Backspace) {
                acts.push(Action::Up);
            } else if m.alt && i.key_pressed(egui::Key::ArrowLeft) {
                acts.push(Action::Back);
            } else if m.alt && i.key_pressed(egui::Key::ArrowRight) {
                acts.push(Action::Forward);
            } else if i.key_pressed(egui::Key::Enter) {
                if let Some(s) = sel {
                    acts.push(if m.alt {
                        Action::Properties(s)
                    } else if is_dir(s) {
                        Action::Navigate(s)
                    } else {
                        Action::Open(s)
                    });
                }
            } else if i.key_pressed(egui::Key::F5) {
                if self.tree.is_some() {
                    acts.push(Action::Rescan(current));
                }
            } else if m.ctrl && m.shift && i.key_pressed(egui::Key::C) {
                if let Some(s) = sel {
                    acts.push(Action::CopyPath(s));
                }
            } else if m.ctrl && i.key_pressed(egui::Key::U) {
                if let Some(s) = sel {
                    acts.push(Action::Unlock(s, UnlockMode::Unlock));
                }
            } else if m.ctrl && i.key_pressed(egui::Key::F) {
                acts.push(Action::FilterExt(String::new()));
            } else if m.ctrl && i.key_pressed(egui::Key::N) {
                acts.push(Action::Browse);
            } else if m.ctrl && i.key_pressed(egui::Key::S) {
                acts.push(Action::Export(ExportKind::Csv));
            } else if m.ctrl && i.key_pressed(egui::Key::Comma) {
                acts.push(Action::OpenOptions);
            }
        });
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Follow Windows' light/dark setting when the theme is Auto.
        if self.settings.theme == ThemeMode::Auto && self.last_theme_check.elapsed() > Duration::from_secs(2) {
            self.last_theme_check = Instant::now();
            if resolve_dark(&self.settings) != self.dark_now {
                self.apply_theme(ctx);
            }
        }
        if ctx.style().interaction.selectable_labels {
            self.apply_theme(ctx);
        }

        self.poll();
        if self.busy() {
            ctx.request_repaint_after(Duration::from_millis(120));
        }
        if !self.watch_buf.is_empty() {
            let wait = Duration::from_millis(2500);
            if self.watch_applied.elapsed() >= wait && !self.busy() {
                let list = std::mem::take(&mut self.watch_buf);
                self.apply_changes(list);
                self.watch_applied = Instant::now();
            } else {
                ctx.request_repaint_after(wait.saturating_sub(self.watch_applied.elapsed()));
            }
        }
        if self.compare.is_some() {
            self.recompute_compare(false);
        }
        self.owner_budget.set(8);
        self.owner_waiting.set(false);

        // Fill caches the visible view needs.
        if self.tree.is_some() {
            if self.show_filters && self.filters.is_search() {
                self.ensure_search();
            }
            match self.vtab {
                VTab::Extensions | VTab::Chart => self.ensure_types(),
                VTab::Top => self.ensure_largest(),
                VTab::Age => self.ensure_ages(),
                VTab::Details => {}
            }
        }

        let mut acts: Vec<Action> = Vec::new();
        let mut title = match &self.tree {
            Some(t) => format!("{} - Flash Size", t.display_path(self.current)),
            None => "Flash Size".to_string(),
        };
        if self.is_admin {
            title.push_str(" (Administrator)");
        }
        title_bar(ctx, &self.pal, &title, self.logo.as_ref(), true);
        window_frame(ctx, &self.pal);
        let file_rect = self.tab_bar(ctx, &mut acts);
        self.ribbon(ctx, &mut acts);
        self.address_bar(ctx, &mut acts);
        if self.show_filters {
            self.filter_bar(ctx);
        }
        if self.settings.show_status {
            self.status_bar(ctx, &mut acts);
        }
        if self.show_tree() {
            self.left_panel(ctx, &mut acts);
        }
        self.central(ctx, &mut acts);
        self.file_menu(ctx, file_rect, &mut acts);
        self.delete_dialog(ctx);
        self.info_windows(ctx);
        self.report_window(ctx);

        // Options window
        let outcome = match self.options.as_mut() {
            Some(view) => view.show(ctx, &self.pal),
            None => OptionsOutcome::None,
        };
        match outcome {
            OptionsOutcome::None => {}
            OptionsOutcome::Cancel => self.options = None,
            OptionsOutcome::Apply(s) => self.apply_settings(s, ctx),
            OptionsOutcome::Ok(s) => {
                self.apply_settings(s, ctx);
                self.options = None;
            }
        }

        // Unlock window
        if let Some(view) = self.unlock.as_mut() {
            let mut open = true;
            let mut outcome = UnlockOutcome::None;
            let allow_force = self.settings.force_handles;
            let is_admin = self.is_admin;
            let pal = self.pal;
            egui::Window::new(view.title())
                .id(egui::Id::new("unlock_window"))
                .collapsible(false)
                .resizable(true)
                .default_size([720.0, 520.0])
                .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                .open(&mut open)
                .show(ctx, |ui| {
                    outcome = view.ui(ui, &pal, allow_force, is_admin);
                });
            let changed = view.take_changes();
            match outcome {
                UnlockOutcome::None => {}
                UnlockOutcome::Close => open = false,
                UnlockOutcome::RestartAdmin => {
                    acts.push(Action::RunAsAdmin);
                }
            }
            if !open {
                self.unlock = None;
            }
            if changed {
                acts.push(Action::Rescan(self.current));
            }
        }

        // Cleanup window
        if let Some(view) = self.cleanup.as_mut() {
            let mut open = true;
            let mut outcome = CleanupOutcome::None;
            let pal = self.pal;
            let is_admin = self.is_admin;
            egui::Window::new("Cleanup suggestions")
                .id(egui::Id::new("cleanup_window"))
                .collapsible(false)
                .resizable(true)
                .default_size([760.0, 560.0])
                .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                .open(&mut open)
                .show(ctx, |ui| {
                    outcome = view.ui(ui, &pal, is_admin);
                });
            match outcome {
                CleanupOutcome::None => {}
                CleanupOutcome::Close => open = false,
                CleanupOutcome::EmptyFolders => acts.push(Action::FindEmpty),
                CleanupOutcome::Duplicates => acts.push(Action::FindDuplicates),
                CleanupOutcome::RunAsAdmin => acts.push(Action::RunAsAdmin),
                CleanupOutcome::Cleaned(freed) => {
                    self.message = Some((format!("Cleanup freed {}", fmt::size(freed)), false));
                    self.disk = self
                        .tree
                        .as_ref()
                        .and_then(|t| platform::disk_space(&t.root_path));
                    self.drives = load_drives(&self.settings);
                }
            }
            if !open {
                self.cleanup = None;
            }
        }

        self.bulk_dialog(ctx);
        self.dupes_dialog(ctx);
        self.update_window(ctx);
        self.tool_windows(ctx);
        if self.owner_waiting.get() {
            ctx.request_repaint_after(Duration::from_millis(30));
        }

        self.keyboard(ctx, &mut acts);
        for a in acts {
            self.apply(a, ctx);
        }
    }
}
