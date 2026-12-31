import { useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import type { HelpDestination } from './GuidedHelp';
import './askStudio.css';

export type HelpPanel = 'Toolbar' | 'Media' | 'Tools' | 'Captions' | 'History' | 'Cuts' | 'Motion' | 'Color' | 'Inspector';
export interface HelpContext {
  projectOpen: boolean;
  onOriginal: boolean;
  selection: 'none' | 'audio' | 'picture' | 'other';
  locked: boolean;
  taskActive: boolean;
}
type Progress = { stage: 'verify' | 'answer' | 'download'; bytes: number };
type Status = { installed: boolean; incomplete: boolean; unavailable: string | null; work: Progress | null };
type Info = {
  status: Status;
  model: { name: string; bytes: number; license: string; licenseSha256: string; summary: string; licensor: string };
  licenseText: string;
};
type Topic = { id: string; title: string; chapter: string; passages: string[] };
export type Answer = {
  destinations?:HelpDestination[];
  mode: 'local' | 'guide' | 'unknown';
  source: Topic | null;
  passageIds: number[];
  scopes: { label: string; instructions: string }[];
  excerpts: string[];
  highlight: number | null;
  related: Topic[];
  hint: string | null;
  panel: HelpPanel | null;
  notice: string | null;
};
type Turn = { id: number; text: string; answer: Answer; context: string };
export interface AskResume {
  turns:Turn[];
  text:string;
  manual:boolean;
  inviteDismissed:boolean;
}
type Busy = 'ask' | 'install' | 'remove';

const request = <T,>(value: object) => invoke<T>('help_request', {request: JSON.stringify(value)});
const empty: HelpContext = {projectOpen:false, onOriginal:false, selection:'none', locked:false, taskActive:false};

export function suggestions(c: HelpContext) {
  if (!c.projectOpen) return ['How do I try North Atlantic?', 'Where do I create a blank project?', 'Can I import several videos together?'];
  return [
    c.selection === 'audio' ? 'How do I duck background music?' : 'How do I ripple trim a shot?',
    c.taskActive ? 'How do I undo only the agent’s mix?' : 'Can my agent mix the sound while I trim a clip?',
    'Which keyboard shortcut splits the clip?',
  ];
}

function Citation({topic, primary}: {topic: Topic; primary: boolean}) {
  return <details className="ask-source">
    <summary>{primary ? 'Source' : 'Related'} · {topic.title}</summary>
    {topic.chapter !== topic.title && <small>{topic.chapter}</small>}
    {topic.passages.map((p,i) => <p key={i}>{p}</p>)}
  </details>;
}

export function Reply({answer:a, current, reveal, guide}: {
  guide?:(target:HelpDestination)=>void;
  answer: Answer; current: boolean; reveal?: (panel: HelpPanel)=>void;
}) {
  const [scope,setScope] = useState<number | null>(null);
  const panel = a.panel;
  return <section className="ask-reply">
    {a.notice && <p className="ask-note" role="status">{a.notice}</p>}
    {a.source && <>
      <span className="ask-caption">{a.mode === 'local' ? 'LFM3 · Local selection' : 'Studio manual'}</span>
      <h3>{a.source.title}</h3>
      {current && a.hint && <p className="ask-hint">{a.hint}</p>}
      {guide && !!a.destinations?.length ?
        <div className="ask-links">{a.destinations.map(target=>
          <button type="button" key={target.control} className="btn ask-show" onClick={()=>guide(target)}>Show me · {target.label}</button>
        )}</div> :
        current && !a.destinations?.length && panel && reveal && <button type="button" className="btn ask-reveal" onClick={()=>reveal(panel)}>Open {panel} ↗</button>}
      {a.excerpts.map((line,i)=><p key={i} className={a.highlight===i?'ask-highlight':undefined}>{line}</p>)}
      {a.scopes.length>0 && <div className="ask-scopes" role="group" aria-label="Choose recovery instructions">
        <small>Which instructions do you want to see?</small>
        {a.scopes.map((s,i)=><div key={s.label}>
          <button type="button" aria-label={s.label} aria-expanded={scope===i} onClick={()=>setScope(scope===i?null:i)}>{s.label}</button>
          {scope===i && <p>{s.instructions}</p>}
        </div>)}
      </div>}
      <Citation topic={a.source} primary/>
      {a.related.map(topic=><Citation topic={topic} key={topic.id} primary={false}/>)}
    </>}
  </section>;
}

export function AskStudio({context=empty, onClose, onReveal, onGuide, resume, bookmark:initialStep}: {
  onGuide?:(target:HelpDestination,chat:AskResume,index?:number)=>void;
  bookmark?:{target:HelpDestination;index:number};
  resume?:AskResume;
  context?: HelpContext; onClose:()=>void; onReveal?:(panel:HelpPanel)=>void;
}) {
  const [bookmark,setBookmark]=useState(initialStep);
  const dialog = useRef<HTMLDialogElement>(null);
  const field = useRef<HTMLInputElement>(null);
  const scroll = useRef<HTMLDivElement>(null);
  const waiting = useRef<Busy|null>(null);
  const stopping = useRef(false);
  const nextTurn = useRef((resume?.turns.at(-1)?.id??-1)+1);
  const [info,setInfo] = useState<Info>();
  const [turns,setTurns] = useState<Turn[]>(resume?.turns??[]);
  const [text,setText] = useState(resume?.text??'');
  const [busy,setBusy] = useState<Busy|null>(null);
  const [cancelled,setCancelled] = useState(false);
  const [setup,setSetup] = useState(false);
  const [inviteDismissed,setInviteDismissed] = useState(resume?.inviteDismissed??false);
  const [accepted,setAccepted] = useState(false);
  const [remove,setRemove] = useState(false);
  const [manual,setManual] = useState(resume?.manual??false);
  const [problem,setProblem] = useState('');
  const [pending,setPending] = useState('');
  const local = !!info?.status.installed && !info.status.unavailable && !manual;
  const modelLabel = local ? 'LFM3 · On device' : info?.status.installed ? 'LFM3 · Off' :
    info?.status.unavailable ? 'Model details' : info?.status.incomplete ? 'Download options' : 'Add local AI…';
  const showInvite = info && !info.status.installed && !info.status.unavailable && !info.status.incomplete &&
    !inviteDismissed && !busy && turns.length <= 1;
  const contextKey = JSON.stringify(context);
  const job = info?.status.work;

  useEffect(()=>{
    const el=dialog.current!;
    let current=true;
    el.showModal();
    field.current?.focus();
    void request<Info>({action:'info',editor:'portable'}).then(v=>{if(current)setInfo(v)})
      .catch(()=>{if(current)setProblem('Model settings are unavailable. You can still ask the manual.')});
    return ()=>{
      current=false;
      if(waiting.current) void request({action:'cancel'}).catch(()=>{});
      el.close();
    };
  },[]);
  useEffect(()=>{
    if (!busy || busy==='remove') return;
    let done=false;
    let poll:ReturnType<typeof setTimeout>;
    async function read() {
      try {
        const status=await request<Status>({action:'status'});
        if(done) return;
        setInfo(v=>v && {...v,status});
        // A cancel may arrive before the background worker starts.
        if(stopping.current && status.work) await request({action:'cancel'});
      } catch { /* The operation itself reports any error. */ }
      if(!done) poll=setTimeout(read,250);
    }
    void read();
    return ()=>{done=true; clearTimeout(poll)};
  },[busy]);
  useEffect(()=>{
    if(setup) {scroll.current?.scrollTo(0,0);return}
    const el=scroll.current;
    if(el) {
      const last=el.querySelector('article:last-child');
      el.scrollTop=turns.length===0 && !busy ? 0 : last && !busy
        ? el.scrollTop + last.getBoundingClientRect().top - el.getBoundingClientRect().top - 16
        : el.scrollHeight;
    }
    if(!busy) field.current?.focus({preventScroll:true});
  },[turns,setup,busy]);

  async function run(action: Busy, input='') {
    if (waiting.current || (action==='ask' && !input.trim())) return;
    if (action==='install' && (!accepted || !info)) return;
    waiting.current=action;
    stopping.current=false;
    setCancelled(false);setProblem('');setBusy(action);
    try {
      if(action==='ask'){
        const question=input.trim();
        setPending(question);
        const previous=turns.at(-1)?.answer;
        const previousTopic=previous?.source?.id;
        const previousPassages=previous?.passageIds;
        const answer=await request<Answer>({action,question:{text:question,previousTopic,previousPassages,useModel:local,context:{...context,editor:'portable'}}});
        if(!stopping.current) {
          const id=nextTurn.current++;
          setTurns(history=>[...history.slice(-9),{id,text:question,answer,context:contextKey}]);
          setText('');
        }
      } else {
        await request(action==='install'?{action,licenseSha256:info!.model.licenseSha256}:{action});
        setManual(false);
      }
    } catch(e) {
      if(!stopping.current) setProblem(String(e));
    } finally {
      setPending('');
      if(action!=='ask'){
        setAccepted(false);setRemove(false);
        await request<Info>({action:'info',editor:'portable'}).then(setInfo).catch(()=>setProblem('Reopen Ask Studio to refresh the model status.'));
      } else {
        setInfo(v=>v&&{...v,status:{...v.status,work:null}});
      }
      waiting.current=null;
      setBusy(null);
    }
  }
  function stop(){
    if(!waiting.current || waiting.current==='remove')return;
    stopping.current=true;
    setCancelled(true);
    void request({action:'cancel'}).catch(e=>setProblem(String(e)));
  }
  function close(){
    if(waiting.current && !stopping.current) {stop();return}
    onClose();
  }
  function toggleSetup(){
    setInviteDismissed(true);setAccepted(false);setRemove(false);setSetup(!setup);setProblem('');
  }
  function reveal(panel:HelpPanel){
    if(waiting.current || !onReveal)return;
    onReveal(panel);onClose();
  }
  const label=job?.stage==='verify'?'Verifying model':job?.stage==='download'?'Downloading model':
    busy==='remove'?'Removing model':busy==='install'?'Starting download':local?'Choosing a passage':'Searching manual';

  return <dialog ref={dialog} className="ask-studio" aria-labelledby="ask-heading"
    onCancel={e=>{e.preventDefault();close()}}
    onClose={e=>{if(dialog.current && !e.currentTarget.open) onClose()}}>
    <header>
      <h2 id="ask-heading">Ask Studio</h2>
      {!setup && <button className="ask-model" disabled={!!busy || !info} onClick={toggleSetup}>
        {modelLabel}
      </button>}
      <button className="ask-link" onClick={()=>void invoke('open_editor_help').catch(e=>setProblem(String(e)))}>Manual ↗</button>
      <button className="ask-close" aria-label="Close help" disabled={!!busy && !cancelled} onClick={close}>×</button>
    </header>
    {!setup && bookmark && turns.length>0 && onGuide &&
      <div className="ask-resume">
        <div><strong>{(bookmark.target.steps?.[bookmark.index]??bookmark.target).label}</strong>
          <p>{(bookmark.target.steps?.[bookmark.index]??bookmark.target).instruction}</p></div>
        <button type="button" className="btn btn-sm" disabled={!!busy}
          onClick={()=>{if(!waiting.current)onGuide(bookmark.target,{turns,text,manual,inviteDismissed},bookmark.index)}}>
          Resume guide</button>
      </div>}
    <div className="ask-scroll" ref={scroll}>
      {setup && info ? <section className="ask-setup">
        <span className="ask-caption">Optional · {(info.model.bytes/1e9).toFixed(2)} GB</span>
        <h3>{info.model.name}</h3>
        <p><strong>Already included.</strong> Search the manual offline, with no download.</p>
        <p><strong>What local AI adds.</strong> LFM3 reads your question and picks a step from the matching page. You see the manual’s exact words. The model can pick the wrong step, so check the source if unsure.</p>
        <p>Questions stay on this device. LFM3 uses disk space, memory and power. Answers can take longer. You can remove it anytime.</p>
        {info.status.unavailable && <p role="status" className="ask-note">{info.status.unavailable}</p>}
        {info.status.installed ? <>
          <label><input type="checkbox" disabled={!!busy||!!info.status.unavailable} checked={!manual && !info.status.unavailable} onChange={e=>setManual(!e.target.checked)}/> Use LFM3 for this chat</label>
          <p>Installed on this computer. Removing the model keeps the manual and your projects.</p>
        </> : <p>Download directly from {info.model.licensor} on Hugging Face. Works offline after setup.</p>}
        <h4>Who can use it?</h4>
        <p>{info.model.summary}</p>
        <details><summary>{info.model.license} · Full terms</summary>
          <pre tabIndex={0}>{info.licenseText}</pre>
        </details>
        {info.status.incomplete && <p>An interrupted download is on disk. A new download starts from the beginning.</p>}
        {!info.status.installed && !info.status.unavailable && <>
          <label><input type="checkbox" checked={accepted} disabled={!!busy} onChange={e=>setAccepted(e.target.checked)}/>
            I have read and accept the {info.model.license} and am eligible to use this model.</label>
          <button className="btn btn-primary" disabled={!accepted||!!busy} onClick={()=>void run('install')}>Download model · {(info.model.bytes/1e9).toFixed(2)} GB</button>
        </>}
        {(info.status.installed || info.status.incomplete) && <div className="ask-remove">
          {remove ? <><button className="btn" disabled={!!busy} onClick={()=>setRemove(false)}>Keep files</button>
            <button className="btn btn-danger" disabled={!!busy} onClick={()=>void run('remove')}>Confirm removal</button></> :
            <button className="btn" disabled={!!busy} onClick={()=>setRemove(true)}>{info.status.installed?'Remove model…':'Clear partial download…'}</button>}
        </div>}
      </section> : <>
        {turns.length===0 && !busy && <section className="ask-welcome">
          <span className="ask-caption">Offline help · Read only</span>
          <h3>What are you working on?</h3>
          <p>Ask in your own words. Answers come from the Studio manual.</p>
          <div>{suggestions(context).map(q=><button type="button" key={q} onClick={()=>void run('ask',q)}>{q}<span aria-hidden>↗</span></button>)}</div>
        </section>}
        <div role="log" aria-label="Help conversation" aria-live="polite">
          {turns.map((turn,i)=><article key={turn.id}>
            <p className="ask-question">{turn.text}</p>
            <Reply answer={turn.answer} current={turn.context===contextKey && i===turns.length-1 && !busy}
              guide={onGuide && context.projectOpen && i===turns.length-1 && !busy ? target=>{if(!waiting.current)onGuide(target,{turns,text,manual,inviteDismissed})}:undefined}
              reveal={onReveal?reveal:undefined}/>
          </article>)}
          {pending && <p className="ask-question">{pending}</p>}
        </div>
        {showInvite && <aside className="ask-invite" aria-label="Optional on-device AI">
          <strong>Let AI help find the right step</strong>
          <p>Manual search already works offline. Add LFM3 to pick a passage that fits your question, right on this device.</p>
          <div>
            <button className="btn" onClick={toggleSetup}>Explore LFM3 · {(info.model.bytes/1e9).toFixed(2)} GB</button>
            <button className="ask-link" onClick={()=>setInviteDismissed(true)}>Maybe later</button>
          </div>
        </aside>}
      </>}
    </div>
    {problem && <div role="alert" className="ask-error">{problem}</div>}
    {busy && <div className="ask-progress">
      <span role="status">{cancelled?'Stopping…':label}</span>
      {job && job.stage!=='answer' && info && <progress max={info.model.bytes} value={job.bytes} aria-label={label}/>}
      {busy!=='remove' && <button onClick={stop} disabled={cancelled} className="btn">Cancel</button>}
    </div>}
    {setup?<footer><button className="btn" disabled={!!busy} onClick={toggleSetup}>Back to chat</button></footer>:
      <footer>
        <form onSubmit={e=>{e.preventDefault();void run('ask',text)}}>
          <input type="text" autoComplete="off" spellCheck={false} ref={field} maxLength={500} aria-label="Ask a question" placeholder={turns.length?'Ask a follow-up…':'How do I…'} disabled={!!busy} value={text} onChange={e=>setText(e.target.value)}/>
          <button className="btn btn-primary" disabled={!text.trim()||!!busy}>Ask</button>
        </form>
        <div className="ask-meta"><span>Local to this device · Chat clears when closed</span>
          {!!turns.length && <button disabled={!!busy} className="ask-link" onClick={()=>{setBookmark(undefined);setTurns([]);setText('');setProblem('')}}>Clear chat</button>}</div>
      </footer>}
  </dialog>;
}
