import type { BranchCompare, Receipt } from '../types';
import { cutName } from '../projectFormat';

interface CutsProps {
  agentAccess: boolean;
  toggleAgent: () => void;
  branches: string[];
  activeBranch: string;
  comparison: BranchCompare | null;
  merging: boolean;
  onSwitch: (branch: string) => void;
  onNew: () => void;
  onCompare: (branch: string) => void;
  onMerge: (branch: string) => void;
}

export function CutsPanel({branches, activeBranch, agentAccess, toggleAgent, comparison, merging, onSwitch, onNew, onCompare, onMerge}: CutsProps) {
  return <div className="cuts-panel">
    <h2>Cuts</h2>
    <strong data-help="cut-view">Viewing {cutName(activeBranch)}</strong>
    <p>{agentAccess
      ? 'Agents with permission can work on Original and their own drafts.'
      : 'Original access is paused. If an agent created this cut, it can keep working here.'}</p>
    {activeBranch !== 'main' && (
      <button type="button" className="btn" onClick={toggleAgent}>
        {agentAccess ? 'Pause agents on Original' : 'Allow agents on Original'}
      </button>
    )}
    <p>Try another edit of this project. Each cut keeps its own timeline.</p>
    <button data-help="cut-create" className="btn btn-primary" disabled={merging} onClick={onNew}>New Alternate Cut…</button>
    <div data-help="cut-versions" style={{display:'grid',gap:10}}>
      {cutRow('main')}
      {branches.some(cut=>cut!=='main') && <div data-help="cut-alternates" style={{display:'grid',gap:10}}>
        {branches.filter(cut=>cut!=='main').map(cutRow)}
      </div>}
    </div>
  </div>;

  function cutRow(cut:string) {
      const name = cutName(cut);
      const selected = activeBranch === cut;
      const summary = comparison?.branchId === cut ? comparison.summary : null;
      return <section className={'card cut-row' + (selected ? ' current-cut' : '')} key={cut}>
        <button className="cut-choice" aria-current={selected} title={'Switch to ' + name} disabled={merging}
          onClick={() => { if (!selected) onSwitch(cut); }}>
          <span>{name}</span>{selected && <span aria-hidden="true">✓</span>}
        </button>
        {cut !== 'main' && <>
          <button className="btn btn-sm" disabled={merging} onClick={() => onCompare(cut)}>Compare Cuts</button>
          {summary && <div className="cut-changes" role="status">
            <small>Compared with Original Cut · r{comparison?.targetHeadRevision}</small>
            {summary.length ? summary.map(line => <div key={line}>{line}</div>)
            : <div>The cuts match.</div>}
          </div>}
          <button className="btn btn-sm" disabled={merging || summary?.length === 0} title={'Review changes from ' + name}
            onClick={() => onMerge(cut)}>Merge into Original Cut</button>
          <p>You’ll review the changes before applying them.</p>
        </>}
      </section>;
  }
}

export type RecoveryAction = 'latest' | 'revision' | 'run' | 'audio' | 'compare' | 'checkpoint' | 'restore';

export function HistoryPanel({history,activeBranch,onRevertRun,onRestoreRevision,native,onRecover}: {
  native: boolean;
  history: Receipt[];
  activeBranch: string;
  onRecover: (action:RecoveryAction, revision?:number) => void;
  onRevertRun: (runId:string, revision:number) => void;
  onRestoreRevision: (revision:number) => void;
}) {
  return <>
    <div className="panel-title">{cutName(activeBranch)}</div>
    {native && <button className="btn btn-sm" type="button" onClick={() => onRecover('latest')}>Undo last agent edit…</button>}
      <div className="card">
        <div className="card-title-row">
          <span className="panel-title" data-help={history.some(rc=>!native || (rc.branchId??'main')===activeBranch)?'history-options':undefined}>Revision History</span>
          <span className="pill">{history.length} commits</span>
        </div>
        {history.length === 0 ? (
          <div style={{ fontSize: '12px', color: 'var(--text-muted)' }}>
            Edits to this cut will appear here.
          </div>
        ) : (
          history.map((rc) => (
            <div key={`${rc.revision}-${rc.transactionId}`} className="diff-item">
              <div className="card-title-row">
                <strong title={rc.runId} style={{overflowWrap:'anywhere'}}>
                  r{rc.revision} • {rc.actor}
                  {rc.runId ? ' (' + (rc.runId.startsWith('live_') ? rc.runId.slice(0, 12) : rc.runId) + ')' : ''}
                </strong>
                {native && (rc.branchId ?? 'main') !== activeBranch ?
                  <span>Inherited from {cutName(rc.branchId ?? 'main')}</span> :
                <div style={{ display: 'flex', gap: '4px', flexWrap:'wrap' }}>
                  {native && ((rc.actor !== 'human' && rc.actor !== 'imported') || (rc.approvedBy === 'human' && rc.runId)) && <>
                    <button type="button" className="btn btn-sm" onClick={() => onRecover('revision',rc.revision)}>Undo r{rc.revision}…</button>
                    {rc.runId && !history.some(h => (h.branchId ?? 'main') === activeBranch && h.runId === rc.runId && h.actor === rc.actor && h.revision > rc.revision) && <>
                      <button type="button" className="btn btn-sm" onClick={() => onRecover('compare',rc.revision)}>Compare task</button>
                      <button type="button" className="btn btn-sm" onClick={() => onRecover('audio',rc.revision)}>Revert mix…</button>
                      <button type="button" className="btn btn-sm" onClick={() => onRecover('run',rc.revision)}>Revert task…</button>
                      <button type="button" className="btn btn-sm btn-danger" onClick={() => onRecover('checkpoint',rc.revision)}>Restore checkpoint…</button>
                    </>}
                  </>}
                  {!native && rc.runId && (
                    <button type="button" className="btn btn-sm btn-danger" disabled={activeBranch !== 'main'} onClick={() => onRevertRun(rc.runId!,rc.revision)}>
                      Revert Run
                    </button>
                  )}
                  <button type="button" className="btn btn-sm" disabled={!native && activeBranch !== 'main'}
                    onClick={() => native ? onRecover('restore',rc.previousRevision) : onRestoreRevision(rc.previousRevision)}>
                    Restore r{rc.previousRevision}{native ? '…' : ''}
                  </button>
                </div>}
              </div>
              <div style={{ color: 'var(--text-muted)', marginTop: '2px' }}>
                {rc.transactionId} • {rc.paths.slice(0, 3).join(', ')}
              </div>
            </div>
          ))
        )}
      </div>
  </>;
}
