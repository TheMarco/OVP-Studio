import { useState } from 'react';
import { useProjectInvoke } from '../projectIPC';
import { commands,parseLayout,readLayout,setting,type Layout } from '../shortcuts';

export function KeyboardPanel(){
  const invoke=useProjectInvoke();
  const [query,search]=useState(''),[status,report]=useState('');
  const [draft,update]=useState(readLayout);
  const save=(layout:Layout)=>{
    try {
      const keys=parseLayout(layout);
      localStorage.setItem(setting,JSON.stringify(keys));
      update(keys);report('Shortcuts saved');
    }catch(e){report(String(e))}
  };
  return <details><summary>Editing shortcuts</summary>
    <div><input type="search" placeholder="Find a command or key" value={query} onChange={e=>search(e.target.value)}/></div>
    {Object.entries(commands).map(([k,name])=>{
      const letter=draft[k]??k;
      if(!(name+' '+letter).toLowerCase().includes(query.trim().toLowerCase()))return null;
      return <div key={k}><label>{name} <input aria-label={name} value={letter.toUpperCase()} style={{width:42}}
        maxLength={1} onFocus={e=>e.target.select()} onChange={e=>{update({...draft,[k]:e.target.value.toLowerCase()});report('')}}/></label></div>;
    })}
    <p>Use A–Z. C, T, V and Y are reserved for Mac tool modes.</p>
    <button onClick={()=>save(draft)}>Save</button>
    <button onClick={()=>save({})}>Restore defaults</button>
    <button onClick={()=>void invoke('save_sidecar',{format:'json',text:JSON.stringify(readLayout())}).then(()=>report('Saved preset')).catch(e=>report(String(e)))}>Export saved keys</button>
    <div>Import JSON<input type="file" accept=".json" onChange={e=>{
      const file=e.target.files?.[0];e.target.value='';
      if(!file)return;
      if(file.size>8192){report('Choose an OVP shortcut preset.');return}
      void file.text().then(raw=>{update(parseLayout(JSON.parse(raw)));report('Review and save your preset.')}).catch(e=>report(String(e)));
    }}/></div>
    <p role="status">{status}</p>
  </details>;
}
