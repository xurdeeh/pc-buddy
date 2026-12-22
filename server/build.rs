use std::{
    env,
    path::{Path, PathBuf},
    process::Command,
};
fn main() {
    println!("cargo:rerun-if-changed=assets/signal.rc");
    println!("cargo:rerun-if-changed=assets/signal.ico");
    println!("cargo:rerun-if-env-changed=WINDRES");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let base = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let (resource, mut cmd) = if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        let out = out.join("signal.res");
        let mut c = Command::new("rc.exe");
        c.arg("/nologo")
            .arg(format!("/fo{}", out.display()))
            .arg("signal.rc");
        (out, c)
    } else {
        let local =
            base.join(".build/llvm-mingw-20261215-ucrt-x86_64/bin/x86_64-w64-mingw32-windres.exe");
        let exe = env::var_os("WINDRES")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                if local.exists() {
                    local
                } else {
                    Path::new("x86_64-w64-mingw32-windres").into()
                }
            });
        let out = out.join("signal-resource.o");
        let mut c = Command::new(exe);
        c.args(["-i", "signal.rc", "-O", "coff", "-o"]).arg(&out);
        (out, c)
    };
    let status = cmd
        .current_dir(base.join("assets"))
        .status()
        .expect("Windows SDK rc.exe or MinGW windres is required for application icons");
    assert!(status.success(), "resource compilation failed");
    println!("cargo:rustc-link-arg={}", resource.display());
}
