import { useCallback, useLayoutEffect, useRef, useState } from 'react';
import { frameSample } from '../timecode';
import type { Sequence } from '../types';
import { createPortal } from 'react-dom';
import { AskStudio, type AskResume, type HelpContext, type HelpPanel } from './AskStudio';

export interface HelpWord {term:string;meaning:string;example:string}
interface HelpStep {
  terms?:HelpWord[];
  control:string;
  label:string;
  instruction:string;
  detail?:string;
  recovery?:string;
  panel?:HelpPanel;
  need?:string;
  checks?:Record<'ready'|'empty'|'gap'|'muted'|'disabled',string>;
}
export interface HelpDestination extends HelpStep {
  panel:HelpPanel;
  steps?:HelpStep[];
  start?:number;
  lesson?:string;
  offset?:number;
}

interface Tour { target:HelpDestination; chat:AskResume; index:number; preparation?:string }
// Only GuideBar reads this local snapshot. It is never sent to chat or the model.
interface GuideTimeline { sequence:Sequence; selected:string|null; selection?:string[]; frame:number; playing?:boolean; isVideo:boolean; isStill?:boolean; inFrame?:number|null; outFrame?:number|null }
interface HostProps {
  timeline?:GuideTimeline;
  open:boolean;
  onOpen:()=>void;
  onClose:()=>void;
  onReveal?:(panel:HelpPanel)=>void;
  context?:HelpContext;
}

// Mounted inside a single project and cut. While its controls are visible
// keep the answer in memory only until Done, dismissal, or unmount.
export function HelpHost({open,onOpen,onClose,onReveal,context,timeline}:HostProps) {
  const [tour,setTour] = useState<Tour>();
  // F1 opens the chat without using the guide's own Ask button. Keep
  // both ways back in sync, including automatic steps inside dialogs.
  const remember=useCallback((index:number,preparation?:string)=>{
    setTour(t=>!t || (index===t.index && preparation===t.preparation) ? t : {...t,index,preparation});
  },[]);
  if(open) return <AskStudio context={context} resume={tour?.chat} bookmark={tour} onReveal={onReveal}
    onClose={()=>{setTour(undefined);onClose()}}
    onGuide={(target,chat,index=target.start??0)=>{
      setTour({target,chat,index});
      onReveal?.(target.steps?.[index]?.panel ?? target.panel);
      onClose();
    }}/>;
  if(!tour)return null;
  return <GuideBar target={tour.target} start={tour.index} context={context} timeline={timeline} reveal={onReveal}
    remember={remember} back={onOpen} done={()=>setTour(undefined)}/>;
}

// No project data leaves the editor. Check the whole frame so a sound
// clip that starts partway through this picture is still detected.
function playbackCheck(target:HelpDestination, step:HelpStep, timeline?:GuideTimeline) {
  if(!timeline || !step.checks || timeline.playing)return;
  const {frame,sequence}=timeline;
  const sound=target.control==='check-sound';
  const start=sound?frameSample(frame,sequence.fps):frame;
  const end=sound?frameSample(frame+1,sequence.fps):frame+1;
  let any=false,overlaps=false,active=false;
  for(const clip of Object.values(sequence.clips)){
    const track=sequence.tracks[clip.trackId];
    if(track?.kind!==(sound?'audio':'video'))continue;
    if(!sound && Object.values(clip.effects).some(fx=>fx.enabled && fx.type==='motion.adjustment'))continue;
    any=true;
    if(clip.start>=end || start-clip.start>=clip.length)continue;
    overlaps=true;
    if(track.enabled){
      if(clip.enabled)return step.checks.ready;
      active=true;
    }
  }
  return step.checks[!any?'empty':!overlaps?'gap':!active?'muted':'disabled'];
}

function soundSetup(target:HelpDestination, step:HelpStep, {sequence,selected}:GuideTimeline) {
  const clip=selected && sequence.clips[selected];
  if(!clip)return;
  if((step.control.startsWith('level') || step.control.startsWith('remix')) &&
    (clip.source.kind!=='asset' || clip.length>600*48000))
    return 'Choose a recorded sound clip up to ten minutes long. For a long recording, work on a shorter section.';
  if(step.control.startsWith('remix') && step.control!=='remix-apply'){
    if(!clip.enabled || !sequence.tracks[clip.trackId].enabled)
      return 'Choose music you can hear. Check Enabled on the clip and Mute in Mixer and delivery.';
    if(clip.linkGroup || clip.speed.n!==clip.speed.d || clip.effectOrder.length || clip.fades ||
      Object.values(sequence.transitions).some(t=>t.left===selected || t.right===selected))
      return 'Add the original song by itself on a free audio track. Fit it before linking, changing speed or adding effects and fades.';
  }
  if(target.control==='reference'){
    const ducking=target.steps?.some(s=>s.control==='duck-apply');
    const compatible=Object.entries(sequence.clips).some(([id,c])=>id!==selected &&
      sequence.tracks[c.trackId].kind==='audio' && (!ducking || (clip.start<c.start+c.length && c.start<clip.start+clip.length)));
    if(!compatible)return ducking
      ? 'Put speech and music on separate audio tracks so they play at the same time. Then select the music strip.'
      : 'Put both recordings on the timeline, one on each audio track. Select the one you want to move.';
  }
}

// A jump in the walkthrough isn't evidence the user made a cut. Only
// highlight Remove on pieces contiguous in both timeline and source time.
// This stays local, so Undo, selection and agent edits recheck immediately.
function pieceReady({sequence,selected,selection,isVideo}:GuideTimeline, middle:boolean) {
  const clip=selected && sequence.clips[selected];
  if(!clip || !isVideo || clip.source.kind!=='asset' || sequence.tracks[clip.trackId]?.locked ||
     selection?.some(id=>id!==selected && sequence.clips[id]))return false;
  const pieces=Object.values(sequence.clips);
  const source=clip.source;
  const fps=sequence.fps.n/sequence.fps.d;
  const rate=clip.speed.n/clip.speed.d;
  // A video-only split can leave a longer linked sound clip. Allow a
  // partial frame at an edge, never another whole frame of sound.
  if(clip.linkGroup){
    const edge=frameSample(1,sequence.fps);
    const from=frameSample(clip.start,sequence.fps);
    const to=frameSample(clip.start+clip.length,sequence.fps);
    if(pieces.some(c=>c!==clip && c.linkGroup===clip.linkGroup &&
        (sequence.tracks[c.trackId]?.kind!=='audio' || sequence.tracks[c.trackId].locked ||
          Math.abs(c.start-from)>=edge || Math.abs(c.start+c.length-to)>=edge)))return false;
  }
  const joins=(a:typeof clip,b:typeof clip)=>a.start+a.length===b.start &&
    Math.abs(a.sourceIn.n/a.sourceIn.d+a.length*rate/fps-b.sourceIn.n/b.sourceIn.d)<1e-7;
  const sameTake=pieces.filter(c=>c.trackId===clip.trackId && c.source.kind==='asset' &&
    c.source.assetId===source.assetId && c.source.streamId===source.streamId &&
    c.speed.n/c.speed.d===rate && !Object.values(c.effects).some(f=>f.enabled && f.type==='core.timewarp'));
  return sameTake.includes(clip) && sameTake.some(c=>joins(clip,c)) && (!middle || sameTake.some(c=>joins(c,clip)));
}

function prepare(target:HelpDestination, step:HelpStep, panel:HelpPanel, context?:HelpContext, timeline?:GuideTimeline) {
  if(step.control==='remove-clip' && (target.lesson==='trim-start' || target.lesson==='cut-middle')){
    const middle=target.lesson==='cut-middle';
    if(!timeline || !pieceReady(timeline,middle)){
      return {control:'timeline',canSkip:true,message:middle
        ? 'Select only the middle of three pieces. Check both splits, including linked sound, before you remove anything. Already removed it? Choose Next.'
        : 'Select only the left of two pieces. Check that linked sound was split too. Already removed it? Choose Next.'};
    }
  }
  if(!context)return;
  if(target.control==='collect' && context.onOriginal===false)
    return {control:'current-cut',message:'Collect starts from Original Cut. Switching cuts ends this guide. Reopen the guide on Original to continue.'};
  if(panel==='Agent Review' && context.onOriginal===false)
    return {control:'review',message:'Proposals are reviewed on Original Cut. Switching cuts ends this guide. Return to Original and reopen it there.'};
  const need=step.need ?? (panel==='Color'?'picture':undefined);
  if(!need)return;
  const current=timeline?.selected ? timeline.sequence.clips[timeline.selected] : undefined;
  if(panel==='Motion' && timeline){
    if((['motion-karaoke','motion-edit','motion-font-apply'].includes(step.control) ||
      step.control.startsWith('motion:motion.type:')) && current?.source.kind!=='text')
      return {control:'motion-title',message:'Click an existing title on the timeline. To make one, type a few words in Title or lyric and click Add title.'};
    if(step.control.startsWith('motion:motion.graphic:') && (current?.source.kind!=='generator' ||
      !Object.values(current.effects).some(fx=>fx.type==='motion.graphic' && (target.control!=='hide-badge' || fx.params.kind==='badge'))))
      return {control:'motion-graphic',message:'Click the graphic layer on the timeline. To create a shape, choose badge and click Add graphic.'};
    if(target.control==='adjustment' && step.control.startsWith('motion:motion.finish:') &&
      !Object.values(current?.effects??{}).some(fx=>fx.type==='motion.adjustment'))
      return {control:'motion-adjustment',message:'Click the adjustment layer on the timeline, or click Adjustment to add one at the red line.'};
  }
  if(step.control==='template-file' && context.hasClips===false)
    return {control:'template-text',message:'Create a title first. Type a few words in Title, click Add title and click its new strip.'};
  if((need==='media'||context.hasClips===false) && context.hasMedia===false)
    return {control:'import',message:'Click Import at the top right. Choose a recording, then look for it in Media.'};
  if(need!=='media' && context.hasClips===false)
    return {control:'append',message:'Open Media on the left. Click + Append to Timeline on your recording, then return to this step.'};
  if(timeline && (step.control==='preview-render' || (step.control==='export' && target.steps?.some(s=>s.control==='delivery-range')))){
    if(timeline.inFrame==null)return {control:'mark-in',message:'Click the ruler where the section starts, then click In by the playback controls.'};
    if(timeline.outFrame==null || timeline.outFrame<timeline.inFrame)
      return {control:'mark-out',message:'Click the ruler at or after In, then click Out by the playback controls. This frame will be included.'};
  }
  if(!['clip','picture','audio'].includes(need))return;
  if(need==='audio' && context.selection!=='audio')
    return {control:'timeline',message:'Click the sound strip on an audio track like A1. Look for the little peaks below the pictures.'};
  if(need==='picture' && context.selection!=='picture')
    return {control:'timeline',message:'Click a picture strip on a video track like V1. Click its middle, away from the edges.'};
  if(context.selection==='none')return {control:'timeline',message:'Click a clip on the timeline to select it.'};
  if(context.locked)return {control:'timeline',message:'That track is locked. Choose a clip on an unlocked track to edit it.'};
  if(step.control==='template-file' && current && !['generator','text'].includes(current.source.kind) && !timeline?.isStill)
    return {control:'timeline',message:'Select a title, generated graphic or still image. A video recording cannot be saved as a layer preset.'};
  if(current && timeline && step.control==='animation-paste'){
    const at=timeline.sequence.tracks[current.trackId].kind==='audio' ? frameSample(timeline.frame,timeline.sequence.fps) : timeline.frame;
    if(at<current.start || at>=current.start+current.length)
      return {control:'ruler',message:'Click the ruler inside the receiving clip. The first copied key will go at the red line.'};
  }
  if(current && step.control.startsWith('animation-') && !['animation-paste','animation-destination'].includes(step.control)){
    const ease=target.control==='ease';
    const options=Object.values(current.effects).flatMap(fx=>Object.values(fx.params));
    if(!options.some(v=>v && typeof v==='object' && 'keys' in v && Array.isArray(v.keys) && v.keys.length>=(ease?2:1)))
      return {control:'animation-keys',message:ease?
        'Select a clip with two keys on one control. To make a first pair, ask “How do I add a keyframe?”':
        'Select a clip with a saved key. To make one, ask “How do I add a keyframe?”'};
  }
  if((need==='picture' || panel==='Color') && timeline?.selected){
    const {sequence,selected,frame,isVideo}=timeline;
    const clip=sequence.clips[selected];
    if(['scenes','scenes-find','stabilize','stabilize-apply','retime','fx:core.timewarp:rate'].includes(step.control) && !isVideo)
      return {control:'timeline',message:'Click a video recording on the timeline. This step needs moving footage. A title or still image has no recorded motion.'};
    if(clip && (step.control==='transitions' || step.control.startsWith('transition-')) &&
      !Object.values(sequence.clips).some(c=>c.trackId===clip.trackId && c.start===clip.start+clip.length))
      return {control:'timeline',message:'Choose two shots touching on the same picture track. Click the first one. If there’s a gap, move the second one against it first.'};
    const motion=step.control.startsWith('motion:');
    let row:string|undefined;
    if(clip && motion){
      const [,kind,key]=step.control.split(':');
      if(kind==='motion.blend' && Object.values(clip.effects).some(fx=>fx.type==='motion.adjustment'))
        return {control:'timeline',message:'Click the picture you want to fade. An adjustment layer changes the layers below and has its own mix control.'};
      const ids=clip.effectOrder.filter(id=>clip.effects[id]?.type===kind &&
        (target.control!=='hide-badge' || clip.effects[id].params.kind==='badge'));
      const id=ids.filter(id=>clip.effects[id].enabled!==false).at(-1) ?? ids.at(-1);
      if(!id){
        if(kind==='motion.chroma')return {control:'timeline',message:'Select the shot with the green screen effect, or go back to Key out to add it.'};
        const names:Record<string,string>={'motion.blend':'Layer blend','motion.type':'Animated title','motion.finish':'Light and film','motion.graphic':'Motion graphics'};
        return {control:'motion-effects',message:'In Effect, choose '+(names[kind]??kind)+' and click Add effect. This puts the effect on the selected clip.'};
      }
      if(clip.effects[id].enabled===false)
        return {control:'motion-toggle:'+id,message:'This effect is switched off. Click Enable to use it, or select a different clip.'};
      row='motion-row:'+id+':'+key;
    }
    if(clip && (step.control.startsWith('fx:') || motion || ['compare-current','shaders'].includes(step.control) || panel==='Color')){
      if(!clip.enabled || !sequence.tracks[clip.trackId].enabled)
        return {control:'timeline',message:'Choose a visible clip on a visible picture track to see the result.'};
      if(frame<clip.start || frame>=clip.start+clip.length)
        return {control:'ruler',message:'Click the time ruler above your selected clip so the red line crosses it and you can see your changes.'};
    }
    if(row)return {control:row,message:undefined};
  }
  const message=need==='audio' && timeline && soundSetup(target,step,timeline);
  if(message)return {control:'timeline',message};
}

function opener(control?:string) {
  if(control?.startsWith('format-'))return 'settings';
  if(control?.startsWith('delivery-'))return 'export';
  if(control?.startsWith('pair-'))return 'connect';
  if(control?.startsWith('shader-'))return 'shaders';
}

export function GuideBar({target,start=target.start??0,reveal,back,done,context,timeline,remember}:{
  remember?:(index:number,preparation?:string)=>void;
  timeline?:GuideTimeline;
  target:HelpDestination;start?:number;context?:HelpContext;reveal?:(panel:HelpPanel)=>void;back:(index:number)=>void;done:()=>void;
}) {
  const anchor=useRef<HTMLSpanElement>(null);
  const [host,setHost]=useState<HTMLElement|null>(null);
  const [index,setIndex]=useState(start);
  const [detail,setDetail]=useState<boolean|HelpWord|"recovery">(false);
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
  const sheet=opener(step.control);
  const setup=prepare(target,step,panel,context,timeline);
  const inside=!!sheet && host?.dataset.guideHost===sheet;
  const inImport=host?.dataset.guideHost==='import';
  const inSheet=inside||inImport;
  const [status,setStatus]=useState<'missing'|'setup'|'effect'|'multiple'|'source'|'tracks'|'animation'|'capture'|'shader'|'browse'|'cue'|'captions'|'emptyTrack'|'lockedTrack'|'noTask'|'noHistory'|'noAlternate'|'formatBlocked'|'ready'>('missing');
  useLayoutEffect(()=>{
    const root=anchor.current?.closest('.projects-workspace');
    if(!root)return;
    let shown:HTMLElement|undefined;
    let shownKey:string|undefined;
    let frame=0;
    function locate(){
      if(!root)return;
      // The engine chooses only a named UI anchor. Never interpret a help
      // response as HTML, a CSS selector, an action or a simulated click.
      const hosts=Array.from(root.querySelectorAll<HTMLElement>('[data-guide-host]'));
      const modal=(name:string)=>hosts.find(el=>el.dataset.guideHost===name && el.closest('dialog[open]'));
      const sheetHost=sheet && modal(sheet);
      const importHost=modal('import');
      if(opener(target.steps?.[index+1]?.control)===step.control && modal(step.control)) {
        setDetail(false);
        setIndex(index+1);
        return;
      }
      const slot=['Color','Inspector','Agent Review','History','Motion','Cuts'].includes(panel)
        ? 'right' : ['Media','Source','Tools','Captions'].includes(panel) ? 'left' : panel==='Timeline' ? 'timeline' : null;
      const marking=setup?.control==='mark-in' || setup?.control==='mark-out';
      const destination=sheetHost ? sheetHost :
        (step.control==='import'||setup?.control==='import') && importHost ? importHost :
        hosts.find(el=>el.dataset.guideHost===(marking?'timeline':slot));
      setHost(destination ?? null);
      const control=sheet && !sheetHost ? sheet : importHost && destination===importHost ?
        'import-select' : setup?.control ?? step.control;
      const controls=Array.from(root.querySelectorAll<HTMLElement>('[data-help]'))
        .filter(el=>!el.closest('dialog:not([open])'));
      const find=(key:string)=>controls.find(el=>el.dataset.help===key);
      // If the view is one click away, explain how to get there without
      // opening any file or discarding the current Source marks.
      const receiving=control==='animation-destination' && !!find('animation-paste');
      const locked=control.startsWith('cue-') && !['cue-track','cue-language','cue-list','cue-export'].includes(control)
        && find('cue-track')?.dataset.locked==='true';
      const node=locked ? find('cue-track') : find(control) ?? (
        control==='cut-alternates' ? find('cut-create') :
        control==='agent-live' ? find('connect') :
        control==='history-options' ? find('history') :
        control.startsWith('cue-') ? find('cue-list') ?? find('cue-add') ?? find('captions') :
        control.startsWith('animation-') ? find('animation-keys') :
        control.startsWith('mask-') ? find('compare-current') :
        control.startsWith('shader-') ? find('shader-find') ?? find('shader-browse') :
        panel==='Color' && !setup ? find('effects-many') ?? find('grade-add') :
        control.startsWith('fx:') || control==='effects' ? find('effects-many') ?? find('effects') :
        panel==='Source' && !setup ? (control==='open-source' ? find('source') : find('open-source')) :
        ['ruler','zoom','track-lock'].includes(control) ? find('tracks-view') : undefined);
      // Inspector can change a row’s role without replacing its element.
      const formatBlocked=sheet==='settings' && !!node?.closest('dialog')?.querySelector('[data-format-blocked="true"]');
      const key=formatBlocked?'restricted':receiving?'animation-destination':node?.dataset.help;
      if(node && node===shown && key===shownKey)return;
      shownKey=key;
      shown?.removeAttribute('data-help-active');
      shown=node;
      if(!node){setStatus(control==='relink'?'ready':'missing');return}
      for(let el:HTMLElement|null=node;el&&el!==root;el=el.parentElement) {
        if(el instanceof HTMLDetailsElement)el.open=true;
      }
      node.setAttribute('data-help-active','');
      setStatus(formatBlocked ? 'formatBlocked'
        : control==='cut-alternates' && node.dataset.help==='cut-create' ? 'noAlternate'
        : control==='agent-live' && node.dataset.help==='connect' ? 'noTask'
        : control==='history-options' && node.dataset.help==='history' ? 'noHistory'
        : locked ? 'lockedTrack'
        : node.dataset.help==='cue-list' && control!=='cue-list' ? 'cue'
        : node.dataset.help==='captions' && control!=='captions' ? 'captions'
        : node.dataset.help==='cue-add' && control!=='cue-add' ? 'emptyTrack'
        : node.dataset.help==='grade-add' ? 'setup'
        : node.dataset.help==='shader-find' && control!=='shader-find' ? 'shader'
        : node.dataset.help==='shader-browse' ? 'browse'
        : node.dataset.help==='compare-current' && control.startsWith('mask-') ? 'capture'
        : node.dataset.help==='animation-keys' && control!=='animation-keys' &&
          !receiving ? 'animation'
        : node.dataset.help==='effects-many' ? 'multiple'
        : node.dataset.help==='effects' && control.startsWith('fx:') ? 'effect'
        : node.dataset.help==='open-source' && control!=='open-source' ? 'source'
        : node.dataset.help==='tracks-view' && control!=='tracks-view' ? 'tracks' : 'ready');
      cancelAnimationFrame(frame);
      frame=requestAnimationFrame(()=>{
        if(node.isConnected && !['timeline','ruler'].includes(control))node.scrollIntoView({block:'center',inline:'nearest',behavior:'instant'});
      });
    }
    locate();
    const observer=new MutationObserver(locate);
    observer.observe(root,{childList:true,subtree:true,attributeFilter:['data-help','data-locked','data-format-blocked','open']});
    return ()=>{
      observer.disconnect();
      cancelAnimationFrame(frame);
      shown?.removeAttribute('data-help-active');
    };
  },[panel,step.control,index,target,sheet,setup?.control]);
  const instruction=status==='setup'
    ? 'In Effects, choose color.grade and click + Add to see the sliders. Adding it changes the selected clip.'
    : playbackCheck(target,step,timeline) ?? step.instruction;
  const missing = step.control==='group-options' ? 'In Tools, select a picture group to see its contents. Return to the previous step to make one.'
    : ['reverse','freeze','playback-speed'].includes(step.control) ? 'Select a recording or a picture group. Titles have no moving footage to reverse or freeze.'
    : panel==='Source' ? (step.control==='source-similar'
    ? 'Choose a recording with a picture. In Media, open a video in Source.'
    : 'In Media, clear the search and choose All. Open your recording in Source.')
    : step.control==='append' ? 'In Media, clear the search and choose All to see your recordings. Import a file if the bin is empty.'
    : ['level','remix','reference','clean'].includes(target.control)
    ? 'Select an audio clip on the timeline to see these controls.'
    : ['color','stabilize','retime','scenes'].includes(target.control)
    ? 'Select a video clip on the timeline to see these controls.'
    : target.control==='effects' ? 'Select a clip on the timeline to see its effects.'
    : 'This control isn’t visible here. Check your selection or return to the answer.';
  const preparation=sheet==='settings' && !inside ? 'Click Project Settings beside the project tabs to follow this step.' :
    status==='noAlternate' ? 'There’s only one cut here. Compare is available after you make an alternate. If you create one, reopen this guide there.' :
    status==='formatBlocked' ? 'Read the warning under Frame rate. Close Project Settings and resolve it before changing this cut.' :
    sheet==='connect' && !inside ? 'Click Connect Agent to see the setup and access list. Only approve a request you started.' :
    status==='noHistory' ? 'No saved edits on this cut yet. Inherited revisions belong to a different cut.' :
    status==='noTask' ? 'No live task is showing. Ask your agent to announce its task. To stop all access to this project, open Connect Agent and use Revoke.' :
    sheet==='shaders' && !inside ? 'Click Shader Studio in Motion to continue with this step.' :
    status==='shader' ? 'Open a look from the list first. Clear the search and filters if the list is empty.' :
    status==='browse' ? 'Click Browse to return to the shader gallery.' :
    sheet==='export' && !inside ? 'Click Export at the top right to continue with this step.' :
    inImport && step.control!=='import' ? 'Click Browse to pick a recording. Keep the suggested Asset ID and the copy option, then click Import.' :
    status==='lockedTrack' ? 'This caption track is locked. Choose another track or unlock this one in the timeline before editing.' :
    status==='cue' ? 'Click a line under Cues. The red line jumps to its start and Correct cue appears underneath.' :
    status==='captions' ? 'Import a timed subtitle file first, such as SRT or WebVTT. For a single label, ask how to add a title.' :
    status==='emptyTrack' ? 'This track has no lines. Choose another track or use Import into track to add timed subtitles.' :
    status==='capture' ? 'Click Grab current to see these controls. For a moving subject use Shot start instead.' :
    status==='animation' ? (step.control==='animation-ease' ? 'Choose a property with two saved keys to see Easing.'
      : step.control==='animation-copy' ? 'Choose a property with saved keys to see the first and last key menus.'
      : 'Copy keys on the source clip first. Select a receiving clip with a numeric control. Add the matching effect if it’s missing.') :
    status==='multiple' ? 'Click just one clip on the timeline so you only change that clip.' :
    status==='effect' ? 'In Effects, choose '+step.control.split(':')[1]+' and click + Add. Leave automatic curves in place. Adding an effect changes this clip.' :
    status==='source' ? 'Click Source beside a recording to open its own viewer.' :
    status==='tracks' ? 'Choose Tracks above the timeline to see the track controls and ruler.' :
    setup?.message;
  const blocker=preparation ?? (status==='missing'?missing:status==='setup'?instruction:undefined);
  useLayoutEffect(()=>{remember?.(index,blocker)},[index,blocker,remember]);
  useLayoutEffect(()=>{setDetail(false)},[index,blocker,target.lesson]);
  const word=typeof detail==='object' && step.terms?.includes(detail) && !blocker && status==='ready' ? detail : undefined;
  const recovery=detail==='recovery' && status==='ready' && !preparation ? step.recovery : undefined;
  const showingDetail=!!recovery || (detail===true && status==='ready' && !preparation && !!step.detail) || !!word;
  const terms=step.terms;
  const available=(i:number)=> i>=0 && i<count && (!inside || opener(target.steps?.[i]?.control)===sheet);
  const compact=host && host.dataset.guideHost!=='timeline';
  const guide=<aside className={'ask-guide'+(compact?' ask-side-guide':'')} aria-label="Guided help">
    <strong>{preparation?'Get ready':recovery?'What to check':word?.term??(status==='ready'?step.label:target.label)}</strong>
    {terms && terms.length>0 && status==='ready' && !preparation && !showingDetail &&
      (terms.length===1 && terms[0].term.length<=10 ?
        <button type="button" className="btn btn-sm ask-word" onClick={()=>setDetail(terms[0])}>{terms[0].term}?</button> :
        <select className="ask-word" aria-label="Explain a word in this step" value=""
          onChange={e=>setDetail(terms[Number(e.target.value)])}>
          <option value="" disabled>Words</option>
          {terms.map((term,i)=><option key={term.term} value={i}>{term.term}</option>)}
        </select>)}
    {step.recovery && !showingDetail && status==='ready' && !preparation &&
      <button type="button" className="btn btn-sm ask-why" onClick={()=>setDetail('recovery')}>Stuck?</button>}
    {(showingDetail || step.detail) && status==='ready' && !preparation &&
      <button type="button" className="btn btn-sm ask-why" aria-pressed={showingDetail}
        onClick={()=>setDetail(!showingDetail)}>{showingDetail?'Show step':'Why?'}</button>}
    <span role="status">{preparation ?? (status==='missing'?missing:recovery?recovery:word ? word.meaning+' '+word.example:showingDetail?step.detail:instruction)}
      {!preparation && status==='ready' && !showingDetail && /^(fx:|key:|grade-(temp|tint|saturation|contrast|lift|gamma|gain)$)/.test(step.control) &&
        ' Press Enter to apply a typed number.'}</span>
    {count>1 && !inImport && <div className="ask-guide-steps">
      <button type="button" className="btn btn-sm" disabled={!available(index-1)} onClick={()=>move(index-1)}>Previous</button>
      <select aria-label="Jump to a step" value={index} onChange={e=>move(Number(e.target.value))}>
        {target.steps?.map((s,i)=>available(i) && <option key={i} value={i}>{i===index?(i+1)+' of '+count:(i+1)+'. '+s.label}</option>)}
      </select>
      <button type="button" className="btn btn-sm" disabled={!available(index+1) || status!=='ready' || (!!preparation && !setup?.canSkip)}
        onClick={()=>move(index+1)}>Next</button>
    </div>}
    {status==='missing' && !inSheet && reveal && <button type="button" className="btn btn-sm"
      onClick={()=>reveal(setup?.control==='append'?'Media':panel)}>Show panel</button>}
    {!inSheet && <button type="button" className="btn btn-sm" onClick={()=>back(index)} title="Ask a question and keep your place">Ask about this</button>}
    <button type="button" className="btn btn-sm" onClick={done}>{inSheet?'End guide':'Done'}</button>
  </aside>;
  return <><span hidden ref={anchor}/>{host ? createPortal(guide,host) : guide}</>;
}
