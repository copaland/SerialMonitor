//! With the self-contained GNU toolchain there is no `libshlwapi.a` (egui's link-opening
//! code asks for it). The Windows import library shipped by the `windows_x86_64_gnu`
//! crate already contains those imports, so provide a copy of it under that name.

use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let target = std::env::var("TARGET").unwrap_or_default();
    if !(target.contains("windows") && target.contains("gnu")) {
        return;
    }
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let dest = out.join("libshlwapi.a");
    if !dest.exists() {
        if let Some(src) = find_import_lib() {
            let _ = std::fs::copy(&src, &dest);
        } else {
            println!("cargo:warning=could not find libwindows.0.52.0.a to stand in for shlwapi");
        }
    }
    println!("cargo:rustc-link-search=native={}", out.display());
}

fn find_import_lib() -> Option<PathBuf> {
    let mut homes = Vec::new();
    if let Ok(h) = std::env::var("CARGO_HOME") {
        homes.push(PathBuf::from(h));
    }
    if let Ok(h) = std::env::var("USERPROFILE") {
        homes.push(PathBuf::from(h).join(".cargo"));
    }
    for home in homes {
        let src = home.join("registry").join("src");
        let Ok(regs) = std::fs::read_dir(&src) else { continue };
        for reg in regs.flatten() {
            for ver in ["windows_x86_64_gnu-0.52.6", "windows_x86_64_gnu-0.53.0", "windows_x86_64_gnu-0.48.5"] {
                for name in ["libwindows.0.52.0.a", "libwindows.0.53.0.a", "libwindows.0.48.5.a"] {
                    let p = reg.path().join(ver).join("lib").join(name);
                    if p.exists() {
                        return Some(p);
                    }
                }
            }
        }
    }
    None
}
