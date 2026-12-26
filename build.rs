//! Puts the icon into the Windows program, so that Explorer and the shortcuts show it.
fn main() {
    println!("cargo:rerun-if-changed=packaging/icon.ico");
    #[cfg(windows)]
    winresource::WindowsResource::new().set_icon("packaging/icon.ico").compile().expect("icon");
    // Only from System32. Otherwise Windows looks beside the program first, and in the downloads folder anybody could
    // have put something there.
    if std::env::var("CARGO_CFG_TARGET_ENV").is_ok_and(|env| env == "msvc") {
        println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
        // Some of these bring along others, which Windows would still look for beside the program before `main`. So all
        // that do not belong to its core (KnownDLLs) come when they are needed, and advapi32, which brings cryptbase.
        let later = "advapi32 bcrypt crypt32 dwmapi dwrite dxgi mpr opengl32 uiautomationcore uxtheme version winmm";
        for library in later.split(' ') {
            println!("cargo:rustc-link-arg-bins=/DELAYLOAD:{library}.dll");
        }
        println!("cargo:rustc-link-arg-bins=delayimp.lib");
    }
}
