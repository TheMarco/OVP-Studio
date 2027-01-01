import { useEffect, useRef, useState, useSyncExternalStore } from 'react';
import { LocalHelp, mountLocalHelp, type Selection } from '../neuralHelp/localHelp.js';
import { invoke } from '@tauri-apps/api/core';
import type { HelpDestination, HelpWord } from './GuidedHelp';
import './askStudio.css';

export type HelpPanel = 'Source' | 'Timeline' | 'Toolbar' | 'Media' | 'Tools' | 'Captions' | 'Agent Review' | 'History' | 'Cuts' | 'Motion' | 'Color' | 'Inspector';
export interface HelpContext {
  projectOpen: boolean;
  hasMedia?: boolean;
  hasClips?: boolean;
  onOriginal: boolean;
  selection: 'none' | 'audio' | 'picture' | 'other';
  locked: boolean;
  taskActive: boolean;
}
type Lesson = {id:string; group:string; label:string; question:string; count:number};
type Entry = {term:string;aliases:string[]};
type Info = {
  glossary?:Entry[];
  lessons?: Lesson[];
};
type Topic = { id: string; title: string; chapter: string; passages: string[] };
export type Answer = {
  selection?: Selection;
  definition?:HelpWord;
  destinations?:HelpDestination[];
  stepReply?:{title:string;button:string;waiting:boolean};
  localHint?:string;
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
  inviteDismissed:boolean;
}
function LocalSettings({model}:{model: LocalHelp}) {
  const root=useRef<HTMLElement>(null);
  useEffect(()=>mountLocalHelp(root.current!, model, 'OVP Studio'),[model]);
  return <section className="ask-setup" ref={root}/>;
}

const request = <T,>(value: object) => invoke<T>('help_request', {request: JSON.stringify(value)});
const empty: HelpContext = {projectOpen:false, onOriginal:false, selection:'none', locked:false, taskActive:false};

export function suggestions(c: HelpContext) {
  const first = 'How do I make my first video?';
  if (!c.projectOpen) return [first,'How do I try North Atlantic?', 'Where do I create a blank project?'];
  if (c.hasClips===false) return [first, c.hasMedia ? 'How do I put a video on the timeline?' : 'How do I import files?', 'What is a playhead?'];
  return [first, c.selection === 'audio' ? 'How do I duck background music?' : 'How do I do color grading?',
    c.taskActive ? 'How do I undo only the agent’s mix?' : 'How do I export an MP4?'];
}

function Guides({lessons,glossary=[],projectOpen,choose}:{lessons:Lesson[];glossary?:Entry[];projectOpen:boolean;choose:(question:string)=>void}) {
  const [filter,setFilter]=useState('');
  const [section,setSection]=useState('All');
  const terms=filter.toLowerCase().trim().split(/\s+/);
  const words=section==='Guides'?[]:glossary.filter(entry=>{
    const text=[entry.term,...entry.aliases].join(' ').toLowerCase();
    return terms.every(term=>text.includes(term));
  });
  const results=section==='Glossary'?[]:lessons.filter(item=>{
    const text=[item.label,item.question,item.group].join(' ').toLowerCase();
    return terms.every(term=>text.includes(term));
  });
  return <section className="ask-welcome ask-guides">
    <h3>Guides and glossary</h3>
    <p>{projectOpen ? 'Choose a topic, then Show me to follow along. You make every edit.'
      : 'Choose a topic to read the instructions. Open a project to follow along in the editor.'}</p>
    <div className="ask-browse">
      <input type="search" className="text-input" autoFocus aria-label="Find a guide or a word" placeholder="Find a guide or a word"
        value={filter} onChange={e=>setFilter(e.target.value)}/>
      <select aria-label="Browse" value={section} onChange={e=>setSection(e.target.value)}>
        <option>All</option><option>Guides</option><option>Glossary</option>
      </select>
    </div>
    {!results.length && !words.length && <p>No match in this list. Try one word, or ask in your own words in chat.</p>}
    {Array.from(new Set(results.map(item=>item.group)), group=><div key={group}>
      <h4>{group}</h4>
      {results.filter(item=>item.group===group).map(item=>
        <button type="button" key={item.id} title={item.question} onClick={()=>choose(item.question)}>
          {item.label}<small>{item.count} steps ›</small>
        </button>)}
    </div>)}
    {words.length>0 && <div>
      <h4>Glossary</h4>
      {words.map(entry=><button key={entry.term} type="button" onClick={()=>choose('Explain “'+entry.term+'”')}>
        {entry.term}<small>Definition and example ›</small>
      </button>)}
    </div>}
  </section>;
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
  const guideButton=a.stepReply?.waiting && !current ? 'Show me this step' : a.stepReply?.button;
  const excerpts=a.excerpts.map((line,i)=><p key={i} className={a.highlight===i?'ask-highlight':undefined}>{line}</p>);
  return <section className="ask-reply">
    {a.notice && <p className="ask-note" role="status">{a.notice}</p>}
    {a.source && <>
      <span className="ask-caption">{a.definition ? 'Studio glossary' : a.stepReply ? 'Step-by-step guide' : a.mode === 'local' ? 'LFM3 · Local selection' : 'Studio manual'}</span>
      <h3>{a.definition?.term??a.stepReply?.title??a.source.title}</h3>
      {a.definition && <><p>{a.definition.meaning}</p><p className="ask-highlight">{a.definition.example}</p></>}
      {current && a.localHint && <p>{a.localHint}</p>}
      {current && a.hint && <p className="ask-hint">{a.hint}</p>}
      {guide && !!a.destinations?.length ?
        <div className="ask-links">{a.destinations.map(target=>
          <button type="button" key={target.control} className="btn ask-show" onClick={()=>guide(target)}>{guideButton ?? ('Show me · '+target.label+(target.steps && target.steps.length>1 ? ' · '+target.steps.length+' steps' : ''))}</button>
        )}</div> :
        current && !a.destinations?.length && panel && reveal && <button type="button" className="btn ask-reveal" onClick={()=>reveal(panel)}>Open {panel} ↗</button>}
      {a.definition && excerpts.length>0 ? <details>
        <summary>{a.mode==='local'?'In Studio · selected by LFM3':'In Studio'}</summary>{excerpts}
      </details> : excerpts}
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
  bookmark?:{target:HelpDestination;index:number;preparation?:string};
  resume?:AskResume;
  context?: HelpContext; onClose:()=>void; onReveal?:(panel:HelpPanel)=>void;
}) {
  const [bookmark,setBookmark]=useState(initialStep);
  const dialog = useRef<HTMLDialogElement>(null);
  const field = useRef<HTMLInputElement>(null);
  const scroll = useRef<HTMLDivElement>(null);
  const waiting = useRef(false);
  const currentView = useRef(0);
  const [model] = useState(()=>new LocalHelp(request=>invoke('hub_help',{request})));
  const ai=useSyncExternalStore(model.subscribe,model.snapshot);
  const nextTurn = useRef((resume?.turns.at(-1)?.id??-1)+1);
  const [info,setInfo] = useState<Info>();
  const [turns,setTurns] = useState<Turn[]>(resume?.turns??[]);
  const [text,setText] = useState(resume?.text??'');
  const [busy,setBusy] = useState(false);
  const [browsing,setBrowsing] = useState(false);
  const [setup,setSetup] = useState(false);
  const [inviteDismissed,setInviteDismissed] = useState(resume?.inviteDismissed??false);
  const [problem,setProblem] = useState('');
  const [pending,setPending] = useState('');
  const showInvite = ai.status?.available && !ai.status.enabled && !inviteDismissed && !busy && turns.length <= 1;
  const contextKey = JSON.stringify(context);
  useEffect(()=>model.watch(),[model]);
  useEffect(()=>{
    currentView.current++;
    model.cancel();
  },[contextKey,model]);
  useEffect(()=>{
    const el=dialog.current!;
    let current=true;
    el.showModal();
    field.current?.focus();
    void request<Info>({action:'info',editor:'portable'}).then(v=>{if(current)setInfo(v)})
      .catch(()=>{if(current)setProblem('Couldn’t load the guide list. You can still search the manual.')});
    return ()=>{
      current=false;
      currentView.current++;
      el.close();
    };
  },[]);
  useEffect(()=>{
    if(setup || browsing) {scroll.current?.scrollTo(0,0);return}
    const el=scroll.current;
    if(el) {
      const last=el.querySelector('article:last-child');
      el.scrollTop=turns.length===0 && !busy ? 0 : last && !busy
        ? el.scrollTop + last.getBoundingClientRect().top - el.getBoundingClientRect().top - 16
        : el.scrollHeight;
    }
    if(!busy) field.current?.focus({preventScroll:true});
  },[turns.at(-1)?.id,setup,busy,browsing]);

  async function ask(input:string, aboutGuide=false) {
    if (waiting.current || !input.trim()) return;
    waiting.current=true;
    model.cancel();
    const view=currentView.current;
    setProblem('');setBusy(true);
    try {
        const question=input.trim();
        setPending(question);
        const previous=turns.at(-1)?.answer;
        const previousTopic=previous?.source?.id;
        const previousPassages=previous?.passageIds;
        // Only the known lesson ID, absolute step and readiness flag go to
        // the engine. The live editor message stays in this component.
        const pinned=bookmark && (aboutGuide || turns.at(-1)?.id===resume?.turns.at(-1)?.id || previous?.stepReply?.waiting || !previous?.source);
        const target=pinned ? bookmark.target : previous?.destinations?.length===1 ? previous.destinations[0] : undefined;
        const index=pinned ? bookmark.index : target?.start??0;
        const step=target?.lesson && target.steps?.[index] ? {
          lesson:target.lesson, index:(target.offset??0)+index,
          state:pinned ? bookmark.preparation?'blocked':'guiding' : previous?.stepReply?'guiding':'reading'
        } : undefined;
        const reply=await request<Answer>({action:'ask',question:{text:question,previousTopic,previousPassages,step,useModel:model.enabled,context:{...context,editor:'portable'}}});
        const {selection,...manual}=reply;
        const answer=manual.stepReply?.waiting ? {...manual,localHint:bookmark?.preparation} : manual;
        if (view!==currentView.current) return;
        const id=nextTurn.current++;
        setTurns(history=>[...history.slice(-9),{id,text:question,answer,context:contextKey}]);
        if(!aboutGuide)setText('');
        if(selection?.question===question && selection.candidates.length===answer.excerpts.length &&
           selection.candidates.every((line,i)=>line===answer.excerpts[i])) {
          model.choose(selection,highlight=>{
            if(view!==currentView.current)return;
            setTurns(history=>history.at(-1)?.id!==id ? history : history.map(turn=>turn.id===id ?
              {...turn,answer:{...turn.answer,highlight,mode:'local'}} : turn));
          });
        }
    } catch(e) {
      if(view===currentView.current)setProblem(String(e));
    } finally {
      setPending('');
      waiting.current=false;
      setBusy(false);
    }
  }
  function close(){
    currentView.current++;
    model.cancel();
    onClose();
  }
  function toggleSetup(){
    model.cancel();
    setInviteDismissed(true);setSetup(!setup);setProblem('');
  }
  function reveal(panel:HelpPanel){
    if(waiting.current || !onReveal)return;
    onReveal(panel);close();
  }
  return <dialog ref={dialog} className="ask-studio" aria-labelledby="ask-heading"
    onCancel={e=>{e.preventDefault();close()}}
    onClose={e=>{if(dialog.current && !e.currentTarget.open) onClose()}}>
    <header>
      <h2 id="ask-heading">Ask Studio</h2>
      {!setup && !!info?.lessons?.length && <button type="button" className="ask-link" disabled={!!busy}
        onClick={()=>setBrowsing(!browsing)}>{browsing?'Back to chat':'Guides'}</button>}
      {!setup && !browsing && <button className="ask-model" disabled={!!busy || !info} onClick={toggleSetup}>
        {model.title}
      </button>}
      <button className="ask-link" onClick={()=>void invoke('open_editor_help').catch(e=>setProblem(String(e)))}>Manual ↗</button>
      <button className="ask-close" aria-label="Close help" onClick={close}>×</button>
    </header>
    {!browsing && !setup && bookmark && turns.length>0 && onGuide &&
      <div className="ask-resume">
        <div><strong>{(bookmark.target.steps?.[bookmark.index]??bookmark.target).label}</strong>
          <p>{bookmark.preparation ?? (bookmark.target.steps?.[bookmark.index]??bookmark.target).instruction}</p>
          {bookmark.target.lesson && <div className="ask-step-questions">
            {['Where is it?', 'Why this step?', 'That didn’t work', 'What’s next?'].map(prompt=>
              <button className="ask-link" type="button" key={prompt} disabled={!!busy}
                onClick={()=>void ask(prompt,true)}>{prompt}</button>)}
          </div>}
        </div>
        <button type="button" className="btn btn-sm" disabled={!!busy}
          onClick={()=>{if(!waiting.current)onGuide(bookmark.target,{turns,text,inviteDismissed},bookmark.index)}}>
          Resume guide</button>
      </div>}
    <div className="ask-scroll" ref={scroll}>
      {browsing && info?.lessons ? <Guides lessons={info.lessons} glossary={info.glossary} projectOpen={context.projectOpen}
        choose={question=>{setBrowsing(false);void ask(question)}}/>
        : setup ? <LocalSettings model={model}/> : <>
        {turns.length===0 && !busy && <section className="ask-welcome">
          <span className="ask-caption">Offline help · Read only</span>
          <h3>What would you like to make?</h3>
          <p>Describe what you want to do or browse Guides. Choose Show me in a project to follow along at each control.</p>
          <div>{suggestions(context).map(q=><button type="button" key={q} onClick={()=>void ask(q)}>{q}<span aria-hidden>↗</span></button>)}</div>
        </section>}
        <div role="log" aria-label="Help conversation" aria-live="polite">
          {turns.map((turn,i)=><article key={turn.id}>
            <p className="ask-question">{turn.text}</p>
            <Reply answer={turn.answer} current={turn.context===contextKey && i===turns.length-1 && !busy &&
              (!turn.answer.stepReply?.waiting || !!turn.answer.localHint && turn.answer.localHint===bookmark?.preparation)}
              guide={onGuide && context.projectOpen && i===turns.length-1 && !busy ? target=>{if(!waiting.current)onGuide(target,{turns,text,inviteDismissed})}:undefined}
              reveal={onReveal?reveal:undefined}/>
          </article>)}
          {pending && <p className="ask-question">{pending}</p>}
        </div>
        {showInvite && <aside className="ask-invite" aria-label="Optional on-device AI">
          <strong>Let AI help find the right step</strong>
          <p>Neural Hub can highlight a relevant step in longer answers. Your question stays on this computer.</p>
          <div>
            <button className="btn" onClick={toggleSetup}>Explore local AI…</button>
            <button className="ask-link" onClick={()=>setInviteDismissed(true)}>Maybe later</button>
          </div>
        </aside>}
      </>}
    </div>
    {problem && <div role="alert" className="ask-error">{problem}</div>}
    {(busy || ai.choosing) && <div className="ask-progress">
      <span role="status">{busy?'Searching the manual…':'Finding the best step on this computer…'}</span>
      {ai.choosing && <button onClick={()=>model.cancel()} className="btn">Stop</button>}
    </div>}
    {browsing?<footer><button type="button" className="btn" onClick={()=>setBrowsing(false)}>Back to chat</button></footer>:setup?<footer><button className="btn" disabled={!!busy} onClick={toggleSetup}>Back to chat</button></footer>:
      <footer>
        <form onSubmit={e=>{e.preventDefault();void ask(text)}}>
          <input type="text" autoComplete="off" spellCheck={false} ref={field} maxLength={500} aria-label="Ask a question" placeholder={turns.length?'Ask a follow-up…':'How do I…'} disabled={!!busy} value={text} onChange={e=>setText(e.target.value)}/>
          <button className="btn btn-primary" disabled={!text.trim()||!!busy}>Ask</button>
        </form>
        <div className="ask-meta"><span>Local to this device · Chat clears when closed</span>
          {!!turns.length && <button disabled={!!busy} className="ask-link" onClick={()=>{model.cancel();setBookmark(undefined);setTurns([]);setText('');setProblem('')}}>Clear chat</button>}</div>
      </footer>}
  </dialog>;
}
