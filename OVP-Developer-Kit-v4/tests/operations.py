"""Conformance for the ten additional variants and large-edit safety."""
from pathlib import Path
import os
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'tools'))
from reference import ROOT, Project, Failure, clone, read, apply_op, MAX

BASE = read(ROOT / 'fixture/project.json')
TEMPLATE = read(ROOT / 'fixture/trim.json')


def clip(op, **fields):
    return dict(op='clip.' + op, sequenceId='main', clipId='opening', **fields)


def time(mode, at=0, count=1):
    return dict(op='sequence.time', sequenceId='main', mode=mode, atFrame=at, frameCount=count)


class MoreOperations(unittest.TestCase):
    def setUp(self):
        self.model = Project(BASE)
        self.serial = 0

    @property
    def seq(self):
        return self.model.p['sequences']['main']

    @property
    def opening(self):
        return self.seq['clips']['opening']

    def submit(self, *ops):
        self.serial += 1
        tx = dict(TEMPLATE, baseRevision=self.model.p['revision'], transactionId='op' + str(self.serial),
                  description='Exercise added commands', operations=list(ops))
        return self.model.submit(tx)

    def reject(self, code, *ops):
        before = clone(self.model.p)
        with self.assertRaises(Failure) as context:
            self.submit(*ops)
        self.assertEqual(context.exception.code, code)
        self.assertEqual(before, self.model.p)

    def test_clip_fields_and_validation(self):
        self.submit(clip('rename', name='Cold open'), clip('speed', speed=dict(n=1, d=2)),
                    clip('link', linkGroup='sceneA'))
        self.assertEqual(self.opening['length'], 144)
        self.assertEqual(self.opening['sourceIn'], dict(n=1, d=1))
        self.assertEqual(self.opening['speed'], dict(n=1, d=2))
        self.assertEqual(self.opening['name'], 'Cold open')
        self.assertEqual(self.opening['linkGroup'], 'sceneA')
        self.submit(clip('link', linkGroup=None))
        self.assertNotIn('linkGroup', self.opening)
        self.reject('SOURCE_OUT_OF_RANGE', clip('speed', speed=dict(n=2, d=1)))

    def test_one_parameter_only(self):
        effect = dict(type='core.transform', version='1.0.0', enabled=True,
                      params=dict(x=0, y=0, scale=1, rotation=0))
        target = dict(sequenceId='main', clipId='opening', effectId='layout')
        self.submit(dict(op='effect.put', **target, effect=effect, index=0))
        change = dict(op='effect.param', **target, param='x', value=0.5)
        result = self.submit(change)
        self.assertEqual(result['paths'], ['/sequences/main/clips/opening/effects/layout/params/x'])
        self.assertEqual(self.opening['effects']['layout']['params'], dict(x=.5, y=0, scale=1, rotation=0))
        self.reject('NOT_FOUND', dict(change, param='missing'))
        self.reject('SCHEMA_INVALID', dict(change, value=9))

    def test_fades(self):
        self.submit(clip('fade', edge='head', length=3), clip('fade', edge='tail', length=4))
        self.assertEqual(self.opening['fades'], dict(head=3, tail=4))
        self.reject('INVALID_FADE', clip('fade', edge='head', length=145))
        self.submit(clip('fade', edge='tail', length=0), clip('fade', edge='head', length=0))
        self.assertNotIn('fades', self.opening)
        self.submit(clip('fade', edge='head', length=3), clip('fade', edge='tail', length=4))
        self.reject('INVALID_FADE', clip('split', at=1, rightId='b'))
        self.submit(clip('split', at=12, rightId='b'))
        self.assertEqual(self.opening['fades'], dict(head=3))
        self.assertEqual(self.seq['clips']['b']['fades'], dict(tail=4))

    def test_delete_guards(self):
        for cmd in (dict(op='track.remove', sequenceId='main', trackId='v1'),
                    dict(op='asset.remove', assetId='roll'),
                    dict(op='sequence.remove', sequenceId='main')):
            self.reject('IN_USE', cmd)
        self.submit(dict(op='sequence.add', sequenceId='second', sequence=clone(self.seq)),
                    dict(op='style.put', styleId='title', style=dict(family='Sans', fontHash='a'*64,
                         sizePx=30, rgba='#FFFFFFFF', align='left')))
        self.submit(dict(op='sequence.remove', sequenceId='second'),
                    dict(op='style.remove', styleId='title'), clip('remove', mode='lift'),
                    dict(op='track.remove', sequenceId='main', trackId='v1'),
                    dict(op='asset.remove', assetId='roll'))
        self.assertFalse(self.model.p['styles'])
        self.assertFalse(self.model.p['assets'])
        self.assertFalse(self.seq['trackOrder'])
        self.assertEqual(list(self.model.p['sequences']), ['main'])

    def test_reference_guards(self):
        derived = clone(self.model.p['assets']['roll'])
        derived['provenance'] = dict(origin='derived', parents=['roll'])
        self.submit(dict(op='asset.add', assetId='copy', asset=derived))
        self.reject('IN_USE', clip('remove', mode='lift'), dict(op='asset.remove', assetId='roll'))
        self.submit(dict(op='sequence.add', sequenceId='child', sequence=clone(self.seq)),
                    clip('replace', source=dict(kind='sequence', sequenceId='child'),
                         sourceIn=dict(n=0, d=1)))
        self.reject('IN_USE', dict(op='sequence.remove', sequenceId='child'))

    def test_whole_sequence(self):
        # Arithmetic fixture only. A mock additional stream is never decoded.
        p = clone(BASE)
        s = p['sequences']['main']
        s['fps'] = dict(n=30000, d=1001)
        s['tracks']['a'] = dict(name='Sound', kind='audio', enabled=True, locked=False,
                                mix=dict(gainDb=0, pan=0))
        s['trackOrder'].append('a')
        p['assets']['roll']['streams']['sound'] = dict(kind='audio', index=1, sampleRate=48000,
            channels=2, layout='stereo', timeBase=dict(n=1, d=48000), duration=dict(n=1001, d=100))
        s['clips']['opening']['start'] = 1
        s['clips']['line'] = dict(clone(s['clips']['opening']), trackId='a', start=1601, length=48000,
            source=dict(kind='asset', assetId='roll', streamId='sound'))
        self.model = Project(p)
        self.submit(time('insert', 1))
        self.assertEqual(self.opening['start'], 2)
        self.assertEqual(self.seq['clips']['line']['start'], 3203)
        self.submit(time('remove', 1))
        self.assertEqual(self.seq, s)
        self.submit(dict(op='track.lock', sequenceId='main', trackId='a', locked=True))
        self.reject('TRACK_LOCKED', time('insert', 0))

    def test_splice_safety(self):
        self.reject('TIME_CROSSING', time('insert', 1))
        self.reject('TIME_CROSSING', time('remove', 0, 1))
        self.reject('NUMBER_RANGE', time('insert', MAX))
        tr = dict(op='transition.put', sequenceId='main', transitionId='t', transition=dict(
            kind='dissolve', left='opening', right='b', before=3, after=3))
        self.submit(clip('split', at=48, rightId='b'), tr)
        self.reject('DETACH_TRANSITION', time('insert', 48))
        self.submit(dict(op='transition.remove', sequenceId='main', transitionId='t'),
                    time('remove', 0, 48))
        self.assertEqual(list(self.seq['clips']), ['b'])
        self.assertEqual(self.seq['clips']['b']['start'], 0)

    def test_10000_clips_one_command(self):
        # Stress just the planner and reducer. No wall-time claim for the full validator.
        p = clone(BASE)
        s = p['sequences']['main']
        source = s['clips'].pop('opening')
        s['tracks']['v2'] = clone(s['tracks']['v1'])
        s['trackOrder'].append('v2')
        for i in range(10000):
            s['clips']['shot' + str(i)] = dict(clone(source), length=1,
                trackId='v1' if i % 2 == 0 else 'v2', start=i // 2)
        if os.environ.get('OVP_FULL_10K') == '1':
            self.model = Project(p)
            receipt = self.submit(time('remove', 0))
            self.assertEqual(receipt['pathCount'], 10000)
            self.assertEqual(len(receipt['paths']), 128)
            s = self.seq
        else:
            apply_op(p, time('remove', 0))
        self.assertEqual(len(s['clips']), 9998)
        self.assertTrue(all(c['start'] == int(k[4:]) // 2 - 1 for k, c in s['clips'].items()))


if __name__ == '__main__':
    unittest.main(verbosity=2)
