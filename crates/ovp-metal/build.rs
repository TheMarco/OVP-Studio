use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=native/ovp_metal.metal");
    println!("cargo:rerun-if-changed=native/ovp_metal_bridge.m");
    println!("cargo:rerun-if-changed=native/ovp_metal_bridge.h");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let air_path = out_dir.join("ovp_metal.air");
    let lib_path = out_dir.join("ovp_metal.metallib");

    // Compile MSL shaders into native Apple Silicon AIR and metallib.
    let status = Command::new("xcrun")
        .args([
            "-sdk",
            "macosx",
            "metal",
            "-O2",
            "-c",
            "native/ovp_metal.metal",
            "-o",
            air_path.to_str().unwrap(),
        ])
        .status()
        .expect("failed to invoke xcrun metal");
    assert!(status.success(), "xcrun metal shader compilation failed");

    let status = Command::new("xcrun")
        .args([
            "-sdk",
            "macosx",
            "metallib",
            air_path.to_str().unwrap(),
            "-o",
            lib_path.to_str().unwrap(),
        ])
        .status()
        .expect("failed to invoke xcrun metallib");
    assert!(status.success(), "xcrun metallib linking failed");

    cc::Build::new()
        .file("native/ovp_metal_bridge.m")
        .flag("-fobjc-arc")
        .flag("-O2")
        .compile("ovp_metal_bridge");

    println!("cargo:rustc-link-lib=framework=Metal");
    println!("cargo:rustc-link-lib=framework=Foundation");
    println!("cargo:rustc-link-lib=framework=CoreVideo");
    println!("cargo:rustc-link-lib=framework=IOSurface");
    println!("cargo:rustc-link-lib=framework=QuartzCore");
}
