import { useEffect, useRef, useState } from 'react';
import { useProjectInvoke } from '../projectIPC';
import type { Project } from '../types';
import './motion.css';

type Props = { project: Project; branch: string };
type Status = 'ready' | 'generating' | 'queued' | 'failed' | 'none';

// Lives in EditDesk for the whole project/cut session. Tools can unmount
// while a job runs. Only a change to the queued source invalidates that job.
export function useProxyBatch({ project, branch }: Props, visible: boolean) {
  const invoke = useProjectInvoke();
  const [hdOnly, setHdOnly] = useState(false);
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [queue, setQueue] = useState<{id: string; source: string}[]>([]);
  const [active, setActive] = useState<string | null>(null);
  const [ready, setReady] = useState<Record<string, boolean>>({});
  const [failed, setFailed] = useState<Set<string>>(new Set());
  const [useProxies, setUseProxies] = useState(false);
  const [message, setMessage] = useState('');
  const running = useRef(false);
  const statusRequest = useRef(0);

  const rows = Object.entries(visible ? project.assets : {} as Project["assets"])
    .filter(([, a]) => Object.values(a.streams).some(s => s.kind === 'video'))
    .map(([id, a]) => {
      const sizes = Object.values(a.streams)
        .filter(s => s.kind === 'video')
        .map(s => [s.width, s.height] as const);
      const w = Math.max(...sizes.map(([x]) => x));
      const h = Math.max(...sizes.map(([, y]) => y));
      return { id, name: a.name, detail: `${w}×${h}`, hd: w >= 1920 || h >= 1080 };
    })
    .filter(r => !hdOnly || r.hd)
    .sort((a, b) => a.name.localeCompare(b.name));

  function statusOf(id: string): Status {
    if (ready[id]) return 'ready';
    if (active === id) return 'generating';
    if (queue.some(q => q.id === id)) return 'queued';
    if (failed.has(id)) return 'failed';
    return 'none';
  }

  async function refreshStatus() {
    const request = ++statusRequest.current;
    try {
      const st = await invoke<{ useProxies: boolean; ready: Record<string, boolean> }>('proxy_status', { branch });
      if (request !== statusRequest.current) return null;
      setReady(st.ready);
      setUseProxies(st.useProxies);
      return st;
    } catch (e) { setMessage(String(e)); return null; }
  }

  useEffect(() => { if (visible) void refreshStatus(); }, [visible, branch, project.revision]);

  useEffect(() => {
    if (running.current || active || !queue.length) return;
    const [{id, source}] = queue;
    setQueue(q => q.slice(1));
    if (project.assets[id]?.sha256 !== source) {
      setMessage('Skipped media that changed during the batch.');
      return;
    }
    if (ready[id]) return;
    running.current = true;
    setActive(id);
    async function generate() {
      try {
        await invoke('proxy_generate', { branch, revision: project.revision, assetId: id });
        const status = await refreshStatus();
        if (status && !status.ready[id]) throw Error('Proxy could not be verified.');
      } catch (e) {
        setFailed(prev => new Set(prev).add(id));
        setMessage('Proxy failed for '+id+': '+String(e));
      } finally {
        running.current = false;
        setActive(null);
      }
    }
    void generate();
  }, [queue, active, project, branch, ready, invoke]);

  function enqueue(ids: string[]) {
    const jobs = ids.filter(id => id !== active && !ready[id] && project.assets[id])
      .map(id => ({id, source: project.assets[id].sha256}));
    setFailed(prev => new Set([...prev].filter(id => !ids.includes(id))));
    setMessage('');
    setQueue(q => [...q, ...jobs.filter(job => !q.some(p => p.id === job.id))]);
  }

  function cancelRemaining() {
    setQueue([]);
    setMessage(active ? 'Cancelled remaining proxies. The current proxy will finish.' : 'Batch cancelled.');
  }

  async function toggleMode(enabled: boolean) {
    try {
      await invoke<boolean>('proxy_mode', { enabled });
      setUseProxies(enabled);
    } catch (e) { setMessage(String(e)); }
  }

  function toggleSelect(id: string) {
    setSelected(prev => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id); else next.add(id);
      return next;
    });
  }

  return { message, rows, hdOnly, setHdOnly, selected, toggleSelect, enqueue, cancelRemaining,
    pending: queue.length, useProxies, toggleMode, refreshStatus, statusOf };
}

export function ProxyBatchPanel({ batch }: {batch: ReturnType<typeof useProxyBatch>}) {
  const { message, rows, hdOnly, setHdOnly, selected, toggleSelect, enqueue, cancelRemaining,
    pending, useProxies, toggleMode, refreshStatus, statusOf } = batch;
  return (
    <fieldset className="motion-panel">
      <output aria-live="polite">{message}</output>
      <h3>Batch proxies</h3>
      <div>
        <select aria-label="Show" value={hdOnly ? 'hd' : 'all'} onChange={e => setHdOnly(e.target.value === 'hd')}>
          <option value="all">All media</option>
          <option value="hd">1080p and up</option>
        </select>
        <button disabled={selected.size === 0} onClick={() => enqueue(rows.filter(r => selected.has(r.id)).map(r => r.id))}>Queue selected</button>
        <button disabled={!pending} onClick={cancelRemaining}>Cancel remaining</button>
        <button onClick={() => void refreshStatus()}>Refresh</button>
      </div>
      <div><label><input type="checkbox" checked={useProxies} onChange={e => void toggleMode(e.target.checked)} /> Play back with proxies</label></div>
      {rows.length === 0 && <p>No video media in this project.</p>}
      {rows.map(r => {
        const st = statusOf(r.id);
        return <div key={r.id}>
          <label><input type="checkbox" checked={selected.has(r.id)} onChange={() => toggleSelect(r.id)} />{r.name}</label>
          <span>{r.detail}</span>
          <span>{st === 'generating' ? 'Generating…' : st === 'ready' ? 'Ready' : st === 'failed' ? 'Failed' : st === 'queued' ? 'Queued' : 'No proxy'}</span>
          {st === 'failed' && <button onClick={() => enqueue([r.id])}>Retry</button>}
        </div>;
      })}
    </fieldset>
  );
}
