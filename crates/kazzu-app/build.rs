fn main() {
    let entry = "ui/app.slint";
    let config = slint_build::CompilerConfiguration::new()
        .with_style("fluent".into())
        .with_edition((1, 19));
    slint_build::compile_with_config(entry, config).expect("falha ao compilar a UI Slint");
    println!("cargo:rerun-if-changed=ui");
}
