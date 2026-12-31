import { useCallback, useEffect, useRef, useState } from 'react';
import { useProjectInvoke } from '../projectIPC';
import { messageFor } from '../projectFormat';

type Report = {
  state: 'idle' | 'rendering' | 'ready' | 'stale' | 'cancelled' | 'failed';
  start: number; end: number; ready: number; total: number;
  ranges: number; bytes: number; otherRanges: number; otherBytes: number; error?: string;
};
type Props = { branch: string; revision: number; start: number | null; out: number | null };

export function PreviewRangePanel({branch, revision, start, out}: Props) {
  const invoke = useProjectInvoke();
  const [open, setOpen] = useState(false);
  const [report, setReport] = useState<Report>();
  const [error, setError] = useState('');
  const serial = useRef(0);
  const marked = start != null && out != null && out >= start;
  const running = report?.state === 'rendering';

  const request = useCallback(async (command: string, marks = {}) => {
    const ticket = ++serial.current;
    try {
      const result = await invoke<{report: Report}>('studio_request', {
        branch, body: {action: 'previewRange', command, ...marks},
      });
      if (ticket !== serial.current) return;
      setReport(result.report);
      setError('');
    } catch (e) {
      if (ticket === serial.current) setError(messageFor(e));
    }
  }, [branch, invoke]);

  useEffect(() => {
    if (open) void request('status');
    return () => { ++serial.current; };
  }, [open, request, revision]);

  useEffect(() => {
    if (!open || !running || error) return;
    const timer = setTimeout(() => void request('status'), 750);
    return () => clearTimeout(timer);
  }, [open, running, report, request, error]);

  return <details data-help="preview" onToggle={e => setOpen(e.currentTarget.open)}>
    <summary>Background preview</summary>
    <p>{marked ? 'Frames ' + start + '–' + out : 'Set In and Out in the timeline.'} Only playback uses these frames.</p>
    <div>
      <button data-help="preview-render" disabled={!marked || running} onClick={() => marked && void request('render', {start, end: out + 1})}>
        Render preview
      </button>
      {running && <button onClick={() => void request('cancel')}>Cancel preview</button>}
      {!!report?.ranges && !running && <button onClick={() => void request('clear')}>Clear previews</button>}
    </div>
    {report && report.state !== 'idle' && <div role="status">
      <p>Frames {report.start}–{report.end - 1} · {report.ready}/{report.total} ready · {report.state}</p>
      {running && <progress value={report.ready} max={report.total} />}
      <p>{report.ranges} {report.ranges === 1 ? 'range' : 'ranges'} · {Math.ceil(report.bytes/1048576)} MiB reserved</p>
      {report.error && <p>{report.error}</p>}
    </div>}
    {!!report?.otherRanges && <p>
      Other cuts and sequences reserve {Math.ceil(report.otherBytes/1048576)} MiB.
    </p>}
    {!running && (!!report?.otherRanges || !!error) &&
      <button onClick={() => void request('clearProject')}>Clear all project previews</button>}
    {error && <p role="alert">{error}</p>}
  </details>;
}
