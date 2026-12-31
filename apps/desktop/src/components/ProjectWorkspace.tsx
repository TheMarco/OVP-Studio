import { HelpHost } from './GuidedHelp';
import { invoke } from '@tauri-apps/api/core';
import { open, save, confirm } from '@tauri-apps/plugin-dialog';
import { useCallback, useEffect, useLayoutEffect, useRef, useState, type ComponentType } from 'react';
import { createOvpClient, createPreviewProject, isTauriEnv, type OvpClient } from '../api';
import { ProjectIPC, projectInvoke } from '../projectIPC';
import { cutName, messageFor, type ProjectFormat } from '../projectFormat';
import type { OpenProjectResponse } from '../types';
import { AboutDialog, studioIcon } from './AboutDialog';
import { drawFilm } from './AboutFilm';
import { ProjectSettings } from './ProjectSettings';
import './projects.css';

export type Panel = 'inspector' | 'motion' | 'review' | 'cuts' | 'history';
export interface TimelineView { zoom: number; mode: 'canvas' | 'list'; left: number }
interface EditorView {
  cut: string;
  frame?: number;
  selection?: string[];
  selected?: string | null;
  inFrame?: number | null;
  outFrame?: number | null;
  panel?: Panel;
  editMode?: 'ripple' | 'place';
  snap?: boolean;
  beatSnap?: string;
  overlay?: boolean;
  timeline?: TimelineView;
}
interface Recent { dir: string; name: string; id: string; cut: string }
interface Tab { dir: string; name: string; demo: boolean; view: EditorView }
interface Session {
  key: number;
  tab: Tab;
  client: OvpClient;
  opened: OpenProjectResponse;
  ipc: typeof invoke;
}
export interface EditorProps {
  session: Session;
  settings: boolean;
  askOpen: boolean;
  openHelp: () => void;
  closeSettings: () => void;
  onCut: (cut: string) => void;
  onBusy: (busy: boolean) => void;
  resetDemo: () => void;
}

const storageKey = 'studio.recentProjects';
function recentProjects(): Recent[] {
  if (!isTauriEnv()) return [];
  try {
    const items: unknown = JSON.parse(localStorage.getItem(storageKey) ?? '[]');
    if (Array.isArray(items)) return items.filter(r => r &&
      [r.dir,r.id,r.name,r.cut].every(v => typeof v === 'string' && v.length > 0)).slice(0,12);
  } catch { /* Storage may be unavailable on restricted hosts. */ }
  return [];
}

function WelcomeArt() {
  const canvas = useRef<HTMLCanvasElement>(null);
  useLayoutEffect(() => {
    const context = canvas.current?.getContext('2d');
    if (!context) return;
    context.setTransform(2,0,0,2,0,0);
    drawFilm(context,1.5);
  }, []);
  return <div className="project-art" aria-hidden="true">
    <canvas width={1280} height={556} ref={canvas}/><img src={studioIcon} alt=""/>
  </div>;
}

const icons = {
  film: 'M3 4h18v16H3zM7 4v16m10-16v16M3 9h4m10 0h4M3 15h4m10 0h4M7 12h10',
  help: 'M22 12a10 10 0 1 1-20 0 10 10 0 1 1 20 0M9 9a3 3 0 1 1 4.4 2.7Q12 12.3 12 14M12 17v.1',
  plus: 'M5 12h14M12 5v14',
  folder: 'M2 18V5a1 1 0 0 1 1-1h6l3 3h9v12H3a1 1 0 0 1-1-1ZM2 10h19',
  demo: 'M3 5h18v14H3zM10 9l5 3-5 3z',
  grid: 'M3 3h7v7H3zM14 3h7v7h-7zM3 14h7v7H3zM14 14h7v7h-7z',
  settings: 'M4 6h8m4 0h4M4 12h2m4 0h10M4 18h10m4 0h2M12 4h4v4h-4zM6 10h4v4H6zM14 16h4v4h-4z',
};
function Icon({name}: {name: keyof typeof icons}) {
  return <svg width="16" height="16" viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="currentColor"
    strokeWidth="1.7" strokeLinejoin="round" strokeLinecap="round"><path d={icons[name]}/></svg>;
}

export function ProjectWorkspace({Editor}: {Editor: ComponentType<EditorProps>}) {
  const native = isTauriEnv();
  const [tabs,setTabs] = useState<Tab[]>([]);
  const [active,setActive] = useState<Session | null>(null);
  const [recent,setRecent] = useState(recentProjects);
  const [message,setMessage] = useState('');
  const [modal,setModal] = useState<'new' | 'settings' | 'about' | 'help' | null>(null);
  const [busy,setBusy] = useState(false);
  const [navigating,setNavigating] = useState(false);
  const navigation = useRef(false);
  const nextSession = useRef(0);
  // The Vite preview has no filesystem. Only its live, in-memory examples use this map.
  const examples = useRef(new Map<string,OvpClient>());
  const selected = useRef<HTMLButtonElement>(null);
  useLayoutEffect(() => { selected.current?.scrollIntoView({block:'nearest',inline:'nearest'}); }, [active]);
  useEffect(() => {
    if (native) try { localStorage.setItem(storageKey,JSON.stringify(recent)); } catch { /* Editing still works. */ }
  }, [native,recent]);

  const rememberCut = useCallback((cut: string) => {
    if (!active || active.tab.demo) return;
    setRecent(list => list.map(item => item.dir === active.tab.dir && item.cut !== cut ? {...item,cut} : item));
  },[active]);

  function activate(opened: OpenProjectResponse, currentTabs: Tab[], reset = false) {
    const {projectDir:dir,project,inspect,projectSession} = opened;
    const existing = currentTabs.find(t => t.dir === dir);
    const previous = recent.find(t => t.dir === dir && t.id === project.projectId);
    const cut = !reset && previous && inspect.branches.includes(previous.cut) ? previous.cut : 'main';
    const tab: Tab = existing && !reset ? existing : {dir,name:project.name,demo:!!opened.demo,view:{cut}};
    if (!inspect.branches.includes(tab.view.cut)) tab.view = {cut: 'main'};
    setTabs(existing ? currentTabs.map(t => t === existing ? tab : t) : [...currentTabs,tab]);
    if (active?.tab !== tab || active.opened.projectSession !== projectSession) {
      setActive({key: ++nextSession.current,tab,client:native ? createOvpClient(projectSession) : examples.current.get(dir)!,
        opened,ipc:projectInvoke(projectSession)});
    }
    if (!tab.demo) {
      const item = {dir, id:project.projectId, name:tab.name, cut:tab.view.cut};
      setRecent(list => [item,...list.filter(t => t.dir !== dir)].slice(0,12));
    }
  }

  async function navigate(action: () => Promise<void>, reportInDialog = false) {
    if (navigation.current || busy) return;
    navigation.current = true;
    setNavigating(true);
    setMessage('');
    try { await action(); }
    catch (e) {
      if (reportInDialog) throw e;
      setMessage(messageFor(e));
    } finally { navigation.current = false; setNavigating(false); }
  }

  async function select(tab: Tab | null, closing?: Tab) {
    if (tab === active?.tab && !closing) return;
    await navigate(async () => {
      const remaining = closing ? tabs.filter(t => t !== closing) : tabs;
      const response = native ? await invoke<OpenProjectResponse | null>('project_focus',
        {dir:tab?.dir ?? null,close:closing?.dir ?? null}) :
        tab ? await examples.current.get(tab.dir)!.openProject(tab.dir) : null;
      if (response && tab !== active?.tab) activate(response,remaining);
      else {
        setTabs(remaining);
        if (!tab) setActive(null);
      }
    });
  }

  function close(tab: Tab) {
    const index = tabs.indexOf(tab);
    const next = tab === active?.tab ? tabs[index+1] ?? tabs[index-1] : active?.tab;
    void select(next ?? null,tab);
  }

  async function openProject(path?: string) {
    if (!native && !path) {
      if (active) await select(null);
      setMessage('In browser preview, choose a recent project or create a temporary one. Desktop Studio can open .ovp folders.');
      return;
    }
    await navigate(async () => {
      const dir = path ?? await open({directory:true,multiple:false,title:'Open Project'});
      if (!dir) return;
      const client = native ? createOvpClient() : examples.current.get(dir);
      if (!client) throw Error('This preview project is no longer available.');
      const opened = await client.openProject(dir);
      if (opened) activate(opened,tabs);
    });
  }

  async function create(format: ProjectFormat, name: string) {
    await navigate(async () => {
      const file = name.toLowerCase().endsWith('.ovp') ? name : name + '.ovp';
      const path = native ? await save({title:'New Project',defaultPath:file,filters:[{name:'Open Video Project',extensions:['ovp']}]}) : 'Preview/' + file;
      if (!path) return;
      const dir = path.toLowerCase().endsWith('.ovp') ? path : path + '.ovp';
      const title = dir.split(/[\\/]/).pop()?.slice(0,-4) || 'Untitled';
      if (tabs.some(t => t.dir === dir) || examples.current.has(dir)) throw Error('This project is already open. Choose another name.');
      if (native) {
        const opened = await invoke<OpenProjectResponse>('project_create',{dir,name:title,width:format.width,
          height:format.height,fpsNum:format.fps.n,fpsDen:format.fps.d});
        activate(opened,tabs);
      } else {
        const client = createPreviewProject(title,format);
        examples.current.set(dir,client);
        activate((await client.openProject(dir))!,tabs);
      }
      setModal(null);
    },true);
  }

  async function demo(reset = false) {
    const existing = tabs.find(t => t.demo);
    if (!reset && existing) return select(existing);
    await navigate(async () => {
      if (reset) {
        const ok = native ? await confirm('Start a fresh demo? Studio keeps the previous demo alongside it.',
          {title:'Reset Demo',okLabel:'Reset Demo',cancelLabel:'Cancel'}) : window.confirm('Reset the browser demo?');
        if (!ok) return;
      }
      const client = createOvpClient();
      const opened = await client.openDemo(reset);
      if (!native) examples.current.set(opened.projectDir,client);
      activate({...opened,demo:true},tabs,reset);
    });
  }

  useEffect(() => {
    if (!native) return;
    let alive = true;
    // Explicit opt-in for packaged demo/CI launches. A normal launch has no editing target.
    void invoke<boolean>('launch_demo').then(show => { if (alive && show) void demo(); })
      .catch(e => { if (alive) setMessage(messageFor(e)); });
    return () => { alive = false; };
  },[native]);

  useEffect(() => {
    function shortcut(e: KeyboardEvent) {
      if (native && e.key==='F1' && !e.defaultPrevented && !document.querySelector('dialog[open]')) {
        e.preventDefault();
        if(!busy && !navigation.current) setModal('help');
        return;
      }
      if (!(e.ctrlKey || e.metaKey) || e.altKey || document.querySelector('dialog[open]')) return;
      // WebKitGTK reports Shift+Tab as "Unidentified". Shift also changes
      // the comma key to "<" on US keyboards. Both keep their physical code.
      const key = e.code === 'Tab' ? 'tab' : e.code === 'Comma' ? ',' : e.key.toLowerCase();
      if (!['o','n','w','tab',','].includes(key)) return;
      if (key === ',' && !e.shiftKey) return;
      e.preventDefault();
      if (busy || navigation.current) return;
      if (key === 'n') setModal('new');
      if (key === 'o') void openProject();
      if (key === ',' && active) setModal('settings');
      if (key === 'w' && active) close(active.tab);
      if (key === 'tab' && tabs.length) {
        const index = active ? tabs.indexOf(active.tab) : (e.shiftKey ? 0 : -1);
        void select(tabs[(index + (e.shiftKey ? -1 : 1) + tabs.length) % tabs.length]);
      }
    }
    window.addEventListener('keydown',shortcut);
    return () => window.removeEventListener('keydown',shortcut);
  });

  const disabled = busy || navigating;
  return <div className="projects-workspace">
    {!!tabs.length && <nav data-help="project-tabs" aria-label="Project tabs" className="project-strip">
      <button disabled={disabled} title="Recent Projects" onClick={() => void select(null)} aria-pressed={!active}><Icon name="grid"/>Projects</button>
      <div className="project-tabs">
        {tabs.map(tab => {
          const sameName = tabs.some(t => t !== tab && t.name === tab.name);
          const focused = tab === active?.tab;
          return <div className={'project-tab' + (focused ? ' is-current' : '')} key={tab.dir}>
            <button ref={focused ? selected : undefined} disabled={disabled} aria-pressed={focused} title={tab.dir + ' · ' + cutName(tab.view.cut)}
              onClick={() => void select(tab)}><Icon name="film"/>
              <span>{tab.name}{sameName && <small>{tab.dir.split(/[\\/]/).slice(-2).join('/')}</small>}</span>
            </button>
            <button disabled={disabled} title={'Close ' + tab.name} aria-label={'Close ' + tab.name} onClick={() => close(tab)}>×</button>
          </div>;
        })}
      </div>
      <button disabled={disabled} data-help="project-new" title="New Project" aria-label="New Project" onClick={() => setModal('new')}><Icon name="plus"/></button>
      <span className="project-space"/>
      <button disabled={disabled} data-help="project-open" title="Open Project" aria-label="Open Project" onClick={() => void openProject()}><Icon name="folder"/>Open…</button>
      {active && <button disabled={disabled} data-help="settings" title="Project Settings (Ctrl+Shift+,)" aria-keyshortcuts="Control+Shift+,"
        onClick={() => setModal('settings')}><Icon name="settings"/>Project Settings</button>}
      {native && active && <button disabled={disabled} title="Ask Studio (F1)" aria-keyshortcuts="F1"
        onClick={() => setModal('help')}>Ask Studio</button>}
    </nav>}
    {message && <div className="project-error" role="alert">{message}<button aria-label="Dismiss message" onClick={() => setMessage('')}>×</button></div>}
    {active ? <ProjectIPC.Provider value={active.ipc}>
      <Editor key={active.key} session={active}
        askOpen={modal==='help'} openHelp={()=>setModal('help')} settings={modal === 'settings'} closeSettings={() => setModal(null)} onCut={rememberCut} onBusy={setBusy}
        resetDemo={() => void demo(true)}/>
    </ProjectIPC.Provider> : <main className="projects-home">
      <section className="project-start">
        <div className="start-actions">
          <WelcomeArt/><h1>OVP Studio</h1>
          <button aria-label="New Project" disabled={disabled} onClick={() => setModal('new')}><Icon name="plus"/>New Project</button>
          <button aria-label="Open Project" disabled={disabled} onClick={() => void openProject()}><Icon name="folder"/>Open Project</button>
          <button aria-label="Open Demo" disabled={disabled} onClick={() => void demo()}><Icon name="demo"/>Open Demo</button>
          {native && <button disabled={disabled} aria-label="Ask Studio" aria-keyshortcuts="F1" onClick={()=>setModal('help')}><Icon name="help"/>Ask Studio</button>}
          <button className="welcome-about" onClick={() => setModal('about')}>About OVP Studio</button>
        </div>
        <div className="project-list">
          <header><h2>Recent Projects</h2>
            {!!recent.length && <button title="Remove recent entries without deleting project files" onClick={() => setRecent([])}>Clear List</button>}
          </header>
          {recent.length ? <ul>{recent.map(entry => <li key={entry.dir}>
            <button disabled={disabled} onClick={() => void openProject(entry.dir)} title={entry.dir}>
              <Icon name="film"/><span>{entry.name}<small>{entry.dir}</small></span>
              <small>{cutName(entry.cut)}</small>
            </button>
            <button aria-label={'Remove ' + entry.name + ' from Recent Projects'} title="Remove from Recent Projects"
              onClick={() => setRecent(list => list.filter(i => i.dir !== entry.dir))}>×</button>
          </li>)}</ul> : <div className="recent-empty">
            <Icon name="film"/><h3>No recent projects</h3>
            <p>Create a project or open an existing one.<br/>{native ? 'You’ll find it here next time.' : 'Browser preview keeps projects in this session only.'}</p>
          </div>}
        </div>
      </section>
    </main>}
    {modal === 'new' && <ProjectSettings onClose={() => setModal(null)} onApply={create}/>}
    {!active && native && <HelpHost open={modal === 'help'} onOpen={()=>setModal('help')} onClose={()=>setModal(null)}/>}
    {modal === 'about' && <AboutDialog onClose={() => setModal(null)}/>}
  </div>;
}
