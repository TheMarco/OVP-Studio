import { AngleGrid } from './AngleGrid';
import { LookPanel } from './LookPanel';
import { useState } from 'react';
import type { Project } from '../types';
import { useProjectInvoke } from '../projectIPC';

type Body = Record<string,unknown>;
type Props = {
  playing:boolean; play:()=>void; pause:()=>void;
  portrait:(follow:boolean)=>Promise<void>;
  branch:string; project:Project; frame:number; out:number|null; selected:string|null;
  run:(action:string,fields?:Body,done?:(r:Body)=>void)=>Promise<void>;
  status:(text:string)=>void;
};

type Point = {at:number;value:number};
export function Curve({keys}:{keys:Point[]}) {
  const lo=Math.min(...keys.map(k=>k.value)), hi=Math.max(...keys.map(k=>k.value));
  const points=keys.map(k=>[4+(k.at-keys[0].at)*212/(keys[keys.length-1].at-keys[0].at||1),52-(k.value-lo)*48/(hi-lo||1)]);
  return <svg viewBox="0 0 220 56" width="100%" role="img" aria-label="Value over time">
    <polyline points={points.map(p=>p.join(',')).join(' ')} stroke="#2cddbb" fill="none" strokeWidth="1.5"/>
    {points.map(([x,y],i)=><circle key={i} cx={x} cy={y} fill="currentColor" r="1.6"/>)}
  </svg>;
}

export function CreativeTools({playing,play,pause,portrait,branch,project,frame,out,selected,run,status}:Props){
  const invoke=useProjectInvoke();
  const seq=project.sequences[project.mainSequenceId];
  const clip=selected?seq.clips[selected]:undefined;
  const [text,setText]=useState(''),[brand,setBrand]=useState('#14cfb0');
  const [preset,setPreset]=useState('lowerThird'),[duration,setDuration]=useState(96);
  const [curve,setCurve]=useState('both');
  const [track,setTrack]=useState(''),[sources,setSources]=useState<string[]>([]);
  const [every,setEvery]=useState(4),[search,setSearch]=useState('');
  const [allowStale,setStale]=useState(false);
  const [follow,setFollow]=useState(false),[creating,setCreating]=useState(false);
  const [transition,setTransition]=useState('dissolve');
  const [length,setLength]=useState(()=>Number(localStorage.getItem('ovp.transitionLength'))||12);
  const [format,setFormat]=useState('otio');
  const [loss,setLoss]=useState<{revision:number;format:string;text:string}>();
  const hasOut=out!==null&&out>=frame;
  const range=hasOut?{end:out+1}:{};
  function save(action:string,format:string){
    void run(action,{},r=>void invoke('save_sidecar',{text:r.text,format})
      .then(()=>status('Saved '+format.toUpperCase())).catch(e=>status(String(e))));
  }
  return <>
    <LookPanel frame={frame} start={clip?.start} revision={project.revision} selected={selected} run={run}/>
    <details><summary>Transitions</summary>
      <p>Select the shot before a cut. Both shots need extra source frames.</p>
      <div><select aria-label="Transition" value={transition} onChange={e=>setTransition(e.target.value)}>
        {['dissolve','dip','wipe','push','zoom'].map(k=><option key={k}>{k}</option>)}
      </select>
      <input aria-label="Transition frames" type="number" min={2} max={600} value={length} onChange={e=>setLength(+e.target.value)}/> frames</div>
      <p>Needs {Math.ceil(length/2)} more frames after the outgoing shot and {Math.floor(length/2)} before the next.</p>
      <button disabled={!clip||length<2||length>600} onClick={()=>void run('transition',{kind:transition,length},r=>{localStorage.setItem('ovp.transitionLength',String(length));status('Transition at frame '+r.cut)})}>Apply at end of shot</button>
    </details>
    <details><summary>Portrait cut</summary>
      <p>Make a 1080 × 1920 alternate. Existing transforms stay editable. Check titles against safe guides.</p>
      <label><input type="checkbox" checked={follow} onChange={e=>setFollow(e.target.checked)}/> Follow faces with local Vision when available</label>
      <div><button disabled={creating||Object.values(seq.tracks).some(t=>t.locked)} onClick={()=>{setCreating(true);void portrait(follow).finally(()=>setCreating(false))}}>{creating?'Creating portrait…':'Create portrait alternate'}</button></div>
      {Object.values(seq.tracks).some(t=>t.locked)&&<p>Unlock all tracks to change resolution.</p>}
    </details>
    <details><summary>Check interchange</summary>
      <div><select aria-label="Interchange format" value={format} onChange={e=>setFormat(e.target.value)}>
        {['otio','fcpxml','edl','aaf'].map(k=><option key={k} value={k}>{k==='aaf'?'AAF manifest':k.toUpperCase()}</option>)}
      </select><button onClick={()=>void run('interchangeCheck',{format},r=>setLoss({revision:project.revision,format,text:[r.clips+' clips · '+r.transitions+' transitions · '+r.issues+' issues',...Object.entries(r.counts as Record<string,number>).map(([k,n])=>n+' × '+k)].join('\n')}))}>Preview losses</button></div>
      {loss?.revision===project.revision&&loss.format===format&&<p style={{whiteSpace:'pre-wrap'}}>{loss.text}</p>}
      <p>Send a reference movie and a subtitle sidecar when the receiving editor cannot reproduce the cut.</p>
    </details>
    <details><summary>Titles and animation</summary>
      <div><select value={preset} aria-label="Title template" onChange={e=>setPreset(e.target.value)}>
        <option value="lowerThird">Lower third</option><option value="intro">Intro</option><option value="endCard">End card</option>
      </select><input type="color" aria-label="Brand color" value={brand} onChange={e=>setBrand(e.target.value)}/></div>
      <div><input value={text} placeholder="Title" onChange={e=>setText(e.target.value)}/></div>
      <div><input aria-label="Duration" type="number" value={duration} min={1} max={3600} onChange={e=>setDuration(+e.target.value)}/> frames
      <button disabled={!text.trim()} onClick={()=>void run('template',{text,brand,preset,start:frame,end:frame+duration})}>Add title</button></div>
      <p>Save a title, generator or still with its effects. To reuse it, enter replacement text or select a still on the timeline.</p>
      <button disabled={!clip} onClick={()=>save('exportTemplate','json')}>Save layer…</button>
      <div>Load layer<input type="file" accept=".json" onChange={e=>{
        const file=e.target.files?.[0];e.target.value='';
        if(!file)return;
        if(file.size>16777216){status('Choose a layer preset under 16 MB.');return}
        void file.text().then(raw=>run('importTemplate',{text:raw,label:text,assetId:clip?.source.kind==='asset'?clip.source.assetId:undefined})).catch(e=>status(String(e)));
      }}/></div>
      {clip&&<>
        <div>Easing <select aria-label="Easing" value={curve} onChange={e=>setCurve(e.target.value)}>
          <option value="both">Ease both</option><option value="in">Ease in</option><option value="out">Ease out</option><option value="linear">Linear</option></select></div>
        <p>Add two keyframes to a control. Apply easing to bake the curve into editable keys.</p>
        {Object.entries(clip.effects).flatMap(([effectId,fx])=>Object.entries(fx.params).map(([param,v])=>{
          const keys=(v as {keys?:Point[]} | null)?.keys;
          return Array.isArray(keys)&&keys.length>1&&typeof keys[0].at==='number'&&typeof keys[0].value==='number'?<div key={effectId+'/'+param}>
            <Curve keys={keys}/><button onClick={()=>void run('ease',{effectId,param,curve})}>Apply to {effectId} · {param}</button></div>:null;
        }))}
      </>}
    </details>
    <details><summary>Beat edit and camera angles</summary>
      <div><select aria-label="Picture track" value={track} onChange={e=>setTrack(e.target.value)}>
        <option value="">Choose picture track</option>
        {seq.trackOrder.filter(t=>seq.tracks[t].kind==='video'&&!seq.tracks[t].locked).map(t=><option key={t} value={t}>{seq.tracks[t].name}</option>)}
      </select></div>
      <p>Check shots in playback order. Beat edits prefer favorite ranges and leave sound alone.</p>
      <div><input type="search" value={search} onChange={e=>setSearch(e.target.value)} placeholder="Find shots"/></div>
      {Object.entries(project.assets).filter(([,a])=>Object.values(a.streams).some(s=>s.kind!=='audio')&&a.name.toLowerCase().includes(search.toLowerCase())).map(([id,a])=>
        <div key={id}><label><input type="checkbox" checked={sources.includes(id)} onChange={e=>setSources(e.target.checked?[...sources,id]:sources.filter(s=>s!==id))}/> {a.name}</label></div>)}
      <div>Cut every <input type="number" aria-label="Beat spacing" value={every} min={1} max={64} onChange={e=>setEvery(+e.target.value)}/> beats</div>
      <button disabled={!track||!sources.length} onClick={()=>void run('beatCut',{videoTrack:track,assetIds:sources,every,...range})}>Build on an empty picture range</button>
      <AngleGrid playing={playing} play={play} pause={pause} branch={branch} project={project} frame={frame} out={out} track={track} ids={sources} run={run}/>
      <p>Or use a zero-offset shot from the playhead through Out.</p>
      <div>{sources.slice(0,4).map(id=><button key={id} disabled={!track||!hasOut} onClick={()=>void run('angleCut',{videoTrack:track,assetId:id,...range})}>Use {project.assets[id]?.name}</button>)}</div>
    </details>
    <details><summary>Share review notes</summary>
      <div><button onClick={()=>save('reviewExport','json')}>Export notes</button><button onClick={()=>save('exportChapters','txt')}>Export chapters</button></div>
      <label><input type="checkbox" checked={allowStale} onChange={e=>setStale(e.target.checked)}/> Allow a different revision</label>
      <div>Import notes<input type="file" accept=".json" onChange={e=>{
        const file=e.target.files?.[0];e.target.value='';
        if(!file)return;
        if(file.size>16777216){status('Choose a review file under 16 MB.');return}
        void file.text().then(text=>run('reviewImport',{text,allowStale},r=>status(r.added+' added · '+r.skipped+' unchanged'))).catch(e=>status(String(e)));
      }}/></div>
    </details>
  </>;
}
