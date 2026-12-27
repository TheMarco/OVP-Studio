"""Provision optional local analysis for OVP. Run once with Python 3.10–3.13."""
from pathlib import Path
import argparse
import hashlib
import os
import subprocess
import sys
import tempfile
import urllib.request
import venv

MODELS = {
    "u2net_human_seg.onnx": (
        "https://github.com/danielgatis/rembg/releases/download/v0.0.0/u2net_human_seg.onnx",
        "01eb6a29a5c4d8edb30b56adad9bb3a2a0535338e480724a213e0acfd2d1c73c"),
    "depth.onnx": (
        "https://huggingface.co/onnx-community/depth-anything-v2-small/resolve/4472b7362082ad9968fee890ca0f1e5aca36b93d/onnx/model.onnx",
        "afb6a5c28f3b6bf1618c6e43f02073ef9dfdc70e937502d51603e57b0a1df10c")
}

def install(root, tracking_only):
    python = root / ("Scripts/python.exe" if os.name == "nt" else "bin/python")
    if not python.exists():
        venv.create(root, with_pip=True)
    lock = Path(__file__).with_name("vision-tracking.lock" if tracking_only else "vision.lock")
    subprocess.run([python, "-I", "-m", "pip", "install", "--only-binary=:all:",
                    "--require-hashes", "-r", str(lock)], check=True)
    if tracking_only:
        return
    for name,(url,digest) in MODELS.items():
        target = root/name
        if target.is_file() and hashlib.sha256(target.read_bytes()).hexdigest() == digest:
            continue
        print("Downloading",name,flush=True)
        with tempfile.TemporaryDirectory(dir=root) as staging:
            dest = Path(staging)/name
            urllib.request.urlretrieve(url,dest)
            if hashlib.sha256(dest.read_bytes()).hexdigest() != digest:
                raise ValueError("Unexpected model digest for " + name)
            dest.replace(target)

if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tracking-only",action="store_true")
    parser.add_argument("--root",type=Path,default=Path.home()/".ovp-studio"/"vision")
    args=parser.parse_args()
    if not (3,10)<=sys.version_info[:2]<=(3,13):
        sys.exit("Use Python 3.10 through 3.13 for the optional vision environment.")
    install(args.root,args.tracking_only)
    print("OVP local vision is ready.")
