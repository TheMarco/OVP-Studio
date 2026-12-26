import sys, unittest, hashlib, random
from pathlib import Path
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'tools'))
from reference import *
from migrate import migrate_v3_to_v4

OP = read(ROOT / 'schemas/transaction.schema.json')['$defs']['operation']['oneOf']
base = read(ROOT / 'fixture/project.json')
trim = read(ROOT / 'fixture/trim.json')
extend = read(ROOT / 'fixture/extend.json')
grade = read(ROOT / 'examples/grade.json')


def cut(p):
    return p['sequences']['main']


def opening(p):
    return cut(p)['clips']['opening']


def commit(p, *ops):
    return p.submit({**trim, 'transactionId': 'edit_' + str(p.p['revision']),
                     'baseRevision': p.p['revision'], 'operations': list(ops)})


def clip(op, **kw):
    return dict(op='clip.' + op, sequenceId='main', clipId='opening', **kw)


def seq(op, **kw):
    return dict(op=op, sequenceId='main', **kw)


def split():
    return clip('split', at=48, rightId='second')


def track(op, **kw):
    return seq('track.' + op, trackId='v1', **kw)


class TestFormat(unittest.TestCase):
    def setUp(self):
        self.a = Project(base)

    def rejects(self, code, fun, *args):
        before = clone(self.a.p)
        with self.assertRaises(Failure) as cm:
            fun(*args)
        self.assertEqual(cm.exception.code, code)
        self.assertEqual(before, self.a.p)

    def test_01_schema(self):
        for f in (ROOT / 'schemas').glob('*.schema.json'):
            Draft202012Validator.check_schema(read(f))
        self.assertEqual(len(OP), 34)
        shape('job-intent', read(ROOT / 'examples/analysis.job.json'))
        shape('plugin', read(ROOT / 'examples/exposure.plugin.json'))
        shape('error', dict(code='REVISION_CONFLICT', message='Refresh the branch',
                            retryable=True, currentRevision=1))

    def test_02_fixture(self):
        self.assertEqual(hashlib.sha256((ROOT / 'fixture/media/numbered.mov').read_bytes()).hexdigest(),
                         base['assets']['roll']['sha256'])
        self.assertEqual(self.a.submit(trim)['paths'], ['/sequences/main/clips/opening/length'])
        self.assertEqual(duration(cut(self.a.p)), F(1001, 250))
        self.a.submit(extend)
        self.assertEqual(duration(cut(self.a.p)), F(1001, 200))

    def test_03_duplicate(self):
        self.rejects('DUPLICATE_KEY', parse, '{"clip":1,"clip":2}')
        for x in ['NaN', '1e309', '-Infinity', '9007199254740992']:
            self.rejects('NUMBER_RANGE', parse, x)

    def test_04_stable_ids_and_shape(self):
        bad = clone(base)
        opening(bad)['shot'] = 2
        self.rejects('SCHEMA_INVALID', check, bad)
        bad = clone(base)
        opening(bad)['source']['assetId'] = 'missing'
        self.rejects('NOT_FOUND', check, bad)
        bad = clone(base)
        cut(bad)['trackOrder'] = []
        self.rejects('INVALID_ORDER', check, bad)
        bad = clone(base)
        cut(bad)['fps'] = {'n': 48, 'd': 2}
        self.rejects('NONCANONICAL_RATIONAL', check, bad)

    def test_05_extension_roundtrip(self):
        p = clone(base)
        p['extensions'] = {'org.studio.notes': {'note': 'Keep this', 'labels': ['é', '漢字']}}
        self.a = Project(p)
        self.a.submit(trim)
        self.assertEqual(self.a.p['extensions'], p['extensions'])
        p['requiredFeatures'] = ['org.studio.notes']
        self.rejects('UNSUPPORTED_FEATURE', check, p)

    def test_06_equivalence(self):
        tools = {x['name']: x for x in read(ROOT / 'schemas/expanded-tools.json')['tools']}
        self.assertEqual(len(tools), 22)
        for d in tools.values():
            for k in ['inputSchema', 'outputSchema']:
                Draft202012Validator.check_schema(d[k])
        arg = {'transaction': trim}
        spec = tools['project_commit']
        Draft202012Validator(spec['inputSchema']).validate(arg)
        receipt = self.a.submit(arg['transaction'], actor='agent')
        Draft202012Validator(spec['outputSchema']).validate(receipt)
        other = Project(base)
        commit(other, clip('trim', edge='tail', to=96, mode='place'))
        self.assertEqual(self.a.p, other.p)

    def test_07_atomic_failure(self):
        self.rejects('SOURCE_OUT_OF_RANGE', commit, self.a,
                     {'op': 'project.rename', 'name': 'Uncommitted'},
                     clip('trim', edge='tail', to=220, mode='place'))
        self.assertFalse(self.a.log)

    def test_08_retry(self):
        dry = self.a.submit(trim, dry=True)
        self.assertEqual(self.a.p, base)
        reply = self.a.submit(trim)
        self.a.submit(extend)
        self.assertEqual(reply, self.a.submit(trim))
        self.assertEqual(dry['paths'], reply['paths'])
        self.rejects('ID_REUSE', self.a.submit, {**trim, 'description': 'Changed payload'})
        self.rejects('REVISION_CONFLICT', self.a.submit, trim, 'agent')

    def test_09_conflict(self):
        self.a.submit(trim)
        self.a.submit(extend)
        self.rejects('REVISION_CONFLICT', self.a.submit, grade)
        self.rejects('SCOPE', self.a.submit, {**grade, 'branchId': 'other'})
        self.a.restore(2)
        self.assertEqual(self.a.p['revision'], 3)
        self.assertEqual(opening(self.a.p)['length'], 96)

    def test_10_lock_and_invalid_range(self):
        commit(self.a, track('lock', locked=True))
        self.rejects('TRACK_LOCKED', commit, self.a, split())
        commit(self.a, track('lock', locked=False))
        self.rejects('EMPTY_CLIP', commit, self.a, clip('trim', edge='tail', to=0, mode='place'))

    def test_11_head_place(self):
        commit(self.a, clip('trim', edge='head', to=24, mode='place'))
        c = opening(self.a.p)
        self.assertEqual((c['start'], c['length'], rat(c['sourceIn'])), (24, 120, F(2001, 1000)))

    def test_12_ripple_and_overlap(self):
        commit(self.a, split())
        self.rejects('OVERLAP', commit, self.a, clip('trim', edge='tail', to=55, mode='place'))
        commit(self.a, clip('trim', edge='head', to=8, mode='ripple'))
        self.assertEqual(cut(self.a.p)['clips']['second']['start'], 40)
        commit(self.a, clip('remove', mode='ripple'))
        self.assertEqual(cut(self.a.p)['clips']['second']['start'], 0)

    def test_13_curves(self):
        self.a.submit(trim)
        self.a.submit(grade)
        commit(self.a, clip('split', at=24, rightId='b'))
        keys = cut(self.a.p)['clips']['b']['effects']['light']['params']['stops']['keys']
        self.assertEqual(sample(keys, 0)[0], -0.5)
        commit(self.a, clip('slip', sourceIn=pair(F(0))), clip('enable', enabled=False),
               clip('replace', source=opening(base)['source'], sourceIn=pair(F(1))))
        commit(self.a, seq('effect.remove', clipId='opening', effectId='light'))

    def test_14_transitions(self):
        commit(self.a, split())
        tr = seq('transition.put', transitionId='d',
                 transition={'kind': 'dissolve', 'left': 'opening', 'right': 'second', 'before': 10, 'after': 7})
        commit(self.a, tr)
        self.rejects('NO_HANDLES', commit, self.a, seq('clip.slip', clipId='second', sourceIn=pair(F(0))))
        commit(self.a, seq('transition.remove', transitionId='d'))

    def test_15_exact_audio(self):
        r = F(30000, 1001)
        spans = [frame_sample(i + 1, r) - frame_sample(i, r) for i in range(5)]
        self.assertEqual(spans, [1601, 1602, 1601, 1602, 1602])
        self.assertEqual(sum(spans), 8008)
        self.assertEqual(frame_sample(96, F(24000, 1001)), 192192)
        audio = {'name': 'Dialogue', 'kind': 'audio', 'locked': False, 'enabled': True, 'mix': {'gainDb': 0, 'pan': 0}}
        commit(self.a, seq('track.add', trackId='dialog', index=1, track=audio))
        commit(self.a, seq('track.mix', trackId='dialog', gainDb=-6, pan=0))
        commit(self.a, seq('track.order', order=['dialog', 'v1']), track('enable', enabled=False))

    def test_16_nested(self):
        child = clone(cut(base))
        commit(self.a, dict(op='sequence.add', sequenceId='child', sequence=child))
        self.rejects('CYCLE_OR_DEPTH', commit, self.a,
                     clip('replace', source=dict(kind='sequence', sequenceId='main'), sourceIn=pair(F(0))))

    def test_17_random_splits(self):
        rng = random.Random(34)
        for i in rng.sample(range(1, 144), 50):
            p = Project(base)
            commit(p, clip('split', at=i, rightId='r'))
            s = cut(p.p)
            rhs = s['clips']['r']
            self.assertEqual(handle(s, opening(p.p), i), rat(rhs['sourceIn']))
            self.assertEqual(duration(s), F(3003, 500))

    def test_18_marker_and_insert(self):
        m = seq('marker.put', markerId='m', marker=dict(kind='scene', frame=20, length=0, label='Enter'))
        commit(self.a, m)
        commit(self.a, seq('marker.remove', markerId='m'), clip('move', start=144, trackId='v1'))
        commit(self.a, seq('clip.insert', clipId='copy', clip=opening(base), mode='place'))
        self.assertEqual(len(cut(self.a.p)['clips']), 2)

    def test_19_asset_operations(self):
        asset = base['assets']['roll']
        commit(self.a, dict(op='asset.add', assetId='copy', asset=asset))
        relink = dict(op='asset.relink', assetId='copy', expectedHash=asset['sha256'], uri='media/copied.mov')
        commit(self.a, relink)
        self.rejects('HASH_MISMATCH', commit, self.a, {**relink, 'expectedHash': '0' * 64})
        commit(self.a, dict(op='style.put', styleId='head',
                            style=dict(family='Sans', fontHash='0' * 64, sizePx=70, rgba='#ffffffFF', align='center')))

    def test_20_unknown_and_non_mutation(self):
        self.rejects('SCHEMA_INVALID', commit, self.a, {'op': 'clip.magic'})
        self.assertEqual(self.a.submit(dict(trim, operations=[{'op': 'project.rename', 'name': base['name']}]))['status'],
                         'unchanged')
        self.rejects('ID_REUSE', commit, self.a, split(), clip('split', at=24, rightId='second'))

    def test_21_one_sample(self):
        p = clone(base)
        src = p['assets']['roll']
        src['streams']['sound'] = {
            'kind': 'audio', 'index': 1, 'timeBase': {'n': 1, 'd': 48000},
            'duration': {'n': 1001, 'd': 100}, 'sampleRate': 48000, 'channels': 2, 'layout': 'stereo',
            'sampleCount': 480480,
        }
        cut(p)['tracks']['dialogue'] = dict(name='Voice', kind='audio', enabled=True, locked=False,
                                            mix={'gainDb': 0, 'pan': 0})
        cut(p)['trackOrder'].append('dialogue')
        sound = clone(opening(p))
        sound.update(trackId='dialogue', source=dict(kind='asset', assetId='roll', streamId='sound'), length=192192)
        cut(p)['clips']['line'] = sound
        model = Project(p)
        commit(model, seq('clip.trim', clipId='line', edge='head', to=1, mode='place'))
        line = cut(model.p)['clips']['line']
        self.assertEqual((line['start'], line['length'], rat(line['sourceIn'])), (1, 192191, F(48001, 48000)))
        self.assertEqual(opening(p), opening(model.p))

    def test_22_local_identity(self):
        commit(self.a, seq('track.add', trackId='v2', track={**cut(base)['tracks']['v1'], 'name': 'Overlay'}, index=1))
        commit(self.a, clip('move', trackId='v2', start=0))
        self.assertEqual(list(changed(cut(base)['clips'], cut(self.a.p)['clips'])), ['/opening/trackId'])

    def test_23_late_edit_and_curve(self):
        self.a.submit(trim)
        self.a.submit(grade)
        a = cut(self.a.p)['clips']['opening']['effects']['light']
        self.assertEqual(sample(a['params']['stops']['keys'], 24)[0], -0.5)
        bad = clone(self.a.p)
        opening(bad)['effects']['light']['params']['stops']['keys'][1]['at'] = 0
        self.rejects('INVALID_CURVE', check, bad)
        self.rejects('REVISION_CONFLICT', self.a.submit, extend)

    def test_24_two_clips_swap(self):
        commit(self.a, split())
        commit(self.a, clip('move', trackId='v1', start=96), seq('clip.move', clipId='second', trackId='v1', start=0))
        self.assertEqual(duration(cut(self.a.p)), duration(cut(base)))

    def test_25_per_stream_duration_offset_and_sample_count(self):
        p = clone(base)
        # Audio stream starts 21 ms late (1008 samples at 48 kHz) and is shorter than picture.
        p['assets']['roll']['streams']['sound'] = {
            'kind': 'audio', 'index': 1, 'timeBase': {'n': 1, 'd': 48000},
            'duration': {'n': 5, 'd': 1}, 'startOffset': {'n': 21, 'd': 1000},
            'sampleRate': 48000, 'channels': 2, 'layout': 'stereo', 'sampleCount': 240000,
        }
        cut(p)['tracks']['a1'] = dict(name='Voice', kind='audio', enabled=True, locked=False,
                                      mix={'gainDb': 0, 'pan': 0})
        cut(p)['trackOrder'].append('a1')
        cut(p)['clips']['line'] = dict(
            clone(opening(p)), trackId='a1',
            source=dict(kind='asset', assetId='roll', streamId='sound'),
            start=0, length=48000, sourceIn={'n': 21, 'd': 1000},
        )
        check(p)
        # Before stream startOffset must fail SOURCE_OUT_OF_RANGE.
        bad = clone(p)
        cut(bad)['clips']['line']['sourceIn'] = {'n': 0, 'd': 1}
        self.rejects('SOURCE_OUT_OF_RANGE', check, bad)
        # Beyond stream startOffset + duration must fail SOURCE_OUT_OF_RANGE.
        bad = clone(p)
        cut(bad)['clips']['line']['length'] = 240001
        self.rejects('SOURCE_OUT_OF_RANGE', check, bad)
        # Mismatched sampleCount vs duration must fail INVALID_INPUT.
        bad = clone(p)
        bad['assets']['roll']['streams']['sound']['sampleCount'] = 239999
        self.rejects('INVALID_INPUT', check, bad)

    def test_26_head_ripple_delta_at_frame_zero(self):
        # V4 fix: head-ripple extend a clip starting at frame 0 using signed delta.
        self.a.submit(trim)
        self.a.submit(grade)
        commit(self.a, clip('split', at=48, rightId='second'))
        # Pull 10 frames of unused head handle on `opening` (start=0, sourceIn=1/1) in ripple mode.
        commit(self.a, clip('trim', edge='head', delta=-10, mode='ripple'))
        c = opening(self.a.p)
        self.assertEqual((c['start'], c['length']), (0, 58))
        self.assertEqual(rat(c['sourceIn']), F(1) - F(10) * F(1001, 24000))
        self.assertEqual(cut(self.a.p)['clips']['second']['start'], 58)
        # Exposure keyframes shifted by +10 so they stay pinned to the exact same source frames.
        keys = c['effects']['light']['params']['stops']['keys']
        self.assertEqual([k['at'] for k in keys], [10, 58])
        # Place mode cannot move start below 0.
        self.rejects('NUMBER_RANGE', commit, self.a, clip('trim', edge='head', delta=-1, mode='place'))
        # Over-pulling beyond remaining head handle fails SOURCE_OUT_OF_RANGE.
        self.rejects('SOURCE_OUT_OF_RANGE', commit, self.a, clip('trim', edge='head', delta=-20, mode='ripple'))

    def test_27_core_crop_validation(self):
        good_fx = dict(type='core.crop', version='1.0.0', enabled=True,
                       params=dict(left=0.1, right=0.1, top=0.0, bottom=0.25))
        commit(self.a, seq('effect.put', clipId='opening', effectId='c1', index=0, effect=good_fx))
        bad_static = dict(type='core.crop', version='1.0.0', enabled=True,
                          params=dict(left=0.6, right=0.4, top=0.0, bottom=0.0))
        self.rejects('INVALID_CURVE', commit, self.a,
                     seq('effect.put', clipId='opening', effectId='c2', index=1, effect=bad_static))
        bad_keyed = dict(type='core.crop', version='1.0.0', enabled=True, params=dict(
            left={'keys': [{'at': 0, 'value': 0.2, 'toNext': 'linear'}, {'at': 20, 'value': 0.7, 'toNext': 'hold'}]},
            right=0.35, top=0.0, bottom=0.0,
        ))
        self.rejects('INVALID_CURVE', commit, self.a,
                     seq('effect.put', clipId='opening', effectId='c3', index=1, effect=bad_keyed))

    def test_28_migrate_v3_to_v4(self):
        v3 = clone(base)
        v3['schemaVersion'] = '3.0.0-draft.1'
        dur = v3['assets']['roll']['streams']['picture'].pop('duration')
        v3['assets']['roll']['duration'] = dur
        migrated, report = migrate_v3_to_v4(v3)
        self.assertEqual(migrated, base)
        self.assertEqual(report['fromVersion'], '3.0.0-draft.1')
        self.assertEqual(report['toVersion'], '4.0.0-draft.1')
        self.assertEqual(report['migratedStreams'], ['roll/picture'])


if __name__ == '__main__':
    unittest.main(verbosity=2)
