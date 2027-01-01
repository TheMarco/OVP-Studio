fn main() {
    println!("cargo:rustc-check-cfg=cfg(neural_hub)");
    println!("cargo:rerun-if-env-changed=NEURAL_HUB_SDK");
    if let Some(sdk) = std::env::var_os("NEURAL_HUB_SDK") {
        let sdk = std::path::PathBuf::from(sdk).canonicalize().expect("Neural Hub SDK");
        println!("cargo:rustc-cfg=neural_hub");
        println!("cargo:rustc-env=HUB_BRIDGE={}", sdk.join("bridge.rs").display());
        println!("cargo:rustc-link-search=native={}", sdk.display());
        println!("cargo:rerun-if-changed={}", sdk.display());
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        tauri_build::build();
        return;
    }

    // tauri-build 2.7 links its manifest only into application binaries.
    // The library test executable also imports TaskDialogIndirect, which
    // requires Common Controls v6 before the test harness can even start.
    // Keep Tauri's icon and version resources, and link one shared manifest.
    let windows = tauri_build::WindowsAttributes::new_without_app_manifest();
    tauri_build::try_build(tauri_build::Attributes::new().windows_attributes(windows))
        .expect("build Windows application resources");
    println!("cargo:rerun-if-changed=common-controls.rc");
    println!("cargo:rerun-if-changed=common-controls.manifest");
    embed_resource::compile_for_everything("common-controls.rc", embed_resource::NONE)
        .manifest_required()
        .expect("embed Common Controls v6 in Windows executables");
}
