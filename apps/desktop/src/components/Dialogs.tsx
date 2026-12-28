import { useEffect, useId, useRef, useState } from 'react';
import { open as openFileDialog, save as saveFileDialog } from '@tauri-apps/plugin-dialog';
import { isTauriEnv, type DesktopExportPreset, type OvpClient } from '../api';
import type { ExportReport, PreflightResult } from '../types';
import { mediaMessage, suggestAssetId } from '../mediaFile';
import { cutId, cutName, cutIssue, h264Advice, messageFor, type ProjectFormat } from '../projectFormat';

interface ModalProps {
  open: boolean;
  onClose: () => void;
  title: string;
  children: React.ReactNode;
  busy?: boolean;
}

export function NativeModal({ open, onClose, title, children, busy }: ModalProps) {
  const ref = useRef<HTMLDialogElement>(null);
  const titleId = useId();

  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    if (open && !el.open) {
      el.showModal();
    } else if (!open && el.open) {
      el.returnValue = '';
      el.close();
    }
  }, [open]);

  return (
    <dialog
      ref={ref}
      aria-labelledby={titleId}
      onCancel={(e) => {
        e.preventDefault();
        if (ref.current) ref.current.returnValue = '';
        if (!busy) onClose();
      }}
      onClose={() => {
        if (ref.current) ref.current.returnValue = '';
      }}
    >
      <div className="dialog-header">
        <h1 id={titleId} style={{ fontSize: '14px', margin: 0 }}>
          {title}
        </h1>
        <button type="button" className="btn btn-sm" onClick={onClose} disabled={busy} aria-label="Close dialog">
          Close
        </button>
      </div>
      {children}
    </dialog>
  );
}

export function ExportDialog({ client, sequenceId, format, branch, onClose, progress, onRenderingChange, onSuccess }: {
  client: OvpClient;
  sequenceId: string;
  format: ProjectFormat;
  branch: string;
  onClose: (failedPreflight: boolean) => void;
  progress: number;
  onRenderingChange: (running: boolean) => void;
  onSuccess: (message: string) => void;
}) {
  const [preset, setPreset] = useState<DesktopExportPreset>('master-sdr');
  const incompatible = preset === 'master-sdr' && h264Advice(format);
  const [outPath, setOutPath] = useState(client.isTauri ? '' : 'OVP Master.mov');
  const [confirmed, setConfirmed] = useState(false);
  const [interchangeFmt, setInterchangeFmt] = useState<'otio' | 'fcpxml' | 'edl' | 'aaf'>('otio');
  const [preflight, setPreflight] = useState<PreflightResult | null>(null);
  const [preflightError, setPreflightError] = useState('');
  const [busy, setBusy] = useState<'master' | 'interchange' | null>(null);
  const [report, setReport] = useState<ExportReport | null>(null);
  const [error, setError] = useState('');
  const [status, setStatus] = useState('');

  useEffect(() => {
    let current = true;
    setPreflight(null);
    setPreflightError('');
    client.exportPreflight(sequenceId, branch).then(result => {
      if (current) setPreflight(result);
    }).catch(reason => { if (current) setPreflightError(mediaMessage(reason)); });
    return () => { current = false; };
  }, [client, sequenceId, branch]);

  function clearResult() {
    setReport(null);
    setError('');
    setStatus('');
  }

  async function chooseMaster() {
    const path = await saveFileDialog({
      title: 'Export master',
      defaultPath: outPath.trim() || 'OVP Master.mov',
      filters: [preset === 'master-sdr'
        ? { name: 'QuickTime / MP4', extensions: ['mov', 'mp4'] }
        : { name: 'QuickTime', extensions: ['mov'] }],
    });
    if (path) {
      clearResult();
      setOutPath(path);
      setConfirmed(true);
    }
    return path;
  }

  async function exportMaster() {
    if (!preflight || busy || incompatible) return;
    try {
      // A typed path and every repeat export still need the system's overwrite prompt.
      const path = client.isTauri && !confirmed ? await chooseMaster() : outPath;
      if (!path) return;
      setConfirmed(false);
      clearResult();
      setBusy('master');
      onRenderingChange(true);
      const result = await client.renderExport(sequenceId, preset, path, branch);
      setReport(result);
      onSuccess('Exported ' + result.verifiedDecodedFrames + ' frames to ' + result.outputPath);
    } catch (reason) {
      const message = mediaMessage(reason);
      if (message === 'Export cancelled') setStatus(message);
      else { setStatus(''); setError(message); }
    } finally {
      onRenderingChange(false);
      setBusy(null);
    }
  }

  async function exportInterchange() {
    if (busy) return;
    const ext = interchangeFmt === 'aaf' ? 'aaf.json' : interchangeFmt;
    const filename = 'ovp-interchange.' + ext;
    try {
      const path = client.isTauri ? await saveFileDialog({
        title: 'Export timeline', defaultPath: filename,
        filters: [{ name: interchangeFmt.toUpperCase(), extensions: [ext.split('.').pop()!] }],
      }) : filename;
      if (!path) return;
      clearResult();
      setBusy('interchange');
      const result = await client.interchangeExport(sequenceId, interchangeFmt, path, branch);
      const note = 'Exported ' + interchangeFmt.toUpperCase() + ' (' + result.lossReport.preservedClips
        + ' clips, ' + result.lossReport.losses.length + ' losses) to ' + result.outputPath;
      setStatus(note);
      onSuccess(note);
    } catch (reason) {
      setError(mediaMessage(reason));
    } finally {
      setBusy(null);
    }
  }

  return (
    <NativeModal open onClose={() => onClose(!!preflightError)} busy={!!busy} title="Checked Master & Interchange Export">
      <form onSubmit={e => { e.preventDefault(); void exportMaster(); }}>
        <div className="dialog-body">
          {preflight ? (
            <div className="card">
              <div className="card-title-row">
                <span className="panel-title">Preflight Verification</span>
                <span className="pill pill-committed">PASS • 0 unresolved placeholders</span>
              </div>
              <div className="meta-grid">
                <span className="meta-label">Frames</span>
                <span className="meta-val">{preflight.totalFrames} frames</span>
                <span className="meta-label">Audio Samples</span>
                <span className="meta-val">{preflight.totalAudioSamples.toLocaleString()} @ 48 kHz</span>
                <span className="meta-label">Verified Assets</span>
                <span className="meta-val">{preflight.verifiedAssets.join(', ') || 'none'}</span>
                <span className="meta-label">Render Digest</span>
                <span className="meta-val">{preflight.renderDigest.slice(0, 20)}…</span>
              </div>
              {preflight.warnings.map(warning => <p role="status" key={warning}>{warning}</p>)}
            </div>
          ) : (
            preflightError
              ? <p role="alert" style={{ color: 'var(--accent-danger)', overflowWrap: 'anywhere' }}>{preflightError}</p>
              : <div className="card">Checking project media…</div>
          )}

          <div className="field-group">
            <label htmlFor="export-preset" className="field-label">
              Delivery Preset
            </label>
            <select
              id="export-preset"
              className="select-input"
              value={preset}
              disabled={!!busy}
              onChange={e => {
                setPreset(e.target.value as typeof preset);
                clearResult();
                if (e.target.value !== 'master-sdr' && /\.mp4$/i.test(outPath)) {
                  setOutPath(outPath.slice(0, -4) + '.mov');
                  setConfirmed(false);
                }
              }}
            >
              <option value="master-sdr">Master SDR (H.264 Rec.709 1-1-1 + 48 kHz AAC/PCM)</option>
              <option value="prores-mezzanine">Apple ProRes 422 HQ Mezzanine (.mov + 48 kHz PCM)</option>
              <option value="lossless-png-mov">Lossless PNG-in-MOV (Bit-Exact Verification Oracle)</option>
            </select>
            {incompatible && <p role="alert" className="format-warning">{incompatible}</p>}
          </div>

          <div className="field-group">
            <label htmlFor="export-path" className="field-label">
              Save master to
            </label>
            <div style={{ display: 'flex', gap: '6px' }}>
              <input
                id="export-path"
                type="text"
                className="text-input mono"
                style={{ flex: 1 }}
                value={outPath}
                placeholder="Choose where to save…"
                onChange={e => { setOutPath(e.target.value); setConfirmed(false); clearResult(); }}
                disabled={!!busy}
                required={!client.isTauri}
              />
              {client.isTauri && (
                <button
                  type="button"
                  className="btn btn-sm"
                  disabled={!!busy}
                  onClick={() => void chooseMaster().catch(reason => setError(mediaMessage(reason)))}
                >
                  Browse…
                </button>
              )}
            </div>
          </div>

          <div className="card">
            <div className="card-title-row">
              <span className="panel-title">Editorial interchange</span>
            </div>
            <div style={{ display: 'flex', gap: '8px', alignItems: 'center', marginTop: '6px' }}>
              <label htmlFor="interchange-fmt" className="sr-only">Interchange format</label>
              <select id="interchange-fmt" className="select-input mono" style={{ flex: 1 }}
                value={interchangeFmt} disabled={!!busy}
                onChange={e => { setInterchangeFmt(e.target.value as typeof interchangeFmt); clearResult(); }}>
                <option value="otio">OpenTimelineIO (.otio)</option>
                <option value="fcpxml">Final Cut Pro XML v1.11 (.fcpxml)</option>
                <option value="edl">CMX 3600 EDL (.edl)</option>
                <option value="aaf">AAF CompositionMob Manifest (.aaf.json)</option>
              </select>
              <button type="button" className="btn btn-sm" disabled={!!busy} onClick={() => void exportInterchange()}>
                Export {interchangeFmt.toUpperCase()}
              </button>
            </div>
          </div>
          {error && <p role="alert" style={{ color: 'var(--accent-danger)', overflowWrap: 'anywhere' }}>{error}</p>}
          {status && <p role="status" style={{ overflowWrap: 'anywhere' }}>{status}</p>}
          {report && (
            <div className="card card-selected">
              <div className="card-title-row">
                <strong>Export verified</strong>
                <span className="pill pill-committed">
                  {report.verifiedDecodedFrames}/{report.frames} frames
                </span>
              </div>
              <div className="meta-grid">
                <span className="meta-label">File</span>
                <span className="meta-val">{report.outputPath}</span>
                <span className="meta-label">GPU</span>
                <span className="meta-val">{report.gpuDevice}</span>
                <span className="meta-label">Elapsed</span>
                <span className="meta-val">{report.elapsedMs} ms</span>
              </div>
            </div>
          )}
        </div>
        <div className="dialog-footer">
          {busy === 'master' && <>
            <progress value={progress} max={100} aria-label="Export progress" />
            {client.cancelExport && <button type="button" className="btn"
              onClick={() => void client.cancelExport!().catch(reason => setError(mediaMessage(reason)))}>Cancel export</button>}
          </>}
          <button type="submit" className="btn btn-primary" disabled={!!busy || !preflight || !!incompatible}>
            {busy === 'master' ? 'Rendering master…' : client.isTauri && !confirmed ? 'Save master as…' : 'Render master'}
          </button>
        </div>
      </form>
    </NativeModal>
  );
}

export function RejectDialog(props: {
  open: boolean;
  proposalId: string | null;
  onClose: () => void;
  onConfirm: (reason: string) => void;
}) {
  const [reason, setReason] = useState('Pacing feels tight — keep opening breath intact.');

  return (
    <NativeModal open={props.open} onClose={props.onClose} title={`Reject Proposal ${props.proposalId ?? ''}`}>
      <form
        onSubmit={(e) => {
          e.preventDefault();
          if (reason.trim()) props.onConfirm(reason.trim());
        }}
      >
        <div className="dialog-body">
          <div className="field-group">
            <label htmlFor="reject-reason" className="field-label">
              Editorial Rejection Reason (recorded in SQLite audit log)
            </label>
            <textarea
              id="reject-reason"
              className="textarea-input"
              rows={3}
              value={reason}
              onChange={(e) => setReason(e.target.value)}
              required
            />
          </div>
        </div>
        <div className="dialog-footer">
          <button type="button" className="btn" onClick={props.onClose}>
            Cancel
          </button>
          <button type="submit" className="btn btn-danger">
            Reject Proposal
          </button>
        </div>
      </form>
    </NativeModal>
  );
}

export function ImportDialog(props: {
  progress: number | null;
  open: boolean;
  onClose: () => void;
  assets: Readonly<Record<string, unknown>>;
  onImport: (path: string, assetId: string, copy: boolean) => Promise<void>;
}) {
  const [mediaPath, setMediaPath] = useState('');
  const [manualId, setManualId] = useState<string | null>(null);
  const [copy, setCopy] = useState(true);
  const [error, setError] = useState('');
  const busy = props.progress !== null;
  const assetId = manualId ?? suggestAssetId(mediaPath, props.assets);
  const issue = !/^[a-zA-Z][a-zA-Z0-9_-]{0,79}$/.test(assetId)
    ? 'Start the ID with a letter and use up to 80 letters, digits, underscores or hyphens.'
    : Object.hasOwn(props.assets, assetId) ? 'This asset ID is already in use. Choose a different ID.' : '';

  function selectPath(path: string) {
    setMediaPath(path);
    setManualId(null);
    setError('');
  }
  useEffect(() => { if (!props.open) selectPath(''); }, [props.open]);

  return (
    <NativeModal open={props.open} onClose={props.onClose} busy={busy} title="Import Media">
      <form
        onSubmit={async (e) => {
          e.preventDefault();
          if (busy || issue || !mediaPath.trim()) return;
          setError('');
          try { await props.onImport(mediaPath.trim(), assetId, copy); }
          catch (reason) { setError(mediaMessage(reason)); }
        }}
      >
        <div className="dialog-body">
          <div className="field-group">
            <label htmlFor="import-path" className="field-label">Media file</label>
            <div style={{ display: 'flex', gap: '6px' }}>
              <input id="import-path" type="text" className="text-input mono" style={{ flex: 1 }}
                value={mediaPath} disabled={busy} onChange={(e) => selectPath(e.target.value)} required />
              {isTauriEnv() && (
                <button type="button" className="btn btn-sm" disabled={busy}
                  onClick={async () => {
                    try {
                      const picked = await openFileDialog({ multiple: false, title: 'Choose a media file' });
                      if (typeof picked === 'string' && picked) selectPath(picked);
                    } catch (reason) { setError(mediaMessage(reason)); }
                  }}>
                  Browse…
                </button>
              )}
            </div>
          </div>
          <div className="field-group">
            <label htmlFor="import-asset-id" className="field-label">Asset ID</label>
            <input id="import-asset-id" type="text" className="text-input mono"
              value={assetId} disabled={busy} required
              onChange={(e) => { setManualId(e.target.value); setError(''); }} />
          </div>
          <label style={{ display: 'flex', alignItems: 'center', gap: '8px', fontSize: '12px' }}>
            <input type="checkbox" disabled={busy} checked={copy} onChange={(e) => setCopy(e.target.checked)} />
            Copy this file into the project
          </label>
          {(error || issue) && <p role="alert" style={{ color: 'var(--accent-danger)', overflowWrap: 'anywhere' }}>{error || issue}</p>}
        </div>
        <div className="dialog-footer">
          <button type="button" className="btn" disabled={busy} onClick={props.onClose}>Cancel</button>
          {props.progress !== null && <span role="status">{props.progress < 0 ? 'Preparing media…' :
            (props.progress < 80 ? 'Hashing ' : 'Probing streams ') + props.progress + '%'}</span>}
          <button type="submit" disabled={busy || !!issue || !mediaPath.trim()} className="btn btn-primary">Import</button>
        </div>
      </form>
    </NativeModal>
  );
}

export function NewCutDialog({source, existing, onClose, onCreate}: {
  source: string;
  existing: string[];
  onClose: () => void;
  onCreate: (branchId: string) => Promise<void>;
}) {
  const [name, setName] = useState('');
  const [failure,setFailure] = useState('');
  const [busy,setBusy] = useState(false);
  const clean = name.trim();
  const issue = cutIssue(clean,existing);
  return <NativeModal open onClose={onClose} busy={busy} title="New Alternate Cut">
    <form onSubmit={async e => {
      e.preventDefault();
      if (busy || issue) return;
      setBusy(true);
      try { await onCreate(cutId(clean)); }
      catch (e) { setFailure(messageFor(e)); }
      finally { setBusy(false); }
    }}>
      <div className="dialog-body">
        <p>Start with a copy of “{cutName(source)}”. Edits stay separate until you merge them.</p>
        <label htmlFor="new-cut" className="field-label">Cut name</label>
        <input id="new-cut" className="text-input" autoFocus value={name} placeholder="e.g. Short version"
          onChange={e => {setName(e.target.value); setFailure('');}} required/>
        {(failure || (clean && issue)) && <p role="alert">{failure || issue}</p>}
      </div>
      <div className="dialog-footer">
        <button type="button" className="btn" disabled={busy} onClick={onClose}>Cancel</button>
        <button type="submit" className="btn btn-primary" disabled={!!issue || busy}>Create Cut</button>
      </div>
    </form>
  </NativeModal>;
}
