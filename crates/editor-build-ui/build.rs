use std::path::Path;

fn main() {
    let menu_style = Path::new(env!("CARGO_MANIFEST_DIR")).join("../editor/ui/style/fluent");
    let config = slint_build::CompilerConfiguration::new()
        .with_style("fluent-dark".into())
        .with_include_paths(vec![menu_style]);
    slint_build::compile_with_config("../editor/ui/build.slint", config).expect("compile Slint UI");
}
