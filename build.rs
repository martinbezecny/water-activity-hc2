// Embeds the application icon and version information in the Windows executable.
fn main() {
    println!("cargo:rerun-if-changed=packaging/windows/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut resource = winresource::WindowsResource::new();
        resource
            .set_icon("packaging/windows/icon.ico")
            .set("ProductName", "Water Activity")
            .set("FileDescription", "Water Activity logger");
        if let Err(e) = resource.compile() {
            panic!("cannot embed the Windows resources: {e}");
        }
    }
}
