import { open, message, save, confirm as confirmDialog } from '@tauri-apps/plugin-dialog';
import { invoke } from '@tauri-apps/api/core';
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { createOvpClient } from './api';
import { AgentDialogs } from './components/AgentDialogs';
import { AgentReviewPanel } from './components/AgentReviewPanel';
import {
  ExportDialog,
  ImportDialog,
  NewBranchDialog,
  RejectDialog,
} from './components/Dialogs';
import { MotionPanel } from './components/MotionPanel';
import { Inspector } from './components/Inspector';
import { ProgramMonitor } from './components/ProgramMonitor';
import { Timeline } from './components/Timeline';
import { groupEdit } from './selection';
import { clipFrameBounds, frameSample, sequenceTotalFrames } from './timecode';
import type {
  AudioAnalysis,
  BranchCompare,
  HostMode,
  InspectResponse,
  OpenProjectResponse,
  InspectorRegistry,
  Project,
  Proposal,
  Receipt,
  RenderedFramePayload,
  ReviewResult,
  Stream,
  Transaction,
  ViewerRect,
  WaveformTile,
} from './types';

async function chooseProjectPath(title: string, defaultPath: string) {
  const path = await save({ title, defaultPath, filters: [{ name: 'Open Video Project', extensions: ['ovp'] }] });
  if (!path) return null;
  return path.toLowerCase().endsWith('.ovp') ? path : path + '.ovp';
}

export function App() {
  const client = useMemo(() => createOvpClient(), []);

  const [projectDir, setProjectDir] = useState<string>('');
  const [project, setProject] = useState<Project | null>(null);
  const [importProgress, setImportProgress] = useState<number | null>(null);
  const [inspectInfo, setInspectInfo] = useState<InspectResponse | null>(null);
  const [registry, setRegistry] = useState<InspectorRegistry>({});
  const [activeBranch, setActiveBranch] = useState<string>('main');
  const [frame, setFrame] = useState<number>(24);
  const [playing, setPlaying] = useState<boolean>(false);
  const [rate, setRate] = useState<number>(1);
  const [inFrame, setInFrame] = useState<number | null>(null);
  const [outFrame, setOutFrame] = useState<number | null>(null);

  const [selection, setSelection] = useState<string[]>(['c1']);
  const [selectedClipId, setSelectedClipId] = useState<string | null>('c1');
  const [rightTab, setRightTab] = useState<'inspector' | 'motion' | 'review'>('review');
  const [beatSnap,setBeatSnap] = useState('Beats');
  const [editMode, setEditMode] = useState<'ripple' | 'place'>('ripple');
  const [snapEnabled, setSnapEnabled] = useState<boolean>(true);
  const [showDraftOverlay, setShowDraftOverlay] = useState<boolean>(true);

  const [wipePct, setWipePct] = useState(50);
  const [hostMode, setHostMode] = useState<HostMode | 'canvas'>(client.isTauri && /Mac/.test(navigator.platform) ? 'underlay' : 'canvas');
  const [frameData, setFrameData] = useState<RenderedFramePayload | null>(null);
  const [waveforms, setWaveforms] = useState<Record<string, WaveformTile>>({});
  const [audioAnalysis, setAudioAnalysis] = useState<AudioAnalysis | null>(null);

  const [proposals, setProposals] = useState<Proposal[]>([]);
  const [selectedProposalId, setSelectedProposalId] = useState<string | null>(null);
  const [activeProposalTx, setActiveProposalTx] = useState<Transaction | null>(null);
  const [review, setReview] = useState<ReviewResult | null>(null);
  const [compareProposalId, setCompareProposalId] = useState<string | null>(null);
  const [history, setHistory] = useState<Receipt[]>([]);
  const [branchCompare, setBranchCompare] = useState<BranchCompare | null>(null);

  // Dialog states
  const [exportOpen, setExportOpen] = useState(false);
  const [progress, setProgress] = useState(0);
  const [exporting, setExporting] = useState(false);
  const [importOpen, setImportOpen] = useState(false);
  const [rejectTarget, setRejectTarget] = useState<string | null>(null);
  const [pairOpen, setPairOpen] = useState(false);
  const [newBranchOpen, setNewBranchOpen] = useState(false);

  const [saveWarning, setSaveWarning] = useState<string | null>(null);
  const [toast, setToast] = useState<{ kind: 'info' | 'ok' | 'err'; text: string } | null>(null);
  const renderTicketRef = useRef(0);

  const notify = useCallback((kind: 'info' | 'ok' | 'err', text: string) => {
    setToast({ kind, text });
  }, []);

  useEffect(() => { setSelection([]); setSelectedClipId(null); }, [project?.projectId, activeBranch]);
  const sequence = project ? project.sequences[project.mainSequenceId] : null;
  const totalFrames = sequence ? sequenceTotalFrames(sequence) : 360;

  const waveformCache = useRef(new Map<string, WaveformTile>());
  const audioKey = useRef<string | null>(null);
  const refreshVersion = useRef(0);
  const requestedBranch = useRef('main');
  const reviewGeneration = useRef(0);
  const [merging, setMerging] = useState(false);
  const clearReview = useCallback(() => {
    ++reviewGeneration.current;
    setReview(null);
    setSelectedProposalId(null);
    setCompareProposalId(null);
    setActiveProposalTx(null);
    setRejectTarget(null);
  }, []);
  const refreshState = useCallback(
    async (branch: string, switching = false) => {
      // Late imports and session notifications can refer to the previous cut.
      if (branch !== requestedBranch.current) return;
      const version = ++refreshVersion.current;
      const [snap, insp, hist, props] = await Promise.all([
        client.snapshot(branch),
        client.inspect(branch),
        client.historyList(branch, 40),
        client.proposalList('main'),
      ]);
      if (version !== refreshVersion.current) return;
      if (switching) {
        const next = snap.sequences[snap.mainSequenceId];
        const last = next ? Math.max(0, sequenceTotalFrames(next) - 1) : 0;
        setFrame(f => Math.min(f, last));
        setFrameData(null);
        setWaveforms({});
        setAudioAnalysis(null);
        audioKey.current = null;
      }
      setActiveBranch(branch);
      setProject(snap);
      setInspectInfo(insp);
      if (insp.warning) setSaveWarning(insp.warning);
      setHistory(hist);
      setProposals(props);

      // Load waveforms for audio assets
      const wfUpdates: Record<string, WaveformTile> = {};
      for (const [aid, asset] of Object.entries(snap.assets)) {
        for (const [sid, st] of Object.entries(asset.streams)) {
          if (st.kind === 'audio') {
            try {
              const key = JSON.stringify([snap.projectId, aid, sid, asset.sha256, asset.uri, st]);
              const tile = waveformCache.current.get(key) ?? await client.waveformTiles(aid, sid, 96, branch);
              if (version !== refreshVersion.current) return;
              if (waveformCache.current.size >= 256) waveformCache.current.clear();
              waveformCache.current.set(key, tile);
              wfUpdates[`${aid}:${sid}`] = tile;
            } catch {
              // ignore waveform load errors if file absent
            }
          }
        }
      }
      if (version !== refreshVersion.current) return;
      setWaveforms(wfUpdates);

      const seq = snap.sequences[snap.mainSequenceId];
      if (!seq) return;
      const end = sequenceTotalFrames(seq);
      const mixes = Object.entries(snap.sequences).map(([id, s]) => {
        const audio = s.trackOrder.filter(t => s.tracks[t]?.kind === 'audio');
        return [id, s.fps, audio.map(t => [t, s.tracks[t]]),
          Object.entries(s.clips).filter(([, c]) => audio.includes(c.trackId)),
          s.transitions, 'extensions' in s ? s.extensions : null];
      });
      const key = JSON.stringify([branch, snap.projectId, snap.mainSequenceId, mixes, snap.assets, end]);
      if (key === audioKey.current) return;
      audioKey.current = key;
      if (!end) { setAudioAnalysis(null); return; }
      void client.audioSummary(snap.mainSequenceId, 0, end, branch).then(sum => {
        if (key === audioKey.current) setAudioAnalysis(sum);
      }).catch(() => {
        if (key === audioKey.current) { audioKey.current = null; setAudioAnalysis(null); }
      });
    },
    [client, notify]
  );

  async function switchBranch(branch: string) {
    const previous = activeBranch;
    requestedBranch.current = branch;
    clearReview();
    const generation = reviewGeneration.current;
    setBranchCompare(null);
    setPlaying(false);
    setRate(1);
    setInFrame(null);
    setOutFrame(null);
    try {
      await refreshState(branch, true);
      return requestedBranch.current === branch && generation === reviewGeneration.current;
    } catch (e) {
      if (generation === reviewGeneration.current) {
        requestedBranch.current = previous;
        notify('err', String(e));
      }
      return false;
    }
  }

  async function activateProject(opened: OpenProjectResponse) {
    requestedBranch.current = 'main';
    clearReview();
    waveformCache.current.clear();
    setAudioAnalysis(null);
    setSaveWarning(null);
    setProjectDir(opened.projectDir);
    setProject(opened.project);
    setActiveBranch('main');
    setSelection([]);
    setSelectedClipId(null);
    setBranchCompare(null);
    setExportOpen(false);
    setHistory([]);
    setProposals([]);
    setWaveforms({});
    setInspectInfo(opened.inspect);
    setFrameData(null);
    setFrame(0);
    setInFrame(null);
    setOutFrame(null);
    audioKey.current = null;
    await refreshState('main');
  }

  async function resetDemo() {
    try {
      const confirmed = client.isTauri
        ? await confirmDialog('Close this project and start a fresh demo? Studio will keep the previous demo in the same folder as the new one.',
            { title: 'Reset Demo', okLabel: 'Reset Demo', cancelLabel: 'Cancel' })
        : window.confirm('Start a fresh demo? This will discard your edits in this browser.');
      if (!confirmed) return;
      setPlaying(false);
      await activateProject(await client.openDemo(true));
      notify('info', 'Opened a fresh demo');
    } catch (error) { notify('err', String(error)); }
  }

  async function switchProject(create: boolean) {
    try {
      const dir = create
        ? await chooseProjectPath('New Project', 'Untitled.ovp')
        : await open({ directory: true, multiple: false, title: 'Open Project' });
      if (!dir) return;
      setPlaying(false);
      const opened = create
        ? await invoke<OpenProjectResponse>('project_create', {
            dir, name: dir.split(/[\\/]/).pop()?.slice(0, -4) || 'Untitled',
            fpsNum: 24000, fpsDen: 1001, width: 1920, height: 1080,
          })
        : await client.openProject(dir);
      await activateProject(opened);
    } catch (error) { notify('err', String(error)); }
  }

  // Initial boot: load inspector registry and demo workspace
  useEffect(() => {
    let alive = true;
    (async () => {
      try {
        const [reg, opened] = await Promise.all([client.inspectorRegistry(), client.openDemo(false)]);
        if (!alive) return;
        setRegistry(reg);
        setProjectDir(opened.projectDir);
        setProject(opened.project);
        setInspectInfo(opened.inspect);
        await refreshState('main');
        notify('ok', `Loaded "${opened.project.name}" (rev r${opened.project.revision})`);
      } catch (e) {
        if (alive) notify('err', `Boot error: ${String(e)}`);
      }
    })();
    return () => {
      alive = false;
    };
  }, [client, refreshState, notify]);

  // Listen to backend session events
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    client.onEvents((event, payload) => {
      if (disposed) return;
      if (event === 'media-progress') {
        if (typeof payload === 'number') setImportProgress(prev => prev === null ? null : payload);
        return;
      }
      if (event === 'job-progress') { setProgress((payload as {percent: number}).percent); return; }
      if (event === 'session-warning') { setSaveWarning(String(payload)); return; }
      if (event === 'job-completed') {
        setProgress((payload as { success: boolean }).success ? 100 : 0);
        return;
      }
      void refreshState(activeBranch);
    }).then((u) => {
      if (disposed) u(); else unlisten = u;
    }).catch(error => { if (!disposed) notify("err", String(error)); });
    return () => {
      disposed = true;
      if (unlisten) unlisten();
    };
  }, [client, activeBranch, refreshState]);

  const syncNativeRect = useCallback((rect: ViewerRect) => {
    if (hostMode === 'canvas') return;
    void client.previewConfigure(hostMode, rect).catch(e => {
      setHostMode('canvas');
      notify('err', 'Native viewer unavailable. ' + String(e));
    });
  }, [client, hostMode, notify]);

  // Keep at most one native render in flight and one replaceable seek.
  const pendingRender = useRef<(() => Promise<void>) | null>(null);
  const rendering = useRef(false);
  const playbackEpoch = useRef(0);
  // Embedded comparison uses CSS clipping, so moving the wipe never decodes
  // the same pair again. A detached monitor needs the baked-in split.
  const renderWipe = compareProposalId && hostMode !== 'canvas' ? wipePct / 100 : 0.5;
  useLayoutEffect(() => () => {
    ++playbackEpoch.current;
    pendingRender.current = null;
  }, [project, activeBranch, compareProposalId, hostMode, playing, rate, renderWipe]);
  useEffect(() => {
    if (!project) return;
    const ticket = ++renderTicketRef.current;
    const epoch = playbackEpoch.current;
    // Display completed frames from this playback run even if the audio clock
    // has advanced. After a seek or stop only the newest request may publish.
    const current = () => epoch === playbackEpoch.current && (playing || ticket === renderTicketRef.current);
    pendingRender.current = async () => {
      try {
        const rendered = await client.previewRenderFrame({
          sequenceId: project.mainSequenceId, frame, branch: activeBranch, compareProposalId,
          wipeFraction: renderWipe,
          presentNative: client.isTauri && hostMode !== 'canvas',
        });
        if (current()) {
          setFrameData(rendered);
          if (rendered.warnings?.length) notify('err', rendered.warnings[0]);
        }
      } catch (e) {
        if (current()) {
          setFrameData(null);
          setPlaying(false);
          notify('err', 'Monitor unavailable. ' + String(e));
        }
      }
    };
    if (rendering.current) return;
    rendering.current = true;
    void (async () => {
      try {
        while (pendingRender.current) {
          const next = pendingRender.current;
          pendingRender.current = null;
          await next();
        }
      } finally { rendering.current = false; }
    })();
  }, [client, project, frame, activeBranch, compareProposalId, hostMode, playing, rate, notify, renderWipe]);

  // Every transition out of 1x playback stops the same native audio clock.
  const playhead = useRef(frame);
  playhead.current = frame;
  const transport = useRef(Promise.resolve());
  useEffect(() => {
    if (!playing || !sequence || !project) return;
    const sid = project.mainSequenceId;
    const start = playhead.current >= totalFrames && rate > 0 ? 0 : playhead.current;
    const fps = sequence.fps.n / sequence.fps.d;
    const audio = rate === 1 && client.transportPoll;
    let cancelled = false;
    let animation = 0;
    const fail = (e: unknown) => {
      if (!cancelled) { setPlaying(false); notify('err', 'Playback stopped. ' + String(e)); }
    };
    transport.current = transport.current.then(async () => {
      if (cancelled) return;
      if (audio) await client.transportSet(true, start, sid, activeBranch);
      const origin = performance.now();
      const tick = async () => {
        if (cancelled) return;
        const clock = audio ? await client.transportPoll!() : null;
        if (cancelled) return;
        if (clock && !clock.playing) throw new Error('Audio device stopped.');
        const next = clock ? Math.floor(clock.positionSamples * fps / 48000)
          : start + Math.trunc((performance.now() - origin) * rate * fps / 1000);
        if (next < 0 || next >= totalFrames) {
          setFrame(next < 0 ? 0 : Math.max(0, totalFrames - 1));
          setPlaying(false);
          return;
        }
        setFrame(next);
        animation = requestAnimationFrame(() => void tick().catch(fail));
      };
      await tick();
    }).catch(fail);
    return () => {
      cancelled = true;
      cancelAnimationFrame(animation);
      if (audio) transport.current = transport.current.then(async () => {
        await client.transportSet(false, playhead.current, sid, activeBranch);
      }).catch((e) => notify('err', String(e)));
    };
  }, [playing, rate, sequence, project, totalFrames, client, activeBranch, notify]);

  // Underlay body transparency toggle
  useEffect(() => {
    const active = client.isTauri && hostMode === 'underlay';
    document.body.classList.toggle('underlay-active', active);
    return () => document.body.classList.remove('underlay-active');
  }, [client.isTauri, hostMode, compareProposalId]);

  const submitCommit = useCallback(
    async (description: string, operations: Record<string, unknown>[]) => {
      if (!project) return;
      try {
        const tx: Transaction = {
          apiVersion: project.schemaVersion,
          projectId: project.projectId,
          branchId: activeBranch,
          baseRevision: project.revision,
          transactionId: `ui_${Date.now()}_${Math.random().toString(16).slice(2, 6)}`,
          description,
          operations,
        };
        const op = operations[0];
        const seq = project.sequences[project.mainSequenceId];
        const id = String(op?.clipId);
        const clip = seq?.clips[id];
        let verified = tx;
        if (operations.length === 1 && selection.includes(id) && selection.length > 1 && clip &&
          ['clip.move','clip.trim','clip.remove','effect.param'].includes(String(op.op))) {
          verified = { ...tx, operations: groupEdit(seq,selection,op) };
        } else if (operations.length === 1 && clip?.linkGroup && ['clip.trim', 'clip.split', 'clip.remove', 'clip.move'].includes(String(op.op))) {
          const members = Object.entries(seq.clips).filter(([, c]) => c.linkGroup === clip.linkGroup);
          const pictures = members.filter(([, c]) => seq.tracks[c.trackId]?.kind === 'video');
          const primary = pictures.find(([key]) => key === id) ?? pictures.find(([, c]) => {
            const cut = Number(op.atFrame);
            return c.start < cut && cut < c.start + c.length;
          }) ?? pictures[0];
          if (!primary) throw new Error('This group has no linked picture clip.');
          const base = { sequenceId: project.mainSequenceId, clipId: primary[0] };
          const intent = op.op === 'clip.move'
            ? { ...base, kind: 'move.linked', toStartFrame: primary[1].start + Number(op.deltaFrames) }
            : op.op === 'clip.trim'
            ? { ...base, kind: 'trim.linked', edge: op.edge, mode: op.mode, deltaFrames: op.deltaFrames ?? op.delta }
            : op.op === 'clip.split'
              ? { ...base, kind: 'split.linked', atFrame: op.atFrame ?? op.at,
                  rightIds: Object.fromEntries(members.map(([key], i) => [key, 'right_' + tx.transactionId + '_' + i])) }
              : { ...base, kind: 'remove.linked', mode: op.mode };
          verified = (await client.compileEdit(activeBranch, project.revision, tx.transactionId, intent)).transaction;
          if (!verified.operations.length) throw new Error('Linked edit unavailable in this preview.');
        }
        const rc = await client.commit(verified);
        await refreshState(activeBranch);
        notify('ok', `${description} → rev r${rc.revision}`);
        return true;
      } catch (e) {
        notify('err', String(e));
      }
    },
    [client, project, activeBranch, refreshState, notify, selection]
  );

  // Actions
  const handleTogglePlay = useCallback(() => {
    if (!playing) setRate(1);
    setPlaying(!playing);
  }, [playing]);

  const handleJog = useCallback((dir: number) => {
    setPlaying(true);
    setRate((prev) => {
      if (Math.sign(prev) !== Math.sign(dir)) return dir;
      const mag = Math.min(4, Math.abs(prev) * 2);
      return dir < 0 ? -mag : mag;
    });
  }, []);

  const handleUndo = useCallback(async (redo = false) => {
    if (!project || history.length === 0) return;
    if (activeBranch !== "main") return;
    try {
      const rc = await client.historyStep(redo, project.revision, activeBranch);
      await refreshState(activeBranch);
      notify('ok', `Updates saved at r${rc.revision}`);
    } catch (e) {
      notify('err', String(e));
    }
  }, [client, project, history, activeBranch, refreshState, notify]);

  const handleTrimClip = useCallback(
    async (clipId: string, edge: 'head' | 'tail', deltaFrames: number) => {
      if (!project || !sequence) return;
      const clip = sequence.clips[clipId];
      if (!clip) return;
      const isAudio = sequence.tracks[clip.trackId]?.kind === 'audio';
      const bounds = clipFrameBounds(clip, sequence);
      const at = edge === 'head' ? bounds.startFrame : bounds.endFrame;
      const delta = isAudio ? frameSample(at+deltaFrames, sequence.fps)-frameSample(at,sequence.fps) : deltaFrames;
      await submitCommit(`Trim ${clipId} ${edge} ${deltaFrames > 0 ? '+' : ''}${deltaFrames}f`, [
        {
          op: 'clip.trim',
          sequenceId: project.mainSequenceId,
          clipId,
          edge,
          delta,
          ...(clip.linkGroup || (selection.includes(clipId) && selection.length > 1) ? { deltaFrames } : {}),
          mode: editMode,
        },
      ]);
    },
    [project, sequence, editMode, submitCommit, selection]
  );

  const handleSplitAtPlayhead = useCallback(async () => {
    if (!project || !sequence || !selectedClipId) return;
    const clip = sequence.clips[selectedClipId];
    if (!clip) return;
    const isAudio = sequence.tracks[clip.trackId]?.kind === 'audio';
    const at = isAudio ? frameSample(frame, sequence.fps) : frame;
    // Repeated razor cuts must not grow a clip ID past the format limit.
    const base = 'right_' + (project.revision + 1);
    let rightId = base;
    for (let i = 1; sequence.clips[rightId]; i++) rightId = base + '_' + i;
    await submitCommit(`Split ${selectedClipId} at f${frame}`, [
      {
        op: 'clip.split',
        sequenceId: project.mainSequenceId,
        clipId: selectedClipId,
        at,
        ...(clip.linkGroup ? { atFrame: frame } : {}),
        rightId,
      },
    ]);
  }, [project, sequence, selectedClipId, frame, submitCommit]);

  const handleDeleteClip = useCallback(
    async (clipId: string) => {
      if (!project) return;
      const removed = await submitCommit(`Remove clip ${clipId}`, [
        {
          op: 'clip.remove',
          sequenceId: project.mainSequenceId,
          clipId,
          mode: editMode === 'ripple' ? 'ripple' : 'lift',
        },
      ]);
      if (removed) { setSelectedClipId(null); setSelection([]); }
    },
    [project, editMode, submitCommit]
  );

  const handleAddEffect = useCallback(
    async (clipId: string, effectType: string) => {
      if (!project) return;
      const spec = registry[effectType];
      if (!spec) return;
      const params: Record<string, number> = {};
      for (const [k, c] of Object.entries(spec.controls)) params[k] = c.default;
      const effectId = `fx_${effectType.replace(/\./g, '_')}_${Date.now().toString(36).slice(-4)}`;
      const clip = sequence?.clips[clipId];
      const appendIdx = clip ? clip.effectOrder.length : 0;
      await submitCommit(`Add ${effectType} to ${clipId}`, [
        {
          op: 'effect.put',
          sequenceId: project.mainSequenceId,
          clipId,
          effectId,
          effect: { type: effectType, version: spec.version, enabled: true, params },
          index: appendIdx,
        },
      ]);
    },
    [project, registry, submitCommit]
  );

  const handleUpdateParam = useCallback(
    async (clipId: string, effectId: string, param: string, value: number) => {
      if (!project) return;
      await submitCommit(`Set ${param}=${value} on ${clipId}`, [
        {
          op: 'effect.param',
          sequenceId: project.mainSequenceId,
          clipId,
          effectId,
          param,
          value,
        },
      ]);
    },
    [project, submitCommit]
  );

  const handleRemoveEffect = useCallback(
    async (clipId: string, effectId: string) => {
      if (!project) return;
      await submitCommit(`Remove effect ${effectId}`, [
        { op: 'effect.remove', sequenceId: project.mainSequenceId, clipId, effectId },
      ]);
    },
    [project, submitCommit]
  );

  const handlePlaceAsset = useCallback(
    async (assetId: string) => {
      if (!project || !sequence) return;
      const asset = project.assets[assetId];
      if (!asset) return;
      if (client.appendAsset) {
        try {
          await client.appendAsset(activeBranch, project.revision, assetId);
          await refreshState(activeBranch);
        } catch (e) { notify('err', String(e)); }
        return;
      }
      // In-browser demo only. Both native editors use the shared rational compiler.
      const video = Object.entries(asset.streams).find(([, stream]) => stream.kind !== 'audio');
      const offset = (stream: Stream) => stream.kind === 'still' ? undefined : stream.startOffset;
      const audio = Object.entries(asset.streams).find(([, stream]) => stream.kind === 'audio');
      const lane = (kind: string) => sequence.trackOrder.find(id => sequence.tracks[id]?.kind === kind);
      const end = (id?: string) => Object.values(sequence.clips).reduce(
        (last, clip) => clip.trackId === id ? Math.max(last, clip.start + clip.length) : last, 0);
      const v = lane('video'), a = lane('audio');
      const fps = sequence.fps.n / sequence.fps.d;
      const seconds = (t?: { n: number; d: number }) => t ? t.n / t.d : 0;
      const suffix = Date.now().toString(36);
      let frame = end(v), sample = end(a);
      if (video && audio) {
        const delay = Math.round((seconds(offset(audio[1])) - seconds(offset(video[1]))) * 48000);
        if (frameSample(frame, sequence.fps) + delay < sample) {
          frame = Math.ceil((sample - delay) * fps / 48000);
          if (frame > 0 && frameSample(frame - 1, sequence.fps) + delay >= sample) frame--;
        }
        sample = frameSample(frame, sequence.fps) + delay;
      }
      const ops: Record<string, unknown>[] = [];
      for (const [entry, trackId, start, rate, prefix] of [[video, v, frame, fps, 'v'], [audio, a, sample, 48000, 'a']] as const) {
        if (!entry) continue;
        if (!trackId) { notify('err', 'Add a matching track before placing this asset'); return; }
        ops.push({
          op: 'clip.insert', sequenceId: project.mainSequenceId, clipId: prefix + '_' + suffix, mode: 'place',
          clip: {
            name: asset.name, trackId, source: { kind: 'asset', assetId, streamId: entry[0] },
            start, length: entry[1].kind === 'still' ? Math.ceil(5 * fps) : Math.floor(seconds(entry[1].duration) * rate),
            sourceIn: offset(entry[1]) ?? { n: 0, d: 1 },
            speed: { n: 1, d: 1 }, enabled: true, effects: {}, effectOrder: [],
            ...(video && audio ? { linkGroup: 'lg_' + suffix } : {}),
          },
        });
      }
      if (ops.length > 0) {
        await submitCommit(`Place ${asset.name} on timeline`, ops);
      }
    },
    [project, sequence, submitCommit, client, activeBranch, refreshState, notify]
  );

  // Agent Review & Rebase actions
  const handleSimulateProposal = useCallback(
    async (kind: 'trim-linked' | 'grade-ev' | 'dissolve') => {
      if (!project || !sequence || activeBranch !== 'main' || requestedBranch.current !== 'main') return;
      const ticket = ++reviewGeneration.current;
      const idx = proposals.length + 1;
      const pid = `p_${kind.replace('-', '_')}_${idx}`;
      const runId = `run_${idx}`;
      try {
        let tx: Transaction;
        if (kind === 'trim-linked') {
          const compiled = await client.compileEdit('main', project.revision, `tx_${pid}`, {
            kind: 'trim.linked',
            sequenceId: project.mainSequenceId,
            clipId: 'c1',
            edge: 'tail',
            deltaFrames: -12,
            mode: 'ripple',
          });
          tx = compiled.transaction;
        } else if (kind === 'grade-ev') {
          tx = {
            apiVersion: project.schemaVersion,
            projectId: project.projectId,
            branchId: 'main',
            baseRevision: project.revision,
            transactionId: `tx_${pid}`,
            description: 'Brighten Mid beat by +0.8 EV in linear light',
            operations: [
              {
                op: 'effect.put',
                sequenceId: project.mainSequenceId,
                clipId: 'c2',
                effectId: `grade_${idx}`,
                effect: {
                  type: 'color.exposure',
                  version: '1.0.0',
                  enabled: true,
                  params: { stops: 0.8 },
                },
                index: sequence.clips['c2']?.effectOrder.length ?? 0,
              },
            ],
          };
        } else {
          tx = {
            apiVersion: project.schemaVersion,
            projectId: project.projectId,
            branchId: 'main',
            baseRevision: project.revision,
            transactionId: `tx_${pid}`,
            description: 'Add 8-frame linear dissolve between c1 and c2',
            operations: [
              {
                op: 'transition.put',
                sequenceId: project.mainSequenceId,
                transitionId: `tr_${idx}`,
                transition: { kind: 'dissolve', left: 'c1', right: 'c2', before: 4, after: 4 },
              },
            ],
          };
        }
        await client.proposalStageSimulated('assistant', pid, runId, tx);
        const [rv, pTx] = await Promise.all([client.proposalReview(pid), client.proposalTransaction(pid, 'main')]);
        if (ticket !== reviewGeneration.current || rv.proposalId !== pid) return;
        setCompareProposalId(null);
        setSelectedProposalId(pid);
        setReview(rv);
        setActiveProposalTx(pTx);
        setRightTab('review');
        if (kind === 'grade-ev') {
          setFrame(160);
          setCompareProposalId(pid);
        }
        await refreshState(activeBranch);
        notify('info', `Agent staged ${pid} (${runId}) — awaiting human review`);
      } catch (e) {
        notify('err', String(e));
      }
    },
    [client, project, sequence, proposals.length, activeBranch, refreshState, notify]
  );

  const handleSelectProposal = useCallback(
    async (pid: string) => {
      if (requestedBranch.current !== 'main') return;
      const ticket = ++reviewGeneration.current;
      try {
        const [rv, tx] = await Promise.all([client.proposalReview(pid), client.proposalTransaction(pid, 'main')]);
        if (ticket !== reviewGeneration.current || rv.proposalId !== pid) return;
        setCompareProposalId(null);
        setSelectedProposalId(pid);
        setReview(rv);
        setActiveProposalTx(tx);
      } catch (e) {
        if (ticket === reviewGeneration.current) notify('err', String(e));
      }
    },
    [client, notify]
  );

  async function stageMerge(branch: string) {
    if (merging || branch === 'main') return;
    setMerging(true);
    const generation = reviewGeneration.current;
    const pid = 'merge_' + crypto.getRandomValues(new Uint32Array(3)).join('_');
    try {
      await client.branchStageMerge(branch, pid);
      if (generation !== reviewGeneration.current || !await switchBranch('main')) return;
      setRightTab('review');
      await handleSelectProposal(pid);
    } catch (e) {
      notify('err', String(e));
    } finally {
      setMerging(false);
    }
  }

  const handleApproveProposal = useCallback(
    async (pid: string, rv: ReviewResult) => {
      if (activeBranch !== 'main' || requestedBranch.current !== 'main' || rv !== review || rv.proposalId !== pid) return;
      const ticket = reviewGeneration.current;
      try {
        const res = await client.proposalDecide(pid, rv.expectedRevision, rv.reviewDigest, 'accept', 'Approved in OVP Studio');
        if (ticket === reviewGeneration.current) clearReview();
        await refreshState(activeBranch);
        notify('ok', `Approved ${pid} → committed rev r${res.receipt?.revision}`);
      } catch (e) {
        notify('err', `Decision blocked: ${String(e)}`);
      }
    },
    [client, activeBranch, review, clearReview, refreshState, notify]
  );

  const handleRejectConfirm = useCallback(
    async (reason: string) => {
      if (activeBranch !== 'main' || requestedBranch.current !== 'main' || !rejectTarget || review?.proposalId !== rejectTarget) return;
      const ticket = reviewGeneration.current;
      try {
        await client.proposalDecide(rejectTarget, review.expectedRevision, review.reviewDigest, 'reject', reason);
        if (ticket === reviewGeneration.current) clearReview();
        await refreshState(activeBranch);
        notify('info', `Rejected ${rejectTarget}`);
      } catch (e) {
        notify('err', String(e));
      }
    },
    [client, rejectTarget, review, activeBranch, clearReview, refreshState, notify]
  );

  const handleRevertRun = useCallback(
    async (runId: string) => {
      if (!project || activeBranch !== "main") return;
      try {
        const rc = await client.runRevert(runId, project.revision, true, activeBranch);
        await refreshState(activeBranch);
        notify('ok', `Selectively reverted ${runId} → new rev r${rc.revision} (later human edits preserved)`);
      } catch (e) {
        notify('err', `Selective revert failed: ${String(e)}`);
      }
    },
    [client, project, activeBranch, refreshState, notify]
  );

  // Global NLE keyboard shortcuts (Space, J, K, L, arrows, I, O, S, B, Cmd+Z)
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (document.querySelector('dialog[open]')) return;
      const tag = (e.target as HTMLElement | null)?.tagName;
      if (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT') return;
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 's' && client.saveProject) {
        e.preventDefault();
        void client.saveProject().then(() => notify('ok', 'Project file saved')).catch(e => notify('err', String(e)));
        return;
      }
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'z') {
        e.preventDefault();
        void handleUndo(e.shiftKey);
        return;
      }
      switch (e.key) {
        case ' ':
          e.preventDefault();
          handleTogglePlay();
          break;
        case 'k':
        case 'K':
          setPlaying(false);
          break;
        case 'j':
        case 'J':
          handleJog(-1);
          break;
        case 'l':
        case 'L':
          handleJog(1);
          break;
        case 'ArrowLeft':
          e.preventDefault();
          setPlaying(false);
          setFrame((f) => Math.max(0, f - (e.shiftKey ? 10 : 1)));
          break;
        case 'ArrowRight':
          e.preventDefault();
          setPlaying(false);
          setFrame((f) => Math.min(totalFrames, f + (e.shiftKey ? 10 : 1)));
          break;
        case 'i':
        case 'I':
          setInFrame(frame);
          break;
        case 'o':
        case 'O':
          setOutFrame(frame);
          break;
        case 's':
        case 'S':
          setSnapEnabled((v) => !v);
          break;
        case 'b':
        case 'B':
          void handleSplitAtPlayhead();
          break;
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [frame, totalFrames, handleTogglePlay, handleJog, handleUndo, handleSplitAtPlayhead]);

  const pendingCount = proposals.filter((p) => p.status === 'pending').length;
  const selectedClip = sequence && selectedClipId ? sequence.clips[selectedClipId] ?? null : null;
  const isUnderlay = client.isTauri && hostMode === 'underlay';

  return (
    <div className={`studio-shell ${isUnderlay ? 'underlay-active' : ''}`}>
      {/* Header Top Bar */}
      <header className="topbar">
        <div className="brand-lockup">
          <div className="brand-mark" aria-hidden="true">
            <svg width="14" height="14" viewBox="0 0 14 14" fill="none">
              <rect x="1" y="2" width="2.2" height="10" rx="1" fill="#76e0c3" />
              <polygon points="5,2.5 10.5,7 5,11.5" fill="#eef1f6" />
              <rect x="11.2" y="2" width="1.8" height="10" rx="0.9" fill="#f6b46c" />
            </svg>
          </div>
          <h1 className="project-heading">{project?.name ?? 'OVP Studio'}</h1>
          <span className="pill pill-committed mono">rev r{project?.revision ?? 0}</span>
          <label htmlFor="branch-switcher" className="sr-only">
            Active editorial branch
          </label>
          <select
            id="branch-switcher"
            className="select-input mono"
            value={activeBranch}
            onChange={(e) => void switchBranch(e.target.value)}
          >
            {(inspectInfo?.branches ?? ['main']).map((b) => (
              <option key={b} value={b}>
                branch: {b}
              </option>
            ))}
          </select>
          {client.isTauri && inspectInfo?.storageRequired && <button className="btn btn-sm" onClick={async () => {
            try {
              const choice = await message("History has reached 2 GiB. Both storage choices preserve all undo paths.", {
                title: "History storage", buttons: {yes: "Archive a copy", no: "Keep here", cancel: "Inspect only"},
              });
              if (!["Yes","No","Archive a copy","Keep here"].includes(choice)) return;
              const path = await invoke<string | null>("history_storage", { archive:choice === "Yes" || choice === "Archive a copy" });
              await refreshState(activeBranch);
              notify('ok', path ? 'History archive saved at ' + path : 'History retained locally');
            } catch (e) { notify('err', String(e)); }
          }}>Choose storage</button>}
          {client.isTauri && !!inspectInfo?.offlineAssets?.length && <button className="btn btn-sm" onClick={async () => {
            try {
              const folder = await open({directory: true, multiple: false, title: "Find matching media"});
              if (typeof folder !== 'string' || !project) return;
              await invoke("recover_folder", { folder, branch: activeBranch, revision: project.revision });
              await refreshState(activeBranch);
              notify('ok', 'Matching media relinked');
            } catch (e) { notify('err', String(e)); }
          }}>Locate offline media ({inspectInfo.offlineAssets.length})</button>}
        </div>

        <div className="toolbar-group">
          <button
            type="button"
            className="btn btn-sm"
            disabled={history.length === 0 || activeBranch !== 'main'}
            onClick={() => void handleUndo()}
            aria-label="Undo" title="Undo (Ctrl+Z or Command+Z)"
          >
            ↶ Undo
          </button>
          <button type="button" className="btn btn-sm" disabled={!history.length || activeBranch !== 'main'}
            onClick={() => void handleUndo(true)} aria-label="Redo" title="Redo (Ctrl+Shift+Z or Command+Shift+Z)">↷ Redo</button>
          <button
            type="button"
            className={`btn btn-sm ${pendingCount > 0 ? 'btn-pending' : ''}`}
            onClick={() => setRightTab('review')}
          >
            Agent Review {pendingCount > 0 ? `(${pendingCount} pending)` : ''}
          </button>
          {client.isTauri && <>
            <button type="button" className="btn btn-sm" disabled={exporting || importProgress !== null} title="New Project"
              onClick={() => void switchProject(true)}>New…</button>
            <button type="button" className="btn btn-sm" disabled={exporting || importProgress !== null} title="Open Project"
              onClick={() => void switchProject(false)}>Open…</button>
            <button type="button" className="btn btn-sm" disabled={!project || activeBranch !== 'main' || exporting}
              title="Collect Project and Media for sharing or backup" onClick={async () => {
                try {
                  const out = await chooseProjectPath('Collect Project and Media', 'Project Copy.ovp');
                  if (!out) return;
                  const history = await confirmDialog('Include the entire edit history and all branches, including private drafts?', {okLabel:'Include history',cancelLabel:'Current cut only'});
                  await invoke('project_collect', {out, history});
                  notify('ok', 'Collected project and media in ' + out);
                } catch (error) {notify('err', String(error));}
              }}>Collect Media…</button>
          </>}
          <button type="button" className="btn btn-sm" disabled={!project || exporting || importProgress !== null}
            title={'Import media into ' + activeBranch} onClick={() => setImportOpen(true)}>
            Import Media
          </button>
          {client.isTauri && <button className="btn btn-sm" onClick={() => setPairOpen(true)}>
            Connect Agent
          </button>}
          <button type="button" className="btn btn-sm btn-primary" disabled={!project || exporting} onClick={() => setExportOpen(true)}>
            Export Master…
          </button>
          <button type="button" className="btn btn-sm" aria-label="Editor help" title="Open the editor manual" onClick={() => {
            if (client.isTauri) void invoke('open_editor_help').catch(e => notify('err', String(e)));
            else window.open('https://themarco.github.io/OVP-Studio/manual/', '_blank', 'noopener');
          }}>?</button>
        </div>
      </header>

      {saveWarning && <div role="alert" style={{ color: 'var(--accent-danger)', padding: 8 }}>
        {saveWarning} <button type="button" className="btn btn-sm" onClick={() => setSaveWarning(null)}>Dismiss</button>
      </div>}
      {/* Upper 3-Column Studio Workspace */}
      <main className="workspace-upper">
        {/* Left: Media Library & BS.1770 Loudness */}
        <section className="panel" aria-label="Media Library">
          <div className="panel-header">
            <h2 className="panel-title">Media Bin ({Object.keys(project?.assets ?? {}).length})</h2>
            <button
              type="button"
              className="btn btn-sm"
              disabled={exporting || importProgress !== null}
              onClick={() => void resetDemo()}
            >
              Reset Demo
            </button>
          </div>
          <div className="panel-scroll">
            {project &&
              Object.entries(project.assets).map(([aid, asset]) => {
                const streams = Object.entries(asset.streams);
                return (
                  <article key={aid} className="card">
                    <div className="card-title-row asset-title">
                      <strong>{asset.name}</strong>
                      <span className="pill">{asset.provenance.origin}</span>
                      {asset.extensions?.["ovp.probe"]?.assumedColor && <span className="pill pill-pending">Assumed color</span>}
                    </div>
                    <div className="meta-grid">
                      <span className="meta-label">ID</span>
                      <span className="meta-val">{aid}</span>
                      <span className="meta-label">SHA-256</span>
                      <span className="meta-val">{asset.sha256.slice(0, 14)}…</span>
                      {streams.map(([sid, st]) => (
                        <div key={sid} style={{ display: 'contents' }}>
                          <span className="meta-label">Stream {sid}</span>
                          <span className="meta-val">
                            {st.kind === 'still'
                              ? `${st.width}×${st.height} ${st.color} (Still)`
                              : st.kind === 'video'
                                ? `${st.width}×${st.height} ${st.color} (${st.cadence.toUpperCase()})`
                                : `${st.sampleRate} Hz ${st.layout}`}
                          </span>
                        </div>
                      ))}
                    </div>
                    <button
                      type="button"
                      className="btn btn-sm"
                      aria-label={`Append ${asset.name} (${aid}) to timeline`}
                      onClick={() => void handlePlaceAsset(aid)}
                    >
                      + Append to Timeline
                    </button>
                  </article>
                );
              })}

            {audioAnalysis && (
              <div className="card">
                <div className="card-title-row">
                  <span className="panel-title">Audio Loudness (BS.1770-4)</span>
                  <span className="pill pill-audio">48 kHz</span>
                </div>
                <div className="meta-grid">
                  <span className="meta-label">Integrated</span>
                  <span className="meta-val">
                    {audioAnalysis.integratedLufs !== null
                      ? `${audioAnalysis.integratedLufs.toFixed(1)} LUFS`
                      : 'Silence'}
                  </span>
                  <span className="meta-label">True Peak</span>
                  <span className="meta-val">
                    {audioAnalysis.truePeakDbtp !== null
                      ? `${audioAnalysis.truePeakDbtp.toFixed(1)} dBTP`
                      : '—'}
                  </span>
                  <span className="meta-label">Silence Spans</span>
                  <span className="meta-val">{audioAnalysis.silence.length} detected (&ge;250 ms)</span>
                </div>
              </div>
            )}
          </div>
        </section>

        {/* Center: Program Monitor */}
        {sequence ? (
          <ProgramMonitor
            sequence={sequence}
            frame={frame}
            totalFrames={totalFrames}
            playing={playing}
            rate={rate}
            inFrame={inFrame}
            outFrame={outFrame}
            frameData={frameData}
            compareProposalId={compareProposalId}
            isTauri={client.isTauri}
            wipePct={wipePct}
            setWipePct={setWipePct}
            hostMode={hostMode}
            onChangeHostMode={async (m, rect) => {
              setHostMode(m);
              if (m === 'canvas') {
                await client.previewDetach();
              } else if (rect) {
                await client.previewConfigure(m, rect);
              }
            }}
            onSyncUnderlayRect={syncNativeRect}
            onSeek={(f) => {
              setPlaying(false);
              setFrame(f);
            }}
            onTogglePlay={handleTogglePlay}
            onJog={handleJog}
            onMarkIn={() => setInFrame(frame)}
            onMarkOut={() => setOutFrame(frame)}
            onClearCompare={() => setCompareProposalId(null)}
          />
        ) : (
          <div className="monitor-column" />
        )}

        {/* Right: Inspector + Agent Review & History */}
        <aside className="panel panel-right" aria-label="Inspector and Agent Review">
          <div className="tab-bar" role="tablist">
            <button
              type="button"
              role="tab"
              className="tab-btn"
              aria-selected={rightTab === 'review'}
              onClick={() => setRightTab('review')}
            >
              Agent Review {pendingCount > 0 ? `(${pendingCount})` : ''}
            </button>
            <button
              type="button"
              role="tab"
              className="tab-btn"
              aria-selected={rightTab === 'inspector'}
              onClick={() => setRightTab('inspector')}
            >
              Inspector
            </button>
            {client.isTauri && <button type="button" className="tab-btn" role="tab" aria-selected={rightTab === 'motion'}
              onClick={()=>setRightTab('motion')}>Motion</button>}
          </div>
          <div className="panel-scroll">
            {rightTab === 'motion' && project && sequence ? (
              <MotionPanel project={project} frame={frame} branch={activeBranch} selected={selectedClipId}
                onSelect={id=>{setSelectedClipId(id);setSelection([id])}} onSeek={setFrame}
                commit={submitCommit} snap={beatSnap} setSnap={setBeatSnap}/>
            ) : rightTab === 'inspector' && sequence ? (
              <Inspector
                sequence={sequence}
                onPlayback={client.isTauri && project?.schemaVersion === '5.0.0-draft.1' ? async (id, freeze) => {
                  const c = sequence.clips[id];
                  const offset = freeze ? frame - c.start : c.speed.n === 0 ? 0 : c.length - 1;
                  try {
                    const sourceIn = await invoke('clip_source_time', {branch:activeBranch, revision:project.revision, id, offset});
                    const speed = freeze ? {n:0,d:1} : c.speed.n === 0 ? {n:1,d:1} : {n:-c.speed.n,d:c.speed.d};
                    await submitCommit(freeze ? 'Freeze video at playhead' : 'Change video direction', [{
                      op:'clip.playback', sequenceId:project.mainSequenceId, clipId:id, sourceIn, speed
                    }]);
                  } catch (e) {notify('err',String(e));}
                } : undefined}
                onRoute={client.isTauri && project?.schemaVersion === '5.0.0-draft.1' ? (track, changes) => {
                  const routing = structuredClone(sequence.extensions?.['ovp.routing'] ?? {}) as {
                    tracks?:Record<string,Record<string,unknown>>; buses?:Record<string,Record<string,unknown>>
                  };
                  routing.tracks ??= {};
                  routing.tracks[track] = {...routing.tracks[track], ...changes};
                  if (changes.output && changes.output !== 'master') {
                    routing.buses ??= {};
                    routing.buses[changes.output] ??= {output:'master'};
                  }
                  void submitCommit('Route audio track', [{op:'sequence.routing',sequenceId:project.mainSequenceId,routing}]);
                } : undefined}
                selection={selection}
                clipId={selectedClipId}
                clip={selectedClip}
                registry={registry}
                onAddEffect={handleAddEffect}
                onUpdateParam={handleUpdateParam}
                onRemoveEffect={handleRemoveEffect}
                onRenameClip={(cid, name) =>
                  void submitCommit(`Rename ${cid}`, [
                    { op: 'clip.rename', sequenceId: project!.mainSequenceId, clipId: cid, name },
                  ])
                }
                onToggleEnable={(cid, enabled) =>
                  void submitCommit(`${enabled ? 'Enable' : 'Disable'} ${cid}`, [
                    { op: 'clip.enable', sequenceId: project!.mainSequenceId, clipId: cid, enabled },
                  ])
                }
              />
            ) : (
              <AgentReviewPanel
                onConnect={client.isTauri ? () => setPairOpen(true) : undefined}
                currentRevision={project?.revision ?? 0}
                proposals={proposals}
                selectedProposalId={selectedProposalId}
                review={review}
                compareActive={Boolean(compareProposalId && compareProposalId === selectedProposalId)}
                history={history}
                branches={inspectInfo?.branches ?? ['main']}
                activeBranch={activeBranch}
                branchCompare={branchCompare}
                onSimulateProposal={handleSimulateProposal}
                onSelectProposal={handleSelectProposal}
                onRefreshReview={handleSelectProposal}
                onToggleCompare={(pid) => setCompareProposalId((c) => (c === pid ? null : pid))}
                onApprove={handleApproveProposal}
                onOpenReject={(pid) => setRejectTarget(pid)}
                onRestoreRevision={async (targetRev) => {
                  if (!project || activeBranch !== "main") return;
                  try {
                    const rc = await client.historyRestore(targetRev, project.revision, activeBranch);
                    await refreshState(activeBranch);
                    notify('ok', `Restored r${targetRev} → rev r${rc.revision}`);
                  } catch (e) {
                    notify('err', String(e));
                  }
                }}
                onRevertRun={handleRevertRun}
                onSwitchBranch={switchBranch}
                onStageMerge={client.isTauri ? stageMerge : undefined}
                merging={merging}
                onCompareBranch={async (b) => {
                  const generation = reviewGeneration.current;
                  try {
                    const cmp = await client.branchCompare(b, 'main');
                    if (generation === reviewGeneration.current) setBranchCompare(cmp);
                  } catch (e) { notify('err', String(e)); }
                }}
                onOpenNewBranch={() => setNewBranchOpen(true)}
              />
            )}
          </div>
        </aside>
      </main>

      {/* Bottom Timeline */}
      {sequence ? (
        <Timeline
          offlineAssets={inspectInfo?.offlineAssets}
          sequence={sequence}
          frame={frame}
          totalFrames={totalFrames}
          inFrame={inFrame}
          outFrame={outFrame}
          selection={selection}
          selectedClipId={selectedClipId}
          waveforms={waveforms}
          editMode={editMode}
          snapEnabled={snapEnabled}
          beatSnap={beatSnap}
          showDraftOverlay={showDraftOverlay}
          activeProposalTx={activeProposalTx}
          onSelectClip={(cid, extend) => {
            const next = extend ? selection.includes(cid) ? selection.filter(id => id !== cid) : [...selection,cid] : [cid];
            setSelection(next);
            setSelectedClipId(next.at(-1) ?? null);
          }}
          onSeek={(f) => {
            setPlaying(false);
            setFrame(f);
          }}
          onToggleEditMode={() => setEditMode((m) => (m === 'ripple' ? 'place' : 'ripple'))}
          onToggleSnap={() => setSnapEnabled((v) => !v)}
          onToggleDraftOverlay={() => setShowDraftOverlay((v) => !v)}
          onSplitAtPlayhead={() => void handleSplitAtPlayhead()}
          onMoveClip={(id, deltaFrames) => {
            if (!project) return;
            const clip = sequence.clips[id];
            const clipId = id;
            const start = clipFrameBounds(clip, sequence).startFrame;
            const delta = sequence.tracks[clip.trackId].kind === 'audio' ? frameSample(start + deltaFrames, sequence.fps) - frameSample(start, sequence.fps) : deltaFrames;
            void submitCommit('Move ' + clip.name, [{
              op: 'clip.move', sequenceId: project.mainSequenceId, clipId: id,
              trackId: clip.trackId, start: clip.start + delta, ...(clip.linkGroup || (selection.includes(clipId) && selection.length > 1) ? { deltaFrames } : {}),
            }]);
          }}
          onTrimClip={handleTrimClip}
          onDeleteClip={handleDeleteClip}
          onToggleTrackState={(tid, field) => {
            const tr = sequence.tracks[tid];
            if (!tr || !project) return;
            void submitCommit(`Toggle ${tid} ${field}`, [
              field === 'enabled'
                ? {
                    op: 'track.enable',
                    sequenceId: project.mainSequenceId,
                    trackId: tid,
                    enabled: !tr.enabled,
                  }
                : {
                    op: 'track.lock',
                    sequenceId: project.mainSequenceId,
                    trackId: tid,
                    locked: !tr.locked,
                  },
            ]);
          }}
        />
      ) : (
        <section className="timeline-region" />
      )}

      {/* Footer Status Bar */}
      <footer className="statusbar">
        <div className="toolbar-group mono">
          <span>SQLite WAL</span>
          <span>•</span>
          <span>Linear RGBA16F</span>
          <span>•</span>
          <span title={projectDir}>{projectDir || 'loading…'}</span>
        </div>
        <div aria-live="polite" style={{ color: toast?.kind === 'err' ? 'var(--accent-danger)' : toast?.kind === 'ok' ? 'var(--accent-committed)' : 'var(--text-secondary)' }}>
          {toast?.text ?? 'Ready • Space Play • J/K/L Shuttle • ←/→ Step • I/O Mark • B Split • Cmd+Z Undo'}
        </div>
      </footer>

      {/* Native <dialog> Modals */}
      {exportOpen && project && (
        <ExportDialog
          client={client}
          sequenceId={project.mainSequenceId}
          branch={activeBranch}
          onClose={failedPreflight => {
            setExportOpen(false);
            // Media can disappear after opening a project. Refresh the relink controls.
            if (failedPreflight) void refreshState(activeBranch).catch(e => notify('err', String(e)));
          }}
          progress={progress}
          onRenderingChange={running => { if (running) setProgress(0); setExporting(running); }}
          onSuccess={text => notify('ok', text)}
        />
      )}
      <RejectDialog
        open={Boolean(rejectTarget)}
        proposalId={rejectTarget}
        onClose={() => setRejectTarget(null)}
        onConfirm={handleRejectConfirm}
      />
      <ImportDialog
        open={importOpen}
        progress={importProgress}
        onClose={() => setImportOpen(false)}
        assets={project?.assets ?? {}}
        onImport={async (mediaPath, assetId, copy) => {
          setImportProgress(-1);
          try {
            await client.mediaImport(mediaPath, assetId, copy, activeBranch);
          } finally { setImportProgress(null); }
          setImportOpen(false);
          try {
            await refreshState(activeBranch);
            notify('ok', 'Media imported into ' + activeBranch);
          } catch (error) { notify('err', 'Media imported. Could not refresh the bin. ' + String(error)); }
        }}
      />
      {client.isTauri && project && <AgentDialogs
        key={project.projectId}
        open={pairOpen}
        onClose={() => setPairOpen(false)}
        onChanged={() => refreshState(activeBranch)}
        notify={notify}
      />}
      <NewBranchDialog
        open={newBranchOpen}
        onClose={() => setNewBranchOpen(false)}
        onCreate={async (branchId) => {
          try {
            await client.branchCreate(branchId, activeBranch);
            if (!await switchBranch(branchId)) return;
            setNewBranchOpen(false);
            notify('ok', `Created private branch ${branchId}`);
          } catch (e) {
            notify('err', String(e));
          }
        }}
      />
    </div>
  );
}
