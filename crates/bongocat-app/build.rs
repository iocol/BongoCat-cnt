#![allow(clippy::print_stdout)]

#[path = "src/product_icon_contract.rs"]
mod product_icon_contract;

use product_icon_contract::{validate_icns, validate_ico, validate_png};
use std::path::{Path, PathBuf};

const WINDOWS_RESOURCE_FILE: &str = "windows/bongocat-app.rc";

fn resolve_cnt_version(manifest_dir: &Path) -> String {
    if let Ok(value) = std::env::var("BONGOCAT_CNT_VERSION") {
        let trimmed = value.trim();
        if !trimmed.is_empty() {
            return trimmed.to_owned();
        }
    }
    let nsi_path = manifest_dir.join("../../crates/bongocat-packaging/installer/cnt-windows-x64.nsi");
    if let Ok(contents) = std::fs::read_to_string(&nsi_path) {
        for line in contents.lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("!define APP_VERSION \"")
                && let Some(version) = rest.strip_suffix('"')
                && !version.trim().is_empty()
            {
                return version.trim().to_owned();
            }
        }
    }
    std::env::var("CARGO_PKG_VERSION").expect("Cargo must provide CARGO_PKG_VERSION")
}

fn main() {
    println!("cargo::rerun-if-changed=src/product_icon_contract.rs");
    println!("cargo::rerun-if-env-changed=BONGOCAT_CNT_VERSION");
    println!("cargo::rerun-if-changed=../../crates/bongocat-packaging/installer/cnt-windows-x64.nsi");
    link_swift_runtime();

    let manifest_dir = PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("Cargo must provide CARGO_MANIFEST_DIR"),
    );
    let cnt_version = resolve_cnt_version(&manifest_dir);
    println!("cargo::rustc-env=BONGOCAT_CNT_VERSION={cnt_version}");
    let resources_dir = manifest_dir.join("../../resources/icons");
    validate_icon(
        &resources_dir.join("logo-macos.icns"),
        "macOS product icon",
        validate_icns,
    );
    validate_icon(
        &resources_dir.join("logo-windows.ico"),
        "Windows product icon",
        validate_ico,
    );
    validate_icon(
        &resources_dir.join("tray-macos.png"),
        "macOS status icon",
        validate_png,
    );
    validate_icon(
        &resources_dir.join("tray-windows.png"),
        "Windows status icon",
        validate_png,
    );

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo::rerun-if-changed={WINDOWS_RESOURCE_FILE}");
        let version_major = std::env::var("CARGO_PKG_VERSION_MAJOR")
            .expect("Cargo must provide CARGO_PKG_VERSION_MAJOR to the build script");
        let version_minor = std::env::var("CARGO_PKG_VERSION_MINOR")
            .expect("Cargo must provide CARGO_PKG_VERSION_MINOR to the build script");
        let version_patch = std::env::var("CARGO_PKG_VERSION_PATCH")
            .expect("Cargo must provide CARGO_PKG_VERSION_PATCH to the build script");
        let version_parameters = [
            format!("VERSION=\"{cnt_version}\""),
            format!("VERSION_MAJOR={version_major}"),
            format!("VERSION_MINOR={version_minor}"),
            format!("VERSION_PATCH={version_patch}"),
        ];
        let out_dir = PathBuf::from(
            std::env::var_os("OUT_DIR").expect("Cargo must provide OUT_DIR to the build script"),
        );
        let rc_source = std::fs::read_to_string(manifest_dir.join(WINDOWS_RESOURCE_FILE))
            .expect("Windows resource file must be readable");
        let ico_path = resources_dir
            .join("logo-windows.ico")
            .canonicalize()
            .expect("Windows product icon path must resolve")
            .to_string_lossy()
            .replace('\\', "/");
        let generated_rc = out_dir.join("bongocat-app-resolved.rc");
        std::fs::write(
            &generated_rc,
            rc_source.replace("../../resources/icons/logo-windows.ico", &ico_path),
        )
        .expect("resolved Windows resource file must be writable");
        embed_resource::compile(&generated_rc, version_parameters)
            .manifest_required()
            .unwrap_or_else(|error| panic!("Windows product resource compilation failed: {error}"));
    }
}

/// Puts the Swift runtime on the loader path of this package's binaries.
///
/// The macOS permission flow links a Swift static library, and every binary that links it needs
/// `@rpath/libswift_Concurrency.dylib` and friends at load time. `permission-flow`'s own build
/// script emits the same flag, but a library dependency's `rustc-link-arg` does not reach the
/// binary that finally links, so each package whose binaries link it has to add it — see
/// `tools/tests/test_swift_runtime_rpath.py`. Without it the process aborts before `main`:
///
///   dyld: Library not loaded: @rpath/libswift_Concurrency.dylib
///   Reason: no LC_RPATH's found
fn link_swift_runtime() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo::rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
    }
}

fn validate_icon(path: &Path, description: &str, validate: fn(&[u8]) -> Result<(), &'static str>) {
    println!("cargo::rerun-if-changed={}", path.display());
    let bytes = std::fs::read(path).unwrap_or_else(|error| {
        panic!(
            "could not read {description} at {}: {error}",
            path.display()
        )
    });
    validate(&bytes)
        .unwrap_or_else(|error| panic!("invalid {description} at {}: {error}", path.display()));
}
