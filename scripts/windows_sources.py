"""Write per-file source references for the shipped UCRT64 runtime."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import shutil
import urllib.request

ROOT = Path(__file__).resolve().parents[1]
LICENSES = ROOT / "licenses"
BASE = "https://repo.msys2.org/mingw/sources/"
CODECS = {"mingw-w64-ffmpeg", "mingw-w64-x264", "mingw-w64-x265"}
SOURCE_SHA256 = json.loads((LICENSES / "windows/sources.json").read_text())
LOADER = "WebView2Loader.dll"
LOADER_VERSION = "1.0.3800.47"
LOADER_SHA256 = "86545b66cdb0603bc26b626fb9ad610cb6e71f28d468f5ea66df23b03dda96d5"
LOADER_NOTICE_SHA256 = "9995174528dba139ca753d02d8667dbec49f65ab17e65c643a914f2b58cfb4a2"


def installed_package(db, owner):
    # Binary packages such as libx264 and libstdc++ can share a source
    # package with other outputs. Use installed metadata, never a rolling
    # repository query or a guessed base derived from the DLL's name.
    package, version = owner.split()
    if not re.fullmatch(r"mingw-w64-ucrt-x86_64-[\w.+-]+", package) or not re.fullmatch(
            r"[\w.:+~-]+", version):
        raise ValueError(f"Invalid package owner: {owner}")
    desc = (db / f"{package}-{version}" / "desc").read_text(encoding="utf-8")
    fields = {lines[0]: lines[1:] for section in desc.split("\n\n")
              if (lines := section.strip().splitlines())}
    if fields.get("%NAME%") != [package] or fields.get("%VERSION%") != [version]:
        raise ValueError(f"Installed metadata disagrees with {owner}")
    if len(fields.get("%BASE%", [])) != 1:
        raise ValueError(f"Missing source package base for {owner}")
    return fields["%BASE%"][0], fields.get("%LICENSE%", [])


def archive_digest(url, fetch):
    digest = hashlib.sha256()
    try:
        with fetch(url, timeout=90) as stream:
            magic = stream.read(4)
            if magic != bytes.fromhex("28b52ffd"):
                raise ValueError("Expected a zstd source package")
            digest.update(magic)
            for block in iter(lambda: stream.read(1024 * 1024), b""):
                digest.update(block)
    except (OSError, ValueError) as exc:
        raise RuntimeError(f"Unpinned MSYS2 source unavailable at {url}. "
                           "Retry online or verify this exact archive and add its SHA256 to sources.json.") from exc
    return digest.hexdigest()


def source_record(owner, base, fetch=urllib.request.urlopen):
    package, version = owner.split()
    release = version.split(":")[-1]
    if not re.fullmatch(r"mingw-w64-[\w.+-]+", base) or not re.fullmatch(
            r"[\w.+~-]+-[0-9.]+", release):
        raise ValueError(f"Invalid MSYS2 source for {package}: {base} {version}")
    filename = f"{base}-{release}.src.tar.zst"
    url = BASE + filename
    lines = [owner, "https://packages.msys2.org/base/" + base, url]
    checksum = SOURCE_SHA256.get(filename)
    if not checksum and base in CODECS:
        checksum = archive_digest(url, fetch)
    if checksum:
        lines.append(f"SHA256 {checksum}")
    return [*lines, "Signature " + url + ".sig"]


def file_hash(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def include_loader(root):
    if file_hash(root / LOADER) != LOADER_SHA256:
        raise ValueError("WebView2 loader changed. Review its SDK license and hash before shipping.")
    notice = LICENSES / "WebView2Loader.txt"
    if file_hash(notice) != LOADER_NOTICE_SHA256:
        raise ValueError("Unexpected WebView2 SDK license text")
    shutil.copyfile(notice, root / notice.name)
    return dict(file=LOADER, sha256=LOADER_SHA256, package="Microsoft.Web.WebView2",
                version=LOADER_VERSION, notice=notice.name,
                source=f"https://www.nuget.org/packages/Microsoft.Web.WebView2/{LOADER_VERSION}/License")


def package_runtime(root, db, owners):
    loader = include_loader(root)
    records = {}
    files = [loader]
    expected = {p.name for p in root.iterdir() if p.suffix.lower() == ".dll" or
                p.name.lower() in ("ffmpeg.exe", "ffprobe.exe")} - {LOADER}
    if set(owners) != expected or not {"ffmpeg.exe", "ffprobe.exe"} <= expected:
        raise ValueError(f"Missing or unexpected runtime owners: {sorted(expected ^ set(owners))}")
    for filename, owner in sorted(owners.items()):
        if owner not in records:
            base, licenses = installed_package(db, owner)
            records[owner] = (base, licenses, source_record(owner, base))
        base, licenses, lines = records[owner]
        package, version = owner.split()
        files.append(dict(file=filename, sha256=file_hash(root / filename),
                          package=package, version=version, base=base,
                          licenses=licenses, source=lines[2]))
    ffmpeg = records[owners["ffmpeg.exe"]]
    if ffmpeg[0] != "mingw-w64-ffmpeg" or owners["ffprobe.exe"] != owners["ffmpeg.exe"]:
        raise ValueError("FFmpeg and FFprobe must come from the same FFmpeg package")
    write_sources(root, [records[k][2] for k in sorted(records)], ffmpeg[2], files)


def write_sources(root, sources, ffmpeg, files):
    shutil.copyfile(LICENSES / "windows/RuntimeNotices.txt", root / "RuntimeNotices.txt")
    instructions = ("MSYS2 UCRT64 runtime sources\n"
                    "See RuntimeFiles.json for the file-to-package mapping. Verify each archive and "
                    "its detached MSYS2 signature. Extract and run makepkg-mingw -sCLf from the "
                    "directory containing PKGBUILD.\n\n")
    (root / "Runtime-sources.txt").write_text(
        instructions + "\n\n".join("\n".join(record) for record in sources) + "\n", encoding="utf-8")
    (root / "FFmpeg-source.txt").write_text("\n".join(ffmpeg) + "\n", encoding="utf-8")
    (root / "RuntimeFiles.json").write_text(json.dumps(files, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--owners", type=Path, required=True)
    parser.add_argument("--db", type=Path, required=True)
    parser.add_argument("--root", type=Path, required=True)
    args = parser.parse_args()
    owners = {}
    for line in args.owners.read_text(encoding="utf-8").splitlines():
        filename, owner = line.split("\t")
        if filename in owners:
            parser.error(f"Duplicate owner for {filename}")
        owners[filename] = owner
    package_runtime(args.root, args.db, owners)
