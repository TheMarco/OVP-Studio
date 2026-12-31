import { useEffect,useRef,useState } from 'react';
import { useProjectInvoke } from '../projectIPC';
import type { Project } from '../types';

type Props={
  playing:boolean; play:()=>void; pause:()=>void;
  project:Project;branch:string;frame:number;out:number|null;ids:string[];track:string;
  run:(action:string,fields:Record<string,unknown>)=>Promise<void>;
};
export function AngleGrid({playing,play,pause,project,branch,frame,out,ids,track,run}:Props){
  const invoke=useProjectInvoke();
  const [offsets,setOffsets]=useState<Record<string,number>>({});
  const [armed,arm]=useState(false);
  const [images,show]=useState<Record<string,string>>({});
  const panel=useRef<HTMLDetailsElement>(null);
  const [open,toggle]=useState(false);
  const cameras=ids.slice(0,4);
  const setup=JSON.stringify([cameras,offsets,track,project.revision,branch]);
  const latest=useRef(frame);
  latest.current=frame;
  const [loaded,setLoaded]=useState<number>();
  type Choice={at:number;assetId:string;sourceIn:number};
  const [take,record]=useState<Choice[]>([]);
  const [end,finish]=useState<number>();
  const active=take.length>0&&end===undefined;
  const [warning,warn]=useState('');
  const choose=(id:string)=>({at:frame,assetId:id,sourceIn:frame+(offsets[id]??0)});
  useEffect(()=>{record([]);finish(undefined);show({});setLoaded(undefined);warn('')},[setup]);
  useEffect(()=>{
    if(!open||!cameras.length)return;
    let closed=false,previous=-1,timer:number;
    const refresh=async()=>{
      const at=latest.current;
      if(previous!==at){
        previous=at;
        const angles=cameras.map(assetId=>({assetId,frame:at+(offsets[assetId]??0)}));
        try{
          const response=await invoke<{report:{images:Record<string,string>}}>('studio_request',{branch,body:{action:'cameraGrid',angles}});
          if(!closed){show(response.report.images);setLoaded(at)}
        }catch{
          if(!closed){show({});setLoaded(at)}
        }
      }
      if(!closed)timer=window.setTimeout(refresh,50);
    };
    void refresh();
    return ()=>{closed=true;clearTimeout(timer)};
  },[setup,open]);
  function stop(){
    pause();
    const stopFrame=Math.min(out??frame,frame);
    if(stopFrame<take[take.length-1].at){warn('Playhead moved back. Discard or return to the recorded range.');return}
    finish(stopFrame+1);
  }
  useEffect(()=>{if(active&&((out!==null&&frame>=out)||!playing))stop()},[active,playing,frame,out]);
  const allowed=(id:string)=>!!track&&end===undefined&&(active||(out!==null&&out>=frame&&loaded===frame))&&!!images[id]&&choose(id).sourceIn>=0;
  function cut(id:string){
    if(!allowed(id))return;
    if(active){
      const last=take[take.length-1];
      if(frame<last.at||take.length>=500){warn('Stop the pass before seeking or recording more changes.');return}
      if(last.assetId!==id)record(prev=>[...prev.filter(c=>c.at!==frame),choose(id)]);
    }else if(out!==null)void run('angleCut',{...choose(id),videoTrack:track,end:out+1});
  }
  useEffect(()=>{
    if((!armed&&!active)||!open)return;
    const key=(e:KeyboardEvent)=>{
      if(!panel.current?.getClientRects().length||e.ctrlKey||e.metaKey||e.altKey||e.repeat||e.defaultPrevented||document.querySelector('dialog[open]')||(e.target as HTMLElement)?.closest?.('input,textarea,select,[contenteditable=true]'))return;
      const id=cameras[Number(e.key)-1];
      if(id&&allowed(id)){e.preventDefault();cut(id)}
    };
    window.addEventListener('keydown',key);
    return()=>window.removeEventListener('keydown',key);
  });
  return <details data-help="camera-grid" ref={panel} onToggle={e=>{toggle(e.currentTarget.open);if(!e.currentTarget.open&&active)stop()}}><summary>Compare cameras at the playhead</summary>
    <p>Select up to four takes above. Enter each source offset in frames. Mark Out, then switch pictures through Out. Sound stays in place.</p>
    {!take.length?<button disabled={!track||playing||cameras.length<2||loaded!==frame||!images[cameras[0]]||(out!==null&&out<=frame)}
      onClick={()=>{record([choose(cameras[0])]);play()}}>Record switches from camera 1</button>:<>
      <p>{take.length} shots · camera {cameras.indexOf(take[take.length-1].assetId)+1} · {active?'Switch with 1–4':'Ready to apply'}</p>
      {active?<button onClick={stop}>Stop pass</button>:<button onClick={()=>void run('angleTake',{videoTrack:track,at:take[0].at,end,switches:take})}>Apply switches</button>}
      <button onClick={()=>{if(active)pause();record([]);finish(undefined);warn('')}}>Discard</button>
      {!active && <details>
        <summary>Review switches</summary>
        <p>Change a camera without moving the cut. If a take ends early, the existing picture or gap stays in place until the next switch.</p>
        {take.map(shot => <label key={shot.at}>Frame {shot.at}
          <select value={shot.assetId} onChange={e => {
            const assetId = e.target.value;
            const sourceIn = shot.at + (offsets[assetId] ?? 0);
            record(list => list.map(c => c.at === shot.at ? {...c,assetId,sourceIn} : c));
          }}>
            {cameras.map(id => <option key={id} value={id} disabled={shot.at + (offsets[id] ?? 0) < 0}>
              {project.assets[id].name}
            </option>)}
          </select>
        </label>)}
      </details>}
    </>}
    {warning&&<p>{warning}</p>}
    <label><input type="checkbox" checked={armed} onChange={e=>arm(e.target.checked)}/> Enable 1–4 for camera cuts</label>
    <section style={{display:'grid',gridTemplateColumns:'repeat(2,minmax(0,1fr))',gap:8}}>
      {cameras.map((id,i)=><section key={id} style={{outline:take.at(-1)?.assetId===id?"2px solid #21dfba":undefined}}>
        {loaded===undefined?<p>Loading…</p>:images[id]?<img width="100%" src={'data:image/png;base64,'+images[id]} alt={project.assets[id]?.name}/>:<p>Outside take or offline</p>}
        <div>Offset<input type="number" disabled={take.length>0} aria-label={'Offset '+(i+1)} value={offsets[id]??0} onChange={e=>setOffsets({...offsets,[id]:+e.target.value})}/></div>
        <button disabled={!allowed(id)} onClick={()=>cut(id)}>{i+1} · {project.assets[id]?.name}</button>
      </section>)}
    </section>
  </details>
}
