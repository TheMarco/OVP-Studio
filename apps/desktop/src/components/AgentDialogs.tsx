import { useProjectInvoke } from '../projectIPC';
import { useEffect, useState } from 'react';
import { NativeModal } from './Dialogs';
import type { Grant } from '../types';

const starter = 'Inspect the open OVP Studio project, list the available media and suggest a first cut. Stage your edits for my review.';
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
}

function message(error: unknown) {
  try { return JSON.parse(String(error)).message || String(error); }
  catch { return String(error); }
}

export function AgentDialogs({ open, onClose, notify, onChanged }: {
  open: boolean;
  onClose: () => void;
  notify: (kind: 'ok' | 'err' | 'info', text: string) => void;
  onChanged: () => Promise<void>;
}) {
  const invoke = useProjectInvoke();
  function configure(client: string, install: boolean) {
    return invoke<boolean>('agent_configure', { client, install });
  }
  const [request, setRequest] = useState<Request>();
  const [minutes, setMinutes] = useState(60);
  const [busy, setBusy] = useState(false);
  const [installed, setInstalled] = useState<Record<string, boolean>>({});
  const [grants, setGrants] = useState<Grant[]>([]);
  const [status, setStatus] = useState('');
  const [issue, setIssue] = useState('');
  const [error, setError] = useState('');

  useEffect(() => {
    let alive = true;
    let timer: number;
    async function check() {
      try {
        const requests = await invoke<Request[]>('agent_requests');
        if (!alive) return;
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

  useEffect(() => { setError(''); setMinutes(60); }, [request?.id]);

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

  async function decide(r: Request, allow: boolean) {
    if (busy || r.imported != null) return;
    setBusy(true);
    setError('');
    try {
      await invoke('agent_decide', { id: r.id, allow, minutes });
      setRequest(prev => prev?.id === r.id ? undefined : prev);
      if (allow && r.files) await onChanged();
      if (allow) notify('ok', r.files ? 'Media added to the project.' : r.name + ' connected to ' + r.project);
    } catch (e) {
      setError(message(e));
      notify('err', message(e));
    } finally { setBusy(false); }
  }

  return <>
    <NativeModal open={open && !request} onClose={onClose} title="Connect Agent">
      <div className="dialog-body">
        <p>Install once, then restart your agent. Keep this project open. Studio will ask before sharing it or importing files.</p>
        {issue && <p role="alert">{issue}</p>}
        {clients.map(([id, name]) => <div className="card-title-row" key={id}>
          <strong>{name}</strong>
          <button className="btn" disabled={busy || !!issue} onClick={() => void install(id, name)}>
            {installed[id] ? 'Reinstall' : 'Install'}
          </button>
        </div>)}
        <div className="card">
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
        <strong>Access to this project</strong>
        {!grants.length && <p>No agents connected yet.</p>}
        {grants.map(g => <div className="card-title-row" key={g.pairingId}>
          <span>{g.actor.replace(/^agent_(.+)_[a-f0-9]{16}$/, '$1').replaceAll('_', ' ')}
            {g.pending ? ' · Pending' : g.expiresAt && ' · Until ' + new Date(g.expiresAt).toLocaleString()}</span>
          <button className="btn btn-danger" disabled={busy} onClick={() => void revoke(g.pairingId)}>Revoke</button>
        </div>)}
      </div>
    </NativeModal>
    {request && <NativeModal key={request.id} open onClose={() => void decide(request, false)}
      title={request.files ? 'Review media import' : 'Allow project access?'}>
      <div className="dialog-body" style={{ overflowWrap: 'anywhere' }}>
        <strong>{request.name} wants to {request.files ? 'add media to ' : 'work on '}{request.project}</strong>
        <div>Launched by <bdi>{request.launcher}</bdi></div>
        {request.files ? <>
          <p>Copy these {request.files.length} files into the media pool? This leaves the timeline unchanged.</p>
          <ol style={{ maxHeight: '36vh', overflowY: 'auto', paddingLeft: 32 }}>
            {request.files.map(file => <li key={file}><bdi>{file}</bdi></li>)}
          </ol>
          {request.imported != null && <p role="status">Importing {request.imported} of {request.files.length}…</p>}
        </> : <>
          <p>The agent can inspect this project and propose edits. You decide which edits go on the main timeline.</p>
          <label>Allow access for{' '}
            <select value={minutes} onChange={e => setMinutes(Number(e.target.value))}>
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
          {request.files ? 'Import files' : 'Allow'}
        </button>
      </div>
    </NativeModal>}
  </>;
}
