import { useEffect, useRef, useState } from 'react';
import './motion.css';

const captionTypes = ['srt', 'vtt', 'ttml', 'scc', 'mcc'] as const;
type CaptionType = typeof captionTypes[number];
export const captionExtensions = captionTypes.map(t => '.' + t).join(',');
export function captionWarnings(report: Record<string, unknown>) {
  const notes = report.formatWarnings;
  if (!Array.isArray(notes) || !notes.length) return '';
  return ' ' + notes.slice(0, 3).join(' ') + (notes.length > 3 ? ' (+' + (notes.length - 3) + ' more)' : '');
}

type Cue = { clipId: string; text: string; start: number; end: number; enabled: boolean; styleId: string };
type Draft = { trackId: string; cue: Cue; text: string; start: string; end: string };
function draftFor(trackId: string, cue: Cue): Draft {
  return { trackId, cue, text: cue.text, start: String(cue.start), end: String(cue.end) };
}

type Track = { trackId: string; name: string; locked: boolean; enabled: boolean; language?: string | null; label?: string | null; cues: Cue[] };
type Props = {
  frame: number;
  revision: number;
  request: (body: Record<string, unknown>) => Promise<Record<string, unknown>>;
  seek: (frame: number) => void;
  save: (text: string, format: CaptionType) => Promise<void>;
};

export function passageRange(from: string, to: string) {
  const start = Number(from), end = Number(to);
  if (!from.trim() || !to.trim() || !Number.isSafeInteger(start) || !Number.isSafeInteger(end)
      || start < 0 || end <= start) return null;
  return {action:'extractRange', start, end, previewEdit:true};
}

export function CaptionsPanel({ frame, revision, request, seek, save }: Props) {
  const [tracks, setTracks] = useState<Track[]>([]);
  const [trackId, setTrackId] = useState<string | null>(null);
  const [draft, setDraft] = useState<Draft | null>(null);
  const [loadedRevision, setLoadedRevision] = useState<number>();
  const selected = loadedRevision === revision ? draft?.cue.clipId : undefined;
  const latestRevision = useRef(revision);
  latestRevision.current = revision;
  const [keepTimecodes, setKeepTimecodes] = useState(false);
  const [language, setLanguage] = useState('');
  const [label, setLabel] = useState('');
  const { text: editText, start: editStart, end: editEnd } = draft ?? {text:'', start:'', end:''};
  const [format, setFormat] = useState<CaptionType>('srt');
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState('');
  const inflight = useRef(0);

  const track = tracks.find(t => t.trackId === trackId) ?? null;
  const cues = track?.cues ?? [];

  async function refresh() {
    // A commit can cause a new render before its continuation runs. Only
    // the request for the current revision may replace the displayed cues.
    if (latestRevision.current !== revision) return;
    const id = ++inflight.current;
    try {
      const report = await request({ action: 'captions' });
      if (inflight.current !== id || latestRevision.current !== revision) return;
      if (report.error) throw Error(String(report.error));
      const list = (report.tracks ?? []) as Track[];
      setTracks(list);
      setLoadedRevision(revision);
      setDraft(prev => {
        if (!prev) return null;
        const old = prev.cue;
        const cue = list.find(t => t.trackId === prev.trackId)?.cues.find(c => c.clipId === old.clipId);
        if (!cue) return null;
        // Merge and split can retain the clip ID. Keep unfinished typing
        // only when the underlying text and range are still the same.
        return old.text === cue.text && old.start === cue.start && old.end === cue.end
          ? prev : draftFor(prev.trackId, cue);
      });
      setTrackId(prev => (prev && list.some(t => t.trackId === prev) ? prev : list[0]?.trackId ?? null));
    } catch (e) {
      if (inflight.current === id) { setLoadedRevision(undefined); setMessage(String(e)); }
    }
  }

  useEffect(() => { void refresh(); }, [revision]); // eslint-disable-line react-hooks/exhaustive-deps

  async function mutate(body: Record<string, unknown>) {
    setBusy(true); setMessage('');
    try {
      const report = await request(body);
      if (report.error) throw Error(String(report.error));
      const skipped = Number(report.skippedEmptyCues);
      const short = Number(report.skippedQuantizedCues);
      setMessage(report.applied ? 'Applied to timeline.'
        + (skipped > 0 ? ' Skipped '+skipped+' blank cues.' : '')
        + (short > 0 ? ' Skipped '+short+' cues with no free frame at this frame rate.' : '') + captionWarnings(report) : '');
      await refresh();
    } catch (e) { setMessage(String(e)); } finally { setBusy(false); }
  }

  async function importFile(file: File | undefined, into: string | null) {
    if (!file) return;
    const ext = file.name.split('.').pop()?.toLowerCase();
    if (!captionTypes.some(t => t === ext)) { setMessage('Choose SRT, WebVTT, TTML, SCC or MCC.'); return; }
    if (file.size > 16 * 1024 * 1024) { setMessage('Choose a caption file under 16 MiB.'); return; }
    const body: Record<string, unknown> = { action: 'importCaptions', format: ext, keepTimecodes, text: await file.text() };
    if (language) body.language = language;
    if (label) body.label = label;
    if (into) body.trackId = into;
    await mutate(body);
  }

  async function exportTrack() {
    if (!trackId) return;
    setBusy(true); setMessage('');
    try {
      const report = await request({ action: 'exportCaptions', trackId, format });
      if (report.error) throw Error(String(report.error));
      if (typeof report.text !== 'string') throw Error('Export returned no text.');
      await save(report.text, format);
      setMessage(`Exported ${format.toUpperCase()}.` + captionWarnings(report));
    } catch (e) { setMessage(String(e)); } finally { setBusy(false); }
  }

  function pick(cue: Cue) {
    if (!trackId) return;
    setDraft(draftFor(trackId, cue));
    seek(cue.start);
  }

  async function applyCorrection() {
    if (!selected) return;
    const body: Record<string, unknown> = { action: 'editCaption', clipId: selected };
    if (editText) body.text = editText;
    if (editStart.trim()) { const n = Number(editStart); if (!Number.isInteger(n)) { setMessage('Start must be an integer frame.'); return; } body.start = n; }
    if (editEnd.trim()) { const n = Number(editEnd); if (!Number.isInteger(n)) { setMessage('End must be an integer frame.'); return; } body.end = n; }
    if (Object.keys(body).length <= 2) { setMessage('Edit the text or times first.'); return; }
    await mutate(body);
  }

  const passage = passageRange(editStart, editEnd);
  return (
    <fieldset className="motion-panel" disabled={busy}>
      <output aria-live="polite">{busy ? 'Working…' : message}</output>
      <h3>Caption track</h3>
      {tracks.length === 0 ? <p>No caption tracks yet. Import subtitles to create one.</p> : <>
        <div><select data-help="cue-track" data-locked={track?.locked||undefined} aria-label="Caption track" value={trackId ?? ''} onChange={e => { setTrackId(e.target.value); setDraft(null); }}>
          {tracks.map(t => <option key={t.trackId} value={t.trackId}>{t.name}</option>)}
        </select>
        {track && <button data-help="cue-visible" disabled={track.locked} onClick={() => mutate({ action: 'captionVisibility', trackId: track.trackId, enabled: !track.enabled })}>
          {track.enabled ? 'Hide track' : 'Show track'}</button>}
        {track?.locked && <span>Locked</span>}</div>
        {track&&<><div data-help="cue-style">Track style {['classic','lower','center','highlight'].map(mode=><button key={mode} disabled={track.locked} onClick={()=>void mutate({action:'captionStyle',trackId:track.trackId,mode})}>{mode}</button>)}</div>
        <p>Highlight estimates word times. Apply again after text or timing changes. Very short cues stay plain. Sidecars keep the original cue text.</p></>}
      </>}
      <div data-help="cue-language">Language<input value={language} onChange={e => setLanguage(e.target.value)} />
        Label<input value={label} onChange={e => setLabel(e.target.value)} /></div>
      <label><input type="checkbox" checked={keepTimecodes} onChange={e => setKeepTimecodes(e.target.checked)} />Keep SCC/MCC timecodes</label>
      <div><label data-help="captions">Import<input type="file" accept={captionExtensions} onChange={e => { void importFile(e.target.files?.[0], null); e.target.value = ''; }} /></label>
        <button data-help={trackId?'cue-add':undefined} disabled={!trackId} onClick={() => {
          const input = document.createElement('input');
          input.type = 'file'; input.accept = captionExtensions;
          input.onchange = () => void importFile(input.files?.[0], trackId);
          input.click();
        }}>Import into track</button></div>
      <h3>Cues</h3>
      {cues.length === 0 ? <p>No cues on this track.</p> :
        cues.map(c => <div key={c.clipId}>
          <button data-help={c===cues[0]?'cue-list':undefined} title={`Seek to frame ${c.start}`} onClick={() => pick(c)}>
            f{c.start}–f{c.end} · {c.text.split('\n')[0]}</button>
          {selected === c.clipId && <span> ✓</span>}
        </div>)}
      <div data-help={selected?'cue-split':undefined}><button disabled={!selected} onClick={() => selected && void mutate({ action: 'splitCaption', clipId: selected, at: frame })}>
        Split at playhead</button>
        <button disabled={!selected} onClick={() => selected && void mutate({ action: 'mergeCaption', clipId: selected })}>Merge with next</button></div>
      {loadedRevision !== revision && !busy && message && <button onClick={() => void refresh()}>Reload captions</button>}
      {draft && loadedRevision === revision && <>
        <h3>Correct cue</h3>
        <div><textarea data-help="cue-text" aria-label="Caption text" rows={2} value={editText} onChange={e => setDraft({...draft, text:e.target.value})} /></div>
        <div data-help="cue-time">Start<input type="number" value={editStart} onChange={e => setDraft({...draft, start:e.target.value})} />
          End<input type="number" value={editEnd} onChange={e => setDraft({...draft, end:e.target.value})} />frames</div>
        <div><button data-help="cue-save" onClick={() => void applyCorrection()}>Apply correction</button></div>
        <p>Remove the marked passage from all tracks, including music, picture and captions. Review before applying.</p>
        <button data-help="cue-remove" disabled={!passage} onClick={()=>{ if (passage) void mutate(passage); }}>Preview passage removal</button>
      </>}
      <h3>Export</h3>
      <div data-help={trackId?'cue-export':undefined}><select aria-label="Export format" value={format} onChange={e => setFormat(e.target.value as CaptionType)}>
        {captionTypes.map(t => <option key={t} value={t}>{t.toUpperCase()}{t === 'scc' || t === 'mcc' ? ' (29.97 DF)' : ''}</option>)}</select>
        <button disabled={!trackId} onClick={() => void exportTrack()}>Export track</button></div>
    </fieldset>
  );
}
