//! Embeds the icon, the version information and the manifest.

fn main() {
    println!("cargo::rerun-if-changed=assets");
    winresource::WindowsResource::new()
        .set_icon("assets/app.ico")
        .set_manifest_file("assets/app.manifest")
        .compile()
        .expect("embed resources");
}
