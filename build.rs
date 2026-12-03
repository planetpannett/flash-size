// Embeds the app icon and version details into FlashSize.exe on Windows,
// without needing rc.exe (see build-support/res.rs).

include!("build-support/res.rs");

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=build-support/res.rs");
    println!("cargo:rerun-if-changed=assets/icon.ico");

    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if os != "windows" || target_env != "msvc" {
        return;
    }
    let ico = std::fs::read("assets/icon.ico").expect("assets/icon.ico is missing");
    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".into());
    let data = res::build(
        &ico,
        &res::Info {
            version: &version,
            description: "Flash Size",
            internal_name: "FlashSize",
            original_filename: "FlashSize.exe",
            manifest: None,
        },
    );
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("flashsize.res");
    std::fs::write(&out, data).expect("could not write flashsize.res");
    println!("cargo:rustc-link-arg-bins={}", out.display());
}
