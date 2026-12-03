//! Directory scanning and the in-memory size tree.
//!
//! Normal scans read folders in parallel. The drive's top-level folders are
//! sent to the UI one by one as they finish, so results appear while the scan
//! is still running. Whole-drive scans can instead use the much faster NTFS
//! reader in `mft.rs` when running as administrator.

use crate::filters::glob_match;
use rayon::prelude::*;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// "No node" marker (the root's parent).
pub const NONE: u32 = u32::MAX;

pub const ATTR_READONLY: u32 = 0x1;
pub const ATTR_HIDDEN: u32 = 0x2;
pub const ATTR_SYSTEM: u32 = 0x4;
pub const ATTR_COMPRESSED: u32 = 0x800;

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
}

impl ScanCtx {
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
            let size = md.map(|m| m.len()).unwrap_or(0);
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
    let p = &ctx.progress;
    let mut top: Vec<Raw> = Vec::new();
    let mut dirs: Vec<(PathBuf, String)> = Vec::new();
    match fs::read_dir(&path) {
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
                let attrs = md.as_ref().map(attrs_of).unwrap_or(0);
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
                    let size = md.map(|m| m.len()).unwrap_or(0);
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

    let tree = Tree::build(path, root_modified, top);
    let ids: HashMap<String, u32> = tree.nodes[tree.root as usize]
        .children
        .iter()
        .filter(|&&c| tree.nodes[c as usize].is_dir)
        .map(|&c| (tree.nodes[c as usize].name.clone(), c))
        .collect();
    let pending: Vec<u32> = ids.values().copied().collect();
    send(ScanEvent::Root { tree, pending });

    let jobs: Vec<(PathBuf, u32)> = dirs
        .into_iter()
        .filter_map(|(dp, name)| ids.get(&name).map(|&id| (dp, id)))
        .collect();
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
    pub root_path: PathBuf,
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
            generation: 1,
        }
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

    fn resort(&mut self, id: u32) {
        let mut ch = std::mem::take(&mut self.nodes[id as usize].children);
        ch.sort_by(|a, b| self.nodes[*b as usize].size.cmp(&self.nodes[*a as usize].size));
        self.nodes[id as usize].children = ch;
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
            self.resort(id);
            id = self.nodes[id as usize].parent;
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
