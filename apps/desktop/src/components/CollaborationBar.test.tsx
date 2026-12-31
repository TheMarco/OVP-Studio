import { renderToStaticMarkup } from 'react-dom/server';
import { expect, it, vi } from 'vitest';
import { CollaborationBar, type Collaborator } from './CollaborationBar';
import { CutsPanel, HistoryPanel } from './CutsPanel';
import { Timeline } from './Timeline';
import type { Sequence } from '../types';

const primary: Collaborator = {
  actor: 'agent_one', runId: 'one', label: 'Editor A', task: 'Trim <opening>', colorIndex: 1,
  clipIds: ['shot'], startFrame: 0, endFrame: 48, paused: false, cancelled: false,
  reserved: false, progress: 0.25, pairingId: 'local-only', previewRevision: 4,
  preview: [{ clipId: 'shot', trackId: 'v1', startFrame: 12, endFrame: 32 }],
};
const other: Collaborator = { ...primary, actor: 'agent_two', runId: 'two',
  label: 'Editor B', colorIndex: 2, preview: [], previewRevision: undefined, pairingId: undefined };

it('describes draft access independently of which cut is on screen', () => {
  const noop = vi.fn();
  const render = (agentAccess: boolean) => renderToStaticMarkup(
    <CutsPanel branches={['main', 'rough']} activeBranch="rough" agentAccess={agentAccess}
      comparison={null} merging={false} toggleAgent={noop} onSwitch={noop} onNew={noop}
      onCompare={noop} onMerge={noop} />
  );
  const paused = render(false);
  expect(paused).toContain('Viewing rough');
  expect(paused).toContain('Original access is paused');
  expect(paused).toContain('can keep working here');
  expect(paused).toContain('Allow agents on Original');
  expect(paused).not.toContain('Agent target · Original Cut');
  const enabled = render(true);
  expect(enabled).toContain('Original and their own drafts');
  expect(enabled).toContain('Pause agents on Original');
  expect(enabled).not.toContain('Original access is paused');
});

it('shows both targets and only offers disconnect for paired agents', () => {
  const html = renderToStaticMarkup(<CollaborationBar participants={[primary, {
    ...other, paused: true, cancelled: true,
  }]} onControl={vi.fn()} showPreviews onTogglePreviews={vi.fn()} />);
  expect(html).toContain('Trim &lt;opening&gt;');
  expect(html).toContain('25%');
  expect(html).toContain('shot');
  expect(html).toContain('f0–f47');
  expect(html).toContain('Hide previews');
  expect(html).toContain('Resume task for agent_two');
  expect(html).not.toContain('Cancel task for agent_two');
  expect(html.match(/Disconnect paired editor/g)).toHaveLength(1);
  expect(html).not.toContain('local-only');
});

it('keeps a change of inputs visible during progress without implying a pause', () => {
  const html = renderToStaticMarkup(<CollaborationBar participants={[{ ...primary, targetsChanged: true }]}
    showPreviews onTogglePreviews={vi.fn()} onControl={vi.fn()} />);
  expect(html).toContain('Targets changed');
  expect(html).toContain('Pause task for agent_one');
  expect(html).not.toContain('Resume task');
});

it('keeps overlapping targets visible and hides stale or disabled outlines', () => {
  const sequence: Sequence = {
    name: 'Main', fps: { n: 24, d: 1 }, width: 1920, height: 1080, markers: {}, transitions: {},
    trackOrder: ['v1'], tracks: { v1: { name: 'Picture', kind: 'video', enabled: true, locked: false } },
    clips: { shot: { name: 'Opening', trackId: 'v1', source: { kind: 'generator' }, enabled: true,
      start: 0, length: 48, sourceIn: { n: 0, d: 1 }, speed: { n: 1, d: 1 }, effects: {}, effectOrder: [] } },
  };
  const noop = vi.fn();
  const render = (revision?: number, mode: 'list' | 'canvas' = 'canvas') => renderToStaticMarkup(<Timeline sequence={sequence} frame={6}
    participants={[primary, other]} previewRevision={revision} tabView={{timeline:{mode,zoom:3,left:0}}} cutLabel="Original"
    totalFrames={48} selection={['shot']} selectedClipId="shot" inFrame={null} outFrame={null}
    showDraftOverlay={false} activeProposalTx={null} waveforms={{}} editMode="place" snapEnabled
    onMoveClip={noop} onGesture={noop} onSelectClip={noop} onSeek={noop} onToggleEditMode={noop}
    onToggleSnap={noop} onToggleDraftOverlay={noop} onSplitAtPlayhead={noop} onTrimClip={noop}
    onDeleteClip={noop} onToggleTrackState={noop} />);
  const html = render(4);
  expect(html.match(/class="agent-range"/g)).toHaveLength(2);
  expect(html).toContain('Pending Editor A edit to shot, frames 12 through 31');
  expect(html).toContain('clip-selected');
  expect(render(4, 'list')).toContain('Pending on v1 from frame 12 through 31');
  expect(render(5, 'list')).not.toContain('Pending on v1');
  expect(render(5)).not.toContain('agent-outline');
  expect(render()).not.toContain('agent-outline');
  expect(noop).not.toHaveBeenCalled();
});

it('offers task recovery once per run and individual reversals on a draft', () => {
  const history = ['agent', 'agent', 'human'].map((actor,i) => ({
    branchId:'rough', revision:i+1, previousRevision:i, status:'committed' as const, transactionId:'edit'+i, actor,
    timestamp:'', paths:[], resultDigest:'', runId:actor === 'agent' ? 'one' : undefined,
  }));
  const html = renderToStaticMarkup(<HistoryPanel native activeBranch="rough" history={history}
    onRevertRun={vi.fn()} onRecover={vi.fn()} onRestoreRevision={vi.fn()} />);
  expect(html.match(/Compare task/g)).toHaveLength(1);
  expect(html).toContain('Restore checkpoint');
  expect(html).toContain('Undo last agent edit');
  expect(html).toContain('Undo r1');
  for (const revision of [0, 1, 2]) expect(html).toContain(`Restore r${revision}…`);
  expect(html).not.toContain('Undo r3');
  expect(html).not.toContain('disabled');
  const inherited = renderToStaticMarkup(<HistoryPanel native activeBranch="nested" history={history}
    onRevertRun={vi.fn()} onRecover={vi.fn()} onRestoreRevision={vi.fn()} />);
  expect(inherited).toContain('Inherited from rough');
  expect(inherited).not.toContain('Restore r');
  expect(inherited).not.toContain('Compare task');
});
