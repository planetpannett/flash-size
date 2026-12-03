//! Name / type / size / date filters.

use crate::scan::Node;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    All,
    Video,
    Images,
    Audio,
    Archives,
    DiskImages,
    Programs,
    Documents,
    Custom,
}

const VIDEO: &[&str] = &[
    "mp4", "mkv", "avi", "mov", "wmv", "flv", "webm", "m4v", "mpg", "mpeg", "ts", "m2ts",
];
const IMAGES: &[&str] = &[
    "jpg", "jpeg", "png", "gif", "bmp", "webp", "tif", "tiff", "heic", "raw", "cr2", "nef",
    "psd", "svg", "ico",
];
const AUDIO: &[&str] = &["mp3", "flac", "wav", "aac", "ogg", "m4a", "wma", "opus"];
const ARCHIVES: &[&str] = &["zip", "rar", "7z", "tar", "gz", "bz2", "xz", "zst", "cab"];
const DISK_IMAGES: &[&str] = &["iso", "img", "vhd", "vhdx", "vmdk", "wim", "esd"];
const PROGRAMS: &[&str] = &[
    "exe", "msi", "dll", "sys", "bat", "cmd", "ps1", "appx", "msix", "apk",
];
const DOCUMENTS: &[&str] = &[
    "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "txt", "rtf", "odt", "csv", "md",
];

impl Kind {
    pub const ALL: [Kind; 9] = [
        Kind::All,
        Kind::Video,
        Kind::Images,
        Kind::Audio,
        Kind::Archives,
        Kind::DiskImages,
        Kind::Programs,
        Kind::Documents,
        Kind::Custom,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Kind::All => "All types",
            Kind::Video => "Video",
            Kind::Images => "Images",
            Kind::Audio => "Audio",
            Kind::Archives => "Archives",
            Kind::DiskImages => "Disk images",
            Kind::Programs => "Programs",
            Kind::Documents => "Documents",
            Kind::Custom => "Custom extension…",
        }
    }

    fn exts(self) -> &'static [&'static str] {
        match self {
            Kind::Video => VIDEO,
            Kind::Images => IMAGES,
            Kind::Audio => AUDIO,
            Kind::Archives => ARCHIVES,
            Kind::DiskImages => DISK_IMAGES,
            Kind::Programs => PROGRAMS,
            Kind::Documents => DOCUMENTS,
            Kind::All | Kind::Custom => &[],
        }
    }
}

/// Category name for an extension, e.g. "mkv" -> "Video".
pub fn category_of(ext: &str) -> &'static str {
    for k in [
        Kind::Video,
        Kind::Images,
        Kind::Audio,
        Kind::Archives,
        Kind::DiskImages,
        Kind::Programs,
        Kind::Documents,
    ] {
        if k.exts().contains(&ext) {
            return k.label();
        }
    }
    "Other"
}

/// Lower-case extension without the dot ("" if none).
pub fn ext_of(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((stem, e)) if !stem.is_empty() && !e.is_empty() => e.to_ascii_lowercase(),
        _ => String::new(),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Age {
    Any,
    Last7,
    Older30,
    Older365,
}

impl Age {
    pub const ALL: [Age; 4] = [Age::Any, Age::Last7, Age::Older30, Age::Older365];

    pub fn label(self) -> &'static str {
        match self {
            Age::Any => "Any time",
            Age::Last7 => "Last 7 days",
            Age::Older30 => "Older than 30 days",
            Age::Older365 => "Older than 1 year",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Show {
    Both,
    Folders,
    Files,
}

#[derive(Clone, PartialEq)]
pub struct Filters {
    pub name: String,
    pub kind: Kind,
    pub custom: String,
    pub min: String,
    pub max: String,
    pub age: Age,
    pub show: Show,
    pub subfolders: bool,
}

impl Default for Filters {
    fn default() -> Self {
        Self {
            name: String::new(),
            kind: Kind::All,
            custom: String::new(),
            min: String::new(),
            max: String::new(),
            age: Age::Any,
            show: Show::Both,
            subfolders: true,
        }
    }
}

enum Pat {
    Sub(String),
    Glob(Vec<char>),
}

pub struct Compiled {
    patterns: Vec<Pat>,
    exts: Option<Vec<String>>,
    min: Option<u64>,
    max: Option<u64>,
    newer: Option<i64>,
    older: Option<i64>,
    show: Show,
}

impl Filters {
    /// True when any filter that turns the list into search results is set.
    pub fn is_search(&self) -> bool {
        let kind_set = match self.kind {
            Kind::All => false,
            Kind::Custom => !self.custom.trim().is_empty(),
            _ => true,
        };
        !self.name.trim().is_empty()
            || kind_set
            || parse_size(&self.min).is_some()
            || parse_size(&self.max).is_some()
            || self.age != Age::Any
    }

    pub fn compile(&self, now: i64) -> Compiled {
        let patterns = self
            .name
            .split(',')
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty())
            .map(|s| {
                if s.contains('*') || s.contains('?') {
                    Pat::Glob(s.chars().collect())
                } else {
                    Pat::Sub(s)
                }
            })
            .collect();

        let exts = match self.kind {
            Kind::All => None,
            Kind::Custom => {
                let v: Vec<String> = self
                    .custom
                    .split(|c: char| c == ',' || c == ' ' || c == ';')
                    .map(|s| {
                        s.trim()
                            .trim_start_matches('*')
                            .trim_start_matches('.')
                            .to_ascii_lowercase()
                    })
                    .filter(|s| !s.is_empty())
                    .collect();
                if v.is_empty() {
                    None
                } else {
                    Some(v)
                }
            }
            k => Some(k.exts().iter().map(|s| s.to_string()).collect()),
        };

        let day = 86_400;
        let (newer, older) = match self.age {
            Age::Any => (None, None),
            Age::Last7 => (Some(now - 7 * day), None),
            Age::Older30 => (None, Some(now - 30 * day)),
            Age::Older365 => (None, Some(now - 365 * day)),
        };

        Compiled {
            patterns,
            exts,
            min: parse_size(&self.min),
            max: parse_size(&self.max),
            newer,
            older,
            show: self.show,
        }
    }
}

impl Compiled {
    pub fn matches(&self, n: &Node) -> bool {
        match self.show {
            Show::Folders if !n.is_dir => return false,
            Show::Files if n.is_dir => return false,
            _ => {}
        }
        if let Some(exts) = &self.exts {
            if n.is_dir {
                return false;
            }
            let e = ext_of(&n.name);
            if !exts.iter().any(|x| *x == e) {
                return false;
            }
        }
        if let Some(m) = self.min {
            if n.size < m {
                return false;
            }
        }
        if let Some(m) = self.max {
            if n.size > m {
                return false;
            }
        }
        if let Some(t) = self.newer {
            if n.modified < t {
                return false;
            }
        }
        if let Some(t) = self.older {
            if n.modified > t {
                return false;
            }
        }
        if !self.patterns.is_empty() {
            let name = n.name.to_lowercase();
            let mut chars: Option<Vec<char>> = None;
            let hit = self.patterns.iter().any(|p| match p {
                Pat::Sub(s) => name.contains(s.as_str()),
                Pat::Glob(g) => {
                    let c = chars.get_or_insert_with(|| name.chars().collect());
                    glob_match(g, c)
                }
            });
            if !hit {
                return false;
            }
        }
        true
    }
}

/// Wildcard match: `*` any run of characters, `?` one character.
pub fn glob_match(p: &[char], s: &[char]) -> bool {
    let (mut pi, mut si) = (0usize, 0usize);
    let mut star: Option<usize> = None;
    let mut mark = 0usize;
    while si < s.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == s[si]) {
            pi += 1;
            si += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            pi += 1;
            mark = si;
        } else if let Some(sp) = star {
            pi = sp + 1;
            mark += 1;
            si = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// "100 MB", "1.5gb", "500k", "2t". A bare number means MB.
pub fn parse_size(s: &str) -> Option<u64> {
    let s = s.trim().to_ascii_lowercase();
    if s.is_empty() {
        return None;
    }
    let split = s
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(s.len());
    let (num, unit) = s.split_at(split);
    let v: f64 = num.trim().parse().ok()?;
    let mult: f64 = match unit.trim() {
        "" | "m" | "mb" => 1024.0 * 1024.0,
        "b" => 1.0,
        "k" | "kb" => 1024.0,
        "g" | "gb" => 1024f64.powi(3),
        "t" | "tb" => 1024f64.powi(4),
        _ => return None,
    };
    Some((v * mult) as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globbing() {
        let g = |p: &str, s: &str| {
            glob_match(
                &p.chars().collect::<Vec<_>>(),
                &s.chars().collect::<Vec<_>>(),
            )
        };
        assert!(g("*.log", "error.log"));
        assert!(!g("*.log", "error.log.txt"));
        assert!(g("back?p*", "backup-2025.zip"));
        assert!(g("*", ""));
    }

    #[test]
    fn sizes() {
        assert_eq!(parse_size("1 kb"), Some(1024));
        assert_eq!(parse_size("100"), Some(100 * 1024 * 1024));
        assert_eq!(parse_size("1.5GB"), Some((1.5 * 1024f64.powi(3)) as u64));
        assert_eq!(parse_size("abc"), None);
        assert_eq!(parse_size(""), None);
    }

    #[test]
    fn extensions() {
        assert_eq!(ext_of("Movie.MKV"), "mkv");
        assert_eq!(ext_of(".gitconfig"), "");
        assert_eq!(ext_of("README"), "");
        assert_eq!(category_of("iso"), "Disk images");
    }
}
