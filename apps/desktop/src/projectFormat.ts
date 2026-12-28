import type { Project, Sequence, WireRational } from './types';
import { conformFrame } from './timecode';

// Keep these portable names in sync with macOS CutName.swift. Simple existing
// wire IDs are unchanged. A dash represents a space only in an encoded name.
const prefix = 'cut__';
export function cutId(name: string) {
  if (!name.startsWith(prefix) && /^[A-Za-z][A-Za-z0-9_-]*$/.test(name)) return name;
  return prefix + Array.from(new TextEncoder().encode(name), (byte) => {
    if (byte === 32) return '-';
    const c = String.fromCharCode(byte);
    return /[A-Za-z0-9]/.test(c) ? c : '_' + byte.toString(16).padStart(2, '0');
  }).join('');
}
export function cutName(id: string) {
  if (id === 'main') return 'Original Cut';
  if (!id.startsWith(prefix)) return id;
  try {
    const name = decodeURIComponent(id.slice(prefix.length).replaceAll('-', ' ').replaceAll('_', '%'));
    return name && !/[\x00-\x1f\x7f-\x9f]/.test(name) && cutId(name) === id ? name : id;
  } catch { return id; }
}
export function cutIssue(name: string, existing: string[]) {
  if (!name) return 'Enter a cut name.';
  if (cutId(name).length > 80) return 'Use a shorter name for this cut.';
  if (name.toLowerCase() === 'main' || existing.some(k => cutName(k).toLowerCase() === name.toLowerCase()))
    return 'This project already has a cut with that name.';
  return '';
}

export type ProjectFormat = Pick<Sequence, 'width' | 'height' | 'fps'>;
export function h264Advice({width,height}: Pick<ProjectFormat,'width' | 'height'>) {
  return width % 2 || height % 2
    ? 'H.264 needs even pixel dimensions. Choose ProRes or Lossless PNG-in-MOV to keep this size.'
    : '';
}
export const defaultFormat: ProjectFormat = {width: 1920, height: 1080, fps: {n: 24000, d: 1001}};
export const sizes = [
  ['HD',1280,720], ['Full HD',1920,1080], ['Ultra HD',3840,2160], ['DCI 4K',4096,2160],
  ['Vertical HD',1080,1920], ['Vertical 4K',2160,3840], ['Square',1080,1080], ['Portrait',1080,1350],
] as const;
export const rates = [[24000,1001],[24,1],[25,1],[30000,1001],[30,1],[48000,1001],
  [48,1],[50,1],[60000,1001],[60,1],[100,1],[120000,1001],[120,1]].map(([n,d]) => ({n,d}));
export const sameRate = (a: WireRational, b: WireRational) => a.n === b.n && a.d === b.d;
export function displayRate(rate: WireRational) {
  return rate.d === 1 ? rate.n + ' fps' : (rate.n / rate.d).toFixed(3) + ' fps';
}
export const hasEdits = (s: Sequence) => [s.clips, s.transitions, s.markers].some(v => Object.keys(v).length > 0);
export function formatIssue(format: ProjectFormat, project?: Project) {
  if (project) {
    const seq = project.sequences[project.mainSequenceId];
    if (!project.schemaVersion.startsWith('5.')) return 'Changing project settings requires a V5 project.';
    if (Object.values(seq.tracks).some(t => t.locked)) return 'Unlock all tracks before changing settings.';
    if (Object.values(project.sequences).some(s => Object.values(s.clips).some(c =>
      c.source.kind === 'sequence' && c.source.sequenceId === project.mainSequenceId)))
      return 'This timeline is used inside another sequence. Remove those references before changing settings.';
  }
  if (![format.width,format.height].every(v => Number.isInteger(v) && v >= 16 && v <= 16384))
    return 'Enter a width and height between 16 and 16,384 pixels.';
  if (![format.fps.n,format.fps.d].every(v => Number.isSafeInteger(v) && v > 0)) return 'Choose a frame rate.';
  return '';
}
export function formatOperation(project: Project, format: ProjectFormat) {
  const sequenceId = project.mainSequenceId;
  return {op: hasEdits(project.sequences[sequenceId]) ? 'sequence.conform' : 'sequence.settings',
    sequenceId, width: format.width, height: format.height, fps: format.fps};
}

export function messageFor(error: unknown) {
  try { return String(JSON.parse(String(error)).message ?? error); }
  catch { return error instanceof Error ? error.message : String(error); }
}

// The Vite preview uses a generated practice sequence. Real project files
// always use the checked rational conversion in ovp-domain.
export function applyPreviewFormat(project:Project, seq:Sequence, op:Record<string,any>) {
  const invalid = formatIssue({width:op.width,height:op.height,fps:op.fps},project);
  if (invalid) throw Error(invalid);
  if (op.op === 'sequence.settings' && hasEdits(seq)) throw Error('This edit needs frame rate conversion.');
  const frame = (at:number) => conformFrame(at, seq.fps, op.fps);
  const span = (start:number,n:number) => {
    const length = frame(start+n)-frame(start);
    if (n > 0 && !length) throw Error('An edit would be shorter than one frame.');
    return length;
  };
  for (const t of Object.values(seq.transitions)) {
    const right = seq.clips[t.right];
    if (seq.tracks[right.trackId].kind === 'audio') continue;
    t.before = span(right.start-t.before,t.before);
    t.after = span(right.start,t.after);
  }
  for (const clip of Object.values(seq.clips)) {
    if (seq.tracks[clip.trackId].kind === 'audio') continue;
    if (clip.fades?.head) clip.fades.head = span(clip.start,clip.fades.head);
    if (clip.fades?.tail) clip.fades.tail = span(clip.start+clip.length-clip.fades.tail,clip.fades.tail);
    for (const fx of Object.values(clip.effects)) for (const v of Object.values(fx.params)) {
      if (typeof v === 'object' && v && 'keys' in v && Array.isArray(v.keys))
        for (const key of v.keys) key.at = frame(clip.start + key.at) - frame(clip.start);
    }
    clip.length = span(clip.start,clip.length);
    clip.start = frame(clip.start);
  }
  for (const marker of Object.values(seq.markers)) {
    marker.length = span(marker.frame,marker.length);
    marker.frame = frame(marker.frame);
  }
  seq.width = op.width;
  seq.height = op.height;
  seq.fps = op.fps;
}
