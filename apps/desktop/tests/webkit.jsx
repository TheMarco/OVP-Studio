import inspectorRegistry from '../../../OVP-Developer-Kit-v5/schemas/inspector.json';
// Run by scripts/verify_webkit.py with the packaged media policy.
import { useRef, useState } from 'react';
import motionCatalog from '../../../crates/ovp-domain/src/motion.json';
import { MotionPanel } from '../src/components/MotionPanel';
import { Inspector } from '../src/components/Inspector';
import { GuideBar, HelpHost } from '../src/components/GuidedHelp';
import { AgentDialogs } from '../src/components/AgentDialogs';
import { AskStudio } from '../src/components/AskStudio';
import { ProjectSettings } from '../src/components/ProjectSettings';
import { NativeModal } from '../src/components/Dialogs';
import { Timeline } from '../src/components/Timeline';
import { CutsPanel, HistoryPanel } from '../src/components/CutsPanel';
import { CollaborationBar } from '../src/components/CollaborationBar';
import { BezierEditor } from '../src/components/BezierEditor';
import { AngleGrid } from '../src/components/AngleGrid';
import { createRoot } from 'react-dom/client';
import { VoiceoverPanel } from '../src/components/VoiceoverPanel';
import { ProxyBatchPanel, useProxyBatch } from '../src/components/ProxyBatchPanel';
import { ProjectIPC } from '../src/projectIPC';
import { EditDesk } from '../src/components/EditDesk';
import { CaptionsPanel } from '../src/components/CaptionsPanel';
import { takeShelf } from '../src/voiceoverTakes';

const root = createRoot(document.querySelector('main'));
const wait = ms => new Promise(resolve => setTimeout(resolve, ms));
async function until(test, label) {
  for (let i = 0; i < 120; i++) {
    const value = test();
    if (value) return value;
    await wait(50);
  }
  throw Error(label + ' missing. ' + document.body.innerText);
}
async function click(label) {
  const button = await until(() => [...document.querySelectorAll('button')]
    .find(b => b.innerText.includes(label) && !b.matches(':disabled')), label);
  button.click();
  await wait(50);
}

function type(field, value) {
  const setter = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(field), 'value').set;
  setter.call(field, value);
  field.dispatchEvent(new Event('input', {bubbles:true}));
}

async function collaborationTimeline() {
  const shot = {name:'Opening', trackId:'v1', source:{kind:'generator'}, enabled:true,
    start:0, length:48, sourceIn:{n:0,d:1}, speed:{n:1,d:1}, effects:{}, effectOrder:[]};
  const sequence = {name:'Main', fps:{n:24,d:1}, width:1920, height:1080, markers:{}, transitions:{},
    trackOrder:['v1'], tracks:{v1:{name:'Picture', kind:'video', enabled:true, locked:false}},
    clips:{shot, ending:{...shot,name:'Ending',start:60}}};
  const tabView = {timeline:{mode:'canvas', zoom:4, left:0}};
  const events = [];
  const render = (revision, cut = 'Original') => root.render(<Timeline cutLabel={cut} tabView={tabView}
    sequence={revision === 4 ? sequence : {...sequence, clips:{shot:{...shot},ending:{...shot,start:70}}}}
    frame={5} totalFrames={1200} selection={['shot']} selectedClipId="shot" waveforms={{}} editMode="place"
    inFrame={null} outFrame={null} participants={[]} snapEnabled={false} showDraftOverlay={false}
    onSelectClip={() => {}} onGesture={ids => {
      events.push('start ' + ids.join());
      return {id:'drag', ready:Promise.resolve(), end:() => events.push('end')};
    }} onMoveClip={async (id,delta,tx) => events.push([revision,id,delta,tx].join(' '))}/>);
  render(4);
  let clip = await until(() => document.querySelector('.clip-block'), 'Opening on the timeline');
  // Synthetic pointer events have no platform capture. Keep the component's
  // real event handlers, threshold, scheduling and cleanup.
  let captured = null;
  function installCapture() {
    clip.setPointerCapture = id => { captured = id; };
    clip.hasPointerCapture = id => captured === id;
  }
  installCapture();
  const pointer = (type, x) => clip.dispatchEvent(new PointerEvent(type, {
    bubbles:true, button:0, buttons:type === 'pointerup' ? 0 : 1,
    pointerId:42, pointerType:'mouse', clientX:x,
  }));
  for (let i=0; i<130; i++) {
    pointer('pointerdown', 40);
    pointer('pointerup', 40);
  }
  await wait(30);
  if (events.length) throw Error('A plain click announced a drag');
  pointer('pointerdown', 40);
  await wait(30);
  pointer('pointermove', 42);
  await wait(30);
  if (events.length) throw Error('Two pixels announced a drag');
  // A background save can refresh the sequence before the drag is announced.
  render(5);
  await wait(40);
  pointer('pointermove', 64);
  await wait(40);
  pointer('pointerup', 64);
  await wait(40);
  const before = events.join('|');
  events.length = 0;
  pointer('pointerdown', 40);
  await wait(30);
  pointer('pointermove', 72);
  pointer('pointerup', 72);
  await wait(40);
  if (before !== 'start shot|4 shot 6 drag|end' || events.join('|') !== 'start shot|5 shot 8 drag|end') {
    throw Error('Drag across refresh [' + before + '], rapid drop [' + events.join('|') + ']');
  }
  for (const cancel of ['escape', 'lost capture', 'cut change']) {
    events.length = 0;
    pointer('pointerdown', 40);
    await wait(30);
    pointer('pointermove', 60);
    await wait(30);
    if (cancel === 'escape') window.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape'}));
    else if (cancel === 'lost capture') pointer('lostpointercapture', 60);
    else render(6, 'Alternate');
    await wait(40);
    pointer('pointerup', 60);
    await wait(40);
    if (events.join('|') !== 'start shot|end') throw Error('Drag survived ' + cancel + ': ' + events.join('|'));
  }
  events.length = 0;
  pointer('pointerdown', 40);
  await wait(30);
  pointer('pointermove', 60);
  await until(() => events.length, 'Drag before scrolling');
  const scroller = document.querySelector('.timeline-scroll');
  scroller.style.cssText = 'width: 600px; overflow: auto';
  scroller.scrollLeft = 1200;
  scroller.dispatchEvent(new Event('scroll'));
  await until(() => !clip.isConnected, 'Clip removed by scrolling');
  if (events.join('|') !== 'start shot|end') throw Error('Drag survived scrolling out of view');
  scroller.scrollLeft = 0;
  scroller.dispatchEvent(new Event('scroll'));
  clip = await until(() => document.querySelector('.clip-block'), 'Opening after scrolling back');
  installCapture();
  events.length = 0;
  pointer('pointerdown', 40);
  await wait(30);
  pointer('pointermove', 64);
  pointer('pointerup', 64);
  await wait(40);
  if (events.join('|') !== 'start shot|6 shot 6 drag|end') throw Error('Drag blocked after scrolling back');
}

async function askStudio() {
  const saved=window.__TAURI_INTERNALS__;
  let counter=0, stopped=false, started=0;
  const calls=[], hubCalls=[];
  const gamma={term:'Gamma',meaning:'Middle tones.',example:'Watch a face.'};
  const starter={id:'quick-start',label:'Make my first video',question:'How do I make my first video?',count:4,group:'Start here'};
  const status={installed:false,ready:false,available:true,enabled:false,revision:'1'};
  window.__TAURI_INTERNALS__={invoke:async (name,args)=>{
    if(name==='hub_help'){
      const req=args.request;
      hubCalls.push(req);
      switch(req.action){
        case 'status':return {...status};
        case 'access':status.enabled=req.enabled;return {...status};
        case 'manage':status.ready=true;status.installed=true;return {opened:true};
        case 'begin':return {ticket:String(++started)};
        case 'poll':return req.ticket==='1'?{state:'pending'}:{state:'ready',choice:1};
        case 'cancel':stopped=true;return {state:'cancelled'};
        default:throw Error('Unexpected Hub action');
      }
    }
    if (name!=='help_request') throw Error('Help sent an editor command');
    const req=JSON.parse(args.request);
    calls.push(req);
    if(req.action==='info') return {lessons:[starter],glossary:[{term:gamma.term,aliases:['midtones']}]};
    if(req.action==='ask'){
      if(req.question.text==='Explain “Gamma”')return {mode:'guide',source:{id:'color',title:'Color grading',chapter:'Picture',passages:['Open Color.']},
        definition:gamma,excerpts:['Open Color.'],scopes:[],related:[],passageIds:[0],destinations:[]};
      if(req.question.text==='Brew espresso?')return {mode:'unknown',source:null,notice:'Unknown question',
        passageIds:[],destinations:[],excerpts:[],scopes:[],related:[]};
      if(req.question.text===starter.question || req.question.step?.lesson===starter.id){
        const step=req.question.step;
        const waiting=step?.state==='blocked';
        const title='Guide answer at '+step?.index+' · '+step?.state;
        return {mode:'guide',stepReply:step?{title,button:waiting?'Show me how to get ready':'Show me this step',waiting}:undefined,source:{id:starter.id,title:starter.label,chapter:'Start',passages:['Start here.']},
          passageIds:[0],excerpts:['Start here.'],hint:null,highlight:null,scopes:[],related:[],panel:'Timeline',
          destinations:[{panel:'Timeline',control:'first-video',lesson:starter.id,offset:0,start:step?.index??1,label:starter.label,steps:[
            {panel:'Media',control:'append',label:'Append',instruction:'Click Append.',need:'media'},
            {panel:'Timeline',control:'ruler',label:'Find a moment',instruction:'Click the ruler.',need:'timeline'},
            {panel:'Toolbar',control:'export',label:'Make a movie',instruction:'Click Export.',need:'timeline'},
            {panel:'Toolbar',control:'delivery-preset',label:'Choose a size',instruction:'Choose Share.'},
          ]}]};
      }
      if(req.question.text==='Save a single frame?'){
        return {mode:'guide',source:{id:'still-frame',title:'Save a still',chapter:'Export',passages:['Use Still PNG.']},
          passageIds:[0],excerpts:['Use Still PNG.'],hint:null,highlight:null,scopes:[],related:[],panel:'Tools',
          destinations:[{panel:'Tools',control:'still',label:'Still PNG',instruction:'Choose a filename.'}]};
      }
      if(req.question.text==='Where can I record a voiceover?'){
        return {mode:'guide',source:{id:'voiceover',title:'Record a voiceover',chapter:'Sound',passages:['Choose Voiceover.']},
          passageIds:[0],excerpts:['Choose Voiceover.'],hint:'Original selection',highlight:null,scopes:[],related:[],panel:'Tools',
          destinations:[{panel:'Tools',control:'voiceover',label:'Voiceover',instruction:'Set your start frame.'}]};
      }
      if(counter++ && (req.question.previousTopic!=='trim-tools' || req.question.previousPassages[1]!==2)) throw Error('Lost follow-up');
      return {mode:'guide',source:{id:'trim-tools',title:'Trim',chapter:'Edit',passages:['First','Roll','Ripple']},
        passageIds:[1,2],excerpts:['Roll','Ripple'],highlight:null,scopes:[],related:[],panel:'Tools',
        selection:req.question.useModel?{question:req.question.text,candidates:['Roll','Ripple']}:undefined};
    }
    throw Error('Unexpected request');
  }};
  let opened;
  try {
    root.render(<AskStudio onClose={()=>{}} onReveal={panel=>{opened=panel}}/>);
    await until(()=>document.querySelector('.ask-invite'),'Local model invitation');
    await click('Maybe later');
    await until(()=>!document.querySelector('.ask-invite'),'Dismissed model invitation');
    await click('Local AI');
    await until(()=>document.querySelector('.ask-setup')?.textContent.includes('1.1 GB'),'Hub setup');
    if(document.querySelector('.ask-setup input') || hubCalls.some(q=>q.action!=='status'))throw Error('Requested access before setup');
    await click('Set up in Neural Hub');
    const opt=await until(()=>document.querySelector('.ask-setup input'),'Per-editor opt-in');
    if(opt.checked || status.enabled)throw Error('Hub setup also enabled Studio');
    opt.focus();
    opt.click();
    await until(()=>status.enabled && document.activeElement?.dataset.local==='access' &&
      !document.activeElement.disabled,'Keyboard focus retained after per-editor setting');
    await click('Back to chat');
    for(const [i,q] of ['How do I ripple trim?', 'Where is that on Windows?'].entries()){
      type(document.querySelector('.ask-studio form input'),q);
      await click('Ask');
      await until(()=>document.querySelectorAll('.ask-reply h3').length===i+1,'Manual reply');
      if(i===0){
        await until(()=>started===1,'Hub model');
        if(!document.querySelector('.ask-reply').textContent.includes('Ripple'))throw Error('Model blocked manual');
        await click('Stop');
        await until(()=>stopped&&!document.querySelector('.ask-progress'),'Model cancelled');
      } else {
        await until(()=>document.querySelector('article:last-child .ask-highlight')?.textContent==='Ripple','New highlight');
        if(document.querySelector('article:first-child .ask-highlight'))throw Error('Rewrote earlier reply');
      }
    }
    if(hubCalls.filter(x=>x.action==='begin').some(x=>Object.keys(x.selection).sort().join()!=='candidates,question') ||
         calls.some(x=>!['info','ask'].includes(x.action)))throw Error('Studio tried to manage its own model or send extra context');
    await click('Local AI');
    document.querySelector('.ask-setup input').click();
    await until(()=>!status.enabled,'Turn off for this editor');
    await click('Back to chat');
    await click('Open Tools');
    if(opened!=='Tools')throw Error('Wrong help destination');

    const project = {projectId:'guide',revision:2,assets:{},mainSequenceId:'main',
      sequences:{main:{fps:{n:24,d:1},tracks:{},trackOrder:[],clips:{},markers:{}}}};
    const unexpected=[];
    const invoke=async (key,args)=>{
      if(key==='proxy_status')return {ready:{},useProxies:false};
      if(key==='studio_request' && args.body.action==='catalog')return {report:motionCatalog};
      if(key==='studio_request' && args?.body?.action==='previewRange' && args.body.command==='status')return {};
      unexpected.push(key+' '+JSON.stringify(args));
      throw Error(key);
    };
    function Guided(){
      const [open,setOpen]=useState(true);
      const [selected,selectClip]=useState(false);
      const tab=useRef(null);
      return <div className="projects-workspace">
        <HelpHost open={open} onOpen={()=>setOpen(true)} onClose={()=>setOpen(false)} onReveal={panel=>tab.current(panel)}
          context={{projectOpen:true,selection:selected?'picture':'none',taskActive:false,locked:false,onOriginal:true}}/>
        <button onClick={()=>selectClip(true)}>Select test clip</button>
        <ProjectIPC.Provider value={invoke}>
          <EditDesk helpTab={tab} directory="doc" project={project} branch="main" frame={0} selection={[]}
            pause={()=>{}} commit={()=>unexpected.push('commit')}>{()=>null}</EditDesk>
        </ProjectIPC.Provider>
      </div>;
    }
    root.render(<Guided/>);
    await until(()=>document.querySelector('.projects-workspace dialog[open]'),'Guided help');
    const field=document.querySelector('.ask-studio form input');
    type(field,'Where can I record a voiceover?');
    await click('Ask');
    await until(()=>document.querySelector('.ask-show'),'Specific voiceover link');
    type(field,'Follow-up draft');
    await click('Show me · Voiceover');
    const section=await until(()=>document.querySelector('details[data-help-active]'),'Highlighted recording section');
    if(!section.open || !section.querySelector('summary')?.textContent.includes('Voiceover'))throw Error('Wrong section');
    await click('Select test clip');
    await click('Ask about this');
    await until(()=>document.querySelector('.ask-studio form input')?.value==='Follow-up draft','Return to help draft');
    if(!document.querySelector('.ask-reply') || document.querySelector('[data-help-active],.ask-hint'))throw Error('Lost answer or stale highlight');
    await click('Resume guide');
    await until(()=>document.querySelector('details[data-help-active=""]')?.open,'Return to the same control');
    await click('Ask about this');
    await until(()=>document.querySelector('.ask-studio form input')?.value==='Follow-up draft','Saved draft after resume');
    type(document.querySelector('.ask-studio form input'),'Save a single frame?');
    await click('Ask');
    await until(()=>document.querySelector('.ask-show')?.textContent.includes('Still PNG'),'New guided answer');
    await click('Show me · Still PNG');
    const still=await until(()=>document.querySelector('button[data-help-active=""]'),'Highlighted nested control');
    if(!still.closest('details')?.open || still.dataset.help!=='still') throw Error('Still PNG not revealed');
    await click('Done');
    if(document.querySelector('.ask-guide,[data-help-active],.ask-studio')||unexpected.length)throw Error('Guide leaked state or took action '+unexpected);
    // A guide can explain adding an effect, but only the user can add it.
    // Once available, the same guide should follow the individual sliders.
    const controls=['temp','tint','saturation','contrast','lift','gamma','gain'];
    const target={control:'color',panel:'Color',label:'Color grading',steps:controls.map(name=>({
      control:'grade-'+name,label:name,instruction:'Look at '+name,detail:'Why adjust '+name,
      terms:name==='temp'?[{term:'Temp',meaning:'Temperature.',example:'Watch white.'},gamma]:[gamma]
    }))};
    const registry={'color.grade':inspectorRegistry['color.grade'],'color.lut':inspectorRegistry['color.lut']};
    let adds=0;
    function GradeGuide(){
      const [added,add]=useState(false);
      const clip={name:'Take', trackId:'v1', source:{kind:'generator'},enabled:true,start:0,length:48,
        sourceIn:{n:0,d:1},speed:{n:1,d:1},effects:added?{grade:{type:'color.grade',params:{}}}:{},effectOrder:added?['grade']:[]};
      const sequence={tracks:{v1:{kind:'video',name:'Picture'}},clips:{take:clip}};
      return <div className="projects-workspace">
        <GuideBar target={target} back={()=>{}} done={()=>{}}/>
        <div data-guide-host="right"/>
        <Inspector sequence={sequence} clip={clip} selection={['take']} clipId="take" registry={registry}
          onAddEffect={()=>{adds++;add(true)}} onUpdateParam={()=>unexpected.push('parameter change')}
          onRemoveEffect={()=>unexpected.push('effect removal')}/>
      </div>
    }
    root.render(<GradeGuide/>);
    const focused=id=>until(()=>document.querySelector('[data-help-active]')?.dataset.help===id,id);
    await focused('grade-add');
    if(document.querySelector('#add-effect-select option[value="color.lut"]'))throw Error('Cannot create a LUT without a file');
    if(adds || !document.querySelector('.ask-guide-steps button:last-child').disabled)throw Error('Skipped required grade setup');
    await click('+ Add');
    await focused('grade-temp');
    if(!document.querySelector('[data-guide-host="right"] .ask-guide'))throw Error('Guide is away from the inspector');
    const words=document.querySelector('select[aria-label="Explain a word in this step"]');
    words.value='1';
    words.dispatchEvent(new Event('change',{bubbles:true}));
    await until(()=>document.querySelector('.ask-guide')?.innerText.includes('Watch a face.'),'Inline example');
    await click('Show step');
    await until(()=>document.querySelector('.ask-guide')?.textContent.includes('Look at temp'),'Resume after word');
    await click('Why?');
    await until(()=>document.querySelector('.ask-guide')?.textContent.includes('Why adjust temp'),'Explain this step');
    for(const next of controls.slice(1)){
      await click('Next');
      await focused('grade-'+next);
      if(document.querySelectorAll('[data-help-active]').length!==1)throw Error('Stale highlight');
    }
    await click('Previous');
    await focused('grade-gamma');
    if(!document.querySelector('.ask-guide')?.textContent.includes('Look at gamma'))throw Error('Explanation carried over');
    await click('Gamma?');
    await until(()=>document.querySelector('.ask-guide')?.innerText.includes('Middle tones.'),'One-click definition');
    await click('Next');
    await focused('grade-gain');
    if(document.querySelector('.ask-guide')?.innerText.includes('Watch a face.'))throw Error('Word carried over');
    if(adds!==1 || unexpected.length)throw Error('Guide changed the grade');

    const gain={control:'fx:audio.gain:db',label:'Clip volume',panel:'Inspector',instruction:'Find db'};
    const entered=[];
    function GainGuide(){
      const [added,add]=useState(false);
      const [multiple,multi]=useState(true);
      const fx={type:'audio.gain',enabled:true,params:{db:0}};
      const effects={ovp_level:fx, duck_voice:fx, curve:{...fx,params:{db:{keys:[{at:0,value:2}]}}},
        ...(added ? {manual:fx} : {})};
      const clip={name:'Music', trackId:'a', source:{kind:'asset'}, enabled:true,start:0,length:96000,
        sourceIn:{n:0,d:1},speed:{n:1,d:1},effects,effectOrder:Object.keys(effects)};
      const sequence={tracks:{a:{kind:'audio',name:'Music'}},clips:{song:clip,other:clip}};
      return <div className="projects-workspace">
        <GuideBar target={gain} back={()=>{}} done={()=>{}}/>
        <div data-guide-host="right"/>
        <button onClick={()=>multi(false)}>Choose one</button>
        <Inspector sequence={sequence} clip={clip} selection={multiple?['song','other']:['song']} clipId="song"
          registry={{'audio.gain':inspectorRegistry['audio.gain']}}
          onAddEffect={()=>{adds++;add(true)}} onUpdateParam={(...args)=>entered.push(args)}
          onRemoveEffect={()=>unexpected.push('effect removal')}/>
      </div>
    }
    root.render(<GainGuide/>);
    await focused('effects-many');
    await until(()=>document.querySelector('.ask-guide')?.textContent.includes('just one clip'),'Guard multi-clip effect');
    await click('Choose one');
    await focused('effects');
    await until(()=>document.querySelector('.ask-guide')?.textContent.includes('choose audio.gain'),'Offer a separate gain');
    await click('+ Add');
    await focused('fx:audio.gain:db');
    if(!document.querySelector('[data-help-active] #fx-manual-db')||adds!==2||unexpected.length)
      throw Error('Guide pointed at an existing curve or took action');

    const numeric=document.querySelector('#fx-manual-db');
    numeric.focus();
    // A number input is empty while the first minus or decimal is incomplete.
    for(const text of ['', '-2', '-2.5']){type(numeric,text);await wait(20)}
    if(entered.length)throw Error('Partial gain value saved '+JSON.stringify(entered));
    numeric.dispatchEvent(new KeyboardEvent('keydown',{key:'Enter',bubbles:true}));
    await until(()=>entered.length===1,'Apply typed gain once');
    if(entered[0].join()!=='song,manual,db,-2.5')throw Error('Typed gain sent to wrong control');
    numeric.focus();type(numeric,'5');
    numeric.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape',bubbles:true}));
    await wait(30);
    if(entered.length!==1)throw Error('Saved cancelled number');

    if(!document.querySelector('.ask-guide').textContent.includes('Press Enter'))throw Error('Missing number instruction');
    numeric.focus();
    numeric.dispatchEvent(new KeyboardEvent('keydown',{key:'ArrowDown',bubbles:true,cancelable:true}));
    await until(()=>entered.length===2,'Step value with arrow key');
    if(document.activeElement!==numeric || !(entered[1][3]<0))throw Error('Stepping lost focus or failed to change the value');
    numeric.blur();
    await wait(30);
    if(entered.length!==2)throw Error('Blur repeated an arrow edit');

    // A guide can be opened or resumed on any step. Verify the actual
    // pieces on the video track before pointing at the Remove button.
    function SplitGuide({lesson,at,ids,chosen,sound}){
      const piece=(start)=>({source:{kind:'asset',assetId:'take',streamId:'v'},start,length:24,
        sourceIn:{n:start/24,d:1},speed:{n:1,d:1},trackId:'v',effects:{}});
      const clips=Object.fromEntries(ids.map(id=>[id,piece(id*24)]));
      if(sound){
        clips[at].linkGroup='pair';
        clips.sound={trackId:'a',linkGroup:'pair',start:sound==='whole'?0:48000,
          length:sound==='whole'?144000:48000};
      }
      const sequence={fps:{n:24,d:1},tracks:{v:{kind:'video'},a:{kind:'audio'}},clips};
      const remove={control:'remove-clip',panel:'Timeline',instruction:'Remove the unwanted piece'};
      return <div className="projects-workspace">
        <GuideBar target={{...remove,lesson,steps:[remove,{...remove,control:'ruler',instruction:'Check the join'}]}}
          context={{selection:'picture'}} back={()=>{}} done={()=>{}}
          timeline={{sequence,isVideo:true,selected:at,selection:chosen}}/>
        <span data-guide-host="timeline"/>
        <button data-help="timeline">Clips</button>
        <button data-help="ruler">Ruler</button>
        <button data-help="remove-clip" onClick={()=>unexpected.push('removed')}>Remove</button>
      </div>
    }
    root.render(<SplitGuide lesson="trim-start" at="0" ids={[0]}/>);
    await focused('timeline');
    root.render(<SplitGuide lesson="trim-start" at="0" ids={[0,1]}/>);
    await focused('remove-clip');
    root.render(<SplitGuide lesson="cut-middle" at="1" ids={[0,1]}/>);
    await focused('timeline');
    root.render(<SplitGuide lesson="cut-middle" at="1" ids={[0,1,2]}/>);
    await focused('remove-clip');
    root.render(<SplitGuide lesson="cut-middle" at="1" chosen={['1','2']} ids={[0,1,2]}/>);
    await focused('timeline');
    root.render(<SplitGuide lesson="cut-middle" at="1" ids={[0,1,2]}/>);
    await focused('remove-clip');
    root.render(<SplitGuide lesson="cut-middle" at="1" ids={[0,1,2]} sound="whole"/>);
    await focused('timeline');
    root.render(<SplitGuide lesson="cut-middle" at="1" ids={[0,1,2]} sound="split"/>);
    await focused('remove-clip');
    root.render(<SplitGuide lesson="cut-middle" at={null} ids={[0,2]}/>);
    await focused('timeline');
    await click('Next');
    await focused('ruler');
    if(unexpected.length)throw Error('Guide took an editing action');

    function ReferenceGuide(){
      const [at,move]=useState(100);
      const sequence={tracks:{a1:{kind:'audio'},a2:{kind:'audio'}},
        clips:{music:{trackId:'a1',start:0,length:100},voice:{trackId:'a2',start:at,length:100}}};
      const first={control:'reference',panel:'Tools',need:'audio',instruction:'Choose speech'};
      return <div className="projects-workspace">
        <GuideBar target={{...first,steps:[first,{control:'duck-apply'}]}} back={()=>{}} done={()=>{}}
          context={{selection:'audio'}} timeline={{sequence,selected:'music'}}/>
        <button data-help="timeline" onClick={()=>move(80)}>Overlap</button>
        <select data-help="reference"><option>Voice</option></select>
      </div>;
    }
    root.render(<ReferenceGuide/>);
    await focused('timeline');
    if(!document.querySelector('.ask-guide').textContent.includes('same time'))throw Error('No overlap check');
    await click('Overlap');
    await focused('reference');

    function FadeGuide(){
      const [mode,set]=useState(0);
      const mix={type:'motion.blend',enabled:mode===2,params:{mode:'normal',mix:1}};
      const clip={name:'Intro',trackId:'v',start:0,length:48,source:{kind:'asset'},enabled:true,
        effects:mode ? {blend:mix} : {},effectOrder:mode?['blend']:[]};
      const sequence={tracks:{v:{kind:'video',enabled:true}},clips:{take:clip}};
      const step={control:'motion:motion.blend:mix',panel:'Motion',need:'picture',instruction:'Check the mix value'};
      return <div className="projects-workspace">
        <GuideBar target={{...step,steps:[step]}} back={()=>{}} done={()=>{}}
          context={{selection:'picture',hasClips:true}} timeline={{sequence,selected:'take',frame:8,isVideo:true}}/>
        <button onClick={()=>set(mode+1)}>Next test layer</button>
        <div data-guide-host="right"/>
        <ProjectIPC.Provider value={invoke}>
          <MotionPanel project={{...project,sequences:{main:sequence}}} selected="take" frame={8} branch="main" snap="Off"/>
        </ProjectIPC.Provider>
      </div>;
    }
    root.render(<FadeGuide/>);
    await focused('motion-effects');
    if(!document.querySelector('.motion-panel [data-help="shaders"]') || !document.querySelector('[data-help="vision-setup"]'))
      throw Error('Motion panel is missing the Shader Studio or Vision setup anchor');
    if(!document.querySelector('.ask-guide').textContent.includes('Layer blend'))throw Error('No blend setup hint');
    await click('Next test layer');
    await focused('motion-toggle:blend');
    if(!document.querySelector('[data-help-active]').closest('details')?.open)throw Error('Disabled blend hidden');
    await click('Next test layer');
    await focused('motion-row:blend:mix');
    if(!document.querySelector('[data-help-active] [aria-label="mix"]')||unexpected.length)
      throw Error('Motion guide did not reveal mix without making a change');

    // Exercise the production connection dialog. A real permission
    // request must take precedence, even halfway through a setup tour.
    let requests=[];
    const pairing=async(name,args)=>{
      if(name==='agent_requests')return {requests};
      if(name==='agent_configure' && args?.install===false)return false;
      if(name==='pairing_list_grants')return [];
      unexpected.push(name);throw Error(name);
    };
    function AgentGuide(){
      const [open,setOpen]=useState(false);
      const steps=['connect','pair-install','pair-prompt','pair-access'].map(control=>({
        control,panel:'Toolbar',instruction:'Check '+control,label:control,
      }));
      return <div className="projects-workspace">
        <GuideBar target={{...steps[0],steps}} back={()=>{}} done={()=>{}}/>
        <button data-help="connect" onClick={()=>setOpen(true)}>Open test setup</button>
        <ProjectIPC.Provider value={pairing}>
          <AgentDialogs open={open} onClose={()=>setOpen(false)} notify={()=>{}} onChanged={()=>{}} onDraft={()=>{}}/>
        </ProjectIPC.Provider>
      </div>;
    }
    root.render(<AgentGuide/>);
    await focused('connect');
    await click('Open test setup');
    await focused('pair-install');
    await click('Next');
    await focused('pair-prompt');
    await click('Next');
    await focused('pair-access');
    requests=[{id:'request1',name:'Example',launcher:'Test',project:'Demo'}];
    await until(()=>document.querySelector('dialog[open]')?.textContent.includes('Allow project access?'),'Access request');
    if(document.querySelector('dialog[open] .ask-guide,dialog[open] [data-help-active]')||unexpected.length)
      throw Error('Guide interfered with access review '+unexpected);
    requests=[];
    await focused('pair-access');
    if(unexpected.length)throw Error('Guide answered an access request '+unexpected);

    function AdvancedGuide({mask}){
      const [open,setOpen]=useState(false), [loaded,load]=useState(false);
      const steps=(mask ? ['mask-frame'] : ['shaders','shader-find','shader-mix']).map(control=>({
        control,panel:mask?'Tools':'Motion',instruction:'Check '+control,label:control,
      }));
      return <div className="projects-workspace">
        <GuideBar target={{...steps[0],steps}} back={()=>{}} done={()=>{}}/>
        <div data-guide-host="right"/><div data-guide-host="left"/>
        <button data-help="shaders" onClick={()=>setOpen(true)}>Shader gallery</button>
        <button data-help="compare-current" onClick={()=>load(true)}>Grab the frame</button>
        {mask && loaded && <div data-help="mask-frame">Outline the shot</div>}
        {open && <NativeModal open title="Looks" onClose={()=>setOpen(false)}>
          <div data-guide-host="shaders"/>
          <button data-help="shader-find" onClick={()=>load(true)}>Pick a look</button>
          {loaded && <div data-help="shader-mix">Mix</div>}
          <button onClick={()=>setOpen(false)}>Close gallery</button>
        </NativeModal>}
      </div>;
    }
    root.render(<AdvancedGuide/>);
    await focused('shaders');
    if(document.querySelector('dialog[open]'))throw Error('Help opened the shader gallery without a click');
    await click('Shader gallery');
    await focused('shader-find');
    if(!document.querySelector('dialog[open] .ask-guide')?.textContent.includes('End guide'))throw Error('Ambiguous shader close button');
    if(!document.querySelector('dialog[open] .ask-guide'))throw Error('Shader help behind the modal');
    await click('Next');
    await until(()=>document.querySelector('.ask-guide')?.textContent.includes('Open a look'),'Choose a shader first');
    await click('Pick a look');
    await focused('shader-mix');
    await click('Close gallery');
    await focused('shaders');
    await click('Shader gallery');
    await focused('shader-mix');
    root.render(<AdvancedGuide key="mask" mask/>);
    await focused('compare-current');
    if(!document.querySelector('.ask-guide')?.textContent.includes('Grab current'))throw Error('No frame setup');
    await click('Grab the frame');
    await focused('mask-frame');

    function ListenGuide({frame=0,absent,muted,disabled,second,playing,picture}){
      const step={control:'ruler',panel:'Timeline',instruction:'Pause first',detail:'Explanation',
        checks:{empty:'No recording',gap:'In a gap',muted:'Row off',disabled:'Clip off',ready:'Recording here'}};
      const tick={trackId:'a1',start:picture?0:2001,length:1,enabled:!disabled,effects:{}};
      const layer={...tick,enabled:true,effects:{a:{enabled:true,type:'motion.adjustment'}}};
      const sequence={fps:{n:24000,d:1001},tracks:{a1:{kind:picture?'video':'audio',enabled:!muted}},
        clips:{...(picture?{layer}:{}),...(absent?{}:{tick}),...(second?{second:{...tick,enabled:true}}:{})}};
      return <div className="projects-workspace">
        <GuideBar target={{...step,control:picture?'check-picture':'check-sound',steps:[step]}} timeline={{frame,sequence,playing}} back={()=>{}} done={()=>{}}/>
        <div data-guide-host="timeline"/><button data-help="ruler">Time ruler</button>
      </div>;
    }
    for(const [props,expected] of [[{absent:true},'No recording'],[{},'Recording here'],[{frame:1},'In a gap'],
      [{muted:true},'Row off'],[{disabled:true},'Clip off'],[{disabled:true,second:true},'Recording here'],[{playing:true},'Pause first'],
      [{picture:true,absent:true},'No recording'],[{picture:true,disabled:true},'Clip off'],[{picture:true},'Recording here']]){
      root.render(<ListenGuide {...props}/>);
      await until(()=>document.querySelector('.ask-guide [role="status"]')?.textContent===expected,'Playback advice '+expected);
    }

    function CompareGuide({branches}){
      const step={panel:'Cuts',control:'cut-alternates',instruction:'Check the comparison.'};
      return <div className="projects-workspace">
        <GuideBar target={{...step,steps:[step]}} back={()=>{}} done={()=>{}}/>
        <div data-guide-host="right"/>
        <CutsPanel branches={branches} activeBranch="main" onNew={()=>unexpected.push('Created alternate')}/>
      </div>;
    }
    root.render(<CompareGuide branches={['main']}/>);
    await focused('cut-create');
    if(!document.querySelector('.ask-guide')?.textContent.includes('only one cut'))throw Error('Missing alternate prerequisite');
    root.render(<CompareGuide branches={['main','alternate']}/>);
    await focused('cut-alternates');
    if(!document.querySelector('[data-help-active]')?.textContent.includes('Compare Cuts') || unexpected.length)
      throw Error('Compare points at wrong cut');

    function FormatGuide({revision}) {
      const [open,show]=useState(false);
      const steps=['settings','format-size','format-rate','format-apply'].map(control=>({
        control,panel:'Toolbar',instruction:'Check this control',label:control,
      }));
      return <div className="projects-workspace">
        <GuideBar target={{...steps[0],steps}} back={()=>{}} done={()=>{}}/>
        <button data-help="settings" onClick={()=>show(true)}>Project Settings</button>
        {open && <ProjectSettings project={{...project,revision,schemaVersion:'5.0',name:'Practice',
          sequences:{main:{...project.sequences.main,width:1920,height:1080,transitions:{}}}}} branch="main"
          onClose={()=>show(false)} onApply={()=>unexpected.push('Applied settings')}/>}
      </div>;
    }
    root.render(<FormatGuide revision={2}/>);
    await focused('settings');
    await click('Project Settings');
    await focused('format-size');
    if(!document.querySelector('[data-guide-host="settings"] .ask-guide'))throw Error('Settings guide behind dialog');
    await click('Next');
    await focused('format-rate');
    root.render(<FormatGuide revision={3}/>);
    await until(()=>document.querySelector('.ask-guide')?.textContent.includes('Read the warning'),'Changed settings guard');
    if(!document.querySelector('.ask-guide-steps button:last-child').disabled || unexpected.length)throw Error('Stale settings could be applied');
    await click('Cancel');
    await focused('settings');

    function PreviewGuide({movie=false}){
      const [inFrame,setIn]=useState(null),[outFrame,setOut]=useState(1);
      const step={control:movie?'export':'preview-render',panel:movie?'Toolbar':'Tools',need:'timeline',instruction:'Render the section'};
      return <div className="projects-workspace">
        <div data-guide-host="timeline"/>
        <GuideBar target={{...step,steps:movie?[step,{control:'delivery-range',panel:'Toolbar'}]:[step]}} back={()=>{}} done={()=>{}}
          context={{selection:'none',hasClips:true}} timeline={{inFrame,outFrame}}/>
        <button data-help="mark-in" onClick={()=>setIn(2)}>Mark start</button>
        <button data-help="mark-out" onClick={()=>setOut(2)}>Mark end</button>
        <button data-help={step.control}>Render</button>
      </div>;
    }
    for(const movie of [false,true]){
      root.render(<PreviewGuide key={String(movie)} movie={movie}/>);
      await focused('mark-in');
      if(!document.querySelector('[data-guide-host="timeline"] .ask-guide'))throw Error('Range guidance missing near timeline');
      await click('Mark start');
      await focused('mark-out');
      await click('Mark end');
      await focused(movie?'export':'preview-render');
    }

    function Starter(){
      const [visible,setVisible]=useState(true);
      const [open,setOpen]=useState(true);
      const [exporting,show]=useState(false);
      const [hasClips,setClips]=useState(true);
      const [hasMedia,setMedia]=useState(true);
      const [importing,pick]=useState(false);
      return <div className="projects-workspace">
        <HelpHost open={open} onOpen={()=>setOpen(true)} onClose={()=>setOpen(false)}
          context={{projectOpen:true,selection:'none',hasMedia,hasClips,onOriginal:true,taskActive:false,locked:false}}/>
        <div data-guide-host="left"/><button data-help="append" onClick={()=>setClips(true)}>Append video</button>
        <div data-guide-host="timeline"/>{visible && <button data-help="ruler">Time ruler</button>}
        <button onClick={()=>setVisible(!visible)}>Toggle test ruler</button>
        <button onClick={()=>setOpen(true)}>Open test help</button>
        <button onClick={()=>setClips(false)}>Clear test timeline</button>
        <button onClick={()=>setMedia(false)}>Empty test bin</button>
        <button data-help="import" onClick={()=>pick(true)}>Import video</button>
        {importing && <NativeModal open title="Import" onClose={()=>pick(false)}>
          <div data-guide-host="import"/>
          <button data-help="import-select" onClick={()=>{pick(false);setMedia(true)}}>Browse for a recording</button>
        </NativeModal>}
        <button data-help="export" onClick={()=>show(true)}>Export video</button>
        {exporting && <NativeModal open title="Export" onClose={()=>show(false)}>
          <div data-guide-host="export"/><select aria-label="Preset" data-help="delivery-preset"><option>Share</option></select>
        </NativeModal>}
      </div>
    }
    root.render(<Starter/>);
    await click('Guides');
    const lookup=await until(()=>document.querySelector('.ask-guides input'),'Find a word');
    type(lookup,'midtones');
    await click('Gamma');
    await until(()=>document.querySelector('.ask-reply')?.innerText.includes('Watch a face.'),'Glossary answer with example');
    await click('Guides');
    const search=await until(()=>document.querySelector('.ask-guides input'),'Find a guide');
    type(search,'nothing');
    await until(()=>!document.querySelector('.ask-guides button'),'Filter guide list');
    type(search,'first');
    await click('Make my first video');
    await click('Show me · Make my first video');
    await focused('ruler');
    if(!document.querySelector('[data-guide-host="timeline"] .ask-guide'))throw Error('Guide away from the ruler');
    await click('Toggle test ruler');
    await until(()=>document.querySelector('.ask-guide')?.innerText.includes('isn’t visible'),'Hidden test ruler');
    await click('Ask about this');
    await click('What’s next?');
    await until(()=>document.querySelector('.ask-show')?.textContent==='Show me how to get ready','Blocked step action');
    await click('Show me how to get ready');
    await click('Toggle test ruler');
    await focused('ruler');
    await click('Open test help');
    await until(()=>document.querySelector('.ask-show')?.textContent==='Show me this step','No stale action');
    if(document.querySelector('article:last-child .ask-reply')?.innerText.includes('isn’t visible'))
      throw Error('Stale advice with same selection');
    await click('Resume guide');
    await focused('ruler');
    await click('Clear test timeline');
    await focused('append');
    if(!document.querySelector('.ask-guide-steps button:last-child').disabled)throw Error('Missing prerequisite');
    await click('Ask about this');
    await until(()=>document.querySelector('.ask-resume p')?.textContent.includes('Append'),'Actual prerequisite in chat');
    type(document.querySelector('.ask-studio form input'),'A question in progress');
    await click('What’s next?');
    await until(()=>document.querySelector('article:last-child h3')?.textContent==='Guide answer at 1 · blocked','Question respects prerequisites');
    if(!document.querySelector('article:last-child .ask-reply').textContent.includes('Append') ||
        document.querySelector('.ask-studio form input').value!=='A question in progress' ||
        JSON.stringify(calls.at(-1)).includes('Append'))throw Error('Step lost a draft or sent editor details');
    await click('Resume guide');
    await focused('append');
    await click('Empty test bin');
    await focused('import');
    await click('Import video');
    await focused('import-select');
    const hint=await until(()=>document.querySelector('dialog[open] .ask-guide'),'Import guidance');
    if(!hint.innerText.includes('Click Browse') || hint.innerText.includes('ruler') || hint.querySelector('.ask-why'))
      throw Error('Prerequisite import showed the timeline instructions');
    await click('Browse for a recording');
    await focused('append');
    await click('Append video');
    await focused('ruler');
    await click('Next');
    await focused('export');
    await click('Open test help');
    await until(()=>document.querySelector('.ask-resume strong')?.textContent==='Make a movie','F1 kept current guide step');
    type(document.querySelector('.ask-studio form input'),'Brew espresso?');
    await click('Ask');
    await until(()=>document.querySelector('article:last-child')?.textContent.includes('Unknown question'),'Unknown in guide');
    type(document.querySelector('.ask-studio form input'),'What’s next?');
    await click('Ask');
    await until(()=>document.querySelector('article:last-child h3')?.textContent==='Guide answer at 2 · guiding','Typed step question');
    await click('Show me this step');
    await focused('export');
    if(document.querySelector('dialog[open]'))throw Error('Guide opened export automatically');
    await click('Export video');
    await focused('delivery-preset');
    await until(()=>document.querySelector('dialog[open] .ask-guide'),'Guide must move inside the export dialog');
    if(!document.querySelector('.ask-guide-steps button:first-child').disabled)throw Error('Leaving modal through guide');
    await click('Close');
    await focused('export');
    await click('Done');
    if(document.querySelector('.ask-guide,[data-help-active]'))throw Error('Export highlight leaked');

  } finally {
    root.render(null);
    await wait(50);
    if(saved===undefined)delete window.__TAURI_INTERNALS__;
    else window.__TAURI_INTERNALS__=saved;
  }
}

async function collaborationPanels() {
  const selected = [];
  const item = {actor:'agent',runId:'run',paths:[],transactionId:'sync',branchId:'rough'};
  root.render(<HistoryPanel native activeBranch="rough" history={[
    {...item,revision:9,previousRevision:7}, {...item,branchId:'main',revision:7,previousRevision:5},
  ]} onRecover={(action,revision) => selected.push([action,revision])}/>);
  await click('Compare task');
  await click('Revert mix');
  await click('Restore checkpoint');
  await click('Restore r7');
  if (JSON.stringify(selected) !== JSON.stringify([['compare',9],['audio',9],['checkpoint',9],['restore',7]]) ||
      document.querySelectorAll('.diff-item')[1].querySelector('button')) throw Error('Wrong recovery target');
  let command;
  const agent = {actor:'agent',runId:'run',label:'Operator',task:'Balance',colorIndex:2,clipIds:['shot'],preview:[]};
  root.render(<CollaborationBar participants={[agent]} showPreviews onTogglePreviews={() => {}}
    onControl={(target,action) => {command = target.runId + ' ' + action;}}/>);
  await click('Pause');
  if (command !== 'run pause') throw Error('Wrong pause target');
}

async function bezierDecimal() {
  let x;
  function Graph() {
    const [points, setPoints] = useState([0.42, 0, 0.58, 1]);
    x = points[0];
    return <BezierEditor points={points} onChange={setPoints}/>;
  }
  root.render(<Graph/>);
  const field = await until(() => document.querySelector('input[aria-label="X1"]'), 'Bézier X1');
  field.focus();
  field.select();
  // Insert individual characters so Chrome goes through its transient "."
  // state. Assigning the final value in one event would miss the regression.
  for (const char of '.25') {
    document.execCommand('insertText', false, char);
    await wait(20);
    if (char === '.' && x !== 0.42) throw Error('Incomplete decimal moved the handle to ' + x);
  }
  field.blur();
  await wait(20);
  if (x !== 0.25 || Number(field.value) !== 0.25) throw Error('Bézier .25 became ' + x);
  field.focus();
  field.select();
  document.execCommand('delete');
  field.blur();
  await wait(20);
  if (x !== 0.25 || Number(field.value) !== 0.25) throw Error('Blank coordinate reset the handle');
}

async function captionCorrections() {
  const first = {clipId:'cue1', text:'Hello', start:2, end:12};
  const next = {clipId:'cue2', text:'world', start:12, end:31};
  let cues = [first, next];
  let correction, tracks=[];
  const request = async body => {
    switch(body.action) {
      case 'captions': return {tracks:tracks.map(t=>({...t,cues}))};
      case 'mergeCaption': cues = [{...first, text:'Hello\nworld', end:31}]; break;
      case 'splitCaption': cues = [first, next]; break;
      case 'editCaption': correction = body; break;
      default: throw Error(body.action);
    }
    return {applied:true};
  };
  const step={control:'cue-time',panel:'Captions',label:'Timing',instruction:'Adjust Start'};
  const render = revision => root.render(<div className="projects-workspace">
    <GuideBar target={{...step,steps:[step]}} back={()=>{}} done={()=>{}}/>
    <div data-guide-host="left"/>
    <CaptionsPanel request={request} revision={revision} frame={12} seek={()=>{}}/>
  </div>);
  const focused=id=>until(()=>document.querySelector('[data-help-active]')?.dataset.help===id,id);
  render(0);
  await focused('captions');
  if(correction || document.querySelector('textarea'))throw Error('Caption help started an edit');
  tracks=[{trackId:'cc', name:'English', enabled:true,locked:true}];
  render(1);
  await focused('cue-track');
  tracks[0].locked=false;
  render(2);
  await focused('cue-list');
  await click('f2–f12');
  await focused('cue-time');
  await click('Merge with next');
  await click('Apply correction');
  if (correction?.text !== 'Hello\nworld' || correction.start !== 2 || correction.end !== 31)
    throw Error('Correction reused pre-merge fields '+JSON.stringify(correction));
  await click('Split at playhead');
  await click('Apply correction');
  if (correction?.text !== 'Hello' || correction.end !== 12)
    throw Error('Correction reused pre-split fields');
  const field = document.querySelector('textarea');
  type(field, 'Unsaved');
  render(3);
  await wait(100);
  if (document.querySelector('textarea')?.value !== 'Unsaved') throw Error('Unrelated revision overwrote draft');
  cues = [next];
  render(4);
  await focused('cue-list');
  await until(()=>!document.querySelector('textarea'), 'Deleted cue cleared');
}

async function previewAndLeveling() {
  const track = {kind:'audio', name:'A1', enabled:true, locked:false};
  const clip = {name:'Mic', start:0, length:96000, trackId:'a', effects:{}, effectOrder:[],
    source:{kind:'asset', assetId:'mic', streamId:'voice'}};
  const seq = {fps:{n:24,d:1}, tracks:{a:track}, trackOrder:['a'], clips:{take:clip}, markers:{}, transitions:{}};
  const project = {projectId:'film',assets:{mic:media('Mic')},revision:1,mainSequenceId:'main',sequences:{main:seq}};
  const calls = [];
  let state = 'idle';
  let otherRanges = 1;
  const invoke = async (command, args) => {
    if (command === 'proxy_status') return {ready:{}, useProxies:false};
    if (command !== 'studio_request') throw Error(command);
    const body = args.body;
    calls.push(body);
    if (body.action === 'previewRange') {
      if (body.command === 'clearProject') otherRanges = 0;
      state = ({render:'rendering',cancel:'cancelled',clear:'idle'})[body.command] || state;
      return {revision:1,report:{state,start:4,end:10,total:6,ready:0,ranges:state==='idle'?0:1,bytes:512,
        otherRanges,otherBytes:otherRanges*291*1280*720*4}};
    }
    if (body.action === 'levelAudio') return {revision:1, report:{minDb:-3,maxDb:7}};
    throw Error(body.action);
  };
  root.render(<ProjectIPC.Provider value={invoke}><EditDesk key="preview" directory="proj"
    project={project} branch="main" frame={7} inFrame={4} out={9} selected="take" selection={[]} pause={()=>{}}>
    {()=>null}</EditDesk></ProjectIPC.Provider>);
  await click('Tools');
  const open = name => [...document.querySelectorAll('summary')].find(el=>el.textContent===name).click();
  open('Background preview');
  await until(()=>calls.some(c=>c.command==='status'), 'Initial preview status');
  await until(()=>document.body.innerText.includes('Other cuts and sequences reserve 1024 MiB'), 'Shared preview budget');
  await click('Clear all project previews');
  await until(()=>!otherRanges && !document.body.innerText.includes('Clear all project previews'), 'Clear other cuts from an idle cut');
  await click('Render preview');
  const job = calls.find(c=>c.command==='render');
  if (job?.start!==4 || job?.end!==10) throw Error('Preview dropped the inclusive Out frame');
  await click('Cancel preview');
  await click('Clear previews');
  open('Dynamic loudness');
  await click('Check gain');
  await until(()=>document.body.innerText.includes('Gain -3.0 to 7.0 dB'), 'Gain report');
  await click('Apply leveling');
  const edits=calls.filter(c=>c.action==='levelAudio');
  if (edits.length!==2 || edits[0].apply || edits[1].apply!==true || edits[1].clipId!=='take'
    || edits[1].targetLufs!==-18 || edits[1].maxGainDb!==9) throw Error('Unexpected leveling settings');
}

async function retryVoicePlacement() {
  const scope = JSON.stringify(['doc', 'film', 'main', 'main']);
  const id = takeShelf.keep(scope, new Uint8Array([1,2,3]), 17, 1);
  let imports = 0, revision = 1, attempts = 0, clips = 0;
  const seq = {fps:{n:24,d:1},tracks:{},trackOrder:[],clips:{},markers:{}};
  const invoke = async (command, args) => {
    if (command === 'proxy_status') return {ready:{}, useProxies:false};
    if (command === 'voiceover_import') {
      imports++;
      const previousRevision = revision;
      revision += 4; // Another cut also has edits.
      return {assetId:'mic', receipt:{previousRevision,revision}};
    }
    if (command === 'studio_request' && args.body.action === 'voicePlace') {
      if (args.body.assetId !== 'mic' || args.body.at !== 17) throw Error('Wrong take');
      return {revision,report:{clipId:'placed'},transaction:{baseRevision:revision}};
    }
    throw Error(command);
  };
  const render = () => {
    const project = {projectId:'film',assets:revision > 1 ? {mic:media('Take')} : {},revision,
      mainSequenceId:'main',sequences:{main:seq}};
    root.render(<ProjectIPC.Provider value={invoke}><EditDesk key="voice" directory="doc"
      project={project} branch="main" frame={0} selection={[]} pause={()=>{}} refresh={async()=>render()}
      commit={async()=>{ if (++attempts === 1) throw Error('Track locked'); clips++; }}>
      {()=>null}</EditDesk></ProjectIPC.Provider>);
  };
  const openVoiceover = async () => {
    await click('Tools');
    const panel = [...document.querySelectorAll('summary')].find(n=>n.textContent==='Voiceover').parentElement;
    panel.open = true;
    await wait(50);
    return panel;
  };
  render();
  let panel = await openVoiceover();
  await click('Use take');
  if (!document.body.textContent.includes('Track locked') || panel.textContent.includes('✓ placed'))
    throw Error('Failed placement was hidden or reported as a success '+panel.textContent);
  await click('Media');
  panel = await openVoiceover();
  await click('Use take');
  await until(()=>document.body.textContent.includes('✓ placed'), 'Placement retry');
  if (imports !== 1 || attempts !== 2 || clips !== 1 || document.body.textContent.includes('Use take'))
    throw Error('Duplicate voice import or placement');
  takeShelf.discard(scope,id);
}

async function voiceover() {
  let captured;
  root.render(<VoiceoverPanel scope="test" branch="main" frame={17} revision={2}
    onTake={async (wav, frame) => { if (frame === 17) captured = wav; }}/>);
  await click('Record voiceover');
  await until(() => document.body.innerText.includes('Microphone access was denied.'), 'Declined access');
  const retry = await until(() => [...document.querySelectorAll('button')].find(b => b.innerText.includes('Record voiceover')), 'Retry');
  retry.focus();
  document.title = 'Retry voiceover'; // GTK sends Space, a user gesture, to the focused button.
  await until(() => document.querySelector('progress'), 'Microphone');
  await wait(1800);
  await click('Stop & keep');
  await click('Use take');
  await until(() => captured, 'Recorded take');
  if (captured.length < 48000 || String.fromCharCode(...captured.slice(0, 4)) !== 'RIFF'
      || new DataView(captured.buffer).getUint32(24, true) !== 48000) throw Error('Invalid WAV');
  if (!captured.slice(44).some(x => x !== 0)) throw Error('Silent microphone');
  const blob = document.querySelector('audio');
  await blob.play();
  blob.pause();
  const preview = new Audio('data:audio/wav;base64,' + btoa(Array.from(captured, n => String.fromCharCode(n)).join('')));
  await preview.play();
  preview.pause();
}

const media = name => ({ name, sha256: name, streams: { v: { kind: 'video', width: 1920, height: 1080 } } });
const assets = { a: media('A'), b: media('B') };
function Desk({visible, revision}) {
  const batch = useProxyBatch({ project: { assets, revision }, branch: 'main' }, visible);
  return visible ? <ProxyBatchPanel batch={batch}/> : null;
}

async function repeatedMatchFrame(delay = false) {
  let release; const ready = new Promise(resolve=>{release=resolve;});
  const sequence = { fps: {n: 24, d: 1}, tracks: { v: {name: 'Picture', kind: 'video'} },
    trackOrder: ['v'], clips: { shot: {source: {kind: 'asset', assetId: 'a'}} }, markers: {} };
  const project = { assets, revision: 1, mainSequenceId: 'main', sequences: {main: sequence} };
  const png = document.createElement('canvas').toDataURL().split(',')[1];
  const edits = [];
  let matches = 0, revealed;
  const use = {branchId:'main', revision:1, sequenceName:'Edit', main:true, trackName:'Picture',
    clipId:'shot', clipName:'Opening shot', start:16, end:28, role:'clip', enabled:true};
  const invoke = async (command, { body }) => {
    if (command !== 'studio_request') throw Error(command);
    if (body.action === 'clipUsage' && body.assetId === 'a') {
      return {revision:1, report:{uses:[use]}};
    }
    if (body.action === 'matchFrame') {
      matches++;
      return { revision: 1, report: {assetId: 'a', frame: 7} };
    }
    if (body.action === 'sourcePreview') {
      if(delay) await ready;
      return { revision: 1, report: {png, length: 72, frame:body.frame} };
    }
    if (body.action === 'sourceEdit') {
      edits.push(body);
      return { revision: 1, report: {} };
    }
    throw Error(body.action);
  };
  root.render(<ProjectIPC.Provider value={invoke}>
    <EditDesk revealUse={row => {revealed = row}} key={delay?"slow":"repeat"} project={project} branch="main" frame={23} selected="shot" selection={[]} pause={() => {}}>
      {() => null}
    </EditDesk>
  </ProjectIPC.Provider>);
  await until(() => document.querySelector('[placeholder="Find media, bins or tags"]'), 'Media');
  const key = k => document.body.dispatchEvent(new KeyboardEvent('keydown', {key: k, bubbles: true}));
  key('f');
  const monitor = () => document.querySelector('img[alt="Source monitor"]')?.naturalWidth;
  if(delay) {
    await until(()=>document.querySelector('[aria-label="Source playhead"]'), 'Source opening');
    key('ArrowRight');
    await wait(40);
    release();
    await until(monitor, 'Slow match');
    if (!document.body.textContent.includes('Frame 8 / 72')) throw Error('Arrow before preview lost matched frame');
    return;
  }
  await until(monitor, 'First match');
  await click('Find clip usage');
  await click('Opening shot');
  if (revealed?.clipId !== 'shot' || revealed.start !== 16) throw Error('Wrong clip usage destination');
  key('i');
  await until(() => document.body.innerText.includes('65 selected'), 'Source in point');
  key('f');
  await until(() => matches === 2, 'Repeated match');
  await wait(160);
  if (!monitor()) throw Error('Second F blanked the monitor');
  type(document.querySelector('[placeholder="Tags"]'), 'unsaved');
  key('ArrowRight');
  await until(()=>document.body.textContent.includes('Frame 8 / 72'),'Step in Source');
  key('o');
  await until(()=>document.body.innerText.includes('2 selected'),'Source out point');
  key('f');
  await until(()=>matches===3 && document.body.textContent.includes('Frame 7 / 72'),'Rematch after scrub');
  if (document.querySelector('[placeholder="Tags"]').value !== 'unsaved') throw Error('F erased unsaved tags');
  await click('Insert');
  await click('Overwrite');
  if (edits.length !== 2 || edits.some(e => e.sourceIn !== 7 || e.sourceOut !== 9)) {
    throw Error('Repeated match lost source marks');
  }
}

async function noteOnMusicSection() {
  const section = {frame: 26, label: 'Chorus', length: 32, kind: 'scene'};
  const note = {...section, length: 0, label: 'Tighten the cut', kind: 'note'};
  const requests = [], seeks = [];
  const invoke = async (command, args) => {
    if (command === 'proxy_status') return {ready: {}, useProxies: false};
    if (command !== 'studio_request') throw Error(command);
    if (args.body.action === 'marker') requests.push(args.body);
    return {revision: 1, report: {tracks: []}};
  };
  const render = (markers, frame=26) => {
    const seq = {fps: {n:24, d:1}, tracks:{}, trackOrder:[], clips:{}, markers};
    const project = {assets:{}, revision:1, mainSequenceId:'main', sequences:{main:seq}};
    root.render(<ProjectIPC.Provider value={invoke}>
      <EditDesk key="music" project={project} branch="main" frame={frame} selection={[]} seek={f => seeks.push(f)} pause={()=>{}}>
        {() => null}
      </EditDesk>
    </ProjectIPC.Provider>);
  };
  const pressM = () => document.body.dispatchEvent(new KeyboardEvent('keydown', {key:'m',bubbles:true}));
  const music = {music_section_chorus:section, music_beat_2:section};
  render(music);
  await until(() => document.querySelector('[placeholder="Find media, bins or tags"]'), 'Media for notes');
  pressM();
  const field = await until(() => document.querySelector('[placeholder="Marker name"]'), 'Marker name');
  if (requests.length !== 1 || requests[0].at !== 26 || requests[0].markerId || seeks.length ||
      document.querySelector('button[aria-label="Delete Chorus"]')) throw Error('M targeted a music marker');
  render({...music, note1:note});
  await until(() => document.querySelector('button[aria-label="Delete Tighten the cut"]'), 'Ordinary note');
  pressM();
  await until(() => field.value === note.label, 'Edit ordinary note');
  if (requests.length !== 1 || seeks[0] !== 26) throw Error('M duplicated the ordinary note');
  render({...music, note1:note}, 67);
  await wait(60);
  type(field,'Keep the cut');
  await click('Update');
  if(requests[1]?.at!==26 || requests[1].markerId!=='note1' || requests[1].label!=='Keep the cut')
    throw Error('Renaming moved the note '+JSON.stringify(requests[1]));
}

async function recoverOriginal() {
  // Force an unsupported container, using a real stream and Web Audio decoder.
  const native = window.MediaRecorder;
  // Exercise a browser without the direct PCM path.
  const processor = AudioContext.prototype.createScriptProcessor;
  AudioContext.prototype.createScriptProcessor = undefined;
  const original = new Uint8Array([0, 255, 87, 62]);
  window.MediaRecorder = class {
    state = 'inactive';
    mimeType = 'audio/webm;codecs=opus';
    start() { this.state = 'recording'; }
    stop() {
      this.state = 'inactive';
      this.ondataavailable?.({data: new Blob([original], {type: this.mimeType})});
      this.onstop?.();
    }
  };
  try {
    const attempts = [];
    const invoke = async (command, { dataUrl }) => {
      if (command !== 'save_original_take') throw Error(command);
      attempts.push(dataUrl);
      return attempts.length > 1; // Cancel the first save.
    };
    const show = () => root.render(<ProjectIPC.Provider value={invoke}>
      <VoiceoverPanel scope="bad-codec" branch="main" frame={38} revision={2}
        onTake={async () => { throw Error('Cannot place an undecoded take'); }}/>
    </ProjectIPC.Provider>);
    root.render(null);
    await until(() => !document.querySelector('fieldset'), 'Left Tools');
    show();
    await click('Record voiceover');
    await until(() => document.querySelector('progress'), 'Recorder');
    root.render(null); // Leaving Tools stops the recording while decode is pending.
    await until(() => !document.querySelector('fieldset'), 'Recorder closed');
    show();
    await click('Save original');
    await until(() => document.body.innerText.includes('Recording kept in Takes.'), 'Cancelled save');
    await click('Save original');
    await until(() => document.body.innerText.includes('Original recording saved.'), 'Original saved');
    if (attempts.length !== 2 || attempts.some(data => !data.startsWith('data:audio/webm')
        || atob(data.split(',').at(-1)) !== String.fromCharCode(...original))
        || !document.body.innerText.includes('f38') || document.body.innerText.includes('Use take')) {
      throw Error('Recovery changed the original take');
    }
  } finally {
    window.MediaRecorder = native;
    AudioContext.prototype.createScriptProcessor = processor;
  }
}

async function reviewSwitches() {
  let applied;
  const png = document.createElement('canvas').toDataURL().split(',')[1];
  const invoke = async () => ({ report: { images: {a: png, b: png} } });
  function Grid() {
    const [playing, play] = useState(false);
    const [frame, seek] = useState(7);
    return <AngleGrid playing={playing} play={() => {play(true);seek(13)}} pause={() => play(false)}
      project={{assets,revision:1}} frame={frame} out={23} branch="main" ids={['a','b']} track="v"
      run={async (action, fields) => {if (action === 'angleTake') applied = fields;}}/>;
  }
  root.render(<ProjectIPC.Provider value={invoke}><Grid/></ProjectIPC.Provider>);
  const expand = async text => (await until(() => [...document.querySelectorAll('summary')]
    .find(node => node.innerText.includes(text)), text)).click();
  await expand('Compare cameras');
  const offset = await until(() => document.querySelector('input[aria-label="Offset 2"]'), 'Camera 2 offset');
  Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(offset, '4');
  offset.dispatchEvent(new Event('input', { bubbles: true }));
  await click('Record switches');
  await click('Stop pass');
  await expand('Review switches');
  const shot = await until(() => document.querySelector('details details select'), 'Recorded shot');
  shot.value = 'b';
  shot.dispatchEvent(new Event('change', { bubbles: true }));
  await click('Apply switches');
  const first = applied?.switches[0];
  if (first?.at !== 7 || first.assetId !== 'b' || first.sourceIn !== 11 || applied.end !== 14) {
    throw Error('Review changed the shot timing ' + JSON.stringify(applied));
  }
}

async function proxies(cancel) {
  const jobs = [], ready = {};
  let finish;
  const invoke = async (command, args) => {
    if (command === 'proxy_status') return { ready: {...ready}, useProxies: false };
    if (command !== 'proxy_generate') throw Error(command);
    jobs.push(args.assetId + args.revision);
    await new Promise(resolve => { finish = resolve; });
    ready[args.assetId] = true;
  };
  const show = (visible, revision) => root.render(<ProjectIPC.Provider value={invoke}>
    <Desk key={String(cancel)} visible={visible} revision={revision}/>
  </ProjectIPC.Provider>);
  root.render(null);
  await until(() => !document.querySelector('main').childElementCount, 'Previous session closed');
  show(true, 1);
  await until(() => document.querySelectorAll('input').length === 3, 'Proxy rows');
  for (const box of [...document.querySelectorAll('input')].slice(1)) box.click();
  await click('Queue selected');
  await until(() => jobs.length === 1, 'First job');
  if (cancel) await click('Cancel remaining');
  show(false, 2);
  await until(() => !document.querySelector('fieldset'), 'Left Tools');
  finish();
  if (!cancel) {
    await until(() => jobs.length === 2, 'Second job outside Tools');
    finish();
  }
  show(true, 2);
  await until(() => document.body.innerText.includes('Ready'), 'Proxy result');
  if (jobs.join() !== (cancel ? 'a1' : 'a1,b2')) throw Error('Wrong jobs ' + jobs);
}

window.addEventListener('error', e => { document.title = 'FAILED ' + e.message; });
(async () => {
  const tests = [collaborationTimeline, collaborationPanels, askStudio, bezierDecimal, previewAndLeveling, captionCorrections, repeatedMatchFrame, () => repeatedMatchFrame(true), noteOnMusicSection, retryVoicePlacement];
  const failures = [];
  for(const test of tests) {
    try { await test(); } catch(error) { failures.push(String(error)); }
    root.render(null);
    await wait(60);
  }
  if(failures.length) throw Error(failures.join(' | '));
  await reviewSwitches();
  await proxies(true);
  await proxies(false);
  if (location.protocol === 'file:') {
    document.title = 'OK portable panels';
    return;
  }
  // Linux WebKit can accept start() and meter real sound but deliver no
  // encoded data at all. The take must still be audible and placeable.
  const native = window.MediaRecorder;
  window.MediaRecorder = class {
    state = 'inactive';
    start() { this.state = 'recording'; }
    stop() { this.state = 'inactive'; this.onstop?.(); }
  };
  try { await voiceover(); } finally { window.MediaRecorder = native; }
  await recoverOriginal();
  document.title = 'OK match frame, markers, camera review, proxies, microphone, WAV, playback and original recovery';
})().catch(error => { document.title = 'FAILED ' + error; });
