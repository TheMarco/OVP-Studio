import { useState } from 'react';
import { captionExtensions, captionWarnings } from './CaptionsPanel';

type Match={text:string;sourceIn:number;sourceOut:number};
type Props={asset:string;request:(body:Record<string,unknown>)=>Promise<Record<string,unknown>>;mark:(a:number,b:number)=>void};
export function SourceTranscript({asset,request,mark}:Props){
  const [source,setSource]=useState<{content:string;format:string}>();
  const [keepTimecodes,setKeepTimecodes]=useState(false);
  const [query,setQuery]=useState('');
  const [message,setMessage]=useState(''),[matches,setMatches]=useState<Match[]>([]);
  async function find(){
    if(!source)return;
    try {
      const r=await request({action:'transcriptSearch',assetId:asset,text:source.content,format:source.format,keepTimecodes,query:query.trim()});
      if(r.error)throw Error(String(r.error));
      setMatches(r.matches as Match[]);
      setMessage(r.total+' matching ranges'+captionWarnings(r));
    }catch(e){setMessage(String(e));setMatches([])}
  }
  return <details><summary>Find a line in this take</summary>
    <p>Open a source SRT, WebVTT, TTML, SCC or MCC. Choose a result to mark the matching cues.</p>
    <input type="file" accept={captionExtensions} onChange={e=>{
      setSource(undefined);setMatches([]);setMessage('');
      const file=e.target.files?.[0];
      if(!file)return;
      if(file.size>4*1024*1024){setMessage('Choose a file under 4 MB.');return}
      const format=file.name.split('.').pop()?.toLowerCase()??'';
      void file.text().then(content=>setSource({content,format})).catch(e=>setMessage(String(e)));
    }}/>
    {source && ['scc','mcc'].includes(source.format) && <label><input type="checkbox" checked={keepTimecodes}
      onChange={e=>{setKeepTimecodes(e.target.checked);setMatches([]);setMessage('')}} />Keep timecodes</label>}
    <div><input type="search" value={query} placeholder="Find dialogue" onChange={e=>setQuery(e.target.value)}/>
    <button disabled={!query.trim()||!source?.content} onClick={()=>void find()}>Find</button></div>
    <p>{message}</p>
    {matches.map((m,i)=><div key={i}><button onClick={()=>mark(m.sourceIn,m.sourceOut)}>f{m.sourceIn} · {m.text}</button></div>)}
  </details>
}
