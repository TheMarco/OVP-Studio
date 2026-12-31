cmake_minimum_required(VERSION 3.24)
if(CMAKE_HOST_APPLE)
    set(CMAKE_OSX_DEPLOYMENT_TARGET "14.0" CACHE STRING "Studio's minimum macOS version")
endif()
project(StudioHelpRuntime LANGUAGES C CXX)

# Source-only, static runtime. No HTTP client, model download, tools or server.
include(FetchContent)
set(OVP_LLAMA_ARCHIVE
    "https://codeload.github.com/ggml-org/llama.cpp/tar.gz/f1abd29bce8675f9c57a8d970e8a520b37f87b2a"
    CACHE STRING "llama.cpp v1.3.0 archive URL or offline file")
FetchContent_Declare(llama_cpp
    URL "${OVP_LLAMA_ARCHIVE}"
    URL_HASH SHA256=32e3ac8ddba48a30eaa966d5a8024c6ccdcc039cf23e92748e88c8e7c56175b9
    TLS_VERIFY ON)
set(BUILD_SHARED_LIBS OFF CACHE BOOL "" FORCE)
foreach(option LLAMA_BUILD_IS_DEV LLAMA_BUILD_COMMON LLAMA_BUILD_TOOLS LLAMA_BUILD_EXAMPLES
        LLAMA_BUILD_TESTS LLAMA_BUILD_SERVER LLAMA_BUILD_APP LLAMA_BUILD_MTMD
        LLAMA_OPENSSL GGML_NATIVE GGML_OPENMP GGML_LLAMAFILE GGML_CPU_KLEIDIAI
        GGML_BACKEND_DL GGML_CCACHE)
    set(${option} OFF CACHE BOOL "" FORCE)
endforeach()
if(CMAKE_SYSTEM_PROCESSOR MATCHES "^(x86_64|AMD64|amd64|x64)$")
    # Match the host CPU check even when SOURCE_DATE_EPOCH is set.
    foreach(feature SSE42 AVX AVX2 FMA F16C)
        set(GGML_${feature} ON CACHE BOOL "" FORCE)
    endforeach()
    set(GGML_BMI2 OFF CACHE BOOL "" FORCE)
endif()
if(APPLE)
    set(GGML_METAL_EMBED_LIBRARY ON CACHE BOOL "" FORCE)
endif()
FetchContent_MakeAvailable(llama_cpp)
add_executable(ovp-help-model main.cpp)
target_link_libraries(ovp-help-model PRIVATE llama)
target_compile_features(ovp-help-model PRIVATE cxx_std_17)
if(MINGW)
    target_link_options(ovp-help-model PRIVATE -static)
endif()
