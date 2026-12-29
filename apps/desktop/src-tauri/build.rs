fn main() {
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
