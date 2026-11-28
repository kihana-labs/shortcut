fn main() {
    #[cfg(target_os = "macos")]
    {
        let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
        let plist_path = std::path::Path::new(&manifest_dir).join("Info.plist");
        println!("cargo:rerun-if-changed={}", plist_path.display());
        // Embed Info.plist into __TEXT,__info_plist so even unbundled `cargo run` binaries
        // have a valid CFBundleIdentifier on macOS Sequoia/Tahoe+ for NSStatusItem / Control Center.
        println!(
            "cargo:rustc-link-arg-bin=shortcut=-Wl,-sectcreate,__TEXT,__info_plist,{}",
            plist_path.display()
        );
    }
}
