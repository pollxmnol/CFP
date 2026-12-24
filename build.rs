use std::path::PathBuf;
use std::process::Command;

fn run(tool: &str, args: &[String]) -> bool {
    Command::new(tool).args(args).status().map(|s| s.success()).unwrap_or(false)
}

fn main() {
    slint_build::compile("ui/main.slint").unwrap();

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
        let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
        let obj = out.join("app_res.obj");
        let res = out.join("app_res.res");

        // MSVC uses Microsoft's resource compiler. GNU targets use windres.
        let compiled = if target_env == "msvc" {
            let rc_args = vec!["/nologo".into(), format!("/fo{}", res.display()), "ui/app.rc".into()];
            if run("rc.exe", &rc_args) {
                let cvt_args = vec!["/MACHINE:X64".into(), format!("/OUT:{}", obj.display()), res.display().to_string()];
                run("cvtres.exe", &cvt_args)
            } else {
                false
            }
        } else {
            let tool = std::env::var("WINDRES").unwrap_or_else(|_| "x86_64-w64-mingw32-windres".into());
            let args = vec!["--input".into(), "ui/app.rc".into(), "--output-format=coff".into(), "--output".into(), obj.display().to_string(), "-I".into(), "ui".into()];
            run(&tool, &args)
        };

        if compiled {
            println!("cargo:rustc-link-arg-bins={}", obj.display());
        } else {
            println!("cargo:warning=Windows resource compilation failed; executable will be built without its icon/manifest");
        }
        println!("cargo:rerun-if-changed=ui/app.rc");
        println!("cargo:rerun-if-changed=ui/icon.ico");
        println!("cargo:rerun-if-changed=ui/app.manifest");
    }
}
