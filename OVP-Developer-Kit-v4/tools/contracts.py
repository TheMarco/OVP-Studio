"""Regenerate the OVP v4 design candidate contracts. Standard library only."""
from pathlib import Path
import json, hashlib

ROOT = Path(__file__).resolve().parents[1]
V = '4.0.0-draft.1'
LIMIT = 9007199254740991


def save(name, x):
    f = ROOT / name
    f.parent.mkdir(parents=True, exist_ok=True)
    f.write_text(json.dumps(x, indent=2, ensure_ascii=False, allow_nan=False) + '\n')


def obj(required, optional=None):
    return dict(type='object', properties=required | (optional or {}),
                required=list(required), additionalProperties=False)


def seq(v, lo=0, hi=100000):
    return dict(type='array', items=v, minItems=lo, maxItems=hi)


def string(n=4096, **kw):
    return dict(type='string', minLength=1, maxLength=n, **kw)


def num(lo, hi):
    return dict(type='number', minimum=lo, maximum=hi)


def integer(lo=0, hi=LIMIT):
    return dict(type='integer', minimum=lo, maximum=hi)


def pick(*keys):
    return dict(type='string', enum=list(keys))


def val(x):
    return {'const': x}


def ref(name):
    return {'$ref': '#/$defs/' + name}


def union(*variants):
    return {'oneOf': list(variants)}


def tagged(key, values, optional=None):
    return obj({'kind': val(key), **values}, optional)


def doc(name, structure, definitions=None):
    out = {'$schema': 'https://json-schema.org/draft/2020-12/schema',
           '$id': f'urn:ovp:{name}:{V}', **structure}
    if definitions:
        out['$defs'] = definitions
    return out


I = string(80, pattern=r'^[a-zA-Z][a-zA-Z0-9_-]*$')
H = string(64, pattern='^[a-f0-9]{64}$') | {'minLength': 64}
B = {'type': 'boolean'}
N = integer()
P = integer(1)
R = obj({'n': N, 'd': P})
Rate = obj({'n': P, 'd': P})
E = string(120, pattern=r'^[a-z][a-z0-9-]*(\.[a-z][a-z0-9_-]*)+$')
ext = dict(type='object', propertyNames=E, additionalProperties={'type': 'object'})


def byid(v):
    return dict(type='object', propertyNames=I, additionalProperties=v, maxProperties=100000)


def order():
    return seq(I) | {'uniqueItems': True}


# Registry keys and legal values are common to machine edits and the inspector.
PARAMS = {
    'core.opacity': {'amount': (0, 1, 1, 0.01, 'ratio')},
    'color.exposure': {'stops': (-10, 10, 0, 0.1, 'EV')},
    'audio.gain': {'db': (-96, 24, 0, 0.1, 'dB')},
    'core.transform': {
        'x': (-8, 8, 0, .001, 'canvas width'),
        'y': (-8, 8, 0, .001, 'canvas height'),
        'scale': (.001, 100, 1, .01, 'ratio'),
        'rotation': (-3600, 3600, 0, .1, 'degrees'),
    },
    'core.crop': {
        'left': (0, 1, 0, .001, 'source width'),
        'right': (0, 1, 0, .001, 'source width'),
        'top': (0, 1, 0, .001, 'source height'),
        'bottom': (0, 1, 0, .001, 'source height'),
    },
}


def param(v):
    a, b, default, step, unit = v
    key = obj({'at': integer(-LIMIT, LIMIT), 'value': num(a, b), 'toNext': pick('hold', 'linear')})
    return union(num(a, b) | {'default': default}, obj({'keys': seq(key, 1)}))


FX = []
catalog = {}
for typ, params in PARAMS.items():
    FX.append(obj({'type': val(typ), 'version': val('1.0.0'), 'enabled': B,
                   'params': obj({k: param(v) for k, v in params.items()})}))
    catalog[typ] = {
        'version': '1.0.0',
        'target': 'audio' if typ.startswith('audio') else 'video',
        'controls': {k: dict(zip(['min', 'max', 'default', 'step', 'unit'], v))
                     for k, v in params.items()},
    }
save('schemas/inspector.json', catalog)

FX.append(obj({'type': E | {'not': {'enum': list(PARAMS)}}, 'version': string(64),
               'enabled': B, 'params': {'type': 'object'}, 'packageHash': H}))

source = union(
    tagged('placeholder', {'brief': string(2048), 'mediaKind': pick('video', 'audio')}),
    tagged('asset', {'assetId': I, 'streamId': I}),
    tagged('sequence', {'sequenceId': I}),
    tagged('text', {'text': string(16384), 'styleId': I}),
)
prov = obj(
    {'origin': pick('import', 'generated', 'derived'), 'parents': order()},
    {'recipeHash': H, 'provider': string(), 'model': string(), 'take': I},
)
# v4: duration and optional startOffset belong to each non-still stream (not asset-wide).
stream = union(
    tagged('video', {
        'index': N, 'timeBase': Rate, 'duration': Rate, 'width': P, 'height': P,
        'nominalFps': Rate, 'cadence': pick('cfr', 'vfr'), 'color': string(160),
    }, {'startOffset': R, 'indexHash': H, 'conform': pick('sample', 'prepared')}),
    tagged('audio', {
        'index': N, 'timeBase': Rate, 'duration': Rate, 'sampleRate': P,
        'channels': integer(1, 64), 'layout': string(64),
    }, {'startOffset': R, 'sampleCount': P}),
    tagged('still', {'width': P, 'height': P, 'color': string(160)}),
)
asset = obj(
    {'name': string(), 'uri': string(), 'sha256': H, 'streams': byid(stream) | {'minProperties': 1},
     'provenance': prov},
    {'extensions': ext, 'reel': string(256),
     'sourceTimecode': obj({'startFrame': integer(-LIMIT, LIMIT), 'rate': Rate, 'dropFrame': B}),
     'fingerprint': H, 'essenceHash': H},
)
track = obj(
    {'name': string(), 'kind': pick('video', 'audio', 'caption'), 'locked': B, 'enabled': B},
    {'mix': obj({'gainDb': num(-96, 24), 'pan': num(-1, 1)}), 'extensions': ext},
)
clip = obj(
    {'name': string(), 'trackId': I, 'source': source, 'start': N, 'length': P,
     'sourceIn': R, 'speed': Rate, 'enabled': B, 'effects': byid(ref('effect')),
     'effectOrder': order()},
    {'linkGroup': I, 'extensions': ext, 'fades': obj({}, {'head': P, 'tail': P}) | {'minProperties': 1}},
)
transition = obj({'kind': pick('dissolve', 'equalPower'), 'left': I, 'right': I, 'before': P, 'after': P})
marker = obj({'label': string(), 'kind': pick('note', 'scene', 'chapter'), 'frame': N, 'length': N})
sequence = obj(
    {'name': string(), 'fps': Rate, 'width': integer(16, 16384), 'height': integer(16, 16384),
     'trackOrder': order(), 'tracks': byid(ref('track')), 'clips': byid(ref('clip')),
     'markers': byid(ref('marker')), 'transitions': byid(ref('transition'))},
    {'extensions': ext},
)
style = obj({'family': string(), 'fontHash': H, 'sizePx': num(1, 4096),
             'rgba': string(9, pattern='^#[0-9a-fA-F]{8}$'), 'align': pick('left', 'center', 'right')})
# v4: SDR explicitly distinguishes rec709-bt1886 display view vs srgb view.
color = union(
    tagged('sdr', {'working': val('linear-rec709'), 'view': pick('rec709-bt1886', 'srgb')}),
    tagged('ocio', {'configHash': H, 'working': string(), 'display': string(), 'view': string()}),
)
D = dict(effect=union(*FX), track=track, clip=clip, asset=asset, sequence=sequence,
         transition=transition, marker=marker, style=style)
project = doc('project', obj({
    'format': val('ovp'), 'schemaVersion': val(V), 'projectId': I, 'revision': N,
    'name': string(), 'blendSpace': pick('linear', 'encoded709'), 'audioRate': val(48000),
    'color': color, 'mainSequenceId': I, 'assets': byid(ref('asset')),
    'sequences': byid(ref('sequence')), 'styles': byid(ref('style')),
    'requiredFeatures': seq(E) | {'uniqueItems': True},
}, {'extensions': ext}), D)
save('schemas/project.schema.json', project)

S = {'sequenceId': I}
C = S | {'clipId': I}
T = S | {'trackId': I}
mode = pick('place', 'ripple')
OP = {
    'project.rename': {'name': string()},
    'asset.add': {'assetId': I, 'asset': ref('asset')},
    'asset.relink': {'assetId': I, 'expectedHash': H, 'uri': string()},
    'sequence.add': S | {'sequence': ref('sequence')},
    'track.add': T | {'track': ref('track'), 'index': N},
    'track.lock': T | {'locked': B},
    'track.order': S | {'order': order()},
    'track.mix': T | {'gainDb': num(-96, 24), 'pan': num(-1, 1)},
    'track.enable': T | {'enabled': B},
    'clip.insert': C | {'clip': ref('clip'), 'mode': mode},
    'clip.move': C | {'trackId': I, 'start': N},
    # v4: clip.trim accepts either absolute nonnegative `to` OR signed `delta` (enabling head-ripple at frame 0).
    'clip.trim': union(
        obj({'op': val('clip.trim')} | C | {'edge': pick('head', 'tail'), 'to': N, 'mode': mode}),
        obj({'op': val('clip.trim')} | C | {'edge': pick('head', 'tail'), 'delta': integer(-LIMIT, LIMIT), 'mode': mode}),
    ),
    'clip.split': C | {'at': P, 'rightId': I},
    'clip.slip': C | {'sourceIn': R},
    'clip.replace': C | {'source': source, 'sourceIn': R},
    'clip.remove': C | {'mode': pick('lift', 'ripple')},
    'clip.enable': C | {'enabled': B},
    'effect.put': C | {'effectId': I, 'effect': ref('effect'), 'index': N},
    'effect.remove': C | {'effectId': I},
    'marker.put': S | {'markerId': I, 'marker': ref('marker')},
    'marker.remove': S | {'markerId': I},
    'transition.put': S | {'transitionId': I, 'transition': ref('transition')},
    'transition.remove': S | {'transitionId': I},
    'style.put': {'styleId': I, 'style': ref('style')},
}
if (ROOT / 'tools/more_ops.py').exists():
    from more_ops import add_ops
    OP.update(add_ops(globals()))


def op_schema(k, v):
    if 'oneOf' in v:
        return v
    return obj({'op': val(k)} | v)


txbody = obj({
    'apiVersion': val(V), 'projectId': I, 'branchId': I, 'baseRevision': N,
    'transactionId': I, 'description': string(500), 'operations': seq(ref('operation'), 1, 1000),
})
tdef = D | {'operation': union(*(op_schema(k, v) for k, v in OP.items()))}
save('schemas/transaction.schema.json', doc('transaction', txbody, tdef))

q = lambda n, d=1: {'n': n, 'd': d}
path = ROOT / 'fixture/media/numbered.mov'
media = {
    'name': 'Numbered frames', 'uri': 'media/numbered.mov',
    'sha256': hashlib.sha256(path.read_bytes()).hexdigest(),
    'streams': {
        'picture': {
            'kind': 'video', 'index': 0, 'timeBase': q(1, 24000), 'duration': q(1001, 100),
            'nominalFps': q(24000, 1001), 'width': 320, 'height': 180,
            'cadence': 'cfr', 'color': 'bt709/rgb/full',
        },
    },
    'provenance': {'origin': 'import', 'parents': []},
}
tr = {'name': 'Picture', 'kind': 'video', 'locked': False, 'enabled': True}
cl = {
    'name': 'Opening', 'trackId': 'v1',
    'source': {'kind': 'asset', 'assetId': 'roll', 'streamId': 'picture'},
    'start': 0, 'length': 144, 'sourceIn': q(1), 'speed': q(1),
    'enabled': True, 'effects': {}, 'effectOrder': [],
}
s = {
    'name': 'Main cut', 'fps': q(24000, 1001), 'width': 320, 'height': 180,
    'trackOrder': ['v1'], 'tracks': {'v1': tr}, 'clips': {'opening': cl},
    'markers': {}, 'transitions': {},
}
demo = {
    'format': 'ovp', 'schemaVersion': V, 'projectId': 'film', 'revision': 0,
    'name': 'First cut', 'blendSpace': 'linear', 'audioRate': 48000,
    'color': {'kind': 'sdr', 'working': 'linear-rec709', 'view': 'rec709-bt1886'},
    'mainSequenceId': 'main', 'assets': {'roll': media}, 'sequences': {'main': s},
    'styles': {}, 'requiredFeatures': [],
}
save('fixture/project.json', demo)


def tx(key, rev, description, ops):
    return {'apiVersion': V, 'projectId': 'film', 'branchId': 'main',
            'baseRevision': rev, 'transactionId': key, 'description': description, 'operations': ops}


def trim(at):
    return {'op': 'clip.trim', 'sequenceId': 'main', 'clipId': 'opening',
            'edge': 'tail', 'to': at, 'mode': 'place'}


short = tx('cut96', 0, 'End the opening at frame 96', [trim(96)])
long = tx('cut120', 1, 'Give the opening 24 more frames', [trim(120)])
save('fixture/trim.json', short)
save('fixture/extend.json', long)

receipt = obj({
    'actor': string(128), 'timestamp': string(40), 'resultDigest': H,
    'status': pick('committed', 'valid', 'unchanged'), 'transactionId': I,
    'previousRevision': N, 'revision': N, 'paths': seq(string(500)),
}, {'rebasedFrom': N, 'runId': I, 'approvedBy': string(128), 'pathCount': N, 'branchId': I})
save('schemas/receipt.schema.json', doc('receipt', receipt))

affected = obj({'sequenceId': I, 'unit': pick('frame', 'sample'), 'start': N, 'end': P}, {'trackId': I})
from errors import CODES
err = obj(
    {'code': pick(*CODES), 'message': string(1000), 'retryable': B},
    {'currentRevision': N, 'path': string(500), 'operationIndex': N,
     'paths': seq(string(500)), 'ranges': seq(affected), 'moreChanges': B},
)
save('schemas/error.schema.json', doc('error', err))

target = {'projectId': I, 'branchId': I}
job = obj({
    'providerId': I, 'action': E,
    'inputs': seq(obj({'assetId': I, 'hash': H, 'streamId': I})),
    'settings': {'type': 'object'}, 'revision': N, 'maxCostMicros': N,
    'currency': pick('USD', 'EUR'), 'egress': pick('local', 'remote'),
})
save('schemas/job-intent.schema.json', doc('job-intent', job))

plugin = obj({
    'apiVersion': val(V), 'id': E, 'version': string(64), 'name': string(128),
    'license': string(120), 'kind': pick('effect', 'provider', 'macro'),
    'permissions': seq(pick('frame.read', 'frame.write', 'asset.read', 'proposal.write', 'provider.call')) | {'uniqueItems': True},
    'entry': obj({'runtime': pick('process', 'declarative'), 'component': I}),
    'controls': byid(obj(
        {'label': string(100), 'type': pick('slider', 'toggle', 'select', 'color', 'number'), 'unit': string(40)},
        {'min': {'type': 'number'}, 'max': {'type': 'number'},
         'step': {'type': 'number', 'exclusiveMinimum': 0}, 'choices': seq(string(80))},
    )),
})
save('schemas/plugin.schema.json', doc('plugin', plugin))

save('examples/exposure.plugin.json', {
    'apiVersion': V, 'id': 'org.ovp.exposure', 'version': '1.0.0', 'name': 'Exposure preset',
    'license': 'Apache-2.0', 'kind': 'macro', 'permissions': ['proposal.write'],
    'entry': {'runtime': 'declarative', 'component': 'exposurePreset'},
    'controls': {'stops': {'label': 'Exposure', 'type': 'slider', 'unit': 'EV', 'min': -10, 'max': 10, 'step': 0.1}},
})
save('examples/analysis.job.json', {
    'providerId': 'local', 'action': 'video.index',
    'inputs': [{'assetId': 'roll', 'hash': media['sha256'], 'streamId': 'picture'}],
    'settings': {'intervalFrames': 24}, 'revision': 0, 'maxCostMicros': 0,
    'currency': 'USD', 'egress': 'local',
})

handoff = obj(target | {
    'requestId': I, 'baseRevision': N, 'sequenceId': I, 'clipId': I,
    'inputHash': H, 'sourceIn': R, 'payloadHash': H,
    'payload': union(
        tagged('picture', {'frame': N, 'width': P, 'height': P, 'space': string()}),
        tagged('audio', {'firstSample': N, 'lengthSamples': P, 'sampleRate': val(48000),
                         'layout': string(), 'preRollSamples': N, 'postRollSamples': N}),
    ),
})
save('schemas/handoff.schema.json', doc('handoff', handoff))

save('examples/grade.json', tx('grade', 1, 'Animate exposure over the first two seconds', [{
    'op': 'effect.put', 'sequenceId': 'main', 'clipId': 'opening', 'effectId': 'light', 'index': 0,
    'effect': {
        'type': 'color.exposure', 'version': '1.0.0', 'enabled': True,
        'params': {'stops': {'keys': [
            {'at': 0, 'value': -1, 'toNext': 'linear'},
            {'at': 48, 'value': 0, 'toNext': 'hold'},
        ]}},
    },
}]))

from catalog import build
build(globals())
