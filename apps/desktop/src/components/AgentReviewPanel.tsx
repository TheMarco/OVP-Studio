import type { Proposal, ReviewResult } from '../types';

interface AgentReviewPanelProps {
  onConnect?: () => void;
  currentRevision: number;
  proposals: Proposal[];
  selectedProposalId: string | null;
  review: ReviewResult | null;
  compareActive: boolean;
  activeBranch: string;
  onSimulateProposal: (kind: 'trim-linked' | 'grade-ev' | 'dissolve') => void;
  onSelectProposal: (proposalId: string) => void;
  onRefreshReview: (proposalId: string) => void;
  onToggleCompare: (proposalId: string) => void;
  onPreviewCut?: (proposalId: string, review: ReviewResult) => void;
  onApprove: (proposalId: string, review: ReviewResult) => void;
  onOpenReject: (proposalId: string) => void;
  onRevertRun: (runId: string, revision: number) => void;
  onSwitchBranch: (branchId: string) => void;
}

export function AgentReviewPanel({
  onConnect,
  currentRevision,
  proposals,
  selectedProposalId,
  review,
  compareActive,
  activeBranch,
  onSimulateProposal,
  onSelectProposal,
  onRefreshReview,
  onToggleCompare,
  onPreviewCut,
  onApprove,
  onOpenReject,
  onRevertRun,
  onSwitchBranch,
}: AgentReviewPanelProps) {
  const statusBadge = (p: Proposal) => {
    if (p.status === 'accepted') return { label: 'Accepted', cls: 'pill-committed' };
    if (p.status === 'rejected') return { label: 'Rejected', cls: '' };
    if (selectedProposalId === p.proposalId && review?.conflict) {
      return { label: 'Conflict', cls: 'pill-danger' };
    }
    if (selectedProposalId === p.proposalId && review && review.expectedRevision !== currentRevision) {
      return { label: 'Needs refresh', cls: 'pill-danger' };
    }
    if (p.baseRevision !== currentRevision) {
      return { label: `Rebase r${p.baseRevision}→r${currentRevision}`, cls: 'pill-pending' };
    }
    return { label: 'Awaiting review', cls: 'pill-pending' };
  };

  return (
    <>
      {activeBranch !== 'main' ? <div className="card">
        <p>Switch to the Original Cut to compare and approve proposals.</p>
        <button type="button" className="btn btn-sm" onClick={() => onSwitchBranch('main')}>
          Review on Original Cut
        </button>
      </div> : <>
      {onConnect ? <div className="card">
        <div className="card-title-row">
          <span className="panel-title">Agent access</span>
          <button className="btn btn-sm" onClick={onConnect}>Connect Agent</button>
        </div>
        <p>Play agent edits on the timeline. For a proposed change, choose Preview on Timeline before deciding.</p>
      </div> : <div className="card">
        <div className="card-title-row">
          <span className="panel-title">Stage Test Agent Proposal (MCP)</span>
          <span className="pill">actor: assistant</span>
        </div>
        <p style={{ margin: 0, fontSize: '11px', color: 'var(--text-secondary)' }}>
          Simulate a least-privilege MCP assistant staging a proposal without writing to{' '}
          the Original Cut. Then edit manually to test stale-review rejection, rebase refresh, before/after compare, and selective revert.
        </p>
        <div style={{ display: 'flex', flexWrap: 'wrap', gap: '6px' }}>
          <button
            type="button"
            className="btn btn-sm btn-pending"
            onClick={() => onSimulateProposal('trim-linked')}
          >
            + Stage Linked Trim (-12f)
          </button>
          <button
            type="button"
            className="btn btn-sm btn-pending"
            onClick={() => onSimulateProposal('grade-ev')}
          >
            + Stage Grade (+0.8 EV)
          </button>
          <button
            type="button"
            className="btn btn-sm btn-pending"
            onClick={() => onSimulateProposal('dissolve')}
          >
            + Stage 8f Dissolve
          </button>
        </div>
      </div>}

      <div className="card">
        <div className="card-title-row">
          <span className="panel-title">Staged Proposals ({proposals.length})</span>
          <span className="pill mono">head r{currentRevision}</span>
        </div>

        {proposals.length === 0 ? (
          <div style={{ fontSize: '12px', color: 'var(--text-muted)' }}>
            No proposals yet. Ask your agent to suggest an edit.
          </div>
        ) : (
          proposals.map((p) => {
            const badge = statusBadge(p);
            const isSel = selectedProposalId === p.proposalId && review?.proposalId === p.proposalId;
            const stale = Boolean(isSel && review && review.expectedRevision !== currentRevision);

            return (
              <div
                key={p.proposalId}
                className={`card ${isSel ? 'card-pending' : ''}`}
                style={{ background: 'var(--bg-surface)' }}
              >
                <div className="card-title-row">
                  <button
                    type="button"
                    className="btn btn-sm"
                    style={{ border: 'none', padding: 0, background: 'transparent', fontWeight: 600 }}
                    onClick={() => onSelectProposal(p.proposalId)}
                  >
                    {p.proposalId} • run {p.runId}
                  </button>
                  <span className={`pill ${badge.cls}`}>{badge.label}</span>
                </div>

                <div className="meta-grid">
                  <span className="meta-label">Author</span>
                  <span className="meta-val">{p.author}</span>
                  <span className="meta-label">Staged at</span>
                  <span className="meta-val">rev r{p.baseRevision}</span>
                  <span className="meta-label">Tx Digest</span>
                  <span className="meta-val">{p.transactionDigest.slice(0, 16)}…</span>
                </div>

                {p.status === 'pending' && (
                  <div style={{ display: 'flex', flexWrap: 'wrap', gap: '6px' }}>
                    {!isSel && (
                      <button
                        type="button"
                        className="btn btn-sm btn-pending"
                        onClick={() => onSelectProposal(p.proposalId)}
                      >
                        Review &amp; Inspect
                      </button>
                    )}

                    {isSel && review && (
                      <>
                        <div style={{ width: '100%', display: 'flex', flexDirection: 'column', gap: '4px' }}>
                          <div className="diff-item">
                            reviewDigest: {review.reviewDigest.slice(0, 20)}… (rev r{review.expectedRevision})
                          </div>
                          {review.conflict && (
                            <div className="diff-item" style={{ color: 'var(--accent-danger)', borderColor: 'var(--accent-danger)' }}>
                              CONFLICT: {review.conflict}
                            </div>
                          )}
                          {review.warnings?.map((w, i) => (
                            <div key={i} className="diff-item" style={{ color: 'var(--accent-pending)' }}>
                              {w}
                            </div>
                          ))}
                          {review.paths && review.paths.length > 0 && (
                            <div className="diff-item">
                              Touched paths ({review.paths.length}): {review.paths.join(', ')}
                            </div>
                          )}
                        </div>

                        {onPreviewCut && <button type="button" className="btn btn-sm"
                          title="Open a playable alternate without changing Original or accepting this proposal."
                          disabled={!!review.conflict || review.expectedRevision !== currentRevision}
                          onClick={() => onPreviewCut(p.proposalId, review)}>Preview on Timeline</button>}
                        <button
                          type="button"
                          className={`btn btn-sm ${compareActive ? 'btn-active' : ''}`}
                          onClick={() => onToggleCompare(p.proposalId)}
                        >
                          {compareActive ? 'Comparing Frame' : 'Before / After Wipe'}
                        </button>

                        <button
                          type="button"
                          className={`btn btn-sm ${stale ? 'btn-pending' : ''}`}
                          onClick={() => onRefreshReview(p.proposalId)}
                        >
                          {stale ? 'Refresh Stale Review' : 'Re-check Rebase'}
                        </button>

                        <button
                          type="button"
                          className="btn btn-sm btn-primary"
                          disabled={Boolean(review.conflict)}
                          onClick={() => onApprove(p.proposalId, review)}
                        >
                          Approve &amp; Commit
                        </button>

                        <button
                          type="button"
                          className="btn btn-sm btn-danger"
                          onClick={() => onOpenReject(p.proposalId)}
                        >
                          Reject…
                        </button>
                      </>
                    )}
                  </div>
                )}

                {p.status === 'accepted' && p.receipt && (
                  <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: '8px' }}>
                    <span className="mono" style={{ fontSize: '11px', color: 'var(--accent-committed)' }}>
                      Committed at r{p.receipt.revision}
                      {p.receipt.rebasedFrom !== undefined ? ` (rebased from r${p.receipt.rebasedFrom})` : ''}
                    </span>
                    <button
                      type="button"
                      className="btn btn-sm btn-danger"
                      disabled={activeBranch !== 'main'} onClick={() => onRevertRun(p.runId, p.receipt!.revision)}
                    >
                      Selective Revert Run
                    </button>
                  </div>
                )}

                {p.status === 'rejected' && p.reason && (
                  <div style={{ fontSize: '11px', color: 'var(--text-muted)' }}>Reason: {p.reason}</div>
                )}
              </div>
            );
          })
        )}
      </div>

      </>}

    </>
  );
}
