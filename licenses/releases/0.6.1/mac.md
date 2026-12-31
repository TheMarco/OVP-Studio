# Mac native sources for 0.6.1

Find the exact recipes, local patches and additional source references under `OVP Studio.app/Contents/Resources/Notices/` in the [0.6.1 disk image](https://github.com/TheMarco/OVP-Studio/releases/download/v0.6.1/OVP-Studio-0.6.1-arm64.dmg). Match each file using `NativeOrigins.json` in Resources. Use the recipe for its extra resources and build settings. The last column is the checksum of the primary source download, or the Git revision for a checkout.

| Source | Version | Bundled recipe under Notices | SHA-256 or Git revision |
|---|---|---|---|
| [aom](https://aomedia.googlesource.com/aom.git) | 3.15.2 | `aom/3.15.2/aom.rb` | `af3dc9aadc793c1b00edc003e3fc19a44fdeb574` |
| [brotli](https://github.com/google/brotli/archive/refs/tags/v1.2.1.tar.gz) | 1.2.1 | `brotli/1.2.1/brotli.rb` | `98d35d11a78dc453aebb7d10c3748f3f73ff78c8267c0dc697b8631f67bf7e8f` |
| [cairo](https://cairographics.org/releases/cairo-1.18.6.tar.xz) | 1.18.6 | `cairo/1.18.6/cairo.rb` | `1c767308174337a74694da0f3ec069c271452163a1ef4540964c50c301f157d4` |
| [dav1d](https://code.videolan.org/videolan/dav1d/-/archive/1.5.4/dav1d-1.5.4.tar.bz2) | 1.5.4 | `dav1d/1.5.4/dav1d.rb` | `2abfb0c89212e6e4733a54e0ae509ec00a5b845a6360946f918806e14aedb011` |
| [ffmpeg](https://ffmpeg.org/releases/ffmpeg-9.0.2.tar.xz) | 9.0.2 | `ffmpeg/9.0.2/ffmpeg.rb` | `8c3850283eb25fa026482078a04051e0be17347b09ef81a0849bec15a96e002e` |
| [fontconfig](https://gitlab.freedesktop.org/fontconfig/fontconfig/-/archive/2.18.4/fontconfig-2.18.4.tar.gz) | 2.18.4 | `fontconfig/2.18.4/fontconfig.rb` | `cecf4125622ed674d5630b6deaeff43e3695afe197bdcc560363a1820d858112` |
| [freetype](https://downloads.sourceforge.net/project/freetype/freetype2/2.15.0/freetype-2.15.0.tar.xz) | 2.15.0 | `freetype/2.15.0/freetype.rb` | `93cd47eb719c325107f2d3cf087d06299e944c3b48a40b55537302304dea1dd5` |
| [fribidi](https://github.com/fribidi/fribidi/releases/download/v1.0.17/fribidi-1.0.17.tar.xz) | 1.0.17 | `fribidi/1.0.17/fribidi.rb` | `6949dcde27d41cebad1fd741fcafc36d55a1020d2d872d4a6eb3914caabbada2` |
| [gdk-pixbuf](https://download.gnome.org/sources/gdk-pixbuf/2.44/gdk-pixbuf-2.44.8.tar.xz) | 2.44.8 | `gdk-pixbuf/2.44.8/gdk-pixbuf.rb` | `919f529512961a12e81cd4b4b466a48c3933469e7f9a310c6513cd4fb252ba3c` |
| [gettext](https://ftpmirror.gnu.org/gnu/gettext/gettext-1.0.tar.gz) | 1.0 | `gettext/1.0/gettext.rb` | `85d99b79c981a404874c02e0342176cf75c7698e2b51fe41031cf6526d974f1a` |
| [glib](https://download.gnome.org/sources/glib/2.90/glib-2.90.2.tar.xz) | 2.90.2 | `glib/2.90.2/glib.rb` | `edf473b4f5ee70a31d2410622ee605dc4a2c8c46dbc0ec53c9abbaf3960232fd` |
| [graphite2](https://github.com/silnrsi/graphite/releases/download/1.3.15/graphite2-1.3.15.tgz) | 1.3.15 | `graphite2/1.3.15/graphite2.rb` | `c6bc8b4252724665297f7cad0c55897285c673f9b8e6db3522ace833593fe0b1` |
| [harfbuzz](https://github.com/harfbuzz/harfbuzz/releases/download/15.2.0/harfbuzz-15.2.0.tar.xz) | 15.2.0 | `harfbuzz/15.2.0/harfbuzz.rb` | `e2ec49090744383cdbe7df808c1cedaafba06a97be8dc4211fe546ba585f12cb` |
| [imath](https://github.com/AcademySoftwareFoundation/Imath/archive/refs/tags/v3.2.3.tar.gz) | 3.2.3 | `imath/3.2.3/imath.rb` | `e10c12b3f21f45bf08e09d4215d9c7691368d747beebd840de0b6fefed2df9f8` |
| [jpeg-turbo](https://github.com/libjpeg-turbo/libjpeg-turbo/releases/download/3.2.1/libjpeg-turbo-3.2.1.tar.gz) | 3.2.1 | `jpeg-turbo/3.2.1/jpeg-turbo.rb` | `c27ad72a68da151177929aa969ae773a2da5ac2af9ce946079314fdac8cece7f` |
| [lame](https://downloads.sourceforge.net/project/lame/lame/4.0/lame-4.0.tar.gz) | 4.0 | `lame/4.0/lame.rb` | `3df5124d5ad3a98312ffd7ba6a9b36230e4f8a3e66d3ce0f425e336c32d216eb` |
| [libass](https://github.com/libass/libass/releases/download/0.17.5/libass-0.17.5.tar.xz) | 0.17.5 | `libass/0.17.5_1/libass.rb` | `2dca25c0e0c837ddf00b52011b3f82cac1e4ddd3ad018227806b0c2288864acc` |
| [libdatrie](https://github.com/tlwg/libdatrie/releases/download/v0.2.14/libdatrie-0.2.14.tar.xz) | 0.2.14 | `libdatrie/0.2.14/libdatrie.rb` | `f04095010518635b51c2313efa4f290b7db828d6273e39b2b8858f859dfe81d5` |
| [libogg](https://ftp.osuosl.org/pub/xiph/releases/ogg/libogg-1.3.6.tar.gz) | 1.3.6 | `libogg/1.3.6/libogg.rb` | `83e6704730683d004d20e21b8f7f55dcb3383cdf84c0daedf30bde175f774638` |
| [libplacebo](https://code.videolan.org/videolan/libplacebo/-/archive/v7.360.1/libplacebo-v7.360.1.tar.bz2) | 7.360.1 | `libplacebo/7.360.1/libplacebo.rb` | `937aa5eeea596798b3274d362de2e3bd32bc537a66d149dd85043349c74dffb6` |
| [libpng](https://downloads.sourceforge.net/project/libpng/libpng16/1.6.59/libpng-1.6.59.tar.xz) | 1.6.59 | `libpng/1.6.59/libpng.rb` | `d80dd2a38a37f803cb9b6ac7b14bd6e74ddc3b654780a8380bdf93523fdb4389` |
| [librsvg](https://download.gnome.org/sources/librsvg/2.63/librsvg-2.63.3.tar.xz) | 2.63.3 | `librsvg/2.63.3/librsvg.rb` | `55311c2293612e4a2e38cd9bdb6160a1c85c158adc7c97e423e1e65949afb6a4` |
| [libsamplerate](https://github.com/libsndfile/libsamplerate/archive/refs/tags/0.2.2.tar.gz) | 0.2.2 | `libsamplerate/0.2.2/libsamplerate.rb` | `16e881487f184250deb4fcb60432d7556ab12cb58caea71ef23960aec6c0405a` |
| [libsoxr](https://downloads.sourceforge.net/project/soxr/soxr-0.1.3-Source.tar.xz) | 0.1.3 | `libsoxr/0.1.3/libsoxr.rb` | `b111c15fdc8c029989330ff559184198c161100a59312f5dc19ddeb9b5a15889` |
| [libthai](https://linux.thai.net/pub/thailinux/software/libthai/libthai-0.1.30.tar.xz) | 0.1.30 | `libthai/0.1.30/libthai.rb` | `ddba8b53dfe584c3253766030218a88825488a51a7deef041d096e715af64bdd` |
| [libunibreak](https://github.com/adah1972/libunibreak/releases/download/libunibreak_8_0/libunibreak-8.0.tar.gz) | 8.0 | `libunibreak/8.0/libunibreak.rb` | `9c4fad6e517338a098373acc9f35579ae2c325e6446666fb9ac2666ba15ceba4` |
| [libvidstab](https://github.com/georgmartius/vid.stab/archive/refs/tags/v1.1.2.tar.gz) | 1.1.2 | `libvidstab/1.1.2/libvidstab.rb` | `96db34d48a9e3aa13736a48744b56dfb76731ac9bb5193c716de8534c9fd709d` |
| [libvmaf](https://github.com/Netflix/vmaf/archive/refs/tags/v3.2.1.tar.gz) | 3.2.1 | `libvmaf/3.2.1/libvmaf.rb` | `5df7386911bc15fd1ca783132528748d219768ae4fc5f8e0b61184f041648092` |
| [libvorbis](https://downloads.xiph.org/releases/vorbis/libvorbis-1.3.7.tar.xz) | 1.3.7 | `libvorbis/1.3.7/libvorbis.rb` | `b33cc4934322bcbf6efcbacf49e3ca01aadbea4114ec9589d1b1e9d20f72954b` |
| [libvpx](https://github.com/webmproject/libvpx/archive/refs/tags/v1.17.0.tar.gz) | 1.17.0 | `libvpx/1.17.0/libvpx.rb` | `1020f184046187baa2985dbde38e0691f49c44088bca7a1842b0236c6081dc0a` |
| [libx11](https://xorg.freedesktop.org/archive/individual/lib/libX11-1.8.14.tar.gz) | 1.8.14 | `libx11/1.8.14/libx11.rb` | `ebb8a58549ddde50aa2e742b3b256557f451053d173be8dbfc2e8ac078eee1d6` |
| [libxau](https://www.x.org/archive/individual/lib/libXau-1.0.12.tar.xz) | 1.0.12 | `libxau/1.0.12/libxau.rb` | `74d0e4dfa3d39ad8939e99bda37f5967aba528211076828464d2777d477fc0fb` |
| [libxcb](https://xorg.freedesktop.org/archive/individual/lib/libxcb-1.17.0.tar.xz) | 1.17.0 | `libxcb/1.17.0/libxcb.rb` | `599ebf9996710fea71622e6e184f3a8ad5b43d0e5fa8c4e407123c88a59a6d55` |
| [libxdmcp](https://www.x.org/archive/individual/lib/libXdmcp-1.1.5.tar.xz) | 1.1.5 | `libxdmcp/1.1.5/libxdmcp.rb` | `d8a5222828c3adab70adf69a5583f1d32eb5ece04304f7f8392b6a353aa2228c` |
| [libxext](https://www.x.org/archive/individual/lib/libXext-1.3.7.tar.gz) | 1.3.7 | `libxext/1.3.7/libxext.rb` | `6564608dc3b816b0cfddf0c7ddc62bc579055dd70b2f28113a618df2acb64189` |
| [libxrender](https://xorg.freedesktop.org/archive/individual/lib/libXrender-0.9.13.tar.gz) | 0.9.13 | `libxrender/0.9.13/libxrender.rb` | `bf264b683d1e49ff9a6bc03af13baa430a556d943731a2b1ac2439dae4fea205` |
| [little-cms2](https://downloads.sourceforge.net/project/lcms/lcms/2.20/lcms2-2.20.tar.gz) | 2.20 | `little-cms2/2.20/little-cms2.rb` | `18ff5504fa9cc8a2b1f3591180d90ead16c8a2ea78e530523b46eab70e1ca6b9` |
| [minizip-ng](https://github.com/zlib-ng/minizip-ng/archive/refs/tags/4.2.2.tar.gz) | 4.2.2 | `minizip-ng/4.2.2/minizip-ng.rb` | `71af7b9799856d8b03619df3949e9c1be9703f8de0795af71399ba283cb27aac` |
| [mpg123](https://www.mpg123.de/download/mpg123-1.33.7.tar.bz2) | 1.33.7 | `mpg123/1.33.7/mpg123.rb` | `31d0e35a4ca567ec9b5ebda6c3062bb4435d6d3eacd6ef0d95cadd7854dc03ee` |
| [opencolorio](https://github.com/AcademySoftwareFoundation/OpenColorIO/archive/refs/tags/v2.6.0.tar.gz) | 2.6.0 | `opencolorio/2.6.0/opencolorio.rb` | `784ac37bde5b9c6e5dc15f23d1235bd1452d376cdc03627d6d6dd310f375a735` |
| [openssl@3](https://github.com/openssl/openssl/releases/download/openssl-3.5.9/openssl-3.5.9.tar.gz) | 3.5.9 | `openssl@3/3.5.9/openssl@3.rb` | `603f5602e2eef00d77fbd429d34dcd5822bb301757a1bc9cdb24c670f1eb859a` |
| [opus](https://ftp.osuosl.org/pub/xiph/releases/opus/opus-1.6.1.tar.gz) | 1.6.1 | `opus/1.6.1/opus.rb` | `6ffcb593207be92584df15b32466ed64bbec99109f007c82205f0194572411a1` |
| [pango](https://download.gnome.org/sources/pango/1.58/pango-1.58.2.tar.xz) | 1.58.2 | `pango/1.58.2/pango.rb` | `342385b6ca3b7c73455d7c80a13b7dbe4489e00bc3bd4c5bd6ed4dce421e374a` |
| [pcre2](https://github.com/PCRE2Project/pcre2/releases/download/pcre2-10.49/pcre2-10.49.tar.bz2) | 10.49 | `pcre2/10.49/pcre2.rb` | `53c156e1ba416a20da8e65395daa132da0d80e76910424caca3fcdae7831d384` |
| [pixman](https://cairographics.org/releases/pixman-0.46.4.tar.gz) | 0.46.4 | `pixman/0.46.4/pixman.rb` | `d09c44ebc3bd5bee7021c79f922fe8fb2fb57f7320f55e97ff9914d2346a591c` |
| [pystring](https://github.com/imageworks/pystring/archive/refs/tags/v1.2.0.tar.gz) | 1.2.0 | `pystring/1.2.0/pystring.rb` | `020a603a757ba1e429f4b1ea6feb3afbe0fb34bcafa355032e1f1b8a0019d198` |
| [rubberband](https://breakfastquay.com/files/releases/rubberband-4.0.0.tar.bz2) | 4.0.0 | `rubberband/4.0.0/rubberband.rb` | `af050313ee63bc18b35b2e064e5dce05b276aaf6d1aa2b8a82ced1fe2f8028e9` |
| [shaderc](https://github.com/google/shaderc/archive/refs/tags/v2026.4.tar.gz) | 2026.4 | `shaderc/2026.4/shaderc.rb` | `f06ce5bcca94e5df7f34e115743597d0ad2e13c5fe9213c67dc8c76031241947` |
| [snappy](https://github.com/google/snappy/archive/refs/tags/1.3.1.tar.gz) | 1.3.1 | `snappy/1.3.1/snappy.rb` | `893f708a0bf4b5529d555ffcee390e940e932fcf90261f682604475a76cd0247` |
| [svt-av1](https://gitlab.com/AOMediaCodec/SVT-AV1/-/archive/v4.2.0/SVT-AV1-v4.2.0.tar.bz2) | 4.2.0 | `svt-av1/4.2.0/svt-av1.rb` | `512f2ea5649e3e76c2dddcc25c2556fb67a9582baaab207c9c96161c94659dad` |
| [theora](https://ftp.osuosl.org/pub/xiph/releases/theora/libtheora-1.2.0.tar.gz) | 1.2.0 | `theora/1.2.0/theora.rb` | `279327339903b544c28a92aeada7d0dcfd0397b59c2f368cc698ac56f515906e` |
| [vulkan-loader](https://github.com/KhronosGroup/Vulkan-Loader/archive/refs/tags/vulkan-sdk-1.4.363.0.tar.gz) | 1.4.363.0 | `vulkan-loader/1.4.363.0/vulkan-loader.rb` | `941eff558fc74f248745fb7df367640cf89a8457f216dae498a74ae14b6ba6f7` |
| [webp](https://storage.googleapis.com/downloads.webmproject.org/releases/webp/libwebp-1.6.0.tar.gz) | 1.6.0 | `webp/1.6.0/webp.rb` | `e4ab7009bf0629fd11982d4c2aa83964cf244cffba7347ecd39019a9e38c4564` |
| [x264](https://code.videolan.org/videolan/x264.git) | r3222 | `x264/r3222/x264.rb` | `b35605ace3ddf7c1a5d67a2eb553f034aef41d55` |
| [x265](https://github.com/Multicorewareinc/x265/releases/download/4.3/x265_4.3.tar.gz) | 4.3 | `x265/4.3/x265.rb` | `83c53e4c8bbb8f1e33ed59e10a7d621d1d7801ca853910c3eb41f038b8ffb121` |
| [xz](https://github.com/tukaani-project/xz/releases/download/v5.8.5/xz-5.8.5.tar.gz) | 5.8.5 | `xz/5.8.5/xz.rb` | `7393bd41ebac79c9817547f27b599a55db5574978f5902453f5a9e6665fec789` |
| [yaml-cpp](https://github.com/jbeder/yaml-cpp/archive/refs/tags/yaml-cpp-0.9.0.tar.gz) | 0.9.0 | `yaml-cpp/0.9.0/yaml-cpp.rb` | `25cb043240f828a8c51beb830569634bc7ac603978e0f69d6b63558dadefd49a` |
| [zimg](https://github.com/sekrit-twc/zimg/archive/refs/tags/release-3.0.6.tar.gz) | 3.0.6 | `zimg/3.0.6/zimg.rb` | `be89390f13a5c9b2388ce0f44a5e89364a20c1c57ce46d382b1fcc3967057577` |
| [zlib-ng-compat](https://github.com/zlib-ng/zlib-ng/archive/refs/tags/2.3.3.tar.gz) | 2.3.3 | `zlib-ng-compat/2.3.3_1/zlib-ng-compat.rb` | `f9c65aa9c852eb8255b636fd9f07ce1c406f061ec19a2e7d508b318ca0c907d1` |
| [zstd](https://github.com/meta/zstd/archive/refs/tags/v1.6.0.tar.gz) | 1.6.0 | `zstd/1.6.0/zstd.rb` | `289bb207935e5b4f241239f9832e665fa6b9636c3f87f479e125371e13842b8e` |
