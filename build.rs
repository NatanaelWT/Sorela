fn main() {
    slint_build::compile("ui/app.slint").expect("Slint UI");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set("ProductName", "Sorela")
            .set("FileDescription", "Sorela");
        if std::path::Path::new("ui/sorela.ico").exists() {
            res.set_icon("ui/sorela.ico");
        }
        println!("cargo:rerun-if-changed=ui/sorela.ico");
        res.compile().expect("Windows resources");
    }
}
