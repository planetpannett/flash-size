# Flash Size 0.4.0

<p align="center"><img src="assets/icon.png" alt="Flash Size logo" width="128"></p>

A fast disk space analyser for Windows, written in Rust.


![Flash Size](docs/screenshots/scan.png)

## Build

Double-click **build.bat**. The first run installs anything missing (Visual Studio C++ Build Tools and Rust). Later builds take a few minutes, because the release build is fully optimised.

When it finishes, `dist\` contains:

- `FlashSize-Setup-0.4.0.exe`: the installer
- `FlashSize.exe`: a portable copy that runs without installing

To release a new version, change `version` in `Cargo.toml` and run build.bat again.

## Installer

- A step-by-step wizard: Welcome, Location, Options, Install, Finish.
- **Upgrades:** if Flash Size is already installed, either the old 0.1.x .msi version or an earlier copy of this installer, setup says so on the first page. It then closes the running app, removes the old version and installs the new one. Settings are kept.
- **Options:** Start menu shortcut, desktop shortcut, right-click menu entries, and always start as administrator.
- **Uninstalling:** use Settings › Apps › Flash Size › Uninstall. Settings in `%APPDATA%\FlashSize` are kept.

## Using it

- **Ribbon tabs:**
  - **Home:** scan, mode, unit, expand/collapse, export, cleanup and options.
  - **Scan:** stop, refresh, rescan, find and run as admin.
  - **Tools:** cleanup suggestions, empty the Recycle Bin, map a network drive.
  - **View:** mode, unit, decimals, sorting, and show/hide options.
  - **Help:** keyboard shortcuts and About.
  - **Details:** actions for the selected item.
- **File menu:** new scan, export to CSV, cleanup suggestions and Options.
- **Left side:** the folder tree with sizes and the drive list. Click a folder to show it on the right.
- **Right side:**
  - **Chart:** a treemap.
  - **Details:** the folder's contents.
  - **Extensions:** space used by each file type.
  - **Age of files:** space used by files of each age.
  - **Top files:** the biggest files.
- **Fast NTFS mode:** when running as administrator, whole-drive scans read the drive's file table directly, like WizTree. Anything else, or if fast mode can't be used, falls back to a normal parallel scan. In a normal scan, results appear while it's still running.
- **Right-click menu in File Explorer** (switch entries on or off in Options):
  - **Folders:** Flash Size › Scan, Unlock…, Force delete…
  - **Files:** Flash Size › Unlock…, Force delete…
  - **Drives and the empty space inside a folder:** Scan with Flash Size
- **Keeps itself up to date:** after a scan, Flash Size watches the folder and updates sizes as files are added, changed or deleted, with no rescan. The status bar shows **Freed since opened**: how much smaller the scanned folder is than at its first full scan after Flash Size was opened.
- **Saved scans:** finished scans are saved (the last 5 of each folder by default). Scan › **Compare with earlier** adds a Change column showing what grew or shrank, and which items are new. Scanning a folder you've scanned before shows the saved scan straight away and refreshes it in the background.
- **Duplicate files** (Tools, Cleanup or right-click a folder): finds files with the same contents. Files are compared by size first, then by their start and end, and only then read in full. Tick copies, or use "Select all but the newest", then send them to the Recycle Bin.
- **Empty folders** (Tools or Cleanup): lists folders with no files in them.
- **Select several items** in Details with Ctrl+click or Shift+click (Ctrl+A for all), then delete them or move them to another folder or drive together.
- **Storage pools:** "Scan all" next to a pool in the drive list scans every drive letter of the pool as one tree.
- **Path bar** above the views: click a folder to go back to it, or a folder above the scan to scan that instead.
- **Owner column** (View › Owner column) and **hard links** counted once (Options › Scanning; fast NTFS mode always does this).
- **Export** to CSV, Excel (.xlsx) or an HTML report.
- **Check for updates** (Help › Check for updates): asks GitHub for the latest release and can download and run the new installer. It also checks quietly at startup (Options › Startup) and shows a link in the status bar when there's a newer version.
- **Unlock:** shows which apps have a file open, and lets you close the app or end its process. For "Access denied" items it can take ownership (needs admin). It can also delete items, or delete them the next time Windows starts. Force unlock, which works without closing the app, is an Advanced option with a warning, switched on in Options › Right-click menu.

| Key | Action |
| --- | --- |
| Enter | Open the selected folder or file |
| Backspace | Up one level |
| Alt+Left / Alt+Right | Back / Forward |
| Delete / Shift+Delete | Recycle Bin / delete permanently (asks first) |
| Ctrl+A | Select everything in the list |
| Ctrl+click / Shift+click | Add to the selection / select a range |
| Ctrl+U | Unlock the selected item |
| Alt+Enter | Windows Properties |
| Ctrl+Shift+C | Copy path |
| F5 | Rescan the current folder |
| Ctrl+F | Find / filter |
| Ctrl+N | New scan |
| Ctrl+S | Export to CSV |
| Ctrl+, | Options |
