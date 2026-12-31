import { useLayoutEffect, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { AskStudio, type AskResume, type HelpContext, type HelpPanel } from './AskStudio';

interface HelpStep {
  control:string;
  label:string;
  instruction:string;
  detail?:string;
  panel?:HelpPanel;
  need?:string;
}
export interface HelpDestination extends HelpStep {
  panel:HelpPanel;
  steps?:HelpStep[];
}

interface Tour { target:HelpDestination; chat:AskResume; index:number }
interface HostProps {
  open:boolean;
  onOpen:()=>void;
  onClose:()=>void;
  onReveal?:(panel:HelpPanel)=>void;
  context?:HelpContext;
}

// Mounted inside a single project and cut. While its controls are visible
// keep the answer in memory only until Done, dismissal, or unmount.
export function HelpHost({open,onOpen,onClose,onReveal,context}:HostProps) {
  const [tour,setTour] = useState<Tour>();
  if(open) return <AskStudio context={context} resume={tour?.chat} bookmark={tour} onReveal={onReveal}
    onClose={()=>{setTour(undefined);onClose()}}
    onGuide={(target,chat,index=0)=>{
      setTour({target,chat,index});
      onReveal?.(target.steps?.[index]?.panel ?? target.panel);
      onClose();
    }}/>;
  if(!tour)return null;
  return <GuideBar target={tour.target} start={tour.index} reveal={onReveal}
    back={index=>{setTour({...tour,index});onOpen()}} done={()=>setTour(undefined)}/>;
}

export function GuideBar({target,start=0,reveal,back,done}:{
  target:HelpDestination;start?:number;reveal?:(panel:HelpPanel)=>void;back:(index:number)=>void;done:()=>void;
}) {
  const anchor=useRef<HTMLSpanElement>(null);
  const [host,setHost]=useState<HTMLElement|null>(null);
  const [index,setIndex]=useState(start);
  const [detail,setDetail]=useState(false);
  const step=target.steps?.[index] ?? target;
  const count=target.steps?.length ?? 0;
  const panel=step.panel ?? target.panel;
  const move=(next:number)=>{
    if(next<0||next>=count)return;
    const requested=target.steps?.[next]?.panel ?? target.panel;
    if(panel!==requested)reveal?.(requested);
    setDetail(false);
    setIndex(next);
  };
  const [status,setStatus]=useState<'missing'|'setup'|'ready'>('missing');
  useLayoutEffect(()=>{
    const root=anchor.current?.closest('.projects-workspace');
    if(!root)return;
    let shown:HTMLElement|undefined;
    let frame=0;
    function locate(){
      if(!root)return;
      // The engine chooses only a named UI anchor. Never interpret a help
      // response as HTML, a CSS selector, an action or a simulated click.
      const slot=['Color','Inspector','History','Motion','Cuts'].includes(panel)
        ? 'right' : ['Media','Tools','Captions'].includes(panel) ? 'left' : null;
      const destination=slot ? Array.from(root.querySelectorAll<HTMLElement>('[data-guide-host]'))
        .find(el=>el.dataset.guideHost===slot) : null;
      setHost(destination ?? null);
      const controls=Array.from(root.querySelectorAll<HTMLElement>('[data-help]'));
      const node=controls.find(el=>el.dataset.help===step.control) ??
        (panel==='Color' ? controls.find(el=>el.dataset.help==='grade-add') : undefined);
      if(node && node===shown)return;
      shown?.removeAttribute('data-help-active');
      shown=node;
      if(!node){setStatus('missing');return}
      for(let el:HTMLElement|null=node;el&&el!==root;el=el.parentElement) {
        if(el instanceof HTMLDetailsElement)el.open=true;
      }
      node.setAttribute('data-help-active','');
      setStatus(node.dataset.help==='grade-add' ? 'setup' : 'ready');
      cancelAnimationFrame(frame);
      frame=requestAnimationFrame(()=>{
        if(node.isConnected)node.scrollIntoView({block:'center',inline:'nearest',behavior:'instant'});
      });
    }
    locate();
    const observer=new MutationObserver(locate);
    observer.observe(root,{childList:true,subtree:true,attributeFilter:['data-help']});
    return ()=>{
      observer.disconnect();
      cancelAnimationFrame(frame);
      shown?.removeAttribute('data-help-active');
    };
  },[panel,step.control]);
  const instruction=status==='setup'
    ? 'In Effects, choose color.grade and click + Add to see the sliders. Adding it changes the selected clip.'
    : step.instruction;
  const missing = ['level','remix','reference','clean'].includes(target.control)
    ? 'Select an audio clip on the timeline to see these controls.'
    : ['color','stabilize','retime','scenes'].includes(target.control)
    ? 'Select a video clip on the timeline to see these controls.'
    : target.control==='effects' ? 'Select a clip on the timeline to see its effects.'
    : 'This control isn’t visible here. Check your selection or return to the answer.';
  const showingDetail=detail && status==='ready' && !!step.detail;
  const guide=<aside className={'ask-guide'+(host?' ask-side-guide':'')} aria-label="Guided help">
    <strong>{status==='ready'?step.label:target.label}</strong>
    {step.detail && status==='ready' &&
      <button type="button" className="btn btn-sm ask-why" aria-pressed={showingDetail}
        onClick={()=>setDetail(!detail)}>{showingDetail?'Show step':'Why?'}</button>}
    <span role="status">{status==='missing'?missing:showingDetail?step.detail:instruction}</span>
    {count>1 && <div className="ask-guide-steps">
      <button type="button" className="btn btn-sm" disabled={!index} onClick={()=>move(index-1)}>Previous</button>
      <select aria-label="Jump to a step" value={index} onChange={e=>move(Number(e.target.value))}>
        {target.steps?.map((s,i)=><option key={i} value={i}>{i===index?(i+1)+' of '+count:(i+1)+'. '+s.label}</option>)}
      </select>
      <button type="button" className="btn btn-sm" disabled={index+1>=count || status!=='ready'}
        onClick={()=>move(index+1)}>Next</button>
    </div>}
    {status==='missing' && reveal && <button type="button" className="btn btn-sm" onClick={()=>reveal(panel)}>Show panel</button>}
    <button type="button" className="btn btn-sm" onClick={()=>back(index)}>Back to answer</button>
    <button type="button" className="btn btn-sm" onClick={done}>Done</button>
  </aside>;
  return <><span hidden ref={anchor}/>{host ? createPortal(guide,host) : guide}</>;
}
