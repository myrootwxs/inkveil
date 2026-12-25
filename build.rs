fn main() {
    println!("cargo:rerun-if-changed=assets/app.ico");
    println!("cargo:rerun-if-changed=assets/app.manifest");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let mut resource = winresource::WindowsResource::new();
    resource.set_icon("assets/app.ico");
    resource.set_manifest_file("assets/app.manifest");
    resource.set("ProductName", "Inkveil");
    resource.set("FileDescription", "Inkveil");
    resource.set("LegalCopyright", "MIT License");
    if let Err(error) = resource.compile() {
        println!("cargo:warning=跳过 Windows 资源嵌入：{error}");
    }
}
