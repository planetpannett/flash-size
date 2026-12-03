//! Drive list: hides empty drive slots and folds drive letters that point at
//! the same storage (e.g. several mapped shares of one storage pool) into a
//! single row.

/// One drive letter as reported by Windows.
#[derive(Clone, Debug, Default)]
pub struct DriveInfo {
    /// "C:\"
    pub root: String,
    pub total: u64,
    pub free: u64,
    /// The drive answered (has media / the share is reachable).
    pub ready: bool,
    /// Mapped network drive.
    pub network: bool,
    /// Volume serial number (0 if unknown).
    pub serial: u32,
    /// Volume label, e.g. "DrivePool".
    pub label: String,
    /// Network path for mapped drives, e.g. "\\server\Movies".
    pub unc: Option<String>,
}

/// A drive letter inside a row.
#[derive(Clone, Debug)]
pub struct Member {
    pub root: String,
    pub share: Option<String>,
}

/// One row in the drive list: a single drive, or a pool of several letters.
#[derive(Clone, Debug)]
pub struct DriveRow {
    pub key: String,
    pub name: String,
    pub members: Vec<Member>,
    pub total: u64,
    pub free: u64,
    pub network: bool,
}

impl DriveRow {
    pub fn is_pool(&self) -> bool {
        self.members.len() > 1
    }
    pub fn first_root(&self) -> &str {
        &self.members[0].root
    }
    /// "S: T: U:"
    pub fn letters(&self) -> String {
        self.members
            .iter()
            .map(|m| m.root.trim_end_matches('\\').to_string())
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// "\\server\share\x" -> "server"
pub fn server_of(unc: &str) -> Option<String> {
    let rest = unc.strip_prefix("\\\\")?;
    let s = rest.split('\\').next()?.trim();
    (!s.is_empty()).then(|| s.to_string())
}

fn group_key(d: &DriveInfo) -> Option<String> {
    if d.serial != 0 {
        return Some(format!("vol-{:08X}-{}", d.serial, d.total));
    }
    if d.network {
        if let Some(server) = d.unc.as_deref().and_then(server_of) {
            return Some(format!("srv-{}-{}", server.to_lowercase(), d.total));
        }
    }
    None
}

/// Build the drive list. With `group`, letters on the same volume (same
/// serial number and size, or same server and size) become one row. With
/// `hide_not_ready`, empty card readers, disconnected shares and other
/// drives with no size are left out.
pub fn rows(list: Vec<DriveInfo>, group: bool, hide_not_ready: bool) -> Vec<DriveRow> {
    let mut out: Vec<DriveRow> = Vec::new();
    for d in list {
        if hide_not_ready && (!d.ready || d.total == 0) {
            continue;
        }
        let member = Member { root: d.root.clone(), share: d.unc.clone() };
        let key = if group { group_key(&d) } else { None };
        if let Some(k) = &key {
            if let Some(row) = out.iter_mut().find(|r| &r.key == k) {
                row.members.push(member);
                continue;
            }
        }
        let name = if !d.label.trim().is_empty() {
            d.label.trim().to_string()
        } else if let Some(s) = d.unc.as_deref().and_then(server_of) {
            format!("\\\\{s}")
        } else {
            "Storage pool".to_string()
        };
        out.push(DriveRow {
            key: key.unwrap_or_else(|| format!("root-{}", d.root)),
            // Kept for when the row turns out to be a pool.
            name,
            members: vec![member],
            total: d.total,
            free: d.free,
            network: d.network,
        });
    }
    // Single drives are shown by their letter.
    for r in &mut out {
        if !r.is_pool() {
            r.name = r.members[0].root.clone();
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(root: &str, total: u64, serial: u32, unc: Option<&str>) -> DriveInfo {
        DriveInfo {
            root: root.into(),
            total,
            free: total / 2,
            ready: total > 0,
            network: unc.is_some(),
            serial,
            label: if unc.is_some() { "DrivePool".into() } else { String::new() },
            unc: unc.map(String::from),
        }
    }

    #[test]
    fn pools_and_empty_slots() {
        let list = vec![
            d("C:\\", 2_000, 0x1111, None),
            d("D:\\", 5_000, 0x2222, None),
            d("F:\\", 0, 0, None),
            d("S:\\", 65_000, 0xABCD, Some("\\\\SERVER\\Movies")),
            d("T:\\", 65_000, 0xABCD, Some("\\\\SERVER\\TV")),
            d("U:\\", 65_000, 0, Some("\\\\server\\Music")),
            d("V:\\", 65_000, 0, Some("\\\\server\\Kids")),
            d("W:\\", 931, 0x3333, Some("\\\\server\\Backup")),
        ];
        let r = rows(list.clone(), true, true);
        let names: Vec<&str> = r.iter().map(|x| x.name.as_str()).collect();
        // serial-matched S/T, server-matched U/V (no serial), W alone, F hidden
        assert_eq!(names, ["C:\\", "D:\\", "DrivePool", "DrivePool", "W:\\"]);
        assert_eq!(r[2].letters(), "S: T:");
        assert_eq!(r[3].letters(), "U: V:");

        let flat = rows(list, false, false);
        assert_eq!(flat.len(), 8);
        assert!(flat.iter().all(|x| !x.is_pool()));
        assert_eq!(server_of("\\\\nas\\share"), Some("nas".into()));
    }
}
