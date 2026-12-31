import { useState } from 'react';
import type { Project } from '../types';
import { cutName, defaultFormat, displayRate, formatIssue, h264Advice, hasEdits, messageFor, rates, sameRate, sizes, type ProjectFormat } from '../projectFormat';
import { NativeModal } from './Dialogs';

interface SettingsProps {
  project?: Project;
  branch?: string;
  onClose: () => void;
  onApply: (format: ProjectFormat, name: string) => Promise<void>;
}

export function ProjectSettings({project, branch, onClose, onApply}: SettingsProps) {
  const seq = project?.sequences[project.mainSequenceId];
  const [original] = useState(seq ?? defaultFormat);
  const [revision] = useState(project?.revision);
  const [format, setFormat] = useState<ProjectFormat>(() => ({width: original.width, height: original.height, fps: original.fps}));
  const [name, setName] = useState('Untitled');
  const [failure, setFailure] = useState('');
  const [busy, setBusy] = useState(false);
  const preset = sizes.findIndex(([,w,h]) => format.width === w && format.height === h);
  const rateList = rates.some(r => sameRate(r,original.fps)) ? rates : [original.fps, ...rates];
  const changedRate = !sameRate(original.fps,format.fps);
  const conform = !!seq && hasEdits(seq) && changedRate;
  const unchanged = !!seq && !changedRate && original.width === format.width && original.height === format.height;
  const restricted = project && (revision !== project.revision
    ? 'This cut changed. Reopen Project Settings to use the latest edit.' : formatIssue(original,project));
  const issue = restricted || formatIssue(format) || (!project && (!name.trim() || /[\\/]/.test(name)) ? 'Enter a project name without slashes.' : '');
  const advice = !issue && h264Advice(format);
  function update(patch: Partial<ProjectFormat>) {
    setFailure('');
    setFormat({...format, ...patch});
  }
  return <NativeModal open onClose={onClose} title={project ? 'Project Settings' : 'New Project'} busy={busy}>
    {project && <div data-guide-host="settings"/>}
    <form onSubmit={async e => {
      e.preventDefault();
      if (issue || unchanged || busy) return;
      setBusy(true);
      try { await onApply(format,name.trim()); }
      catch (error) { setFailure(messageFor(error)); }
      finally { setBusy(false); }
    }}>
      <div className="dialog-body settings-body">
        {project ? <strong className="cut-caption">{project.name} &nbsp;/&nbsp; {cutName(branch ?? 'main')}</strong> :
          <label>Project name<input aria-label="Project name" className="text-input" autoFocus required value={name}
            onFocus={e => e.currentTarget.select()} onChange={e => setName(e.target.value)}/></label>}
        <fieldset disabled={!!restricted || busy} data-format-blocked={!!restricted}>
          <label>Resolution<select data-help="format-size" aria-label="Resolution" className="select-input" value={preset} onChange={e => {
            const [,width,height] = sizes[Number(e.target.value)];
            update({width,height});
          }}>
            <option disabled value={-1}>Custom</option>
            {sizes.map(([label,w,h],i) => <option value={i} key={label}>{label} · {w} × {h}</option>)}
          </select></label>
          <div data-help="format-canvas" className="settings-size"><span>Canvas size</span>
            <input className="text-input" type="number" aria-label="Width in pixels" min="16" max="16384" value={format.width || ''}
              onChange={e => update({width:Number(e.target.value)})}/>
            <span>×</span>
            <input className="text-input" type="number" aria-label="Height in pixels" min="16" max="16384" value={format.height || ''}
              onChange={e => update({height:Number(e.target.value)})}/>
            <span>px</span>
            <button type="button" className="btn btn-sm" aria-label="Swap width and height" title="Swap width and height"
              onClick={() => update({width:format.height,height:format.width})}>⇄</button>
          </div>
          <label>Frame rate<select data-help="format-rate" aria-label="Frame rate" className="select-input" value={rateList.findIndex(r => sameRate(format.fps,r))}
            onChange={e => update({fps:rateList[Number(e.target.value)]})}>
            {rateList.map((r,i) => <option key={i} value={i}>{displayRate(r)}{r.d === 1 ? '' : ' ('+r.n+'/'+r.d+')'}</option>)}
          </select></label>
        </fieldset>
        {advice && <p className="format-warning" role="status">{advice}</p>}
        <small>Audio · 48 kHz &nbsp; / &nbsp; {project?.blendSpace === 'display' ? 'Display' : 'Linear'} blending</small>
        {issue || failure ? <p role="alert">{issue || failure}</p> : conform ?
          <p className="format-warning">Studio will move picture edits, markers and keyframes to the nearest frame. Audio stays at the same sample positions. If an edit won’t fit, nothing changes.</p>
          : project && <p>Changes apply to this cut. Source files and other cuts stay untouched.</p>}
      </div>
      <div className="dialog-footer">
        <button className="btn" disabled={busy} type="button" onClick={onClose}>Cancel</button>
        <button data-help="format-apply" disabled={!!issue || unchanged || busy} className="btn btn-primary" type="submit">
          {project ? conform ? 'Conform & Apply' : 'Apply Settings' : 'Create Project…'}
        </button>
      </div>
    </form>
  </NativeModal>;
}
