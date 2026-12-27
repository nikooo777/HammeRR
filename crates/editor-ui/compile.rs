use std::{path::Path, thread};

// Slint's recursive compiler exceeds the Windows build script's main stack.
const SLINT_STACK_BYTES: usize = 16 * 1024 * 1024;

pub fn compile(entry: &'static str) {
    thread::Builder::new()
        .name(entry.into())
        .stack_size(SLINT_STACK_BYTES)
        .spawn(move || {
            let ui = Path::new(env!("CARGO_MANIFEST_DIR")).join("../editor/ui");
            let config = slint_build::CompilerConfiguration::new()
                .with_style("fluent-dark".into())
                .with_include_paths(vec![ui.join("style/fluent")]);
            slint_build::compile_with_config(ui.join(entry), config).expect("compile Slint UI");
        })
        .expect("start Slint compiler")
        .join()
        .expect("Slint compiler panicked");
}
