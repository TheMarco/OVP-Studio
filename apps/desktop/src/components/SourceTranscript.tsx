import { useRef, useState } from 'react';
import { captionExtensions, captionWarnings } from './CaptionsPanel';

type Match={text:string;sourceIn:number;sourceOut:number};
type Props={asset:string;request:(body:Record<string,unknown>)=>Promise<Record<string,unknown>>;mark:(a:number,b:number)=>void};
export function SourceTranscript({asset,request,mark}:Props){
  const [source,setSource]=useState<{content:string;format:string}>();
  const [keepTimecodes,setKeepTimecodes]=useState(false);
  const [query,setQuery]=useState('');
  const [message,setMessage]=useState(''),[matches,setMatches]=useState<Match[]>([]);
  const search=useRef(0), read=useRef(0);
  function clearResults(){
    ++search.current;
    setMatches([]);
    setMessage('');
  }
  async function find(){
    if(!source)return;
    clearResults();
    const id=search.current;
    try {
      const r=await request({action:'transcriptSearch',assetId:asset,text:source.content,format:source.format,keepTimecodes,query:query.trim()});
      if(id!==search.current)return;
      if(r.error)throw Error(String(r.error));
      setMatches(r.matches as Match[]);
      setMessage(r.total+' matching ranges'+captionWarnings(r));
    }catch(e){if(id===search.current)setMessage(String(e))}
  }
  return <details data-help="source-text"><summary>Find a line in this take</summary>
    <p>Open a source SRT, WebVTT, TTML, SCC or MCC. Choose a result to mark the matching cues.</p>
    <input type="file" accept={captionExtensions} onChange={e=>{
      const id=++read.current;
      setSource(undefined);clearResults();
      const file=e.target.files?.[0];
      if(!file)return;
      if(file.size>4*1024*1024){setMessage('Choose a file under 4 MB.');return}
      const format=file.name.split('.').pop()?.toLowerCase()??'';
      void file.text().then(content=>{if(id===read.current)setSource({content,format})})
        .catch(e=>{if(id===read.current)setMessage(String(e))});
    }}/>
    {source && ['scc','mcc'].includes(source.format) && <label><input type="checkbox" checked={keepTimecodes}
      onChange={e=>{setKeepTimecodes(e.target.checked);clearResults()}} />Keep timecodes</label>}
    <div><input type="search" value={query} placeholder="Find dialogue" onChange={e=>{setQuery(e.target.value);clearResults()}}/>
    <button disabled={!query.trim()||!source?.content} onClick={()=>void find()}>Find</button></div>
    <p>{message}</p>
    {matches.map((m,i)=><div key={i}><button onClick={()=>mark(m.sourceIn,m.sourceOut)}>f{m.sourceIn} · {m.text}</button></div>)}
  </details>
}
