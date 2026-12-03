//! Fast NTFS scanning: reads the drive's Master File Table (MFT) directly
//! instead of opening every folder, like WizTree does. Needs administrator
//! rights and only works on whole NTFS drives. Anything unexpected returns an
//! error and the caller falls back to a normal scan.

use crate::scan::{Raw, ScanCtx};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

pub const ROOT_FRN: usize = 5;

#[derive(Clone, Default)]
pub struct Entry {
    pub parent: u64,
    pub name: String,
    /// 0 = no name yet, 1 = DOS 8.3, 2 = POSIX, 3 = Win32. Higher wins.
    pub name_rank: u8,
    pub size: u64,
    pub alloc: u64,
    pub modified: i64,
    pub attrs: u32,
    pub is_dir: bool,
    pub in_use: bool,
}

fn u16_at(b: &[u8], o: usize) -> u16 {
    b.get(o..o + 2)
        .map(|s| u16::from_le_bytes([s[0], s[1]]))
        .unwrap_or(0)
}

fn u32_at(b: &[u8], o: usize) -> u32 {
    b.get(o..o + 4)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
        .unwrap_or(0)
}

fn u64_at(b: &[u8], o: usize) -> u64 {
    b.get(o..o + 8)
        .map(|s| {
            let mut a = [0u8; 8];
            a.copy_from_slice(s);
            u64::from_le_bytes(a)
        })
        .unwrap_or(0)
}

/// Windows FILETIME (100 ns ticks since 1601) to Unix seconds.
pub fn filetime_to_unix(ft: u64) -> i64 {
    if ft == 0 {
        0
    } else {
        (ft / 10_000_000) as i64 - 11_644_473_600
    }
}

/// Undo NTFS "update sequence" protection on a record. Every 512-byte stride
/// ends with a check value that must be swapped back for the real bytes.
pub fn apply_fixup(rec: &mut [u8]) -> bool {
    let usa_ofs = u16_at(rec, 4) as usize;
    let usa_count = u16_at(rec, 6) as usize;
    if usa_count < 2 || usa_ofs + usa_count * 2 > rec.len() {
        return false;
    }
    let usn = [rec[usa_ofs], rec[usa_ofs + 1]];
    for i in 1..usa_count {
        let end = i * 512;
        if end > rec.len() {
            return false;
        }
        let pos = end - 2;
        if rec[pos] != usn[0] || rec[pos + 1] != usn[1] {
            return false;
        }
        rec[pos] = rec[usa_ofs + 2 * i];
        rec[pos + 1] = rec[usa_ofs + 2 * i + 1];
    }
    true
}

/// Decode a data run list into (starting cluster, length in clusters).
/// Sparse runs have a starting cluster of -1.
pub fn parse_runlist(data: &[u8]) -> Option<Vec<(i64, u64)>> {
    let mut i = 0usize;
    let mut lcn: i64 = 0;
    let mut out = Vec::new();
    while i < data.len() {
        let h = data[i];
        if h == 0 {
            break;
        }
        let ls = (h & 0x0F) as usize;
        let os = (h >> 4) as usize;
        i += 1;
        if ls == 0 || ls > 8 || os > 8 || i + ls + os > data.len() {
            return None;
        }
        let mut len: u64 = 0;
        for k in 0..ls {
            len |= (data[i + k] as u64) << (8 * k);
        }
        i += ls;
        if os == 0 {
            out.push((-1, len));
        } else {
            let mut off: i64 = 0;
            for k in 0..os {
                off |= (data[i + k] as i64) << (8 * k);
            }
            let shift = 64 - 8 * os as u32;
            if shift > 0 && shift < 64 {
                off = (off << shift) >> shift;
            }
            i += os;
            lcn += off;
            out.push((lcn, len));
        }
    }
    Some(out)
}

/// Read one (already fixed-up) MFT record into `entries`.
pub fn parse_record(rec: &[u8], frn: usize, entries: &mut [Entry]) {
    if rec.len() < 48 || &rec[0..4] != b"FILE" {
        return;
    }
    let flags = u16_at(rec, 0x16);
    if flags & 1 == 0 {
        return; // not in use
    }
    let base = (u64_at(rec, 0x20) & 0x0000_FFFF_FFFF_FFFF) as usize;
    let target = if base != 0 { base } else { frn };
    if target >= entries.len() {
        return;
    }
    if base == 0 {
        entries[target].in_use = true;
        entries[target].is_dir = flags & 2 != 0;
    }

    let used = (u32_at(rec, 0x18) as usize).min(rec.len());
    let mut off = u16_at(rec, 0x14) as usize;
    while off + 16 <= used {
        let ty = u32_at(rec, off);
        if ty == 0xFFFF_FFFF {
            break;
        }
        let len = u32_at(rec, off + 4) as usize;
        if len < 16 || off + len > used {
            break;
        }
        let a = &rec[off..off + len];
        let non_resident = a[8] != 0;
        let name_len = a[9];
        let value = |a: &[u8]| -> Vec<u8> {
            let vlen = u32_at(a, 0x10) as usize;
            let vo = u16_at(a, 0x14) as usize;
            a.get(vo..vo + vlen).map(|s| s.to_vec()).unwrap_or_default()
        };
        match ty {
            // $STANDARD_INFORMATION: dates and attributes
            0x10 if !non_resident => {
                let v = value(a);
                let e = &mut entries[target];
                e.modified = filetime_to_unix(u64_at(&v, 0x08));
                e.attrs = u32_at(&v, 0x20);
            }
            // $FILE_NAME: name and parent folder
            0x30 if !non_resident => {
                let v = value(a);
                if v.len() >= 0x42 {
                    let nlen = v[0x40] as usize;
                    let rank = match v[0x41] {
                        1 | 3 => 3,
                        0 => 2,
                        2 => 1,
                        _ => 0,
                    };
                    if rank > entries[target].name_rank && v.len() >= 0x42 + nlen * 2 {
                        let units: Vec<u16> = (0..nlen).map(|k| u16_at(&v, 0x42 + k * 2)).collect();
                        let e = &mut entries[target];
                        e.name = String::from_utf16_lossy(&units);
                        e.parent = u64_at(&v, 0) & 0x0000_FFFF_FFFF_FFFF;
                        e.name_rank = rank;
                    }
                }
            }
            // $DATA (unnamed stream only): file size
            0x80 if name_len == 0 => {
                let e = &mut entries[target];
                if non_resident {
                    if u64_at(a, 0x10) == 0 {
                        e.size = u64_at(a, 0x30);
                        e.alloc = u64_at(a, 0x28);
                        let aflags = u16_at(a, 0x0C);
                        if aflags & 0x8001 != 0 && len >= 0x48 {
                            // compressed or sparse: real space used
                            e.alloc = u64_at(a, 0x40);
                        }
                    }
                } else {
                    e.size = u32_at(a, 0x10) as u64;
                    e.alloc = 0;
                }
            }
            _ => {}
        }
        off += len;
    }
}

/// Turn parsed records into the folder tree under the drive root.
pub fn build_children(entries: &[Entry], ctx: &ScanCtx, root: &Path) -> Vec<Raw> {
    let n = entries.len();
    let mut kids: Vec<Vec<u32>> = vec![Vec::new(); n];
    for (i, e) in entries.iter().enumerate() {
        if i == ROOT_FRN || !e.in_use || e.name_rank == 0 {
            continue;
        }
        let p = e.parent as usize;
        if p >= n || p == i || !entries[p].in_use || !entries[p].is_dir {
            continue;
        }
        kids[p].push(i as u32);
    }
    if ROOT_FRN >= n {
        return Vec::new();
    }
    let mut path = root.to_path_buf();
    make(ROOT_FRN, entries, &kids, &mut path, ctx, 0)
}

fn make(
    dir: usize,
    entries: &[Entry],
    kids: &[Vec<u32>],
    path: &mut PathBuf,
    ctx: &ScanCtx,
    depth: usize,
) -> Vec<Raw> {
    if depth > 400 {
        return Vec::new();
    }
    let p = &ctx.progress;
    let mut out = Vec::with_capacity(kids[dir].len());
    for &k in &kids[dir] {
        let e = &entries[k as usize];
        if e.is_dir {
            path.push(&e.name);
            if ctx.excluded(path, &e.name) {
                path.pop();
                continue;
            }
            p.dirs.fetch_add(1, Ordering::Relaxed);
            let children = make(k as usize, entries, kids, path, ctx, depth + 1);
            path.pop();
            out.push(Raw {
                name: e.name.clone(),
                size: 0,
                alloc: 0,
                modified: e.modified,
                attrs: e.attrs,
                is_dir: true,
                children,
            });
        } else {
            p.files.fetch_add(1, Ordering::Relaxed);
            p.bytes.fetch_add(e.size, Ordering::Relaxed);
            out.push(Raw {
                name: e.name.clone(),
                size: e.size,
                alloc: e.alloc,
                modified: e.modified,
                attrs: e.attrs,
                is_dir: false,
                children: Vec::new(),
            });
        }
    }
    out
}

fn total_alloc(raws: &[Raw]) -> u64 {
    raws.iter()
        .map(|r| if r.is_dir { total_alloc(&r.children) } else { r.alloc })
        .sum()
}

/// "C:\" or "C:" -> Some('C')
pub fn drive_letter(path: &Path) -> Option<char> {
    let s = path.to_string_lossy();
    let mut ch = s.chars();
    let l = ch.next()?;
    let rest: String = ch.collect();
    if l.is_ascii_alphabetic() && (rest == ":" || rest == ":\\" || rest == ":/") {
        Some(l.to_ascii_uppercase())
    } else {
        None
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::ffi::c_void;
    use std::fs::{File, OpenOptions};
    use std::os::windows::fs::{FileExt, OpenOptionsExt};
    use std::os::windows::io::AsRawHandle;

    #[link(name = "kernel32")]
    extern "system" {
        fn DeviceIoControl(
            h: *mut c_void,
            code: u32,
            in_buf: *const c_void,
            in_size: u32,
            out_buf: *mut c_void,
            out_size: u32,
            returned: *mut u32,
            overlapped: *mut c_void,
        ) -> i32;
    }

    const FSCTL_GET_NTFS_VOLUME_DATA: u32 = 0x0009_0064;

    /// Buffer aligned to 4 KB, as raw drive reads expect.
    struct AlignedBuf {
        v: Vec<u8>,
        off: usize,
        len: usize,
    }

    impl AlignedBuf {
        fn new(len: usize) -> Self {
            let v = vec![0u8; len + 4096];
            let off = (4096 - (v.as_ptr() as usize % 4096)) % 4096;
            Self { v, off, len }
        }
        fn bytes(&mut self) -> &mut [u8] {
            &mut self.v[self.off..self.off + self.len]
        }
    }

    fn read_at(f: &File, buf: &mut [u8], mut offset: u64) -> Result<(), String> {
        let mut done = 0usize;
        while done < buf.len() {
            match f.seek_read(&mut buf[done..], offset) {
                Ok(0) => return Err("unexpected end of drive".into()),
                Ok(n) => {
                    done += n;
                    offset += n as u64;
                }
                Err(e) => return Err(format!("drive read failed ({e})")),
            }
        }
        Ok(())
    }

    pub fn scan_volume(path: &Path, ctx: &ScanCtx) -> Result<Vec<Raw>, String> {
        let letter = drive_letter(path).ok_or("only used for whole drives")?;
        if !crate::platform::is_admin() {
            return Err("needs administrator".into());
        }
        let dev = format!(r"\\.\{letter}:");
        let file = OpenOptions::new()
            .read(true)
            .share_mode(0x1 | 0x2) // FILE_SHARE_READ | FILE_SHARE_WRITE
            .open(&dev)
            .map_err(|e| format!("can't open the drive ({e})"))?;

        let mut vd = [0u8; 256];
        let mut ret = 0u32;
        let ok = unsafe {
            DeviceIoControl(
                file.as_raw_handle() as *mut c_void,
                FSCTL_GET_NTFS_VOLUME_DATA,
                std::ptr::null(),
                0,
                vd.as_mut_ptr() as *mut c_void,
                vd.len() as u32,
                &mut ret,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err("not an NTFS drive".into());
        }
        let total_clusters = u64_at(&vd, 16);
        let free_clusters = u64_at(&vd, 24);
        let bps = (u32_at(&vd, 40) as u64).max(512);
        let bpc = u32_at(&vd, 44) as u64;
        let rs = u32_at(&vd, 48) as usize;
        let mft_valid = u64_at(&vd, 56);
        let mft_lcn = u64_at(&vd, 64);
        if bpc == 0 || !(512..=4096).contains(&rs) || mft_valid == 0 {
            return Err("unexpected drive layout".into());
        }

        // Record 0 describes where the MFT itself lives.
        let first_len = (rs as u64).div_ceil(bps) * bps;
        let mut first = AlignedBuf::new(first_len as usize);
        read_at(&file, first.bytes(), mft_lcn * bpc)?;
        let rec0 = &mut first.bytes()[..rs];
        if !apply_fixup(rec0) || &rec0[0..4] != b"FILE" {
            return Err("couldn't read the file table".into());
        }
        let mut extents = None;
        let mut off = u16_at(rec0, 0x14) as usize;
        while off + 16 <= rs {
            let ty = u32_at(rec0, off);
            let len = u32_at(rec0, off + 4) as usize;
            if ty == 0xFFFF_FFFF || len < 16 || off + len > rs {
                break;
            }
            let a = &rec0[off..off + len];
            if ty == 0x80 && a[8] != 0 && a[9] == 0 {
                let ro = u16_at(a, 0x20) as usize;
                extents = a.get(ro..).and_then(parse_runlist);
                break;
            }
            off += len;
        }
        let extents = extents.ok_or("couldn't find the file table's location")?;
        let mapped: u64 = extents.iter().map(|e| e.1).sum::<u64>() * bpc;
        if mapped < mft_valid {
            return Err("the file table is too fragmented".into());
        }

        let total_records = (mft_valid / rs as u64) as usize;
        let mut entries = vec![Entry::default(); total_records];
        let p = &ctx.progress;
        p.work_total.store(mft_valid, Ordering::Relaxed);

        let chunk = {
            let unit = (bpc as usize).max(rs);
            let c = (4 << 20) / unit * unit;
            c.max(unit)
        };
        let mut buf = AlignedBuf::new(chunk);
        let mut frn = 0usize;
        'outer: for (lcn, clusters) in extents {
            let ext_bytes = clusters * bpc;
            if lcn < 0 {
                frn += (ext_bytes / rs as u64) as usize;
                continue;
            }
            let mut done = 0u64;
            while done < ext_bytes {
                if p.cancel.load(Ordering::Relaxed) {
                    return Err("stopped".into());
                }
                let n = (chunk as u64).min(ext_bytes - done) as usize;
                let b = &mut buf.bytes()[..n];
                read_at(&file, b, lcn as u64 * bpc + done)?;
                for r in 0..n / rs {
                    if frn >= total_records {
                        break 'outer;
                    }
                    let rec = &mut b[r * rs..(r + 1) * rs];
                    if apply_fixup(rec) {
                        parse_record(rec, frn, &mut entries);
                    }
                    frn += 1;
                }
                done += n as u64;
                p.work_done.fetch_add(n as u64, Ordering::Relaxed);
            }
        }

        let root = PathBuf::from(format!("{letter}:\\"));
        let children = build_children(&entries, ctx, &root);
        drop(entries);

        // Sanity check against what Windows says is in use.
        let used = total_clusters.saturating_sub(free_clusters) * bpc;
        let counted = total_alloc(&children);
        if children.is_empty() || counted > used + used / 10 + (1 << 30) {
            return Err("results didn't add up".into());
        }
        Ok(children)
    }
}

#[cfg(windows)]
pub use imp::scan_volume;

#[cfg(not(windows))]
pub fn scan_volume(_path: &Path, _ctx: &ScanCtx) -> Result<Vec<Raw>, String> {
    Err("only available on Windows".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::{Progress, ScanCtx};
    use std::sync::Arc;

    fn put16(b: &mut [u8], o: usize, v: u16) {
        b[o..o + 2].copy_from_slice(&v.to_le_bytes());
    }
    fn put32(b: &mut [u8], o: usize, v: u32) {
        b[o..o + 4].copy_from_slice(&v.to_le_bytes());
    }
    fn put64(b: &mut [u8], o: usize, v: u64) {
        b[o..o + 8].copy_from_slice(&v.to_le_bytes());
    }

    /// Build a 1 KB record the way NTFS stores it on disk.
    fn record(flags: u16, base: u64, attrs: &[Vec<u8>]) -> Vec<u8> {
        let mut r = vec![0u8; 1024];
        r[0..4].copy_from_slice(b"FILE");
        put16(&mut r, 4, 0x30); // update sequence array offset
        put16(&mut r, 6, 3); // 1 check value + 2 strides
        put16(&mut r, 0x14, 0x38);
        put16(&mut r, 0x16, flags);
        put64(&mut r, 0x20, base);
        let mut off = 0x38;
        for a in attrs {
            r[off..off + a.len()].copy_from_slice(a);
            off += a.len();
        }
        put32(&mut r, off, 0xFFFF_FFFF);
        put32(&mut r, 0x18, (off + 8) as u32);
        // protect the last two bytes of each 512-byte stride
        let usn = [0xAB, 0xCD];
        for i in 1..3 {
            let pos = i * 512 - 2;
            r[0x30 + 2 * i] = r[pos];
            r[0x30 + 2 * i + 1] = r[pos + 1];
            r[pos] = usn[0];
            r[pos + 1] = usn[1];
        }
        r[0x30] = usn[0];
        r[0x31] = usn[1];
        r
    }

    fn resident(ty: u32, value: &[u8]) -> Vec<u8> {
        let len = (0x18 + value.len()).div_ceil(8) * 8;
        let mut a = vec![0u8; len];
        put32(&mut a, 0, ty);
        put32(&mut a, 4, len as u32);
        put32(&mut a, 0x10, value.len() as u32);
        put16(&mut a, 0x14, 0x18);
        a[0x18..0x18 + value.len()].copy_from_slice(value);
        a
    }

    fn file_name(parent: u64, name: &str, ns: u8) -> Vec<u8> {
        let units: Vec<u16> = name.encode_utf16().collect();
        let mut v = vec![0u8; 0x42 + units.len() * 2];
        put64(&mut v, 0, parent | (3u64 << 48)); // sequence number in the top bits
        v[0x40] = units.len() as u8;
        v[0x41] = ns;
        for (i, u) in units.iter().enumerate() {
            put16(&mut v, 0x42 + i * 2, *u);
        }
        resident(0x30, &v)
    }

    fn std_info(ft: u64, attrs: u32) -> Vec<u8> {
        let mut v = vec![0u8; 0x48];
        put64(&mut v, 0x08, ft);
        put32(&mut v, 0x20, attrs);
        resident(0x10, &v)
    }

    fn data_nonres(size: u64, alloc: u64) -> Vec<u8> {
        let mut a = vec![0u8; 0x48];
        put32(&mut a, 0, 0x80);
        put32(&mut a, 4, 0x48);
        a[8] = 1;
        put16(&mut a, 0x20, 0x40);
        put64(&mut a, 0x28, alloc);
        put64(&mut a, 0x30, size);
        a[0x40] = 0x11; // one run: 1-byte length, 1-byte offset
        a[0x41] = 4;
        a[0x42] = 0x20;
        a
    }

    #[test]
    fn fixup_and_runlist() {
        let mut r = record(1, 0, &[]);
        assert_eq!(&r[510..512], &[0xAB, 0xCD]);
        assert!(apply_fixup(&mut r));
        assert_eq!(&r[510..512], &[0, 0]);
        let mut bad = record(1, 0, &[]);
        bad[1022] = 0;
        assert!(!apply_fixup(&mut bad));

        // 0x21: 1-byte length, 2-byte offset; second run goes backwards
        let runs = parse_runlist(&[0x21, 0x10, 0x00, 0x01, 0x21, 0x08, 0xF0, 0xFF, 0x01, 0x05, 0x00]).unwrap();
        assert_eq!(runs, vec![(256, 16), (256 - 16, 8), (-1, 5)]);
    }

    #[test]
    fn records_build_a_tree() {
        let n = 40;
        let mut entries = vec![Entry::default(); n];
        let ft = 133_000_000_000_000_000u64;
        // root folder
        let mut r = record(3, 0, &[std_info(ft, 0), file_name(5, ".", 3)]);
        apply_fixup(&mut r);
        parse_record(&r, 5, &mut entries);
        // folder "Users" (30) in root
        let mut r = record(3, 0, &[std_info(ft, 0x10), file_name(5, "Users", 3)]);
        apply_fixup(&mut r);
        parse_record(&r, 30, &mut entries);
        // file "big.mkv" (31) in Users, with both a DOS and a Win32 name
        let mut r = record(
            1,
            0,
            &[
                std_info(ft, 0x20),
                file_name(30, "BIGMKV~1.MKV", 2),
                file_name(30, "big.mkv", 1),
                data_nonres(5_000_000, 5_001_216),
            ],
        );
        apply_fixup(&mut r);
        parse_record(&r, 31, &mut entries);
        // small resident file "a.txt" (32) in root
        let mut r = record(1, 0, &[file_name(5, "a.txt", 3), resident(0x80, b"hello")]);
        apply_fixup(&mut r);
        parse_record(&r, 32, &mut entries);
        // deleted file (33) must be ignored
        let mut r = record(0, 0, &[file_name(5, "gone.txt", 3), resident(0x80, b"x")]);
        apply_fixup(&mut r);
        parse_record(&r, 33, &mut entries);
        // extension record (34) holding big.mkv's data size update must merge into 31
        let mut r = record(1, 31, &[data_nonres(6_000_000, 6_000_640)]);
        apply_fixup(&mut r);
        parse_record(&r, 34, &mut entries);

        assert_eq!(entries[31].name, "big.mkv");
        assert_eq!(entries[31].parent, 30);
        assert_eq!(entries[31].size, 6_000_000);
        assert_eq!(entries[32].size, 5);
        assert!(entries[30].is_dir);
        assert!(!entries[33].in_use);
        assert_eq!(entries[31].modified, filetime_to_unix(ft));

        let ctx = ScanCtx {
            progress: Arc::new(Progress::default()),
            cluster: 4096,
            excludes: Vec::new(),
        };
        let kids = build_children(&entries, &ctx, Path::new("C:\\"));
        let mut names: Vec<_> = kids.iter().map(|k| k.name.clone()).collect();
        names.sort();
        assert_eq!(names, vec!["Users", "a.txt"]);
        let users = kids.iter().find(|k| k.name == "Users").unwrap();
        assert_eq!(users.children.len(), 1);
        assert_eq!(users.children[0].alloc, 6_000_640);
        assert_eq!(drive_letter(Path::new("c:\\")), Some('C'));
        assert_eq!(drive_letter(Path::new("C:\\Users")), None);
    }
}
