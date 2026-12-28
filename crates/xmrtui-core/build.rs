//! Android C++ runtime for the RandomX code under `randomx-rs`.
//!
//! `randomx-rs` links `-lstdc++`, which on Android is Bionic's stub with
//! none of the `std::__ndk1` symbols RandomX needs. The NDK's static libc++
//! provides them; a native Termux build without it gets `libc++_shared`.
//! rustc links with `-nodefaultlibs`, so the compiler-rt builtins RandomX's
//! JIT calls (`__clear_cache`) are added here too.

use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("android") {
        return;
    }
    let target = std::env::var("TARGET").unwrap_or_default();
    let target_env = target.replace('-', "_");
    let target_cxx = format!("CXX_{target_env}");
    for var in [target_cxx.as_str(), "CXX"] {
        println!("cargo:rerun-if-env-changed={var}");
    }
    let cxx = std::env::var(&target_cxx)
        .or_else(|_| std::env::var("CXX"))
        .unwrap_or_else(|_| "clang++".to_string());

    // Only the archives named here are copied onto the search path: their
    // NDK directory also holds a static `libc.a`, which would win over the
    // dynamic Bionic `libc.so` the binary must load.
    let dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR")).join("android-cxx");
    std::fs::create_dir_all(&dir).expect("create android-cxx dir");
    println!("cargo:rustc-link-search=native={}", dir.display());
    let link_static = |from: &Path, name: &str| {
        std::fs::copy(from, dir.join(format!("lib{name}.a")))
            .unwrap_or_else(|e| panic!("copy {}: {e}", from.display()));
        println!("cargo:rustc-link-lib=static={name}");
    };

    let cxx_static = lib_path(&cxx, "-print-file-name=libc++_static.a");
    let cxx_abi = lib_path(&cxx, "-print-file-name=libc++abi.a");
    match (cxx_static, cxx_abi) {
        (Some(cxx_static), Some(cxx_abi)) => {
            link_static(&cxx_static, "c++_static");
            link_static(&cxx_abi, "c++abi");
        }
        _ => println!("cargo:rustc-link-lib=dylib=c++_shared"),
    }
    if let Some(builtins) = lib_path(&cxx, "-print-libgcc-file-name") {
        link_static(&builtins, "clang_rt_builtins");
    }

    // `iroh-blobs` calls `libc::syncfs`, which Bionic only exports from API
    // 29. The kernel syscall exists on older Android too, so supply the
    // wrapper instead of raising the toolchain's API level.
    let shim_src = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
        .join("android/syncfs_shim.c");
    println!("cargo:rerun-if-changed={}", shim_src.display());
    let cc = std::env::var(format!("CC_{target_env}"))
        .or_else(|_| std::env::var("CC"))
        .unwrap_or_else(|_| cxx.trim_end_matches("++").to_string());
    let ar = std::env::var(format!("AR_{target_env}"))
        .or_else(|_| std::env::var("AR"))
        .or_else(|_| {
            ["llvm-ar", "ar"]
                .into_iter()
                .find(|bin| Command::new(bin).arg("--version").output().is_ok())
                .map(str::to_string)
                .ok_or(())
        })
        .expect("no ar or llvm-ar to archive the syncfs shim");
    let obj = dir.join("syncfs_shim.o");
    run(Command::new(&cc)
        .args(["-c", "-fPIC", "-O2", "-o"])
        .arg(&obj)
        .arg(&shim_src));
    run(Command::new(&ar)
        .arg("crs")
        .arg(dir.join("libsyncfs_shim.a"))
        .arg(&obj));
    println!("cargo:rustc-link-lib=static=syncfs_shim");
}

fn run(cmd: &mut Command) {
    let status = cmd.status().unwrap_or_else(|e| panic!("run {cmd:?}: {e}"));
    if !status.success() {
        panic!("{cmd:?} failed: {status}");
    }
}

/// The library `cxx` prints for `flag`, if it exists. A compiler that cannot
/// find a file prints the bare name back.
fn lib_path(cxx: &str, flag: &str) -> Option<PathBuf> {
    let out = Command::new(cxx).arg(flag).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let path = PathBuf::from(String::from_utf8(out.stdout).ok()?.trim());
    (path.is_absolute() && Path::is_file(&path)).then_some(path)
}
