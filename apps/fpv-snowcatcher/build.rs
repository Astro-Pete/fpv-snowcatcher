//! Windows: puts the app's icon (assets/icon.ico, from scripts/make-icon.py) into the .exe, for Explorer, the
//! taskbar and shortcuts. Needs the Windows SDK's resource compiler (part of the C++ Build Tools); without it the
//! build goes on with a warning and the .exe has the default icon.

fn main() {
    println!("cargo:rerun-if-changed=../../assets/icon.ico");
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../../assets/icon.ico");
        if let Err(e) = res.compile() {
            println!("cargo:warning=the .exe gets no icon: {e}");
        }
    }
}
