//! Puts the icon and the version details (name, version, description) into `hostcon.exe` as
//! Windows resources, so that Explorer, the taskbar and shortcuts show them. Build time
//! only: nothing of this runs in the app.

fn main() {
    println!("cargo:rerun-if-changed=assets/hostcon.ico");
    let mut resources = winresource::WindowsResource::new();
    resources
        .set_icon("assets/hostcon.ico")
        .set("ProductName", "HostCon")
        .set("FileDescription", "HostCon");
    if let Err(error) = resources.compile() {
        // Without the resource compiler the app still builds, only without its icon.
        println!("cargo:warning=HostCon icon not embedded: {error}");
    }
}
