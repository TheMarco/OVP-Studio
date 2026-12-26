#!/usr/bin/env python3
"""Independent two-picture OVP v4 reference, SDR transfer vectors, and installed adapter probes."""
from pathlib import Path
import json, math, platform, subprocess, tempfile, hashlib, argparse, shutil
from fractions import Fraction

W, H, FPS, FRAMES = 128, 32, 24, 8
A = [(28, 78, 142, 255), (120, 19, 64, 96), (250, 0, 255, 0), (88, 30, 155, 204)]
B = [(230, 190, 75, 255), (16, 206, 150, 192), (55, 173, 105, 255), (234, 0, 120, 0)]
LIMIT = 1


def command(args, data=None):
    r = subprocess.run(args, input=data, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=60)
    if r.returncode:
        raise RuntimeError(r.stderr.decode(errors='replace')[-800:])
    return r.stdout


# Exact SDR transfer registry formulas (v4 §3.1 / §3.8).
def srgb_decode(x):
    return x / 12.92 if x <= 0.04045 else ((x + 0.055) / 1.055) ** 2.4


def srgb_encode(x):
    x = min(1.0, max(0.0, x))
    return 12.92 * x if x <= 0.0031308 else 1.055 * (x ** (1.0 / 2.4)) - 0.055


def bt1886_decode(x):
    return min(1.0, max(0.0, x)) ** 2.4


def bt1886_encode(x):
    return min(1.0, max(0.0, x)) ** (1.0 / 2.4)


def rec709_oetf(x):
    x = min(1.0, max(0.0, x))
    return 4.5 * x if x < 0.018 else 1.099 * (x ** 0.45) - 0.099


def rec709_inverse_oetf(x):
    x = min(1.0, max(0.0, x))
    return x / 4.5 if x < 0.081 else ((x + 0.099) / 1.099) ** (1.0 / 0.45)


def linear(x):
    return srgb_decode(x / 255.0)


def encode(x):
    return srgb_encode(x)


def quant(x):
    return min(255, max(0, math.floor(255 * x + 0.5)))


def transfer_vectors():
    """Exact reference codes at key linear values so Metal/wgpu shaders cannot confuse sRGB,
    Rec.709 scene OETF, and BT.1886 display EOTF."""
    samples = [0.0, 0.01, 0.05, 0.18, 0.5, 1.0]
    rows = []
    for lin in samples:
        rows.append({
            'linear': lin,
            'srgb8': quant(srgb_encode(lin)),
            'rec709Scene8': quant(rec709_oetf(lin)),
            'bt1886Display8': quant(bt1886_encode(lin)),
        })
    return {
        'profiles': {
            'srgb/rgb/full': {'nclc': '1-13-0', 'decode': 'srgb_eotf', 'encode': 'srgb_oetf'},
            'bt709/rgb/full': {'nclc': '1-1-0', 'decode': 'bt1886_or_rec709_declared', 'encode': 'rec709_oetf'},
            'bt709/yuv/limited': {'nclc': '1-1-1', 'decode': 'bt1886_display_2.4', 'encode': 'rec709_oetf'},
        },
        'midGrayDivergenceNote': 'At linear 0.18, sRGB=118, Rec.709 OETF=104, BT.1886=125 (up to 21 codes apart).',
        'samples': rows,
    }


def reference(i, a, b, *, phase=0.5, premultiply=True, encoded=False, ev=1):
    w = (i + phase) / FRAMES
    aa, ab = a[3] / 255, b[3] / 255
    alpha = (1 - w) * aa + w * ab
    p, q = ((1 - w) * aa, w * ab) if premultiply else (1 - w, w)
    rgb = []
    for ca, cb in zip(a[:3], b[:3]):
        x, y = linear(ca) * (2 ** ev), linear(cb)
        if encoded:
            x, y = encode(x), encode(y)
        v = (p * x + q * y) / (alpha if premultiply else 1) if alpha else 0
        rgb.append(quant(v if encoded else encode(v)))
    return rgb + [quant(alpha)]


def expected(**opts):
    return [[reference(i, a, b, **opts) for a, b in zip(A, B)] for i in range(FRAMES)]


def movie(d, name, patches):
    path = d / (name + '.mov')
    row = b''.join(bytes(p) * (W // len(patches)) for p in patches)
    command(['ffmpeg', '-loglevel', 'error', '-f', 'rawvideo', '-pix_fmt', 'rgba', '-s', f'{W}x{H}',
             '-r', str(FPS), '-i', '-', '-an', '-vcodec', 'png', '-pix_fmt', 'rgba',
             '-color_primaries', 'bt709', '-color_trc', 'iec61966-2-1', '-colorspace', 'rgb',
             '-color_range', 'pc', '-video_track_timescale', str(FPS), str(path)], row * H * FRAMES)
    return path


def ffmpeg(a, b, path):
    # Transfer decoding (sRGB), exposure (+1 EV on A), and alpha association in float.
    def prep(n, gain):
        def channel(c):
            x = f'{c}(X,Y)'
            return f"{c}='if(lte({x},0.04045),{x}/12.92,pow(({x}+0.055)/1.055,2.4))*{gain}*alpha(X,Y)'"
        eq = ':'.join(channel(c) for c in 'rgb')
        return f"[{n}:v]format=gbrapf32le,geq={eq}:a='alpha(X,Y)':i=nearest[l{n}];"

    def out(c):
        x = f'({c}(X,Y)/max(alpha(X,Y),0.000001))'
        return f"{c}='if(lte({x},0.0031308),12.92*{x},1.055*pow({x},1/2.4)-0.055)'"

    graph = prep(0, 2) + prep(1, 1) + f"[l0][l1]blend=all_expr='A+(B-A)*(T*{FPS}+0.5)/{FRAMES}',geq="
    graph += ':'.join(out(c) for c in 'rgb') + ":a='alpha(X,Y)':i=nearest,format=rgba[v]"
    command(['ffmpeg', '-loglevel', 'error', '-filter_complex_threads', '1', '-i', str(a), '-i', str(b),
             '-filter_complex', graph, '-map', '[v]', '-an', '-c:v', 'png', '-pix_fmt', 'rgba',
             '-color_primaries', 'bt709', '-color_trc', 'iec61966-2-1', '-colorspace', 'rgb',
             '-color_range', 'pc', '-video_track_timescale', str(FPS), str(path)])


def mlt(a, b, path):
    profile = path.parent / 'profile'
    profile.write_text(f"""description=OVP RGBA
frame_rate_num={FPS}
frame_rate_den=1
width={W}
height={H}
progressive=1
sample_aspect_num=1
sample_aspect_den=1
display_aspect_num=4
display_aspect_den=1
colorspace=709
""")
    command(['melt', '-silent', '-profile', str(profile), f'avformat:{a}', f'out={FRAMES - 1}',
             '-filter', 'avfilter.exposure', 'av.exposure=1.0', '-track', f'avformat:{b}', f'out={FRAMES - 1}',
             '-transition', 'luma', 'a_track=0', 'b_track=1', 'in=0', f'out={FRAMES - 1}', 'progressive=1',
             '-consumer', f'avformat:{path}', 'f=mov', 'vcodec=png', 'pix_fmt=rgba', 'mlt_image_format=rgba',
             'real_time=-1', 'an=1', f'video_track_timescale={FPS}', f'movie_timescale={FPS}'])


def decode(path):
    meta = json.loads(command(['ffprobe', '-loglevel', 'error', '-select_streams', 'v:0', '-show_entries',
                               'stream=width,height,time_base:frame=pts', '-of', 'json', str(path)]))
    stream = meta['streams'][0]
    if (stream['width'], stream['height']) != (W, H):
        raise ValueError('Unexpected dimensions')
    pts = [f['pts'] * Fraction(stream['time_base']) for f in meta['frames']]
    if pts != [Fraction(i, FPS) for i in range(FRAMES)]:
        raise ValueError('Incorrect PTS or count')
    data = command(['ffmpeg', '-loglevel', 'error', '-i', str(path), '-map', '0:v:0', '-fps_mode', 'passthrough',
                    '-pix_fmt', 'rgba', '-f', 'rawvideo', '-'])
    if len(data) != W * H * FRAMES * 4:
        raise ValueError('Incorrect byte count')
    return data


def compare(data, ref):
    per_patch = [0] * len(A)
    per_frame = [0] * FRAMES
    channels = [0] * 4
    first = None
    bad = 0
    for i in range(FRAMES):
        for y in range(H):
            for x in range(W):
                patch = x // 32
                if not 4 <= x % 32 < 28 or not 4 <= y < 28:
                    continue
                off = ((i * H + y) * W + x) * 4
                pixel = list(data[off:off + 4])
                want = ref[i][patch]
                errs = [abs(v - t) for v, t in zip(pixel, want)]
                error = max(errs)
                if error > LIMIT:
                    bad += 1
                    if first is None:
                        first = dict(frame=i, x=x, y=y, expected=want, observed=pixel)
                per_patch[patch] = max(per_patch[patch], error)
                per_frame[i] = max(per_frame[i], error)
                channels = [max(a, b) for a, b in zip(channels, errs)]
    return dict(matches=not bad, badPixels=bad, firstMismatch=first, maxErrorByChannelRGBA=channels,
                maxErrorByPatch=per_patch, maxErrorByFrame=per_frame, rgbaSha256=hashlib.sha256(data).hexdigest())


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('--require', choices=['ffmpeg', 'mlt', 'both'], default='ffmpeg')
    group = ap.add_mutually_exclusive_group()
    group.add_argument('--emit', type=Path, help='Save inputs and successful probe movies in a new directory')
    group.add_argument('--check', type=Path, help='Verify a candidate movie instead of running both probes')
    group.add_argument('--transfer-vectors', action='store_true', help='Emit SDR transfer reference table only')
    args = ap.parse_args()
    if args.transfer_vectors:
        print(json.dumps(transfer_vectors(), indent=2))
        return 0
    ref = expected()
    if args.check:
        result = compare(decode(args.check), ref)
        print(json.dumps(result, indent=2))
        return 0 if result['matches'] else 1
    negative = {}
    for key, opts in [('startOfFrame', dict(phase=0)), ('straightAlpha', dict(premultiply=False)),
                      ('encodedBlend', dict(encoded=True)), ('noExposure', dict(ev=0))]:
        wrong = expected(**opts)
        largest = max(abs(actual - expected_value) for i, row in enumerate(wrong) for j, patch in enumerate(row)
                      for actual, expected_value in zip(patch, ref[i][j]))
        if largest <= LIMIT:
            raise ValueError('Ineffective negative control')
        negative[key] = largest
    report = dict(
        host=f'{platform.system()} {platform.machine()}', python=platform.python_version(),
        ffmpegVersion=command(['ffmpeg', '-version']).decode().splitlines()[0],
        sceneProfile='srgb/rgb/full', inputA=A, inputB=B,
        weights=[(i + 0.5) / FRAMES for i in range(FRAMES)],
        expectedRGBA=ref, tolerance=LIMIT, testedPixels=FRAMES * len(A) * 24 * 24,
        negativeControlMaxErrors=negative, transferVectors=transfer_vectors(),
    )
    with tempfile.TemporaryDirectory() as tmp:
        d = Path(tmp)
        a, b = movie(d, 'a', A), movie(d, 'b', B)
        for path, patches in [(a, A), (b, B)]:
            if decode(path) != b''.join(bytes(p) * 32 for p in patches) * H * FRAMES:
                raise ValueError('Source changed')
        for key, backend in [('ffmpeg', ffmpeg), ('mlt', mlt)]:
            path = d / (key + '.mov')
            try:
                if key == 'mlt':
                    report['mltVersion'] = command(['melt', '-version']).decode().splitlines()[0]
                backend(a, b, path)
                report[key] = compare(decode(path), ref)
            except (OSError, RuntimeError, ValueError, subprocess.TimeoutExpired) as e:
                report[key] = dict(matches=False, error=str(e).replace(str(d), '[temporary]'))
        if args.emit:
            args.emit.mkdir(parents=True, exist_ok=False)
            for name in ['a', 'b', 'ffmpeg', 'mlt']:
                p = d / (name + '.mov')
                if name in ['a', 'b'] or 'badPixels' in report[name]:
                    shutil.copyfile(p, args.emit / p.name)
    print(json.dumps(report, indent=2))
    return 0 if all(report[k]['matches'] for k in ['ffmpeg', 'mlt'] if args.require in [k, 'both']) else 1


if __name__ == '__main__':
    raise SystemExit(main())
