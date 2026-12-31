/// <reference types="vite/client" />
import { invoke } from '@tauri-apps/api/core';
import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { version } from '../../package.json';
import { creator, credits, links } from '../../../StudioCredits.json';
import { isTauriEnv } from '../api';
import { AboutFilm } from './AboutFilm';
import license from '../../../../LICENSE?raw';
import studioIcon from '../../../../website/assets/icon.png';
import './about.css';

export { studioIcon };

const paths = {
  credits: 'M14 20v-2a5 5 0 0 0-5-5H7a5 5 0 0 0-5 5v2M12 7a4 4 0 1 1-8 0 4 4 0 0 1 8 0ZM16 4a3.5 3.5 0 0 1 0 7M17 14a5 5 0 0 1 5 5v1',
  license: 'M6 2h8l5 5v13a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2ZM13 2v6h6M8 12h7M8 16h5',
  website: 'M22 12a10 10 0 1 1-20 0 10 10 0 0 1 20 0ZM2 12h20M12 2C6 7 6 17 12 22 18 17 18 7 12 2Z',
  source: 'M6 6l-5 6 5 6M18 6l5 6-5 6M15 3 9 21',
  copy: 'M9 8h10a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H9a2 2 0 0 1-2-2V10a2 2 0 0 1 2-2ZM3 16V4a2 2 0 0 1 2-2h10',
  check: 'M3 12l6 6L21 5',
  back: 'M15 5l-7 7 7 7',
  close: 'M5 5l14 14M5 19 19 5',
};

function Glyph({ name }: { name: keyof typeof paths }) {
  return <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor"
    strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
    <path d={paths[name]} />
  </svg>;
}

function VersionButton() {
  const [copied, setCopied] = useState(false);
  const label = useRef<HTMLSpanElement>(null);
  useEffect(() => {
    if (!copied) return;
    const id = setTimeout(() => setCopied(false), 2000);
    return () => clearTimeout(id);
  }, [copied]);

  async function copy() {
    try {
      await navigator.clipboard.writeText('OVP Studio Version ' + version);
      setCopied(true);
    } catch {
      // WebKit can disable clipboard access. Keep manual copying available.
      if (label.current) window.getSelection()?.selectAllChildren(label.current);
    }
  }
  return <button className="about-version" title={copied ? 'Copied' : 'Copy version information'}
    aria-label={copied ? 'Version copied' : 'Copy version ' + version} onClick={() => void copy()}>
    <span ref={label}>Version {version}</span>
    <Glyph name={copied ? 'check' : 'copy'} />
  </button>;
}

export function AboutDialog({ onClose }: { onClose: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [page, setPage] = useState<'Credits' | 'License' | null>(null);
  const [error, setError] = useState('');
  const back = useRef<HTMLButtonElement>(null);
  const restore = useRef<HTMLButtonElement | null>(null);
  const pressedOutside = useRef(false);

  useLayoutEffect(() => {
    const el = dialog.current!;
    el.showModal();
    return () => el.close();
  }, []);

  useLayoutEffect(() => {
    setError('');
    if (page) back.current?.focus();
    else restore.current?.focus();
  }, [page]);

  function external(link: keyof typeof links) {
    if (isTauriEnv()) {
      void invoke('open_studio_link', { link }).catch(() => setError('Could not open ' + links[link]));
    } else {
      window.open(links[link], '_blank', 'noopener,noreferrer');
    }
  }

  return <dialog ref={dialog} className="studio-about" aria-label="About OVP Studio"
    onKeyDown={event => {
      // Browsers can make repeated native dialog cancels non-cancelable.
      // Handle Back before the native close request reaches the dialog.
      if (page && event.key === 'Escape' && !event.nativeEvent.isComposing) {
        event.preventDefault();
        event.stopPropagation();
        setPage(null);
      }
    }}
    onCancel={event => { event.preventDefault(); onClose(); }}
    onClose={event => { if (!event.currentTarget.open) onClose(); }}
    onPointerDown={event => { pressedOutside.current = event.target === event.currentTarget; }}
    onClick={event => { if (pressedOutside.current && event.target === event.currentTarget) onClose(); }}>
    <button className="about-close" aria-label="Close About OVP Studio" onClick={onClose}><Glyph name="close" /></button>
    <div className="about-overview" hidden={page !== null}>
      <AboutFilm visible={!page} />
      <img className="about-icon" src={studioIcon} alt="" />
      <h2><strong>OVP</strong> Studio</h2>
      <VersionButton />
      <p className="about-author">Created by {creator}</p>
      <div className="about-actions">
        <button onClick={e => { restore.current = e.currentTarget; setPage('Credits'); }}><Glyph name="credits" />Credits</button>
        <button onClick={e => { restore.current = e.currentTarget; setPage('License'); }}><Glyph name="license" />License</button>
        <button onClick={() => external('website')}><Glyph name="website" />Website</button>
        <button onClick={() => external('source')}><Glyph name="source" />Source Code</button>
      </div>
    </div>
    {page && <div className="about-detail">
      <div className="about-detail-header">
        <button ref={back} onClick={() => setPage(null)}><Glyph name="back" />Back</button>
        <img src={studioIcon} alt="" width="25" height="25" />Open Video Project · V5
      </div>
      <h2>{page}</h2>
      {page === 'Credits' ? <>
        <div className="about-creator">
          <div>Created by<strong>{creator}</strong></div>
          <button onClick={() => external('social')}>@AIandDesign</button>
          <button onClick={() => external('profile')}>ai-created.com</button>
        </div>
        <dl tabIndex={0} aria-label="Contributors and project credits">
          {credits.map(({ role, name }) => <div key={role}><dt>{role}</dt><dd>{name}</dd></div>)}
        </dl>
        <button className="about-notices" onClick={() => external('notices')}>Third-party notices ↗</button>
      </> : <>
        <p>OVP Studio is distributed under the GNU GPL, version 3 or later.</p>
        <pre tabIndex={0} aria-label="GNU General Public License">{license}</pre>
      </>}
    </div>}
    {error && <div className="about-error" role="alert">{error}</div>}
  </dialog>;
}
