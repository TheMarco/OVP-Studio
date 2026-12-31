import { message } from '@tauri-apps/plugin-dialog';
import { projectInvoke } from './projectIPC';
import { applyPreviewFormat, displayRate, sameRate, type ProjectFormat } from './projectFormat';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { AUDIO_RATE, conformFrame, frameSample } from './timecode';
import type {
  AudioAnalysis,
  BranchCompare,
  Clip,
  DiffEntry,
  Effect,
  ExportReport,
  Grant,
  HostMode,
  InspectResponse,
  InspectorRegistry,
  OpenProjectResponse,
  PreflightResult,
  Project,
  Proposal,
  Receipt,
  RenderedFramePayload,
  ReviewResult,
  Sequence,
  Transaction,
  ViewerRect,
  ViewerTelemetry,
  WaveformTile,
} from './types';

export type DesktopExportPreset =
  | 'lossless-png-mov'
  | 'prores-mezzanine'
  | 'master-sdr' | 'review-720' | 'share-1080'
  | 'master-hdr-pq10'
  | 'master-hdr-hlg10';

export interface OvpClient {
  readonly isTauri: boolean;
  inspectorRegistry(): Promise<InspectorRegistry>;
  openDemo(reset?: boolean): Promise<OpenProjectResponse>;
  openProject(dir: string): Promise<OpenProjectResponse | null>;
  saveProject?(): Promise<string>;
  snapshot(branch?: string, revision?: number): Promise<Project>;
  inspect(branch?: string): Promise<InspectResponse>;
  commit(tx: Transaction): Promise<Receipt>;
  validate(tx: Transaction): Promise<Receipt>;
  compileEdit(branch: string, baseRevision: number, txId: string, intent: Record<string, unknown>): Promise<{ transaction: Transaction }>;
  historyList(branch?: string, limit?: number): Promise<Receipt[]>;
  projectDiff(branch: string, fromRev: number, toRev: number): Promise<DiffEntry[]>;
  historyRestore(targetRevision: number, expectedRevision: number, branch: string): Promise<Receipt>;
  historyStep(redo: boolean, expectedRevision: number, branch: string): Promise<Receipt>;
  appendAsset?(branch: string, revision: number, assetId: string): Promise<Receipt>;
  cancelExport?(): Promise<boolean>;
  transportPoll?(): Promise<{ playing: boolean; positionSamples: number }>;
  branchCreate(branchId: string, fromBranch?: string): Promise<{ branchId: string; baseRevision: number; headRevision: number }>;
  branchCompare(branchId: string, targetBranch?: string): Promise<BranchCompare>;
  proposalStageSimulated(actor: string, proposalId: string, runId: string, tx: Transaction): Promise<Proposal>;
  proposalList(branch?: string): Promise<Proposal[]>;
  proposalTransaction(proposalId: string, branch?: string): Promise<Transaction>;
  proposalReview(proposalId: string): Promise<ReviewResult>;
  proposalDecide(proposalId: string, expectedRevision: number, reviewDigest: string, decision: 'accept' | 'reject', reason: string): Promise<Proposal>;
  runRevert(runId: string, expectedRevision: number, apply: boolean, branch: string): Promise<Receipt>;
  mediaImport(mediaPath: string, assetId: string, copyIntoProject: boolean, branch?: string): Promise<{ assetId: string; receipt: Receipt }>;
  waveformTiles(assetId: string, streamId: string, bins?: number, branch?: string): Promise<WaveformTile>;
  audioSummary(sequenceId: string, startFrame: number, endFrame: number, branch?: string): Promise<AudioAnalysis>;
  previewConfigure(mode: HostMode, rect: ViewerRect): Promise<ViewerTelemetry>;
  previewDetach(): Promise<void>;
  previewRenderFrame(args: {
    sequenceId: string;
    frame: number;
    branch?: string;
    revision?: number;
    compareProposalId?: string | null;
    presentNative?: boolean;
    playing?: boolean;
    wipeFraction?: number;
  }): Promise<RenderedFramePayload>;
  transportSet(playing: boolean, frame: number, sequenceId: string, branch?: string): Promise<{ playing: boolean; positionSamples: number }>;
  exportPreflight(sequenceId: string, branch?: string): Promise<PreflightResult>;
  deliveryOutputOccupied?(path:string):Promise<boolean>;
  renderAudio?(branch:string,revision:number,kind:string,id:string,outPath:string):Promise<{samples:number}>;
  renderExport(sequenceId: string, preset: DesktopExportPreset, outPath: string, branch?: string, revision?: number, range?: [number,number]): Promise<ExportReport>;
  interchangeExport(sequenceId: string, format: 'otio' | 'fcpxml' | 'edl' | 'aaf', outPath: string, branch?: string): Promise<{ outputPath: string; lossReport: { format: string; preservedClips: number; losses: unknown[] } }>;
  branchStageMerge(branchId: string, proposalId: string): Promise<unknown>;
  pairingListGrants(): Promise<Grant[]>;
  pairingCreateGrant(actor: string, ttlMinutes: number): Promise<Grant>;
  pairingRevokeGrant(pairingId: string): Promise<boolean>;
  onEvents(cb: (event: string, payload: unknown) => void): Promise<UnlistenFn>;
}

export function isTauriEnv(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
}

export async function choosePackageHistory(action: 'open' | 'collect'): Promise<boolean | null> {
  const opening = action === 'open';
  // Keep sharing private drafts an explicit, non-default choice.
  const buttons = opening
    ? { yes: 'Restore History', no: 'Original Cut Only', cancel: 'Cancel' }
    : { yes: 'Original Cut Only', no: 'Include History', cancel: 'Cancel' };
  const choice = await message(opening
    ? 'Restore the edit history and alternate cuts in this package? Choosing Original Cut Only starts a new history for this copy.'
    : 'Share only the Original Cut? Include History also copies earlier edits and all alternate cuts.', {
    title: opening ? 'Open Project' : 'Collect Project and Media',
    buttons,
  });
  if (choice === buttons.yes || choice === 'Yes') return opening;
  if (choice === buttons.no || choice === 'No') return !opening;
  return null;
}

class TauriOvpClient implements OvpClient {
  readonly isTauri = true;
  private readonly invoke: ReturnType<typeof projectInvoke>;
  constructor(private readonly session?: number) { this.invoke = projectInvoke(session); }

  inspectorRegistry() {
    return this.invoke<InspectorRegistry>('inspector_registry');
  }
  openDemo(reset = false) {
    return this.invoke<OpenProjectResponse>('project_open_demo', { reset });
  }
  saveProject() {
    return this.invoke<string>('project_save');
  }
  async openProject(dir: string) {
    if (await this.invoke<boolean>('project_package_history', { dir, restore: false })) {
      const restore = await choosePackageHistory('open');
      if (restore === null) return null;
      if (restore && !await this.invoke<boolean>('project_package_history', { dir, restore: true })) {
        throw new Error('The package history is no longer available. Reopen the project to check again.');
      }
    }
    return this.invoke<OpenProjectResponse>('project_open', { dir });
  }
  snapshot(branch = 'main', revision?: number) {
    return this.invoke<Project>('project_snapshot', { branch, revision: revision ?? null });
  }
  inspect(branch = 'main') {
    return this.invoke<InspectResponse>('project_inspect', { branch });
  }
  commit(transaction: Transaction) {
    return this.invoke<Receipt>('project_commit', { transaction });
  }
  validate(transaction: Transaction) {
    return this.invoke<Receipt>('project_validate', { transaction });
  }
  compileEdit(branch: string, baseRevision: number, transactionId: string, intent: Record<string, unknown>) {
    return this.invoke<{ transaction: Transaction }>('edit_compile', {
      branch,
      baseRevision,
      transactionId,
      intent,
    });
  }
  historyList(branch = 'main', limit = 50) {
    return this.invoke<Receipt[]>('history_list', { branch, beforeRevision: null, limit });
  }
  projectDiff(branch: string, fromRevision: number, toRevision: number) {
    return this.invoke<DiffEntry[]>('project_diff', { branch, fromRevision, toRevision });
  }
  historyStep(redo: boolean, expectedRevision: number, branch: string) {
    return this.invoke<Receipt>('history_step', { redo, expectedRevision, branch });
  }
  appendAsset(branch: string, revision: number, assetId: string) {
    return this.invoke<Receipt>('media_append', { branch, revision, assetId });
  }
  cancelExport() { return this.invoke<boolean>('job_cancel'); }
  transportPoll() {
    return this.invoke<{playing: boolean; positionSamples: number}>('transport_poll');
  }
  historyRestore(targetRevision: number, expectedRevision: number, branch: string) {
    return this.invoke<Receipt>('history_restore', { targetRevision, expectedRevision, branch });
  }
  branchCreate(branchId: string, fromBranch = 'main') {
    return this.invoke<{ branchId: string; baseRevision: number; headRevision: number }>('branch_create', {
      branchId,
      fromBranch,
      runId: null,
    });
  }
  branchCompare(branchId: string, targetBranch = 'main') {
    return this.invoke<BranchCompare>('branch_compare', { branchId, targetBranch });
  }
  proposalStageSimulated(actor: string, proposalId: string, runId: string, transaction: Transaction) {
    return this.invoke<Proposal>('proposal_stage_simulated', { actor, proposalId, runId, transaction });
  }
  proposalList(branch = 'main') {
    return this.invoke<Proposal[]>('proposal_list', { branch });
  }
  proposalTransaction(proposalId: string, branch = 'main') {
    return this.invoke<Transaction>('proposal_transaction', { proposalId, branch });
  }
  proposalReview(proposalId: string) {
    return this.invoke<ReviewResult>('proposal_review', { proposalId });
  }
  proposalDecide(proposalId: string, expectedRevision: number, reviewDigest: string, decision: 'accept' | 'reject', reason: string) {
    return this.invoke<Proposal>('proposal_decide', {
      proposalId,
      expectedRevision,
      reviewDigest,
      decision,
      reason,
    });
  }
  runRevert(runId: string, expectedRevision: number, apply: boolean, branch: string) {
    return this.invoke<Receipt>('run_revert', { runId, expectedRevision, apply, branch, transactionId: null });
  }
  mediaImport(mediaPath: string, assetId: string, copyIntoProject: boolean, branch = 'main') {
    return this.invoke<{ assetId: string; receipt: Receipt }>('media_import', {
      mediaPath,
      assetId,
      copyIntoProject,
      branch,
    });
  }
  waveformTiles(assetId: string, streamId: string, bins = 160, branch = 'main') {
    return this.invoke<WaveformTile>('waveform_tiles', { assetId, streamId, bins, branch });
  }
  audioSummary(sequenceId: string, startFrame: number, endFrame: number, branch = 'main') {
    return this.invoke<AudioAnalysis>('audio_summary', {
      sequenceId,
      startFrame,
      endFrame,
      branch,
      revision: null,
    });
  }
  previewConfigure(mode: HostMode, rect: ViewerRect) {
    return this.invoke<ViewerTelemetry>('preview_configure', { mode, rect });
  }
  previewDetach() {
    return this.invoke<void>('preview_detach');
  }
  previewRenderFrame(args: {
    sequenceId: string;
    frame: number;
    branch?: string;
    revision?: number;
    compareProposalId?: string | null;
    presentNative?: boolean;
    playing?: boolean;
    wipeFraction?: number;
  }) {
    return this.invoke<RenderedFramePayload>('preview_render_frame', {
      sequenceId: args.sequenceId,
      frame: args.frame,
      branch: args.branch ?? 'main',
      revision: args.revision ?? null,
      compareProposalId: args.compareProposalId ?? null,
      presentNative: args.presentNative ?? false,
      playing: args.playing ?? false,
      wipeFraction: args.wipeFraction ?? 0.5,
    });
  }
  transportSet(playing: boolean, frame: number, sequenceId: string, branch = 'main') {
    return this.invoke<{ playing: boolean; positionSamples: number }>('transport_set', {
      playing,
      frame,
      sequenceId,
      branch,
    });
  }
  exportPreflight(sequenceId: string, branch = 'main') {
    return this.invoke<PreflightResult>('export_preflight', { sequenceId, branch, revision: null });
  }
  deliveryOutputOccupied(path: string) {
    return this.invoke<boolean>('delivery_output_occupied', { path });
  }
  renderAudio(branch:string,revision:number,kind:string,id:string,outPath:string) {
    return this.invoke<{samples:number}>('job_audio',{branch,revision,kind,id,outPath});
  }
  renderExport(sequenceId: string, preset: DesktopExportPreset, outPath: string, branch = 'main', revision?:number, range?:[number,number]) {
    return this.invoke<ExportReport>('job_submit', {
      sequenceId,
      preset,
      outPath,
      branch,
      revision: revision ?? null,
      range: range ?? null,
    });
  }
  interchangeExport(sequenceId: string, format: 'otio' | 'fcpxml' | 'edl' | 'aaf', outPath: string, branch = 'main') {
    return this.invoke<{ outputPath: string; lossReport: { format: string; preservedClips: number; losses: unknown[] } }>('interchange_export', {
      sequenceId,
      format,
      outPath,
      branch,
    });
  }
  branchStageMerge(branchId: string, proposalId: string) {
    return this.invoke('branch_stage_merge', { branchId, proposalId });
  }
  pairingListGrants() {
    return this.invoke<Grant[]>('pairing_list_grants');
  }
  pairingCreateGrant(actor: string, ttlMinutes: number) {
    return this.invoke<Grant>('pairing_create_grant', { actor, ttlMinutes, capabilities: null });
  }
  pairingRevokeGrant(pairingId: string) {
    return this.invoke<boolean>('pairing_revoke_grant', { pairingId });
  }
  async onEvents(cb: (event: string, payload: unknown) => void): Promise<UnlistenFn> {
    const subscriptions: UnlistenFn[] = [];
    const dispose = () => { for (const stop of subscriptions.splice(0)) stop(); };
    try {
      for (const topic of ['job-progress', 'session-warning', 'job-completed', 'project-changed', 'proposal-updated', 'media-progress']) {
        subscriptions.push(await listen(topic, (e) => {
          const event = e.payload as { projectSession?: number; message?: string; percent?: number } | null;
          if (event?.projectSession !== this.session) return;
          if (topic === 'session-warning') cb(topic, event?.message);
          else if (topic === 'media-progress') cb(topic, event?.percent);
          else cb(topic, e.payload);
        }));
      }
      return dispose;
    } catch (error) {
      dispose();
      throw error;
    }
  }
}

// ---- Browser preview adapter (for standalone Vite UI verification & testing) ----

const DEFAULT_REGISTRY: InspectorRegistry = {
  'core.opacity': {
    version: '1.0.0',
    target: 'video',
    controls: { amount: { min: 0, max: 1, default: 1, step: 0.01, unit: 'ratio' } },
  },
  'color.exposure': {
    version: '1.0.0',
    target: 'video',
    controls: { stops: { min: -10, max: 10, default: 0, step: 0.1, unit: 'EV' } },
  },
  'audio.gain': {
    version: '1.0.0',
    target: 'audio',
    controls: { db: { min: -96, max: 24, default: 0, step: 0.1, unit: 'dB' } },
  },
  'core.transform': {
    version: '1.0.0',
    target: 'video',
    controls: {
      x: { min: -8, max: 8, default: 0, step: 0.001, unit: 'canvas width' },
      y: { min: -8, max: 8, default: 0, step: 0.001, unit: 'canvas height' },
      scale: { min: 0.001, max: 100, default: 1, step: 0.01, unit: 'ratio' },
      rotation: { min: -3600, max: 3600, default: 0, step: 0.1, unit: 'degrees' },
    },
  },
  'core.crop': {
    version: '1.0.0',
    target: 'video',
    controls: {
      left: { min: 0, max: 1, default: 0, step: 0.001, unit: 'source width' },
      right: { min: 0, max: 1, default: 0, step: 0.001, unit: 'source width' },
      top: { min: 0, max: 1, default: 0, step: 0.001, unit: 'source height' },
      bottom: { min: 0, max: 1, default: 0, step: 0.001, unit: 'source height' },
    },
  },
  'color.grade': {
    version: '1.0.0',
    target: 'video',
    controls: {
      lift: { min: -0.5, max: 0.5, default: 0, step: 0.01, unit: 'offset' },
      gamma: { min: 0.25, max: 4, default: 1, step: 0.01, unit: 'gamma' },
      gain: { min: 0, max: 4, default: 1, step: 0.02, unit: 'gain' },
      saturation: { min: 0, max: 3, default: 1, step: 0.02, unit: 'ratio' },
      temperature: { min: -1, max: 1, default: 0, step: 0.02, unit: 'warmth' },
      tint: { min: -1, max: 1, default: 0, step: 0.02, unit: 'magenta' },
      contrast: { min: 0.25, max: 2.5, default: 1, step: 0.02, unit: 'ratio' },
    },
  },
  'core.timewarp': {
    version: '1.0.0',
    target: 'video',
    controls: {
      rate: { min: 0.05, max: 16, default: 1, step: 0.05, unit: 'x' },
    },
  },
};

function fakeHash(s: string): string {
  let h1 = 0xdeadbeef ^ s.length;
  let h2 = 0x41c6ce57 ^ s.length;
  for (let i = 0; i < s.length; i++) {
    const ch = s.charCodeAt(i);
    h1 = Math.imul(h1 ^ ch, 2654435761);
    h2 = Math.imul(h2 ^ ch, 1597334677);
  }
  const part = (n: number) => (n >>> 0).toString(16).padStart(8, '0');
  return (part(h1) + part(h2)).repeat(4);
}

function buildInitialDemoProject(): Project {
  const fps = { n: 24000, d: 1001 };
  const s144 = frameSample(144, fps);
  const s240 = frameSample(240, fps);
  const s360 = frameSample(360, fps);
  return {
    format: 'ovp',
    schemaVersion: '5.0.0-draft.1',
    projectId: 'film',
    revision: 0,
    name: 'OVP Studio Demo Cut',
    blendSpace: 'linear',
    audioRate: 48000,
    color: { mode: 'sdr', working: 'linear-rec709', view: 'rec709-bt1886' },
    mainSequenceId: 'main',
    assets: {
      a_src: {
        name: 'source.mov',
        uri: 'media/source.mov',
        sha256: 'c2f1a8e40b17492e9a71c5b3e904d22f0a871b4c2d5e89a1f3c6d0e4b9a21f08',
        streams: {
          v: {
            kind: 'video',
            index: 0,
            timeBase: { n: 1, d: 24000 },
            duration: { n: 15015, d: 1000 },
            width: 1920,
            height: 1080,
            nominalFps: fps,
            cadence: 'cfr',
            color: 'bt709/yuv/limited',
          },
        },
        provenance: { origin: 'import', parents: [] },
      },
      a_voice: {
        name: 'voice.wav',
        uri: 'media/voice.wav',
        sha256: '9f4c2a1b8e60734d5a82c9e1f03b4d7c8a2e6f10b3c5d7e9a1f4c6b8d0e2a4c6',
        streams: {
          a: {
            kind: 'audio',
            index: 0,
            timeBase: { n: 1, d: 48000 },
            duration: { n: 16, d: 1 },
            sampleRate: 48000,
            channels: 2,
            layout: 'stereo',
            sampleCount: 768000,
          },
        },
        provenance: { origin: 'import', parents: [] },
      },
    },
    sequences: {
      main: {
        name: 'Main cut',
        fps,
        width: 1920,
        height: 1080,
        trackOrder: ['v1', 'a1', 'a2'],
        tracks: {
          v1: { name: 'Picture', kind: 'video', locked: false, enabled: true },
          a1: { name: 'Voice', kind: 'audio', locked: false, enabled: true, mix: { gainDb: 0, pan: 0 } },
          a2: { name: 'Ambience', kind: 'audio', locked: false, enabled: true, mix: { gainDb: -6, pan: 0 } },
        },
        clips: {
          c1: {
            name: 'Opening slate',
            trackId: 'v1',
            source: { kind: 'asset', assetId: 'a_src', streamId: 'v' },
            start: 0,
            length: 144,
            sourceIn: { n: 1001, d: 1000 },
            speed: { n: 1, d: 1 },
            enabled: true,
            effects: {},
            effectOrder: [],
            linkGroup: 'lg1',
          },
          c2: {
            name: 'Mid beat',
            trackId: 'v1',
            source: { kind: 'asset', assetId: 'a_src', streamId: 'v' },
            start: 144,
            length: 96,
            sourceIn: { n: 1001, d: 200 },
            speed: { n: 1, d: 1 },
            enabled: true,
            effects: {},
            effectOrder: [],
            linkGroup: 'lg2',
          },
          c3: {
            name: 'Closing shot',
            trackId: 'v1',
            source: { kind: 'asset', assetId: 'a_src', streamId: 'v' },
            start: 240,
            length: 120,
            sourceIn: { n: 3003, d: 400 },
            speed: { n: 1, d: 1 },
            enabled: true,
            effects: {},
            effectOrder: [],
            linkGroup: 'lg3',
          },
          a_c1: {
            name: 'Voice Take 1',
            trackId: 'a1',
            source: { kind: 'asset', assetId: 'a_voice', streamId: 'a' },
            start: 0,
            length: s144,
            sourceIn: { n: 0, d: 1 },
            speed: { n: 1, d: 1 },
            enabled: true,
            effects: {},
            effectOrder: [],
            linkGroup: 'lg1',
            fades: { head: 480, tail: 480 },
          },
          a_c2: {
            name: 'Voice Take 2',
            trackId: 'a1',
            source: { kind: 'asset', assetId: 'a_voice', streamId: 'a' },
            start: s144,
            length: s240 - s144,
            sourceIn: { n: 6, d: 1 },
            speed: { n: 1, d: 1 },
            enabled: true,
            effects: {},
            effectOrder: [],
            linkGroup: 'lg2',
            fades: { head: 480, tail: 480 },
          },
          a_c3: {
            name: 'Voice Closing',
            trackId: 'a1',
            source: { kind: 'asset', assetId: 'a_voice', streamId: 'a' },
            start: s240,
            length: s360 - s240,
            sourceIn: { n: 10, d: 1 },
            speed: { n: 1, d: 1 },
            enabled: true,
            effects: {},
            effectOrder: [],
            linkGroup: 'lg3',
            fades: { head: 480, tail: 960 },
          },
        },
        markers: {},
        transitions: {},
      },
    },
    styles: {},
    requiredFeatures: [],
  };
}

// The native editor uses ovp-domain. Keep the in-browser demo's constant-rate
// clip offsets exact, even after dozens of fractional-frame cuts.
function advanceSource(clip: Clip, seq: Sequence, offset: number) {
  const rate = seq.tracks[clip.trackId].kind === 'audio' ? { n: AUDIO_RATE, d: 1 } : seq.fps;
  const { sourceIn, speed } = clip;
  const divisor = BigInt(rate.n) * BigInt(speed.d);
  const n = BigInt(sourceIn.n) * divisor + BigInt(offset) * BigInt(speed.n) * BigInt(rate.d) * BigInt(sourceIn.d);
  const d = BigInt(sourceIn.d) * divisor;
  let a = n, b = d;
  while (b !== 0n) [a, b] = [b, a % b];
  if (n < 0n || d <= 0n || n / a > BigInt(Number.MAX_SAFE_INTEGER) || d / a > BigInt(Number.MAX_SAFE_INTEGER)) {
    throw new Error('Source time outside the supported range');
  }
  clip.sourceIn = { n: Number(n / a), d: Number(d / a) };
}

function previewSize(seq: Sequence) {
  const scale = 640 / Math.max(seq.width, seq.height);
  return {width: Math.max(1, Math.round(seq.width * scale)), height: Math.max(1, Math.round(seq.height * scale))};
}

class BrowserPreviewOvpClient implements OvpClient {
  readonly isTauri = false;
  private branches = new Map<string, Project[]>();
  private history = new Map<string, Receipt[]>();
  private draftEdits = new Map<string, Transaction[]>();
  private steps = new Map<string, boolean>();
  private draftHistory = new WeakMap<Project, Transaction[]>();
  private proposals = new Map<string, { prop: Proposal; tx: Transaction; reviewDigest?: string; reviewRev?: number }>();
  private grants: Grant[] = [];
  private listeners: Array<(event: string, payload: unknown) => void> = [];

  constructor(initial?: Project) {
    this.resetDemo(initial);
  }

  private resetDemo(p0 = buildInitialDemoProject()) {
    this.draftEdits.clear();
    this.branches.clear();
    this.history.clear();
    this.steps.clear();
    this.proposals.clear();
    this.branches.set('main', [structuredClone(p0)]);
    this.history.set('main', []);
    this.grants = [
      {
        pairingId: 'ovp_demo_assistant_01',
        actor: 'assistant',
        projectId: 'film',
        allowedBranches: ['main', '*'],
        capabilities: ['read', 'compile', 'stage', 'branch_write', 'note_write', 'claim_write', 'preview_read', 'job_read'],
        expiresAt: new Date(Date.now() + 7200_000).toISOString(),
        revoked: false,
      },
    ];
  }

  private head(branch = 'main'): Project {
    const list = this.branches.get(branch) ?? this.branches.get('main')!;
    return structuredClone(list[list.length - 1]);
  }

  private applyOps(proj: Project, tx: Transaction): { next: Project; paths: string[] } {
    const next = structuredClone(proj);
    const paths: string[] = [];
    for (const raw of tx.operations) {
      const op = raw as Record<string, any>;
      const seqId = String(op.sequenceId ?? next.mainSequenceId);
      const seq = next.sequences[seqId];
      if (!seq) continue;
      if (op.clipId && seq.tracks[seq.clips[op.clipId]?.trackId]?.locked) throw new Error('TRACK_LOCKED');
      const ripple = (clip: Clip, end: number, delta: number) => {
        if (op.mode !== 'ripple') return;
        for (const [cid, other] of Object.entries(seq.clips)) {
          if (other.trackId === clip.trackId && cid !== op.clipId && other.start >= end) {
            other.start += delta;
            paths.push('/sequences/' + seqId + '/clips/' + cid + '/start');
          }
        }
      };
      switch (op.op) {
        case 'sequence.settings':
        case 'sequence.conform':
          applyPreviewFormat(next,seq,op);
          paths.push('/sequences/' + seqId);
          break;
        case 'clip.link': {
          const clip = seq.clips[op.clipId];
          if (!clip || op.linkGroup === undefined) throw new Error('Invalid link');
          if (op.linkGroup === null) delete clip.linkGroup;
          else clip.linkGroup = op.linkGroup;
          paths.push('/sequences/' + seqId + '/clips/' + op.clipId + '/linkGroup');
          break;
        }
        case 'clip.move': {
          const clip = seq.clips[op.clipId];
          if (!clip || op.start < 0) throw new Error('Invalid move');
          clip.start = op.start;
          clip.trackId = op.trackId;
          paths.push('/sequences/' + seqId + '/clips/' + op.clipId + '/start');
          break;
        }
        case 'clip.trim': {
          const clip = seq.clips[op.clipId];
          if (!clip) throw new Error(JSON.stringify({ code: 'NOT_FOUND', message: `clip ${op.clipId} not found` }));
          const delta = Number(op.delta);
          if (op.edge === 'tail') {
            const newLen = clip.length + delta;
            if (newLen <= 0) throw new Error(JSON.stringify({ code: 'RANGE', message: 'trimmed clip length <= 0' }));
            const oldEnd = clip.start + clip.length;
            clip.length = newLen;
            ripple(clip, oldEnd, delta);
            paths.push(`/sequences/${seqId}/clips/${op.clipId}/length`);
          } else {
            const newLen = clip.length - delta;
            if (newLen <= 0) throw new Error(JSON.stringify({ code: 'RANGE', message: 'trimmed clip length <= 0' }));
            advanceSource(clip, seq, delta);
            ripple(clip, clip.start + clip.length, -delta);
            clip.length = newLen;
            if (op.mode === 'place') clip.start += delta;
            paths.push(`/sequences/${seqId}/clips/${op.clipId}`);
          }
          break;
        }
        case 'clip.split': {
          const clip = seq.clips[op.clipId];
          if (!clip) throw new Error(JSON.stringify({ code: 'NOT_FOUND', message: `clip ${op.clipId} not found` }));
          const at = Number(op.at);
          const rid = op.rightId ?? op.rightClipId;
          if (typeof rid !== 'string' || !/^[A-Za-z][A-Za-z0-9_-]{0,79}$/.test(rid) || seq.clips[rid]) {
            throw new Error('Invalid or duplicate split ID');
          }
          if (!Number.isSafeInteger(at) || at <= clip.start || at >= clip.start + clip.length) {
            throw new Error(JSON.stringify({ code: 'RANGE', message: 'split point outside clip' }));
          }
          const leftLen = at - clip.start;
          const rightLen = clip.length - leftLen;
          const right: Clip = structuredClone(clip);
          advanceSource(right, seq, leftLen);
          if (clip.fades) {
            const { head, tail } = clip.fades;
            if (head === undefined) delete clip.fades;
            else clip.fades = { head };
            if (tail === undefined) delete right.fades;
            else right.fades = { tail };
          }
          right.start = at;
          right.length = rightLen;
          clip.length = leftLen;
          seq.clips[rid] = right;
          paths.push(`/sequences/${seqId}/clips/${op.clipId}/length`, `/sequences/${seqId}/clips/${rid}`);
          break;
        }
        case 'clip.insert': {
          seq.clips[op.clipId] = structuredClone(op.clip);
          paths.push(`/sequences/${seqId}/clips/${op.clipId}`);
          break;
        }
        case 'clip.remove': {
          const clip = seq.clips[op.clipId];
          if (!clip) throw new Error('Clip not found');
          ripple(clip, clip.start + clip.length, -clip.length);
          for (const [id, transition] of Object.entries(seq.transitions)) {
            if (transition.left === op.clipId || transition.right === op.clipId) delete seq.transitions[id];
          }
          delete seq.clips[op.clipId];
          paths.push(`/sequences/${seqId}/clips/${op.clipId}`);
          break;
        }
        case 'clip.rename': {
          if (seq.clips[op.clipId]) {
            seq.clips[op.clipId].name = String(op.name);
            paths.push(`/sequences/${seqId}/clips/${op.clipId}/name`);
          }
          break;
        }
        case 'clip.enable': {
          if (seq.clips[op.clipId]) {
            seq.clips[op.clipId].enabled = Boolean(op.enabled);
            paths.push(`/sequences/${seqId}/clips/${op.clipId}/enabled`);
          }
          break;
        }
        case 'effect.put': {
          const clip = seq.clips[op.clipId];
          if (!clip) throw new Error(JSON.stringify({ code: 'NOT_FOUND', message: `clip ${op.clipId} not found` }));
          clip.effects[op.effectId] = structuredClone(op.effect) as Effect;
          if (!clip.effectOrder.includes(op.effectId)) clip.effectOrder.push(op.effectId);
          paths.push(`/sequences/${seqId}/clips/${op.clipId}/effects/${op.effectId}`);
          break;
        }
        case 'effect.param': {
          const clip = seq.clips[op.clipId];
          const fx = clip?.effects[op.effectId];
          if (!fx) throw new Error(JSON.stringify({ code: 'NOT_FOUND', message: `effect ${op.effectId} not found` }));
          fx.params[op.param] = op.value;
          paths.push(`/sequences/${seqId}/clips/${op.clipId}/effects/${op.effectId}/params/${op.param}`);
          break;
        }
        case 'effect.remove': {
          const clip = seq.clips[op.clipId];
          if (clip) {
            delete clip.effects[op.effectId];
            clip.effectOrder = clip.effectOrder.filter((id) => id !== op.effectId);
            paths.push(`/sequences/${seqId}/clips/${op.clipId}/effects/${op.effectId}`);
          }
          break;
        }
        case 'transition.put': {
          seq.transitions[op.transitionId] = structuredClone(op.transition);
          paths.push(`/sequences/${seqId}/transitions/${op.transitionId}`);
          break;
        }
        case 'track.enable': {
          const tr = seq.tracks[op.trackId];
          if (tr && typeof op.enabled === 'boolean') {
            tr.enabled = op.enabled;
            paths.push(`/sequences/${seqId}/tracks/${op.trackId}/enabled`);
          }
          break;
        }
        case 'track.lock': {
          const tr = seq.tracks[op.trackId];
          if (tr && typeof op.locked === 'boolean') {
            tr.locked = op.locked;
            paths.push(`/sequences/${seqId}/tracks/${op.trackId}/locked`);
          }
          break;
        }
        case 'asset.add': {
          next.assets[op.assetId] = structuredClone(op.asset);
          paths.push(`/assets/${op.assetId}`);
          break;
        }
      }
    }
    next.revision = proj.revision + 1;
    return { next, paths: Array.from(new Set(paths)).sort() };
  }

  private renderCanvasBase64(proj: Project, sequenceId: string, frame: number): string {
    const seq = proj.sequences[sequenceId];
    const canvas = document.createElement('canvas');
    const {width, height} = previewSize(seq);
    canvas.width = width;
    canvas.height = height;
    const ctx = canvas.getContext('2d')!;
    ctx.fillStyle = '#07090d';
    ctx.fillRect(0, 0, width, height);

    // Find active video clip or dissolve at frame
    let active: Clip | null = null;
    let clipId = '';
    for (const [cid, c] of Object.entries(seq.clips)) {
      if (seq.tracks[c.trackId]?.kind === 'video' && seq.tracks[c.trackId].enabled && c.enabled) {
        if (frame >= c.start && frame < c.start + c.length) {
          active = c;
          clipId = cid;
          break;
        }
      }
    }

    if (active) {
      let stops = 0;
      let opacity = 1;
      let scale = 1;
      let rot = 0;
      let cropL = 0;
      let cropR = 0;
      for (const fxId of active.effectOrder) {
        const fx = active.effects[fxId];
        if (!fx?.enabled) continue;
        if (fx.type === 'color.exposure' && typeof fx.params.stops === 'number') stops += fx.params.stops;
        if (fx.type === 'core.opacity' && typeof fx.params.amount === 'number') opacity *= fx.params.amount;
        if (fx.type === 'core.transform') {
          if (typeof fx.params.scale === 'number') scale *= fx.params.scale;
          if (typeof fx.params.rotation === 'number') rot += fx.params.rotation;
        }
        if (fx.type === 'core.crop') {
          if (typeof fx.params.left === 'number') cropL = fx.params.left;
          if (typeof fx.params.right === 'number') cropR = fx.params.right;
        }
      }

      const evGain = Math.pow(2, stops);
      const palettes: Record<string, [number, number, number, number, number, number]> = {
        c1: [34, 62, 88, 18, 30, 48],
        c2: [86, 56, 40, 36, 24, 28],
        c3: [38, 78, 68, 16, 32, 34],
      };
      const pal = palettes[clipId] ?? [54, 64, 82, 22, 26, 36];
      const clamp = (v: number) => Math.max(0, Math.min(255, Math.round(v * evGain)));

      ctx.save();
      ctx.globalAlpha = Math.max(0, Math.min(1, opacity));
      ctx.beginPath();
      ctx.rect(cropL * width, 0, (1 - cropL - cropR) * width, height);
      ctx.clip();
      ctx.translate(width / 2, height / 2);
      ctx.rotate((rot * Math.PI) / 180);
      ctx.scale(scale, scale);
      ctx.translate(-width / 2, -height / 2);

      const g = ctx.createLinearGradient(0, 0, width, height);
      g.addColorStop(0, `rgb(${clamp(pal[0])},${clamp(pal[1])},${clamp(pal[2])})`);
      g.addColorStop(1, `rgb(${clamp(pal[3])},${clamp(pal[4])},${clamp(pal[5])})`);
      ctx.fillStyle = g;
      ctx.fillRect(0, 0, width, height);

      // Subtle architectural grid + animated motion beacon showing exact frame motion
      ctx.strokeStyle = 'rgba(255,255,255,0.08)';
      ctx.lineWidth = 1;
      for (let x = 64; x < width; x += 64) {
        ctx.beginPath();
        ctx.moveTo(x, 0);
        ctx.lineTo(x, height);
        ctx.stroke();
      }
      for (let y = 60; y < height; y += 60) {
        ctx.beginPath();
        ctx.moveTo(0, y);
        ctx.lineTo(width, y);
        ctx.stroke();
      }

      const local = frame - active.start;
      const pct = local / Math.max(1, active.length - 1);
      const bx = width * (0.14 + pct * 0.72);
      ctx.fillStyle = 'rgba(118,224,195,0.88)';
      ctx.beginPath();
      ctx.arc(bx, height / 2 + Math.sin(frame * 0.14) * 34, 14, 0, Math.PI * 2);
      ctx.fill();

      // Keep the complete label on the vertical and square demo slates.
      const labelScale = Math.min(1, width / 320);
      ctx.scale(labelScale, labelScale);
      ctx.fillStyle = 'rgba(11,13,16,0.72)';
      ctx.fillRect(24, 24, 270, 62);
      ctx.strokeStyle = 'rgba(238,241,246,0.22)';
      ctx.strokeRect(24, 24, 270, 62);
      ctx.fillStyle = '#eef1f6';
      ctx.font = '600 15px Inter, sans-serif';
      ctx.fillText(`${active.name} (${clipId})`, 36, 48);
      ctx.fillStyle = '#a5b0c2';
      ctx.font = '12px monospace';
      ctx.fillText(`FRAME ${frame}  •  LOCAL +${local}f  •  ${stops >= 0 ? '+' : ''}${stops.toFixed(1)} EV`, 36, 70);
      ctx.restore();
    } else {
      ctx.fillStyle = '#78849a';
      ctx.font = '13px monospace';
      ctx.textAlign = 'center';
      ctx.fillText(`BLACK / GAP — FRAME ${frame}`, width / 2, height / 2 + 4);
    }

    return canvas.toDataURL('image/png').replace(/^data:image\/png;base64,/, '');
  }

  async inspectorRegistry() {
    return structuredClone(DEFAULT_REGISTRY);
  }
  async openDemo(reset = false) {
    if (reset) this.resetDemo();
    return {
      projectDir: '/tmp/ovp-studio-demo-5',
      project: this.head('main'),
      inspect: await this.inspect('main'),
    };
  }
  async openProject(dir: string) {
    return { projectDir: dir, project: this.head('main'), inspect: await this.inspect('main') };
  }
  async snapshot(branch = 'main', revision?: number) {
    const list = this.branches.get(branch) ?? this.branches.get('main')!;
    if (revision !== undefined) {
      const found = list.find((p) => p.revision === revision);
      if (found) return structuredClone(found);
    }
    return this.head(branch);
  }
  async inspect(branch = 'main'): Promise<InspectResponse> {
    const h = this.head(branch);
    return {
      projectId: h.projectId,
      branchId: branch,
      revision: h.revision,
      name: h.name,
      mainSequenceId: h.mainSequenceId,
      sequenceIds: Object.keys(h.sequences),
      missingFeatures: h.requiredFeatures,
      branches: Array.from(this.branches.keys()),
      authorizedProfile: `human:${branch}`,
    };
  }
  async validate(tx: Transaction): Promise<Receipt> {
    const h = this.head(tx.branchId);
    const { next, paths } = this.applyOps(h, tx);
    return {
      timestamp: new Date().toISOString(),
      transactionId: tx.transactionId,
      actor: 'human',
      status: 'valid',
      resultDigest: fakeHash(JSON.stringify(next)),
      previousRevision: h.revision,
      revision: h.revision,
      paths,
      branchId: tx.branchId,
    };
  }
  async commit(tx: Transaction): Promise<Receipt> {
    const list = this.branches.get(tx.branchId) ?? this.branches.get('main')!;
    const h = list[list.length - 1];
    if (tx.baseRevision !== h.revision) {
      throw new Error(JSON.stringify({ code: 'REVISION_CONFLICT', message: `expected rev ${h.revision}, got ${tx.baseRevision}` }));
    }
    const { next, paths } = this.applyOps(h, tx);
    list.push(next);
    const rc: Receipt = {
      timestamp: new Date().toISOString(),
      transactionId: tx.transactionId,
      actor: 'human',
      status: 'committed',
      resultDigest: fakeHash(JSON.stringify(next)),
      previousRevision: h.revision,
      revision: next.revision,
      paths,
      branchId: tx.branchId,
    };
    (this.history.get(tx.branchId) ?? []).unshift(rc);
    const draft = this.draftEdits.get(tx.branchId);
    if (draft) {
      draft.push(structuredClone(tx));
      this.draftHistory.set(next, [...draft]);
    }
    this.listeners.forEach((l) => l('project-changed', rc));
    return rc;
  }
  async compileEdit(branch: string, baseRevision: number, txId: string, intent: Record<string, unknown>) {
    const h = this.head(branch);
    const seqId = String(intent.sequenceId ?? h.mainSequenceId);
    const seq = h.sequences[seqId];
    const ops: Record<string, unknown>[] = [];
    if (intent.kind === 'move.linked' || intent.kind === 'split.linked' || intent.kind === 'remove.linked') {
      const target = seq.clips[String(intent.clipId)];
      const atFrame = Number(intent.atFrame);
      const to = Number(intent.toStartFrame);
      let rightGroup: string | undefined;
      if (intent.kind === 'split.linked') {
        if (!target || seq.tracks[target.trackId].kind !== 'video' || !Number.isSafeInteger(atFrame)
            || atFrame <= target.start || atFrame >= target.start + target.length) {
          throw new Error('Choose a cut inside the picture clip');
        }
        if (target.linkGroup) {
          const used = new Set(Object.values(seq.clips).map(clip => clip.linkGroup));
          const prefix = 'split_' + txId.slice(0, 48);
          rightGroup = prefix;
          for (let i = 1; used.has(rightGroup); i++) rightGroup = prefix + '_' + i;
        }
      }
      for (const [id, clip] of Object.entries(seq.clips).sort(([, a], [, b]) => b.start - a.start)) {
        if (id !== intent.clipId && (!target.linkGroup || target.linkGroup !== clip.linkGroup)) continue;
        const audio = seq.tracks[clip.trackId].kind === 'audio';
        const base = { sequenceId: seqId, clipId: id };
        if (intent.kind === 'move.linked') {
          const delta = audio ? frameSample(to, seq.fps) - frameSample(target.start, seq.fps) : to - target.start;
          ops.push({ ...base, op: 'clip.move', trackId: clip.trackId, start: clip.start + delta });
        } else if (intent.kind === 'split.linked') {
          const at = audio ? frameSample(atFrame, seq.fps) : atFrame;
          if (clip.start < at && at < clip.start + clip.length) {
            const rightId = (intent.rightIds as Record<string, string>)?.[id];
            if (!rightId) throw new Error('Missing split ID for ' + id);
            ops.push({ ...base, op: 'clip.split', at, rightId });
            if (rightGroup) ops.push({ ...base, op: 'clip.link', clipId: rightId, linkGroup: rightGroup });
          } else if (rightGroup && clip.start >= at) {
            ops.push({ ...base, op: 'clip.link', linkGroup: rightGroup });
          }
        } else ops.push({ ...base, op: 'clip.remove', mode: intent.mode });
      }
    } else if (intent.kind === 'trim.linked') {
      const target = seq.clips[String(intent.clipId)];
      const deltaFrames = Number(intent.deltaFrames ?? -12);
      const mode = String(intent.mode ?? 'ripple');
      const edge = String(intent.edge ?? 'tail');
      const edgeFrame = target.start + (edge === 'head' ? 0 : target.length);
      const deltaSamples = frameSample(edgeFrame + deltaFrames, seq.fps) - frameSample(edgeFrame, seq.fps);
      for (const [cid, c] of Object.entries(seq.clips)) {
        if (cid === intent.clipId || (target.linkGroup && c.linkGroup === target.linkGroup)) {
          const isAudio = seq.tracks[c.trackId]?.kind === 'audio';
          ops.push({ op: 'clip.trim', sequenceId: seqId, clipId: cid, edge, delta: isAudio ? deltaSamples : deltaFrames, mode });
        }
      }
    }
    return {
      transaction: {
        apiVersion: h.schemaVersion,
        projectId: h.projectId,
        branchId: branch,
        baseRevision,
        transactionId: txId,
        description: `Compiled ${String(intent.kind)}`,
        operations: ops,
      },
    };
  }
  async historyList(branch = 'main', limit = 50) {
    return (this.history.get(branch) ?? []).slice(0, limit).reverse();
  }
  async projectDiff(branch: string, fromRev: number, toRev: number): Promise<DiffEntry[]> {
    const list = this.branches.get(branch) ?? [];
    const a = list.find((p) => p.revision === fromRev);
    const b = list.find((p) => p.revision === toRev);
    if (!a || !b) return [];
    const out: DiffEntry[] = [];
    if (JSON.stringify(a.sequences) !== JSON.stringify(b.sequences)) {
      out.push({ op: 'replace', path: `/sequences/${a.mainSequenceId}`, before: `rev ${fromRev}`, after: `rev ${toRev}` });
    }
    return out;
  }
  async historyStep(redo: boolean, expectedRevision: number, branch: string) {
    if (!this.branches.has(branch)) throw new Error('Unknown cut');
    const past: number[] = [], future: number[] = [];
    for (const receipt of [...(this.history.get(branch) ?? [])].reverse()) {
      const step = this.steps.get(branch + ":" + receipt.revision);
      if (step === false) { past.pop(); future.push(receipt.previousRevision); }
      else {
        if (step === true) future.pop(); else future.length = 0;
        past.push(receipt.previousRevision);
      }
    }
    const target = (redo ? future : past).pop();
    if (target === undefined) throw new Error(redo ? 'Nothing to redo' : 'Nothing to undo');
    const receipt = this.restoreCut(target, expectedRevision, branch);
    this.steps.set(branch + ":" + receipt.revision, redo);
    return receipt;
  }
  async historyRestore(targetRevision: number, expectedRevision: number, branch: string): Promise<Receipt> {
    if (branch !== 'main') throw new Error('History changes require the Original Cut');
    return this.restoreCut(targetRevision, expectedRevision, branch);
  }
  private restoreCut(targetRevision: number, expectedRevision: number, branch: string): Receipt {
    const list = this.branches.get(branch)!;
    const cur = list[list.length - 1];
    if (cur.revision !== expectedRevision) {
      throw new Error(JSON.stringify({ code: 'REVISION_CONFLICT', message: 'head moved before restore' }));
    }
    const target = list.find((p) => p.revision === targetRevision);
    if (!target) throw new Error(JSON.stringify({ code: 'NOT_FOUND', message: `rev ${targetRevision} not found` }));
    const next = structuredClone(target);
    next.revision = cur.revision + 1;
    list.push(next);
    if (branch !== 'main') {
      const edits = this.draftHistory.get(target) ?? [];
      this.draftHistory.set(next, edits);
      this.draftEdits.set(branch,[...edits]);
    }
    const rc: Receipt = {
      timestamp: new Date().toISOString(),
      transactionId: `restore_${targetRevision}_${next.revision}`,
      actor: 'human',
      status: 'committed',
      resultDigest: fakeHash(JSON.stringify(next)),
      previousRevision: cur.revision,
      revision: next.revision,
      paths: ['/sequences/main'],
      branchId: branch,
    };
    this.history.get(branch)!.unshift(rc);
    return rc;
  }
  async branchCreate(branchId: string, fromBranch = 'main') {
    if (this.branches.has(branchId)) throw Error('That cut already exists.');
    const h = this.head(fromBranch);
    this.draftEdits.set(branchId,[...(this.draftEdits.get(fromBranch) ?? [])]);
    this.branches.set(branchId, [h]);
    this.draftHistory.set(h, [...this.draftEdits.get(branchId)!]);
    this.history.set(branchId, []);
    return { branchId, baseRevision: h.revision, headRevision: h.revision };
  }
  async branchCompare(branchId: string, targetBranch = 'main'): Promise<BranchCompare> {
    const a = this.head(branchId);
    const b = this.head(targetBranch);
    const before = b.sequences[b.mainSequenceId];
    const after = a.sequences[a.mainSequenceId];
    const summary: string[] = [];
    if (before.width !== after.width || before.height !== after.height)
      summary.push(`Canvas · ${before.width} × ${before.height} → ${after.width} × ${after.height}`);
    if (!sameRate(before.fps, after.fps))
      summary.push(`Frame rate · ${displayRate(before.fps).replace(' fps', '')} → ${displayRate(after.fps)}`);
    for (const [key, label] of [['clips','Clips'],['tracks','Tracks'],['transitions','Transitions'],['markers','Markers']] as const) {
      if (JSON.stringify(before[key]) !== JSON.stringify(after[key])) summary.push(label + ' changed');
    }
    if (JSON.stringify(a.assets) !== JSON.stringify(b.assets)) summary.push('Media changed');
    if (!summary.length && JSON.stringify(a.sequences) !== JSON.stringify(b.sequences)) summary.push('Timeline changed');
    const same = !summary.length;
    return {
      projectId: a.projectId,
      branchId,
      targetBranchId: targetBranch,
      baseRevision: this.branches.get(branchId)?.[0]?.revision ?? a.revision,
      branchHeadRevision: a.revision,
      targetHeadRevision: b.revision,
      pathCount: same ? 0 : 1,
      summary,
      changes: same ? [] : [{ path: '/sequences', before: [b.sequences], after: [a.sequences] }],
    };
  }
  async proposalStageSimulated(actor: string, proposalId: string, runId: string, tx: Transaction): Promise<Proposal> {
    const prop: Proposal = {
      projectId: tx.projectId,
      branchId: tx.branchId,
      proposalId,
      runId,
      author: actor,
      baseRevision: tx.baseRevision,
      status: 'pending',
      transactionDigest: fakeHash(JSON.stringify(tx)),
    };
    this.proposals.set(proposalId, { prop, tx: structuredClone(tx) });
    return structuredClone(prop);
  }
  async proposalList(_branch = 'main'): Promise<Proposal[]> {
    return Array.from(this.proposals.values()).map((e) => structuredClone(e.prop));
  }
  async proposalTransaction(proposalId: string): Promise<Transaction> {
    const rec = this.proposals.get(proposalId);
    if (!rec) throw new Error('proposal not found');
    return structuredClone(rec.tx);
  }
  async proposalReview(proposalId: string): Promise<ReviewResult> {
    const rec = this.proposals.get(proposalId);
    if (!rec) throw new Error('proposal not found');
    const h = this.head('main');
    try {
      const { next, paths } = this.applyOps(h, rec.tx);
      const reviewDigest = fakeHash(`${proposalId}:${h.revision}:${JSON.stringify(next)}`);
      rec.reviewDigest = reviewDigest;
      rec.reviewRev = h.revision;
      return {
        proposalId,
        expectedRevision: h.revision,
        requestDigest: rec.prop.transactionDigest,
        author: rec.prop.author,
        runId: rec.prop.runId,
        reviewDigest,
        resultDigest: fakeHash(JSON.stringify(next)),
        paths,
        pathCount: paths.length,
        warnings: h.revision !== rec.prop.baseRevision ? [`Rebased cleanly from r${rec.prop.baseRevision} to r${h.revision}`] : [],
      };
    } catch (e) {
      const reviewDigest = fakeHash(`conflict:${proposalId}:${h.revision}`);
      rec.reviewDigest = reviewDigest;
      rec.reviewRev = h.revision;
      return {
        proposalId,
        expectedRevision: h.revision,
        requestDigest: rec.prop.transactionDigest,
        author: rec.prop.author,
        runId: rec.prop.runId,
        reviewDigest,
        conflict: String(e),
      };
    }
  }
  async proposalDecide(proposalId: string, expectedRevision: number, reviewDigest: string, decision: 'accept' | 'reject', reason: string): Promise<Proposal> {
    const rec = this.proposals.get(proposalId);
    if (!rec) throw new Error('proposal not found');
    const h = this.head('main');
    if (h.revision !== expectedRevision || rec.reviewDigest !== reviewDigest) {
      throw new Error(JSON.stringify({ code: 'STALE_REVIEW', message: 'Project changed after review; refresh review before deciding.' }));
    }
    if (decision === 'reject') {
      rec.prop.status = 'rejected';
      rec.prop.reviewer = 'human';
      rec.prop.reason = reason;
      return structuredClone(rec.prop);
    }
    const rebased = structuredClone(rec.tx);
    rebased.baseRevision = h.revision;
    const rc = await this.commit(rebased);
    rc.runId = rec.prop.runId;
    rc.approvedBy = 'human';
    rc.rebasedFrom = rec.prop.baseRevision !== h.revision ? rec.prop.baseRevision : undefined;
    rec.prop.status = 'accepted';
    rec.prop.reviewer = 'human';
    rec.prop.reason = reason;
    rec.prop.receipt = rc;
    return structuredClone(rec.prop);
  }
  async runRevert(runId: string, expectedRevision: number, apply: boolean, branch: string): Promise<Receipt> {
    if (branch !== 'main') throw new Error('History changes require the Original Cut');
    const list = this.branches.get('main')!;
    const h = list[list.length - 1];
    if (h.revision !== expectedRevision) {
      throw new Error(JSON.stringify({ code: 'REVISION_CONFLICT', message: 'revision moved' }));
    }
    const targetRec = (this.history.get('main') ?? []).find((r) => r.runId === runId);
    if (!targetRec) {
      throw new Error(JSON.stringify({ code: 'NOT_FOUND', message: `run ${runId} not found` }));
    }
    // Revert only effects/clips touched by runId (preserving unrelated later human edits!)
    const beforeProj = list.find((p) => p.revision === targetRec.previousRevision)!;
    const next = structuredClone(h);
    for (const p of targetRec.paths) {
      const m = p.match(/^\/sequences\/([^/]+)\/clips\/([^/]+)\/effects\/([^/]+)$/);
      if (m) {
        const [, sid, cid, fxId] = m;
        if (next.sequences[sid]?.clips[cid]) {
          delete next.sequences[sid].clips[cid].effects[fxId];
          next.sequences[sid].clips[cid].effectOrder = next.sequences[sid].clips[cid].effectOrder.filter((id) => id !== fxId);
        }
      } else {
        const cm = p.match(/^\/sequences\/([^/]+)\/clips\/([^/]+)(?:\/(length|start))?$/);
        if (cm) {
          const [, sid, cid] = cm;
          if (beforeProj.sequences[sid]?.clips[cid] && next.sequences[sid]?.clips[cid]) {
            next.sequences[sid].clips[cid].length = beforeProj.sequences[sid].clips[cid].length;
            next.sequences[sid].clips[cid].start = beforeProj.sequences[sid].clips[cid].start;
          }
        }
      }
    }
    next.revision = h.revision + 1;
    const rc: Receipt = {
      timestamp: new Date().toISOString(),
      transactionId: `revert_${runId}_${next.revision}`,
      actor: 'human',
      status: apply ? 'committed' : 'valid',
      resultDigest: fakeHash(JSON.stringify(next)),
      previousRevision: h.revision,
      revision: apply ? next.revision : h.revision,
      paths: targetRec.paths,
      branchId: 'main',
    };
    if (apply) {
      list.push(next);
      this.history.get('main')!.unshift(rc);
    }
    return rc;
  }
  async mediaImport(mediaPath: string, assetId: string, _copy = true, branch = 'main') {
    const h = this.head(branch);
    const name = mediaPath.split('/').pop() || `${assetId}.mov`;
    const rc = await this.commit({
      apiVersion: h.schemaVersion,
      projectId: h.projectId,
      branchId: branch,
      baseRevision: h.revision,
      transactionId: `import_${assetId}_${h.revision}`,
      description: `Import ${name}`,
      operations: [
        {
          op: 'asset.add',
          assetId,
          asset: {
            name,
            uri: `media/${name}`,
            sha256: fakeHash(mediaPath + Date.now()),
            streams: {
              v: {
                kind: 'video',
                index: 0,
                timeBase: { n: 1, d: 24000 },
                duration: { n: 10, d: 1 },
                width: 1920,
                height: 1080,
                nominalFps: { n: 24000, d: 1001 },
                cadence: 'cfr',
                color: 'bt709/yuv/limited',
              },
            },
            provenance: { origin: 'import', parents: [] },
          },
        },
      ],
    });
    return { assetId, receipt: rc };
  }
  async waveformTiles(_assetId: string, _streamId: string, bins = 96): Promise<WaveformTile> {
    const peaks: number[] = [];
    const rms: number[] = [];
    for (let i = 0; i < bins; i++) {
      const t = (i / bins) * 16;
      const pause = (t > 5.2 && t < 6.0) || (t > 10.5 && t < 11.3);
      const pk = pause ? 0.03 : 0.25 + 0.65 * Math.abs(Math.sin(i * 0.42) * Math.cos(i * 0.17));
      peaks.push(Number(pk.toFixed(3)));
      rms.push(Number((pk * 0.68).toFixed(3)));
    }
    return { samplesPerBin: 8000, peaks, rms };
  }
  async audioSummary(_sequenceId: string, startFrame: number, endFrame: number): Promise<AudioAnalysis> {
    const fps = { n: 24000, d: 1001 };
    return {
      startSample: frameSample(startFrame, fps),
      endSample: frameSample(endFrame, fps),
      analysisVersion: 'ovp-bs1770-4/1.0',
      integratedLufs: -16.4,
      truePeakDbtp: -1.8,
      silence: [
        { startSample: 249600, endSample: 288000 },
        { startSample: 504000, endSample: 542400 },
      ],
      speech: [],
    };
  }
  async previewConfigure(mode: HostMode, _rect: ViewerRect): Promise<ViewerTelemetry> {
    return { hostMode: mode, currentGeneration: 1, presentedFrames: 1, droppedStaleFrames: 0, resizes: 1 };
  }
  async previewDetach() {}
  async previewRenderFrame(args: {
    sequenceId: string;
    frame: number;
    branch?: string;
    revision?: number;
    compareProposalId?: string | null;
  }): Promise<RenderedFramePayload> {
    const proj = await this.snapshot(args.branch ?? 'main', args.revision);
    const pngBase64 = this.renderCanvasBase64(proj, args.sequenceId, args.frame);
    let afterPngBase64: string | null = null;
    if (args.compareProposalId) {
      const rec = this.proposals.get(args.compareProposalId);
      if (rec) {
        try {
          const { next } = this.applyOps(proj, rec.tx);
          const at = conformFrame(args.frame, proj.sequences[args.sequenceId].fps, next.sequences[args.sequenceId].fps);
          afterPngBase64 = this.renderCanvasBase64(next, args.sequenceId, at);
        } catch {
          afterPngBase64 = null;
        }
      }
    }
    return {
      ...previewSize(proj.sequences[args.sequenceId]),
      frame: args.frame,
      revision: proj.revision,
      pngBase64,
      afterPngBase64,
      gpuDevice: 'Browser Preview (Metal in Tauri)',
      gpuMs: 1.4,
      zeroCopyFrames: 0,
      presentedNative: false,
      generation: args.frame + 1,
      warnings: [],
    };
  }
  async transportSet(playing: boolean, frame: number) {
    return { playing, positionSamples: frameSample(frame, { n: 24000, d: 1001 }) };
  }
  async exportPreflight(sequenceId: string, branch = 'main'): Promise<PreflightResult> {
    const h = this.head(branch);
    return {
      sequenceId,
      renderDigest: fakeHash(JSON.stringify(h.sequences[sequenceId])),
      totalFrames: 360,
      totalAudioSamples: frameSample(360, h.sequences[sequenceId].fps),
      hasAudio: true,
      verifiedAssets: Object.keys(h.assets),
      warnings: [],
    };
  }
  async renderExport(sequenceId: string, preset: DesktopExportPreset, outPath: string, branch = 'main'): Promise<ExportReport> {
    const h = this.head(branch);
    return {
      outputPath: outPath,
      preset,
      projectRevision: h.revision,
      renderDigest: fakeHash(JSON.stringify(h)),
      sequenceId,
      width: h.sequences[sequenceId].width,
      height: h.sequences[sequenceId].height,
      frames: 360,
      audioSamples: frameSample(360, h.sequences[sequenceId].fps),
      gpuDevice: 'Cross-Platform Linear Preview',
      verifiedDecodedFrames: 360,
      elapsedMs: 420,
    };
  }
  async interchangeExport(_sequenceId: string, format: 'otio' | 'fcpxml' | 'edl' | 'aaf', outPath: string) {
    return { outputPath: outPath, lossReport: { format, preservedClips: 3, losses: [] } };
  }
  async branchStageMerge(branchId: string, proposalId: string) {
    const edits = this.draftEdits.get(branchId) ?? [];
    if (!edits.length) throw Error('This cut has no edits to merge.');
    const head = this.head('main');
    if (head.revision !== edits[0].baseRevision) throw Error('The Original Cut changed. Use desktop Studio to review a rebase.');
    return this.proposalStageSimulated('human',proposalId,'run_' + proposalId, {
      ...edits[0], branchId:'main', transactionId:proposalId, description:'Merge an alternate cut',
      operations:edits.flatMap(edit => edit.operations),
    });
  }
  async pairingListGrants() {
    return structuredClone(this.grants);
  }
  async pairingCreateGrant(actor: string, ttlMinutes: number): Promise<Grant> {
    const g: Grant = {
      pairingId: `ovp_${Math.random().toString(16).slice(2, 18)}`,
      actor,
      projectId: 'film',
      allowedBranches: ['main', '*'],
      capabilities: ['read', 'compile', 'stage', 'branch_write', 'note_write', 'claim_write', 'preview_read', 'job_read'],
      expiresAt: new Date(Date.now() + ttlMinutes * 60_000).toISOString(),
      revoked: false,
    };
    this.grants.push(g);
    return structuredClone(g);
  }
  async pairingRevokeGrant(pairingId: string) {
    const found = this.grants.find((g) => g.pairingId === pairingId);
    if (found) found.revoked = true;
    return Boolean(found);
  }
  async onEvents(cb: (event: string, payload: unknown) => void): Promise<UnlistenFn> {
    this.listeners.push(cb);
    return () => {
      this.listeners = this.listeners.filter((l) => l !== cb);
    };
  }
}

export function createOvpClient(session?: number): OvpClient {
  return isTauriEnv() ? new TauriOvpClient(session) : new BrowserPreviewOvpClient();
}

// Browser-only workspace for Vite previews. Each tab owns a separate journal.
export function createPreviewProject(name: string, format: ProjectFormat): OvpClient {
  const project = buildInitialDemoProject();
  project.projectId = 'p_' + crypto.getRandomValues(new Uint32Array(3)).join('_');
  project.name = name;
  project.assets = {};
  Object.assign(project.sequences.main,format,{clips:{},markers:{},transitions:{}});
  return new BrowserPreviewOvpClient(project);
}
