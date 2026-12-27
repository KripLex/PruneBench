fn main() {
    println!("cargo:rerun-if-changed=assets/prunebench.ico");
    println!("cargo:rerun-if-changed=assets/prunebench.rc");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let version = env!("CARGO_PKG_VERSION");
        let numbers = format!(
            "VERSION_NUMBERS={},{},{},0",
            env!("CARGO_PKG_VERSION_MAJOR"),
            env!("CARGO_PKG_VERSION_MINOR"),
            env!("CARGO_PKG_VERSION_PATCH")
        );
        let text = format!("VERSION_STRING=\"{version}\"");
        embed_resource::compile("assets/prunebench.rc", &[numbers, text])
            .manifest_required()
            .expect("Failed to embed PruneBench Windows resources");
    }
}
