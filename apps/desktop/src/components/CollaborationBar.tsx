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
}

type ControlAction = 'pause' | 'resume' | 'cancel';

interface CollaborationBarProps {
  participants: Collaborator[];
  onControl: (agent: Collaborator, action: ControlAction) => void;
}

const PRESENCE_COLORS = [
  '#3CA2F5',
  '#9E78FA',
  '#26E0B8',
  '#F5A62E',
  '#F2636B',
  '#87DE4D',
];

export function collaboratorColor(actor: string): string {
  const bytes = new TextEncoder().encode(actor);
  let hash = 2166136261 >>> 0;
  for (const byte of bytes) {
    hash ^= byte;
    hash = Math.imul(hash, 16777619) >>> 0;
  }
  return PRESENCE_COLORS[hash % PRESENCE_COLORS.length];
}

function clampProgress(value: number): number {
  if (!Number.isFinite(value)) return 0;
  return Math.min(1, Math.max(0, value));
}

function targetLabel(c: Collaborator): { short: string; full: string } | null {
  if (c.clipIds.length > 0) {
    const extra = c.clipIds.length > 1 ? ` +${c.clipIds.length - 1} more` : '';
    return { short: `${c.clipIds[0]}${extra}`, full: `Target clips: ${c.clipIds.join(', ')}` };
  }
  if (c.startFrame !== undefined && c.endFrame !== undefined) {
    return { short: `f${c.startFrame}\u2013f${c.endFrame}`, full: `Target frame range f${c.startFrame} to f${c.endFrame}` };
  }
  if (c.startFrame !== undefined) {
    return { short: `f${c.startFrame}`, full: `Target start frame f${c.startFrame}` };
  }
  if (c.endFrame !== undefined) {
    return { short: `f${c.endFrame}`, full: `Target end frame f${c.endFrame}` };
  }
  return null;
}

export function CollaborationBar({ participants, onControl }: CollaborationBarProps) {
  if (participants.length === 0) return null;

  return (
    <section
      aria-label="Live agent presence"
      title={`${participants.length} active agent${participants.length === 1 ? '' : 's'}`}
      style={{
        display: 'flex',
        alignItems: 'center',
        gap: '8px',
        overflowX: 'auto',
        maxWidth: '100%',
        padding: '4px 12px',
        borderTop: '1px solid var(--border-subtle)',
        background: 'var(--bg-elevated)',
        fontSize: '11px',
        color: 'var(--text-secondary)',
      }}
    >
      {participants.map((c) => {
        const target = targetLabel(c);
        const paused = c.paused;
        return (
          <div
            key={c.runId}
            role="group"
            aria-label={`${c.actor}: ${c.task}${paused ? ' (paused)' : ''}${c.reserved ? ' (reserved)' : ''}`}
            title={`${c.actor} \u2014 ${c.task}`}
            style={{
              display: 'flex',
              alignItems: 'center',
              gap: '8px',
              flexShrink: 0,
              minWidth: 0,
              whiteSpace: 'nowrap',
            }}
          >
            <span
              aria-hidden="true"
              title={`Agent color for ${c.actor}`}
              style={{
                width: '8px',
                height: '8px',
                borderRadius: '50%',
                flexShrink: 0,
                background: collaboratorColor(c.actor),
              }}
            />
            <span
              style={{
                fontWeight: 600,
                color: 'var(--text-primary)',
                overflow: 'hidden',
                textOverflow: 'ellipsis',
                maxWidth: '120px',
              }}
              title={c.actor}
            >
              {c.label}
            </span>
            <span
              style={{ overflow: 'hidden', textOverflow: 'ellipsis', maxWidth: '220px' }}
              title={c.task}
            >
              {c.task}
            </span>
            {typeof c.progress === 'number' && (
              <span style={{ display: 'inline-flex', alignItems: 'center', gap: '4px', flexShrink: 0 }}>
                <progress
                  value={clampProgress(c.progress)}
                  max={1}
                  aria-label={`Task progress for ${c.actor}`}
                  title={`Progress ${Math.round(clampProgress(c.progress) * 100)}%`}
                  style={{ width: '56px', height: '10px' }}
                />
                <span style={{ fontSize: '10px', color: 'var(--text-muted)' }}>
                  {Math.round(clampProgress(c.progress) * 100)}%
                </span>
              </span>
            )}
            {target && (
              <span
                className="pill mono"
                title={target.full}
                style={{ overflow: 'hidden', textOverflow: 'ellipsis', maxWidth: '160px' }}
              >
                {target.short}
              </span>
            )}
            {paused && (
              <span className="pill" title={`${c.actor}'s task is paused`}>
                Paused
              </span>
            )}
            {c.reserved && (
              <span className="pill pill-pending" title={`${c.actor} has reserved this target`}>
                Reserved
              </span>
            )}
            <span style={{ display: 'inline-flex', gap: '4px', flexShrink: 0 }}>
              <button
                type="button"
                className="btn btn-sm"
                onClick={() => onControl(c, paused ? 'resume' : 'pause')}
                title={paused ? `Resume ${c.actor}'s task: ${c.task}` : `Pause ${c.actor}'s task: ${c.task}`}
                aria-label={`${paused ? 'Resume' : 'Pause'} task for ${c.actor}`}
              >
                {paused ? 'Resume' : 'Pause'}
              </button>
              <button
                type="button"
                className="btn btn-sm btn-danger"
                onClick={() => onControl(c, 'cancel')}
                title={`End ${c.label}’s task and block further edits on this cut until you resume.`}
                aria-label={`Cancel task for ${c.actor}`}
              >
                Cancel
              </button>
            </span>
          </div>
        );
      })}
    </section>
  );
}
