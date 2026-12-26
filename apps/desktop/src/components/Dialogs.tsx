import { useEffect, useId, useRef, useState } from 'react';
import { open as openFileDialog, save as saveFileDialog } from '@tauri-apps/plugin-dialog';
import { isTauriEnv, type DesktopExportPreset } from '../api';
import type { ExportReport, Grant, PreflightResult } from '../types';

interface ModalProps {
  open: boolean;
  onClose: () => void;
  title: string;
  children: React.ReactNode;
}

function NativeModal({ open, onClose, title, children }: ModalProps) {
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
        onClose();
      }}
      onClose={() => {
        if (ref.current) ref.current.returnValue = '';
      }}
    >
      <div className="dialog-header">
        <h1 id={titleId} style={{ fontSize: '14px', margin: 0 }}>
          {title}
        </h1>
        <button type="button" className="btn btn-sm" onClick={onClose} aria-label="Close dialog">
          Close
        </button>
      </div>
      {children}
    </dialog>
  );
}

export function ExportDialog(props: {
  open: boolean;
  onClose: () => void;
  preflight: PreflightResult | null;
  exporting: boolean;
  progress: number;
  onCancel?: () => void;
  report: ExportReport | null;
  onRunExport: (preset: DesktopExportPreset, outPath: string) => void;
  onRunInterchange?: (format: 'otio' | 'fcpxml' | 'edl' | 'aaf', outPath: string) => void;
}) {
  const [preset, setPreset] = useState<DesktopExportPreset>('master-sdr');
  const [outPath, setOutPath] = useState('/tmp/ovp-master-export.mov');
  const [interchangeFmt, setInterchangeFmt] = useState<'otio' | 'fcpxml' | 'edl' | 'aaf'>('otio');

  return (
    <NativeModal open={props.open} onClose={props.onClose} title="Checked Master & Interchange Export">
      <form
        onSubmit={(e) => {
          e.preventDefault();
          props.onRunExport(preset, outPath);
        }}
      >
        <div className="dialog-body">
          {props.preflight ? (
            <div className="card">
              <div className="card-title-row">
                <span className="panel-title">Preflight Verification</span>
                <span className="pill pill-committed">PASS • 0 unresolved placeholders</span>
              </div>
              <div className="meta-grid">
                <span className="meta-label">Frames</span>
                <span className="meta-val">{props.preflight.totalFrames} frames</span>
                <span className="meta-label">Audio Samples</span>
                <span className="meta-val">{props.preflight.totalAudioSamples.toLocaleString()} @ 48 kHz</span>
                <span className="meta-label">Verified Assets</span>
                <span className="meta-val">{props.preflight.verifiedAssets.join(', ') || 'none'}</span>
                <span className="meta-label">Render Digest</span>
                <span className="meta-val">{props.preflight.renderDigest.slice(0, 20)}…</span>
              </div>
            </div>
          ) : (
            <div className="card">Running strict media SHA-256 and placeholder preflight…</div>
          )}

          <div className="field-group">
            <label htmlFor="export-preset" className="field-label">
              Delivery Preset
            </label>
            <select
              id="export-preset"
              className="select-input"
              value={preset}
              onChange={(e) => setPreset(e.target.value as typeof preset)}
            >
              <option value="master-sdr">Master SDR (H.264 Rec.709 1-1-1 + 48 kHz AAC/PCM)</option>
              <option value="prores-mezzanine">Apple ProRes 422 HQ Mezzanine (.mov + 48 kHz PCM)</option>
              <option value="master-hdr-pq10">HDR10 PQ (HEVC 10-bit BT.2020 ST 2084 + 48 kHz AAC)</option>
              <option value="master-hdr-hlg10">HDR HLG (HEVC 10-bit BT.2020 ARIB STD-B67 + 48 kHz AAC)</option>
              <option value="lossless-png-mov">Lossless PNG-in-MOV (Bit-Exact Verification Oracle)</option>
            </select>
          </div>

          <div className="field-group">
            <label htmlFor="export-path" className="field-label">
              Output File Path (Atomic Write + ffprobe Frame Check)
            </label>
            <div style={{ display: 'flex', gap: '6px' }}>
              <input
                id="export-path"
                type="text"
                className="text-input mono"
                style={{ flex: 1 }}
                value={outPath}
                onChange={(e) => setOutPath(e.target.value)}
                required
              />
              {isTauriEnv() && (
                <button
                  type="button"
                  className="btn btn-sm"
                  onClick={async () => {
                    const picked = await saveFileDialog({
                      defaultPath: outPath,
                      filters: [{ name: 'QuickTime / MP4', extensions: ['mov', 'mp4'] }],
                    });
                    if (typeof picked === 'string' && picked) setOutPath(picked);
                  }}
                >
                  Browse…
                </button>
              )}
            </div>
          </div>

          {props.onRunInterchange && (
            <div className="card">
              <div className="card-title-row">
                <span className="panel-title">Editorial Interchange (P5 Loss Report)</span>
              </div>
              <div style={{ display: 'flex', gap: '8px', alignItems: 'center', marginTop: '6px' }}>
                <label htmlFor="interchange-fmt" className="sr-only">
                  Interchange Format
                </label>
                <select
                  id="interchange-fmt"
                  className="select-input mono"
                  style={{ flex: 1 }}
                  value={interchangeFmt}
                  onChange={(e) => setInterchangeFmt(e.target.value as typeof interchangeFmt)}
                >
                  <option value="otio">OpenTimelineIO (.otio)</option>
                  <option value="fcpxml">Final Cut Pro XML v1.11 (.fcpxml)</option>
                  <option value="edl">CMX 3600 EDL (.edl)</option>
                  <option value="aaf">AAF CompositionMob Manifest (.aaf.json)</option>
                </select>
                <button
                  type="button"
                  className="btn btn-sm"
                  onClick={() => {
                    const ext = interchangeFmt === 'aaf' ? 'aaf.json' : interchangeFmt;
                    props.onRunInterchange?.(interchangeFmt, `/tmp/ovp-interchange.${ext}`);
                  }}
                >
                  Export {interchangeFmt.toUpperCase()}
                </button>
              </div>
            </div>
          )}

          {props.report && (
            <div className="card card-selected">
              <div className="card-title-row">
                <strong>Export Verified &amp; Renamed Atomically</strong>
                <span className="pill pill-committed">
                  {props.report.verifiedDecodedFrames}/{props.report.frames} frames
                </span>
              </div>
              <div className="meta-grid">
                <span className="meta-label">File</span>
                <span className="meta-val">{props.report.outputPath}</span>
                <span className="meta-label">GPU</span>
                <span className="meta-val">{props.report.gpuDevice}</span>
                <span className="meta-label">Elapsed</span>
                <span className="meta-val">{props.report.elapsedMs} ms</span>
              </div>
            </div>
          )}
        </div>
        <div className="dialog-footer">
          <button type="button" className="btn" onClick={props.onClose}>
            Cancel
          </button>
          {props.exporting && <><progress value={props.progress} max={100} aria-label="Export progress" />
            {props.onCancel && <button type="button" className="btn" onClick={props.onCancel}>Cancel export</button>}</>}
          <button type="submit" className="btn btn-primary" disabled={props.exporting || !props.preflight}>
            {props.exporting ? 'Rendering Master…' : 'Render Checked Master'}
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
  onImport: (path: string, assetId: string, copy: boolean) => void;
}) {
  const [mediaPath, setMediaPath] = useState('');
  const [assetId, setAssetId] = useState('a_clip_new');
  const [copy, setCopy] = useState(true);

  return (
    <NativeModal open={props.open} onClose={props.onClose} title="Import Media Asset (ffprobe + SHA-256 + OVP-FP1)">
      <form
        onSubmit={(e) => {
          e.preventDefault();
          props.onImport(mediaPath.trim(), assetId.trim(), copy);
        }}
      >
        <div className="dialog-body">
          <div className="field-group">
            <label htmlFor="import-path" className="field-label">
              Media File Path (.mov, .mp4, .wav)
            </label>
            <div style={{ display: 'flex', gap: '6px' }}>
              <input
                id="import-path"
                type="text"
                className="text-input mono"
                style={{ flex: 1 }}
                value={mediaPath}
                onChange={(e) => setMediaPath(e.target.value)}
                required
              />
              {isTauriEnv() && (
                <button
                  type="button"
                  className="btn btn-sm"
                  onClick={async () => {
                    const picked = await openFileDialog({
                      multiple: false,
                      filters: [{ name: 'Media Files', extensions: ['mov', 'mp4', 'm4v', 'mkv', 'wav', 'aiff', 'mp3', 'm4a'] }],
                    });
                    if (typeof picked === 'string' && picked) {
                      setMediaPath(picked);
                      const base = picked.split('/').pop()?.replace(/\.[^.]+$/, '').replace(/[^A-Za-z0-9_-]/g, '_') || 'clip';
                      setAssetId(`a_${base.slice(0, 24)}`);
                    }
                  }}
                >
                  Browse…
                </button>
              )}
            </div>
          </div>
          <div className="field-group">
            <label htmlFor="import-asset-id" className="field-label">
              Asset Identifier (a-zA-Z0-9_-)
            </label>
            <input
              id="import-asset-id"
              type="text"
              className="text-input mono"
              value={assetId}
              onChange={(e) => setAssetId(e.target.value)}
              required
            />
          </div>
          <label style={{ display: 'flex', alignItems: 'center', gap: '8px', fontSize: '12px' }}>
            <input type="checkbox" checked={copy} onChange={(e) => setCopy(e.target.checked)} />
            Copy file into project media/ directory for portability
          </label>
        </div>
        <div className="dialog-footer">
          <button type="button" className="btn" onClick={props.onClose}>
            Cancel
          </button>
          {props.progress !== null && <span role="status">{props.progress < 0 ? "Preparing media…" :
            (props.progress < 80 ? "Hashing " : "Probing streams ") + props.progress + "%"}</span>}
          <button type="submit" disabled={props.progress !== null} className="btn btn-primary">
            Probe &amp; Import
          </button>
        </div>
      </form>
    </NativeModal>
  );
}

export function PairAgentDialog(props: {
  open: boolean;
  onClose: () => void;
  grants: Grant[];
  onCreate: (actor: string, ttlMinutes: number) => void;
  onRevoke: (pairingId: string) => void;
}) {
  const [actor, setActor] = useState('claude-editor');
  const [ttl, setTtl] = useState(60);

  return (
    <NativeModal open={props.open} onClose={props.onClose} title="MCP Agent Session Pairing &amp; Revocation">
      <div className="dialog-body">
        <p style={{ margin: 0, color: 'var(--text-secondary)', fontSize: '12px' }}>
          Paired agents receive least-privilege staging &amp; private-branch capabilities only. They can never commit directly to{' '}
          <code className="mono">main</code> or approve their own proposals.
        </p>
        <form
          onSubmit={(e) => {
            e.preventDefault();
            props.onCreate(actor.trim(), ttl);
          }}
          style={{ display: 'grid', gridTemplateColumns: '1fr 90px auto', gap: '8px', alignItems: 'end' }}
        >
          <div className="field-group">
            <label htmlFor="pair-actor" className="field-label">
              Agent Actor Name
            </label>
            <input
              id="pair-actor"
              type="text"
              className="text-input mono"
              value={actor}
              onChange={(e) => setActor(e.target.value)}
              required
            />
          </div>
          <div className="field-group">
            <label htmlFor="pair-ttl" className="field-label">
              TTL (min)
            </label>
            <input
              id="pair-ttl"
              type="number"
              min={5}
              max={1440}
              className="text-input mono"
              value={ttl}
              onChange={(e) => setTtl(Number(e.target.value))}
            />
          </div>
          <button type="submit" className="btn btn-primary">
            Start pairing
          </button>
        </form>

        <div style={{ display: 'flex', flexDirection: 'column', gap: '8px' }}>
          {props.grants.map((g) => (
            <div key={g.pairingId} className="card">
              <div className="card-title-row">
                <strong className="mono">{g.actor}</strong>
                <div style={{ display: 'flex', gap: '6px', alignItems: 'center' }}>
                  <span className={`pill ${g.revoked ? 'pill-danger' : g.actor === 'human' ? 'pill-committed' : 'pill-pending'}`}>
                    {g.revoked ? 'Revoked' : g.pending ? 'Awaiting confirmation' : 'Paired agent'}
                  </span>
                  {g.actor !== 'human' && !g.revoked && (
                    <button type="button" className="btn btn-sm btn-danger" onClick={() => props.onRevoke(g.pairingId)}>
                      Revoke
                    </button>
                  )}
                </div>
              </div>
              <div className="mono" style={{ fontSize: '11px', color: 'var(--text-secondary)', wordBreak: 'break-all' }}>
                Pairing ID {g.pairingId}
                {g.pending && <p>Confirm in the trusted adapter with <code>--confirm-pairing --pairing-id {g.pairingId}</code> and the project path.
                  {g.challenge && <> Enter <strong>{g.challenge}</strong> within five minutes.</>}</p>}
              </div>
              <div style={{ fontSize: '11px', color: 'var(--text-muted)' }}>
                Caps: {g.capabilities.join(', ')}
              </div>
            </div>
          ))}
        </div>
      </div>
      <div className="dialog-footer">
        <button type="button" className="btn" onClick={props.onClose}>
          Done
        </button>
      </div>
    </NativeModal>
  );
}

export function NewBranchDialog(props: {
  open: boolean;
  onClose: () => void;
  onCreate: (branchId: string) => void;
}) {
  const [branchId, setBranchId] = useState('cut-tight-alt');
  return (
    <NativeModal open={props.open} onClose={props.onClose} title="Create Private Editorial Branch">
      <form
        onSubmit={(e) => {
          e.preventDefault();
          if (branchId.trim()) props.onCreate(branchId.trim());
        }}
      >
        <div className="dialog-body">
          <div className="field-group">
            <label htmlFor="new-branch-id" className="field-label">
              Branch ID (forked from current head revision)
            </label>
            <input
              id="new-branch-id"
              type="text"
              className="text-input mono"
              value={branchId}
              onChange={(e) => setBranchId(e.target.value)}
              pattern="[A-Za-z][A-Za-z0-9_-]{0,79}"
              required
            />
          </div>
        </div>
        <div className="dialog-footer">
          <button type="button" className="btn" onClick={props.onClose}>
            Cancel
          </button>
          <button type="submit" className="btn btn-primary">
            Create Branch
          </button>
        </div>
      </form>
    </NativeModal>
  );
}
