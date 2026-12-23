//! Embeds the icon and version info. The manifest (requireAdministrator, per-monitor DPI,
//! Common-Controls v6) comes from GPUI's build, see third_party/README.md.
fn main() {
    println!("cargo:rerun-if-changed=icons/rdpguard.ico");
    let mut res = winresource::WindowsResource::new();
    res.set_icon("icons/rdpguard.ico");
    res.set("ProductName", "RdpGuard");
    res.set("FileDescription", "RdpGuard - time-windowed RDP access control");
    if let Err(e) = res.compile() {
        panic!("embedding Windows resources failed: {e}");
    }
}
