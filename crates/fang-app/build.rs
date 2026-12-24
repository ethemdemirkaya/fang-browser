//! Puts the icon and version into the Windows program file.

fn main() {
    println!("cargo:rerun-if-changed=../../assets/brand/fang.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set_icon("../../assets/brand/fang.ico")
            .set("ProductName", "Fang")
            .set("FileDescription", "Fang")
            .compile()
            .expect("the Windows SDK resource compiler is needed");
    }
}
