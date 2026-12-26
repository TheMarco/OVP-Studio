fn main() {
    println!("cargo:rerun-if-changed=native/ovp_ffmpeg_bridge.c");
    println!("cargo:rerun-if-changed=native/ovp_ffmpeg_bridge.h");

    let avformat = pkg_config::Config::new().probe("libavformat").expect("libavformat required");
    let avcodec = pkg_config::Config::new().probe("libavcodec").expect("libavcodec required");
    let avutil = pkg_config::Config::new().probe("libavutil").expect("libavutil required");
    let swscale = pkg_config::Config::new().probe("libswscale").expect("libswscale required");
    let swresample = pkg_config::Config::new().probe("libswresample").expect("libswresample required");

    let mut build = cc::Build::new();
    build.file("native/ovp_ffmpeg_bridge.c").flag("-O2").flag("-std=c11");
    for lib in [&avformat, &avcodec, &avutil, &swscale, &swresample] {
        for inc in &lib.include_paths {
            build.include(inc);
        }
    }
    build.compile("ovp_ffmpeg_bridge");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rustc-link-lib=framework=CoreVideo");
        println!("cargo:rustc-link-lib=framework=VideoToolbox");
        println!("cargo:rustc-link-lib=framework=CoreMedia");
    }
}
