import { useEffect, useRef, useState } from 'react';
type Body = Record<string,unknown>;
type Props = {
  selected:string|null;start?:number;frame:number;revision:number;
  run:(action:string,fields?:Body,done?:(r:Body)=>void)=>Promise<void>;
};
type Point=[number,number];
type Still={src:string;at:number;revision:number};
const full:Point[]=[[0,0],[1,0],[1,1],[0,1]];

export function LookPanel({selected,start,frame,revision,run}:Props){
  const [ref,save]=useState<Still>(),[shot,show]=useState<Still>();
  const [points,draw]=useState<Point[]>(full),[wipe,setWipe]=useState(0);
  const [shape,setShape]=useState<'polygon'|'spline'>('polygon');
  const drag=useRef<number|null>(null);
  const [mode,setMode]=useState('grade'),[invert,setInvert]=useState(false);
  const [hue,setHue]=useState(0),[width,setWidth]=useState(180);
  const [exposure,setExposure]=useState(0),[feather,setFeather]=useState(0.02);
  const [key,pick]=useState('#00ff00'),[sample,sampleNext]=useState(false);
  const img=useRef<HTMLImageElement>(null);
  useEffect(()=>{draw(full);setShape('polygon');show(undefined);sampleNext(false)},[selected]);
  const capture=(at:number,reference=false)=>void run('referenceFrame',{at},r=>{
    const still={at,revision,src:'data:image/png;base64,'+r.png};
    if(reference)save(still);else show(still)
  });
  const params={mode,feather,exposure,hue,width,invert:invert?'on':'off',count:points.length,shape};
  const coords=Object.fromEntries(points.flatMap(([x,y],i)=>[['x'+i,x],['y'+i,y]]));
  const ready=!!selected&&points.length>=3&&points.length<=24&&shot?.revision===revision;
  function splinePath(pts:Point[]){
    const p=pts.map(([x,y])=>[x*100,y*100] as Point),n=p.length;
    let d=`M${p[0][0]},${p[0][1]}`;
    for(let i=0;i<n;i++){
      const p0=p[(i-1+n)%n],p1=p[i],p2=p[(i+1)%n],p3=p[(i+2)%n];
      const c1x=p1[0]+(p2[0]-p0[0])/6,c1y=p1[1]+(p2[1]-p0[1])/6;
      const c2x=p2[0]-(p3[0]-p1[0])/6,c2y=p2[1]-(p3[1]-p1[1])/6;
      d+=`C${c1x},${c1y} ${c2x},${c2y} ${p2[0]},${p2[1]}`;
    }
    return d+'Z';
  }
  function click(e:React.MouseEvent<HTMLImageElement>){
    const bounds=e.currentTarget.getBoundingClientRect();
    const x=(e.clientX-bounds.left)/bounds.width,y=(e.clientY-bounds.top)/bounds.height;
    if(sample&&img.current){
      const c=document.createElement('canvas');c.width=c.height=1;
      const ctx=c.getContext('2d');if(!ctx)return;
      const image=img.current;
      ctx.drawImage(image,Math.floor(x*image.naturalWidth),Math.floor(y*image.naturalHeight),1,1,0,0,1,1);
      pick('#'+Array.from(ctx.getImageData(0,0,1,1).data.slice(0,3),n=>n.toString(16).padStart(2,'0')).join(''));
      sampleNext(false);return
    }
    if(drag.current!==null)return;
    draw(old=>old.length>=24?old:[...old,[x,y] as Point]);
  }
  function move(e:React.PointerEvent<HTMLDivElement>){
    if(drag.current===null||!img.current)return;
    const bounds=img.current.getBoundingClientRect();
    const x=Math.min(1,Math.max(0,(e.clientX-bounds.left)/bounds.width));
    const y=Math.min(1,Math.max(0,(e.clientY-bounds.top)/bounds.height));
    const i=drag.current;
    draw(old=>old.map((p,j)=>j===i?[x,y] as Point:p));
  }
  return <details data-help="compare"><summary>Compare shots and draw a mask</summary>
    <div><button data-help="compare-pin" onClick={()=>capture(frame,true)}>Pin reference</button>
      <button data-help="compare-current" onClick={()=>capture(frame)}>Grab current</button>
      {start!==undefined&&<button data-help="mask-start" onClick={()=>capture(start)}>Shot start</button>}</div>
    {ref&&<div>Reference f{ref.at} · r{ref.revision}
      <input type="range" aria-label="Reference wipe" value={wipe} onChange={e=>setWipe(+e.target.value)}/></div>}
    {shot&&<>
      <div data-help="mask-frame" style={{display:'block',position:'relative',padding:0}} onPointerMove={move} onPointerUp={()=>{drag.current=null}} onPointerCancel={()=>{drag.current=null}}>
        <img ref={img} style={{width:'100%',display:'block',cursor:'crosshair'}} src={shot.src} alt={'Program frame '+shot.at} onClick={click}/>
        {ref&&<img src={ref.src} alt="" style={{pointerEvents:'none',position:'absolute',inset:0,width:'100%',height:'100%',clipPath:'inset(0 '+(100-wipe)+'% 0 0)'}}/>}
        <svg viewBox="0 0 100 100" preserveAspectRatio="none" style={{position:'absolute',inset:0,width:'100%',height:'100%',pointerEvents:'none'}}>
          {points.length>=3&&(shape==='spline'
            ?<path d={splinePath(points)} fill="none" stroke="#26ffd7" strokeWidth="0.6" vectorEffect="non-scaling-stroke"/>
            :<polygon points={points.map(([x,y])=>x*100+','+y*100).join(' ')} fill="none" stroke="#26ffd7" strokeWidth="0.6" vectorEffect="non-scaling-stroke"/>)}
          {points.map(([x,y],i)=><circle key={i} cx={100*x} cy={100*y} r="1.4" fill="white" style={{pointerEvents:sample?'none':'auto',cursor:'move'}} onPointerDown={e=>{e.stopPropagation();e.currentTarget.setPointerCapture(e.pointerId);drag.current=i}}/>)}
        </svg>
      </div>
      <p>{shot.revision!==revision?'The edit changed. Grab another frame.':sample?'Pick a screen color.':(points.length<3?'New path or click to add points (3–24). ':'Click to add, drag to adjust. ')+points.length+'/24 · '+shape+' · frame '+shot.at}</p>
      <div><button data-help="mask-path" onClick={()=>{draw([]);drag.current=null}}>New path</button><button onClick={()=>draw(full)}>Full frame</button><button onClick={()=>draw(points.slice(0,-1))}>Undo point</button>
      <select aria-label="Mask shape" value={shape} onChange={e=>setShape(e.target.value as 'polygon'|'spline')}>
        <option value="polygon">Polygon</option><option value="spline">Spline</option>
      </select>
      <select data-help="mask-output" aria-label="Mask output" value={mode} onChange={e=>setMode(e.target.value)}>
        <option value="grade">Color</option><option value="cutout">Cutout</option><option value="matte">Show matte</option>
      </select><label><input type="checkbox" checked={invert} onChange={e=>setInvert(e.target.checked)}/>Invert</label></div>
      <div data-help="mask-feather">Feather<input type="range" min={0} max={0.5} step={0.005} value={feather} onChange={e=>setFeather(+e.target.value)}/></div>
      <div>Hue {hue}°<input type="range" min={0} max={360} value={hue} onChange={e=>setHue(+e.target.value)}/></div>
      <div>Width ±{width}°<input type="range" min={0} max={180} value={width} onChange={e=>setWidth(+e.target.value)}/></div>
      {mode==='grade'&&<div>EV {exposure}<input type="range" min={-6} max={6} step={0.1} value={exposure} onChange={e=>setExposure(+e.target.value)}/></div>}
      <button data-help="mask-apply" disabled={!ready} onClick={()=>void run('effect',{type:'motion.window',params:{...params,...coords}})}>Add mask</button>
      <button disabled={!ready||shot.at!==start} onClick={()=>void run('track',{sourceClipId:selected,window:true,points,params})}>Track from shot start</button>
      <p>Tracking uses local Vision. Adjust points and tone curve in Motion.</p>
      <div><input type="color" aria-label="Key color" value={key} onChange={e=>pick(e.target.value)}/>
      <button data-help="mask-pick" onClick={()=>{setWipe(0);sampleNext(true)}}>Pick color</button>
      <button data-help="mask-key" disabled={!selected||shot.revision!==revision} onClick={()=>void run('effect',{type:'motion.chroma',params:{color:key.toUpperCase()+'FF'}})}>Key out</button></div>
    </>}
  </details>
}
