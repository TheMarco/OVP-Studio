"""Write versioned source references for the bundled UCRT64 executables and DLLs."""
import argparse
import hashlib
from pathlib import Path
import re
import urllib.request

BASE = "https://repo.msys2.org/mingw/sources/"
CODECS = {"ffmpeg", "x264", "x265"}
# Exact MSYS2 source packages, including each release's distribution patches.
# The corresponding Windows builds can be packaged without a repository lookup.
SOURCE_SHA256 = {
    "mingw-w64-ffmpeg-9.1-4.src.tar.zst": "310bf499df2fd9d9ee2c7fc9f9e02ebdbd30503024c7df39ae7e9598e5ead56f",
    "mingw-w64-x264-0.165.r3222.b35605a-3.src.tar.zst": "6a4d3620201074edec84681aeb25ffa1eceaa9451f7347ca1448f532634eed55",
    "mingw-w64-x265-4.4-1.src.tar.zst": "98c99d4f06a5a40c92d9831dfcd06c1972ba2609c3358a2d184715f0a92e78da",
}


def source_record(owner, fetch=urllib.request.urlopen):
    package, version = owner.split()
    name = package.removeprefix("mingw-w64-ucrt-x86_64-")
    base = "mingw-w64-" + name
    lines = [owner, "https://packages.msys2.org/base/" + base]
    if name not in CODECS:
        return lines
    release = version.split(":")[-1]
    if not re.fullmatch(r"[A-Za-z0-9_.+]+-[0-9.]+", release):
        raise ValueError(f"Invalid MSYS2 version for {package}: {version}")
    filename = f"{base}-{release}.src.tar.zst"
    url = BASE + filename
    checksum = SOURCE_SHA256.get(filename)
    if checksum is None:
        # MSYS2 is rolling. Never reuse a digest across package revisions.
        checksum = archive_digest(url, fetch)
    return [*lines, url, f"SHA256 {checksum}", "Signature " + url + ".sig"]


def archive_digest(url, fetch):
    digest = hashlib.sha256()
    try:
        with fetch(url, timeout=90) as stream:
            # The source package contains both the precise PKGBUILD and the
            # upstream source, including the VCS checkout for x264.
            magic = stream.read(4)
            if magic != bytes.fromhex("28b52ffd"):
                raise ValueError("Expected a zstd source package")
            digest.update(magic)
            for block in iter(lambda: stream.read(1024 * 1024), b""):
                digest.update(block)
    except (OSError, ValueError) as exc:
        raise RuntimeError(f"Unpinned MSYS2 source unavailable at {url}. "
                           "Retry online or verify this exact archive and add its SHA256 to SOURCE_SHA256.") from exc
    return digest.hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--owners", type=Path, required=True)
    parser.add_argument("--runtime-out", type=Path, required=True)
    parser.add_argument("--ffmpeg-pkg", required=True)
    parser.add_argument("--ffmpeg-out", type=Path, required=True)
    args = parser.parse_args()
    packages = {line.strip() for line in args.owners.read_text(encoding="utf-8").splitlines() if line.strip()}
    if args.ffmpeg_pkg not in packages:
        parser.error("FFmpeg is missing from the packaged runtime inventory")
    records = {owner: "\n".join(source_record(owner)) for owner in sorted(packages)}
    instructions = ("MSYS2 UCRT64 runtime sources\n"
                    "Verify the archive and its detached MSYS2 signature. Extract and run "
                    "makepkg-mingw -sCLf from the directory containing PKGBUILD.\n\n")
    args.runtime_out.write_text(instructions + "\n\n".join(records.values()) + "\n", encoding="utf-8")
    args.ffmpeg_out.write_text(records[args.ffmpeg_pkg] + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
