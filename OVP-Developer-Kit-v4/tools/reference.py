"""Executable OVP v4 conformance model. In-memory, single writer. Never opens project media."""
from copy import deepcopy as clone
from fractions import Fraction as F
import json, math
from digest import digest, now
from pathlib import Path
from jsonschema import Draft202012Validator
from functools import lru_cache

ROOT = Path(__file__).resolve().parents[1]
MAX = 9007199254740991


class Failure(Exception):
    def __init__(self, code, path=''):
        self.code = code
        self.path = path
        super().__init__(code + (' ' + path if path else ''))


def require(ok, code, path=''):
    if not ok:
        raise Failure(code, path)


def pairs(items):
    result = {}
    for k, v in items:
        require(k not in result, 'DUPLICATE_KEY', k)
        result[k] = v
    return result


def safe_number(value):
    if value.lstrip('-').isdigit():
        require(len(value) <= 17 and abs(int(value)) <= MAX, 'NUMBER_RANGE')
        return int(value)
    x = float(value)
    require(math.isfinite(x) and (not x.is_integer() or abs(x) <= MAX), 'NUMBER_RANGE')
    return int(x) if x.is_integer() else x


def parse(s):
    return json.loads(s, object_pairs_hook=pairs, parse_float=safe_number,
                      parse_int=safe_number, parse_constant=safe_number)


def read(file):
    return parse(Path(file).read_text())


def shape(name, obj):
    errors = validator(name).iter_errors(obj)
    first = next(errors, None)
    if first:
        raise Failure('SCHEMA_INVALID', first.json_path + ' ' + first.message[:150])


@lru_cache
def validator(name):
    schema = read(ROOT / 'schemas' / (name + '.schema.json'))
    Draft202012Validator.check_schema(schema)
    return Draft202012Validator(schema)


def rat(v):
    require(math.gcd(v['n'], v['d']) == 1, 'NONCANONICAL_RATIONAL')
    return F(v['n'], v['d'])


def pair(n):
    require(n >= 0 and n.numerator <= MAX and n.denominator <= MAX, 'SOURCE_OUT_OF_RANGE')
    return dict(n=n.numerator, d=n.denominator)


def key(d, k):
    require(k in d, 'NOT_FOUND', str(k))
    return d[k]


def put(d, k, v):
    require(k not in d, 'ID_REUSE', k)
    d[k] = clone(v)


def remove(d, k):
    key(d, k)
    del d[k]


def perm(a, d):
    require(len(a) == len(d) and set(a) == set(d), 'INVALID_ORDER')


def rate(s, c):
    return F(48000) if key(s['tracks'], c['trackId'])['kind'] == 'audio' else rat(s['fps'])


def end(c):
    return c['start'] + c['length']


def duration(s):
    # In seconds. Audio may end between two picture boundaries.
    return max((F(end(c)) / rate(s, c) for c in s['clips'].values()), default=F(0))


def frame_sample(f, fps):
    return (f * 48000 * fps.denominator) // fps.numerator


def sid(c):
    return c['source']['kind']


def handle(s, c, offset):
    if sid(c) in ('text', 'placeholder'):
        return F(0)
    return rat(c['sourceIn']) + F(offset) / rate(s, c) * rat(c['speed'])


def assert_dag(edges, depth):
    seen = {}

    def walk(node, stack):
        require(node not in stack and len(stack) < depth, 'CYCLE_OR_DEPTH', node)
        if node not in seen:
            seen[node] = 1 + max((walk(n, stack + [node]) for n in key(edges, node)), default=0)
        require(len(stack) + seen[node] <= depth, 'CYCLE_OR_DEPTH', node)
        return seen[node]

    for node in edges:
        walk(node, [])


def sample(keys, x):
    if x < keys[0]['at']:
        return keys[0]['value'], 'hold'
    for a, b in zip(keys, keys[1:]):
        if x < b['at']:
            if a['toNext'] == 'hold':
                return a['value'], 'hold'
            t = (x - a['at']) / (b['at'] - a['at'])
            return a['value'] * (1 - t) + b['value'] * t, 'linear'
    return keys[-1]['value'], 'hold'


def _eval_param(v, x):
    return sample(v['keys'], x)[0] if isinstance(v, dict) else v


def _check_crop_pair(a, b, cid):
    pts = {0}
    for v in (a, b):
        if isinstance(v, dict):
            for k in v['keys']:
                pts.add(k['at'])
                pts.add(k['at'] - 1)
    for t in pts:
        require(_eval_param(a, t) + _eval_param(b, t) < 1.0, 'INVALID_CURVE', cid)


def check(p):
    shape('project', p)
    require(not p['requiredFeatures'], 'UNSUPPORTED_FEATURE')
    key(p['sequences'], p['mainSequenceId'])
    parents = {}
    for aid, a in p['assets'].items():
        parents[aid] = a['provenance']['parents']
        indices = []
        for st in a['streams'].values():
            if st['kind'] != 'still':
                indices.append(st['index'])
                rat(st['timeBase'])
                dur = rat(st['duration'])
                if 'startOffset' in st:
                    rat(st['startOffset'])
                if st['kind'] == 'video':
                    rat(st['nominalFps'])
                    require(st['cadence'] == 'cfr' or 'indexHash' in st, 'MISSING_INDEX')
                elif st['kind'] == 'audio' and 'sampleCount' in st:
                    require(F(st['sampleCount'], st['sampleRate']) == dur, 'INVALID_INPUT', aid)
        require(len(indices) == len(set(indices)), 'DUPLICATE_STREAM', aid)
    assert_dag(parents, 64)
    deps = {}
    for seq, s in p['sequences'].items():
        fps = rat(s['fps'])
        perm(s['trackOrder'], s['tracks'])
        deps[seq] = []
        for t in s['tracks'].values():
            require(('mix' in t) == (t['kind'] == 'audio'), 'INVALID_MIX')
        lanes = {t: [] for t in s['tracks']}
        coverage = {}
        for cid, c in s['clips'].items():
            k = key(s['tracks'], c['trackId'])['kind']
            require(end(c) <= MAX, 'NUMBER_RANGE', cid)
            lanes[c['trackId']].append((c['start'], end(c), cid))
            perm(c['effectOrder'], c['effects'])
            for fx in c['effects'].values():
                require('packageHash' not in fx, 'EFFECT_UNAVAILABLE')
                require((k == 'audio') == fx['type'].startswith('audio.'), 'EFFECT_TARGET')
                for v in fx['params'].values():
                    if isinstance(v, dict):
                        points = [x['at'] for x in v['keys']]
                        require(points == sorted(set(points)), 'INVALID_CURVE', cid)
                if fx['type'] == 'core.crop':
                    _check_crop_pair(fx['params']['left'], fx['params']['right'], cid)
                    _check_crop_pair(fx['params']['top'], fx['params']['bottom'], cid)
            require(sum(c.get('fades', {}).values()) <= c['length'], 'INVALID_FADE')
            source = c['source']
            origin = rat(c['sourceIn'])
            speed = rat(c['speed'])
            if sid(c) == 'asset':
                a = key(p['assets'], source['assetId'])
                st = key(a['streams'], source['streamId'])
                require((k == 'video' and st['kind'] in ['video', 'still']) or
                        (k == 'audio' and st['kind'] == 'audio'), 'STREAM_TYPE', cid)
                if st['kind'] == 'still':
                    bounds = None
                else:
                    lo = rat(st['startOffset']) if 'startOffset' in st else F(0)
                    bounds = (lo, lo + rat(st['duration']))
            elif sid(c) == 'placeholder':
                require(source['mediaKind'] == k, 'STREAM_TYPE')
                bounds = None
            elif sid(c) == 'sequence':
                child = key(p['sequences'], source['sequenceId'])
                require(k != 'caption' and fps == rat(child['fps']) and speed == 1, 'NESTED_RATE')
                deps[seq].append(source['sequenceId'])
                bounds = (F(0), duration(child))
            else:
                require(k != 'audio', 'STREAM_TYPE')
                key(p['styles'], source['styleId'])
                bounds = None
            if bounds is None:
                require(origin == 0 and speed == 1, 'STATIC_TIME')
            else:
                lo, hi = bounds
                require(origin >= lo and handle(s, c, c['length']) <= hi, 'SOURCE_OUT_OF_RANGE', cid)
            coverage[cid] = bounds
        for lane in lanes.values():
            lane.sort()
            for a, b in zip(lane, lane[1:]):
                require(a[1] <= b[0], 'OVERLAP', b[2])
        spans = {t: [] for t in lanes}
        for tid, x in s['transitions'].items():
            a, b = [key(s['clips'], x[f]) for f in ('left', 'right')]
            pre, post = x['before'], x['after']
            require(a['trackId'] == b['trackId'] and end(a) == b['start'] and
                    pre <= a['length'] and post <= b['length'], 'INVALID_TRANSITION', tid)
            kind = s['tracks'][a['trackId']]['kind']
            require((x['kind'], kind) in [('dissolve', 'video'), ('equalPower', 'audio')],
                    'INVALID_TRANSITION', tid)
            if coverage[x['left']] is not None:
                require(handle(s, a, a['length'] + post) <= coverage[x['left']][1], 'NO_HANDLES', tid)
            if coverage[x['right']] is not None:
                require(handle(s, b, -pre) >= coverage[x['right']][0], 'NO_HANDLES', tid)
            spans[a['trackId']].append((end(a) - pre, end(a) + post))
        for lane in spans.values():
            lane.sort()
            for a, b in zip(lane, lane[1:]):
                require(a[1] <= b[0], 'TRANSITION_OVERLAP')
        for m in s['markers'].values():
            require(m['frame'] + m['length'] <= MAX, 'NUMBER_RANGE')
    assert_dag(deps, 16)
    return p


def unlocked(s, t):
    tr = key(s['tracks'], t)
    require(not tr['locked'], 'TRACK_LOCKED', t)
    return tr


def shift(s, t, at, delta, ignore):
    for cid, c in s['clips'].items():
        if cid != ignore and c['trackId'] == t and c['start'] >= at:
            new_start = c['start'] + delta
            require(0 <= new_start <= MAX, 'NUMBER_RANGE', cid)
            c['start'] = new_start


def window(c, offset, count):
    # Whole curves survive every window. A head shift changes only key coordinates.
    if offset:
        for fx in c['effects'].values():
            for v in fx['params'].values():
                if isinstance(v, dict):
                    for k in v['keys']:
                        moved = k['at'] - offset
                        require(-MAX <= moved <= MAX, 'NUMBER_RANGE')
                        k['at'] = moved
    c['length'] = count


def advance(p, s, c, n):
    if sid(c) == 'asset' and p['assets'][c['source']['assetId']]['streams'][c['source']['streamId']]['kind'] == 'still':
        return
    c['sourceIn'] = pair(handle(s, c, n))


def apply_op(p, o):
    from more_ops import extra
    if extra(p, o):
        return
    name = o['op']
    if name == 'project.rename':
        p['name'] = o['name']
        return
    if name == 'asset.add':
        put(p['assets'], o['assetId'], o['asset'])
        return
    if name == 'asset.relink':
        a = key(p['assets'], o['assetId'])
        require(a['sha256'] == o['expectedHash'], 'HASH_MISMATCH')
        a['uri'] = o['uri']
        return
    if name == 'style.put':
        p['styles'][o['styleId']] = o['style']
        return
    if name == 'sequence.add':
        put(p['sequences'], o['sequenceId'], o['sequence'])
        return
    s = key(p['sequences'], o['sequenceId'])
    tracks = s['tracks']
    clips = s['clips']
    ts = s['transitions']
    t = o.get('trackId')
    cid = o.get('clipId')
    idx = o.get('index')
    ripple = o.get('mode') == 'ripple'
    if name == 'track.add':
        require(idx <= len(tracks), 'INVALID_ORDER')
        put(tracks, t, o['track'])
        s['trackOrder'].insert(idx, t)
        return
    if name == 'track.lock':
        key(tracks, t)['locked'] = o['locked']
        return
    if name == 'track.order':
        perm(o['order'], tracks)
        s['trackOrder'] = o['order']
        return
    if name == 'track.mix':
        unlocked(s, t)['mix'] = {'gainDb': o['gainDb'], 'pan': o['pan']}
        return
    if name == 'track.enable':
        unlocked(s, t)['enabled'] = o['enabled']
        return
    if name == 'marker.put':
        s['markers'][o['markerId']] = o['marker']
        return
    if name == 'marker.remove':
        remove(s['markers'], o['markerId'])
        return
    if name.startswith('transition.'):
        i = o['transitionId']
        for x in [ts.get(i), o.get('transition')]:
            if x:
                for k in ('left', 'right'):
                    unlocked(s, key(clips, x[k])['trackId'])
        if name == 'transition.put':
            ts[i] = o['transition']
        else:
            remove(ts, i)
        return
    if name == 'clip.insert':
        c = o['clip']
        unlocked(s, c['trackId'])
        if ripple:
            shift(s, c['trackId'], c['start'], c['length'], cid)
        put(clips, cid, c)
        return
    c = key(clips, cid)
    lane = c['trackId']
    tr = unlocked(s, lane)
    if name == 'clip.move':
        require(unlocked(s, t)['kind'] == tr['kind'], 'TRACK_KIND')
        c.update(trackId=t, start=o['start'])
    elif name == 'clip.enable':
        c['enabled'] = o['enabled']
    elif name == 'clip.slip':
        c['sourceIn'] = o['sourceIn']
    elif name == 'clip.replace':
        c.update(source=o['source'], sourceIn=o['sourceIn'])
    elif name == 'clip.trim':
        old = end(c)
        head = o['edge'] == 'head'
        if 'delta' in o:
            d = o['delta']
            off = d if head else 0
            count = c['length'] - d if head else c['length'] + d
            new_start = c['start'] + d if (head and not ripple) else c['start']
        else:
            off = o['to'] - c['start'] if head else 0
            count = old - o['to'] if head else o['to'] - c['start']
            new_start = o['to'] if (head and not ripple) else c['start']
        require(count > 0, 'EMPTY_CLIP')
        require(0 <= new_start <= MAX, 'NUMBER_RANGE')
        advance(p, s, c, off)
        c['start'] = new_start
        window(c, off, count)
        if ripple:
            shift(s, lane, old, end(c) - old, cid)
    elif name == 'clip.split':
        n = o['at'] - c['start']
        require(0 < n < c['length'], 'EMPTY_CLIP')
        require(all(cid not in (x['left'], x['right']) for x in ts.values()), 'DETACH_TRANSITION')
        r = clone(c)
        for dst, edge in [(c, 'head'), (r, 'tail')]:
            keep = dst.pop('fades', {}).get(edge)
            if keep:
                dst['fades'] = {edge: keep}
        advance(p, s, r, n)
        r['start'] = o['at']
        window(r, n, c['length'] - n)
        window(c, 0, n)
        put(clips, o['rightId'], r)
    elif name == 'clip.remove':
        if ripple:
            shift(s, lane, end(c), -c['length'], cid)
        s['transitions'] = {i: x for i, x in ts.items() if cid not in (x['left'], x['right'])}
        remove(clips, cid)
    elif name.startswith('effect.'):
        fx = c['effects']
        order_list = c['effectOrder']
        i = o['effectId']
        if i in order_list:
            order_list.remove(i)
        if name == 'effect.put':
            require(idx <= len(order_list), 'INVALID_ORDER')
            fx[i] = o['effect']
            order_list.insert(idx, i)
        else:
            remove(fx, i)
    else:
        raise Failure('UNSUPPORTED_FEATURE', name)


def changed(a, b, path=''):
    if isinstance(a, dict) and isinstance(b, dict):
        for k in sorted(a.keys() | b.keys()):
            here = path + '/' + k.replace('~', '~0').replace('/', '~1')
            if k not in a or k not in b:
                yield here
            else:
                yield from changed(a[k], b[k], here)
    elif type(a) != type(b) or a != b:
        yield path


class Project:
    """Use in a single thread. Snapshot and receipt copies never alias incoming operations."""
    def __init__(self, p, branch='main'):
        self.p = clone(check(p))
        self.branch = branch
        self.log = {}
        self.undo = []

    def submit(self, tx, actor='human', dry=False, next_rev=None):
        shape('transaction', tx)
        tx = clone(tx)
        require(tx['projectId'] == self.p['projectId'] and tx['branchId'] == self.branch, 'SCOPE')
        k = (actor, tx['branchId'], tx['transactionId'])
        if k in self.log:
            who, previous, out = self.log[k]
            require(previous == tx, 'ID_REUSE')
            return clone(out)
        require(tx['baseRevision'] == self.p['revision'], 'REVISION_CONFLICT')
        new = clone(self.p)
        for op in tx['operations']:
            apply_op(new, op)
        check(new)
        delta = list(changed(self.p, new))
        if not delta:
            new = clone(self.p)
        target_rev = (self.p['revision'] + 1 if next_rev is None else next_rev) if delta else self.p['revision']
        require(target_rev <= MAX, 'NUMBER_RANGE')
        new['revision'] = target_rev
        out = dict(
            status=('valid' if dry else 'committed') if delta else 'unchanged',
            transactionId=tx['transactionId'], previousRevision=self.p['revision'],
            revision=new['revision'], paths=delta[:128], pathCount=len(delta),
            actor=actor, timestamp=now(), resultDigest=digest(new),
        )
        if self.branch != 'main':
            out['branchId'] = self.branch
        shape('receipt', out)
        if not dry:
            if delta:
                self.undo.append(self.p)
                self.p = new
            self.log[k] = (actor, tx, clone(out))
        return out

    def restore(self, expected):
        require(self.p['revision'] == expected, 'REVISION_CONFLICT')
        require(self.undo and expected < MAX, 'NO_UNDO')
        self.p = clone(self.undo.pop())
        self.p['revision'] = expected + 1
