"""Single-source MCP catalog generator: builds BOTH compact discovery (mcp-tools.json)
and full validated input/output contracts (expanded-tools.json) for all 22 tools."""


def build(g):
    save = g['save']
    obj = g['obj']
    seq = g['seq']
    pick = g['pick']
    integer = g['integer']
    string = g['string']
    val = g['val']
    union = g['union']
    doc = g['doc']
    byid = g['byid']
    order = g['order']
    I = g['I']
    H = g['H']
    B = g['B']
    N = g['N']
    P = g['P']
    Rate = g['Rate']
    E = g['E']
    D = g['D']
    LIMIT = g['LIMIT']
    txbody = g['txbody']
    tdef = g['tdef']
    receipt = g['receipt']
    clip = g['clip']
    track = g['track']
    num = g['num']

    # Compact discovery primitives (omit ID regexes and full transaction defs for token budget).
    ID = {'type': 'string', 'minLength': 1, 'maxLength': 80}
    CUR_C = {'type': 'string', 'minLength': 1, 'maxLength': 256}
    CUR_E = string(256)
    n = integer()
    p = integer(1)
    signed = integer(-LIMIT, LIMIT)

    # ---- Intent schema (v4: 5 host-compiled editorial intents) ----
    def intent_schema(id_t):
        trim_to = obj({'kind': val('trim.linked'), 'sequenceId': id_t, 'clipId': id_t,
                       'edge': pick('head', 'tail'), 'toFrame': n},
                      {'mode': pick('place', 'ripple')})
        trim_delta = obj({'kind': val('trim.linked'), 'sequenceId': id_t, 'clipId': id_t,
                          'edge': pick('head', 'tail'), 'deltaFrames': signed},
                         {'mode': pick('place', 'ripple')})
        move_l = obj({'kind': val('move.linked'), 'sequenceId': id_t, 'clipId': id_t,
                      'toStartFrame': n}, {'targetTrackId': id_t})
        split_l = obj({'kind': val('split.linked'), 'sequenceId': id_t, 'clipId': id_t,
                       'atFrame': p,
                       'rightIds': dict(type='object', propertyNames=id_t,
                                        additionalProperties=id_t, minProperties=1, maxProperties=1000)})
        remove_l = obj({'kind': val('remove.linked'), 'sequenceId': id_t, 'clipId': id_t,
                        'mode': pick('lift', 'ripple')})
        roll_c = obj({'kind': val('roll.cut'), 'sequenceId': id_t,
                      'leftClipId': id_t, 'rightClipId': id_t, 'toFrame': n},
                     {'includeLinked': B})
        return union(trim_to, trim_delta, move_l, split_l, remove_l, roll_c)

    intent_expanded = intent_schema(I)
    save('schemas/intent.schema.json', doc('intent', intent_expanded))
    # Compact intent for discovery keeps top-level discriminant readable without inflating bytes.
    intent_compact = obj(
        {'kind': pick('trim.linked', 'move.linked', 'split.linked', 'remove.linked', 'roll.cut'),
         'sequenceId': ID},
        {'clipId': ID, 'leftClipId': ID, 'rightClipId': ID, 'edge': pick('head', 'tail'),
         'toFrame': n, 'deltaFrames': signed, 'toStartFrame': n, 'targetTrackId': ID,
         'atFrame': p, 'rightIds': {'type': 'object', 'additionalProperties': ID},
         'mode': pick('place', 'ripple', 'lift'), 'includeLinked': B},
    )

    # ---- Shared standalone schemas ----
    state = pick('pending', 'accepted', 'rejected')
    proposal = obj(
        {'projectId': I, 'branchId': I, 'proposalId': I, 'runId': I, 'author': string(128),
         'baseRevision': N, 'status': state, 'transactionDigest': H},
        {'reviewer': string(128), 'reason': string(1000), 'receipt': receipt},
    )
    save('schemas/proposal.schema.json', doc('proposal', proposal))

    index_doc = obj({
        'version': val(1), 'assetHash': H, 'streamId': I, 'timeBase': Rate,
        'origin': integer(-LIMIT), 'endExclusive': integer(-LIMIT),
        'pts': seq(integer(-LIMIT), 1, 10000000),
    })
    save('schemas/index.schema.json', doc('index', index_doc))

    # ---- Shared output building blocks ----
    units_map = obj({
        'fps': Rate, 'audioRate': val(48000),
        'tracks': dict(type='object', propertyNames=I, additionalProperties=pick('frame', 'sample')),
        'sourceIn': val('rational_seconds'), 'speed': val('ratio'),
    })
    review_out = obj(
        {'proposalId': I, 'expectedRevision': N, 'requestDigest': H, 'author': string(128),
         'runId': I, 'reviewDigest': H},
        {'resultDigest': H, 'paths': seq(string(500)), 'pathCount': N,
         'conflict': string(64), 'warnings': seq(string(500), 0, 100)},
    )
    change_entry = obj({'clipId': I, 'unit': pick('frame', 'sample'), 'before': N, 'after': N},
                       {'edge': pick('head', 'tail'), 'action': pick('trim', 'move', 'split', 'remove')})
    diff_entry = obj({'path': string(500), 'before': {'type': 'array', 'maxItems': 1},
                      'after': {'type': 'array', 'maxItems': 1}},
                     {'oldUnit': pick('frame', 'sample'), 'newUnit': pick('frame', 'sample')})
    span_out = obj({'startSample': N, 'endSample': P}, {'confidence': num(0, 1)})
    branch_info = obj({
        'projectId': I, 'branchId': I, 'baseRevision': N, 'headRevision': N,
        'author': string(128), 'status': pick('active', 'merged', 'abandoned'),
    }, {'parentBranch': I, 'runId': I})

    # ---- Unified 22-tool catalog ----
    brief_tx = {'type': 'object', 'required': [
        'apiVersion', 'projectId', 'branchId', 'transactionId',
        'baseRevision', 'operations', 'description',
    ]}
    compact_tools = []
    expanded_tools = []

    def add_tool(name, desc, c_req, e_req, out_schema, c_opt=None, e_opt=None, idef=None, odef=None):
        compact_tools.append(dict(name=name, description=desc, inputSchema=obj(c_req, c_opt)))
        expanded_tools.append(dict(
            name=name, description=desc,
            inputSchema=doc('input-' + name, obj(e_req, e_opt), idef),
            outputSchema=doc('output-' + name, out_schema, odef),
        ))

    br_c = {'projectId': ID, 'branchId': ID}
    br_e = {'projectId': I, 'branchId': I}
    vw_c = br_c | {'revision': n, 'sequenceId': ID}
    vw_e = br_e | {'revision': N, 'sequenceId': I}
    pid_c = br_c | {'proposalId': ID}
    pid_e = br_e | {'proposalId': I}
    span_c = {'startFrame': n, 'endFrame': p}
    span_e = {'startFrame': N, 'endFrame': P}

    add_tool(
        'project_inspect', 'Read head, branches and capabilities.',
        br_c, br_e,
        obj(br_e | {'revision': N, 'name': string(), 'mainSequenceId': I,
                    'sequenceIds': order(), 'missingFeatures': seq(E)},
            {'branches': seq(I), 'authorizedProfile': string(128)}),
    )
    add_tool(
        'timeline_query', 'Read clips with explicit frame or sample units.',
        vw_c | span_c, vw_e | span_e,
        obj({'revision': N, 'units': units_map,
             'data': obj(vw_e | {'clips': byid(clip), 'clipOrder': order(),
                                 'tracks': byid(track), 'trackOrder': order()})},
            {'nextCursor': CUR_E}),
        {'cursor': CUR_C, 'limit': integer(1, 100)},
        {'cursor': CUR_E, 'limit': integer(1, 100)},
        None, {'effect': D['effect']},
    )
    add_tool(
        'history_list', 'Recent commits, actors and run IDs.',
        br_c, br_e,
        obj(br_e | {'receipts': seq(receipt, 0, 100)}, {'nextBeforeRevision': N}),
        {'beforeRevision': n}, {'beforeRevision': N},
    )
    add_tool(
        'project_diff', 'Read changes between two revisions.',
        br_c | {'fromRevision': n, 'toRevision': n},
        br_e | {'fromRevision': N, 'toRevision': N},
        obj(br_e | {'fromRevision': N, 'toRevision': N, 'pathCount': N,
                    'changes': seq(diff_entry, 0, 128)},
            {'nextCursor': CUR_E, 'scoped': B}),
        {'cursor': CUR_C}, {'cursor': CUR_E},
    )
    add_tool(
        'edit_compile', 'Expand an editorial intent into typed operations for review.',
        br_c | {'baseRevision': n, 'transactionId': ID, 'intent': intent_compact},
        br_e | {'baseRevision': N, 'transactionId': I, 'intent': intent_expanded},
        obj({'transaction': txbody, 'changes': seq(change_entry), 'preview': receipt}),
        None, None, None, tdef,
    )
    add_tool(
        'schema_get', 'Fetch one operation or contract by name.',
        {'name': ID | {'maxLength': 128}}, {'name': string(128)},
        obj({'version': string(64), 'name': string(128), 'digest': H, 'schema': {'type': 'object'}}),
    )
    add_tool(
        'project_validate', 'Dry-run one full transaction without writing.',
        {'transaction': brief_tx}, {'transaction': txbody},
        receipt, None, None, tdef,
    )
    add_tool(
        'project_commit', 'Direct authorized branch write only.',
        {'transaction': brief_tx}, {'transaction': txbody},
        receipt, None, None, tdef,
    )
    add_tool(
        'proposal_stage', 'Save an immutable proposal from an agent run.',
        {'transaction': brief_tx, 'runId': ID, 'proposalId': ID},
        {'transaction': txbody, 'runId': I, 'proposalId': I},
        proposal, None, None, tdef,
    )
    add_tool(
        'proposal_get', 'Poll proposal status and reviewer feedback.',
        pid_c, pid_e, proposal,
    )
    add_tool(
        'proposal_list', 'List proposals by target branch.',
        br_c, br_e,
        obj(br_e | {'proposals': seq(proposal, 0, 100)}, {'nextCursor': CUR_E}),
        {'cursor': CUR_C}, {'cursor': CUR_E},
    )
    add_tool(
        'proposal_review', 'Revalidate and return a fresh review digest.',
        pid_c, pid_e, review_out,
    )
    add_tool(
        'proposal_decide', 'Reviewer only. Bind approval or rejection to current review.',
        pid_c | {'reviewDigest': H, 'expectedRevision': n,
                 'decision': pick('accept', 'reject'), 'reason': string(1000)},
        pid_e | {'reviewDigest': H, 'expectedRevision': N,
                 'decision': pick('accept', 'reject'), 'reason': string(1000)},
        proposal,
    )
    add_tool(
        'run_revert', 'Propose selective reversal preserving independent edits.',
        br_c | {'runId': ID, 'expectedRevision': n},
        br_e | {'runId': I, 'expectedRevision': N},
        receipt,
        {'transactionId': ID}, {'transactionId': I},
    )
    add_tool(
        'branch_create', 'Create a private multi-edit branch from an existing branch.',
        br_c | {'fromBranchId': ID}, br_e | {'fromBranchId': I},
        branch_info,
        {'runId': ID}, {'runId': I},
    )
    add_tool(
        'branch_compare', 'Compare a private branch against a target branch.',
        br_c | {'targetBranchId': ID}, br_e | {'targetBranchId': I},
        obj(br_e | {'targetBranchId': I, 'baseRevision': N, 'branchHeadRevision': N,
                    'targetHeadRevision': N, 'pathCount': N, 'changes': seq(diff_entry, 0, 128)},
            {'nextCursor': CUR_E}),
        {'cursor': CUR_C}, {'cursor': CUR_E},
    )
    add_tool(
        'claim_range', 'Reserve an advisory range for at most five minutes.',
        vw_c | span_c | {'ttlSeconds': integer(1, 300)},
        vw_e | span_e | {'ttlSeconds': integer(1, 300)},
        obj(vw_e | span_e | {'claimId': I, 'owner': string(128), 'expiresUtc': string(40)}),
    )
    add_tool(
        'note_put', 'Save a scoped editorial note.',
        br_c | {'noteId': ID, 'text': string(2048), 'expectedRevision': n},
        br_e | {'noteId': I, 'text': string(2048), 'expectedRevision': N},
        obj(br_e | {'namespace': string(128), 'noteId': I, 'revision': N, 'actor': string(128)}),
    )
    add_tool(
        'audio_summary', 'Return measured loudness, silence and speech ranges.',
        vw_c | span_c, vw_e | span_e,
        obj({'revision': N, 'units': units_map,
             'data': obj(vw_e | {'startSample': N, 'endSample': P,
                                 'source': pick('post-mix', 'dry-track'),
                                 'analysisVersion': string(64),
                                 'integratedLufs': union({'type': 'number'}, {'type': 'null'}),
                                 'truePeakDbtp': union({'type': 'number'}, {'type': 'null'}),
                                 'silence': seq(span_out), 'speech': seq(span_out)},
                         {'missingReason': string(256)})}),
    )
    add_tool(
        'preview_contact_sheet', 'Sample up to 24 immutable frames.',
        vw_c | {'frames': seq(n, 1, 24)}, vw_e | {'frames': seq(N, 1, 24)},
        obj(vw_e | {'artifactId': I, 'uri': string(), 'frames': seq(N, 1, 24),
                    'color': string(160), 'quality': pick('proxy', 'original', 'diagnostic')},
            {'warnings': seq(string(256), 0, 64)}),
    )
    add_tool(
        'preview_get_frame', 'Get one immutable frame artifact.',
        vw_c | {'frame': n, 'maxWidth': integer(32, 1920)},
        vw_e | {'frame': N, 'maxWidth': integer(32, 1920)},
        obj(vw_e | {'frame': N, 'artifactId': I, 'uri': string(),
                    'color': string(160), 'quality': pick('proxy', 'original', 'diagnostic')},
            {'warnings': seq(string(256), 0, 64)}),
    )
    add_tool(
        'job_status', 'Get project-scoped job state and artifact IDs.',
        br_c | {'jobId': ID}, br_e | {'jobId': I},
        obj({'jobId': I, 'state': pick('queued', 'running', 'succeeded', 'failed',
                                       'cancel_requested', 'cancelled', 'interrupted'),
             'artifactIds': order()}, {'progress': num(0, 1)}),
    )

    save('schemas/mcp-tools.json', {'tools': compact_tools})
    save('schemas/expanded-tools.json', {'tools': expanded_tools})
