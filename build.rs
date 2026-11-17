fn main() {
    // Icon of the Windows client.exe (voix.exe); does nothing for other targets.
    #[cfg(feature = "client")]
    {
        println!("cargo:rerun-if-changed=assets/voix.ico");
        embed_resource::compile_for("assets/voix.rc", ["client"], embed_resource::NONE)
            .manifest_optional()
            .unwrap();
    }
}
