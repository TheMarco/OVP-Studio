"""Additional OVP op definitions and pure command handlers. Called on a private draft."""
def add_ops(g):
    clip, track, seq = g['C'], g['T'], g['S']
    ident, pick = g['I'], g['pick']
    # The selected effect descriptor supplies the tighter per-parameter range.
    value = g['param']((-3600, 3600, 0, 1, ''))
    value['oneOf'][0].pop('default', None)
    return {
        'clip.rename': clip | {'name': g['string']()},
        'clip.speed': clip | {'speed': g['Rate']},
        'clip.link': clip | {'linkGroup': g['union'](ident, {'type': 'null'})},
        'clip.fade': clip | {'edge': pick('head', 'tail'), 'length': g['N']},
        'effect.param': clip | {'effectId': ident, 'param': ident, 'value': value},
        'asset.remove': {'assetId': ident},
        'sequence.remove': dict(seq),
        'style.remove': {'styleId': ident},
        'track.remove': dict(track),
        'sequence.time': seq | {
            'mode': pick('insert', 'remove'), 'atFrame': g['N'], 'frameCount': g['P']
        },
    }


def _remove_entity(p, o):
    from reference import key, require
    kind = o['op'].split('.')[0]
    field = kind + 'Id'
    target = o[field]
    entities = p[kind + 's']
    entity = key(entities, target)
    for sequence in p['sequences'].values():
        for clip in sequence['clips'].values():
            require(clip['source'].get(field) != target, 'IN_USE', target)
    if kind == 'asset':
        for asset in p['assets'].values():
            require(target not in asset['provenance']['parents'], 'IN_USE', target)
    if kind == 'sequence':
        require(target != p['mainSequenceId'], 'IN_USE', target)
        require(not any(t['locked'] for t in entity['tracks'].values()), 'TRACK_LOCKED', target)
    del entities[target]


def _time(s, o):
    """Plan edit before mutating. Never move half of a crossing clip implicitly."""
    from reference import frame_sample, rat, key, require, end, unlocked, MAX
    a = o['atFrame']
    b = a + o['frameCount']
    require(b <= MAX, 'NUMBER_RANGE')
    fps = rat(s['fps'])
    bounds = (frame_sample(a, fps), frame_sample(b, fps))
    insert = o['mode'] == 'insert'
    clips = s['clips']
    shifts, drops = {}, set()
    for cid, clip in clips.items():
        track = clip['trackId']
        audio = key(s['tracks'], track)['kind'] == 'audio'
        lo, hi = bounds if audio else (a, b)
        if end(clip) <= lo or hi == lo:
            continue
        unlocked(s, track)
        start = clip['start']
        require(start >= lo, 'TIME_CROSSING', cid)
        if insert:
            shifts[cid] = hi - lo
        elif start >= hi:
            shifts[cid] = lo - hi
        else:
            require(end(clip) <= hi, 'TIME_CROSSING', cid)
            drops.add(cid)
    for tid, transition in s['transitions'].items():
        left, right = transition['left'], transition['right']
        require(left not in drops and right not in drops and
                shifts.get(left, 0) == shifts.get(right, 0), 'DETACH_TRANSITION', tid)
    for cid in drops:
        del clips[cid]
    for cid, shift in shifts.items():
        clips[cid]['start'] += shift


def extra(p, o):
    from reference import clone, key, require, unlocked
    name = o['op']
    if name in ('asset.remove', 'sequence.remove', 'style.remove'):
        _remove_entity(p, o)
        return True
    if name not in ('clip.rename', 'clip.speed', 'clip.link', 'clip.fade', 'effect.param',
                    'track.remove', 'sequence.time'):
        return False
    s = key(p['sequences'], o['sequenceId'])
    if name == 'sequence.time':
        _time(s, o)
        return True
    if name == 'track.remove':
        track = o['trackId']
        unlocked(s, track)
        require(not any(c['trackId'] == track for c in s['clips'].values()), 'IN_USE', track)
        s['trackOrder'].remove(track)
        del s['tracks'][track]
        return True
    c = key(s['clips'], o['clipId'])
    unlocked(s, c['trackId'])
    if name == 'clip.rename':
        c['name'] = o['name']
    elif name == 'clip.speed':
        c['speed'] = clone(o['speed'])
    elif name == 'clip.link':
        if o['linkGroup'] is None:
            c.pop('linkGroup', None)
        else:
            c['linkGroup'] = o['linkGroup']
    elif name == 'clip.fade':
        if o['length']:
            c.setdefault('fades', {})[o['edge']] = o['length']
        elif 'fades' in c:
            c['fades'].pop(o['edge'], None)
            if not c['fades']:
                del c['fades']
    elif name == 'effect.param':
        fx = key(c['effects'], o['effectId'])
        key(fx['params'], o['param'])
        fx['params'][o['param']] = clone(o['value'])
    return True
