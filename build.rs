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
}
