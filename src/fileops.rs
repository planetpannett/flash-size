//! Moving files and folders to another place, across drives if needed.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Move `src` into the folder `dest_dir`, keeping its name. Returns the new path.
pub fn move_into(src: &Path, dest_dir: &Path) -> Result<PathBuf, String> {
    let name = src.file_name().ok_or("Can't move a drive")?;
    let target = dest_dir.join(name);
    if target.exists() {
        return Err(format!("{} already exists", target.display()));
    }
    if dest_dir.starts_with(src) {
        return Err("Can't move a folder into itself".into());
    }
    match fs::rename(src, &target) {
        Ok(()) => Ok(target),
        Err(first) => {
            // Different drive (or rename not allowed): copy, then remove the original.
            if let Err(e) = copy_all(src, &target) {
                let _ = remove_all(&target);
                return Err(format!("{e} ({first})"));
            }
            remove_all(src).map_err(|e| format!("Copied, but couldn't remove the original: {e}"))?;
            Ok(target)
        }
    }
}

fn copy_all(src: &Path, dst: &Path) -> io::Result<()> {
    let md = fs::symlink_metadata(src)?;
    if md.is_dir() {
        fs::create_dir(dst)?;
        for e in fs::read_dir(src)? {
            let e = e?;
            copy_all(&e.path(), &dst.join(e.file_name()))?;
        }
        Ok(())
    } else {
        fs::copy(src, dst).map(|_| ())
    }
}

fn remove_all(p: &Path) -> io::Result<()> {
    match fs::symlink_metadata(p) {
        Ok(m) if m.is_dir() => fs::remove_dir_all(p),
        Ok(_) => fs::remove_file(p),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moves_files_and_folders() {
        let d = std::env::temp_dir().join(format!("fs-move-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("src/sub")).unwrap();
        fs::create_dir_all(d.join("dest")).unwrap();
        fs::write(d.join("src/sub/a.txt"), "a").unwrap();
        fs::write(d.join("f.txt"), "f").unwrap();
        let t = move_into(&d.join("src"), &d.join("dest")).unwrap();
        assert_eq!(fs::read_to_string(t.join("sub/a.txt")).unwrap(), "a");
        assert!(!d.join("src").exists());
        move_into(&d.join("f.txt"), &d.join("dest")).unwrap();
        fs::write(d.join("f.txt"), "again").unwrap();
        assert!(move_into(&d.join("f.txt"), &d.join("dest")).is_err());
        assert!(move_into(&d.join("dest"), &d.join("dest/src")).is_err());
        let _ = fs::remove_dir_all(&d);
    }
}
