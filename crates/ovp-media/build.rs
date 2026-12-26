fn main() {
    println!("cargo:rerun-if-changed=native/ovp_ffmpeg_bridge.c");
    println!("cargo:rerun-if-changed=native/ovp_ffmpeg_bridge.h");

    // MinGW resolves import libraries from left to right. Discover headers
    // first, then emit pkg-config's link directives after the bridge archive.
    let packages = [
        "libavformat",
        "libavcodec",
        "libswscale",
        "libswresample",
        "libavutil",
    ];
    let mut build = cc::Build::new();
    build
        .file("native/ovp_ffmpeg_bridge.c")
        .flag("-O2")
        .flag("-std=c11");
    for package in packages {
        let lib = pkg_config::Config::new()
            .cargo_metadata(false)
            .probe(package)
            .unwrap_or_else(|error| panic!("{package} required: {error}"));
        build.includes(lib.include_paths);
    }
    build.compile("ovp_ffmpeg_bridge");
    for package in packages {
        pkg_config::Config::new()
            .probe(package)
            .unwrap_or_else(|error| panic!("{package} required: {error}"));
    }

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rustc-link-lib=framework=CoreVideo");
        println!("cargo:rustc-link-lib=framework=VideoToolbox");
        println!("cargo:rustc-link-lib=framework=CoreMedia");
    }
}
