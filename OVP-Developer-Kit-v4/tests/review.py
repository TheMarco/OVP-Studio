import unittest, sys, tempfile, subprocess, json, re
from pathlib import Path
from jsonschema import Draft202012Validator

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'tools'))
from workflow import *
from reference import read, Failure, sample, rat, F
from errors import CODES

base = read(ROOT / 'fixture/project.json')
trim = read(ROOT / 'fixture/trim.json')
extend = read(ROOT / 'fixture/extend.json')
grade = read(ROOT / 'examples/grade.json')


def tx(k, r, *ops, branch='main'):
    return dict(trim, branchId=branch, transactionId=k, baseRevision=r, operations=list(ops))


def tail(n):
    return dict(trim['operations'][0], to=n)


def opening(p):
    return p['sequences']['main']['clips']['opening']


def curve(p):
    return opening(p)['effects']['light']['params']['stops']['keys']


def rename(n):
    return dict(op='project.rename', name=n)


def linked_project():
    p = clone(base)
    s = p['sequences']['main']
    s['fps'] = dict(n=30000, d=1001)
    s['trackOrder'].append('a')
    s['tracks']['a'] = dict(name='A', kind='audio', enabled=True, locked=False, mix={'gainDb': 0, 'pan': 0})
    p['assets']['roll']['streams']['a'] = dict(
        kind='audio', index=1, timeBase=dict(n=1, d=48000), duration=dict(n=1001, d=100),
        sampleRate=48000, channels=2, layout='stereo',
    )
    c = opening(p)
    c['linkGroup'] = 'g'
    c['length'] = 10
    s['clips']['line'] = dict(
        clone(c), trackId='a', source=dict(kind='asset', assetId='roll', streamId='a'), length=16016,
    )
    return p


class Review(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.file = Path(self.tmp.name) / 'local.sqlite'
        self.w = Workspace(self.file, base)

    def tearDown(self):
        self.w.close()
        self.tmp.cleanup()

    def restart(self):
        self.w.close()
        self.w = Workspace(self.file)

    def test_tail_roundtrip(self):
        m = Project(base)
        m.submit(dict(grade, baseRevision=0))
        keys = clone(curve(m.p))
        for i, n in enumerate([96, 30, 96, 144]):
            out = m.submit(tx('task' + str(i), i + 1, tail(n)))
            self.assertEqual(out['paths'], ['/sequences/main/clips/opening/length'])
            self.assertEqual(curve(m.p), keys)
        self.assertEqual(sample(curve(m.p), 48)[0], 0)

    def test_head_roundtrip(self):
        m = Project(base)
        m.submit(trim)
        m.submit(grade)
        before = digest(opening(m.p))
        m.submit(tx('h', 2, dict(tail(24), edge='head')))
        self.assertEqual(curve(m.p)[0]['at'], -24)
        self.assertEqual(sample(curve(m.p), 0)[0], -0.5)
        m.submit(tx('j', 3, dict(tail(0), edge='head')))
        self.assertEqual(before, digest(opening(m.p)))

    def test_marker_noop(self):
        m = Project(base)
        m.submit(tx('m', 0, dict(op='marker.put', sequenceId='main', markerId='after',
                                 marker=dict(frame=142, label='after', length=0, kind='note'))))
        m.submit(tx('n', 1, tail(96)))
        t = tx('noop', 2, tail(96))
        rc = m.submit(t)
        self.assertEqual((rc['status'], rc['revision']), ('unchanged', 2))
        self.assertEqual(m.submit(t), rc)
        self.assertIn('after', m.p['sequences']['main']['markers'])

    def test_namespaces(self):
        m = Project(base)
        m.submit(trim, 'a')
        rc = m.submit(dict(extend, transactionId='cut96'), 'b')
        self.assertEqual(rc['actor'], 'b')
        m.submit(tx('toString', 2, rename('Test')))

    def test_restart_rename(self):
        w = self.w
        w.stage('p', 'bot', 'a', trim)
        self.assertEqual(w.snapshot(), base)
        self.restart()
        w = self.w
        w.direct(tx('r', 0, rename('Movie')))
        review = w.review('p')
        decision = w.decide('p', review, 'accept', 'Keep it')
        self.assertEqual(decision['receipt']['rebasedFrom'], 0)
        self.assertEqual(w.snapshot()['name'], 'Movie')
        self.assertEqual(w.decide('p', review, 'accept', 'Keep it'), decision)
        self.assertEqual(w.snapshot()['revision'], 2)
        self.assertEqual(len(w.diff(0, 2)), 2)
        self.restart()
        self.assertEqual(self.w.get('p'), decision)

    def test_reject_feedback(self):
        w = self.w
        w.stage('p', 'bot', 'run1', trim)
        w.decide('p', w.review('p'), 'reject', 'Keep the pause')
        self.restart()
        self.assertEqual(self.w.get('p')['reason'], 'Keep the pause')
        self.assertEqual(self.w.snapshot(), base)

    def test_safe_extension(self):
        w = self.w
        w.direct(trim)
        w.stage('p', 'agent', 'run2', grade)
        before = w.review('p')
        w.direct(extend)
        with self.assertRaisesRegex(Failure, 'STALE_REVIEW'):
            w.decide('p', before, 'accept', 'OK')
        out = w.decide('p', w.review('p'), 'accept', 'OK')
        self.assertEqual(out['receipt']['rebasedFrom'], 1)
        self.assertEqual(opening(w.snapshot())['length'], 120)
        self.assertEqual(curve(w.snapshot())[1]['at'], 48)

    def test_conflicting_trim(self):
        w = self.w
        w.stage('p', 'bot', 'a', trim)
        w.direct(tx('t', 0, tail(72)))
        review = w.review('p')
        self.assertEqual(review['conflict'], 'REVISION_CONFLICT')
        with self.assertRaisesRegex(Failure, 'REVISION_CONFLICT'):
            w.decide('p', review, 'accept', 'Try')
        w.decide('p', review, 'reject', 'New cut supersedes it')
        self.assertEqual(opening(w.snapshot())['length'], 72)

    def test_revert_multiple(self):
        w = self.w
        for pid, t in [('p', trim), ('q', grade)]:
            w.stage(pid, 'bot', 'run1', t)
            w.decide(pid, w.review(pid), 'accept', 'OK')
        w.direct(tx('n', 2, rename('My later title')))
        preview = w.revert('run1', 3)
        self.assertEqual(len(w.history()), 3)
        rc = w.revert('run1', 3, apply=True)
        self.assertEqual(rc['resultDigest'], preview['resultDigest'])
        self.restart()
        p = self.w.snapshot()
        self.assertEqual((p['revision'], p['name'], opening(p)), (4, 'My later title', opening(base)))

    def test_revert_aba(self):
        w = self.w
        w.stage('p', 'bot', 'r', trim)
        w.decide('p', w.review('p'), 'accept', 'OK')
        w.direct(extend)
        w.direct(tx('same', 2, tail(96)))
        with self.assertRaisesRegex(Failure, 'REVERT_CONFLICT'):
            w.revert('r', 3, apply=True)

    def test_access_and_retry(self):
        w = self.w
        with self.assertRaisesRegex(Failure, 'PERMISSION_DENIED'):
            w.direct(trim, 'bot')
        r = w.direct(trim)
        self.restart()
        self.assertEqual(self.w.direct(trim), r)
        with self.assertRaisesRegex(Failure, 'ID_REUSE'):
            self.w.direct(dict(trim, description='New'))

    def test_linked_trim(self):
        p = linked_project()
        opening(p)['length'] = 5
        p['sequences']['main']['clips']['line']['length'] = 8008
        out = compile_trim(p, 'adjust', dict(kind='trim.linked', clipId='opening',
                                             sequenceId='main', edge='tail', toFrame=2))
        self.assertEqual([x['after'] for x in out['changes']], [3203, 2])
        self.assertEqual([x['unit'] for x in out['changes']], ['sample', 'frame'])
        self.assertEqual(opening(p)['length'], 5)

    def test_all_five_intents(self):
        # 1. trim.linked with signed deltaFrames at frame 0 (ripple head extend)
        p = linked_project()
        out = compile_intent(p, 'i1', dict(kind='trim.linked', sequenceId='main', clipId='opening',
                                           edge='head', deltaFrames=-2, mode='ripple'))
        self.assertEqual(len(out['transaction']['operations']), 2)
        self.assertEqual(out['preview']['status'], 'valid')

        # 2. move.linked
        out = compile_intent(p, 'i2', dict(kind='move.linked', sequenceId='main', clipId='opening',
                                           toStartFrame=5))
        self.assertEqual([(x['clipId'], x['after']) for x in out['changes']], [('line', 8008), ('opening', 5)])
        self.assertEqual(out['preview']['status'], 'valid')

        # 3. split.linked
        out = compile_intent(p, 'i3', dict(kind='split.linked', sequenceId='main', clipId='opening',
                                           atFrame=5, rightIds={'opening': 'opening_r', 'line': 'line_r'}))
        m = Project(p)
        m.submit(out['transaction'])
        self.assertEqual(m.p['sequences']['main']['clips']['opening_r']['start'], 5)
        self.assertEqual(m.p['sequences']['main']['clips']['line_r']['start'], 8008)

        # 4. roll.cut (with linked audio across shared boundary)
        s = m.p['sequences']['main']
        s['clips']['opening_r']['linkGroup'] = 'g2'
        s['clips']['line_r']['linkGroup'] = 'g2'
        out_roll = compile_intent(m.p, 'i4', dict(kind='roll.cut', sequenceId='main',
                                                  leftClipId='opening', rightClipId='opening_r',
                                                  toFrame=7, includeLinked=True))
        self.assertEqual(len(out_roll['transaction']['operations']), 4)
        m.submit(out_roll['transaction'])
        self.assertEqual(m.p['sequences']['main']['clips']['opening']['length'], 7)
        self.assertEqual(m.p['sequences']['main']['clips']['opening_r']['start'], 7)
        self.assertEqual(m.p['sequences']['main']['clips']['line']['length'], 11211)
        self.assertEqual(m.p['sequences']['main']['clips']['line_r']['start'], 11211)

        # 5. remove.linked (ripple)
        out_rem = compile_intent(m.p, 'i5', dict(kind='remove.linked', sequenceId='main',
                                                 clipId='opening', mode='ripple'))
        m.submit(out_rem['transaction'])
        self.assertNotIn('opening', m.p['sequences']['main']['clips'])
        self.assertNotIn('line', m.p['sequences']['main']['clips'])
        self.assertEqual(m.p['sequences']['main']['clips']['opening_r']['start'], 0)
        self.assertEqual(m.p['sequences']['main']['clips']['line_r']['start'], 0)

    def test_catalog_alignment_and_errors(self):
        mcp = read(ROOT / 'schemas/mcp-tools.json')
        exp = read(ROOT / 'schemas/expanded-tools.json')
        self.assertLess(len(canonical(mcp).encode()), 12000)
        self.assertEqual([t['name'] for t in mcp['tools']], [t['name'] for t in exp['tools']])
        self.assertEqual(len(mcp['tools']), 22)
        for mt, et in zip(mcp['tools'], exp['tools']):
            Draft202012Validator.check_schema(mt['inputSchema'])
            Draft202012Validator.check_schema(et['inputSchema'])
            Draft202012Validator.check_schema(et['outputSchema'])
            self.assertEqual(sorted(mt['inputSchema']['properties']),
                             sorted(et['inputSchema']['properties']), mt['name'])
            self.assertEqual(sorted(mt['inputSchema']['required']),
                             sorted(et['inputSchema']['required']), mt['name'])
        for f in ['reference', 'more_ops', 'workflow', 'migrate']:
            s = (ROOT / 'tools' / (f + '.py')).read_text()
            names = set(re.findall("'([A-Z_]{2,})'", s)) - {'BEGIN', 'COMMIT', 'ROLLBACK'}
            self.assertFalse(names - set(CODES), names - set(CODES))
        self.assertEqual(read(ROOT / 'schemas/error.schema.json')['properties']['code']['enum'], CODES)

    def test_canonical(self):
        p = [base, {'😀': 1, '\ue000': -1.0, 'z': 0.0000001, 'a': 1e-6, 'x': -0.0}, read(ROOT / 'examples/grade.json')]
        js = ("const f=x=>Array.isArray(x)?'['+x.map(f).join(',')+']':x&&typeof x==='object'?"
              "'{'+Object.keys(x).sort().map(k=>JSON.stringify(k)+':'+f(x[k])).join(',')+'}':"
              "JSON.stringify(x);process.stdout.write(f(JSON.parse(require('fs').readFileSync(0,'utf8'))))")
        self.assertEqual(canonical(p), subprocess.check_output(['node', '-e', js], input=json.dumps(p), text=True))

    def test_index_placeholder(self):
        p = clone(base)
        video = p['assets']['roll']['streams']['picture']
        video['cadence'] = 'vfr'
        with self.assertRaisesRegex(Failure, 'MISSING_INDEX'):
            check(p)
        video['indexHash'] = 'b' * 64
        opening(p).update(source=dict(kind='placeholder', mediaKind='video', brief='Hold for new take'),
                          sourceIn=dict(n=0, d=1))
        check(p)

    def test_portable_index(self):
        from presentation import lookup
        index = dict(version=1, assetHash='a' * 64, streamId='pic', timeBase={'n': 1, 'd': 1000},
                     origin=-50, endExclusive=101, pts=[-50, -8, 41, 67])
        ix = lambda t: lookup(index, digest(index), 'a' * 64, 'pic', F(t, 1000))
        self.assertEqual([ix(t) for t in (0, 41, 42, 90, 91, 150)], [0, 0, 1, 1, 2, 3])
        with self.assertRaisesRegex(Failure, 'SOURCE_OUT_OF_RANGE'):
            ix(151)
        old = digest(index)
        index['pts'][1] = 3
        with self.assertRaisesRegex(Failure, 'HASH_MISMATCH'):
            lookup(index, old, 'a' * 64, 'pic', F(0))

    def test_lock_on_revert(self):
        w = self.w
        w.stage('p', 'bot', 'run1', trim)
        w.decide('p', w.review('p'), 'accept', 'OK')
        w.direct(tx('lock', 1, dict(op='track.lock', trackId='v1', sequenceId='main', locked=True)))
        with self.assertRaisesRegex(Failure, 'TRACK_LOCKED'):
            w.revert('run1', 2, apply=True)

    def test_revert_preserves_later_effect_in_order(self):
        # V4 fix: smart order-array inversion preserves independent later human effects.
        w = self.w
        w.direct(trim)
        w.stage('g1', 'agent', 'look', grade)
        w.decide('g1', w.review('g1'), 'accept', 'Try exposure')
        crop_fx = dict(type='core.crop', version='1.0.0', enabled=True,
                       params=dict(left=0.05, right=0.05, top=0.0, bottom=0.0))
        w.direct(tx('addcrop', 2, dict(op='effect.put', sequenceId='main', clipId='opening',
                                       effectId='framecrop', index=1, effect=crop_fx)))
        rc = w.revert('look', 3, apply=True)
        self.assertEqual(rc['revision'], 4)
        c = opening(w.snapshot())
        self.assertEqual(c['effectOrder'], ['framecrop'])
        self.assertEqual(list(c['effects']), ['framecrop'])

    def test_revert_blocks_head_trim_under_later_keyframes(self):
        # V4 fix: semantic guard rejects reverting a head trim underneath later clip-local automation.
        w = self.w
        head_tx = tx('head24', 0, dict(op='clip.trim', sequenceId='main', clipId='opening',
                                       edge='head', to=24, mode='place'))
        w.stage('h1', 'agent', 'cut', head_tx)
        w.decide('h1', w.review('h1'), 'accept', 'Trim head')
        w.direct(dict(grade, baseRevision=1, transactionId='human_grade'))
        with self.assertRaisesRegex(Failure, 'REVERT_CONFLICT'):
            w.revert('cut', 2, apply=True)

    def test_revert_idempotent_and_early_tx_reuse(self):
        w = self.w
        w.stage('p1', 'bot', 'r1', trim)
        w.stage('p2', 'bot', 'r1', dict(trim, description='Duplicate txId'))
        w.decide('p1', w.review('p1'), 'accept', 'Apply first')
        # Review of p2 immediately reports ID_REUSE conflict and allows rejection.
        rev2 = w.review('p2')
        self.assertEqual(rev2['conflict'], 'ID_REUSE')
        w.decide('p2', rev2, 'reject', 'Already committed via p1')
        # Revert is idempotent when retried with same transaction_id.
        rc1 = w.revert('r1', 1, apply=True, transaction_id='undo_r1')
        rc2 = w.revert('r1', 1, apply=True, transaction_id='undo_r1')
        self.assertEqual(rc1, rc2)
        with self.assertRaisesRegex(Failure, 'ID_REUSE'):
            w.revert('r1', 2, apply=True, transaction_id='undo_r1')

    def test_note_namespace_isolation(self):
        w = self.w
        w.stage('p', 'bot', 'r1', trim)
        w.decide('p', w.review('p'), 'reject', 'Keep original')
        # Agent cannot write into system.review namespace.
        with self.assertRaisesRegex(Failure, 'PERMISSION_DENIED'):
            w.put_note('rejection_p', 'Tampered', 0, actor='bot', namespace='system.review')
        # Agent writing same ID in its own namespace does not collide.
        note = w.put_note('rejection_p', 'Follow-up note', 0, actor='bot')
        self.assertEqual(note['namespace'], 'actor.bot')

    def test_private_multi_edit_branch(self):
        w = self.w
        br = w.branch_create('alt_ending', from_branch='main', actor='assistant', run_id='alt1')
        self.assertEqual((br['baseRevision'], br['headRevision']), (0, 0))
        # Commit two sequential edits on private branch.
        r1 = w.branch_commit('alt_ending', tx('b1', 0, tail(96), branch='alt_ending'), actor='assistant')
        r2 = w.branch_commit('alt_ending', dict(grade, branchId='alt_ending', baseRevision=r1['revision']),
                             actor='assistant')
        self.assertEqual((r1['revision'], r2['revision']), (1, 2))
        # Main is still untouched at rev 0; human makes an independent edit on main -> global rev 3.
        self.assertEqual(w.snapshot(branch='main')['revision'], 0)
        hm = w.direct(tx('hm1', 0, rename('Director cut')))
        self.assertEqual(hm['revision'], 3)
        cmp = w.branch_compare('alt_ending', target_branch='main')
        self.assertEqual((cmp['branchHeadRevision'], cmp['targetHeadRevision']), (2, 3))
        self.assertGreaterEqual(cmp['pathCount'], 3)
        # Survives restart.
        self.restart()
        self.assertEqual(self.w.snapshot(branch='alt_ending')['revision'], 2)
        self.assertEqual(self.w.snapshot(branch='main')['revision'], 3)
        self.assertEqual(opening(self.w.snapshot(branch='alt_ending'))['length'], 96)
        self.assertEqual(opening(self.w.snapshot(branch='main'))['length'], 144)


if __name__ == '__main__':
    unittest.main(verbosity=2)
