cmake_minimum_required(VERSION 3.24)
if(CMAKE_HOST_APPLE)
    set(CMAKE_OSX_DEPLOYMENT_TARGET "14.0" CACHE STRING "Studio's minimum macOS version")
endif()
project(StudioHelpRuntime LANGUAGES C CXX)

# Source-only, static runtime. No HTTP client, model download, tools or server.
include(FetchContent)
file(READ "${CMAKE_CURRENT_LIST_DIR}/../../licenses/ask-studio/runtime.json" runtime)
string(JSON runtime_source GET "${runtime}" source)
string(JSON runtime_hash GET "${runtime}" sha256)
set(OVP_LLAMA_ARCHIVE "${runtime_source}" CACHE STRING "llama.cpp archive URL or offline file")
FetchContent_Declare(llama_cpp
    URL "${OVP_LLAMA_ARCHIVE}"
    URL_HASH SHA256=${runtime_hash}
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
