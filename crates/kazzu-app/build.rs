fn main() {
    let mobile = matches!(
        std::env::var("CARGO_CFG_TARGET_OS").as_deref(),
        Ok("android" | "ios")
    );
    let (entry, source) = if mobile {
        ("ui-mobile-v6/main.slint", "ui-mobile-v6")
    } else {
        ("ui/app.slint", "ui")
    };
    let config = slint_build::CompilerConfiguration::new()
        .with_style("fluent".into())
        .with_edition((1, 19));
    slint_build::compile_with_config(entry, config).expect("falha ao compilar a UI Slint");
    println!("cargo:rerun-if-changed={source}");
}
