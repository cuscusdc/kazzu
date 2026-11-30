fn main() {
    const UI: &str = "../../design/references/kazzu-universal/slint";
    println!("cargo:rerun-if-changed={UI}");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android") {
        let config = slint_build::CompilerConfiguration::new()
            .with_style("fluent".into())
            .with_edition((1, 19))
            .embed_resources(slint_build::EmbedResourcesKind::EmbedFiles);
        slint_build::compile_with_config(format!("{UI}/app.slint"), config)
            .expect("falha ao compilar a interface da demo");
    }
}
