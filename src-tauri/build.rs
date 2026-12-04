fn main() {
    let windows_msvc = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
    if !windows_msvc {
        tauri_build::build();
        return;
    }

    windows_libmpv();

    // tauri-build embeds its Common-Controls v6 manifest only into
    // `[[bin]]` targets; test executables linked without it load the
    // system's v5 comctl32 and die at startup with
    // STATUS_ENTRYPOINT_NOT_FOUND (TaskDialogIndirect). Embed the same
    // manifest into every linked target instead.
    let manifest = std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap())
        .join("windows-app-manifest.xml");
    println!("cargo:rerun-if-changed={}", manifest.display());
    println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg=/MANIFESTINPUT:{}", manifest.display());
    tauri_build::try_build(
        tauri_build::Attributes::new()
            .windows_attributes(tauri_build::WindowsAttributes::new_without_app_manifest()),
    )
    .expect("tauri-build");
}

/// Make libmpv linkable and loadable on Windows.
///
/// `libmpv2-sys` asks for `mpv` without a search path, which on Linux
/// pkg-config/ld resolve from the system. Windows has no system libmpv,
/// so we take one from `TUXTUNES_MPV_DIR` (default `src-tauri/mpv`, as
/// filled by `scripts/fetch-libmpv.ps1`) holding the shinchiro
/// `mpv-dev` layout: `libmpv-2.dll` plus `libmpv.dll.a` or `mpv.lib`.
///
/// MSVC's linker reads the MinGW import archive as-is, so it is
/// served under the name the linker looks for. The DLL goes beside it
/// in OUT_DIR — cargo puts in-target link-search directories on PATH
/// for `cargo run` / `cargo test` / `tauri dev` — and next to the
/// profile's executables so they also start when launched directly.
/// The bundle ships it via `tauri.windows.conf.json`.
fn windows_libmpv() {
    use std::path::PathBuf;

    println!("cargo:rerun-if-env-changed=TUXTUNES_MPV_DIR");
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let dir = std::env::var_os("TUXTUNES_MPV_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| manifest.join("mpv"));
    println!("cargo:rerun-if-changed={}", dir.display());

    let dll = dir.join("libmpv-2.dll");
    if !dll.is_file() {
        println!(
            "cargo:warning=libmpv not found at {}; run scripts/fetch-libmpv.ps1 or set TUXTUNES_MPV_DIR",
            dir.display()
        );
        return;
    }

    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let import = ["mpv.lib", "libmpv.dll.a"]
        .iter()
        .map(|n| dir.join(n))
        .find(|p| p.is_file());
    match import {
        Some(lib) => {
            std::fs::copy(&lib, out.join("mpv.lib")).expect("copy libmpv import library");
            std::fs::copy(&dll, out.join("libmpv-2.dll")).expect("copy libmpv DLL");
            println!("cargo:rustc-link-search=native={}", out.display());
        }
        None => println!(
            "cargo:warning=no mpv.lib or libmpv.dll.a beside {}",
            dll.display()
        ),
    }

    // OUT_DIR sits under target/<profile>/build/ (as <pkg>-<hash>/out,
    // or <pkg>/<hash>/out in newer cargo layouts): the parent of that
    // `build` directory holds the executables.
    let profile = out
        .ancestors()
        .find(|p| p.file_name().is_some_and(|n| n == "build"))
        .and_then(|b| b.parent());
    if let Some(profile) = profile {
        let _ = std::fs::copy(&dll, profile.join("libmpv-2.dll"));
    }
}
