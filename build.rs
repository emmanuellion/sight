fn main() {
    // Windows icon of client.exe and app.exe (+ DPI manifest for the app); does nothing elsewhere.
    #[cfg(feature = "client")]
    {
        println!("cargo:rerun-if-changed=assets");
        embed_resource::compile_for("assets/voix.rc", ["client"], embed_resource::NONE)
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
        if mac {
            println!("cargo:rustc-link-arg-bin=app=-Wl,-rpath,/usr/lib/swift");
        }
    }
}
