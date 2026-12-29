import type { DesktopExportPreset } from './api';

export type AudioOutput={kind:'mix'|'track'|'bus'|'musicEffects';id:string;label:string};
export type Delivery = { audio?:AudioOutput; path:string; preset:DesktopExportPreset; branch:string; sequenceId:string; revision?:number; range?:[number,number]; state:'queued'|'running'|'failed'|'verified'; detail?:string; restored?:boolean };

export function queueKey(projectId:string, directory:string) {
  return 'ovp.deliveries.v1.'+JSON.stringify([directory, projectId]);
}

function destinationKey(path: string) {
  const windows = /^[a-z]:[\\/]|^\\\\/i.test(path);
  const absolute = windows ? path.replaceAll('\\','/').toLowerCase() : path;
  const parts: string[] = [];
  for (const segment of absolute.split('/')) {
    if (!segment || segment === '.') continue;
    if (segment === '..') parts.pop();
    else parts.push(segment);
  }
  return parts.join('/');
}

// The render loop outlives its React snapshot. Reserve a restored path as
// soon as it is chosen so the following prompt sees the updated destination.
export function deliveryDestinations(jobs: Delivery[]) {
  const used = new Set(jobs.map(j=>destinationKey(j.path)));
  return (path:string, replacing?:string) => {
    const key = destinationKey(path);
    const old = replacing === undefined ? undefined : destinationKey(replacing);
    if (key !== old && used.has(key)) throw Error('Another delivery uses that destination. Choose a different file.');
    if (old !== undefined) used.delete(old);
    used.add(key);
  };
}

export function restoreQueue(data:string|null):Delivery[] {
  if(!data) return [];
  const values:unknown=JSON.parse(data);
  if(!Array.isArray(values)) throw Error('Invalid saved delivery queue');
  const paths=new Set<string>();
  return values.map(job=>{
    if (!job || typeof job.path!=='string' || !job.path || paths.has(destinationKey(job.path)) ||
        !['lossless-png-mov','prores-mezzanine','master-sdr','review-720','share-1080','master-hdr-pq10','master-hdr-hlg10'].includes(job.preset) ||
        typeof job.branch!=='string' || !job.branch || typeof job.sequenceId!=='string' || !job.sequenceId ||
        !Number.isSafeInteger(job.revision) || job.revision<0 ||
        !['queued','running','failed','verified'].includes(job.state) ||
        (job.audio!==undefined && (!job.audio || !['mix','track','bus','musicEffects'].includes(job.audio.kind) ||
          typeof job.audio.id!=='string'||typeof job.audio.label!=='string'||job.range!==undefined)) ||
        (job.detail!==undefined && typeof job.detail!=='string') ||
        (job.range!==undefined && (!Array.isArray(job.range)||job.range.length!==2||
          !job.range.every(Number.isSafeInteger)||job.range[0]<0||job.range[1]<=job.range[0])))
      throw Error('Invalid saved delivery. Check the project before adding jobs.');
    paths.add(destinationKey(job.path));
    return {...job,restored:true,...(job.state==='running'?{state:'failed',detail:'Interrupted. Check output and retry.'}:{})};
  });
}
