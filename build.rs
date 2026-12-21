use std::path::PathBuf;

fn main() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let config = slint_build::CompilerConfiguration::new().with_include_paths(vec![
        manifest_dir.join("ui"),
        manifest_dir.join("src").join("features"),
    ]).embed_resources(slint_build::EmbedResourcesKind::EmbedFiles);
    slint_build::compile_with_config("ui/dyi_lab.slint", config)
        .expect("Failed to compile Slint UI");
}
