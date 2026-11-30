//! Windows: puts the app icon (`assets/stream-desk.ico`, resource id 1, which `main.rs` also gives
//! Rune for the window's title bar and taskbar) and the version information on the exe. The
//! version is the package's (`CARGO_PKG_VERSION`). Other hosts and targets build without it, and
//! a resource compiler that fails only warns: the exe is then built without its icon.

#![forbid(unsafe_code)]

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/stream-desk.ico");
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        windows::embed();
    }
}

#[cfg(windows)]
mod windows {
    /// Must match `ICON_RESOURCE_ID` in `main.rs`.
    const ICON_ID: &str = "1";

    pub fn embed() {
        let version = env!("CARGO_PKG_VERSION");
        let mut res = winresource::WindowsResource::new();
        res.set_icon_with_id("assets/stream-desk.ico", ICON_ID)
            .set("ProductName", "Stream Desk")
            .set("FileDescription", "Stream Desk")
            .set("CompanyName", "Year by Year Media")
            .set("ProductVersion", version)
            .set("FileVersion", version)
            .set("OriginalFilename", "stream-desk.exe")
            .set("InternalName", "stream-desk");
        if let Err(e) = res.compile() {
            println!("cargo:warning=Stream Desk icon and version not embedded: {e}");
        }
    }
}
