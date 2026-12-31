export interface WireRational {
  n: number;
  d: number;
}

export interface VideoStream {
  kind: 'video';
  index: number;
  timeBase: WireRational;
  duration: WireRational;
  width: number;
  height: number;
  nominalFps: WireRational;
  cadence: 'cfr' | 'vfr';
  color: string;
  startOffset?: WireRational;
}

export interface AudioStream {
  kind: 'audio';
  index: number;
  timeBase: WireRational;
  duration: WireRational;
  sampleRate: number;
  channels: number;
  layout: string;
  startOffset?: WireRational;
  sampleCount?: number;
}

export interface StillStream {
  kind: 'still';
  width: number;
  height: number;
  color: string;
}

export type Stream = VideoStream | AudioStream | StillStream;

export interface Provenance {
  origin: 'import' | 'generated' | 'proxy' | 'derived';
  parents: string[];
  recipeHash?: string;
  provider?: string;
  model?: string;
  take?: number;
}

export interface Asset {
  extensions?: {
    "ovp.probe"?: { assumedColor?: boolean };
    "ovp.library"?: { bin?: string; tags?: string; favorites?: Array<{label: string; start: WireRational; end: WireRational}> };
  };
  name: string;
  uri: string;
  sha256: string;
  streams: Record<string, Stream>;
  provenance: Provenance;
  reel?: string;
  sourceTimecode?: string;
  fingerprint?: string;
}

export interface TrackMix {
  gainDb: number;
  pan: number;
}

export interface Track {
  name: string;
  kind: 'video' | 'audio';
  locked: boolean;
  enabled: boolean;
  mix?: TrackMix;
}

export interface Effect {
  type: string;
  version: string;
  enabled: boolean;
  packageHash?: string;
  params: Record<string, unknown>;
}

export interface ClipFades {
  head?: number;
  tail?: number;
}

export type ClipSource =
  | { kind: 'generator' }
  | { kind: 'text'; text: string; styleId: string }
  | { kind: 'asset'; assetId: string; streamId: string }
  | { kind: 'placeholder'; brief: string }
  | { kind: 'sequence'; sequenceId: string };

export interface Clip {
  name: string;
  trackId: string;
  source: ClipSource;
  start: number;
  length: number;
  sourceIn: WireRational;
  speed: WireRational;
  enabled: boolean;
  effects: Record<string, Effect>;
  effectOrder: string[];
  linkGroup?: string;
  fades?: ClipFades;
}

export interface TransitionMask {
  assetId: string;
  streamId: string;
  softness: number;
  direction: 'normal' | 'mirrorX' | 'mirrorY' | 'rotate180';
  invert: boolean;
  reverse: boolean;
}

export interface Transition {
  kind: 'dissolve' | 'equalPower' | { mask: TransitionMask } | { spatial: 'dip'|'wipe'|'push'|'zoom' } | { envelope: { id: string; version: 1; weights: number[] } };
  left: string;
  right: string;
  before: number;
  after: number;
}

export interface Sequence {
  name: string;
  fps: WireRational;
  width: number;
  height: number;
  trackOrder: string[];
  tracks: Record<string, Track>;
  clips: Record<string, Clip>;
  markers: Record<string, { frame: number; label: string; length: number; kind: string }>;
  transitions: Record<string, Transition>;
  extensions?: Record<string, Record<string, unknown>>;
}

export interface Project {
  format: 'ovp';
  schemaVersion: string;
  projectId: string;
  revision: number;
  name: string;
  blendSpace: 'linear' | 'display';
  audioRate: number;
  color: { mode: 'sdr'; working: string; view: 'rec709-bt1886' | 'srgb' } | { mode: 'ocio'; config: string };
  mainSequenceId: string;
  assets: Record<string, Asset>;
  sequences: Record<string, Sequence>;
  styles: Record<string, unknown>;
  requiredFeatures: string[];
}

export interface InspectResponse {
  storageRequired?: boolean;
  offlineAssets?: string[];
  warning?: string;
  projectId: string;
  branchId: string;
  revision: number;
  name: string;
  mainSequenceId: string;
  sequenceIds: string[];
  missingFeatures: string[];
  branches: string[];
  authorizedProfile: string;
}

export interface OpenProjectResponse {
  projectSession?: number;
  demo?: boolean;
  projectDir: string;
  project: Project;
  inspect: InspectResponse;
}

export type Operation = Record<string, unknown>;

export interface Transaction {
  apiVersion: string;
  projectId: string;
  branchId: string;
  baseRevision: number;
  transactionId: string;
  description: string;
  operations: Operation[];
}

export interface Receipt {
  timestamp: string;
  pathCount?: number;
  transactionId: string;
  actor: string;
  status: 'committed' | 'valid' | 'unchanged';
  resultDigest: string;
  previousRevision: number;
  revision: number;
  paths: string[];
  rebasedFrom?: number;
  runId?: string;
  approvedBy?: string;
  branchId?: string;
}

export interface Proposal {
  projectId: string;
  branchId: string;
  proposalId: string;
  runId: string;
  author: string;
  baseRevision: number;
  status: 'pending' | 'accepted' | 'rejected';
  transactionDigest: string;
  reviewer?: string;
  reason?: string;
  receipt?: Receipt;
}

export interface ReviewResult {
  proposalId: string;
  expectedRevision: number;
  requestDigest: string;
  author: string;
  runId: string;
  reviewDigest: string;
  resultDigest?: string;
  paths?: string[];
  pathCount?: number;
  conflict?: string;
  warnings?: string[];
}

export interface DiffEntry {
  op: 'add' | 'remove' | 'replace';
  path: string;
  before?: unknown;
  after?: unknown;
}

export interface BranchCompare {
  projectId: string;
  branchId: string;
  targetBranchId: string;
  baseRevision: number;
  branchHeadRevision: number;
  targetHeadRevision: number;
  pathCount: number;
  summary: string[];
  changes: { path: string; before: unknown[]; after: unknown[] }[];
}

export interface InspectorControlSpec {
  min: number;
  max: number;
  default: number;
  step: number;
  unit: string;
}

export interface InspectorEffectSpec {
  version: string;
  target: 'video' | 'audio';
  controls: Record<string, InspectorControlSpec>;
}

export type InspectorRegistry = Record<string, InspectorEffectSpec>;

export interface WaveformTile {
  samplesPerBin: number;
  peaks: number[];
  rms: number[];
}

export interface AudioAnalysis {
  startSample: number;
  endSample: number;
  analysisVersion: string;
  integratedLufs: number | null;
  truePeakDbtp: number | null;
  silence: Array<{ startSample: number; endSample: number }>;
  speech: Array<{ startSample: number; endSample: number; confidence?: number }>;
  missingReason?: string;
}

export interface RenderedFramePayload {
  width: number;
  height: number;
  frame: number;
  revision: number;
  frameHandle?: string | null;
  afterHandle?: string | null;
  pngBase64?: string;
  afterPngBase64?: string | null;
  gpuDevice: string;
  gpuMs: number;
  renderMs?: number;
  decoders?: string[];
  zeroCopyFrames: number;
  presentedNative: boolean;
  generation: number;
  warnings: string[];
}

export interface PreflightResult {
  sequenceId: string;
  renderDigest: string;
  totalFrames: number;
  totalAudioSamples: number;
  hasAudio: boolean;
  verifiedAssets: string[];
  warnings: string[];
}

export interface ExportReport {
  outputPath: string;
  preset: 'lossless-png-mov' | 'prores-mezzanine' | 'master-sdr' | 'review-720' | 'share-1080' | 'master-hdr-pq10' | 'master-hdr-hlg10';
  projectRevision: number;
  renderDigest: string;
  sequenceId: string;
  width: number;
  height: number;
  frames: number;
  audioSamples: number;
  gpuDevice: string;
  verifiedDecodedFrames: number;
  elapsedMs: number;
}

export type AgentAccessMode = 'supervised' | 'trusted' | 'autonomous';

export interface AgentAccess {
  mode: AgentAccessMode;
  mediaFolder?: string | null;
  untilRevoked: boolean;
}

export interface Grant {
  pairingId: string;
  pending?: boolean;
  challenge?: string;
  actor: string;
  projectId: string;
  allowedBranches: string[];
  capabilities: string[];
  expiresAt: string;
  revoked: boolean;
  access?: AgentAccess;
}

export type HostMode = 'underlay' | 'front-child' | 'detached' | 'offscreen-layer';

export interface ViewerRect {
  x: number;
  y: number;
  width: number;
  height: number;
  scale: number;
  visible: boolean;
}

export interface ViewerTelemetry {
  hostMode: HostMode;
  currentGeneration: number;
  presentedFrames: number;
  droppedStaleFrames: number;
  resizes: number;
}
