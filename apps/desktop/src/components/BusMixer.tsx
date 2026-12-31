import {useEffect,useState} from 'react';
import type {Sequence} from '../types';

type Node = {output?:string;layout?:string;gainDb?:number;matrix?:number[][]};
type Graph = {buses?:Record<string,Node>;tracks?:Record<string,Node>;master?:Node};
type Body = Record<string,unknown>;
type Props = {
  revision:number;seq:Sequence;
  run:(action:string,body:Body,done?:(r:Body)=>void)=>Promise<void>;
  save:(kind:string,id?:string)=>Promise<void>;
};

const channels:Record<string,number[][]>={
  Stereo:[[1,0],[0,1]],Swap:[[0,1],[1,0]],'Left to both':[[1,0],[1,0]],'Right to both':[[0,1],[0,1]]
};

export function BusMixer({revision,seq,run,save}:Props) {
  const data:Graph=seq.extensions?.['ovp.routing']??{};
  const buses=Object.keys(data.buses??{}).sort();
  const [name,setName]=useState('');
  const [levels,meter]=useState<Record<string,string>>({});
  useEffect(()=>meter({}),[revision]);
  function row(id:string,node:Node={},track=false){
    const target=track?{trackId:id}:{busId:id};
    const key=(track?'track':'bus')+id;
    const master=!track&&id==='master';
    const set=(fields:Body)=>void run('routeAudio',{...target,...fields});
    const mode=Object.keys(channels).find(k=>JSON.stringify(channels[k])===JSON.stringify(node.matrix??channels.Stereo))??'Custom';
    return <section key={key}>
      <div><strong>{track?seq.tracks[id].name:id}</strong>
        <button title="Peak in the next second" onClick={()=>void run('audioMeter',target,r=>
          meter({...levels,[key]:[r.left,r.right].map(n=>Number(n).toFixed(1)).join(' / ')+' dBFS'}))}>Meter</button>
        {levels[key]&&<output>{levels[key]}</output>}</div>
      {!master&&<label>Output <select value={node.output??'master'} onChange={e=>set({output:e.target.value})}>
        {['master',...buses].filter(b=>track||b!==id).map(b=><option key={b}>{b}</option>)}
      </select></label>}
      <select aria-label={id+' channel mapping'} value={mode} onChange={e=>set({matrix:channels[e.target.value]})}>
        {mode==='Custom'&&<option disabled>Custom</option>}{Object.keys(channels).map(k=><option key={k}>{k}</option>)}
      </select>
      {!track&&<div>
        <label>dB <input key={node.gainDb} aria-label={id+' gain'} type="number" min={-96} max={24} step={0.5} defaultValue={node.gainDb??0} onBlur={e=>{
          if(e.target.value&&e.target.checkValidity()&&+e.target.value!==(node.gainDb??0))set({gainDb:+e.target.value})
        }}/></label>
        <select aria-label={id+' layout'} value={node.layout??'stereo'} onChange={e=>set({layout:e.target.value})}>
          <option value="stereo">Stereo</option><option value="mono">Mono</option>
        </select>
        {!master&&<><button onClick={()=>void save('bus',id)}>Stem WAV…</button>
          <button onClick={()=>set({remove:true})} title="Return inputs to master">Remove</button></>}
      </div>}
    </section>
  }
  return <details data-help="buses"><summary>Buses and outputs</summary>
    <p>Route a track to a bus, then route the bus to master or another bus. Meter reads the next second.</p>
    <div><input value={name} placeholder="Bus name" onChange={e=>setName(e.target.value)}/>
      <button disabled={!name.trim()||name.trim()==='master'||buses.includes(name.trim())} onClick={()=>void run('routeAudio',{busId:name.trim()},()=>setName(''))}>Add bus</button></div>
    <div>{['dialogue','music','effects'].filter(b=>!buses.includes(b)).map(b=>
      <button key={b} onClick={()=>void run('routeAudio',{busId:b})}>+ {b}</button>)}</div>
    {seq.trackOrder.filter(k=>seq.tracks[k].kind==='audio').map(k=>row(k,data.tracks?.[k],true))}
    {buses.map(k=>row(k,data.buses?.[k]))}
    {row('master',data.master)}
    <p>Bus stems stop before the parent bus. Music and effects includes the music and effects buses through master.</p>
    <button onClick={()=>void save('musicEffects')}>Music and effects WAV…</button>
  </details>
}
