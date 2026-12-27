use std::env;

fn main() {
    println!("cargo:rerun-if-changed=native/ovp_ocio.cpp");
    // MinGW resolves imports left to right. Discover the headers now, but
    // emit the OpenColorIO link flags only after the archive that uses them.
    let mut config = pkg_config::Config::new();
    config.atleast_version("2.1");
    let ocio = config
        .cargo_metadata(false)
        .probe("OpenColorIO")
        .expect("Install OpenColorIO 2.1+ development headers and pkg-config");
    cc::Build::new()
        .cpp(true)
        .std("c++17")
        .includes(ocio.include_paths)
        .file("native/ovp_ocio.cpp")
        .compile("ovp_ocio");
    config
        .cargo_metadata(true)
        .probe("OpenColorIO")
        .expect("Could not link the OpenColorIO development package");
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
