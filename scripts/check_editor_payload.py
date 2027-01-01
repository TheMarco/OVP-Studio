"""The optional model and its inference runtime belong only in Neural Hub."""
from pathlib import Path
import sys


def verify(root):
    if not root.is_dir():
        raise ValueError(f"Missing editor payload: {root}")
    for path in root.rglob("*"):
        name = path.name.lower()
        if ".gguf" in name:
            raise ValueError("Do not bundle separately licensed model files")
        if name.removesuffix(".exe") in ("neural-help-model", "ovp-help-model"):
            raise ValueError(f"Unexpected inference helper in Studio: {path}")


if __name__ == "__main__":
    verify(Path(sys.argv[1]))
