#!/usr/bin/env python3
"""Exercise one narrow, silent single-clip MLT adapter at the supplied fixture rates."""
import json
import platform
from fractions import Fraction as F
from hashlib import sha256
from pathlib import Path
from tempfile import TemporaryDirectory
from check_frames import ROOT, MEDIA, RATE, CUTS, require, run, verify


def fixture_states():
    # Independent of project schema and edit implementation.
    require(sha256(MEDIA.read_bytes()).hexdigest() ==
            "1cf298cebc3f55de73df10af03c8dea1c16941c63aa375fb352670f8f53aa9f5",
            "Bundled media changed")
    for revision, length in enumerate(CUTS):
        yield revision, length, F(1)


def render(output, first, length, image_format):
    run(["melt", "-silent", "-profile", str(ROOT / "mlt-profile"),
         f"avformat:{MEDIA}", f"in={first}", f"out={first + length - 1}",
         "-consumer", f"avformat:{output}", "f=mov", "vcodec=png", "pix_fmt=rgb24",
         f"mlt_image_format={image_format}", "real_time=-1", "an=1",
         "video_track_timescale=24000", "movie_timescale=24000"])


def main():
    report = {"host": f"{platform.system()} {platform.machine()}",
              "python": platform.python_version(), "mlt": run(["melt", "-version"]).decode().splitlines()[0],
              "ffmpeg": run(["ffmpeg", "-version"]).decode().splitlines()[0], "cuts": []}
    with TemporaryDirectory() as directory:
        for revision, length, source_in in fixture_states():
            require(length == CUTS[revision], "Wrong number of output frames")
            first = int(source_in * RATE)
            path = Path(directory) / f"mlt-{length}.mov"
            render(path, first, length, "rgb")
            report["cuts"].append({"revision": revision, "mltIn": first, "mltOut": first + length - 1,
                                  **verify(path, length)})
        # Probe an easily confused option. The result may vary by MLT release.
        probe = Path(directory) / "probe.mov"
        render(probe, 23, 96, "rgb24")
        try:
            verify(probe, 96)
            report["rgb24OptionProbe"] = "Exact RGB also passed with mlt_image_format=rgb24"
        except ValueError as exc:
            verify(probe, 96, pixel_exact=False)
            report["rgb24OptionProbe"] = f"All IDs and PTS correct, but {exc}"
    report["status"] = "PASS"
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
