import { useLayoutEffect, useRef, useState } from 'react';
import { AskStudio, type AskResume, type HelpContext, type HelpPanel } from './AskStudio';

interface HelpStep {
  control:string;
  label:string;
  instruction:string;
}
export interface HelpDestination extends HelpStep {
  panel:HelpPanel;
  steps?:HelpStep[];
}

interface Tour { target:HelpDestination; chat:AskResume }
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
  if(open) return <AskStudio context={context} resume={tour?.chat} onReveal={onReveal}
    onClose={()=>{setTour(undefined);onClose()}}
    onGuide={(target,chat)=>{
      setTour({target,chat});
      onReveal?.(target.panel);
      onClose();
    }}/>;
  if(!tour)return null;
  return <GuideBar target={tour.target} back={onOpen} done={()=>setTour(undefined)}/>;
}

export function GuideBar({target,back,done}:{
  target:HelpDestination;back:()=>void;done:()=>void;
}) {
  const bar = useRef<HTMLElement>(null);
  const [index,setIndex]=useState(0);
  const step=target.steps?.[index] ?? target;
  const count=target.steps?.length ?? 0;
  const [status,setStatus]=useState<'missing'|'setup'|'ready'>('missing');
  useLayoutEffect(()=>{
    const root=bar.current?.closest('.projects-workspace');
    if(!root)return;
    let shown:HTMLElement|undefined;
    let frame=0;
    function locate(){
      if(!root)return;
      // The engine chooses only a named UI anchor. Never interpret a help
      // response as HTML, a CSS selector, an action or a simulated click.
      const controls=Array.from(root.querySelectorAll<HTMLElement>('[data-help]'));
      const node=controls.find(el=>el.dataset.help===step.control) ??
        (target.control==='color' ? controls.find(el=>el.dataset.help==='grade-add') : undefined);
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
  },[target,step.control]);
  const instruction=status==='setup'
    ? 'In Effects, choose color.grade and click + Add to see the sliders. Adding it changes the selected clip.'
    : step.instruction;
  const missing = ['level','remix','reference','clean'].includes(target.control)
    ? 'Select an audio clip on the timeline to see these controls.'
    : ['color','stabilize','retime','scenes'].includes(target.control)
    ? 'Select a video clip on the timeline to see these controls.'
    : target.control==='effects' ? 'Select a clip on the timeline to see its effects.'
    : 'This control isn’t visible here. Check your selection or return to the answer.';
  return <aside ref={bar} className="ask-guide" aria-label="Guided help">
    <strong>{status==='ready'?step.label:target.label}</strong>
    <span role="status">{status==='missing'?missing:instruction}</span>
    {count>1 && <div className="ask-guide-steps">
      <button type="button" className="btn btn-sm" disabled={!index} onClick={()=>setIndex(index-1)}>Previous</button>
      {index+1} of {count}
      <button type="button" className="btn btn-sm" disabled={index+1>=count || status!=='ready'}
        onClick={()=>setIndex(index+1)}>Next</button>
    </div>}
    <button type="button" className="btn btn-sm" onClick={back}>Back to answer</button>
    <button type="button" className="btn btn-sm" onClick={done}>Done</button>
  </aside>;
}
