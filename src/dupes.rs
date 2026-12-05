//! Duplicate file finder.
//!
//! Files are grouped by size first (free, from the scan), then by a quick
//! hash of their start and end, and only then by a hash of the whole file,
//! so most files are never read in full.

use rayon::prelude::*;
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};

#[derive(Clone, Debug)]
pub struct Candidate {
    pub path: PathBuf,
    pub size: u64,
    pub modified: i64,
}

#[derive(Clone, Debug)]
pub struct Group {
    pub size: u64,
    pub files: Vec<Candidate>,
}

impl Group {
    /// Space that would be freed by keeping just one copy.
    pub fn wasted(&self) -> u64 {
        self.size * (self.files.len() as u64).saturating_sub(1)
    }
}

/// Shared with the UI while a search runs.
#[derive(Default)]
pub struct Progress {
    /// 0 = grouping, 1 = quick check, 2 = full check, 3 = done
    pub stage: AtomicU8,
    pub done: AtomicU64,
    pub total: AtomicU64,
    pub bytes: AtomicU64,
    pub cancel: AtomicBool,
}

const EDGE: u64 = 16 * 1024;

/// A fast 128-bit content hash (not for security, only for matching).
#[derive(Clone, Copy)]
struct Hasher {
    a: u64,
    b: u64,
    len: u64,
}

impl Hasher {
    fn new() -> Self {
        Self {
            a: 0x243F_6A88_85A3_08D3,
            b: 0x1319_8A2E_0370_7344,
            len: 0,
        }
    }
    fn update(&mut self, data: &[u8]) {
        let mut chunks = data.chunks_exact(8);
        for c in &mut chunks {
            self.word(u64::from_le_bytes([c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]]));
        }
        let rest = chunks.remainder();
        if !rest.is_empty() {
            let mut w = [0u8; 8];
            w[..rest.len()].copy_from_slice(rest);
            self.word(u64::from_le_bytes(w) ^ ((rest.len() as u64) << 56));
        }
        self.len += data.len() as u64;
    }
    #[inline]
    fn word(&mut self, v: u64) {
        self.a = (self.a ^ v).wrapping_mul(0x9E37_79B9_7F4A_7C15).rotate_left(29);
        self.b = (self.b.rotate_left(17) ^ v).wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
    }
    fn finish(self) -> u128 {
        let a = (self.a ^ self.len).wrapping_mul(0xFF51_AFD7_ED55_8CCD);
        let b = (self.b ^ (self.len << 1)).wrapping_mul(0xC4CE_B9FE_1A85_EC53);
        ((a ^ (a >> 33)) as u128) << 64 | (b ^ (b >> 29)) as u128
    }
}

/// Hash of the first and last 16 KB (the whole file if small).
fn quick_hash(c: &Candidate) -> Option<u128> {
    let mut f = File::open(&c.path).ok()?;
    let mut h = Hasher::new();
    let mut buf = vec![0u8; EDGE as usize];
    let n = read_full(&mut f, &mut buf)?;
    h.update(&buf[..n]);
    if c.size > 2 * EDGE {
        f.seek(SeekFrom::Start(c.size - EDGE)).ok()?;
        let n = read_full(&mut f, &mut buf)?;
        h.update(&buf[..n]);
    } else if c.size > EDGE {
        let n = read_full(&mut f, &mut buf)?;
        h.update(&buf[..n]);
    }
    Some(h.finish())
}

fn full_hash(c: &Candidate, p: &Progress) -> Option<u128> {
    let mut f = File::open(&c.path).ok()?;
    let mut h = Hasher::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        if p.cancel.load(Ordering::Relaxed) {
            return None;
        }
        let n = f.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        p.bytes.fetch_add(n as u64, Ordering::Relaxed);
    }
    Some(h.finish())
}

fn read_full(f: &mut File, buf: &mut [u8]) -> Option<usize> {
    let mut got = 0;
    while got < buf.len() {
        match f.read(&mut buf[got..]) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(_) => return None,
        }
    }
    Some(got)
}

/// Split each group by a key worked out for every file, in parallel.
/// Files the key can't be worked out for (unreadable) are dropped.
fn split<F>(groups: Vec<Vec<Candidate>>, p: &Progress, key: F) -> Vec<Vec<Candidate>>
where
    F: Fn(&Candidate) -> Option<u128> + Sync,
{
    p.done.store(0, Ordering::Relaxed);
    p.total.store(groups.iter().map(|g| g.len() as u64).sum(), Ordering::Relaxed);
    groups
        .into_par_iter()
        .flat_map_iter(|g| {
            let mut by: HashMap<u128, Vec<Candidate>> = HashMap::new();
            for c in g {
                if p.cancel.load(Ordering::Relaxed) {
                    break;
                }
                let k = key(&c);
                p.done.fetch_add(1, Ordering::Relaxed);
                if let Some(k) = k {
                    by.entry(k).or_default().push(c);
                }
            }
            by.into_values().filter(|v| v.len() > 1).collect::<Vec<_>>()
        })
        .collect()
}

/// Find files with the same contents.
pub fn find(cands: Vec<Candidate>, p: &Progress) -> Vec<Group> {
    p.stage.store(0, Ordering::Relaxed);
    let mut by_size: HashMap<u64, Vec<Candidate>> = HashMap::new();
    for c in cands {
        if c.size > 0 {
            by_size.entry(c.size).or_default().push(c);
        }
    }
    let groups: Vec<Vec<Candidate>> = by_size.into_values().filter(|v| v.len() > 1).collect();

    p.stage.store(1, Ordering::Relaxed);
    let groups = split(groups, p, quick_hash);
    if p.cancel.load(Ordering::Relaxed) {
        return Vec::new();
    }

    // Small files were read whole by the quick check already.
    let (small, big): (Vec<_>, Vec<_>) = groups.into_iter().partition(|g| g[0].size <= 2 * EDGE);
    p.stage.store(2, Ordering::Relaxed);
    let mut done = small;
    done.extend(split(big, p, |c| full_hash(c, p)));
    if p.cancel.load(Ordering::Relaxed) {
        return Vec::new();
    }

    // Two names of one hard-linked file aren't duplicates: deleting one
    // frees nothing.
    let mut out: Vec<Group> = done
        .into_iter()
        .filter_map(|mut files| {
            let mut seen = std::collections::HashSet::new();
            files.retain(|c| match crate::platform::link_info(&c.path) {
                Some((links, id)) if links > 1 => seen.insert(id),
                _ => true,
            });
            files.sort_by(|a, b| a.path.cmp(&b.path));
            (files.len() > 1).then(|| Group {
                size: files[0].size,
                files,
            })
        })
        .collect();
    out.sort_by(|a, b| b.wasted().cmp(&a.wasted()).then(a.files[0].path.cmp(&b.files[0].path)));
    p.stage.store(3, Ordering::Relaxed);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_real_duplicates_only() {
        let d = std::env::temp_dir().join(format!("fs-dupes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let big: Vec<u8> = (0..200_000u32).map(|i| (i * 7 % 251) as u8).collect();
        let mut big2 = big.clone();
        big2[100_000] ^= 1; // same size, same start and end, different middle
        let files: Vec<(&str, Vec<u8>)> = vec![
            ("a.bin", big.clone()),
            ("b.bin", big.clone()),
            ("c.bin", big2),
            ("s1.txt", b"hello".to_vec()),
            ("s2.txt", b"hello".to_vec()),
            ("s3.txt", b"world".to_vec()),
            ("e1", Vec::new()),
            ("e2", Vec::new()),
        ];
        let mut cands = Vec::new();
        for (n, data) in &files {
            let p = d.join(n);
            std::fs::write(&p, data).unwrap();
            cands.push(Candidate { path: p, size: data.len() as u64, modified: 0 });
        }
        let p = Progress::default();
        let g = find(cands, &p);
        let names: Vec<Vec<String>> = g
            .iter()
            .map(|g| g.files.iter().map(|c| c.path.file_name().unwrap().to_string_lossy().into_owned()).collect())
            .collect();
        assert_eq!(names, vec![vec!["a.bin", "b.bin"], vec!["s1.txt", "s2.txt"]]);
        assert_eq!(g[0].wasted(), 200_000);
        let mut h1 = Hasher::new();
        h1.update(b"abcdefgh12");
        let mut h2 = Hasher::new();
        h2.update(b"abcdefgh1");
        assert_ne!(h1.finish(), h2.finish());
        let _ = std::fs::remove_dir_all(&d);
    }
}
