fn main() {
    println!("cargo:rerun-if-changed=native/ovp_viewer_bridge.h");
    println!("cargo:rerun-if-changed=native/ovp_viewer_bridge.m");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }

    cc::Build::new()
        .file("native/ovp_viewer_bridge.m")
        .flag("-fobjc-arc")
        .flag("-O2")
        .compile("ovp_viewer_bridge");

    println!("cargo:rustc-link-lib=framework=AppKit");
    println!("cargo:rustc-link-lib=framework=QuartzCore");
    println!("cargo:rustc-link-lib=framework=Metal");
    println!("cargo:rustc-link-lib=framework=Foundation");
}
