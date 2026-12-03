//! Adds Flash Size to, or removes it from, the File Explorer right-click
//! menu. Entries are written for the current Windows user (HKCU), so this
//! never needs administrator rights.
//!
//! - Folders: "Flash Size" submenu (Scan, Unlock…, Force delete…)
//! - Files: "Flash Size" submenu (Unlock…, Force delete…)
//! - Drives and the empty space inside a folder: "Scan with Flash Size"

use crate::settings::Settings;

/// Every key this app may create, relative to HKCU\Software\Classes.
pub const KEYS: [&str; 4] = [
    "Directory\\shell\\FlashSize",
    "Directory\\Background\\shell\\FlashSize",
    "Drive\\shell\\FlashSize",
    "*\\shell\\FlashSize",
];

#[cfg(windows)]
mod imp {
    use super::*;
    use std::ffi::c_void;
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    #[link(name = "shell32")]
    extern "system" {
        fn SHChangeNotify(event: i32, flags: u32, a: *const c_void, b: *const c_void);
    }

    const BASE: &str = "Software\\Classes";

    struct Item {
        key: &'static str,
        label: &'static str,
        command: String,
        shield: bool,
    }

    fn e(err: std::io::Error) -> String {
        err.to_string()
    }

    fn write_simple(
        hkcu: &RegKey,
        path: &str,
        label: &str,
        icon: &str,
        command: &str,
    ) -> Result<(), String> {
        let (k, _) = hkcu.create_subkey(format!("{BASE}\\{path}")).map_err(e)?;
        k.set_value("", &label).map_err(e)?;
        k.set_value("Icon", &icon).map_err(e)?;
        let (c, _) = k.create_subkey("command").map_err(e)?;
        c.set_value("", &command).map_err(e)?;
        Ok(())
    }

    fn write_cascade(hkcu: &RegKey, path: &str, icon: &str, items: &[Item]) -> Result<(), String> {
        let (k, _) = hkcu.create_subkey(format!("{BASE}\\{path}")).map_err(e)?;
        k.set_value("MUIVerb", &"Flash Size").map_err(e)?;
        k.set_value("Icon", &icon).map_err(e)?;
        k.set_value("SubCommands", &"").map_err(e)?;
        for it in items {
            let (sk, _) = k.create_subkey(format!("shell\\{}", it.key)).map_err(e)?;
            sk.set_value("MUIVerb", &it.label).map_err(e)?;
            sk.set_value("Icon", &icon).map_err(e)?;
            // Allows the command for many selected items at once.
            sk.set_value("MultiSelectModel", &"Player").map_err(e)?;
            if it.shield {
                sk.set_value("HasLUAShield", &"").map_err(e)?;
            }
            let (c, _) = sk.create_subkey("command").map_err(e)?;
            c.set_value("", &it.command).map_err(e)?;
        }
        Ok(())
    }

    pub fn remove_all() -> Result<(), String> {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        for k in KEYS {
            let path = format!("{BASE}\\{k}");
            if hkcu.open_subkey(&path).is_ok() {
                hkcu.delete_subkey_all(&path).map_err(e)?;
            }
        }
        notify();
        Ok(())
    }

    pub fn is_registered() -> bool {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        KEYS.iter()
            .any(|k| hkcu.open_subkey(format!("{BASE}\\{k}")).is_ok())
    }

    fn notify() {
        // SHCNE_ASSOCCHANGED, SHCNF_IDLIST
        unsafe { SHChangeNotify(0x0800_0000, 0, std::ptr::null(), std::ptr::null()) };
    }

    /// Write the right-click entries the settings ask for (and remove the rest).
    pub fn apply(s: &Settings) -> Result<(), String> {
        let exe = std::env::current_exe().map_err(e)?;
        let exe = exe.display().to_string();
        remove_all()?;
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let icon = format!("\"{exe}\",0");
        let cmd = |args: &str| format!("\"{exe}\" {args}");

        let mut folder: Vec<Item> = Vec::new();
        let mut file: Vec<Item> = Vec::new();
        if s.ctx_folders {
            folder.push(Item {
                key: "1scan",
                label: "Scan with Flash Size",
                command: cmd("\"%1\""),
                shield: false,
            });
        }
        if s.ctx_unlock {
            for list in [&mut folder, &mut file] {
                list.push(Item {
                    key: "2unlock",
                    label: "Unlock…",
                    command: cmd("--unlock \"%1\""),
                    shield: false,
                });
            }
        }
        if s.ctx_force {
            for list in [&mut folder, &mut file] {
                list.push(Item {
                    key: "3force",
                    label: "Force delete…",
                    command: cmd("--force-delete \"%1\""),
                    shield: true,
                });
            }
        }

        if folder.len() == 1 && s.ctx_folders {
            write_simple(&hkcu, KEYS[0], "Scan with Flash Size", &icon, &cmd("\"%1\""))?;
        } else if !folder.is_empty() {
            write_cascade(&hkcu, KEYS[0], &icon, &folder)?;
        }
        if s.ctx_background {
            write_simple(&hkcu, KEYS[1], "Scan with Flash Size", &icon, &cmd("\"%V\""))?;
        }
        if s.ctx_drives {
            write_simple(&hkcu, KEYS[2], "Scan with Flash Size", &icon, &cmd("\"%1\""))?;
        }
        if !file.is_empty() {
            write_cascade(&hkcu, KEYS[3], &icon, &file)?;
        }
        notify();
        Ok(())
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;
    pub fn remove_all() -> Result<(), String> {
        Ok(())
    }
    pub fn is_registered() -> bool {
        false
    }
    pub fn apply(_s: &Settings) -> Result<(), String> {
        Ok(())
    }
}

pub use imp::{apply, is_registered, remove_all};
