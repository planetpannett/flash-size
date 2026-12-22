//! User settings, saved to %APPDATA%\FlashSize\settings.ini as simple
//! `key=value` lines (lists are separated with `|`).

use std::path::PathBuf;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ThemeMode {
    Auto,
    Light,
    Dark,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SizeMode {
    Size,
    Allocated,
    Files,
    Percent,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Unit {
    Auto,
    TB,
    GB,
    MB,
    KB,
    B,
}

impl Unit {
    pub fn label(self) -> &'static str {
        match self {
            Unit::Auto => "Auto",
            Unit::TB => "TB",
            Unit::GB => "GB",
            Unit::MB => "MB",
            Unit::KB => "KB",
            Unit::B => "B",
        }
    }
    pub fn bytes(self) -> u64 {
        match self {
            Unit::TB => 1 << 40,
            Unit::GB => 1 << 30,
            Unit::MB => 1 << 20,
            Unit::KB => 1 << 10,
            Unit::B | Unit::Auto => 1,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StartAction {
    Nothing,
    LastPaths,
    Fixed,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Settings {
    // Appearance
    pub theme: ThemeMode,
    pub accent: [u8; 3],
    pub compact: bool,
    // Visual effects
    pub bold_threshold: f32,
    pub tree_bars: bool,
    pub system_blue: bool,
    pub compressed_blue: bool,
    pub long_paths_red: bool,
    pub tooltips: bool,
    pub animations: bool,
    // Right-click menu
    pub ctx_folders: bool,
    pub ctx_drives: bool,
    pub ctx_background: bool,
    pub ctx_unlock: bool,
    pub ctx_force: bool,
    pub force_handles: bool,
    // Startup
    pub always_admin: bool,
    pub start_action: StartAction,
    pub start_paths: Vec<String>,
    pub last_paths: Vec<String>,
    // Scanning
    pub fast_ntfs: bool,
    pub live_results: bool,
    pub group_pools: bool,
    pub hide_no_media: bool,
    pub excludes: Vec<String>,
    // View
    pub size_mode: SizeMode,
    pub unit: Unit,
    pub decimals: u8,
    pub sort_by_name: bool,
    pub show_drives: bool,
    pub show_status: bool,
    pub hide_empty: bool,
    pub hide_smaller: bool,
    pub hide_smaller_value: f64,
    pub hide_smaller_unit: Unit,
    pub top_files: usize,
    // Keeping results current
    pub watch_changes: bool,
    pub save_scans: bool,
    pub keep_scans: usize,
    pub instant_reopen: bool,
    pub hardlinks_once: bool,
    pub show_owner: bool,
    pub check_updates: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: ThemeMode::Auto,
            accent: [0x4d, 0xa3, 0xff],
            compact: true,
            bold_threshold: 15.0,
            tree_bars: true,
            system_blue: true,
            compressed_blue: true,
            long_paths_red: false,
            tooltips: true,
            animations: true,
            ctx_folders: true,
            ctx_drives: true,
            ctx_background: true,
            ctx_unlock: true,
            ctx_force: true,
            force_handles: false,
            always_admin: false,
            start_action: StartAction::Nothing,
            start_paths: Vec::new(),
            last_paths: Vec::new(),
            fast_ntfs: true,
            live_results: true,
            group_pools: true,
            hide_no_media: true,
            excludes: Vec::new(),
            size_mode: SizeMode::Allocated,
            unit: Unit::Auto,
            decimals: 1,
            sort_by_name: false,
            show_drives: true,
            show_status: true,
            hide_empty: false,
            hide_smaller: false,
            hide_smaller_value: 50.0,
            hide_smaller_unit: Unit::MB,
            top_files: 500,
            watch_changes: true,
            save_scans: true,
            keep_scans: 5,
            instant_reopen: true,
            hardlinks_once: false,
            show_owner: false,
            check_updates: true,
        }
    }
}

fn b(v: bool) -> &'static str {
    if v {
        "1"
    } else {
        "0"
    }
}

fn pb(s: &str) -> Option<bool> {
    match s.trim() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

fn unit_from(s: &str) -> Option<Unit> {
    Some(match s.trim() {
        "Auto" => Unit::Auto,
        "TB" => Unit::TB,
        "GB" => Unit::GB,
        "MB" => Unit::MB,
        "KB" => Unit::KB,
        "B" => Unit::B,
        _ => return None,
    })
}

fn list(v: &[String]) -> String {
    v.iter()
        .map(|s| s.replace('|', ""))
        .collect::<Vec<_>>()
        .join("|")
}

fn unlist(s: &str) -> Vec<String> {
    s.split('|')
        .map(|x| x.trim().to_string())
        .filter(|x| !x.is_empty())
        .collect()
}

pub fn hex(c: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

pub fn parse_hex(s: &str) -> Option<[u8; 3]> {
    let s = s.trim().trim_start_matches('#');
    if s.len() != 6 {
        return None;
    }
    let p = |i: usize| u8::from_str_radix(&s[i..i + 2], 16).ok();
    Some([p(0)?, p(2)?, p(4)?])
}

impl Settings {
    pub fn to_ini(&self) -> String {
        let mut o = String::from("# Flash Size settings\n");
        let mut kv = |k: &str, v: String| {
            o.push_str(k);
            o.push('=');
            o.push_str(&v);
            o.push('\n');
        };
        kv(
            "theme",
            match self.theme {
                ThemeMode::Auto => "auto",
                ThemeMode::Light => "light",
                ThemeMode::Dark => "dark",
            }
            .into(),
        );
        kv("accent", hex(self.accent));
        kv("compact", b(self.compact).into());
        kv("bold_threshold", self.bold_threshold.to_string());
        kv("tree_bars", b(self.tree_bars).into());
        kv("system_blue", b(self.system_blue).into());
        kv("compressed_blue", b(self.compressed_blue).into());
        kv("long_paths_red", b(self.long_paths_red).into());
        kv("tooltips", b(self.tooltips).into());
        kv("animations", b(self.animations).into());
        kv("ctx_folders", b(self.ctx_folders).into());
        kv("ctx_drives", b(self.ctx_drives).into());
        kv("ctx_background", b(self.ctx_background).into());
        kv("ctx_unlock", b(self.ctx_unlock).into());
        kv("ctx_force", b(self.ctx_force).into());
        kv("force_handles", b(self.force_handles).into());
        kv("always_admin", b(self.always_admin).into());
        kv(
            "start_action",
            match self.start_action {
                StartAction::Nothing => "nothing",
                StartAction::LastPaths => "last",
                StartAction::Fixed => "fixed",
            }
            .into(),
        );
        kv("start_paths", list(&self.start_paths));
        kv("last_paths", list(&self.last_paths));
        kv("fast_ntfs", b(self.fast_ntfs).into());
        kv("live_results", b(self.live_results).into());
        kv("group_pools", b(self.group_pools).into());
        kv("hide_no_media", b(self.hide_no_media).into());
        kv("excludes", list(&self.excludes));
        kv(
            "size_mode",
            match self.size_mode {
                SizeMode::Size => "size",
                SizeMode::Allocated => "allocated",
                SizeMode::Files => "files",
                SizeMode::Percent => "percent",
            }
            .into(),
        );
        kv("unit", self.unit.label().into());
        kv("decimals", self.decimals.to_string());
        kv("sort_by_name", b(self.sort_by_name).into());
        kv("show_drives", b(self.show_drives).into());
        kv("show_status", b(self.show_status).into());
        kv("hide_empty", b(self.hide_empty).into());
        kv("hide_smaller", b(self.hide_smaller).into());
        kv("hide_smaller_value", self.hide_smaller_value.to_string());
        kv("hide_smaller_unit", self.hide_smaller_unit.label().into());
        kv("top_files", self.top_files.to_string());
        kv("watch_changes", b(self.watch_changes).into());
        kv("save_scans", b(self.save_scans).into());
        kv("keep_scans", self.keep_scans.to_string());
        kv("instant_reopen", b(self.instant_reopen).into());
        kv("hardlinks_once", b(self.hardlinks_once).into());
        kv("show_owner", b(self.show_owner).into());
        kv("check_updates", b(self.check_updates).into());
        o
    }

    /// Parse settings. Unknown keys and bad values are ignored, so an old
    /// or hand-edited file never stops the app from starting.
    pub fn from_ini(text: &str) -> Settings {
        let mut s = Settings::default();
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else { continue };
            let (k, v) = (k.trim(), v.trim());
            match k {
                "theme" => {
                    s.theme = match v {
                        "light" => ThemeMode::Light,
                        "dark" => ThemeMode::Dark,
                        _ => ThemeMode::Auto,
                    }
                }
                "accent" => {
                    if let Some(c) = parse_hex(v) {
                        s.accent = c
                    }
                }
                "compact" => s.compact = pb(v).unwrap_or(s.compact),
                "bold_threshold" => s.bold_threshold = v.parse().unwrap_or(s.bold_threshold),
                "tree_bars" => s.tree_bars = pb(v).unwrap_or(s.tree_bars),
                "system_blue" => s.system_blue = pb(v).unwrap_or(s.system_blue),
                "compressed_blue" => s.compressed_blue = pb(v).unwrap_or(s.compressed_blue),
                "long_paths_red" => s.long_paths_red = pb(v).unwrap_or(s.long_paths_red),
                "tooltips" => s.tooltips = pb(v).unwrap_or(s.tooltips),
                "animations" => s.animations = pb(v).unwrap_or(s.animations),
                "ctx_folders" => s.ctx_folders = pb(v).unwrap_or(s.ctx_folders),
                "ctx_drives" => s.ctx_drives = pb(v).unwrap_or(s.ctx_drives),
                "ctx_background" => s.ctx_background = pb(v).unwrap_or(s.ctx_background),
                "ctx_unlock" => s.ctx_unlock = pb(v).unwrap_or(s.ctx_unlock),
                "ctx_force" => s.ctx_force = pb(v).unwrap_or(s.ctx_force),
                "force_handles" => s.force_handles = pb(v).unwrap_or(s.force_handles),
                "always_admin" => s.always_admin = pb(v).unwrap_or(s.always_admin),
                "start_action" => {
                    s.start_action = match v {
                        "last" => StartAction::LastPaths,
                        "fixed" => StartAction::Fixed,
                        _ => StartAction::Nothing,
                    }
                }
                "start_paths" => s.start_paths = unlist(v),
                "last_paths" => s.last_paths = unlist(v),
                "fast_ntfs" => s.fast_ntfs = pb(v).unwrap_or(s.fast_ntfs),
                "live_results" => s.live_results = pb(v).unwrap_or(s.live_results),
                "group_pools" => s.group_pools = pb(v).unwrap_or(s.group_pools),
                "hide_no_media" => s.hide_no_media = pb(v).unwrap_or(s.hide_no_media),
                "excludes" => s.excludes = unlist(v),
                "size_mode" => {
                    s.size_mode = match v {
                        "size" => SizeMode::Size,
                        "files" => SizeMode::Files,
                        "percent" => SizeMode::Percent,
                        _ => SizeMode::Allocated,
                    }
                }
                "unit" => s.unit = unit_from(v).unwrap_or(s.unit),
                "decimals" => s.decimals = v.parse::<u8>().map(|d| d.min(3)).unwrap_or(s.decimals),
                "sort_by_name" => s.sort_by_name = pb(v).unwrap_or(s.sort_by_name),
                "show_drives" => s.show_drives = pb(v).unwrap_or(s.show_drives),
                "show_status" => s.show_status = pb(v).unwrap_or(s.show_status),
                "hide_empty" => s.hide_empty = pb(v).unwrap_or(s.hide_empty),
                "hide_smaller" => s.hide_smaller = pb(v).unwrap_or(s.hide_smaller),
                "hide_smaller_value" => {
                    s.hide_smaller_value = v.parse().unwrap_or(s.hide_smaller_value)
                }
                "hide_smaller_unit" => {
                    s.hide_smaller_unit = unit_from(v).unwrap_or(s.hide_smaller_unit)
                }
                "watch_changes" => s.watch_changes = pb(v).unwrap_or(s.watch_changes),
                "save_scans" => s.save_scans = pb(v).unwrap_or(s.save_scans),
                "keep_scans" => s.keep_scans = v.trim().parse().unwrap_or(s.keep_scans).clamp(1, 50),
                "instant_reopen" => s.instant_reopen = pb(v).unwrap_or(s.instant_reopen),
                "hardlinks_once" => s.hardlinks_once = pb(v).unwrap_or(s.hardlinks_once),
                "show_owner" => s.show_owner = pb(v).unwrap_or(s.show_owner),
                "check_updates" => s.check_updates = pb(v).unwrap_or(s.check_updates),
                "top_files" => {
                    s.top_files = v
                        .parse::<usize>()
                        .map(|n| n.clamp(10, 10_000))
                        .unwrap_or(s.top_files)
                }
                _ => {}
            }
        }
        s
    }

    pub fn file_path() -> PathBuf {
        let base = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
            .unwrap_or_else(std::env::temp_dir);
        base.join("FlashSize").join("settings.ini")
    }

    /// Load from disk. Returns defaults and `false` if there's no file yet.
    pub fn load() -> (Settings, bool) {
        match std::fs::read_to_string(Self::file_path()) {
            Ok(t) => (Settings::from_ini(&t), true),
            Err(_) => (Settings::default(), false),
        }
    }

    pub fn save(&self) -> std::io::Result<()> {
        let p = Self::file_path();
        if let Some(dir) = p.parent() {
            std::fs::create_dir_all(dir)?;
        }
        // A new file, then swapped in, so a crash or full disk can't leave half a settings file.
        let tmp = p.with_extension("tmp");
        std::fs::write(&tmp, self.to_ini())?;
        std::fs::rename(&tmp, p)
    }

    /// Smallest size shown when "hide items smaller than" is on.
    pub fn hide_below(&self) -> u64 {
        if self.hide_smaller {
            (self.hide_smaller_value.max(0.0) * self.hide_smaller_unit.bytes() as f64) as u64
        } else {
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let mut s = Settings::default();
        s.theme = ThemeMode::Light;
        s.accent = [1, 2, 255];
        s.excludes = vec!["node_modules".into(), ".venv".into()];
        s.start_paths = vec!["C:\\".into(), "D:\\Media".into()];
        s.size_mode = SizeMode::Percent;
        s.unit = Unit::GB;
        s.force_handles = true;
        s.hide_smaller_value = 12.5;
        let back = Settings::from_ini(&s.to_ini());
        assert_eq!(s, back);
    }

    #[test]
    fn junk_is_ignored() {
        let s = Settings::from_ini("theme=purple\naccent=zzz\nnot a line\ncompact=0\ndecimals=9");
        assert_eq!(s.theme, ThemeMode::Auto);
        assert_eq!(s.accent, Settings::default().accent);
        assert!(!s.compact);
        assert_eq!(s.decimals, 3);
    }
}
