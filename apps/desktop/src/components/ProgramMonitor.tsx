import { convertFileSrc } from '@tauri-apps/api/core';
import { useEffect, useRef, useState } from 'react';
import { formatSmpte, frameSample } from '../timecode';
import { displayRate } from '../projectFormat';
import type { HostMode, RenderedFramePayload, Sequence, ViewerRect } from '../types';

interface ProgramMonitorProps {
  sequence: Sequence;
  frame: number;
  totalFrames: number;
  playing: boolean;
  rate: number;
  inFrame: number | null;
  outFrame: number | null;
  frameData: RenderedFramePayload | null;
  compareProposalId: string | null;
  wipePct: number;
  setWipePct: (value: number) => void;
  isTauri: boolean;
  hostMode: HostMode | 'canvas';
  onChangeHostMode: (mode: HostMode | 'canvas', rect: ViewerRect | null) => void;
  onSyncUnderlayRect: (rect: ViewerRect) => void;
  onSeek: (frame: number) => void;
  onTogglePlay: () => void;
  onJog: (deltaRate: number) => void;
  onMarkIn: () => void;
  onMarkOut: () => void;
  onClearCompare: () => void;
}

export function ProgramMonitor({
  sequence,
  frame,
  totalFrames,
  playing,
  rate,
  inFrame,
  outFrame,
  frameData,
  compareProposalId,
  wipePct,
  setWipePct,
  isTauri,
  hostMode,
  onChangeHostMode,
  onSyncUnderlayRect,
  onSeek,
  onTogglePlay,
  onJog,
  onMarkIn,
  onMarkOut,
  onClearCompare,
}: ProgramMonitorProps) {
  const [showGuides, setShowGuides] = useState(true);
  const [showHudTc, setShowHudTc] = useState(true);
  const stageRef = useRef<HTMLDivElement>(null);

  const isUnderlay = isTauri && hostMode === 'underlay' && frameData?.presentedNative !== false;
  const monitorUrl = (handle?: string | null, mock?: string | null) =>
    handle ? convertFileSrc(handle, 'ovpframe') : mock ? 'data:image/png;base64,' + mock : undefined;
  const before = monitorUrl(frameData?.frameHandle, frameData?.pngBase64);
  const after = monitorUrl(frameData?.afterHandle, frameData?.afterPngBase64);
  const hasCompare = Boolean(compareProposalId && (after || frameData?.presentedNative));

  useEffect(() => {
    if (!isTauri || hostMode === 'canvas' || !stageRef.current) return;
    const sync = () => {
      const el = stageRef.current;
      if (!el) return;
      const r = el.getBoundingClientRect();
      onSyncUnderlayRect({
        x: r.left,
        y: r.top,
        width: r.width,
        height: r.height,
        scale: window.devicePixelRatio || 2,
        visible: true,
      });
    };
    sync();
    const ro = new ResizeObserver(sync);
    ro.observe(stageRef.current);
    window.addEventListener('resize', sync);
    return () => {
      ro.disconnect();
      window.removeEventListener('resize', sync);
    };
  }, [isTauri, hostMode, onSyncUnderlayRect]);

  const samplePos = frameSample(frame, sequence.fps);

  return (
    <section
      className={`monitor-column ${isUnderlay ? 'underlay-active' : ''}`}
      aria-label="Program Monitor"
    >
      <div className="panel-header">
        <div className="toolbar-group">
          <h2 className="panel-title">
            {hasCompare ? `Compare: Committed vs ${compareProposalId}` : 'Program Monitor'}
          </h2>
          <span className="pill mono">
            {sequence.width}×{sequence.height} • {displayRate(sequence.fps)}
          </span>
          {hasCompare && (
            <button type="button" className="btn btn-sm btn-pending" onClick={onClearCompare}>
              Exit Compare
            </button>
          )}
        </div>

        <div className="toolbar-group">
          {frameData && (
            <span className="pill mono monitor-performance" title="Compositor and total frame render time">
              {frameData.gpuDevice} • {(frameData.renderMs ?? frameData.gpuMs).toFixed(1)} ms
            </span>
          )}
          <button
            type="button"
            data-help="monitor-options" className="btn btn-sm view-options-btn"
            popoverTarget="monitor-view-popover"
            aria-label="Viewer display and playback options"
          >
            View Options ▾
          </button>
          <div id="monitor-view-popover" popover="auto" style={{ minWidth: '250px' }}>
            <div style={{ display: 'flex', flexDirection: 'column', gap: '10px' }}>
              <strong style={{ fontSize: '12px' }}>Monitor Presentation</strong>
              <label style={{ display: 'flex', alignItems: 'center', gap: '8px', fontSize: '12px' }}>
                <input
                  type="checkbox"
                  checked={showGuides}
                  onChange={(e) => setShowGuides(e.target.checked)}
                />
                Action / Title Safe Guides (10%)
              </label>
              <label style={{ display: 'flex', alignItems: 'center', gap: '8px', fontSize: '12px' }}>
                <input
                  type="checkbox"
                  checked={showHudTc}
                  onChange={(e) => setShowHudTc(e.target.checked)}
                />
                Timecode Burn-In Overlay
              </label>
              <div className="field-group">
                <label htmlFor="viewer-host-mode" className="field-label">
                  Preview window
                </label>
                <select
                  id="viewer-host-mode"
                  className="select-input"
                  value={hostMode}
                  onChange={(e) => {
                    const m = e.target.value as HostMode | 'canvas';
                    const r = stageRef.current?.getBoundingClientRect();
                    onChangeHostMode(
                      m,
                      r
                        ? {
                            x: r.left,
                            y: r.top,
                            width: r.width,
                            height: r.height,
                            scale: window.devicePixelRatio || 2,
                            visible: true,
                          }
                        : null
                    );
                  }}
                >
                  <option value="canvas">Embedded monitor</option>
                  <option value="underlay" disabled={!isTauri || !/Mac/.test(navigator.platform)}>
                    Native Metal Underlay (CAMetalLayer behind WKWebView)
                  </option>
                  <option value="front-child" disabled={!isTauri || !/Mac/.test(navigator.platform)}>
                    Native Metal Front Child NSView
                  </option>
                  <option value="detached" disabled={!isTauri}>
                    Detached native monitor
                  </option>
                </select>
              </div>
              {isTauri && frameData && (
                <div style={{ fontSize: '12px', lineHeight: 1.6, overflowWrap: 'anywhere' }}>
                  <div>Compositing · {frameData.gpuDevice}</div>
                  <div>Video decoding · {frameData.decoders?.map(name => name === 'software'
                    ? 'Software' : name === 'videotoolbox' ? 'VideoToolbox' : name.toUpperCase()).join(', ') || 'No video'}</div>
                  {frameData.renderMs !== undefined && (
                    <div>Frame time · {frameData.renderMs.toFixed(1)} ms / {(1000 * sequence.fps.d / sequence.fps.n).toFixed(1)} ms target</div>
                  )}
                </div>
              )}
              {!isTauri && (
                <div style={{ fontSize: '11px', color: 'var(--text-muted)' }}>
                  Native CAMetalLayer modes activate automatically inside the Tauri macOS app.
                </div>
              )}
            </div>
          </div>
        </div>
      </div>

      <div className={`monitor-stage ${isUnderlay ? 'underlay-hole' : ''}`}>
        <div
          ref={stageRef}
          className={`monitor-frame-wrap ${isUnderlay ? 'underlay-cutout' : ''}`}
          style={{aspectRatio: `${sequence.width} / ${sequence.height}`,
            width: `min(100%, 100cqh * ${sequence.width / sequence.height})`}}
        >
          {hostMode === 'detached' && frameData?.presentedNative && <span role="status">Playing in the native monitor</span>}
          {!isUnderlay && before && (
            <img
              className="monitor-img"
              src={before}
              alt={`Program frame ${frame}`}
            />
          )}

          {!isUnderlay && hasCompare && frameData && after && (
            <>
              <div
                className="compare-overlay"
                style={{ clipPath: `inset(0 0 0 ${wipePct}%)` }}
              >
                <img
                  className="monitor-img"
                  src={after}
                  alt={`Proposed frame ${frame}`}
                />
              </div>
              <div className="compare-divider" style={{ left: `${wipePct}%` }} />
              <span className="compare-tag" style={{ left: '8px', color: 'var(--accent-committed)' }}>
                BEFORE (r{frameData.revision})
              </span>
              <span className="compare-tag" style={{ right: '8px', color: 'var(--accent-pending)' }}>
                AFTER ({compareProposalId})
              </span>
            </>
          )}

          {isUnderlay && (
            <span className="compare-tag" style={{ left: '8px', color: 'var(--accent-committed)' }}>
              LIVE NATIVE CAMETALLAYER UNDERLAY
            </span>
          )}

          {showGuides && <div className="safe-guides" aria-hidden="true" />}
          {showHudTc && (
            <div className="monitor-hud-tc">
              {formatSmpte(frame, sequence.fps)} • f{frame}
            </div>
          )}
        </div>
      </div>

      {hasCompare && (
        <div
          style={{
            display: 'flex',
            alignItems: 'center',
            gap: '12px',
            padding: '6px 12px',
            background: 'var(--bg-elevated)',
            borderTop: '1px solid var(--border-subtle)',
          }}
        >
          <label htmlFor="compare-wipe-slider" className="field-label" style={{ whiteSpace: 'nowrap' }}>
            Before / After Split Wipe ({wipePct}%)
          </label>
          <input
            id="compare-wipe-slider"
            type="range"
            min={0}
            max={100}
            value={wipePct}
            onChange={(e) => setWipePct(Number(e.target.value))}
          />
        </div>
      )}

      <div className="transport-bar">
        <div className="tc-readout">
          <span className="tc-main" aria-label="Current timecode">
            {formatSmpte(frame, sequence.fps)}
          </span>
          <span className="tc-sub">
            f {frame} / {totalFrames}
          </span>
          <span className="tc-sub" title="Exact B(f) 48 kHz sample position">
            B(f) {samplePos.toLocaleString()} @ 48 kHz
          </span>
        </div>

        <div className="toolbar-group" role="group" aria-label="Playback transport controls">
          <button type="button" className="btn btn-sm" onClick={() => onSeek(0)} title="Jump to start (Home)">
            ⏮
          </button>
          <button type="button" className="btn btn-sm" onClick={() => onSeek(Math.max(0, frame - 1))} title="Step back 1 frame (←)">
            ◀ 1f
          </button>
          <button
            type="button"
            className={`btn btn-sm ${playing && rate < 0 ? 'btn-active' : ''}`}
            onClick={() => onJog(-1)}
            title="Shuttle reverse (J)"
          >
            J {rate < 0 ? `${rate}×` : ''}
          </button>
          <button
            type="button"
            className={`btn btn-sm ${playing && rate > 0 ? 'btn-primary' : ''}`}
            data-help="play" onClick={onTogglePlay}
            title="Play / Pause (Space / K)"
          >
            {playing ? '⏸ Pause' : '▶ Play'}
          </button>
          <button
            type="button"
            className={`btn btn-sm ${playing && rate > 1 ? 'btn-active' : ''}`}
            onClick={() => onJog(1)}
            title="Shuttle forward (L)"
          >
            L {rate > 1 ? `${rate}×` : ''}
          </button>
          <button
            type="button"
            className="btn btn-sm"
            onClick={() => onSeek(Math.min(totalFrames, frame + 1))}
            data-help="step-frame" title="Step forward 1 frame (→)"
          >
            1f ▶
          </button>
        </div>

        <div className="toolbar-group">
          <button type="button" className="btn btn-sm" data-help="mark-in" onClick={onMarkIn} title="Mark In (I)">
            In {inFrame !== null ? `f${inFrame}` : '—'}
          </button>
          <button type="button" className="btn btn-sm" data-help="mark-out" onClick={onMarkOut} title="Mark Out (O)">
            Out {outFrame !== null ? `f${outFrame}` : '—'}
          </button>
        </div>
      </div>
    </section>
  );
}
