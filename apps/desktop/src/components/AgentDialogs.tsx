import { useProjectInvoke } from '../projectIPC';
import { useEffect, useState, useRef } from 'react';
import { NativeModal } from './Dialogs';
import type { AgentAccessMode, Grant } from '../types';

const starter = 'Make a short reel from the best shots in OVP Studio. Put it on the timeline using Original Cut if you have Autonomous access, or a new alternate cut otherwise. Export a review movie when finished.';
const clients = [
  ['claude', 'Claude Code'], ['codex', 'Codex'], ['cursor', 'Cursor'],
  ...(/Linux/.test(navigator.platform) ? [] : [['desktop', 'Claude Desktop']]),
];

interface Request {
  id: string;
  name: string;
  launcher: string;
  project: string;
  files?: string[];
  imported?: number | null;
  exportCut?: string;
  revision?: number;
  preset?: string;
}

function message(error: unknown) {
  try { return JSON.parse(String(error)).message || String(error); }
  catch { return String(error); }
}

export function AgentDialogs({ open, onClose, notify, onChanged, onDraft }: {
  open: boolean;
  onClose: () => void;
  notify: (kind: 'ok' | 'err' | 'info', text: string) => void;
  onChanged: () => Promise<void>;
  onDraft: (branch: string) => void;
}) {
  const invoke = useProjectInvoke();
  function configure(client: string, install: boolean) {
    return invoke<boolean>('agent_configure', { client, install });
  }
  const [request, setRequest] = useState<Request>();
  const [minutes, setMinutes] = useState(0);
  const [mode, setMode] = useState<AgentAccessMode>('trusted');
  const [mediaFolder, setMediaFolder] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [installed, setInstalled] = useState<Record<string, boolean>>({});
  const [grants, setGrants] = useState<Grant[]>([]);
  const [status, setStatus] = useState('');
  const [issue, setIssue] = useState('');
  const [error, setError] = useState('');

  const draftHandler = useRef(onDraft);
  draftHandler.current = onDraft;
  useEffect(() => {
    let alive = true;
    let timer: number;
    async function check() {
      try {
        const {requests, draft} = await invoke<{requests: Request[]; draft?: string}>('agent_requests');
        if (!alive) return;
        if (draft) draftHandler.current(draft);
        // Pin the visible decision to its ID. If it expires, close it and
        // wait for another poll before mounting a different approval dialog.
        setRequest(prev => {
          if (!prev) return requests[0];
          const current = requests.find(item => item.id === prev.id);
          return current && current.imported === prev.imported ? prev : current;
        });
        timer = window.setTimeout(check, 700);
      } catch (e) {
        if (alive) {
          setIssue(message(e));
          setRequest(undefined);
          timer = window.setTimeout(check, 2000);
        }
      }
    }
    void check();
    return () => { alive = false; clearTimeout(timer); };
  }, []);

  const visibleRequest = useRef<string | undefined>(undefined);
  useEffect(() => { visibleRequest.current = request?.id; setError(''); setMinutes(0); setMode('trusted'); setMediaFolder(null); }, [request?.id]);

  useEffect(() => {
    if (!open || request) return;
    let alive = true;
    setStatus('');
    invoke<Grant[]>('pairing_list_grants').then(list => {
      if (alive) setGrants(list);
    }).catch(e => { if (alive) setStatus(message(e)); });
    for (const [id] of clients) {
      configure(id, false).then(has => {
        if (alive) setInstalled(prev => ({ ...prev, [id]: has }));
      }).catch(() => { /* Display any config error for the selected client on Install. */ });
    }
    return () => { alive = false; };
  }, [open, request?.id]);

  async function install(id: string, name: string) {
    setBusy(true);
    try {
      await configure(id, true);
      setInstalled(prev => ({ ...prev, [id]: true }));
      setStatus('Restart ' + name + ', then ask it to inspect the open OVP Studio project.');
    } catch (e) { setStatus(message(e)); }
    finally { setBusy(false); }
  }

  async function revoke(pairingId: string) {
    setBusy(true);
    try {
      await invoke('pairing_revoke_grant', { pairingId });
      setGrants(await invoke<Grant[]>('pairing_list_grants'));
      setStatus('Access revoked.');
    } catch (e) { setStatus(message(e)); }
    finally { setBusy(false); }
  }

  async function chooseMediaFolder() {
    if (busy) return;
    setError('');
    const current = request?.id;
    try {
      const picked = await invoke<string | null>('agent_media_folder');
      if (picked && current === visibleRequest.current) setMediaFolder(picked);
    } catch (e) { setError(message(e)); }
  }

  async function decide(r: Request, allow: boolean) {
    if (busy || r.imported != null) return;
    setBusy(true);
    setError('');
    try {
      if (allow && !r.files && !r.exportCut) {
        await invoke('agent_decide', { id: r.id, allow, minutes, mode, mediaFolder: mode === 'supervised' ? null : mediaFolder });
        if (open) onClose();
      } else {
        await invoke('agent_decide', { id: r.id, allow, minutes });
      }
      setRequest(prev => prev?.id === r.id ? undefined : prev);
      if (allow && r.files) await onChanged();
      if (allow) notify('ok', r.exportCut ? 'Export requested.' : r.files ? 'Media added to the project.' : r.name + ' connected to ' + r.project);
    } catch (e) {
      setError(message(e));
      notify('err', message(e));
    } finally { setBusy(false); }
  }

  return <>
    <NativeModal open={open && !request} onClose={onClose} title="Connect Agent">
      {/* The guide lives in setup only. Never overlay it on an approval. */}
      <div data-guide-host="connect"/>
      <div className="dialog-body">
        <p>Install once, then restart your agent. Keep this project open. Check the agent, project and permissions before allowing access.</p>
        {issue && <p role="alert">{issue}</p>}
        <div data-help="pair-install">{clients.map(([id, name]) => <div className="card-title-row" key={id}>
          <strong>{name}</strong>
          <button className="btn" disabled={busy || !!issue} onClick={() => void install(id, name)}>
            {installed[id] ? 'Reinstall' : 'Install'}
          </button>
        </div>)}</div>
        <div className="card" data-help="pair-prompt">
          <div className="card-title-row">
            <strong>Start a conversation</strong>
            <button className="btn btn-sm" onClick={async () => {
              try {
                await navigator.clipboard.writeText(starter);
                setStatus('Prompt copied. Paste it into your agent’s chat.');
              } catch { setStatus('Select the prompt above and copy it with Ctrl+C.'); }
            }}>Copy Prompt</button>
          </div>
          <p style={{ userSelect: 'text' }}>{starter}</p>
        </div>
        {status && <p role="status">{status}</p>}
        <strong data-help="pair-access">Access to this project</strong>
        <p>To change access settings, revoke and reconnect.</p>
        {!grants.length && <p>No agents connected yet.</p>}
        {grants.map(g => {
          const accessMode = g.access?.mode ?? 'supervised';
          const modeLabel = accessMode.charAt(0).toUpperCase() + accessMode.slice(1);
          const untilRevoked = g.access?.untilRevoked ?? false;
          return <div key={g.pairingId}>
            <div className="card-title-row">
              <span>{g.actor.replace(/^agent_(.+)_[a-f0-9]{16}$/, '$1').replaceAll('_', ' ')} · {modeLabel}
                {g.pending ? ' · Pending' : untilRevoked ? ' · Until revoked' : g.expiresAt && ' · Until ' + new Date(g.expiresAt).toLocaleString()}</span>
              <button className="btn btn-danger" disabled={busy} onClick={() => void revoke(g.pairingId)}>Revoke</button>
            </div>
            {g.access?.mediaFolder && <div style={{ overflowWrap: 'anywhere' }}>{g.access.mediaFolder}</div>}
          </div>;
        })}
      </div>
    </NativeModal>
    {request && <NativeModal key={request.id} open onClose={() => void decide(request, false)}
      title={request.exportCut ? 'Allow movie export?' : request.files ? 'Review media import' : 'Allow project access?'}>
      <div className="dialog-body" style={{ overflowWrap: 'anywhere' }}>
        <strong>{request.name} wants to {request.exportCut ? 'export from ' : request.files ? 'add media to ' : 'work on '}{request.project}</strong>
        <div>Launched by <bdi>{request.launcher}</bdi></div>
        {request.exportCut ? <p>Save a new movie in the project’s Exports folder from {request.exportCut}, revision {request.revision} ({request.preset})?</p> : request.files ? <>
          <p>Copy these {request.files.length} files into the media pool? This leaves the timeline unchanged.</p>
          <ol style={{ maxHeight: '36vh', overflowY: 'auto', paddingLeft: 32 }}>
            {request.files.map(file => <li key={file}><bdi>{file}</bdi></li>)}
          </ol>
          {request.imported != null && <p role="status">Importing {request.imported} of {request.files.length}…</p>}
        </> : <>
          <p>Every mode allows previews and editing on a separate cut.</p>
          <label>Access mode{' '}
            <select value={mode} onChange={e => setMode(e.target.value as AgentAccessMode)}>
              <option value="supervised">Supervised</option>
              <option value="trusted">Trusted</option>
              <option value="autonomous">Autonomous</option>
            </select>
          </label>
          {mode === 'supervised' ? <p>Review each import, shader installation, export and edit to Original.</p> : <>
            <p>Install validated shaders and export new movies to Exports. {mode === 'trusted'
              ? 'New edits open as a playable alternate cut. You choose what goes into the Original Cut.'
              : 'The agent edits the Original Cut directly. You can undo edits in History.'}</p>
            <div>
              <button className="btn btn-sm" disabled={busy} onClick={() => void chooseMediaFolder()}>Choose Media Folder</button>{' '}
              {mediaFolder && <button className="btn btn-sm" onClick={() => setMediaFolder(null)}>Clear</button>}
            </div>
            {mediaFolder ? <p><bdi>{mediaFolder}</bdi><br/>Imports from this folder and subfolders run automatically. Other locations still ask.</p>
              : <p>Choose a folder to import without stopping. Otherwise Studio asks about each batch.</p>}
          </>}
          <label>Allow access for{' '}
            <select value={minutes} onChange={e => setMinutes(Number(e.target.value))}>
              <option value={0}>Until revoked</option>
              <option value={15}>15 minutes</option>
              <option value={60}>1 hour</option>
              <option value={240}>4 hours</option>
              <option value={1440}>24 hours</option>
            </select>
          </label>
        </>}
        {error && <p role="alert">{error}</p>}
      </div>
      <div className="dialog-footer">
        <button className="btn" disabled={busy || request.imported != null} onClick={() => void decide(request, false)}>Decline</button>
        <button className="btn btn-primary" disabled={busy || request.imported != null} onClick={() => void decide(request, true)}>
          {request.exportCut ? 'Export' : request.files ? 'Import files' : minutes === 0 ? 'Allow & Remember' : 'Allow'}
        </button>
      </div>
    </NativeModal>}
  </>;
}
