//! Puts the icon and version into the Windows program file and sets options of the linker.

/// DLLs of the window system. They are loaded when they are first used, because a page process
/// has no access to that system, and with them it would not even start.
const LATER: [&str; 10] = [
    "crypt32", "dwmapi", "gdi32", "imm32", "msctf", "ole32", "shell32", "user32", "uxtheme",
    "ws2_32",
];

fn main() {
    println!("cargo:rerun-if-changed=../../assets/brand/fang.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set_icon("../../assets/brand/fang.ico")
            .set("ProductName", "Fang")
            .set("FileDescription", "Fang")
            .compile()
            .expect("the Windows SDK resource compiler is needed");
        // The linker breaks DLLs that are loaded later when crates write their names in
        // different ways. This option of the `windows` crates makes them all the same.
        assert!(
            std::env::var_os("CARGO_CFG_WINDOWS_RAW_DYLIB").is_some(),
            "the flags in .cargo/config.toml are missing; does RUSTFLAGS replace them?"
        );
        for name in LATER {
            println!("cargo:rustc-link-arg-bins=/DELAYLOAD:{name}.dll");
        }
        println!("cargo:rustc-link-arg-bins=delayimp.lib");
        // Deeply nested pages need more than the usual 1 MB. Only what is used takes up RAM.
        println!("cargo:rustc-link-arg-bins=/STACK:8388608");
    }
}
