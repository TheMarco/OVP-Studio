# Ask Studio licenses and source

## Optional model

Liquid AI, Inc. publishes [LFM3-1.7B Q4_K_M](https://huggingface.co/LiquidAI/LFM3-1.7B-GGUF/tree/cd0c74c575b5c416f3011b5b4c298077f26ca8c2) under the [LFM Open License v1.0](LFM-Open-License-v1.0.txt). Studio itself is free. The license applies to your use of the model even when the editor is free. Read §§1, 4, 5 and 11, particularly if you edit for work.

- Commercial use includes indirect commercial advantage. The legal entity includes controlling, controlled and commonly controlled entities. Check total annual revenue across that group.
- The definition of the threshold starts at US$10 million. Section 5 uses “exceeds”. For commercial use at the boundary, confirm eligibility with [Liquid AI](https://www.liquid.ai/lfm-license) before proceeding. Above the threshold, obtain separate rights from sales@liquid.ai before commercial use.
- If you redistribute model files, pass on the complete license and applicable notices. Mark modifications and preserve the required attributions. The pinned model repository has no separate NOTICE file. Section 11 requires use to stop and copies to be deleted on termination.

[model.json](model.json) pins the publisher’s repository revision, original filename, byte count and SHA-256. The license is a byte-for-byte copy from that revision. Keep weights out of Studio’s source, installers, developer kits, samples and project archives. No Studio code is licensed under the model license. Help search and the manual remain available without installing or accepting terms for a model.

## Local runtime

Studio’s helper and build rules are GPL-3.0-or-later. Find them under `tools/help-runtime/` in the matching Studio source archive. Its static inference library comes from [llama.cpp v1.3.0 and ggml](https://github.com/ggml-org/llama.cpp/tree/f1abd29bce8675f9c57a8d970e8a520b37f87b2a). The [original source archive](https://codeload.github.com/ggml-org/llama.cpp/tar.gz/f1abd29bce8675f9c57a8d970e8a520b37f87b2a) has SHA-256 `32e3ac8ddba48a30eaa966d5a8024c6ccdcc039cf23e92748e88c8e7c56175b9`. Provide the matching unmodified archive alongside releases that include the helper.

Retain the [ggml authors’ MIT notice](llama.cpp-MIT.txt), the [ggllm.cpp notice](ggllm.cpp-MIT.txt) for the vocabulary implementation and the [YaRN notice](yarn-MIT.txt) for the rotary embedding code. The build omits the HTTP server, application, CLI tools, network client, dynamic backend loader and optional llamafile and KleidiAI kernels. No service listens for connections.

[runtime.json](runtime.json) records the upstream archive and the original notice digests. Packaging also retains the source archive for distribution. Set `OVP_LLAMA_ARCHIVE` to a verified local copy for an offline package build.

Build with CMake 3.24 or newer, Ninja and a C++17 compiler. Pass `-DOVP_LLAMA_ARCHIVE=/path/to/llama.cpp.tar.gz` to use the verified archive offline. The Mac build uses Apple silicon and Metal. The x86-64 release build requires SSE4.2, AVX, AVX2, FMA and F16C. BMI2 is disabled.

```sh
cmake -S tools/help-runtime -B target/help-runtime -G Ninja -DCMAKE_BUILD_TYPE=Release
cmake --build target/help-runtime --target ovp-help-model
```
