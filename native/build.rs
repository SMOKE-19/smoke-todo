fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=icons/app.rc");
        println!("cargo:rerun-if-changed=icons/icon.ico");
        embed_resource::compile("icons/app.rc", embed_resource::ParamsIncludeDirs(["icons"]))
            .manifest_required()
            .expect("Failed to embed Smoke Todo's Windows icon");
    }
}
