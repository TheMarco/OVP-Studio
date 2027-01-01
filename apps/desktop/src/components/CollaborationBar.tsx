export interface ClipPreview {
  clipId: string;
  trackId: string;
  startFrame: number;
  endFrame: number;
}

export interface Collaborator {
  actor: string;
  runId: string;
  label: string;
  task: string;
  progress?: number;
  clipIds: string[];
  startFrame?: number;
  endFrame?: number;
  paused: boolean;
  reserved: boolean;
  targetsChanged?: boolean;
  colorIndex: number;
  cancelled: boolean;
  pairingId?: string;
  previewRevision?: number;
  preview: ClipPreview[];
}

type ControlAction = 'pause' | 'resume' | 'cancel' | 'disconnect';

interface CollaborationBarProps {
  participants: Collaborator[];
  onControl: (agent: Collaborator, action: ControlAction) => void;
  showPreviews: boolean;
  onTogglePreviews: () => void;
}

const PRESENCE_COLORS = [
  '#3CA2F5',
  '#9E78FA',
  '#F284DA',
  '#F5A62E',
  '#B9DCFF',
  '#87DE4D',
];

export function collaboratorColor(c: Collaborator): string {
  const index = Number.isInteger(c.colorIndex) ? c.colorIndex : 0;
  const count = PRESENCE_COLORS.length;
  return PRESENCE_COLORS[((index % count) + count) % count];
}

function clampProgress(value: number): number {
  if (!Number.isFinite(value)) return 0;
  return Math.min(1, Math.max(0, value));
}

function clipTarget(c: Collaborator): { short: string; full: string } | null {
  if (c.clipIds.length === 0) return null;
  const short = c.clipIds.length > 1 ? `${c.clipIds.length} clips` : c.clipIds[0];
  return { short, full: `Target clips: ${c.clipIds.join(', ')}` };
}

function frameTarget(c: Collaborator): { short: string; full: string } | null {
  if (c.startFrame !== undefined && c.endFrame !== undefined) {
    return { short: `f${c.startFrame}\u2013f${c.endFrame - 1}`, full: `From frame ${c.startFrame} up to, but excluding, frame ${c.endFrame}` };
  }
  if (c.startFrame !== undefined) {
    return { short: `f${c.startFrame}`, full: `Target start frame f${c.startFrame}` };
  }
  if (c.endFrame !== undefined) {
    return { short: `f${c.endFrame}`, full: `Target end frame f${c.endFrame}` };
  }
  return null;
}

function statusOf(c: Collaborator): 'Working' | 'Paused' | 'Cancelled' | 'Targets changed' {
  if (c.cancelled) return 'Cancelled';
  if (c.paused) return 'Paused';
  if (c.targetsChanged) return 'Targets changed';
  return 'Working';
}

function detailTitle(c: Collaborator): string {
  const parts = [`${c.actor} \u2014 ${c.task}`, `Status: ${statusOf(c)}`];
  const clips = clipTarget(c);
  const frames = frameTarget(c);
  if (clips) parts.push(clips.full);
  if (frames) parts.push(frames.full);
  if (typeof c.progress === 'number') {
    parts.push(`Progress ${Math.round(clampProgress(c.progress) * 100)}%`);
  }
  if (c.preview.length > 0) {
    parts.push(`${c.preview.length} pending preview${c.preview.length === 1 ? '' : 's'} (no saved changes)`);
  }
  if (c.reserved) parts.push('Reserved target');
  return parts.join('\n');
}

const rowStyle = {
  display: 'flex',
  alignItems: 'center',
  gap: '6px',
  flexShrink: 0,
  minWidth: 0,
  whiteSpace: 'nowrap',
} as const;

const labelStyle = {
  fontWeight: 600,
  color: 'var(--text-primary)',
  overflow: 'hidden',
  textOverflow: 'ellipsis',
  maxWidth: '120px',
} as const;

const taskStyle = {
  overflow: 'hidden',
  textOverflow: 'ellipsis',
  maxWidth: '220px',
} as const;

const pillStyle = {
  overflow: 'hidden',
  textOverflow: 'ellipsis',
  maxWidth: '160px',
} as const;

const controlsStyle = {
  display: 'inline-flex',
  gap: '4px',
  flexShrink: 0,
} as const;

export function CollaborationBar({ participants, onControl, showPreviews, onTogglePreviews }: CollaborationBarProps) {
  if (participants.length === 0) return null;
  const anyPreview = participants.some((c) => c.preview.length > 0);

  return (
    <section
      data-help="agent-live" aria-label="Live agent presence"
      title={`${participants.length} active agent${participants.length === 1 ? '' : 's'}`}
      style={{
        display: 'flex',
        alignItems: 'center',
        gap: '12px',
        maxHeight: '38px',
        overflowX: 'auto',
        maxWidth: '100%',
        padding: '4px 12px',
        borderTop: '1px solid var(--border-subtle)',
        background: 'var(--bg-elevated)',
        fontSize: '11px',
        color: 'var(--text-secondary)',
      }}
    >
      {anyPreview && (
        <button
          type="button"
          className="btn btn-sm"
          onClick={onTogglePreviews}
          aria-pressed={showPreviews}
          title={showPreviews ? 'Hide pending preview outlines (no saved changes)' : 'Show pending preview outlines (no saved changes)'}
          aria-label={showPreviews ? 'Hide pending preview outlines' : 'Show pending preview outlines'}
          style={{ flexShrink: 0 }}
        >
          {showPreviews ? 'Hide previews' : 'Show previews'}
        </button>
      )}
      {participants.map((c) => {
        const clips = clipTarget(c);
        const frames = frameTarget(c);
        const status = statusOf(c);
        const resumable = c.paused || c.cancelled;
        return (
          <div
            key={c.runId}
            role="group"
            aria-label={`${c.actor}: ${c.task} (${status.toLowerCase()}${c.reserved ? ', reserved' : ''})`}
            className="live-participant"
            title={detailTitle(c)}
            style={rowStyle}
          >
            <span
              aria-hidden="true"
              title={`Agent color for ${c.actor}`}
              style={{
                width: '8px',
                height: '8px',
                borderRadius: '50%',
                flexShrink: 0,
                background: collaboratorColor(c),
              }}
            />
            <span style={labelStyle} title={c.actor}>
              {c.label}
            </span>
            <span style={taskStyle} title={c.task}>
              {c.task}
            </span>
            {typeof c.progress === 'number' && (
              <span style={{ display: 'inline-flex', alignItems: 'center', gap: '4px', flexShrink: 0 }}>
                <progress
                  value={clampProgress(c.progress)}
                  max={1}
                  aria-label={`Task progress for ${c.actor}`}
                  title={`Progress ${Math.round(clampProgress(c.progress) * 100)}%`}
                  style={{ width: '40px', height: '9px', accentColor: collaboratorColor(c) }}
                />
                <span style={{ fontSize: '10px', color: 'var(--text-muted)' }}>
                  {Math.round(clampProgress(c.progress) * 100)}%
                </span>
              </span>
            )}
            {clips && (
              <span className="pill mono" title={clips.full} style={pillStyle}>
                {clips.short}
              </span>
            )}
            {frames && (
              <span className="pill mono" title={frames.full} style={pillStyle}>
                {frames.short}
              </span>
            )}
            {(resumable || c.targetsChanged || c.progress == null) && (
              <span className={c.cancelled ? 'pill pill-danger' : c.targetsChanged && !c.paused ? 'pill pill-pending' : 'pill'}
                title={c.targetsChanged && !resumable ? 'The agent needs to recheck its inputs before continuing.' : undefined}>
                {status}
              </span>
            )}
            {c.reserved && (
              <span className="pill pill-pending" title={`${c.actor} has reserved this target`}>
                Reserved
              </span>
            )}
            <span style={controlsStyle}>
              <button
                type="button"
                className="btn btn-sm"
                onClick={() => onControl(c, resumable ? 'resume' : 'pause')}
                title={resumable ? `Resume ${c.actor}'s task: ${c.task}` : `Pause ${c.actor}'s task: ${c.task}`}
                aria-label={`${resumable ? 'Resume' : 'Pause'} task for ${c.actor}`}
              >
                {resumable ? 'Resume' : 'Pause'}
              </button>
              {!c.cancelled && (
                <button
                  type="button"
                  className="btn btn-sm btn-danger"
                  onClick={() => onControl(c, 'cancel')}
                  title={`End ${c.label}’s task and block further edits on this cut until you resume.`}
                  aria-label={`Cancel task for ${c.actor}`}
                >
                  Cancel
                </button>
              )}
              {c.pairingId !== undefined && (
                <button
                  type="button"
                  className="btn btn-sm"
                  onClick={() => onControl(c, 'disconnect')}
                  title={`Disconnect ${c.label} from this project`}
                  aria-label={`Disconnect paired editor for ${c.actor}`}
                >
                  <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor"
                    strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden>
                    <path d="M12 2v10M6.5 5a9 9 0 1 0 11 0" />
                  </svg>
                </button>
              )}
            </span>
          </div>
        );
      })}
    </section>
  );
}
