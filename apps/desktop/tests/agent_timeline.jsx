// The native trial supplies a disposable project snapshot. Keep the same
// Timeline mounted across incoming revisions, including mid-drag updates.
import { flushSync } from 'react-dom';
import { createRoot } from 'react-dom/client';
import { Timeline } from '../src/components/Timeline';
import '../src/styles/studio.css';

const root = createRoot(document.querySelector('main'));
const tabView = { timeline: { mode: 'canvas', zoom: 4, left: 0 } };
const events = [];
const captures = [];
for (const type of ['gotpointercapture', 'lostpointercapture']) {
  document.addEventListener(type, e => captures.push([type, e.isTrusted]), true);
}

function begin(clipIds) {
  const id = 'move_' + clipIds[0];
  const event = { action: 'collaboration', clipIds, gestureId: id, transactionId: id };
  events.push({ ...event, command: 'begin' });
  return { id, ready: Promise.resolve(), end: () => events.push({ ...event, command: 'end' }) };
}

function display(project, active) {
  const sequenceId = project.mainSequenceId;
  const sequence = project.sequences[sequenceId];
  function move(clipId, deltaFrames, transactionId) {
    const clip = sequence.clips[clipId];
    events.push({
      apiVersion: project.schemaVersion, projectId: project.projectId, branchId: 'main',
      baseRevision: project.revision, transactionId, description: 'Human drag',
      operations: [{ op: 'clip.move', sequenceId, clipId, trackId: clip.trackId, start: clip.start + deltaFrames }],
    });
    // Keep the gesture protected until the native engine accepts the move.
    return new Promise(resolve => { window.trial.saved = resolve; });
  }
  flushSync(() => root.render(<Timeline cutLabel="Original" tabView={tabView} sequence={sequence}
    frame={50} totalFrames={376} selection={[active]} selectedClipId={active} waveforms={{}}
    editMode="place" inFrame={null} outFrame={null} participants={[]} snapEnabled={false}
    showDraftOverlay={false} onSelectClip={() => {}} onGesture={begin} onMoveClip={move} />));
  const name = sequence.clips[active].name;
  const block = [...document.querySelectorAll('.clip-block')].find(el =>
    el.getAttribute('aria-label').startsWith(name + ' on '));
  const rect = block.getBoundingClientRect();
  const x = Math.round(rect.left + 40);
  const y = Math.round(rect.top + 20);
  if (!block.contains(document.elementFromPoint(x, y))) throw Error('Clip is not visible');
  return { x, y };
}

window.trial = { display, events, captures };
