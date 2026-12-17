fn main() {
    println!("cargo:rerun-if-changed=Assets/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("Assets/icon.ico")
            .set("ProductName", "League Login")
            .set("FileDescription", "League Login")
            .set("CompanyName", "LeagueLogin")
            .set("LegalCopyright", "MIT");
        if let Err(e) = res.compile() {
            println!("cargo:warning=icon resource not embedded: {e}");
        }
    }
}
