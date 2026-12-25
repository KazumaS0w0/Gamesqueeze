fn main() {
    println!("cargo:rerun-if-changed=i18n");
    println!("cargo:rerun-if-changed=i18n/id/LC_MESSAGES/gamesqueeze.po");
    println!("cargo:rerun-if-changed=i18n/en/LC_MESSAGES/gamesqueeze.po");
    let config = slint_build::CompilerConfiguration::new().with_bundled_translations("i18n");
    slint_build::compile_with_config("ui/app.slint", config).unwrap();
}
