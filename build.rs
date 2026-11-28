fn main() {
    // sight::VERSION: the release tag (release/build.sh and the CI set SIGHT_VERSION), else what
    // git says (v0.8.0-3-gabc1234 between tags), else Cargo's.
    println!("cargo:rerun-if-env-changed=SIGHT_VERSION");
    for git in [".git/HEAD", ".git/refs"] {
        if std::path::Path::new(git).exists() {
            println!("cargo:rerun-if-changed={git}");
        }
    }
    let version = std::env::var("SIGHT_VERSION")
        .ok()
        .filter(|v| !v.is_empty())
        .or_else(|| {
            let out = std::process::Command::new("git")
                .args(["describe", "--tags", "--always"])
                .output()
                .ok()?;
            let v = String::from_utf8(out.stdout).ok()?.trim().to_string();
            (out.status.success() && !v.is_empty()).then_some(v)
        })
        .unwrap_or_else(|| std::env::var("CARGO_PKG_VERSION").unwrap());
    println!("cargo:rustc-env=SIGHT_VERSION={version}");
    // Windows icon of client.exe and app.exe (+ DPI manifest for the app); does nothing elsewhere.
    #[cfg(feature = "client")]
    {
        println!("cargo:rerun-if-changed=assets");
        embed_resource::compile_for("assets/sight.rc", ["client"], embed_resource::NONE)
            .manifest_optional()
            .unwrap();
        embed_resource::compile_for("assets/app.rc", ["app"], embed_resource::NONE)
            .manifest_optional()
            .unwrap();
    }
    // Screen sharing on a Mac (screencapturekit) links Swift's compatibility libraries. That crate
    // looks for them where Xcode puts them; with only the command line tools they are here.
    #[cfg(feature = "app")]
    {
        let clt = "/Library/Developer/CommandLineTools/usr/lib/swift/macosx";
        let mac = std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "macos");
        if mac && std::path::Path::new(clt).exists() {
            println!("cargo:rustc-link-search=native={clt}");
        }
        // And loads Swift's runtime by @rpath: it is part of macOS (12 and later) in /usr/lib/swift.
        // Every binary: with this feature the terminal client links it too (its tests aborted).
        if mac {
            println!("cargo:rustc-link-arg-bins=-Wl,-rpath,/usr/lib/swift");
        }
    }
}
