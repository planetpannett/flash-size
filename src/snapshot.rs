//! Saved scans: a compact copy of a scan's tree on disk, so a later scan can
//! be compared with it, and the last scan can be shown straight away when
//! Flash Size opens.
//!
//! Files live in %APPDATA%\FlashSize\scans as `<key hash>-<time>.fss`.

use crate::scan::{Raw, Tree};
use std::fs;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};

const MAGIC: &[u8; 8] = b"FLSZSNP1";

/// What a saved scan is about, read without loading the whole tree.
#[derive(Clone, Debug)]
pub struct Header {
    pub file: PathBuf,
    pub created: i64,
    /// Identifies the scan target (see `key_of`).
    pub key: String,
    pub root_path: PathBuf,
    pub roots: Vec<PathBuf>,
    pub label: String,
    pub size: u64,
    pub files: u64,
    pub nodes: u64,
}

/// The target of a tree, used to match saved scans with it.
pub fn key_of(t: &Tree) -> String {
    if t.is_pool() {
        key_for_pool(&t.roots)
    } else {
        key_for_path(&t.root_path)
    }
}

pub fn dir() -> PathBuf {
    crate::settings::Settings::file_path()
        .parent()
        .map(|p| p.join("scans"))
        .unwrap_or_else(|| PathBuf::from("scans"))
}

fn hash_key(key: &str) -> u64 {
    // FNV-1a: stable between versions, unlike the std hasher.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in key.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

// ---------- encoding ----------

fn put_u(w: &mut impl Write, mut v: u64) -> io::Result<()> {
    let mut buf = [0u8; 10];
    let mut n = 0;
    loop {
        let b = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            buf[n] = b;
            n += 1;
            break;
        }
        buf[n] = b | 0x80;
        n += 1;
    }
    w.write_all(&buf[..n])
}

fn put_i(w: &mut impl Write, v: i64) -> io::Result<()> {
    put_u(w, ((v << 1) ^ (v >> 63)) as u64)
}

fn put_s(w: &mut impl Write, s: &str) -> io::Result<()> {
    put_u(w, s.len() as u64)?;
    w.write_all(s.as_bytes())
}

fn get_u(r: &mut impl Read) -> io::Result<u64> {
    let mut v = 0u64;
    let mut shift = 0;
    loop {
        let mut b = [0u8; 1];
        r.read_exact(&mut b)?;
        if shift < 64 {
            v |= ((b[0] & 0x7f) as u64) << shift;
        }
        if b[0] & 0x80 == 0 {
            return Ok(v);
        }
        shift += 7;
        if shift > 70 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "bad number"));
        }
    }
}

fn get_i(r: &mut impl Read) -> io::Result<i64> {
    let u = get_u(r)?;
    Ok(((u >> 1) as i64) ^ -((u & 1) as i64))
}

fn get_s(r: &mut impl Read) -> io::Result<String> {
    let n = get_u(r)? as usize;
    if n > 1 << 20 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "bad text"));
    }
    let mut b = vec![0u8; n];
    r.read_exact(&mut b)?;
    Ok(String::from_utf8_lossy(&b).into_owned())
}

/// Write the tree (only the parts still in use) to `w`.
pub fn write_tree(w: &mut impl Write, t: &Tree, created: i64) -> io::Result<()> {
    // Pre-order, so each node's parent comes before it.
    let mut order: Vec<(u32, u64)> = Vec::new(); // (node, new parent index + 1)
    let mut stack: Vec<(u32, u64)> = vec![(t.root, 0)];
    while let Some((id, parent)) = stack.pop() {
        let me = order.len() as u64 + 1;
        order.push((id, parent));
        // Reverse so children keep their order when popped.
        for &c in t.nodes[id as usize].children.iter().rev() {
            stack.push((c, me));
        }
    }
    let root = &t.nodes[t.root as usize];
    w.write_all(MAGIC)?;
    put_i(w, created)?;
    put_s(w, &key_of(t))?;
    put_s(w, &t.root_path.display().to_string())?;
    put_u(w, t.roots.len() as u64)?;
    for r in &t.roots {
        put_s(w, &r.display().to_string())?;
    }
    put_s(w, &root.name)?;
    put_u(w, root.size)?;
    put_u(w, root.files)?;
    put_u(w, order.len() as u64)?;
    for (id, parent) in order {
        let n = &t.nodes[id as usize];
        put_u(w, parent)?;
        put_s(w, &n.name)?;
        w.write_all(&[n.is_dir as u8])?;
        if !n.is_dir {
            put_u(w, n.size)?;
            put_u(w, n.alloc)?;
        }
        put_i(w, n.modified)?;
        put_u(w, n.attrs as u64)?;
    }
    Ok(())
}

fn read_header(r: &mut impl Read, file: PathBuf) -> io::Result<Header> {
    let mut m = [0u8; 8];
    r.read_exact(&mut m)?;
    if &m != MAGIC {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "not a Flash Size scan"));
    }
    let created = get_i(r)?;
    let key = get_s(r)?;
    let root_path = PathBuf::from(get_s(r)?);
    let nr = get_u(r)?.min(64);
    let mut roots = Vec::new();
    for _ in 0..nr {
        roots.push(PathBuf::from(get_s(r)?));
    }
    let label = get_s(r)?;
    let size = get_u(r)?;
    let files = get_u(r)?;
    let nodes = get_u(r)?;
    Ok(Header {
        file,
        created,
        key,
        root_path,
        roots,
        label,
        size,
        files,
        nodes,
    })
}

/// Read a tree written by `write_tree`.
pub fn read_tree(r: &mut impl Read, file: PathBuf) -> io::Result<(Header, Tree)> {
    let h = read_header(r, file)?;
    let count = h.nodes as usize;
    if count == 0 || count > 200_000_000 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "bad scan file"));
    }
    let mut raws: Vec<Raw> = Vec::with_capacity(count);
    let mut parents: Vec<usize> = Vec::with_capacity(count);
    for i in 0..count {
        let parent = get_u(r)? as usize;
        if (i == 0) != (parent == 0) || parent > i {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "bad scan file"));
        }
        let name = get_s(r)?;
        let mut d = [0u8; 1];
        r.read_exact(&mut d)?;
        let is_dir = d[0] != 0;
        let (size, alloc) = if is_dir { (0, 0) } else { (get_u(r)?, get_u(r)?) };
        let modified = get_i(r)?;
        let attrs = get_u(r)? as u32;
        raws.push(Raw {
            name,
            size,
            alloc,
            modified,
            attrs,
            is_dir,
            children: Vec::new(),
        });
        parents.push(parent);
    }
    // Attach children to parents, last first (children always follow parents).
    let mut kids: Vec<Vec<Raw>> = (0..count).map(|_| Vec::new()).collect();
    for i in (1..count).rev() {
        let mut raw = raws.pop().expect("one per node");
        raw.children = std::mem::take(&mut kids[i]);
        raw.children.reverse();
        kids[parents[i] - 1].push(raw);
    }
    let mut root = raws.pop().expect("root");
    root.children = std::mem::take(&mut kids[0]);
    root.children.reverse();
    let tree = if h.roots.is_empty() {
        Tree::build(h.root_path.clone(), root.modified, root.children)
    } else {
        Tree::build_pool(root.name, h.roots.clone(), root.children)
    };
    Ok((h, tree))
}

// ---------- files ----------

/// The bytes of a saved scan (made on the UI thread, written on another).
pub fn to_bytes(t: &Tree, created: i64) -> Vec<u8> {
    let mut v = Vec::with_capacity(t.nodes.len() * 32);
    let _ = write_tree(&mut v, t, created);
    v
}

/// Write a saved scan made by `to_bytes`, then drop the oldest beyond `keep`.
pub fn save_bytes(key: &str, created: i64, bytes: &[u8], keep: usize) -> io::Result<PathBuf> {
    let d = dir();
    fs::create_dir_all(&d)?;
    let file = d.join(format!("{:016x}-{}.fss", hash_key(key), created));
    let tmp = file.with_extension("tmp");
    {
        let mut w = BufWriter::with_capacity(1 << 20, fs::File::create(&tmp)?);
        w.write_all(bytes)?;
        w.flush()?;
    }
    fs::rename(&tmp, &file)?;
    prune(key, keep);
    Ok(file)
}

/// Saved scans of `key`, newest first.
pub fn list(key: &str) -> Vec<Header> {
    let prefix = format!("{:016x}-", hash_key(key));
    let mut out = Vec::new();
    let Ok(rd) = fs::read_dir(dir()) else { return out };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if !name.starts_with(&prefix) || !name.ends_with(".fss") {
            continue;
        }
        let Ok(f) = fs::File::open(e.path()) else { continue };
        let mut r = BufReader::with_capacity(4096, f);
        if let Ok(h) = read_header(&mut r, e.path()) {
            if h.key == key {
                out.push(h);
            }
        }
    }
    out.sort_by(|a, b| b.created.cmp(&a.created));
    out
}

/// Every saved scan, newest first.
pub fn list_all() -> Vec<Header> {
    let mut out = Vec::new();
    let Ok(rd) = fs::read_dir(dir()) else { return out };
    for e in rd.flatten() {
        if e.path().extension().map(|x| x == "fss").unwrap_or(false) {
            if let Ok(f) = fs::File::open(e.path()) {
                if let Ok(h) = read_header(&mut BufReader::with_capacity(4096, f), e.path()) {
                    out.push(h);
                }
            }
        }
    }
    out.sort_by(|a, b| b.created.cmp(&a.created));
    out
}

/// Keep only the newest `keep` saved scans of `key`.
pub fn prune(key: &str, keep: usize) {
    for h in list(key).into_iter().skip(keep.max(1)) {
        let _ = fs::remove_file(&h.file);
    }
}

pub fn load(file: &Path) -> io::Result<(Header, Tree)> {
    let f = fs::File::open(file)?;
    read_tree(&mut BufReader::with_capacity(1 << 20, f), file.to_path_buf())
}

/// The key a scan of `path` would have (for finding the last scan of it).
pub fn key_for_path(path: &Path) -> String {
    path.display().to_string().to_lowercase()
}

/// The key of a pool scan over `roots`.
pub fn key_for_pool(roots: &[PathBuf]) -> String {
    let mut k = String::from("pool|");
    for r in roots {
        k.push_str(&r.display().to_string().to_lowercase());
        k.push('|');
    }
    k
}

// ---------- comparing ----------

/// For each node of `new`, the size the same item had in `old`
/// (`u64::MAX` if it didn't exist then). Also returns the total size of
/// items that were in `old` but are gone now.
pub fn match_old(old: &Tree, new: &Tree) -> (Vec<u64>, u64) {
    let mut out = vec![u64::MAX; new.nodes.len()];
    let mut gone = 0u64;
    let mut stack: Vec<(u32, u32)> = vec![(new.root, old.root)];
    while let Some((n, o)) = stack.pop() {
        out[n as usize] = old.nodes[o as usize].size;
        let nn = &new.nodes[n as usize];
        let on = &old.nodes[o as usize];
        if !nn.is_dir || !on.is_dir {
            continue;
        }
        // Old children by name.
        let mut by_name: std::collections::HashMap<&str, u32> =
            std::collections::HashMap::with_capacity(on.children.len());
        for &c in &on.children {
            by_name.insert(old.nodes[c as usize].name.as_str(), c);
        }
        for &c in &nn.children {
            let name = new.nodes[c as usize].name.as_str();
            if let Some(oc) = by_name.remove(name) {
                if new.nodes[c as usize].is_dir == old.nodes[oc as usize].is_dir {
                    stack.push((c, oc));
                } else {
                    gone += old.nodes[oc as usize].size;
                }
            }
        }
        gone += by_name.values().map(|&c| old.nodes[c as usize].size).sum::<u64>();
    }
    (out, gone)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str, size: u64) -> Raw {
        Raw { name: name.into(), size, alloc: size + 1, modified: -5, attrs: 2, is_dir: false, children: Vec::new() }
    }
    fn dir(name: &str, children: Vec<Raw>) -> Raw {
        Raw { name: name.into(), size: 0, alloc: 0, modified: 77, attrs: 16, is_dir: true, children }
    }

    #[test]
    fn round_trip_and_compare() {
        let t = Tree::build(
            PathBuf::from("/d"),
            9,
            vec![
                dir("A", vec![file("a1", 300), dir("deep", vec![file("z", 1)])]),
                file("ü-file", 70_000_000_000),
                dir("Empty", vec![]),
            ],
        );
        let mut buf = Vec::new();
        write_tree(&mut buf, &t, 1_700_000_000).unwrap();
        let (h, back) = read_tree(&mut &buf[..], PathBuf::from("x")).unwrap();
        assert_eq!(h.created, 1_700_000_000);
        assert_eq!(h.key, "/d");
        assert_eq!(h.size, 70_000_000_301);
        assert_eq!(h.nodes, 7);
        let r = &back.nodes[back.root as usize];
        assert_eq!((r.size, r.files, r.dirs), (70_000_000_301, 3, 3));
        let a1 = back.find_path(Path::new("/d/A/a1")).unwrap();
        assert_eq!(back.nodes[a1 as usize].alloc, 301);
        assert_eq!(back.nodes[a1 as usize].modified, -5);
        assert_eq!(back.nodes[r.children[0] as usize].name, "ü-file");

        // Compare: a1 grew, z gone, new file added.
        let t2 = Tree::build(
            PathBuf::from("/d"),
            9,
            vec![dir("A", vec![file("a1", 500)]), file("new", 4), file("ü-file", 70_000_000_000), dir("Empty", vec![])],
        );
        let (old, gone) = match_old(&back, &t2);
        let a1n = t2.find_path(Path::new("/d/A/a1")).unwrap();
        let newn = t2.find_path(Path::new("/d/new")).unwrap();
        assert_eq!(old[a1n as usize], 300);
        assert_eq!(old[newn as usize], u64::MAX);
        assert_eq!(old[t2.root as usize], 70_000_000_301);
        assert_eq!(gone, 1);
    }

    #[test]
    fn pool_round_trip() {
        let t = Tree::build_pool(
            "Pool".into(),
            vec![PathBuf::from("/s"), PathBuf::from("/t")],
            vec![dir("/s", vec![file("m", 9)]), dir("/t", vec![file("n", 4)])],
        );
        let mut buf = Vec::new();
        write_tree(&mut buf, &t, 5).unwrap();
        let (h, back) = read_tree(&mut &buf[..], PathBuf::from("x")).unwrap();
        assert_eq!(h.key, key_for_pool(&t.roots));
        assert_eq!(h.label, "Pool");
        assert!(back.is_pool());
        assert!(back.find_path(Path::new("/t/n")).is_some());
        assert_eq!(back.nodes[back.root as usize].size, 13);
        assert!(read_tree(&mut &buf[..20], PathBuf::from("x")).is_err());
    }
}
