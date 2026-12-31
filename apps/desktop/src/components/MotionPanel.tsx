import { useProjectInvoke } from '../projectIPC';
import { clipFrame, keyframes, sampleCurve, setKeyframe } from '../keyframes';
import { useEffect, useState } from 'react';
import type { Project, Transaction } from '../types';
import { ShaderStudioModal } from './ShaderStudio';
import './motion.css';

type Spec = { type: string; default: unknown; min?: number; max?: number; values?: string[] };
type Dictionary = Record<string, unknown>;
type Definition = { title: string; params: Record<string, Spec> };
type Report = { wordCount?: number; onGrid?:boolean; effects?: Record<string, Definition>; clipId?: string; warnings?: string[]; shots?: number; bpm?: number;
  missingLocalFrames?: number[]; findings?: Array<{start:number; detail:string}>; beats?: number[] };
type Props = {project: Project; branch: string; frame:number; selected:string|null; onSelect:(id:string)=>void;
  onSeek:(frame:number)=>void; commit:(description:string,ops:Dictionary[])=>Promise<boolean|undefined>;
  snap:string; setSnap:(value:string)=>void };
function Parameter({name,spec,value,frame,save,link,anchor}:{
  anchor:string;name:string;spec:Spec;value:unknown;frame:number;save:(value:unknown)=>void;link?:(source:string)=>void;
}) {
  const keys = keyframes(value);
  const current = sampleCurve(keys, frame) ?? value ?? spec.default;
  const display = typeof current==='object'?JSON.stringify(current):String(current);
  const [draft,setDraft]=useState(display);
  const [audio,setAudio]=useState(false);
  const [error,setError]=useState('');
  useEffect(()=>setDraft(display),[display]);
  function change(animated=false) {
    setError('');
    try {
      if (spec.type!=='number') {
        save(['points','cues'].includes(spec.type)? JSON.parse(draft):draft);
        return;
      }
      const n=Number(draft);
      if (!Number.isFinite(n)) throw Error('Enter a number');
      if (!animated && !keys.length) return save(n);
      save(setKeyframe(keys, frame, n));
    } catch { setError('Check the value and brackets.'); }
  }
  return <div className="motion-param" data-help={anchor} onContextMenu={e=>{if(link){e.preventDefault();setAudio(true)}}}>
    <span>{name}</span>
    {spec.values?<select aria-label={name} value={display} onChange={e=>save(e.target.value)}>
      {spec.values.map(v=><option key={v}>{v}</option>)}</select>:
      <input aria-label={name} type={spec.type==='number'?'number':'text'} step="any" min={spec.min} max={spec.max}
        value={draft} onChange={e=>setDraft(e.target.value)} onKeyDown={e=>{if(e.key==='Enter') change()}}/>}
    {!spec.values&&<button title="Apply value" onClick={()=>change()}>✓</button>}
    {spec.type==='number'&&<button title="Set keyframe at playhead" onClick={()=>change(true)}>{keys.length?'◆':'◇'}</button>}
    {link&&<button title="Link to audio" onClick={()=>setAudio(!audio)}>♫</button>}
    {audio&&link&&<select aria-label="Audio source" defaultValue="" onChange={e=>{link(e.target.value);setAudio(false)}}>
      <option value="" disabled>Link to…</option>{['kick','snare','hat','beat','rms','band'].map(s=><option key={s}>{s}</option>)}</select>}
    {error&&<span>{error}</span>}
  </div>;
}

export function MotionPanel({project,branch,frame,selected,onSelect,onSeek,commit,snap,setSnap}:Props) {
  const invoke = useProjectInvoke();
  const request = (branch:string, body:Dictionary) =>
    invoke<{report:Report; transaction?: Transaction}>('studio_request',{branch,body});
  const seq=project.sequences[project.mainSequenceId];
  const clip=selected?seq.clips[selected]:undefined;
  const [defs,setDefs]=useState<Record<string,Definition>>({});
  const [name,setName]=useState('');
  const [family,setFamily]=useState('OVP Manrope');
  const [size,setSize]=useState(72);
  const [color,setColor]=useState('#FFFFFFFF');
  const [replacement,setReplacement]=useState('');
  const text=clip?.source.kind==='text'?clip.source.text:'';
  useEffect(()=>setReplacement(text),[text,selected]);
  const [length,setLength]=useState(96);
  const [kind,setKind]=useState('badge');
  const [type,setType]=useState('motion.finish');
  const [source,setSource]=useState('');
  const [corners,setCorners]=useState('[[0.2,0.2],[0.8,0.2],[0.8,0.8],[0.2,0.8]]');
  const [stride,setStride]=useState(3);
  const [meter,setMeter]=useState(4);
  const [band,setBand]=useState(8);
  const [low,setLow]=useState(0);
  const [high,setHigh]=useState(1);
  const [busy,setBusy]=useState(false);
  const [shaderOpen,setShaderOpen]=useState(false);
  const [message,setMessage]=useState('');
  const [report,setReport]=useState<Report>({});
  useEffect(()=>{request(branch,{action:'catalog'}).then(v=>setDefs(v.report.effects??{})).catch(e=>setMessage(String(e)))},[branch]);
  async function run(action:string,args:Dictionary={}) {
    setBusy(true);setMessage('');
    try {
      const {report:r,transaction:tx}=await request(branch,{action,clipId:selected,...args});
      if(tx) {
        if(tx.baseRevision!==project.revision || tx.projectId!==project.projectId) throw Error('Project changed. Run again.');
        if(!await commit(tx.description,tx.operations)) throw Error('Could not apply edit. See the message above.');
        if(r.clipId) onSelect(r.clipId);
      }
      setReport(r);
      setMessage([r.bpm!==undefined?r.bpm.toFixed(1)+' BPM · '+r.beats?.length+' beats':
        r.findings?r.findings.length+' findings':r.wordCount?r.wordCount+(r.onGrid?' words timed to beats':' words spaced evenly'):r.shots?r.shots+' editable shots imported':tx?'Applied to timeline':'',
        ...(r.warnings??[]), r.missingLocalFrames?.length?'Check '+r.missingLocalFrames.length+' missed samples':''].join('\n'));
    } catch(e) {setMessage(String(e))} finally {setBusy(false)}
  }
  function layer(label:string,effects:Dictionary[],text?:string){void run('layer',{start:frame,length,name:label,effects,text,family,size,color})}
  async function files(list:FileList|null){
    try{
      const all=Array.from(list??[]);
      const read=async(n:string)=>{const f=all.find(f=>f.name===n);if(!f)throw Error('Choose both edl.json and song.json');return JSON.parse(await f.text())};
      await run('import',{edl:await read('edl.json'),song:await read('song.json')});
    }catch(e){setMessage(String(e))}
  }
  return <>
  <fieldset className="motion-panel" disabled={busy}>
    <output aria-live="polite">{busy?'Working…':message}</output>
    <h3>Music & review</h3>
    <div><button data-help="motion-analyze" onClick={()=>run('music')}>Analyze mix</button><button data-help="motion-mark" onClick={()=>run('markers',{meter})}>Mark beats</button>
      <input aria-label="Beats per bar" type="number" min={1} max={16} value={meter} onChange={e=>setMeter(+e.target.value)}/>/ bar</div>
    <div>Snap<select data-help="motion-snap" value={snap} onChange={e=>setSnap(e.target.value)}>{['Beats','Bars','Off'].map(k=><option key={k}>{k}</option>)}</select>
      <button data-help="motion-check" onClick={()=>run('qc',{start:frame,end:frame+240})}>Check next 240 frames</button></div>
    <div><button data-help="shaders" onClick={()=>setShaderOpen(true)}>Shader Studio</button></div>
    {report.findings?.map((f,i)=><button key={i} onClick={()=>onSeek(f.start)}>f{f.start} · {f.detail}</button>)}
    <details data-help="motion-edl"><summary>Import music video edit</summary>
      <p>Import source clips and the soundtrack first. Choose edl.json and song.json together on an empty timeline.</p>
      <input type="file" multiple accept=".json" onChange={e=>void files(e.target.files)}/>
    </details>
    <h3>New layer at playhead</h3>
    <div data-help="motion-duration">Duration<input type="number" value={length} min={1} onChange={e=>setLength(+e.target.value)}/>frames</div>
    <div data-help="motion-title"><input placeholder="Title or lyric" value={name} onChange={e=>setName(e.target.value)}/>
      <button disabled={!name} onClick={()=>layer(name,[{type:'motion.type'}],name)}>Add title</button></div>
    <div data-help="motion-font">Font<input value={family} onChange={e=>setFamily(e.target.value)}/>
      <button title="Use the font included with Studio on every platform" onClick={()=>setFamily('OVP Manrope')}>Use portable font</button></div>
    <div>Size<input type="number" value={size} onChange={e=>setSize(+e.target.value)}/>
      Ink<input aria-label="Text RGBA" value={color} onChange={e=>setColor(e.target.value)}/></div>
    <div data-help="motion-graphic"><select aria-label="Graphic" value={kind} onChange={e=>setKind(e.target.value)}>
      {defs['motion.graphic']?.params.kind.values?.map(k=><option key={k}>{k}</option>)}</select>
      <button onClick={()=>layer(kind,[{type:'motion.graphic',params:{kind}}])}>Add graphic</button></div>
    <div><button data-help="motion-background" onClick={()=>layer('Background',[{type:'motion.background'}])}>Background</button>
      <button data-help="motion-adjustment" onClick={()=>layer('Adjustment',[{type:'motion.adjustment'},{type:'motion.finish'}])}>Adjustment</button></div>
    {!clip||seq.tracks[clip.trackId].kind==='audio'?<><h3 data-help="vision-setup">Picture analysis</h3><p>Select a picture layer for effects and tracking.</p></>:<>
      <h3>{clip.name}</h3>
      {text&&<div><input data-help="motion-edit" value={replacement} onChange={e=>setReplacement(e.target.value)}/>
        <button data-help="motion-karaoke" title="Use marked beats, or space the words evenly" onClick={()=>run('karaoke')}>Time words to beats</button>
        <button disabled={!replacement} onClick={()=>run('title',{text:replacement})}>Update text</button>
        <button data-help="motion-font-apply" onClick={()=>run('title',{family,size,color})}>Use font settings</button></div>}
      <div data-help="motion-effects"><select aria-label="Effect" value={type} onChange={e=>setType(e.target.value)}>
        {Object.entries(defs).filter(([k])=>!['motion.link','motion.adjustment','motion.depth'].includes(k)).map(([k,v])=><option key={k} value={k}>{v.title}</option>)}</select>
        <button onClick={()=>run('effect',{type})}>Add effect</button></div>
      <details data-help="motion-link"><summary>Link to audio</summary>
        <p>Right-click a numeric control or choose ♫. Set the output range here first.</p>
        <div>Low<input type="number" step="any" value={low} onChange={e=>setLow(+e.target.value)}/>
          High<input type="number" step="any" value={high} onChange={e=>setHigh(+e.target.value)}/></div>
        <div>Band<input type="number" min={0} max={47} value={band} onChange={e=>setBand(+e.target.value)}/></div>
      </details>
      {clip.effectOrder.map(id=>{
        const fx=clip.effects[id],def=defs[fx.type];if(!def)return null;
        return <details key={selected+'_'+id}><summary>{def.title}</summary>
          <div><button data-help={'motion-toggle:'+id} onClick={()=>run('effect',{type:fx.type,effectId:id,enabled:!fx.enabled})}>{fx.enabled?'Disable':'Enable'}</button>
            <button onClick={()=>run('remove',{effectId:id})}>Remove</button></div>
          {Object.entries(def.params).filter(([k])=>!['maps','envelope'].includes(k)).map(([k,s])=>
            <Parameter anchor={'motion-row:'+id+':'+k} key={k} name={k} frame={clipFrame(frame, clip)} value={fx.params[k]} spec={s}
              save={value=>run('effect',{type:fx.type,effectId:id,params:{[k]:value}})}
              link={s.type==='number'&&fx.type!=='motion.link'?channel=>run('link',{target:id,param:k,source:channel,low:Math.max(low,s.min??low),high:Math.min(high,s.max??high),band}):undefined}/>)}
        </details>
      })}
      <h3 data-help="vision-setup">Picture analysis</h3>
      <div data-help="vision-sample">Sample every<input type="number" min={1} max={120} value={stride} onChange={e=>setStride(+e.target.value)}/>frames</div>
      <div data-help="vision-tools"><button onClick={()=>run('segment',{stride})}>Subject mask</button>
        <button onClick={()=>run('depth',{stride})}>Depth</button>
        <button onClick={()=>run(clip.source.kind==='text'?'avoid':'reframe',{stride})}>{clip.source.kind==='text'?'Avoid faces':'Follow face'}</button></div>
      <details data-help="vision-map"><summary>Use an imported map</summary>
        {Object.entries(project.assets).map(([assetId,v])=>{const streamId=Object.keys(v.streams).find(k=>v.streams[k].kind!=='audio');
          return streamId&&<div key={assetId}>{v.name}<button onClick={()=>run('segment',{assetId,streamId})}>Matte</button>
          <button onClick={()=>run('depth',{assetId,streamId})}>Depth</button></div>})}
      </details>
      <details data-help="vision-screen"><summary>Screen replacement</summary>
        <p>Select the replacement layer, then choose the screen footage. Enter corners clockwise from the upper left, 0 to 1.</p>
        <div><select aria-label="Screen footage" value={source} onChange={e=>setSource(e.target.value)}>
          <option value="">Underlying layers</option>{Object.entries(seq.clips).map(([key,c])=><option key={key} value={key}>{c.name}</option>)}</select></div>
        <div><input value={corners} onChange={e=>setCorners(e.target.value)}/>
          <button onClick={()=>{try{void run('track',{points:JSON.parse(corners),sourceClipId:source||undefined,stride:1})}catch{setMessage('Check the four [x,y] corners.')}}}>Track</button></div>
      </details>
    </>}
  </fieldset>
  {shaderOpen&&<ShaderStudioModal project={project} branch={branch} frame={frame} selected={selected} commit={commit} onSelect={onSelect} onClose={()=>setShaderOpen(false)}/>}</>;}
