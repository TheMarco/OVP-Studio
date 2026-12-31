import {useState} from 'react';
import type {Project} from '../types';

export function GroupPanel({project,id,child,amount,run}:{
  project:Project;id:string;child:string;amount:number;
  run:(name:string,body:Record<string,unknown>)=>Promise<void>
}){
  const seq=project.sequences[child];
  const instances=Object.values(project.sequences).flatMap(s=>Object.values(s.clips)).filter(c=>c.source.kind==='sequence'&&c.source.sequenceId===child).length;
  const [linked,confirm]=useState(false);
  if(!seq)return null;
  const edit=(partId:string,mode:string,extra={})=>void run('editCompound',{clipId:id,partId,mode,linked,...extra});
  return <details data-help="group-options">
    <summary>{project.sequences[project.mainSequenceId].name} › {seq.name} · {instances} instance{instances!==1?'s':''}</summary>
    {instances>1&&<>
      <div><button onClick={()=>void run('editCompound',{clipId:id,mode:'independent'})}>Make this instance independent</button></div>
      <label><input type="checkbox" checked={linked} onChange={e=>confirm(e.target.checked)}/> Edit all {instances} linked instances</label>
    </>}
    <p>Child edits retain the parent duration. Use Unpack to rearrange the original layers.</p>
    <fieldset disabled={instances>1&&!linked}>
      {Object.entries(seq.clips).sort(([,a],[,b])=>a.start-b.start).map(([part,c])=><section key={part}>
        <div>f{c.start} · {c.name}
          <button onClick={()=>edit(part,'enable',{enabled:!c.enabled})}>{c.enabled?'Hide':'Show'}</button></div>
        {c.source.kind==='text'?<form onSubmit={e=>{e.preventDefault();edit(part,'title',{text:new FormData(e.currentTarget).get('title')})}}>
          <input aria-label="Title text" name="title" defaultValue={c.source.text} required/><button>Update title</button>
        </form>:<div>{['slip','roll','slide'].map(mode=><button key={mode} disabled={!amount} onClick={()=>edit(part,mode,{delta:amount})}>{mode} {amount}f</button>)}</div>}
      </section>)}
    </fieldset>
  </details>
}
