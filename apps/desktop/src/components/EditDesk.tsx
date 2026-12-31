import { useImperativeHandle, type Ref, useEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { useProjectInvoke } from '../projectIPC';
import type { Project, Transaction, WireRational } from '../types';
import { messageFor, cutName } from '../projectFormat';
import { ProxyBatchPanel, useProxyBatch } from './ProxyBatchPanel';
import { PreviewRangePanel } from './PreviewRangePanel';
import { BusMixer } from './BusMixer';
import { commandFor } from '../shortcuts';
import { GroupPanel } from './GroupPanel';
import { SourceTranscript } from './SourceTranscript';
import { KeyboardPanel } from './KeyboardPanel';
import { CreativeTools,Curve,type KeyCopy } from './CreativeTools';
import type { PlaceTake } from '../voiceoverTakes';
import { VoiceoverPanel } from './VoiceoverPanel';
import { CaptionsPanel } from './CaptionsPanel';
import './motion.css';

type Body = Record<string,unknown>;
type EditPreview={summary:string;images:{label:string;frame:number;png?:string}[]};
export type MediaUse = {
  branchId:string; revision:number; sequenceName:string; sequenceId:string; main:boolean;
  trackName:string; trackKind:string; clipId:string; clipName:string; start:number; end:number;
  role:string; enabled:boolean; sourceStartSeconds?:number; sourceEndSeconds?:number;
};
type Props = {
  helpTab?: Ref<(tab: 'Media'|'Tools'|'Captions'|'Source')=>void>;
  revealUse:(use:MediaUse)=>void;
  directory:string;
  playing:boolean; play:()=>void;
  portrait:(follow:boolean)=>Promise<void>;
  project: Project; inFrame:number|null; out:number|null; branch: string; selected: string | null; selection: string[]; frame:number;
  refresh:()=>Promise<void>; seek:(n:number)=>void; pause:()=>void; commit:(tx:Transaction, select?:string)=>Promise<void>;
  children:(matches:(id:string)=>boolean,open:(id:string)=>void)=>ReactNode;
};
const seconds = (x:WireRational)=>x.n/x.d;

export function EditDesk({helpTab,revealUse,directory,playing,play,portrait,project,inFrame,out,branch,frame,selected,selection,refresh,seek,pause,commit,children}:Props) {
  const invoke = useProjectInvoke();
  const seq=project.sequences[project.mainSequenceId];
  const [tab,setTab]=useState('Media');
  const proxyBatch = useProxyBatch({project, branch}, tab === 'Tools');
  const [message,setMessage]=useState('');
  const [targetLufs,setTargetLufs]=useState(-18);
  const [maxGainDb,setMaxGainDb]=useState(9);
  const [busy,setBusy]=useState(false);
  const [query,setQuery]=useState('');
  const [filter,setFilter]=useState('All');
  const [keyCopy,setKeyCopy]=useState<KeyCopy>();
  const [copyRevision,setCopyRevision]=useState(0);
  const [copied,setCopied]=useState<string[]>([]);
  // Each explicit open can retry a failed preview, even at the same position.
  const [sourceRequest,setSourceRequest]=useState({asset:''});
  const {asset}=sourceRequest;
  const [usage,setUsage]=useState<{asset:string;revision:number;uses:MediaUse[]}>();
  const [visualMatches,found]=useState<{assetId:string;frame:number;score:number}[]>([]);
  useEffect(()=>found([]),[asset,project.revision]);
  const [at,setAt]=useState(0);
  const [image,setImage]=useState('');
  const [length,setLength]=useState(0);
  const [start,setStart]=useState(0), [end,setEnd]=useState(0);
  const [speed,setSpeed]=useState(0);
  const [media,setMedia]=useState('both');
  const [videoTrack,setVideo]=useState(''), [audioTrack,setAudio]=useState('');
  const [bin,setBin]=useState(''), [tags,setTags]=useState(''), [favorite,setFavorite]=useState('');
  const [amount,setAmount]=useState(1), [category,setCategory]=useState('all');
  const [label,setLabel]=useState(''), [kind,setKind]=useState('note'), [markerId,setMarker]=useState('');
  const [duration,setDuration]=useState(0), [find,setFind]=useState('');
  const [attack,setAttack]=useState(80),[release,setRelease]=useState(320);
  const [envelope,setEnvelope]=useState<{at:number;value:number}[]>([]);
  const [syncMethod,setSyncMethod]=useState('waveform');
  const [remixLength,setRemixLength]=useState(720);
  const [checkedFit,setCheckedFit]=useState('');
  const fitKey=JSON.stringify([directory,branch,project.revision,selected,remixLength]);
  const [refClap,setRefClap]=useState(0),[takeClap,setTakeClap]=useState(0);
  const [reference,setReference]=useState(''), [reduction,setReduction]=useState(12);
  const [sensitivity,setSensitivity]=useState(0.5), [strength,setStrength]=useState(0.65);
  const [cuts,setCuts]=useState<number[]>([]);
  const source=project.assets[asset];
  const info=source?.extensions?.['ovp.library'];
  const fps=seconds(seq.fps);
  const clip=selected ? seq.clips[selected] : undefined;
  const sound=useRef<HTMLAudioElement|null>(null);
  const generation=useRef(0);
  const current=useRef(true);
  const pending=useRef(false);
  const used=useMemo(()=>{
    const assets=new Set<string>();
    if(filter!=='Used'&&filter!=='Unused')return assets;
    for(const sequence of Object.values(project.sequences)){
      for(const c of Object.values(sequence.clips)){
        if(c.source.kind==='asset')assets.add(c.source.assetId);
        for(const fx of Object.values(c.effects)){
          if(['motion.mask','motion.depth'].includes(fx.type)&&typeof fx.params.assetId==='string')assets.add(fx.params.assetId);
        }
      }
      for(const {kind} of Object.values(sequence.transitions)){
        if(typeof kind==='object'&&'mask' in kind)assets.add(kind.mask.assetId);
      }
    }
    return assets;
  },[filter,project.sequences]);
  const ids=selection.length ? selection : selected ? [selected] : [];
  const targets=(type:string)=>seq.trackOrder.filter(t=>seq.tracks[t].kind===type&&!seq.tracks[t].locked);
  function matches(id:string){
    const item=project.assets[id], data=item.extensions?.['ovp.library'];
    if ((filter==='Used'&&!used.has(id))||(filter==='Unused'&&used.has(id))||(filter==='Favorites'&&!data?.favorites?.length)) return false;
    return [id,item.name,data?.bin,data?.tags,...(data?.favorites??[]).map(f=>f.label)].join(' ').toLowerCase().includes(query.trim().toLowerCase());
  }
  function stop(){
    ++generation.current;
    setSpeed(0);
    sound.current?.pause();
    sound.current=null;
  }
  function open(id:string,pos=0){
    const a=project.assets[id]; if(!a)return;
    pause();stop();setMessage('');
    if (asset === id) {
      // Matching is a seek, even after scrubbing or leaving the Source tab.
      setTab('Source');
      setAt(length ? Math.min(length - 1, pos) : pos);
      if (!length || (!image && media !== 'audio')) setSourceRequest({asset:id});
      return;
    }
    setImage('');
    const data=a.extensions?.['ovp.library'];
    const streams=Object.values(a.streams);
    const picture=streams.some(s=>s.kind!=='audio'), audio=streams.some(s=>s.kind==='audio');
    setMedia(picture&&audio?'both':audio?'audio':'video');
    setVideo(targets('video')[0]??'');setAudio(targets('audio')[0]??'');
    setBin(data?.bin??'');setTags(data?.tags??'');setFavorite('');
    setSourceRequest({asset:id});setAt(pos);setLength(0);setStart(0);setEnd(0);setTab('Source');
  }
  function go(next:string){stop();setTab(next);setMessage('')}
  useImperativeHandle(helpTab,()=>next=>{
    const target=next==='Source' && (!source || tab==='Media') ? 'Media' : next;
    if(tab!==target)go(target);
  });
  useEffect(()=>{current.current=true;return()=>{current.current=false;++generation.current;sound.current?.pause()}},[]);
  const scanId=useRef(0);
  useEffect(()=>{++scanId.current;setCuts([])},[selected,project.revision,branch,sensitivity]);
  useEffect(()=>{setReference('')},[selected,project.revision,branch]);
  const [previewEdits,setPreviewEdits]=useState(false);
  const [preview,setPreview]=useState<EditPreview>();
  const dialog=useRef<HTMLDialogElement>(null);
  const decision=useRef<((ok:boolean)=>void)|undefined>(undefined);
  useEffect(()=>{if(preview&&dialog.current&&!dialog.current.open)dialog.current.showModal()},[preview]);
  useEffect(()=>()=>decision.current?.(false),[]);
  useEffect(()=>setEnvelope([]),[selected,reference,project.revision,attack,release,reduction]);
  const ducking={voiceId:reference,reductionDb:reduction,attackMs:attack,releaseMs:release};
  const compile=(body:Body)=>invoke<{revision:number;report:Body;transaction?:Transaction;preview?:EditPreview}>('studio_request',{branch,body});
  async function request(body:Body):Promise<Body>{
    const review=previewEdits&&['sourceEdit','pasteAttributes','slip','roll','slide','closeGap','transition'].includes(String(body.action));
    const {revision,report,transaction,preview}=await compile(review?{...body,previewEdit:true}:body);
    if(!current.current || revision!==project.revision) throw Error('The cut changed. Try again.');
    if(transaction){
      if(preview){
        const confirmed=await new Promise<boolean>(resolve=>{decision.current=resolve;setPreview(preview)});
        if(!confirmed||!current.current)return {cancelled:true};
      }
      await commit(transaction,typeof report.clipId==='string'?report.clipId:undefined);
      return {...report,applied:true};
    }
    return report;
  }
  async function run(action:string,fields:Body={},done?:(r:Body)=>void){
    if(pending.current)return;
    pending.current=true;setBusy(true);setMessage('');
    try{
      const r=await request({action,clipId:selected,at:frame,...fields});
      if(!current.current||r.cancelled)return;
      setMessage(r.applied?'Applied to '+cutName(branch):'');
      done?.(r);
      if(Array.isArray(r.warnings)&&r.warnings.length)setMessage(m=>m+' · '+(r.warnings as string[]).join(' · '));
    }catch(e){setMessage(messageFor(e))}
    finally{pending.current=false;setBusy(false)}
  }
  const latest=useRef(at);latest.current=at;
  useEffect(()=>{
    if(tab!=='Source'||!asset)return;
    let closed=false,loading=false;
    let last=-1;
    const refresh=async()=>{
      if(closed||loading||last===latest.current)return;
      loading=true;last=latest.current;
      try{
        const {report:r}=await compile({action:'sourcePreview',assetId:asset,frame:last});
        if(closed)return;
        setImage(r.png?'data:image/png;base64,'+r.png:'');
        const n=Number(r.length);
        setLength(n);setEnd(e=>e?Math.min(n,e):n);setStart(f=>Math.min(f,n-1));setAt(f=>Math.min(f,n-1));
      }catch(e){if(!closed){stop();setMessage(messageFor(e))}}
      finally{loading=false}
    };
    void refresh();
    const timer=setInterval(refresh,65);
    return()=>{closed=true;clearInterval(timer)};
  },[tab,sourceRequest,branch,project.revision]);
  useEffect(()=>{
    if(!length||speed===0||tab!=='Source')return;
    const began=performance.now(),first=at;
    const timer=setInterval(()=>{
      const next=first+speed*Math.floor((performance.now()-began)*fps/1000);
      setAt(Math.max(0,Math.min(length-1,next)));
      if(next<0||next>=length)setSpeed(0);
    },50);
    return()=>clearInterval(timer);
  },[speed,fps,tab,length]);
  async function printOutput(kind:string,id=''){
    setMessage("Preparing output…");
    try {
      const r=await invoke<Body>('print_output',{branch,revision:project.revision,kind,id,at:frame});
      setMessage(kind==='still'?'Saved frame '+r.frame:'Saved '+r.samples+' samples at 48 kHz');
    }catch(e){setMessage(messageFor(e))}
  }
  async function listen(){
    stop();const id=generation.current;
    try{
      const {report}=await compile({action:'sourcePreview',assetId:asset,frame:at,listen:true});
      if(id!==generation.current||!report.wav)return;
      sound.current=new Audio('data:audio/wav;base64,'+report.wav);
      await sound.current.play();
    }catch(e){setMessage(messageFor(e))}
  }
  const placeTake: PlaceTake = async (wav, start, importedId, rememberAsset) => {
    // Import and placement are separate commits. Reuse the import on retry
    // unless the user has since undone or removed that asset.
    let assetId = importedId;
    let expected = project.revision;
    if (!assetId || !project.assets[assetId]) {
      const chunks:string[]=[];
      for(let i=0;i<wav.length;i+=16384)chunks.push(String.fromCharCode(...wav.subarray(i,i+16384)));
      const imported = await invoke<{assetId:string;receipt:{previousRevision:number;revision:number}}>(
        'voiceover_import', {branch, revision:expected, wav:btoa(chunks.join(''))});
      assetId = imported.assetId;
      rememberAsset(assetId);
      // Revisions are shared by all cuts. The next one need not be head + 1.
      if (imported.receipt.previousRevision !== expected) {
        if (current.current) await refresh().catch(() => {});
        throw Error('The timeline changed during import. The take is in Media.');
      }
      expected = imported.receipt.revision;
    }
    try {
      if (!current.current) throw Error('The cut changed.');
      const result = await compile({action:'voicePlace', assetId, at:start});
      if (!current.current || !result.transaction || result.revision !== expected) throw Error('The timeline changed.');
      await commit(result.transaction, String(result.report.clipId));
    } catch (error) {
      if (current.current) await refresh().catch(() => {});
      throw Error('The take is in Media. ' + messageFor(error));
    }
  };
  function place(mode:string){
    if (!length || !end) return;
    stop();
    void run('sourceEdit',{assetId:asset,media,mode,sourceIn:start,sourceOut:end,...(videoTrack?{videoTrack}:{}),...(audioTrack?{audioTrack}:{})});
  }
  function markIn(){setStart(at);if(end)setEnd(Math.max(end,at+1))}
  function markOut(){setEnd(at+1);setStart(Math.min(start,at))}
  function copy(){setCopyRevision(project.revision);setCopied(ids);setMessage(ids.length+' selected clips copied')}
  function match(){void run('matchFrame',{},r=>open(String(r.assetId),Number(r.frame)))}
  function editNote(id:string){
    const m=seq.markers[id];setMarker(id);setLabel(m?.label??'');setKind(m?.kind??'note');
    setDuration(m?.length??0);if(m)seek(m.frame);go('Tools');
  }
  const notes=Object.entries(seq.markers??{}).filter(([id])=>!id.startsWith('music_')).sort((a,b)=>a[1].frame-b[1].frame);
  useEffect(()=>{
    function key(e:KeyboardEvent){
      if(e.defaultPrevented||document.querySelector('dialog[open]')||e.altKey||(e.target as HTMLElement)?.closest?.('input,textarea,select,[contenteditable=true]'))return;
      const k=(e.metaKey||e.ctrlKey?e.key:commandFor(e.key)).toLowerCase();
      if(e.metaKey||e.ctrlKey){
        if(k==='c'&&ids.length)copy();
        else if(k==='v'&&copied.length)void run('pasteClips',{clipIds:copied,copyRevision});
        else if(k==='d'&&ids.length)void run('duplicate',{clipIds:ids});
        else return;
      }else if(k==='f'&&selected)match();
      else if(k==='m'){
        const existing=notes.find(([,m])=>m.frame===frame);
        if(existing)editNote(existing[0]);else {go('Tools');void run('marker',{label:'Note',kind:'note'})}
      }else if(tab==='Source'&&source){
        if(k==='i')markIn();else if(k==='o')markOut();
        else if(k==='j'||k==='k'||k==='l'||k===' '){stop();setSpeed(k==='j'?-1:k==='k'||(k===' '&&speed)?0:1)}
        else if(k===','||k==='.')place(k===','?'insert':'overwrite');
        else if(k==='arrowleft'||k==='arrowright'){
          stop();
          setAt(f => {
            const next = Math.max(0, f + (k === 'arrowleft' ? -1 : 1));
            return length ? Math.min(length - 1, next) : next;
          });
        }
        else return;
      }else return;
      e.preventDefault();e.stopPropagation();
    }
    window.addEventListener('keydown',key,true);return()=>window.removeEventListener('keydown',key,true);
  });
  const lane=(type:string,value:string,change:(s:string)=>void)=><div>{type}<select aria-label={type+' destination'} value={value} onChange={e=>change(e.target.value)}>
    {!targets(type).length&&<option value="">No unlocked track</option>}
    {targets(type).map(t=><option key={t} value={t}>{seq.tracks[t].name}</option>)}</select></div>;
  const av=source&&Object.values(source.streams).some(s=>s.kind==='audio')&&Object.values(source.streams).some(s=>s.kind!=='audio');
  return <>
    <div className="panel-header">{['Media','Tools','Captions'].map(t=><button key={t} className="tab-btn" type="button" aria-pressed={t===tab} onClick={()=>go(t)}>{t}</button>)}</div>
    <div data-guide-host="left"/>
    {tab==='Media'?<>
      <div data-help="media" className="motion-panel" style={{padding:'0 8px'}}><div><input type="search" value={query} placeholder="Find media, bins or tags" onChange={e=>setQuery(e.target.value)}/>
        <select data-help="media-filter" aria-label="Show media" value={filter} onChange={e=>setFilter(e.target.value)}>{['All','Used','Unused','Favorites'].map(f=><option key={f}>{f}</option>)}</select></div></div>
      {children(matches,open)}
    </>:<div className="panel-scroll">
      {tab==='Captions'?<CaptionsPanel revision={project.revision} frame={frame} request={request} seek={seek} save={(text,format)=>invoke<void>('save_sidecar',{text,format})}/>:null}
      <section className="motion-panel">
        <dialog ref={dialog} onClose={e=>{decision.current?.(e.currentTarget.returnValue==='apply');decision.current=undefined;setPreview(undefined);e.currentTarget.returnValue=''}}>
          <h3>Review edit</h3>
          <p>{preview?.summary}</p>
          <section style={{display:'grid',gridTemplateColumns:'1fr 1fr',gap:8}}>
            {preview?.images.map(({label,frame,png},i)=><section key={i}>
              <p>{label} · frame {frame}</p>
              {png?<img alt={label} src={'data:image/png;base64,'+png} style={{width:260,maxHeight:160,objectFit:'contain'}}/>:<p>Outside timeline</p>}
            </section>)}
          </section>
          <form method="dialog"><button value="cancel">Cancel</button><button value="apply">Apply edit</button></form>
        </dialog>
        {(tab==='Source'||tab==='Tools')&&<label data-help="source-preview"><input type="checkbox" checked={previewEdits} onChange={e=>setPreviewEdits(e.target.checked)}/> Preview edits before applying</label>}
        {message&&<p role="status">{message}</p>}
        {tab==='Source'&&source&&<>
          <button data-help="source" onClick={()=>go('Media')}>‹ Media</button>
          <h3>{source.name}</h3>
          <button data-help="source-usage" disabled={busy} onClick={()=>void run('clipUsage',{assetId:asset},r=>setUsage({asset,revision:project.revision,uses:r.uses as MediaUse[]}))}>Find clip usage</button>
          {usage?.asset===asset&&usage.revision===project.revision&&<div style={{maxHeight:200,overflowY:'auto'}}>
            <p>{usage.uses.length} uses across accessible cuts · end frame excluded</p>
            {usage.uses.map((u,i)=>{
              const label=[cutName(u.branchId),u.sequenceName,u.trackName,u.clipName,u.role+' '+u.start+'–'+u.end,...(u.sourceStartSeconds!=null&&u.sourceEndSeconds!=null?['source '+u.sourceStartSeconds.toFixed(3)+'–'+u.sourceEndSeconds.toFixed(3)+' s']:[]),...(u.enabled?[]:['disabled'])].join(' · ');
              return u.main?<button key={i} style={{whiteSpace:'normal',textAlign:'left'}} onClick={()=>{stop();pause();revealUse(u)}}>{label}</button>:<p key={i}>{label} · nested sequence</p>;
            })}
          </div>}
          {Object.values(source.streams).some(s=>s.kind!=='audio')&&<details data-help="source-similar">
            <summary>Find similar shots</summary>
            <p>Search by the colors and layout of this frame. Results open in Source.</p>
            <button disabled={busy} onClick={()=>{
              stop();found([]);
              void run('visualSearch',{assetId:asset,frame:at,samples:5},r=>{
                found(r.matches as typeof visualMatches);setMessage('Compared '+r.scanned+' takes');
              });
            }}>{busy?'Comparing…':'Compare frame '+at}</button>
            {visualMatches.map(m=><div key={m.assetId}><button onClick={()=>open(m.assetId,m.frame)}>
              {Math.round(m.score*100)}% · {project.assets[m.assetId]?.name} · f{m.frame}
            </button></div>)}
          </details>}
          <SourceTranscript key={asset} asset={asset??''} request={request} mark={(a,b)=>{
            if(a>=length){setMessage('That line is beyond the end of the take.');return}
            stop();setAt(a);setStart(a);setEnd(Math.min(length,b));
          }}/>
          {image&&<img alt="Source monitor" width="100%" src={image}/>}
          <div>Frame {at} / {length || '…'} · {length ? end-start : '…'} selected</div>
          <div><input data-help="source-frame" aria-label="Source playhead" type="range" value={at} min={0} max={length ? length-1 : Math.max(1,at)} disabled={!length} onChange={e=>{stop();setAt(+e.target.value)}}/></div>
          <div><button onClick={()=>{stop();setSpeed(-1)}}>J ◀</button><button onClick={stop}>K ■</button><button onClick={()=>{stop();setSpeed(1)}}>L ▶</button>
            {media!=='video'&&<button onClick={()=>void listen()}>Listen 5s</button>}</div>
          <div data-help="source-marks"><button onClick={markIn}>I · In {start}</button><button onClick={markOut}>O · Out {end ? end-1 : '…'}</button>
            <button onClick={()=>{setStart(0);setEnd(length)}}>Reset</button></div>
          <div data-help="source-lanes">
            {av&&<div><select value={media} onChange={e=>setMedia(e.target.value)} aria-label="Source streams">
              <option value="both">Linked video and audio</option><option value="video">Video only</option><option value="audio">Audio only</option></select></div>}
            {media!=='audio'&&lane('video',videoTrack,setVideo)}
            {media!=='video'&&lane('audio',audioTrack,setAudio)}
          </div>
          <p>{length ? end-start : '…'} frames at f{frame}. Insert shifts the target tracks. Overwrite covers this range. Replace keeps the selected clip’s length.</p>
          <div data-help="source-place">{['Insert','Overwrite','Replace'].map(mode=><button key={mode} disabled={busy||!length||!end||(!selected&&mode==='Replace')} onClick={()=>place(mode.toLowerCase())}>{mode}</button>)}</div>
          <h3>Organize</h3>
          <div data-help="source-organize"><input placeholder="Bin" value={bin} onChange={e=>setBin(e.target.value)}/><input placeholder="Tags" value={tags} onChange={e=>setTags(e.target.value)}/></div>
          <div data-help="source-favorite"><input placeholder="Favorite name (optional)" value={favorite} onChange={e=>setFavorite(e.target.value)}/>
          <button onClick={()=>void run('organize',{assetId:asset,bin,tags,favorite,sourceIn:start,sourceOut:end},()=>setFavorite(''))}>Save</button></div>
          {info?.favorites?.map(f=><div key={f.label}><button onClick={()=>{stop();const n=Math.round(seconds(f.start)*fps);setStart(n);setEnd(Math.round(seconds(f.end)*fps));setAt(n)}}>★ {f.label}</button>
            <button aria-label={'Remove '+f.label} onClick={()=>void run('organize',{assetId:asset,removeFavorite:f.label})}>×</button></div>)}
        </>}
        {tab==='Tools'&&<>
          <PreviewRangePanel branch={branch} revision={project.revision} start={inFrame} out={out}/>
          <h3>{clip?.name??'Select a clip on the timeline'}</h3>
          <div data-help="copy-clip"><button disabled={!ids.length} onClick={copy}>Copy</button>
            <button disabled={!copied.length} onClick={()=>void run('pasteClips',{clipIds:copied,copyRevision})}>Paste here</button>
            <button disabled={!ids.length} onClick={()=>void run('duplicate',{clipIds:ids})}>Duplicate</button></div>
          <div data-help="copy-effects"><select aria-label="Attributes" value={category} onChange={e=>setCategory(e.target.value)}>{['all','color','audio','transform'].map(x=><option key={x}>{x}</option>)}</select>
            <button disabled={!copied.length||!ids.length} onClick={()=>void run('pasteAttributes',{fromClipId:copied[0],copyRevision,clipIds:ids,category,linked:false})}>Paste attributes</button></div>
          {clip&&<>
            <div data-help="group"><button onClick={()=>void run('compound',{clipIds:ids})}>Group picture</button>
              {clip.source.kind==='sequence'&&<button onClick={()=>void run('unpack')}>Unpack</button>}</div>
            {selected&&clip.source.kind==='sequence'&&<GroupPanel key={selected+'/'+clip.source.sequenceId} project={project} id={selected} child={clip.source.sequenceId} amount={amount} run={run}/>}
            <div><button onClick={match}>Match frame · F</button><button data-help="close-gap" onClick={()=>void run('closeGap')}>Close previous gap</button></div>
            <div data-help="edit-amount">Frames <input aria-label="Trim by frames" type="number" step={1} value={amount} onChange={e=>setAmount(+e.target.value)}/></div>
            <div>{['slip','roll','slide'].map(a=><button key={a} data-help={'edit-'+a} disabled={!amount} onClick={()=>void run(a,{delta:amount})}>{a}</button>)}</div>
            {seq.tracks[clip.trackId].kind==='audio'?<>
              <div data-help="clean">Audition 5s {['Original','Clean'].map(label=><button key={label} onClick={()=>{
                stop();const ticket=generation.current;
                void run('voicePreview',{clean:label==='Clean'},r=>{
                  if(ticket!==generation.current||!r.wav)return;
                  sound.current=new Audio('data:audio/wav;base64,'+r.wav);
                  void sound.current.play().catch(e=>setMessage(messageFor(e)));
                })
              }}>{label}</button>)}<button onClick={stop}>Stop</button></div>
              <button data-help="clean-save" onClick={()=>void printOutput('clean',selected??'')}>Save cleaned voice WAV…</button>
              <p>Isolate this clip, cut below 80 Hz, match −16 LUFS and limit peaks to −1 dB.</p>
              {clip.source.kind==='asset'&&<details data-help="level"><summary>Dynamic loudness</summary>
                <p>Even out quiet and loud passages before your gain and fades. Up to 10 minutes per clip.</p>
                <label>Target {targetLufs} LUFS<input type="range" min={-36} max={-10} value={targetLufs} onChange={e=>setTargetLufs(+e.target.value)}/></label>
                <label>Max gain {maxGainDb} dB<input type="range" min={1} max={18} value={maxGainDb} onChange={e=>setMaxGainDb(+e.target.value)}/></label>
                <div><button data-help="level-check" disabled={busy} onClick={()=>void run('levelAudio',{targetLufs,maxGainDb},r=>
                  setMessage('Gain '+Number(r.minDb).toFixed(1)+' to '+Number(r.maxDb).toFixed(1)+' dB'))}>Check gain</button>
                  <button data-help="level-apply" disabled={busy} onClick={()=>void run('levelAudio',{targetLufs,maxGainDb,apply:true})}>{clip.effects.ovp_level?'Update leveling':'Apply leveling'}</button>
                  {clip.effects.ovp_level&&<button disabled={busy} onClick={()=>void run('levelAudio',{remove:true,apply:true})}>Remove leveling</button>}
                </div>
              </details>}
              <details data-help="remix"><summary>Fit music to length</summary>
                <p>Keep the intro and ending. Join similar beats with editable crossfades.</p>
                <label>Target frames<input type="number" min="1" step="1" value={remixLength}
                  onChange={e=>setRemixLength(Number(e.target.value))}/></label>
                <div><button data-help="remix-check" disabled={busy || !Number.isSafeInteger(remixLength) || remixLength<=0}
                  onClick={()=>void run('remixMusic',{length:remixLength},r=>{
                    setMessage(String(r.actualFrames)+' frames · '+String(r.joins)+' joins');
                    setCheckedFit(Number(r.joins)>0?fitKey:'');
                  })}>Check fit</button>
                  <button data-help="remix-apply" disabled={busy || checkedFit!==fitKey}
                    onClick={()=>void run('remixMusic',{length:remixLength,apply:true})}>Apply fit</button>
                </div>
              </details>
              <h3>Voice or reference track</h3>
              <div><select data-help="reference" aria-label="Reference" value={reference} onChange={e=>setReference(e.target.value)}><option value="">Choose another clip</option>
                {Object.entries(seq.clips).filter(([id,c])=>id!==selected&&seq.tracks[c.trackId].kind==='audio').map(([id,c])=><option value={id} key={id}>{c.name} · {id}</option>)}</select></div>
              <label>Sync by <select data-help="sync-method" value={syncMethod} onChange={e=>{setSyncMethod(e.target.value);setMessage('')}}>
                <option value="waveform">Waveform</option><option value="timecode">Timecode</option>
              </select></label>
              <div data-help="sync-check"><button disabled={!reference||busy} onClick={()=>void run('syncAudio',{referenceId:reference,method:syncMethod},r=>{
                const details=['Shift '+(Number(r.shiftSamples)/48).toFixed(1)+' ms'];
                if(typeof r.confidence==='number')details.push(Math.round(r.confidence*100)+'% match');
                if(typeof r.endResidualSamples==='number')details.push('end '+(r.endResidualSamples/48).toFixed(1)+' ms');
                setMessage(details.join(' · '));
              })}>Check sync</button>
              <button disabled={!reference||busy} onClick={()=>void run('syncAudio',{referenceId:reference,method:syncMethod,apply:true})}>Align</button></div>
              <details data-help="sync-hand"><summary>Align by hand</summary>
                <p>Enter the clap time from the start of each audio clip.</p>
                <div>Reference ms<input aria-label="Reference clap ms" type="number" min={0} value={refClap} onChange={e=>setRefClap(+e.target.value)}/></div>
                <div>Take ms<input aria-label="Take clap ms" type="number" min={0} value={takeClap} onChange={e=>setTakeClap(+e.target.value)}/></div>
                <button disabled={!reference} onClick={()=>void run('syncAudio',{referenceId:reference,referenceClap:Math.round(refClap*48),takeClap:Math.round(takeClap*48),apply:true})}>Align claps</button>
              </details>
              <div>Attack ms<input type="number" min={1} max={5000} value={attack} onChange={e=>setAttack(+e.target.value)}/>
                Release ms<input type="number" min={1} max={10000} value={release} onChange={e=>setRelease(+e.target.value)}/></div>
              <button data-help="duck-preview" disabled={!reference} onClick={()=>void run('duckMusic',{...ducking,apply:false},r=>setEnvelope(r.curve as {at:number;value:number}[]))}>Preview gain curve</button>
              {envelope.length>1&&<Curve keys={envelope}/>}
              <div><input data-help="duck-amount" type="range" aria-label="Reduction in dB" min={1} max={24} value={reduction} onChange={e=>setReduction(+e.target.value)}/>
                <button data-help="duck-apply" disabled={!reference} onClick={()=>void run('duckMusic',ducking)}>Duck by {reduction} dB</button></div>
            </>:clip.source.kind==='asset'&&<>
              <div data-help="retime">Retimed frames
                <button onClick={()=>void run('interpolation',{mode:'sample'})}>Sample</button>
                <button onClick={()=>void run('interpolation',{mode:'blend'})}>Blend</button>
                <button title="Estimate motion on CPU. Inspect fast motion and occlusions." onClick={()=>void run('interpolation',{mode:'flow'})}>Optical flow</button>
              </div>
              <h3>Scene detection</h3>
              <div data-help="scenes">Sensitivity<input aria-label="Sensitivity" type="range" min={0} max={1} step={0.01} value={sensitivity} onChange={e=>{setSensitivity(+e.target.value);setCuts([])}}/></div>
              <button data-help="scenes-find" disabled={busy} onClick={()=>{
                const scan=scanId.current;
                void run('detectScenes',{sensitivity},r=>{
                  if (scan!==scanId.current) return;
                  const n=r.cuts as number[];
                  setCuts(n);setMessage(n.length+' possible cuts');
                });
              }}>Find cuts</button>
              {!!cuts.length&&<SceneDecisions cuts={cuts} seek={seek} busy={busy}
                apply={(splitFrames,markerFrames)=>void run('detectScenes',{sensitivity,apply:'review',splitFrames,markerFrames})}/>}
              <div><input data-help="stabilize" type="range" aria-label="Strength" min={0.01} max={1} step={0.01} value={strength} onChange={e=>setStrength(+e.target.value)}/>
                <button data-help="stabilize-apply" onClick={()=>void run('stabilize',{strength},r=>setMessage('Crop '+r.cropPercent+'%'))}>Stabilize {Math.round(strength*100)}%</button></div>
            </>}
          </>}
          <KeyboardPanel/>
          <details data-help="proxies"><summary>Batch proxies</summary><ProxyBatchPanel batch={proxyBatch}/></details>
          <CreativeTools clipboard={keyCopy} setClipboard={setKeyCopy} playing={playing} play={play} pause={pause} branch={branch} portrait={portrait} project={project} out={out} selected={selected} frame={frame} run={run} status={setMessage}/>
          <details data-help="voiceover"><summary>Voiceover</summary><VoiceoverPanel scope={JSON.stringify([directory,project.projectId,branch,project.mainSequenceId])} frame={frame} branch={branch} revision={project.revision} onTake={placeTake}/></details>
          <details data-help="mixer"><summary>Mixer and delivery</summary>
            {seq.trackOrder.map(tid=>{
              const t=seq.tracks[tid];
              return t.mix&&<section key={tid+':'+project.revision}>
                <h3>{t.name}</h3>
                <div><button onClick={()=>void run('mixTrack',{trackId:tid,enabled:!t.enabled})}>{t.enabled?'Mute':'Unmute'}</button>
                  <button title="Mute other tracks. Undo to restore the previous mix." onClick={()=>void run('mixTrack',{trackId:tid,solo:true})}>Solo</button>
                  <button onClick={()=>void printOutput('track',tid)}>Track WAV…</button></div>
                <div>Gain · dB <input type="number" aria-label={t.name+' gain'} step={0.5} min={-96} max={24} defaultValue={t.mix.gainDb} onBlur={e=>{
                  if(e.target.checkValidity()&&+e.target.value!==t.mix?.gainDb)void run('mixTrack',{trackId:tid,gainDb:+e.target.value})
                }}/></div>
                <div>Pan <input type="number" aria-label={t.name+' pan'} step={0.05} min={-1} max={1} defaultValue={t.mix.pan} onBlur={e=>{
                  if(e.target.checkValidity()&&+e.target.value!==t.mix?.pan)void run('mixTrack',{trackId:tid,pan:+e.target.value})
                }}/></div>
              </section>
            })}
            <BusMixer revision={project.revision} seq={seq} run={run} save={printOutput}/>
            <div><button onClick={()=>void printOutput('mix')}>Full mix WAV…</button>
            <button data-help="still" onClick={()=>void printOutput('still')}>Still PNG…</button></div>
            <p>Mix and track files start at zero and run to the final picture boundary.</p>
          </details>
          <h3>Markers</h3>
          <div><input data-help="marker" value={label} placeholder="Marker name" onChange={e=>setLabel(e.target.value)}/>
            <select data-help="marker-kind" aria-label="Marker type" value={kind} onChange={e=>setKind(e.target.value)}>{['note','scene','chapter'].map(x=><option key={x}>{x}</option>)}</select></div>
          <div data-help="marker-save">Duration<input aria-label="Marker length" type="number" min={0} value={duration} onChange={e=>setDuration(+e.target.value)}/>
            <button disabled={!label.trim() || (!!markerId && !seq.markers[markerId])}
              onClick={()=>void run('marker',{label,kind,length:duration,markerId,
                at:markerId ? seq.markers[markerId].frame : frame},()=>editNote(''))}>{markerId?'Update':'Add at playhead'}</button>
            {markerId&&<button onClick={()=>editNote('')}>Cancel edit</button>}</div>
          <div><input data-help="marker-search" type="search" placeholder="Find a note or chapter" value={find} onChange={e=>setFind(e.target.value)}/></div>
          {notes.filter(([,m])=>m.label.toLowerCase().includes(find.toLowerCase())).map(([id,m])=><div key={id}><button onClick={()=>seek(m.frame)}>f{m.frame} · {m.label}</button>
            <button onClick={()=>void run('resolveNote',{markerId:id,resolved:!m.label.startsWith('[resolved] ')})}>{m.label.startsWith('[resolved] ')?'Reopen':'Resolve'}</button>
            <button onClick={()=>editNote(id)}>Edit</button><button aria-label={'Delete '+m.label} onClick={()=>void run('marker',{markerId:id,remove:true},()=>editNote(''))}>×</button></div>)}
        </>}
      </section>
    </div>}
  </>;
}


function SceneDecisions({cuts,seek,busy,apply}:{
  cuts:number[]; seek:(frame:number)=>void; busy:boolean;
  apply:(splits:number[],markers:number[])=>void;
}) {
  const [actions,setActions]=useState<Record<number,string>>({});
  const splits=cuts.filter(n=>actions[n]==='Split');
  const markers=cuts.filter(n=>actions[n]==='Mark');
  const count=splits.length+markers.length;
  const choices=['Skip','Mark','Split'];
  return <fieldset disabled={busy} style={{minWidth:0}}>
    <legend>Review boundaries</legend>
    Set all {choices.map(action=><button key={action} onClick={()=>
      setActions(Object.fromEntries(cuts.map(n=>[n,action])))}>{action}</button>)}
    <section style={{maxHeight:178,overflowY:'auto'}}>
      {cuts.map(n=><div key={n} style={{display:'flex',justifyContent:'space-between'}}>
        <button onClick={()=>seek(n)}>Frame {n}</button>
        <select aria-label={'Action at frame '+n} value={actions[n]??'Skip'}
          onChange={e=>setActions({...actions,[n]:e.target.value})}>
          {choices.map(action=><option key={action}>{action}</option>)}
        </select>
      </div>)}
    </section>
    {count>450&&<p>Choose up to 450 boundaries.</p>}
    <button disabled={!count||count>450} onClick={()=>apply(splits,markers)}>
      Apply {splits.length} splits and {markers.length} markers
    </button>
  </fieldset>;
}
