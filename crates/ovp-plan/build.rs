use std::env;

fn main() {
    println!("cargo:rerun-if-changed=native/ovp_ocio.cpp");
    let ocio = pkg_config::Config::new().atleast_version("2.1")
        .probe("OpenColorIO").expect("Install OpenColorIO 2.1+ development headers and pkg-config");
    cc::Build::new().cpp(true).std("c++17").includes(ocio.include_paths)
        .file("native/ovp_ocio.cpp").compile("ovp_ocio");
    println!("cargo:rerun-if-changed=native/ovp_text_raster.m");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    cc::Build::new()
        .file("native/ovp_text_raster.m")
        .flag("-fobjc-arc")
        .flag("-O2")
        .compile("ovp_text_raster");
    println!("cargo:rustc-link-lib=framework=CoreText");
    println!("cargo:rustc-link-lib=framework=CoreGraphics");
    println!("cargo:rustc-link-lib=framework=Foundation");
}
