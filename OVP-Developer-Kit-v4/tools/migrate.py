"""Lossless v3 (3.0.0-draft.1) to v4 (4.0.0-draft.1) project migration."""
from reference import clone, check, require
from digest import digest

V3 = '3.0.0-draft.1'
V4 = '4.0.0-draft.1'


def migrate_v3_to_v4(doc):
    """Copy a v3 snapshot and move asset.duration onto every non-still stream."""
    require(isinstance(doc, dict) and doc.get('format') == 'ovp', 'SCHEMA_INVALID')
    require(doc.get('schemaVersion') == V3, 'UNSUPPORTED_FEATURE', str(doc.get('schemaVersion')))
    old_digest = digest(doc)
    out = clone(doc)
    out['schemaVersion'] = V4
    migrated_streams = []
    warnings = []
    for aid, asset in out.get('assets', {}).items():
        dur = asset.pop('duration', None)
        for sid, st in asset.get('streams', {}).items():
            if st.get('kind') != 'still':
                require(dur is not None, 'MISSING_DURATION', aid + '/' + sid)
                st['duration'] = clone(dur)
                migrated_streams.append(f'{aid}/{sid}')
        if dur is not None and all(st.get('kind') == 'still' for st in asset.get('streams', {}).values()):
            warnings.append(f'Dropped unused asset duration on still-only asset {aid}')
    check(out)
    report = {
        'fromVersion': V3,
        'toVersion': V4,
        'oldDigest': old_digest,
        'newDigest': digest(out),
        'migratedStreams': sorted(migrated_streams),
        'warnings': warnings,
    }
    return out, report
