// Builds the installer: embeds FlashSize.exe (the payload), the app version,
// the icon, and a manifest that makes Windows ask for administrator rights.

include!("../build-support/res.rs");

use std::path::PathBuf;

const MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="requireAdministrator" uiAccess="false"/>
      </requestedPrivileges>
    </security>
  </trustInfo>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
    </windowsSettings>
  </application>
</assembly>
"#;

fn app_version() -> String {
    let toml = std::fs::read_to_string("../Cargo.toml").unwrap_or_default();
    for line in toml.lines() {
        let l = line.trim();
        if let Some(rest) = l.strip_prefix("version") {
            let v = rest.trim().trim_start_matches('=').trim().trim_matches('"');
            if !v.is_empty() {
                return v.to_string();
            }
        }
    }
    "0.0.0".into()
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../build-support/res.rs");
    println!("cargo:rerun-if-changed=../assets/icon.ico");
    println!("cargo:rerun-if-changed=../Cargo.toml");
    println!("cargo:rerun-if-env-changed=FLASHSIZE_EXE");

    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();

    // The app the installer puts on the PC.
    let exe = std::env::var("FLASHSIZE_EXE")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("../target/x86_64-pc-windows-msvc/release/FlashSize.exe"));
    println!("cargo:rerun-if-changed={}", exe.display());
    let payload = match std::fs::read(&exe) {
        Ok(b) => b,
        Err(_) if os == "windows" => panic!(
            "FlashSize.exe not found at {}. Build the app first (run build.bat).",
            exe.display()
        ),
        Err(_) => Vec::new(),
    };
    std::fs::write(out.join("payload.bin"), payload).expect("could not write payload");

    let version = app_version();
    println!("cargo:rustc-env=APP_VERSION={version}");

    if os == "windows" && target_env == "msvc" {
        let ico = std::fs::read("../assets/icon.ico").expect("assets/icon.ico is missing");
        let data = res::build(
            &ico,
            &res::Info {
                version: &version,
                description: "Flash Size Setup",
                internal_name: "FlashSizeSetup",
                original_filename: "FlashSizeSetup.exe",
                manifest: Some(MANIFEST),
            },
        );
        let res_path = out.join("setup.res");
        std::fs::write(&res_path, data).expect("could not write setup.res");
        println!("cargo:rustc-link-arg-bins={}", res_path.display());
    }
}
