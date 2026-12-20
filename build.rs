fn main() {
    slint_build::compile("ui/main.slint").unwrap();

    // Windows: file icon + manifest (comctl32 v6, per-monitor DPI)
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let out = std::env::var("OUT_DIR").unwrap();
        let obj = format!("{}/app_res.o", out);
        let tool = std::env::var("WINDRES").unwrap_or_else(|_| {
            if cfg!(windows) { "windres".into() } else { "x86_64-w64-mingw32-windres".into() }
        });
        let st = std::process::Command::new(&tool)
            .args(["--input", "ui/app.rc", "--output-format=coff", "--output", &obj, "-I", "ui"])
            .status();
        match st {
            Ok(s) if s.success() => println!("cargo:rustc-link-arg-bins={}", obj),
            _ => println!("cargo:warning=windres failed: no exe icon/manifest"),
        }
        println!("cargo:rerun-if-changed=ui/app.rc");
        println!("cargo:rerun-if-changed=ui/icon.ico");
        println!("cargo:rerun-if-changed=ui/app.manifest");
    }
}
