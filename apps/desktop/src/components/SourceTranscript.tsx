import { useState } from 'react';

type Match={text:string;sourceIn:number;sourceOut:number};
type Props={asset:string;request:(body:Record<string,unknown>)=>Promise<Record<string,unknown>>;mark:(a:number,b:number)=>void};
export function SourceTranscript({asset,request,mark}:Props){
  const [content,setContent]=useState(''),[query,setQuery]=useState('');
  const [message,setMessage]=useState(''),[matches,setMatches]=useState<Match[]>([]);
  async function find(){
    try {
      const r=await request({action:'transcriptSearch',assetId:asset,text:content,query:query.trim()});
      if(r.error)throw Error(String(r.error));
      setMatches(r.matches as Match[]);
      setMessage(r.total+' matching cues');
    }catch(e){setMessage(String(e));setMatches([])}
  }
  return <details><summary>Find a line in this take</summary>
    <p>Open a source SRT or WebVTT. Choose a result to mark the whole cue without inserting it.</p>
    <input type="file" accept=".srt,.vtt" onChange={e=>{
      setContent('');setMatches([]);setMessage('');
      const file=e.target.files?.[0];
      if(!file)return;
      if(file.size>4*1024*1024){setMessage('Choose a file under 4 MB.');return}
      void file.text().then(setContent).catch(e=>setMessage(String(e)));
    }}/>
    <div><input type="search" value={query} placeholder="Find dialogue" onChange={e=>setQuery(e.target.value)}/>
    <button disabled={!query.trim()||!content} onClick={()=>void find()}>Find</button></div>
    <p>{message}</p>
    {matches.map((m,i)=><div key={i}><button onClick={()=>mark(m.sourceIn,m.sourceOut)}>f{m.sourceIn} · {m.text}</button></div>)}
  </details>
}
