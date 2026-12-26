"""Single-owner, local, trusted-caller OVP v4 workflow oracle. No RPC or production auth."""
import sqlite3
from contextlib import contextmanager
from digest import canonical, digest, now
from reference import (
    Failure, ROOT, Project, check, shape, clone, changed,
    require, key, parse, rat, frame_sample, end,
)


def compile_intent(p, tid, intent, branch='main'):
    """Compile any of the 5 host editorial intents into validated typed operations."""
    shape('intent', intent)
    kind = intent['kind']
    seq_id = intent['sequenceId']
    s = key(p['sequences'], seq_id)
    clips = s['clips']
    fps = rat(s['fps'])
    B = lambda x: frame_sample(x, fps)
    ops = []
    units = []

    def linked_members(primary_id):
        primary = key(clips, primary_id)
        lg = primary.get('linkGroup')
        return [
            (name, v) for name, v in sorted(clips.items())
            if name == primary_id or (lg and lg == v.get('linkGroup'))
        ]

    if kind == 'trim.linked':
        cid = intent['clipId']
        c = key(clips, cid)
        require(s['tracks'][c['trackId']]['kind'] == 'video', 'TRACK_KIND')
        edge = intent['edge']
        mode = intent.get('mode', 'place')
        old = end(c) if edge == 'tail' else c['start']
        use_delta = 'deltaFrames' in intent
        if use_delta:
            fdelta = intent['deltaFrames']
            new = old + fdelta
        else:
            new = intent['toFrame']
            fdelta = new - old
        sdelta = B(new) - B(old)
        for name, v in linked_members(cid):
            audio = s['tracks'][v['trackId']]['kind'] == 'audio'
            pos = end(v) if edge == 'tail' else v['start']
            delta = sdelta if audio else fdelta
            if use_delta:
                after = pos + delta
                ops.append(dict(op='clip.trim', sequenceId=seq_id, clipId=name,
                                edge=edge, delta=delta, mode=mode))
                units.append(dict(clipId=name, unit='sample' if audio else 'frame',
                                  before=pos, after=max(0, after), edge=edge, action='trim'))
            else:
                target = pos + delta
                require(target >= 0, 'SOURCE_OUT_OF_RANGE')
                ops.append(dict(op='clip.trim', sequenceId=seq_id, clipId=name,
                                edge=edge, to=target, mode=mode))
                units.append(dict(clipId=name, unit='sample' if audio else 'frame',
                                  before=pos, after=target, edge=edge, action='trim'))
        desc = 'Trim linked ' + edge

    elif kind == 'move.linked':
        cid = intent['clipId']
        c = key(clips, cid)
        require(s['tracks'][c['trackId']]['kind'] == 'video', 'TRACK_KIND')
        old = c['start']
        new = intent['toStartFrame']
        fdelta = new - old
        sdelta = B(new) - B(old)
        target_track = intent.get('targetTrackId', c['trackId'])
        for name, v in linked_members(cid):
            audio = s['tracks'][v['trackId']]['kind'] == 'audio'
            dest = v['start'] + (sdelta if audio else fdelta)
            require(dest >= 0, 'NUMBER_RANGE', name)
            trk = target_track if name == cid else v['trackId']
            ops.append(dict(op='clip.move', sequenceId=seq_id, clipId=name,
                            trackId=trk, start=dest))
            units.append(dict(clipId=name, unit='sample' if audio else 'frame',
                              before=v['start'], after=dest, action='move'))
        desc = 'Move linked clips'

    elif kind == 'split.linked':
        cid = intent['clipId']
        c = key(clips, cid)
        require(s['tracks'][c['trackId']]['kind'] == 'video', 'TRACK_KIND')
        at_frame = intent['atFrame']
        require(c['start'] < at_frame < end(c), 'EMPTY_CLIP', cid)
        at_sample = B(at_frame)
        right_ids = intent['rightIds']
        for name, v in linked_members(cid):
            audio = s['tracks'][v['trackId']]['kind'] == 'audio'
            cut_pos = at_sample if audio else at_frame
            if not (v['start'] < cut_pos < end(v)):
                continue
            require(name in right_ids, 'INVALID_INPUT', name)
            ops.append(dict(op='clip.split', sequenceId=seq_id, clipId=name,
                            at=cut_pos, rightId=right_ids[name]))
            units.append(dict(clipId=name, unit='sample' if audio else 'frame',
                              before=end(v), after=cut_pos, action='split'))
        desc = 'Split linked clips'

    elif kind == 'remove.linked':
        cid = intent['clipId']
        c = key(clips, cid)
        require(s['tracks'][c['trackId']]['kind'] == 'video', 'TRACK_KIND')
        mode = intent['mode']
        # Apply removals right-to-left per track so ripple indices never double-shift.
        members = sorted(linked_members(cid), key=lambda kv: (kv[1]['trackId'], -kv[1]['start'], kv[0]))
        for name, v in members:
            audio = s['tracks'][v['trackId']]['kind'] == 'audio'
            ops.append(dict(op='clip.remove', sequenceId=seq_id, clipId=name, mode=mode))
            units.append(dict(clipId=name, unit='sample' if audio else 'frame',
                              before=v['length'], after=0, action='remove'))
        desc = 'Remove linked clips'

    elif kind == 'roll.cut':
        lid, rid = intent['leftClipId'], intent['rightClipId']
        left, right = key(clips, lid), key(clips, rid)
        require(s['tracks'][left['trackId']]['kind'] == 'video' and
                left['trackId'] == right['trackId'] and end(left) == right['start'],
                'INVALID_TRANSITION')
        old_cut = end(left)
        new_cut = intent['toFrame']
        ops.append(dict(op='clip.trim', sequenceId=seq_id, clipId=lid, edge='tail', to=new_cut, mode='place'))
        ops.append(dict(op='clip.trim', sequenceId=seq_id, clipId=rid, edge='head', to=new_cut, mode='place'))
        units.append(dict(clipId=lid, unit='frame', before=old_cut, after=new_cut, edge='tail', action='trim'))
        units.append(dict(clipId=rid, unit='frame', before=old_cut, after=new_cut, edge='head', action='trim'))
        if intent.get('includeLinked'):
            lg, rg = left.get('linkGroup'), right.get('linkGroup')
            sdelta = B(new_cut) - B(old_cut)
            if lg and rg and lg != rg:
                left_audio = {v['trackId']: (n, v) for n, v in clips.items()
                              if v.get('linkGroup') == lg and s['tracks'][v['trackId']]['kind'] == 'audio'}
                right_audio = {v['trackId']: (n, v) for n, v in clips.items()
                               if v.get('linkGroup') == rg and s['tracks'][v['trackId']]['kind'] == 'audio'}
                for trk in sorted(left_audio.keys() & right_audio.keys()):
                    la_id, la = left_audio[trk]
                    ra_id, ra = right_audio[trk]
                    if end(la) == ra['start']:
                        acut = end(la)
                        anew = acut + sdelta
                        require(anew >= 0, 'SOURCE_OUT_OF_RANGE')
                        ops.append(dict(op='clip.trim', sequenceId=seq_id, clipId=la_id,
                                        edge='tail', to=anew, mode='place'))
                        ops.append(dict(op='clip.trim', sequenceId=seq_id, clipId=ra_id,
                                        edge='head', to=anew, mode='place'))
                        units.append(dict(clipId=la_id, unit='sample', before=acut, after=anew,
                                          edge='tail', action='trim'))
                        units.append(dict(clipId=ra_id, unit='sample', before=acut, after=anew,
                                          edge='head', action='trim'))
        desc = 'Roll shared cut'
    else:
        raise Failure('UNSUPPORTED_FEATURE', kind)

    t = dict(apiVersion=p['schemaVersion'], projectId=p['projectId'], branchId=branch,
             baseRevision=p['revision'], transactionId=tid, description=desc, operations=ops)
    preview = Project(p, branch=branch).submit(t, dry=True)
    return dict(transaction=t, changes=units, preview=preview)


def compile_trim(p, tid, intent, branch='main'):
    """Backwards-compatible entry point for trim.linked."""
    return compile_intent(p, tid, intent, branch=branch)


def value(p, path):
    parts = path.split('/')[1:]
    for token in parts:
        k = token.replace('~1', '/').replace('~0', '~')
        if not isinstance(p, dict) or k not in p:
            return []
        p = p[k]
    return [p]


def write(p, path, data):
    parts = [s.replace('~1', '/').replace('~0', '~') for s in path.split('/')[1:]]
    for k in parts[:-1]:
        require(isinstance(p, dict) and k in p, 'REVERT_CONFLICT', path)
        p = p[k]
    if data:
        p[parts[-1]] = clone(data[0])
    else:
        p.pop(parts[-1], None)


def patches(a, b):
    return [[k, value(a, k), value(b, k)] for k in changed(a, b) if k != '/revision']


def compatible(base, head, t, intervening):
    # Only these two rules are admitted. Never infer safety from disjoint paths alone.
    if not intervening:
        return
    if all(x == '/name' for x in intervening) and all(o['op'] != 'project.rename' for o in t['operations']):
        return
    if len(t['operations']) == 1:
        o = t['operations'][0]
        if o['op'] == 'effect.put' and o['effect']['type'] == 'color.exposure':
            path = '/sequences/' + o['sequenceId'] + '/clips/' + o['clipId'] + '/length'
            if set(intervening) - {'/name'} == {path} and value(head, path)[0] > value(base, path)[0]:
                return
    require(False, 'REVISION_CONFLICT')


def _is_order_path(path):
    return path.endswith('/effectOrder') or path.endswith('/trackOrder')


def _invert_order_array(current_list, before_list, after_list):
    """If a commit only appended/inserted items into an order array without reordering
    existing elements, remove just those added items while preserving later human additions."""
    added = [x for x in after_list if x not in before_list]
    removed = [x for x in before_list if x not in after_list]
    if removed or not added:
        return None
    if [x for x in after_list if x in before_list] != before_list:
        return None
    if not all(x in current_list for x in added):
        return None
    return [x for x in current_list if x not in added]


class Workspace:
    """Branch-aware local SQLite journal. Main is protected behind human review."""
    def __init__(self, file, initial=None):
        self.db = sqlite3.connect(file, isolation_level=None)
        self.db.row_factory = sqlite3.Row
        self.db.executescript((ROOT / 'examples/journal.sql').read_text())
        if initial is not None:
            check(initial)
            self.db.execute('INSERT OR IGNORE INTO root VALUES(1,?)', (canonical(initial),))
            self.db.execute(
                "INSERT OR IGNORE INTO branches VALUES('main',?,?,NULL,'system',NULL,'active')",
                (initial['revision'], initial['revision']),
            )
        row = self.db.execute('SELECT body FROM root').fetchone()
        require(row is not None, 'NOT_FOUND')
        self.initial = parse(row[0])
        if initial is not None:
            require(digest(initial) == digest(self.initial), 'SCOPE')

    def close(self):
        self.db.close()

    @contextmanager
    def writer(self):
        self.db.execute('BEGIN IMMEDIATE')
        try:
            yield
            self.db.execute('COMMIT')
        except BaseException:
            self.db.execute('ROLLBACK')
            raise

    def _branch(self, branch_id):
        row = self.db.execute('SELECT * FROM branches WHERE branch_id=?', (branch_id,)).fetchone()
        require(row is not None, 'NOT_FOUND', branch_id)
        return row

    def _next_rev(self):
        row = self.db.execute('SELECT MAX(rev) FROM commits').fetchone()
        top = self.initial['revision'] if row[0] is None else max(self.initial['revision'], row[0])
        return top + 1

    def _chain(self, head_rev):
        """Return ordered commit rows from root up to head_rev along parent_rev links."""
        chain = []
        cur = head_rev
        while cur is not None and cur != self.initial['revision']:
            row = self.db.execute('SELECT * FROM commits WHERE rev=?', (cur,)).fetchone()
            require(row is not None, 'REVISION_CONFLICT', str(cur))
            chain.append(row)
            cur = row['parent_rev']
        chain.reverse()
        return chain

    def rows(self, after=-1, branch='main'):
        head = self._branch(branch)['head_rev']
        return [r for r in self._chain(head) if r['rev'] > after]

    def snapshot(self, rev=None, branch='main'):
        head = self._branch(branch)['head_rev']
        chain = self._chain(head)
        p = clone(self.initial)
        if rev is not None and rev == p['revision']:
            return p
        for r in chain:
            for k, _, v in parse(r['patches']):
                write(p, k, v)
            p['revision'] = r['rev']
            require(digest(p) == parse(r['receipt'])['resultDigest'], 'HASH_MISMATCH')
            if rev is not None and r['rev'] == rev:
                return p
        require(rev is None or p['revision'] == rev, 'REVISION_CONFLICT')
        return p

    def history(self, branch='main'):
        return [parse(r['receipt']) for r in self.rows(branch=branch)]

    def diff(self, a, b, branch='main'):
        return patches(self.snapshot(a, branch=branch), self.snapshot(b, branch=branch))

    def _store(self, old, new, receipt, actor, ops, branch='main', run_id=None):
        shape('receipt', receipt)
        if receipt['status'] == 'committed':
            self.db.execute(
                'INSERT INTO commits VALUES(?,?,?,?,?,?,?,?,?)',
                (new['revision'], branch, old['revision'], actor, run_id,
                 receipt['transactionId'], canonical(patches(old, new)),
                 canonical(ops), canonical(receipt)),
            )
            cur = self.db.execute(
                'UPDATE branches SET head_rev=? WHERE branch_id=? AND head_rev=?',
                (new['revision'], branch, old['revision']),
            )
            require(cur.rowcount == 1, 'REVISION_CONFLICT')

    def _existing(self, actor, branch, tx_id, payload):
        r = self.db.execute(
            'SELECT * FROM requests WHERE actor=? AND branch=? AND tx=?',
            (actor, branch, tx_id),
        ).fetchone()
        if r:
            require(r['request'] == canonical(payload), 'ID_REUSE')
            return parse(r['response'])
        return None

    def _remember(self, actor, branch, tx_id, payload, rc):
        self.db.execute(
            'INSERT INTO requests VALUES(?,?,?,?,?)',
            (actor, branch, tx_id, canonical(payload), canonical(rc)),
        )

    def branch_create(self, branch_id, from_branch='main', actor='assistant', run_id=None):
        require(branch_id != 'main', 'ID_REUSE', branch_id)
        with self.writer():
            exists = self.db.execute('SELECT 1 FROM branches WHERE branch_id=?', (branch_id,)).fetchone()
            require(exists is None, 'ID_REUSE', branch_id)
            src = self._branch(from_branch)
            self.db.execute(
                "INSERT INTO branches VALUES(?,?,?,?,?,?,'active')",
                (branch_id, src['head_rev'], src['head_rev'], from_branch, actor, run_id),
            )
            return dict(
                projectId=self.initial['projectId'], branchId=branch_id,
                parentBranch=from_branch, baseRevision=src['head_rev'],
                headRevision=src['head_rev'], author=actor, status='active',
                **({'runId': run_id} if run_id else {}),
            )

    def branch_commit(self, branch_id, t, actor='assistant'):
        require(branch_id != 'main', 'PERMISSION_DENIED', branch_id)
        shape('transaction', t)
        require(t['branchId'] == branch_id, 'SCOPE')
        with self.writer():
            br = self._branch(branch_id)
            require(br['status'] == 'active', 'SCOPE', branch_id)
            require(actor in (br['author'], 'human'), 'PERMISSION_DENIED')
            replay = self._existing(actor, branch_id, t['transactionId'], t)
            if replay:
                return replay
            old = self.snapshot(branch=branch_id)
            m = Project(old, branch=branch_id)
            rc = m.submit(t, actor, next_rev=self._next_rev())
            self._store(old, m.p, rc, actor, t['operations'], branch=branch_id, run_id=br['run_id'])
            self._remember(actor, branch_id, t['transactionId'], t, rc)
            return rc

    def branch_compare(self, branch_id, target_branch='main'):
        br = self._branch(branch_id)
        tgt = self._branch(target_branch)
        a = self.snapshot(branch=target_branch)
        b = self.snapshot(branch=branch_id)
        delta = patches(a, b)
        return dict(
            projectId=self.initial['projectId'], branchId=branch_id,
            targetBranchId=target_branch, baseRevision=br['base_rev'],
            branchHeadRevision=br['head_rev'], targetHeadRevision=tgt['head_rev'],
            pathCount=len(delta),
            changes=[dict(path=k, before=old, after=new) for k, old, new in delta[:128]],
        )

    def direct(self, t, actor='human'):
        require(actor == 'human', 'PERMISSION_DENIED')
        shape('transaction', t)
        require(t['branchId'] == 'main', 'SCOPE')
        with self.writer():
            replay = self._existing(actor, 'main', t['transactionId'], t)
            if replay:
                return replay
            old = self.snapshot(branch='main')
            m = Project(old, branch='main')
            rc = m.submit(t, actor, next_rev=self._next_rev())
            self._store(old, m.p, rc, actor, t['operations'], branch='main')
            self._remember(actor, 'main', t['transactionId'], t, rc)
            return rc

    def put_note(self, note_id, text, expected_rev, actor='human', namespace=None):
        ns = namespace or ('actor.' + actor)
        require(ns != 'system.review', 'PERMISSION_DENIED', ns)
        require(0 < len(text) <= 2048, 'INVALID_INPUT')
        with self.writer():
            head = self.snapshot(branch='main')
            require(head['revision'] == expected_rev, 'REVISION_CONFLICT')
            self.db.execute(
                'INSERT OR REPLACE INTO notes VALUES(?,?,?,?,?)',
                (ns, note_id, actor, expected_rev, text),
            )
            return dict(projectId=self.initial['projectId'], branchId='main',
                        namespace=ns, noteId=note_id, revision=expected_rev, actor=actor)

    def _row(self, pid, branch='main'):
        r = self.db.execute(
            'SELECT * FROM proposals WHERE project_id=? AND branch_id=? AND id=?',
            (self.initial['projectId'], branch, pid),
        ).fetchone()
        require(r is not None, 'NOT_FOUND')
        return r

    def get(self, pid, branch='main'):
        r = self._row(pid, branch=branch)
        t = parse(r['request'])
        out = dict(
            projectId=t['projectId'], branchId=branch, proposalId=pid,
            author=r['author'], runId=r['run_id'], baseRevision=t['baseRevision'],
            transactionDigest=digest(t), status=r['state'],
        )
        if r['reviewer']:
            out.update(reviewer=r['reviewer'], reason=r['reason'])
        if r['receipt']:
            out['receipt'] = parse(r['receipt'])
        shape('proposal', out)
        return out

    def stage(self, pid, actor, run, t):
        require(actor != 'human', 'SCOPE')
        with self.writer():
            shape('transaction', t)
            require(t['projectId'] == self.initial['projectId'] and t['branchId'] == 'main', 'SCOPE')
            owner = self.db.execute(
                'SELECT author FROM proposals WHERE project_id=? AND run_id=? LIMIT 1',
                (self.initial['projectId'], run),
            ).fetchone()
            require(not owner or owner['author'] == actor, 'SCOPE')
            existing = self.db.execute(
                'SELECT * FROM proposals WHERE project_id=? AND branch_id=? AND id=?',
                (self.initial['projectId'], 'main', pid),
            ).fetchone()
            if existing:
                require((existing['author'], existing['run_id'], existing['request']) ==
                        (actor, run, canonical(t)), 'ID_REUSE')
                return self.get(pid)
            base = self.snapshot(t['baseRevision'], branch='main')
            Project(base).submit(t, actor, dry=True)
            self.db.execute(
                "INSERT INTO proposals(project_id,branch_id,id,author,run_id,request,state) VALUES(?,'main',?,?,?,?,'pending')",
                (self.initial['projectId'], pid, actor, run, canonical(t)),
            )
            return self.get(pid)

    def _candidate(self, pid):
        try:
            return self._evaluate(pid)
        except Failure as e:
            if e.code not in ('REVISION_CONFLICT', 'ID_REUSE'):
                raise
            r = self._row(pid)
            head = self.snapshot(branch='main')
            review = dict(
                proposalId=pid, expectedRevision=head['revision'],
                requestDigest=digest(parse(r['request'])),
                author=r['author'], runId=r['run_id'], conflict=e.code,
            )
            review['reviewDigest'] = digest(review)
            return review, head, None, None

    def _evaluate(self, pid):
        r = self._row(pid)
        require(r['state'] == 'pending', 'STALE_REVIEW')
        t = parse(r['request'])
        # v4: check transactionId reuse early during review so decide() cannot surprise reviewer.
        existing_req = self.db.execute(
            'SELECT 1 FROM requests WHERE actor=? AND branch=? AND tx=?',
            (r['author'], 'main', t['transactionId']),
        ).fetchone()
        require(existing_req is None, 'ID_REUSE')
        base = self.snapshot(t['baseRevision'], branch='main')
        head = self.snapshot(branch='main')
        paths = [k for row in self.rows(t['baseRevision'], branch='main')
                 for k, _, _ in parse(row['patches'])]
        compatible(base, head, t, paths)
        m = Project(head)
        rc = m.submit(dict(t, baseRevision=head['revision']), r['author'], next_rev=self._next_rev())
        if t['baseRevision'] != head['revision']:
            rc['rebasedFrom'] = t['baseRevision']
        rc.update(runId=r['run_id'], approvedBy='human')
        review = dict(
            proposalId=pid, expectedRevision=head['revision'], requestDigest=digest(t),
            resultDigest=rc['resultDigest'], author=r['author'], runId=r['run_id'],
            paths=rc['paths'], pathCount=rc['pathCount'],
        )
        review['reviewDigest'] = digest(review)
        return review, head, m.p, rc

    def review(self, pid):
        with self.writer():
            return self._candidate(pid)[0]

    def decide(self, pid, review, decision, reason, actor='human'):
        require(actor == 'human', 'PERMISSION_DENIED')
        require(decision in ('accept', 'reject') and 0 < len(reason) <= 1000, 'INVALID_INPUT')
        with self.writer():
            r = self._row(pid)
            t = parse(r['request'])
            if r['state'] != 'pending':
                require(r['review_digest'] == review['reviewDigest'] and
                        r['state'] == decision + 'ed' and r['reason'] == reason, 'STALE_REVIEW')
                return self.get(pid)
            current, old, new, rc = self._candidate(pid)
            require(review == current, 'STALE_REVIEW')
            if decision == 'accept':
                require('conflict' not in current, current.get('conflict', 'REVISION_CONFLICT'))
                require(self._existing(r['author'], 'main', t['transactionId'], t) is None, 'ID_REUSE')
                self._store(old, new, rc, r['author'], t['operations'], branch='main', run_id=r['run_id'])
                self._remember(r['author'], 'main', t['transactionId'], t, rc)
            else:
                self.db.execute(
                    "INSERT INTO notes VALUES('system.review',?,?,?,?)",
                    ('rejection_' + pid, actor, old['revision'], reason),
                )
            self.db.execute(
                'UPDATE proposals SET state=?,reviewer=?,reason=?,receipt=?,review_digest=? WHERE project_id=? AND branch_id=? AND id=?',
                (decision + 'ed', actor, reason,
                 canonical(rc) if decision == 'accept' else None,
                 review['reviewDigest'], self.initial['projectId'], 'main', pid),
            )
            return self.get(pid)

    def revert(self, run_id, expected, actor='human', apply=False, transaction_id=None):
        require(actor == 'human', 'PERMISSION_DENIED')
        tx_id = transaction_id or f'revert_{run_id}_{expected}'
        req_payload = dict(action='run.revert', branchId='main', runId=run_id,
                           expectedRevision=expected, transactionId=tx_id)
        with self.writer():
            if apply:
                replay = self._existing(actor, 'main', tx_id, req_payload)
                if replay:
                    return replay
            old = self.snapshot(branch='main')
            require(old['revision'] == expected, 'REVISION_CONFLICT')
            p = clone(old)
            later = set()
            later_clip_automation = set()
            later_transition_clips = set()
            found = False

            for row in reversed(self.rows(branch='main')):
                changes = parse(row['patches'])
                if row['run_id'] != run_id:
                    for k, _, after in changes:
                        later.add(k)
                        parts = k.split('/')
                        if len(parts) >= 6 and parts[1] == 'sequences' and parts[3] == 'clips':
                            if parts[5] in ('effects', 'fades'):
                                later_clip_automation.add((parts[2], parts[4]))
                        if len(parts) >= 5 and parts[1] == 'sequences' and parts[3] == 'transitions':
                            seq_name = parts[2]
                            tr_obj = after[0] if (after and isinstance(after[0], dict)) else None
                            if tr_obj:
                                for side in ('left', 'right'):
                                    if side in tr_obj:
                                        later_transition_clips.add((seq_name, tr_obj[side]))
                    continue

                found = True
                for k, before, after in reversed(changes):
                    parts = k.split('/')
                    # Semantic read-set guard: reverting clip-local timing under later automation or transitions.
                    if len(parts) >= 6 and parts[1] == 'sequences' and parts[3] == 'clips':
                        pair_id = (parts[2], parts[4])
                        if parts[5] in ('start', 'sourceIn', 'speed') and pair_id in later_clip_automation:
                            require(False, 'REVERT_CONFLICT', k)
                        if parts[5] in ('start', 'length', 'sourceIn', 'speed') and pair_id in later_transition_clips:
                            require(False, 'REVERT_CONFLICT', k)

                    overlap = any(x == k or x.startswith(k + '/') or k.startswith(x + '/') for x in later)

                    # Lock checks for touched clips/tracks.
                    if len(parts) >= 5 and parts[1] == 'sequences' and parts[3] == 'clips':
                        s = p['sequences'].get(parts[2], {})
                        c = s.get('clips', {}).get(parts[4], {})
                        for item in [c] + [v for v in before if isinstance(v, dict)]:
                            lane = item.get('trackId')
                            if lane:
                                require(not s.get('tracks', {}).get(lane, {}).get('locked'), 'TRACK_LOCKED')

                    # Smart order-array inversion for effectOrder/trackOrder when run only inserted items.
                    if overlap and _is_order_path(k) and before and after:
                        cur = value(p, k)
                        merged = _invert_order_array(cur[0], before[0], after[0]) if cur else None
                        require(merged is not None, 'REVERT_CONFLICT', k)
                        write(p, k, [merged])
                        continue

                    require(not overlap and value(p, k) == after, 'REVERT_CONFLICT', k)
                    write(p, k, before)

            require(found, 'NOT_FOUND')
            check(p)
            delta = patches(old, p)
            require(delta, 'NO_UNDO')
            p['revision'] = self._next_rev()
            check(p)
            rc = dict(
                actor=actor, timestamp=now(), status='committed' if apply else 'valid',
                transactionId=tx_id, previousRevision=expected, revision=p['revision'],
                resultDigest=digest(p), paths=[x[0] for x in delta[:128]], pathCount=len(delta),
            )
            if apply:
                self._store(old, p, rc, actor, [dict(op='run.revert', runId=run_id)], branch='main')
                self._remember(actor, 'main', tx_id, req_payload, rc)
            return rc
