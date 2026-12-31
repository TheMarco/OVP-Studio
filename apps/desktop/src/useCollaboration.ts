import { confirm } from '@tauri-apps/plugin-dialog';
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react';
import type { Collaborator } from './components/CollaborationBar';
import { useProjectInvoke } from './projectIPC';

type Status = {
  participants: Collaborator[];
  revision: number;
  eventCursor: string;
  eventsResyncRequired?: boolean;
  events?: {event: string; actor: string}[];
};
type Request = Record<string, unknown>;

export function useCollaboration(native: boolean, projectId: string, branch: string,
  notify: (kind: 'err' | 'info', text: string) => void,
  reconcile: (revision: number, gap: boolean) => void) {
  const invoke = useProjectInvoke();
  const [participants, setParticipants] = useState<Collaborator[]>([]);
  const gesture = useRef<string | null>(null);
  const generation = useRef(0);
  const scope = JSON.stringify([projectId, branch]);
  const activeScope = useRef(scope);
  useLayoutEffect(() => {
    activeScope.current = scope;
    setParticipants([]);
    return () => { activeScope.current = ''; };
  }, [scope]);
  const eventCursors = useRef(new Map<string, string>());
  const onStatus = useRef(reconcile);
  onStatus.current = reconcile;
  const send = useCallback((command: string, fields: Request = {}) => {
    const key = scope;
    const serial = activeScope.current === key ? ++generation.current : -1;
    const sinceEvent = command === 'status' ? eventCursors.current.get(key) : undefined;
    return invoke<Status>('studio_request', {branch, body: {action: 'collaboration', projectId, command, sinceEvent, ...fields}})
      .then(status => {
        if (serial !== generation.current || activeScope.current !== key) return;
        if (command === 'status') {
          eventCursors.current.set(key, status.eventCursor);
          onStatus.current(status.revision, !!status.eventsResyncRequired);
          if (status.events?.some(e => e.event === 'conflict.detected' && e.actor !== 'human')) {
            notify('info', 'An agent edit conflicted with the current cut.');
          }
        }
        // Countdown fields change at every poll. Only render visible changes.
        const next = status.participants.map((c): Collaborator => ({
          actor: c.actor, label: c.label, runId: c.runId, pairingId: c.pairingId, colorIndex: c.colorIndex,
          task: c.task, progress: c.progress, clipIds: c.clipIds, startFrame: c.startFrame, endFrame: c.endFrame,
          paused: c.paused, cancelled: c.cancelled, reserved: c.reserved, targetsChanged: c.targetsChanged,
          preview: c.preview, previewRevision: c.previewRevision,
        }));
        setParticipants(old => JSON.stringify(old) === JSON.stringify(next) ? old : next);
      });
  }, [invoke, projectId, branch, notify, scope]);

  useEffect(() => {
    if (!native) return;
    let stopped = false;
    let timer: number;
    async function poll() {
      try {
        await send('status', gesture.current ? {gestureId: gesture.current} : {});
      } catch {
        if (!stopped) setParticipants(old => old.length ? [] : old);
      } finally {
        if (!stopped) timer = window.setTimeout(poll, 600);
      }
    }
    void poll();
    return () => { stopped = true; ++generation.current; window.clearTimeout(timer); };
  }, [native, send]);

  function begin(clipIds: string[]) {
    const gestureId = `drag_${crypto.randomUUID()}`;
    gesture.current = gestureId;
    const started = native ? send('begin', {gestureId, transactionId: gestureId, clipIds})
      .catch(e => notify('err', 'Could not protect the drag. Revision checks are still active. ' + String(e))) : Promise.resolve();
    return {
      id: gestureId,
      ready: started,
      end() {
        if (gesture.current === gestureId) gesture.current = null;
        if (native) void send('end', {gestureId}).catch(() => {});
      },
    };
  }

  async function control({actor, runId, label, pairingId}: Collaborator, command: string) {
    try {
      if (command === 'disconnect') {
        if (!pairingId || !await confirm(
          `Revoke ${label}’s access to all cuts in this project? Saved edits stay in place. Reconnecting requires approval.`,
          {title: 'Disconnect agent', okLabel: 'Disconnect', cancelLabel: 'Keep connected'},
        ) || activeScope.current !== scope) return;
        await invoke('pairing_revoke_grant', {pairingId});
        if (activeScope.current === scope) await send('status');
      } else {
        await send(command, {actor, runId});
      }
    } catch (e) { notify('err', String(e)); }
  }

  return {participants, gesture, begin, control};
}
