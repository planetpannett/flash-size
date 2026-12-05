//! Directory scanning and the in-memory size tree.
//!
//! Normal scans read folders in parallel. The drive's top-level folders are
//! sent to the UI one by one as they finish, so results appear while the scan
//! is still running. Whole-drive scans can instead use the much faster NTFS
//! reader in `mft.rs` when running as administrator.

use crate::filters::glob_match;
use rayon::prelude::*;
use std::collections::HashSet;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// "No node" marker (the root's parent).
pub const NONE: u32 = u32::MAX;

pub const ATTR_READONLY: u32 = 0x1;
pub const ATTR_HIDDEN: u32 = 0x2;
pub const ATTR_SYSTEM: u32 = 0x4;
pub const ATTR_COMPRESSED: u32 = 0x800;
/// Not a Windows attribute: marks the second and later names of a
/// hard-linked file, which are listed but not counted again.
pub const ATTR_HARDLINK: u32 = 0x8000_0000;

/// Live counters shared with the UI while a scan runs.
#[derive(Default)]
pub struct Progress {
    pub files: AtomicU64,
    pub dirs: AtomicU64,
    pub bytes: AtomicU64,
    pub errors: AtomicU64,
    pub cancel: AtomicBool,
    /// For scans that know their total work (fast NTFS mode): done / total.
    pub work_done: AtomicU64,
    pub work_total: AtomicU64,
}

impl Progress {
    pub fn fraction(&self) -> Option<f32> {
        let t = self.work_total.load(Ordering::Relaxed);
        if t == 0 {
            None
        } else {
            Some((self.work_done.load(Ordering::Relaxed) as f64 / t as f64).min(1.0) as f32)
        }
    }
}

/// A folder name or path the user wants skipped.
pub enum Exclude {
    /// Matches a folder's name (wildcards allowed), lower-case.
    Name(Vec<char>),
    /// Matches a full path and everything under it, lower-case, no trailing `\`.
    Path(String),
}

pub fn compile_excludes(list: &[String]) -> Vec<Exclude> {
    list.iter()
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .map(|s| {
            if s.contains('\\') || s.contains('/') || s.contains(':') {
                Exclude::Path(s.trim_end_matches(['\\', '/']).replace('/', "\\"))
            } else {
                Exclude::Name(s.chars().collect())
            }
        })
        .collect()
}

pub struct ScanCtx {
    pub progress: Arc<Progress>,
    /// Cluster size used to estimate allocated space.
    pub cluster: u64,
    pub excludes: Vec<Exclude>,
    /// Count hard-linked files once (needs each file opened, so slower).
    pub hardlinks: bool,
    pub seen_links: Mutex<HashSet<u128>>,
}

impl ScanCtx {
    pub fn new(progress: Arc<Progress>, cluster: u64, excludes: Vec<Exclude>) -> Self {
        Self {
            progress,
            cluster,
            excludes,
            hardlinks: false,
            seen_links: Mutex::new(HashSet::new()),
        }
    }

    /// True if this file is another name of a hard-linked file already counted.
    pub fn repeat_link(&self, path: &Path) -> bool {
        if !self.hardlinks {
            return false;
        }
        match crate::platform::link_info(path) {
            Some((links, id)) if links > 1 => match self.seen_links.lock() {
                Ok(mut seen) => !seen.insert(id),
                Err(_) => false,
            },
            _ => false,
        }
    }

    pub fn excluded(&self, path: &Path, name: &str) -> bool {
        if self.excludes.is_empty() {
            return false;
        }
        let lname: Vec<char> = name.to_lowercase().chars().collect();
        let mut lpath: Option<String> = None;
        self.excludes.iter().any(|e| match e {
            Exclude::Name(p) => glob_match(p, &lname),
            Exclude::Path(p) => {
                let lp = lpath.get_or_insert_with(|| path.to_string_lossy().to_lowercase());
                lp == p || (lp.starts_with(p.as_str()) && lp[p.len()..].starts_with('\\'))
            }
        })
    }

    pub fn alloc_of(&self, size: u64) -> u64 {
        let c = self.cluster.max(1);
        if size == 0 {
            0
        } else {
            size.div_ceil(c) * c
        }
    }
}

/// Owned scan result, built in parallel, then flattened into a `Tree`.
pub struct Raw {
    pub name: String,
    pub size: u64,
    pub alloc: u64,
    pub modified: i64,
    pub attrs: u32,
    pub is_dir: bool,
    pub children: Vec<Raw>,
}

pub fn secs(t: SystemTime) -> i64 {
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_secs() as i64,
        Err(e) => -(e.duration().as_secs() as i64),
    }
}

#[cfg(windows)]
fn attrs_of(md: &fs::Metadata) -> u32 {
    use std::os::windows::fs::MetadataExt;
    md.file_attributes()
}

#[cfg(not(windows))]
fn attrs_of(_md: &fs::Metadata) -> u32 {
    0
}

/// Everything inside `path`. Sub-folders are scanned in parallel.
/// Symlinks and junctions are skipped so nothing is counted twice.
pub fn scan_children(path: &Path, ctx: &ScanCtx) -> Vec<Raw> {
    let p = &ctx.progress;
    if p.cancel.load(Ordering::Relaxed) {
        return Vec::new();
    }
    let rd = match fs::read_dir(path) {
        Ok(rd) => rd,
        Err(_) => {
            p.errors.fetch_add(1, Ordering::Relaxed);
            return Vec::new();
        }
    };

    let mut out: Vec<Raw> = Vec::new();
    let mut dirs: Vec<(PathBuf, String, i64, u32)> = Vec::new();
    let mut bytes = 0u64;

    for entry in rd {
        let Ok(e) = entry else { continue };
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        let name = e.file_name().to_string_lossy().into_owned();
        let md = e.metadata().ok();
        let modified = md
            .as_ref()
            .and_then(|m| m.modified().ok())
            .map(secs)
            .unwrap_or(0);
        let attrs = md.as_ref().map(attrs_of).unwrap_or(0);
        if ft.is_dir() {
            let dp = e.path();
            if ctx.excluded(&dp, &name) {
                continue;
            }
            dirs.push((dp, name, modified, attrs));
        } else {
            let mut size = md.map(|m| m.len()).unwrap_or(0);
            let mut attrs = attrs;
            if size > 0 && ctx.repeat_link(&e.path()) {
                size = 0;
                attrs |= ATTR_HARDLINK;
            }
            bytes += size;
            out.push(Raw {
                name,
                size,
                alloc: ctx.alloc_of(size),
                modified,
                attrs,
                is_dir: false,
                children: Vec::new(),
            });
        }
    }

    p.files.fetch_add(out.len() as u64, Ordering::Relaxed);
    p.dirs.fetch_add(dirs.len() as u64, Ordering::Relaxed);
    p.bytes.fetch_add(bytes, Ordering::Relaxed);

    let sub: Vec<Raw> = dirs
        .into_par_iter()
        .map(|(dir_path, name, modified, attrs)| Raw {
            children: scan_children(&dir_path, ctx),
            name,
            size: 0,
            alloc: 0,
            modified,
            attrs,
            is_dir: true,
        })
        .collect();

    out.extend(sub);
    out
}

/// Messages a scan sends to the UI.
pub enum ScanEvent {
    /// The tree so far. `pending` lists top-level folders still being scanned.
    Root { tree: Tree, pending: Vec<u32> },
    /// A top-level folder has finished.
    Dir { node: u32, children: Vec<Raw> },
    /// The scan has finished.
    Done {
        secs: f64,
        fast: bool,
        note: Option<String>,
    },
}

/// Run a full scan of `path`, reporting through `send`.
pub fn run_scan<F>(path: PathBuf, ctx: Arc<ScanCtx>, try_fast: bool, send: F)
where
    F: Fn(ScanEvent) + Send + Clone,
{
    let started = Instant::now();
    let root_modified = fs::metadata(&path)
        .ok()
        .and_then(|m| m.modified().ok())
        .map(secs)
        .unwrap_or(0);

    let mut note = None;
    if try_fast {
        match crate::mft::scan_volume(&path, &ctx) {
            Ok(children) => {
                let tree = Tree::build(path, root_modified, children);
                send(ScanEvent::Root {
                    tree,
                    pending: Vec::new(),
                });
                send(ScanEvent::Done {
                    secs: started.elapsed().as_secs_f64(),
                    fast: true,
                    note: None,
                });
                return;
            }
            Err(e) => note = Some(format!("Fast NTFS mode not used: {e}")),
        }
    }

    // List the top level now, so the UI can show it straight away.
    let (top, dirs) = list_top(&path, &ctx);
    let tree = Tree::build(path, root_modified, top);
    let root = tree.root;
    let jobs: Vec<(PathBuf, u32)> = dirs
        .into_iter()
        .filter_map(|(dp, name)| tree.child_named(root, &name).map(|id| (dp, id)))
        .collect();
    finish_scan(tree, jobs, ctx, started, note, send);
}

/// Scan several drive letters (e.g. the shares of one storage pool) as one
/// tree. The root is named `name`; each drive is a folder under it.
pub fn run_pool_scan<F>(name: String, roots: Vec<PathBuf>, ctx: Arc<ScanCtx>, send: F)
where
    F: Fn(ScanEvent) + Send + Clone,
{
    let started = Instant::now();
    let mut drives: Vec<Raw> = Vec::new();
    let mut lists: Vec<Vec<(PathBuf, String)>> = Vec::new();
    for r in &roots {
        let (top, dirs) = list_top(r, &ctx);
        let modified = fs::metadata(r)
            .ok()
            .and_then(|m| m.modified().ok())
            .map(secs)
            .unwrap_or(0);
        drives.push(Raw {
            name: r.display().to_string(),
            size: 0,
            alloc: 0,
            modified,
            attrs: 0,
            is_dir: true,
            children: top,
        });
        lists.push(dirs);
    }
    let tree = Tree::build_pool(name, roots.clone(), drives);
    let mut jobs: Vec<(PathBuf, u32)> = Vec::new();
    for (r, dirs) in roots.iter().zip(lists) {
        let Some(did) = tree.child_named(tree.root, &r.display().to_string()) else { continue };
        for (dp, name) in dirs {
            if let Some(id) = tree.child_named(did, &name) {
                jobs.push((dp, id));
            }
        }
    }
    finish_scan(tree, jobs, ctx, started, None, send);
}

/// Send the first tree, scan each top-level folder in parallel, then finish.
fn finish_scan<F>(
    tree: Tree,
    jobs: Vec<(PathBuf, u32)>,
    ctx: Arc<ScanCtx>,
    started: Instant,
    note: Option<String>,
    send: F,
) where
    F: Fn(ScanEvent) + Send + Clone,
{
    let pending: Vec<u32> = jobs.iter().map(|j| j.1).collect();
    send(ScanEvent::Root { tree, pending });
    let ctx2 = ctx.clone();
    jobs.into_par_iter()
        .for_each_with(send.clone(), move |send, (dp, id)| {
            let children = scan_children(&dp, &ctx2);
            send(ScanEvent::Dir { node: id, children });
        });
    send(ScanEvent::Done {
        secs: started.elapsed().as_secs_f64(),
        fast: false,
        note,
    });
}

/// The entries directly inside `path` (files complete, folders empty), and
/// the folders still to scan.
fn list_top(path: &Path, ctx: &ScanCtx) -> (Vec<Raw>, Vec<(PathBuf, String)>) {
    let p = &ctx.progress;
    let mut top: Vec<Raw> = Vec::new();
    let mut dirs: Vec<(PathBuf, String)> = Vec::new();
    match fs::read_dir(path) {
        Ok(rd) => {
            for e in rd.flatten() {
                let Ok(ft) = e.file_type() else { continue };
                if ft.is_symlink() {
                    continue;
                }
                let name = e.file_name().to_string_lossy().into_owned();
                let md = e.metadata().ok();
                let modified = md
                    .as_ref()
                    .and_then(|m| m.modified().ok())
                    .map(secs)
                    .unwrap_or(0);
                let mut attrs = md.as_ref().map(attrs_of).unwrap_or(0);
                if ft.is_dir() {
                    let dp = e.path();
                    if ctx.excluded(&dp, &name) {
                        continue;
                    }
                    p.dirs.fetch_add(1, Ordering::Relaxed);
                    dirs.push((dp, name.clone()));
                    top.push(Raw {
                        name,
                        size: 0,
                        alloc: 0,
                        modified,
                        attrs,
                        is_dir: true,
                        children: Vec::new(),
                    });
                } else {
                    let mut size = md.map(|m| m.len()).unwrap_or(0);
                    if size > 0 && ctx.repeat_link(&e.path()) {
                        size = 0;
                        attrs |= ATTR_HARDLINK;
                    }
                    p.files.fetch_add(1, Ordering::Relaxed);
                    p.bytes.fetch_add(size, Ordering::Relaxed);
                    top.push(Raw {
                        name,
                        size,
                        alloc: ctx.alloc_of(size),
                        modified,
                        attrs,
                        is_dir: false,
                        children: Vec::new(),
                    });
                }
            }
        }
        Err(_) => {
            p.errors.fetch_add(1, Ordering::Relaxed);
        }
    }
    (top, dirs)
}

/// One entry read from disk, for keeping the tree up to date.
pub fn read_entry(path: &Path, ctx: &ScanCtx) -> Option<Raw> {
    let md = fs::symlink_metadata(path).ok()?;
    if md.file_type().is_symlink() {
        return None;
    }
    let name = path.file_name()?.to_string_lossy().into_owned();
    let modified = md.modified().ok().map(secs).unwrap_or(0);
    let attrs = attrs_of(&md);
    if md.is_dir() {
        Some(Raw {
            children: scan_children(path, ctx),
            name,
            size: 0,
            alloc: 0,
            modified,
            attrs,
            is_dir: true,
        })
    } else {
        let size = md.len();
        Some(Raw {
            name,
            size,
            alloc: ctx.alloc_of(size),
            modified,
            attrs,
            is_dir: false,
            children: Vec::new(),
        })
    }
}

pub struct Node {
    pub name: String,
    pub parent: u32,
    /// Total bytes (recursive for folders).
    pub size: u64,
    /// Allocated bytes on disk (recursive for folders).
    pub alloc: u64,
    /// Files inside (recursive). 0 for files.
    pub files: u64,
    /// Folders inside (recursive). 0 for files.
    pub dirs: u64,
    pub modified: i64,
    pub attrs: u32,
    pub is_dir: bool,
    /// Always kept sorted by size, largest first.
    pub children: Vec<u32>,
}

impl Node {
    pub fn is_system(&self) -> bool {
        self.attrs & ATTR_SYSTEM != 0 || self.name.starts_with('$')
    }
    pub fn is_compressed(&self) -> bool {
        self.attrs & ATTR_COMPRESSED != 0
    }
}

pub struct Tree {
    pub nodes: Vec<Node>,
    pub root: u32,
    /// The scanned folder. Empty for a pool scan, whose drives are in `roots`.
    pub root_path: PathBuf,
    /// Drive roots of a pool scan (empty for a normal scan).
    pub roots: Vec<PathBuf>,
    /// Bumped on every change so cached views know to refresh.
    pub generation: u64,
}

fn flatten(raw: Raw, parent: u32, nodes: &mut Vec<Node>) -> u32 {
    let idx = nodes.len() as u32;
    nodes.push(Node {
        name: raw.name,
        parent,
        size: raw.size,
        alloc: raw.alloc,
        files: 0,
        dirs: 0,
        modified: raw.modified,
        attrs: raw.attrs,
        is_dir: raw.is_dir,
        children: Vec::new(),
    });
    if raw.is_dir {
        let (mut size, mut alloc, mut files, mut dirs) = (0u64, 0u64, 0u64, 0u64);
        let mut children = Vec::with_capacity(raw.children.len());
        for c in raw.children {
            let ci = flatten(c, idx, nodes);
            let n = &nodes[ci as usize];
            size += n.size;
            alloc += n.alloc;
            if n.is_dir {
                dirs += 1 + n.dirs;
                files += n.files;
            } else {
                files += 1;
            }
            children.push(ci);
        }
        children.sort_by(|a, b| nodes[*b as usize].size.cmp(&nodes[*a as usize].size));
        let n = &mut nodes[idx as usize];
        n.size = size;
        n.alloc = alloc;
        n.files = files;
        n.dirs = dirs;
        n.children = children;
    }
    idx
}

impl Tree {
    pub fn build(root_path: PathBuf, modified: i64, children: Vec<Raw>) -> Tree {
        let mut nodes = Vec::new();
        let raw = Raw {
            name: root_path.display().to_string(),
            size: 0,
            alloc: 0,
            modified,
            attrs: 0,
            is_dir: true,
            children,
        };
        let root = flatten(raw, NONE, &mut nodes);
        Tree {
            nodes,
            root,
            root_path,
            roots: Vec::new(),
            generation: 1,
        }
    }

    /// A tree over several drive roots, each a folder under a root called `name`.
    pub fn build_pool(name: String, roots: Vec<PathBuf>, drives: Vec<Raw>) -> Tree {
        let mut t = Tree::build(PathBuf::new(), 0, drives);
        let r = t.root as usize;
        t.nodes[r].name = name;
        t.roots = roots;
        t
    }

    pub fn is_pool(&self) -> bool {
        !self.roots.is_empty()
    }

    /// A real folder on the scanned drive (for free space, cluster size).
    pub fn disk_path(&self) -> PathBuf {
        self.roots.first().cloned().unwrap_or_else(|| self.root_path.clone())
    }

    /// What to show for a node's location (the pool name for a pool's root).
    pub fn display_path(&self, id: u32) -> String {
        if id == self.root && self.is_pool() {
            self.nodes[id as usize].name.clone()
        } else {
            self.path_of(id).display().to_string()
        }
    }

    /// The scan root, and a pool's drive roots, can't be deleted or moved.
    pub fn is_protected(&self, id: u32) -> bool {
        id == self.root
            || id as usize >= self.nodes.len()
            || (self.is_pool() && self.nodes[id as usize].parent == self.root)
    }

    /// A child of `dir` by name (exact match first, then ignoring case).
    pub fn child_named(&self, dir: u32, name: &str) -> Option<u32> {
        let kids = &self.nodes.get(dir as usize)?.children;
        kids.iter()
            .copied()
            .find(|&c| self.nodes[c as usize].name == name)
            .or_else(|| {
                let l = name.to_lowercase();
                kids.iter()
                    .copied()
                    .find(|&c| self.nodes[c as usize].name.to_lowercase() == l)
            })
    }

    /// The node at `path`, if it is part of the tree.
    pub fn find_path(&self, path: &Path) -> Option<u32> {
        let (mut cur, rest) = if self.is_pool() {
            let mut found = None;
            for &d in &self.nodes[self.root as usize].children {
                let dp = Path::new(&self.nodes[d as usize].name);
                if let Some(rest) = strip_prefix_nocase(path, dp) {
                    found = Some((d, rest));
                    break;
                }
            }
            found?
        } else {
            (self.root, strip_prefix_nocase(path, &self.root_path)?)
        };
        for c in rest.components() {
            match c {
                Component::Normal(n) => cur = self.child_named(cur, &n.to_string_lossy())?,
                Component::CurDir => {}
                _ => return None,
            }
        }
        Some(cur)
    }

    /// Add a newly found file or folder under `parent`. Returns its id.
    pub fn add_child(&mut self, parent: u32, raw: Raw) -> u32 {
        let id = flatten(raw, parent, &mut self.nodes);
        self.nodes[parent as usize].children.push(id);
        let (size, alloc, files, dirs, is_dir) = {
            let n = &self.nodes[id as usize];
            (n.size, n.alloc, n.files, n.dirs, n.is_dir)
        };
        let (df, dd) = if is_dir { (files as i128, dirs as i128 + 1) } else { (1, 0) };
        self.place(parent, id);
        self.apply_delta(parent, size as i128, alloc as i128, df, dd);
        self.generation += 1;
        id
    }

    /// A file's size or date changed on disk.
    pub fn update_file(&mut self, id: u32, size: u64, alloc: u64, modified: i64, attrs: u32) {
        let (parent, os, oa) = {
            let n = &mut self.nodes[id as usize];
            let old = (n.parent, n.size, n.alloc);
            n.size = size;
            n.alloc = alloc;
            n.modified = modified;
            n.attrs = attrs;
            old
        };
        if parent != NONE {
            self.place(parent, id);
            self.apply_delta(parent, size as i128 - os as i128, alloc as i128 - oa as i128, 0, 0);
        }
        self.generation += 1;
    }

    /// Move `child` to its place in `dir`'s size-sorted child list.
    fn place(&mut self, dir: u32, child: u32) {
        let mut ch = std::mem::take(&mut self.nodes[dir as usize].children);
        if let Some(i) = ch.iter().position(|&c| c == child) {
            ch.remove(i);
        }
        let size = self.nodes[child as usize].size;
        let at = ch.partition_point(|&c| self.nodes[c as usize].size >= size);
        ch.insert(at, child);
        self.nodes[dir as usize].children = ch;
    }

    pub fn path_of(&self, id: u32) -> PathBuf {
        let mut names: Vec<&str> = Vec::new();
        let mut cur = id;
        while cur != self.root && cur != NONE {
            let n = &self.nodes[cur as usize];
            names.push(&n.name);
            cur = n.parent;
        }
        let mut p = self.root_path.clone();
        for name in names.iter().rev() {
            p.push(name);
        }
        p
    }

    /// True if `id` is `anc` or sits somewhere inside it.
    pub fn is_ancestor_or_self(&self, anc: u32, mut id: u32) -> bool {
        while id != NONE {
            if id == anc {
                return true;
            }
            id = self.nodes[id as usize].parent;
        }
        false
    }

    /// True if `id` is still part of the tree (not replaced or removed).
    pub fn is_live(&self, id: u32) -> bool {
        if id as usize >= self.nodes.len() {
            return false;
        }
        let mut cur = id;
        let mut guard = 0;
        while cur != self.root {
            let p = self.nodes[cur as usize].parent;
            if p == NONE || !self.nodes[p as usize].children.contains(&cur) {
                return false;
            }
            cur = p;
            guard += 1;
            if guard > 4096 {
                return false;
            }
        }
        true
    }

    pub fn depth(&self, mut id: u32) -> usize {
        let mut d = 0;
        while id != self.root && id != NONE {
            id = self.nodes[id as usize].parent;
            d += 1;
        }
        d
    }

    /// (count, total bytes, allocated bytes) of the files directly in a folder.
    pub fn direct_files(&self, id: u32) -> (u64, u64, u64) {
        let (mut count, mut size, mut alloc) = (0, 0, 0);
        for &c in &self.nodes[id as usize].children {
            let n = &self.nodes[c as usize];
            if !n.is_dir {
                count += 1;
                size += n.size;
                alloc += n.alloc;
            }
        }
        (count, size, alloc)
    }

    /// Add a size/count change to `id` and every folder above it.
    fn apply_delta(&mut self, mut id: u32, dsize: i128, dalloc: i128, dfiles: i128, ddirs: i128) {
        while id != NONE {
            {
                let n = &mut self.nodes[id as usize];
                n.size = (n.size as i128 + dsize).max(0) as u64;
                n.alloc = (n.alloc as i128 + dalloc).max(0) as u64;
                n.files = (n.files as i128 + dfiles).max(0) as u64;
                n.dirs = (n.dirs as i128 + ddirs).max(0) as u64;
            }
            let parent = self.nodes[id as usize].parent;
            if parent != NONE && dsize != 0 {
                self.place(parent, id);
            }
            id = parent;
        }
    }

    /// Remove a node (after it was deleted from disk).
    pub fn remove(&mut self, id: u32) -> bool {
        let parent = self.nodes[id as usize].parent;
        if parent == NONE {
            return false;
        }
        let (size, alloc, files, dirs, is_dir) = {
            let n = &self.nodes[id as usize];
            (n.size, n.alloc, n.files, n.dirs, n.is_dir)
        };
        self.nodes[parent as usize].children.retain(|&c| c != id);
        let (df, dd) = if is_dir {
            (files as i128, dirs as i128 + 1)
        } else {
            (1, 0)
        };
        self.apply_delta(parent, -(size as i128), -(alloc as i128), -df, -dd);
        self.generation += 1;
        true
    }

    /// Swap a folder's contents for a fresh scan. Returns the folder's new id.
    pub fn replace(&mut self, old: u32, children: Vec<Raw>) -> u32 {
        let (parent, name, modified, attrs, os, oa, of, od) = {
            let n = &self.nodes[old as usize];
            (
                n.parent, n.name.clone(), n.modified, n.attrs, n.size, n.alloc, n.files, n.dirs,
            )
        };
        let raw = Raw {
            name,
            size: 0,
            alloc: 0,
            modified,
            attrs,
            is_dir: true,
            children,
        };
        let new = flatten(raw, parent, &mut self.nodes);
        if parent == NONE {
            self.root = new;
        } else {
            for c in self.nodes[parent as usize].children.iter_mut() {
                if *c == old {
                    *c = new;
                }
            }
            let (ns, na, nf, nd) = {
                let n = &self.nodes[new as usize];
                (n.size, n.alloc, n.files, n.dirs)
            };
            self.place(parent, new);
            self.apply_delta(
                parent,
                ns as i128 - os as i128,
                na as i128 - oa as i128,
                nf as i128 - of as i128,
                nd as i128 - od as i128,
            );
        }
        self.generation += 1;
        new
    }
}

/// `path` with `prefix` taken off the front, ignoring letter case.
fn strip_prefix_nocase<'a>(path: &'a Path, prefix: &Path) -> Option<&'a Path> {
    if let Ok(r) = path.strip_prefix(prefix) {
        return Some(r);
    }
    let mut it = path.components();
    for want in prefix.components() {
        let got = it.next()?;
        let a = got.as_os_str().to_string_lossy().to_lowercase();
        let b = want.as_os_str().to_string_lossy().to_lowercase();
        if a != b {
            return None;
        }
    }
    Some(it.as_path())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str, size: u64) -> Raw {
        Raw { name: name.into(), size, alloc: size, modified: 0, attrs: 0, is_dir: false, children: Vec::new() }
    }
    fn dir(name: &str, children: Vec<Raw>) -> Raw {
        Raw { name: name.into(), size: 0, alloc: 0, modified: 0, attrs: 0, is_dir: true, children }
    }

    #[test]
    fn edits_keep_totals_and_order() {
        let root = if cfg!(windows) { "C:\\data" } else { "/data" };
        let mut t = Tree::build(
            PathBuf::from(root),
            0,
            vec![dir("A", vec![file("a1", 100), file("a2", 50)]), dir("B", vec![file("b1", 10)]), file("x", 5)],
        );
        let r = t.root;
        assert_eq!(t.nodes[r as usize].size, 165);
        let a = t.child_named(r, "a").unwrap();
        let a2 = t.find_path(&PathBuf::from(root).join("A").join("A2")).unwrap();
        assert_eq!(t.nodes[a2 as usize].name, "a2");
        // grow a file: totals and order follow
        let b = t.child_named(r, "B").unwrap();
        let b1 = t.child_named(b, "b1").unwrap();
        t.update_file(b1, 1000, 1000, 1, 0);
        assert_eq!(t.nodes[r as usize].size, 1155);
        assert_eq!(t.nodes[r as usize].children[0], b);
        // add and remove
        let n = t.add_child(a, dir("new", vec![file("n1", 7), file("n2", 3)]));
        assert_eq!(t.nodes[a as usize].files, 4);
        assert_eq!(t.nodes[r as usize].dirs, 3);
        assert_eq!(t.nodes[r as usize].size, 1165);
        t.remove(n);
        assert_eq!(t.nodes[r as usize].size, 1155);
        assert_eq!(t.nodes[r as usize].files, 4);
        assert!(t.find_path(&PathBuf::from(root).join("A").join("new")).is_none());
        assert!(t.find_path(Path::new("/elsewhere/A")).is_none());
    }

    #[test]
    fn pool_paths() {
        let t = Tree::build_pool(
            "Pool".into(),
            vec![PathBuf::from("/s"), PathBuf::from("/t")],
            vec![dir("/s", vec![file("m.mkv", 9)]), dir("/t", vec![dir("TV", vec![file("e.mkv", 4)])])],
        );
        assert!(t.is_pool());
        assert_eq!(t.display_path(t.root), "Pool");
        let e = t.find_path(Path::new("/t/TV/e.mkv")).unwrap();
        assert_eq!(t.path_of(e), PathBuf::from("/t/TV/e.mkv"));
        let s = t.child_named(t.root, "/s").unwrap();
        assert!(t.is_protected(s));
        assert!(!t.is_protected(e));
        assert_eq!(t.nodes[t.root as usize].size, 13);
    }
}
