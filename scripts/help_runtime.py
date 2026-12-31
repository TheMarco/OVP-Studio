"""Build the pinned offline help helper, retain its source and verify its notices."""
import argparse
from hashlib import sha256
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
from urllib.request import urlopen

ROOT = Path(__file__).resolve().parents[1]
NOTICES = ROOT / "licenses/ask-studio"
BUILD = ROOT / "target/help-runtime"
RUNTIME = json.loads((NOTICES / "runtime.json").read_bytes())
SOURCE_NAME = "llama.cpp-" + RUNTIME["source"].rsplit("/", 1)[-1] + ".tar.gz"
BINARY = "ovp-help-model" + (".exe" if os.name == "nt" else "")
TERMS = "LFM-Open-License-v1.0.txt"
FILES = ("README.md", "model.json", "runtime.json", TERMS, *RUNTIME["notices"])


def check_source_notices():
    model = json.loads((NOTICES / "model.json").read_bytes())
    if not re.fullmatch(r"https://codeload\.github\.com/ggml-org/llama\.cpp/tar\.gz/[0-9a-f]{40}",
                        RUNTIME["source"]):
        raise ValueError("Expected a pinned llama.cpp revision")
    if set(RUNTIME["notices"]) != {"llama.cpp-MIT.txt", "ggllm.cpp-MIT.txt", "yarn-MIT.txt"}:
        raise ValueError("Review the changed help runtime notices")
    for name, expected in {**RUNTIME["notices"], TERMS: model["licenseSha256"]}.items():
        if sha256((NOTICES / name).read_bytes()).hexdigest() != expected:
            raise ValueError(f"Changed Ask Studio license text: {name}")


def archive():
    # Keep the original source bytes for the matching public release asset.
    dest = ROOT / "target/help-runtime-source" / SOURCE_NAME
    dest.parent.mkdir(parents=True, exist_ok=True)
    if dest.is_file() and sha256(dest.read_bytes()).hexdigest() == RUNTIME["sha256"]:
        return dest
    with tempfile.TemporaryDirectory(dir=dest.parent) as temp:
        part = Path(temp) / SOURCE_NAME
        local = os.environ.get("OVP_LLAMA_ARCHIVE")
        if local:
            shutil.copyfile(local, part)
        else:
            with urlopen(RUNTIME["source"], timeout=120) as response, part.open("wb") as stream:
                shutil.copyfileobj(response, stream)
        if sha256(part.read_bytes()).hexdigest() != RUNTIME["sha256"]:
            raise ValueError("Unexpected llama.cpp source digest")
        part.replace(dest)
    return dest


def build():
    source = archive()
    args = ["cmake", "-S", str(ROOT / "tools/help-runtime"), "-B", str(BUILD), "-G", "Ninja",
            "-DCMAKE_BUILD_TYPE=Release", f"-DOVP_LLAMA_ARCHIVE={source.as_posix()}"]
    if os.environ.get("MSYSTEM") == "UCRT64":
        args += ["-DCMAKE_C_COMPILER=gcc", "-DCMAKE_CXX_COMPILER=g++"]
    subprocess.run(args, check=True)
    jobs = os.environ.get("CMAKE_BUILD_PARALLEL_LEVEL") or str(min(os.cpu_count() or 2, 6))
    subprocess.run(["cmake", "--build", str(BUILD), "--target", "ovp-help-model",
                    "--parallel", jobs], check=True)
    return BUILD / BINARY


def verify(bin_dir, docs, name=BINARY):
    check_source_notices()
    helper = bin_dir / name
    if helper.is_symlink() or not helper.is_file() or not os.access(helper, os.X_OK):
        raise ValueError(f"Missing executable help helper: {helper}")
    for filename in FILES:
        path = docs / "licenses/ask-studio" / filename
        if path.is_symlink() or not path.is_file() or path.read_bytes() != (NOTICES / filename).read_bytes():
            raise ValueError(f"Missing or stale help notice: {filename}")
    reject_weights(docs)


def reject_weights(directory):
    if any(".gguf" in path.name.lower() for path in directory.rglob("*")):
        raise ValueError("Do not bundle separately licensed model files")


def install(bin_dir, docs):
    check_source_notices()
    binary = build()
    target = bin_dir / BINARY
    shutil.copy2(binary, target)
    destination = docs / "licenses/ask-studio"
    destination.mkdir(parents=True, exist_ok=True)
    for filename in FILES:
        shutil.copyfile(NOTICES / filename, destination / filename)
    verify(bin_dir, docs)
    if bin_dir != docs:
        reject_weights(bin_dir)
    # Start the packaged executable without a model. Empty input must be
    # rejected before initializing any inference or touching the network.
    result = subprocess.run([target.resolve()], input=b"", timeout=15)
    if result.returncode != 2:
        raise ValueError(f"Unexpected help helper exit status: {result.returncode}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--install", nargs=2, type=Path, metavar=("BIN_DIR", "DOC_DIR"))
    args = parser.parse_args()
    if args.install:
        install(*args.install)
    else:
        check_source_notices()
        print(build())
