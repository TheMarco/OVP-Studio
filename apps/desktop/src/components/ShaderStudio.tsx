import { invoke } from '@tauri-apps/api/core';
import { clipFrame, keyframes, sampleCurve, setKeyframe } from '../keyframes';
import { confirm, open as openDialog, save as saveDialog } from '@tauri-apps/plugin-dialog';
import { getCurrentWebviewWindow } from '@tauri-apps/api/webviewWindow';
import { useEffect, useMemo, useRef, useState } from 'react';
import type { Project, Transaction } from '../types';
import './shader.css';

type Dictionary = Record<string, unknown>;
type ControlType = 'slider' | 'toggle' | 'color' | 'choice';
interface ControlDef {
  type: ControlType; label?: string; min?: number; max?: number; step?: number;
  default: unknown; values?: string[];
}
interface ShaderManifest {
  name: string; version: string; author?: string;
  type: 'effect' | 'generator' | 'overlay' | 'visualizer' | 'transition';
  language?: 'glsl' | 'wgsl'; controls: Record<string, ControlDef>;
  presets?: Record<string, Record<string, unknown>>;
}
interface ShaderPackage { manifest: ShaderManifest; source: string }
interface PluginEntry { hash: string; builtin: boolean; manifest: ShaderManifest; source: string }
interface PendingEntry { hash: string; manifest: ShaderManifest; source: string }
interface StudioProps {
  project: Project; branch: string; frame: number; selected: string | null;
  commit: (description: string, ops: Dictionary[]) => Promise<boolean | undefined>;
  onSelect: (id: string) => void;
  onClose: () => void;
}

type Report = {
  plugins?: PluginEntry[]; pending?: PendingEntry[]; package?: ShaderPackage; hash?: string;
  warnings?: string[]; png?: string; clipId?: string; effectId?: string; backupName?: string;
};
const request = (branch: string, body: Dictionary) =>
  invoke<{ report: Report; transaction?: Transaction }>('studio_request', { branch, body });

const TYPES = ['effect', 'generator', 'overlay', 'visualizer', 'transition'] as const;

function validateShape(value: unknown): { pkg?: ShaderPackage; errors: string[] } {
  const errors: string[] = [];
  const v = value as { manifest?: Partial<ShaderManifest>; source?: unknown } | null;
  if (!v || typeof v !== 'object') return { errors: ['File is not a JSON object with manifest and source.'] };
  const m = v.manifest;
  if (!m || typeof m !== 'object') errors.push('Missing manifest object.');
  else {
    if (!m.name || typeof m.name !== 'string') errors.push('manifest.name is required.');
    if (!m.version || typeof m.version !== 'string') errors.push('manifest.version is required.');
    if (!m.type || !(TYPES as readonly string[]).includes(m.type as string))
      errors.push(`manifest.type must be one of ${TYPES.join(', ')}.`);
    if (m.controls !== undefined && (!m.controls || typeof m.controls !== 'object')) errors.push('Use an object for controls.');
    else for (const [k, c] of Object.entries(m.controls ?? {})) {
      const ctrl = c as Partial<ControlDef>;
      if (!ctrl || !['slider', 'toggle', 'color', 'choice'].includes(ctrl.type as string)) {
        errors.push(`Control "${k}" needs type slider, toggle, color or choice.`);
        continue;
      }
      if (ctrl.default === undefined) errors.push(`Control "${k}" needs a default value.`);
      if (ctrl.type === 'choice' && (!ctrl.values || !ctrl.values.length))
        errors.push(`Choice control "${k}" needs values.`);
    }
    if (m.language && !['glsl', 'wgsl'].includes(m.language)) errors.push('language must be glsl or wgsl.');
  }
  if (typeof v.source !== 'string' || !v.source.trim()) errors.push('source must be non-empty shader text.');
  if (errors.length) return { errors };
  return { pkg: value as ShaderPackage, errors };
}

function defaultParams(manifest: ShaderManifest): Dictionary {
  const out: Dictionary = {};
  for (const [k, c] of Object.entries(manifest.controls ?? {})) out[k] = c.default;
  return out;
}

function splitReserved(params: Dictionary): { controls: Dictionary; mix: number; aux: string } {
  const controls: Dictionary = {};
  let mix = 1;
  let aux = '';
  for (const [k, v] of Object.entries(params)) {
    if (k === 'ovpMix' && typeof v === 'number') mix = v;
    else if (k === 'ovpAux' && typeof v === 'string') aux = v;
    else controls[k] = v;
  }
  return { controls, mix, aux };
}

export function ShaderStudioModal(props: StudioProps) {
  const { project, branch, frame, selected, commit, onClose } = props;
  const seq = project.sequences[project.mainSequenceId];
  const selection = selected ? seq.clips[selected] : undefined;
  const clip = selection && seq.tracks[selection.trackId]?.kind === 'video' ? selection : undefined;
  const clipLocal = clip ? clipFrame(frame, clip) : 0;
  const dialogRef = useRef<HTMLDialogElement>(null);

  const [tab, setTab] = useState<'browse' | 'edit' | 'review'>('browse');
  const [plugins, setPlugins] = useState<PluginEntry[]>([]);
  const [pending, setPending] = useState<PendingEntry[]>([]);
  const [query, setQuery] = useState('');
  const [cat, setCat] = useState<'all' | 'fav' | ShaderManifest['type']>('all');
  const [favs, setFavs] = useState<string[]>(() => {
    try { return JSON.parse(localStorage.getItem('ovp-shader-favs') ?? '[]') as string[]; }
    catch { return []; }
  });
  const [selHash, setSelHash] = useState<string | null>(null);
  const [preferredId, setPreferredId] = useState<string | null>(null);
  const [params, setParams] = useState<Dictionary>({});
  const [mix, setMix] = useState(1);
  const [preset, setPreset] = useState('');
  const [asNew, setAsNew] = useState(false);
  const [start, setStart] = useState(frame);
  const [length, setLength] = useState(96);
  const [auxId, setAuxId] = useState('');
  const [enabled, setEnabled] = useState(true);
  const [preview, setPreview] = useState<{ png: string; hash: string } | null>(null);
  const [showOrig, setShowOrig] = useState(false);
  const [orig, setOrig] = useState<Record<string, string>>({});
  const originalRequest = useRef(0);
  const [thumbs, setThumbs] = useState<Record<string, string>>({});
  const [hoverHash, setHoverHash] = useState<string | null>(null);
  const [message, setMessage] = useState('');
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(false);
  const [dropOver, setDropOver] = useState(false);
  const [editManifest, setEditManifest] = useState('{\n  "name": "My effect",\n  "version": "0.1.0",\n  "type": "effect",\n  "language": "glsl",\n  "controls": {}\n}');
  const [editSource, setEditSource] = useState('vec4 effect(vec2 uv) {\n  return source(uv);\n}');
  const [draftPng, setDraftPng] = useState<string>();
  const [diag, setDiag] = useState<string[]>([]);
  const [review, setReview] = useState<{ pkg: ShaderPackage; hash: string } | null>(null);
  const [confirmInstall, setConfirmInstall] = useState(false);

  const previewToken = useRef(0);
  const thumbBusy = useRef(false);
  const paramsKey = JSON.stringify(params);

  useEffect(() => {
    const el = dialogRef.current;
    if (el && !el.open) el.showModal();
  }, []);

  async function refresh() {
    setError('');
    try {
      const { report } = await request(branch, { action: 'shader_list' });
      setPlugins(report.plugins ?? []);
      if (report.warnings?.length) setMessage(report.warnings.join("\n"));
      setPending(report.pending ?? []);
    } catch (e) { setError(String(e)); }
  }
  useEffect(() => { void refresh(); }, [branch]);

  // Tauri file drop: native paths land here.
  useEffect(() => {
    let unlisten: (() => void) | undefined;
    (async () => {
      try {
        const win = getCurrentWebviewWindow();
        unlisten = await win.onDragDropEvent((event) => {
          const raw = event as unknown as {
            payload?: { type: string; paths?: string[] }; type?: string; paths?: string[];
          };
          const payload = raw.payload ?? raw;
          if (payload.type === 'over') setDropOver(true);
          else if (payload.type === 'leave' || payload.type === 'enter') setDropOver(payload.type === 'enter');
          if (payload.type === 'drop') {
            setDropOver(false);
            void importPaths(payload.paths ?? []);
          }
        });
      } catch { /* browser preview: file picker below covers this */ }
    })();
    return () => { unlisten?.(); };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [branch]);

  const selectedPlugin = useMemo(
    () => plugins.find((p) => p.hash === selHash) ?? null, [plugins, selHash]);
  const activeManifest = selectedPlugin?.manifest ?? review?.pkg.manifest ?? null;
  const activeSource = selectedPlugin?.source ?? review?.pkg.source ?? '';

  // A package hash identifies the shader, not its place in the clip's stack.
  function instancesOf(hash: string | null) {
    if (!clip || !hash) return [];
    return clip.effectOrder.flatMap(id => {
      const fx = clip.effects[id];
      return fx.type === 'shader.plugin' && fx.packageHash === hash ? [{ id, fx }] : [];
    });
  }
  const copies = instancesOf(selHash);
  const existing = copies.find(item => item.id === preferredId) ?? copies[0];
  const origKey = JSON.stringify([project.revision, selHash, asNew, selected, existing?.id, Math.round(frame)]);

  useEffect(() => {
    ++originalRequest.current;
    setShowOrig(false);
  }, [origKey]);

  const missing = useMemo(() => {
    const out: Array<{ clipId: string; clipName: string; effectId: string; hash: string }> = [];
    for (const [clipId, c] of Object.entries(seq.clips)) {
      for (const effectId of c.effectOrder) {
        const fx = c.effects[effectId];
        const hash = (fx.packageHash ?? (fx.params as Dictionary).packageHash) as string | undefined;
        if (fx.type === 'shader.plugin' && hash && !plugins.some((p) => p.hash === hash))
          out.push({ clipId, clipName: c.name, effectId, hash });
      }
    }
    return out;
  }, [seq, plugins]);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    return plugins.filter((p) => {
      if (cat === 'fav' && !favs.includes(p.hash)) return false;
      if (cat !== 'all' && cat !== 'fav' && p.manifest.type !== cat) return false;
      if (q && !(p.manifest.name.toLowerCase().includes(q) ||
        (p.manifest.author ?? '').toLowerCase().includes(q))) return false;
      return true;
    });
  }, [plugins, query, cat, favs]);

  function toggleFav(hash: string) {
    setFavs((prev) => {
      const next = prev.includes(hash) ? prev.filter((h) => h !== hash) : [...prev, hash];
      try { localStorage.setItem('ovp-shader-favs', JSON.stringify(next)); } catch { /* ignore */ }
      return next;
    });
  }

  function select(hash: string | null, effectId: string | null = null) {
    setSelHash(hash);
    setPreferredId(effectId);
    setReview(null);
  }

  // Re-read controls when switching copies, adding a layer, reinstalling a
  // missing package, or removing the current copy. A library refresh alone
  // must not throw away an in-progress edit.
  useEffect(() => {
    if (!selectedPlugin) return;
    const base = defaultParams(selectedPlugin.manifest);
    const { controls, mix: amount, aux } = splitReserved(existing?.fx.params ?? {});
    setPreferredId(existing?.id ?? null);
    setParams({ ...base, ...controls });
    setMix(amount);
    setAuxId(aux);
    setEnabled(existing?.fx.enabled ?? true);
    setPreview(null);
    setPreset('');
    const kind = selectedPlugin.manifest.type;
    setAsNew(!existing && (kind === 'generator' || kind === 'visualizer' || (!clip && kind === 'overlay')));
  }, [selectedPlugin?.hash, selected, existing?.id]);

  useEffect(() => {
    if (selHash || review || !plugins.length || tab !== 'browse') return;
    const attached = plugins.find((p) => instancesOf(p.hash).length);
    select((attached ?? plugins[0]).hash);
  }, [plugins, selHash, tab, review]);

  useEffect(() => {
    setConfirmInstall(false);
    setPreview(null);
  }, [review]);

  function applyPreset(name: string) {
    setPreset(name);
    if (!activeManifest || !name) return;
    const values = activeManifest.presets?.[name];
    if (values) setParams((prev) => ({ ...prev, ...values }));
  }

  // Debounced live preview for the selected or reviewed shader. No overlap.
  useEffect(() => {
    const pkg: ShaderPackage | null = selectedPlugin
      ? { manifest: selectedPlugin.manifest, source: selectedPlugin.source }
      : review?.pkg ?? null;
    if (!pkg) { setPreview(null); return; }
    const target = !review && !asNew && clip ? selected : null;
    const body: Dictionary = {
      action: 'shader_preview', ...(selectedPlugin ? { hash: selectedPlugin.hash } : { package: pkg }), params,
      frame: target ? Math.round(frame) : 24, clipId: target ?? undefined,
      mix: review ? 1 : mix, auxClipId: target ? auxId || undefined : undefined,
      effectId: target ? existing?.id : undefined,
    };
    const t = setTimeout(() => {
      const my = ++previewToken.current;
      void (async () => {
        try {
          const { report } = await request(branch, body);
          if (previewToken.current === my && report.png)
            setPreview({ png: report.png, hash: report.hash ?? '' });
        } catch (e) { if (previewToken.current === my) setMessage(String(e)); }
      })();
    }, 350);
    return () => { clearTimeout(t); ++previewToken.current; };
  }, [selectedPlugin, review, paramsKey, frame, asNew, clip, selected, branch, mix, auxId, existing?.id]);

  async function showOriginal() {
    const pkg: ShaderPackage | null = selectedPlugin
      ? { manifest: selectedPlugin.manifest, source: selectedPlugin.source }
      : review?.pkg ?? null;
    if (!pkg) return;
    const id = ++originalRequest.current;
    if (orig[origKey]) { setShowOrig(true); return; }
    try {
      const { report } = await request(branch, {
        action: 'shader_preview', ...(selectedPlugin ? { hash: selectedPlugin.hash } : { package: pkg }), params,
        frame: !asNew && clip ? Math.round(frame) : 24, before: true,
        clipId: (!asNew && clip) ? selected : undefined, effectId: !asNew ? existing?.id : undefined,
      });
      if (id === originalRequest.current && report.png) {
        setOrig({ [origKey]: report.png });
        setShowOrig(true);
      }
    } catch (e) { if (id === originalRequest.current) setError(String(e)); }
  }

  async function fetchThumb(entry: PluginEntry, atFrame: number) {
    const key = entry.hash;
    if (thumbBusy.current) return;
    thumbBusy.current = true;
    try {
      const { report } = await request(branch, {
        action: 'shader_preview',
        hash: entry.hash,
        frame: atFrame,
      });
      if (report.png) setThumbs((prev) => ({ ...prev, [key]: report.png as string }));
    } catch { /* thumbnails are best-effort */ }
    finally { thumbBusy.current = false; }
  }
  useEffect(() => {
    let stop = false;
    void (async () => {
      for (const p of plugins.slice(0, 12)) {
        if (stop) break;
        if (!thumbs[p.hash]) await fetchThumb(p, 24);
      }
    })();
    return () => { stop = true; };
  }, [plugins]);
  // Animate the hovered row: step frames forward, one request at a time.
  useEffect(() => {
    if (!hoverHash) return;
    const entry = plugins.find((p) => p.hash === hoverHash);
    if (!entry) return;
    let at = Math.round(frame);
    void fetchThumb(entry, at);
    const id = setInterval(() => {
      at += 6;
      void fetchThumb(entry, at);
    }, 600);
    return () => clearInterval(id);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [hoverHash, frame, plugins]);

  async function commitTx(promise: Promise<{ report: Report; transaction?: Transaction }>) {
    setBusy(true); setError(''); setMessage('');
    try {
      const { report, transaction: tx } = await promise;
      if (tx) {
        if (tx.baseRevision !== project.revision || tx.projectId !== project.projectId)
          throw Error('Project changed. Run again.');
        if (!await commit(tx.description, tx.operations)) throw Error('Could not apply edit.');
      }
      if (report.clipId) setMessage('Applied to timeline.');
      if (report.backupName) setMessage('Shader restored. The previous file is saved as ' + report.backupName + ' in your shader library.');
      await refresh();
      return report;
    } catch (e) { setError(String(e)); }
    finally { setBusy(false); }
  }

  async function applyUpdate() {
    if (!selectedPlugin) return;
    if (!asNew && !clip) { setError('Select a clip first, or apply as a new layer.'); return; }
    const cleanMix = Math.min(1, Math.max(0, mix));
    const body: Dictionary = {
      action: 'shader_apply', hash: selectedPlugin.hash, params,
      mix: cleanMix, enabled,
      clipId: asNew ? undefined : selected ?? undefined,
      effectId: !asNew && existing && existing.fx.packageHash === selectedPlugin.hash
        ? existing.id : undefined,
      auxClipId: auxId || undefined,
      start: asNew ? Math.round(start) : undefined,
      length: asNew ? Math.round(length) : undefined,
    };
    const result = await commitTx(request(branch, body));
    if (result?.clipId) {
      setPreferredId(result.effectId ?? null);
      props.onSelect(result.clipId);
      setAsNew(false);
      setShowOrig(false);
    }
  }

  async function removeEffect(clipId: string, effectId: string) {
    await commitTx(request(branch, { action: 'shader_remove', clipId, effectId }));
  }

  async function toggleExisting() {
    if (!existing || !clip || !selected) return;
    const fx = existing.fx;
    const body: Dictionary = {
      action: 'shader_apply', hash: (fx.packageHash ?? '') as string,
      enabled: !fx.enabled,
      clipId: selected, effectId: existing.id,
    };
    if (await commitTx(request(branch, body))) setEnabled(!fx.enabled);
  }

  async function importPaths(paths: string[]) {
    if (!paths.length) return;
    if (paths.length > 1) {
      setError('Drop one shader at a time so you can review each package before installing it.');
      return;
    }
    setBusy(true); setError(''); setMessage('');
    try {
      const path = paths[0];
      const { report } = await request(branch, { action: 'shader_import', path });
      if (!report.package) throw Error(`No shader found at ${path}.`);
      const { errors } = validateShape(report.package);
      if (errors.length) throw Error(`Invalid package at ${path}: ${errors[0]}`);
      setReview({ pkg: report.package, hash: report.hash ?? '' });
      setSelHash(null);
      setParams(defaultParams(report.package.manifest));
      setTab('review');
      setMessage(`Review “${report.package.manifest.name}” before installing.`);
    } catch (e) { setError(String(e)); }
    finally { setBusy(false); }
  }

  async function importFile() {
    const picked = await openDialog({
      multiple: false, title: 'Import shader package',
      filters: [{ name: 'Shader package', extensions: ['ovpshader', 'json'] }],
    });
    if (typeof picked === 'string' && picked) await importPaths([picked]);
  }

  async function importFolder() {
    const picked = await openDialog({ directory: true, multiple: false, title: 'Import shader folder' });
    if (typeof picked === 'string' && picked) await importPaths([picked]);
  }

  async function importJsonText(text: string) {
    let value: unknown;
    try { value = JSON.parse(text); }
    catch { setError('That is not valid JSON. Check brackets and quotes.'); return; }
    const { pkg, errors } = validateShape(value);
    if (!pkg) { setError(errors.join('\n')); setDiag(errors); return; }
    setDiag([]);
    setBusy(true); setError('');
    try {
      const { report } = await request(branch, { action: 'shader_validate', package: pkg });
      setReview({ pkg, hash: report.hash ?? '' });
      setSelHash(null);
      setParams(defaultParams(pkg.manifest));
      setTab('review');
      setMessage(`Review “${pkg.manifest.name}” before installing.`);
    } catch (e) { setError(String(e)); }
    finally { setBusy(false); }
  }

  async function installReview() {
    if (!review) return;
    const ok = await confirm(
      `Add “${review.pkg.manifest.name} v${review.pkg.manifest.version}” to the shader library?`,
      { title: 'Install shader', kind: 'info' });
    if (!ok) return;
    setConfirmInstall(false);
    const result = await commitTx(request(branch, { action: 'shader_install', package: review.pkg }));
    if (!result) return;
    select(result.hash ?? null);
    setTab('browse');
  }

  async function rejectPending(hash: string) {
    await commitTx(request(branch, { action: 'shader_reject', hash }));
  }

  async function exportSelected() {
    if (!selectedPlugin) return;
    const picked = await saveDialog({
      defaultPath: `${selectedPlugin.manifest.name}.ovpshader`,
      filters: [{ name: 'Shader package', extensions: ['ovpshader'] }],
    });
    if (typeof picked !== 'string' || !picked) return;
    setBusy(true); setError('');
    try {
      await request(branch, {
        action: 'shader_export',
        package: { manifest: selectedPlugin.manifest, source: selectedPlugin.source },
        path: picked,
      });
      setMessage(`Exported to ${picked}.`);
    } catch (e) { setError(String(e)); }
    finally { setBusy(false); }
  }

  const [jsonText, setJsonText] = useState('');

  useEffect(() => { setDraftPng(undefined); }, [editManifest, editSource]);
  async function validateDraft(previewDraft = false) {
    const pkg = runEditorDiagnostics();
    if (!pkg) return;
    setBusy(true); setError('');
    try {
      const { report } = await request(branch, { action: previewDraft ? 'shader_preview' : 'shader_validate', package: pkg, frame: 24 });
      if (report.png) setDraftPng(report.png);
      setMessage(`Valid draft. Hash ${report.hash ?? ''}.`);
    } catch (e) { setError(String(e)); }
    finally { setBusy(false); }
  }

  async function installDraft() {
    const pkg = runEditorDiagnostics();
    if (!pkg) return;
    const ok = await confirm(
      `Add “${pkg.manifest.name} v${pkg.manifest.version}” to the shader library?`,
      { title: 'Install shader', kind: 'info' });
    if (!ok) return;
    const result = await commitTx(request(branch, { action: 'shader_install', package: pkg }));
    if (!result) return;
    select(result.hash ?? null);
    setTab('browse');
  }

  async function exportDraft() {
    const pkg = runEditorDiagnostics();
    if (!pkg) return;
    const picked = await saveDialog({
      defaultPath: `${pkg.manifest.name || 'shader'}.ovpshader`,
      filters: [{ name: 'Shader package', extensions: ['ovpshader'] }],
    });
    if (typeof picked !== 'string' || !picked) return;
    setBusy(true); setError('');
    try {
      await request(branch, { action: 'shader_export', package: pkg, path: picked });
      setMessage(`Exported to ${picked}.`);
    } catch (e) { setError(String(e)); }
    finally { setBusy(false); }
  }

  function loadSelectedIntoEditor() {
    if (!selectedPlugin) return;
    setEditManifest(JSON.stringify(selectedPlugin.manifest, null, 2));
    setEditSource(selectedPlugin.source);
    setDiag([]);
    setTab('edit');
  }

  function runEditorDiagnostics(): ShaderPackage | null {
    const found: string[] = [];
    let manifest: ShaderManifest | null = null;
    try { manifest = JSON.parse(editManifest) as ShaderManifest; }
    catch { found.push('Manifest is not valid JSON.'); }
    if (!editSource.trim()) found.push('Source is empty.');
    else if (!/effect\s*\(/.test(editSource)) found.push('Source should define vec4 effect(vec2 uv).');
    if (manifest) {
      const { errors } = validateShape({ manifest, source: editSource });
      found.push(...errors);
    }
    setDiag(found);
    if (found.length || !manifest) return null;
    return { manifest, source: editSource };
  }

  const canAddLayer = activeManifest && !['effect', 'transition'].includes(activeManifest.type);
  const isUpdate = !asNew && !!selectedPlugin && !!existing &&
    existing.fx.packageHash === selectedPlugin.hash;
  const presetNames = activeManifest?.presets ? Object.keys(activeManifest.presets) : [];
  const shownPng = showOrig ? orig[origKey] : preview?.png;

  return (
    <dialog
      ref={dialogRef}
      className="shader-sheet"
      onClose={onClose}
      onCancel={(e) => { e.preventDefault(); onClose(); }}
      onKeyDown={(e) => e.stopPropagation()}
    >
      <div className="shader-header">
        <h2>Shader Studio</h2>
        <div className="shader-tabs" role="tablist" aria-label="Shader sections">
          <button aria-pressed={tab === 'browse'} onClick={() => setTab('browse')}>Browse</button>
          <button aria-pressed={tab === 'edit'} onClick={() => setTab('edit')}>Create</button>
          <button aria-pressed={tab === 'review'} onClick={() => setTab('review')}>
            Review{pending.length ? ` (${pending.length})` : ''}
          </button>
        </div>
        <button onClick={onClose} aria-label="Close Shader Studio">Close</button>
      </div>
      <fieldset className="shader-body" disabled={busy}>
        {error
          ? <output className="shader-err" aria-live="polite">{error}</output>
          : <output className="shader-output" aria-live="polite">{busy ? 'Working…' : message}</output>}

        {tab === 'browse' && <>
          <div className="shader-row">
            <input placeholder="Search shaders" value={query} onChange={(e) => setQuery(e.target.value)}
              aria-label="Search shaders" />
            <select value={cat} onChange={(e) => setCat(e.target.value as typeof cat)} aria-label="Category">
              <option value="all">All kinds</option>
              <option value="fav">Favorites</option>
              {TYPES.map((t) => <option key={t} value={t}>{t}</option>)}
            </select>
            <button onClick={() => void refresh()}>Reload</button>
          </div>
          <div className="shader-grid">
            {filtered.map((p) => {
              const still = thumbs[p.hash];
              return (
                <div key={p.hash} className="shader-card" aria-current={p.hash === selHash}
                  onMouseEnter={() => setHoverHash(p.hash)}
                  onMouseLeave={() => setHoverHash((h) => (h === p.hash ? null : h))}>
                  {still
                    ? <img src={`data:image/png;base64,${still}`} alt="" />
                    : <div className="shader-thumb-empty">Hover to preview</div>}
                  <h4>{p.manifest.name}</h4>
                  <div className="shader-row">
                    <span className="shader-pill">{p.manifest.type}</span>
                    {p.builtin && <span className="shader-pill">Built-in</span>}
                  </div>
                  <div className="shader-row">
                    <button onClick={() => select(p.hash)}>Open</button>
                    <button onClick={() => toggleFav(p.hash)} aria-pressed={favs.includes(p.hash)}
                      title="Favorite">{favs.includes(p.hash) ? '★' : '☆'}</button>
                  </div>
                </div>
              );
            })}
          </div>
          {!filtered.length && <p>No shaders match. Try another search.</p>}

          {selectedPlugin && activeManifest && <>
            <h3>{activeManifest.name} v{activeManifest.version}
              {activeManifest.author ? ` · ${activeManifest.author}` : ''}</h3>
            <p>{clip ? `Target clip: ${clip.name}` : canAddLayer
              ? 'No clip selected. You can add this shader as a new layer.'
              : 'Select a video clip on the timeline to use this shader. The preview shows a sample.'}</p>
            {!asNew && copies.length > 1 && (
              <div className="shader-row">
                <label htmlFor="shader-instance">Effect copy</label>
                <select id="shader-instance" value={existing.id}
                  onChange={(e) => select(selectedPlugin.hash, e.target.value)}>
                  {copies.map(({ id, fx }, index) => (
                    <option key={id} value={id}>{index + 1} · {fx.enabled ? 'Enabled' : 'Disabled'} · {id}</option>
                  ))}
                </select>
              </div>
            )}
            <div className="shader-main">
              <div className="shader-preview">
                {shownPng
                  ? <img src={`data:image/png;base64,${shownPng}`} alt={showOrig ? 'Original frame' : 'Shader preview'} />
                  : <div className="shader-thumb-empty">Rendering preview…</div>}
                <div className="shader-row">
                  <button aria-pressed={!showOrig} onClick={() => { ++originalRequest.current; setShowOrig(false); }}>Result</button>
                  <button aria-pressed={showOrig} onClick={() => void showOriginal()}>Original</button>
                </div>
              </div>
              <div>
                {presetNames.length > 0 && (
                  <div className="shader-row">
                    <label htmlFor="shader-preset">Preset</label>
                    <select id="shader-preset" value={preset} onChange={(e) => applyPreset(e.target.value)}>
                      <option value="">Custom</option>
                      {presetNames.map((n) => <option key={n} value={n}>{n}</option>)}
                    </select>
                  </div>
                )}
                {Object.entries(activeManifest.controls ?? {}).map(([k, c]) => (
                  <ShaderControlField key={k} name={k} def={c}
                    value={params[k] ?? c.default} localFrame={asNew ? 0 : clipLocal}
                    save={(v) => setParams((prev) => ({ ...prev, [k]: v }))} />
                ))}
                <div className="shader-param">
                  <label htmlFor="shader-mix">Mix</label>
                  <input id="shader-mix" type="range" min={0} max={1} step={0.01} value={mix}
                    onChange={(e) => setMix(Number(e.target.value))} />
                  <input type="number" min={0} max={1} step={0.01} value={mix}
                    onChange={(e) => setMix(Number(e.target.value))} aria-label="Mix value" />
                </div>
                <div className="shader-row">
                  <label><input type="radio" checked={!asNew} onChange={() => setAsNew(false)}
                    disabled={!clip} /> Selected clip</label>
                  <label><input type="radio" checked={asNew} disabled={!canAddLayer} onChange={() => setAsNew(true)} /> New layer</label>
                </div>
                {asNew && (
                  <div className="shader-row">
                    <label>Start <input type="number" value={start}
                      onChange={(e) => setStart(Number(e.target.value))} /></label>
                    <label>Length <input type="number" min={1} value={length}
                      onChange={(e) => setLength(Number(e.target.value))} /></label>
                  </div>
                )}
                {activeManifest.type === 'transition' && (
                  <div className="shader-row">
                    <label htmlFor="shader-aux">Second clip</label>
                    <select id="shader-aux" value={auxId} onChange={(e) => setAuxId(e.target.value)}>
                      <option value="">None</option>
                      {Object.entries(seq.clips).filter(([id, c]) => id !== selected && seq.tracks[c.trackId]?.kind === 'video').map(([id, c]) => (
                        <option key={id} value={id}>{c.name}</option>
                      ))}
                    </select>
                  </div>
                )}
                <div className="shader-row">
                  <button disabled={busy || (!asNew && !clip) || (activeManifest.type === 'transition' && !auxId)} onClick={() => void applyUpdate()}>
                    {isUpdate ? 'Update effect' : asNew ? 'Add layer' : 'Apply to clip'}
                  </button>
                  {existing && !asNew && <>
                    <button onClick={() => void toggleExisting()}>
                      {existing.fx.enabled ? 'Disable' : 'Enable'}
                    </button>
                    <button onClick={() => void removeEffect(selected as string, existing.id)}>
                      Remove
                    </button>
                  </>}
                  <button onClick={() => void exportSelected()}>Export package…</button>
                  <button onClick={loadSelectedIntoEditor}>Edit copy</button>
                </div>
                <div className="shader-row">
                  <label><input type="checkbox" checked={enabled}
                    onChange={(e) => setEnabled(e.target.checked)} /> Enabled</label>
                </div>
              </div>
            </div>
            <details>
              <summary>Source</summary>
              <pre className="shader-mono">{activeSource}</pre>
            </details>
          </>}

          {missing.length > 0 && (
            <section>
              <h3>Missing shaders</h3>
              <p>These effects remember a shader that is not in the library. Remove them to clear the slot.</p>
              {missing.map((m) => (
                <div key={m.effectId} className="shader-row">
                  <span>{m.clipName}: {m.hash.slice(0, 8)}…</span>
                  <button onClick={() => void removeEffect(m.clipId, m.effectId)}>Remove effect</button>
                </div>
              ))}
            </section>
          )}
        </>}

        {tab === 'edit' && <>
          <p>Describe the look in controls, paste GLSL or WGSL below, then check, validate and install.</p>
          <div className="shader-row">
            <button onClick={loadSelectedIntoEditor} disabled={!selectedPlugin}>Load selected</button>
            <button onClick={() => void validateDraft()}>Validate</button>
            <button onClick={() => void validateDraft(true)}>Preview</button>
            <button onClick={() => void installDraft()}>Install…</button>
            <button onClick={() => void exportDraft()}>Export…</button>
          </div>
          {draftPng && <img src={'data:image/png;base64,' + draftPng} alt="Draft preview" width={240} />}
          {diag.length > 0 && (
            <ul className="shader-diag">
              {diag.map((d, i) => <li key={i}>{d}</li>)}
            </ul>
          )}
          <label htmlFor="shader-manifest">Manifest (JSON)</label>
          <textarea id="shader-manifest" className="shader-code shader-mono" value={editManifest}
            onChange={(e) => setEditManifest(e.target.value)} spellCheck={false} />
          <label htmlFor="shader-source">Source</label>
          <textarea id="shader-source" className="shader-code shader-mono" value={editSource}
            onChange={(e) => setEditSource(e.target.value)} spellCheck={false} />
        </>}

        {tab === 'review' && <>
          <p>Nothing installs automatically. A package joins the library only after you approve it here.</p>
          <div className={dropOver ? 'shader-drop shader-drop-over' : 'shader-drop'}>
            Drop a .ovpshader file or shader folder here.
          </div>
          <div className="shader-row">
            <button onClick={() => void importFile()}>Import file…</button>
            <button onClick={() => void importFolder()}>Import folder…</button>
          </div>
          <label htmlFor="shader-json">Or paste one-file package JSON</label>
          <textarea id="shader-json" className="shader-code shader-mono" value={jsonText}
            onChange={(e) => setJsonText(e.target.value)} spellCheck={false} />
          <div className="shader-row">
            <button onClick={() => void importJsonText(jsonText)}>Review pasted JSON</button>
          </div>
          {review && (
            <section>
              <h3>{review.pkg.manifest.name} v{review.pkg.manifest.version} · {review.hash.slice(0, 8)}…</h3>
              <details><summary>Manifest and shader source</summary>
                <pre className="shader-code">{JSON.stringify(review.pkg.manifest, null, 2)}</pre>
                <pre className="shader-code">{review.pkg.source}</pre>
              </details>
              <p>Type {review.pkg.manifest.type} · {Object.keys(review.pkg.manifest.controls ?? {}).length} controls.</p>
              <div className="shader-row">
                {preview?.png && <img src={`data:image/png;base64,${preview.png}`} alt="Package preview"
                  style={{ width: '240px', aspectRatio: '16/9', objectFit: 'cover', borderRadius: '6px' }} />}
              </div>
              <div className="shader-row">
                <label><input type="checkbox" checked={confirmInstall}
                  onChange={(e) => setConfirmInstall(e.target.checked)} /> I reviewed this package</label>
                <button disabled={!confirmInstall} onClick={() => void installReview()}>Install…</button>
                <button onClick={() => { setReview(null); setConfirmInstall(false); }}>Discard</button>
              </div>
            </section>
          )}
          {pending.length > 0 && <>
            <h3>Waiting on approval</h3>
            {pending.map((p) => (
              <div key={p.hash} className="shader-row">
                <span>{p.manifest.name} v{p.manifest.version} · {p.hash.slice(0, 8)}…</span>
                <button onClick={() => {
                  setReview({ pkg: { manifest: p.manifest, source: p.source }, hash: p.hash });
                  setSelHash(null);
                  setParams(defaultParams(p.manifest));
                  setMessage(`Review “${p.manifest.name}” before installing.`);
                }}>Review</button>
                <button onClick={() => void rejectPending(p.hash)}>Reject</button>
              </div>
            ))}
          </>}
        </>}
      </fieldset>
    </dialog>
  );
}

function ShaderControlField({ name, def, value, localFrame, save }: {
  name: string; def: ControlDef; value: unknown; localFrame: number;
  save: (v: unknown) => void;
}) {
  const label = def.label ?? name;
  if (def.type === 'toggle') {
    const checked = value === true || value === 1 || value === 'true';
    return (
      <div className="shader-param">
        <label>{label}</label>
        <input type="checkbox" checked={checked} onChange={(e) => save(e.target.checked)} />
      </div>
    );
  }
  if (def.type === 'choice') {
    const current = String(value ?? def.default ?? '');
    return (
      <div className="shader-param">
        <label>{label}</label>
        <select value={current} onChange={(e) => save(e.target.value)}>
          {(def.values ?? []).map((v) => <option key={v} value={v}>{v}</option>)}
        </select>
      </div>
    );
  }
  if (def.type === 'color') {
    const current = String(value ?? def.default ?? '#ffffff');
    const swatch = /^#[0-9a-fA-F]{6}/.test(current) ? current.slice(0, 7) : '#ffffff';
    return (
      <div className="shader-param">
        <label>{label}</label>
        <input type="color" value={swatch} aria-label={`${label} picker`}
          onChange={(e) => save(e.target.value + (current.length === 9 ? current.slice(7) : ''))} />
        <input value={current} onChange={(e) => save(e.target.value)} aria-label={`${label} hex`} />
      </div>
    );
  }
  const keys = keyframes(value);
  const current = sampleCurve(keys, localFrame)
    ?? (typeof value === 'number' ? value : Number(def.default ?? 0));
  const min = def.min ?? 0;
  const max = def.max ?? 1;
  const step = def.step ?? 0.01;
  function setScalar(n: number) {
    if (!Number.isFinite(n)) return;
    save(keys.length ? setKeyframe(keys, localFrame, n) : n);
  }
  function addKey() {
    save(setKeyframe(keys, localFrame, current));
  }
  return (
    <div className="shader-param">
      <label>{label}</label>
      <input type="range" min={min} max={max} step={step} value={current}
        onChange={(e) => setScalar(Number(e.target.value))} aria-label={label} />
      <input type="number" min={min} max={max} step={step} value={current}
        onChange={(e) => setScalar(Number(e.target.value))} aria-label={`${label} value`} />
      <button title="Keyframe at playhead" onClick={addKey}>{keys.length ? '◆' : '◇'}</button>
      {keys.length
        ? <button title="Clear keyframes" onClick={() => save(current)}>Flat</button>
        : null}
    </div>
  );
}
