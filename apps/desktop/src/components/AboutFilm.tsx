import { useEffect, useRef, useState } from 'react';
import { formatSmpte } from '../timecode';

// Same 640 × 278 film gate and four perforations per frame as AboutFilm.swift.
// The timecode belongs to this animation, independent of playback and project state.
export function drawFilm(ctx: CanvasRenderingContext2D, seconds: number) {
  ctx.clearRect(0, 0, 640, 278);
  ctx.globalCompositeOperation = 'lighter';
  function glow(x: number, y: number, radius: number, color: string, inner = 0) {
    const grad = ctx.createRadialGradient(x, y, inner, x, y, radius);
    grad.addColorStop(0, color);
    grad.addColorStop(1, 'transparent');
    return grad;
  }
  for (const [x, y, color] of [[64, 138, '#00f7f024'], [213, 142, '#145eff54'],
    [408, 127, '#7836ff57'], [576, 141, '#ff198f26']] as const) {
    ctx.fillStyle = glow(x, y, 135, color);
    ctx.fillRect(0, 0, 640, 278);
  }
  ctx.fillStyle = 'white';
  for (let i = 0; i < 135; i++) {
    const x = 320 + 318 * Math.sin(71.8 * i) + 7 * Math.sin(0.18 * seconds + i);
    const y = 134 + 106 * Math.cos(43.6 * i) + 11 * Math.cos(0.23 * seconds + i);
    ctx.globalAlpha = (0.36 + 0.23 * Math.sin(i + seconds * 0.9)) * (1 - Math.abs(y - 134) / 130);
    ctx.beginPath();
    ctx.arc(x, y, i % 9 === 0 ? 0.9 : 0.55, 0, 2 * Math.PI);
    ctx.fill();
  }

  for (const side of [-1, 1]) {
    const ink = ctx.createLinearGradient(320, 0, 320 + side * 340, 0);
    const colors = side < 0 ? ['#145eff', '#5856d6', '#145eff', '#00f7f0', '#32ade6']
      : ['#145eff', '#7836ff', '#af52de', '#ff198f', '#ff9500'];
    colors.forEach((color, i) => ink.addColorStop(i / 4, color));
    const bend = Math.sin(seconds * 0.41 + side);
    const point = (t: number, v: number): [number, number] => [
      320 + side * (150 * t + 193 * t * t),
      137 - side * (44 * Math.sin(4.13 * t - 0.52) * Math.min(1, 3 * t) + 6 * bend * t) + v * (9 + 49 * t * t),
    ];
    const strip = (a: number, b = a) => {
      const path = new Path2D();
      path.moveTo(...point(0, a));
      for (let i = 1; i <= 64; i++) path.lineTo(...point(i / 64, a));
      if (a !== b) {
        for (let i = 64; i >= 0; i--) path.lineTo(...point(i / 64, b));
        path.closePath();
      }
      return path;
    };
    const paint = (path: Path2D, alpha: number, width = 0, light = ink) => {
      ctx.globalAlpha = alpha;
      if (width) {
        ctx.lineWidth = width;
        ctx.strokeStyle = light;
        ctx.stroke(path);
      } else {
        ctx.fillStyle = light;
        ctx.fill(path);
      }
    };
    const stock = strip(-1, 1);
    const glint = point(0.7 + 0.22 * Math.sin(0.46 * seconds - side), side);
    paint(stock, 0.07);
    paint(stock, 0.23, 0, glow(...glint, 68, 'white'));
    for (const sign of [-1, 1]) {
      const rim = strip(sign);
      paint(rim, 0.04, 16);
      paint(rim, 0.09, 7);
      paint(rim, 0.25, 3);
      paint(rim, 0.85, 1.1);
      paint(strip(sign * 0.73, sign), 0.17);
      paint(strip(sign * 0.68), 0.42, 0.75);
      paint(rim, 1, 1.2, glow(...glint, 34, 'white'));
      for (let i = 1; i <= 6; i++) paint(strip(sign * (1 + i * (0.042 + 0.016 * bend))), 0.26 / i, 0.65);
    }

    const holes = new Path2D();
    const divisions = new Path2D();
    for (let i = -4; i <= 30; i++) {
      const t = (i + side * 4 * (seconds * 0.9 % 1)) / 26;
      if (t <= 0 || t > 1) continue;
      if (i % 4 === 0) {
        divisions.moveTo(...point(t, -0.68));
        divisions.lineTo(...point(t, 0.68));
      }
      for (const sign of [-1, 1]) {
        const [x, y] = point(t, 0.855 * sign);
        const w = 2.5 + 5.3 * t;
        const h = 2 + 4.7 * t * t;
        holes.roundRect(x - w / 2, y - h / 2, w, h, 1);
      }
    }
    paint(holes, 0.8);
    paint(divisions, 0.37, 1.4);
  }
  ctx.globalAlpha = 1;
  ctx.globalCompositeOperation = 'source-over';
  ctx.fillStyle = glow(320, 139, 98, '#060813', 51);
  ctx.fillRect(0, 0, 640, 278);
}

export function AboutFilm({ visible }: { visible: boolean }) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const code = useRef<HTMLSpanElement>(null);
  const [paused, setPaused] = useState(false);
  const elapsed = useRef(0);

  useEffect(() => {
    if (!visible) return;
    const ctx = canvas.current?.getContext('2d');
    if (!ctx) return;
    const motion = matchMedia('(prefers-reduced-motion: reduce)');
    const scale = Math.min(devicePixelRatio, 2);
    ctx.canvas.width = 640 * scale;
    ctx.canvas.height = 278 * scale;
    ctx.scale(scale, scale);
    let start = 0, request = 0, lastFrame = -1;

    const tick = (now: number) => {
      const seconds = elapsed.current + (request ? (now - start) / 1000 : 0);
      const frame = Math.floor(seconds * 24);
      if (frame !== lastFrame) {
        lastFrame = frame;
        drawFilm(ctx, seconds);
        if (code.current) code.current.textContent = formatSmpte(frame, { n: 24, d: 1 });
      }
      if (request) request = requestAnimationFrame(tick);
    };
    function stop() {
      if (request) elapsed.current += (performance.now() - start) / 1000;
      cancelAnimationFrame(request);
      request = 0;
    }
    function sync() {
      stop();
      if (!motion.matches && !paused && document.hasFocus() && !document.hidden) {
        start = performance.now();
        request = requestAnimationFrame(tick);
      }
    }
    tick(0);
    sync();
    motion.addEventListener('change', sync);
    document.addEventListener('visibilitychange', sync);
    window.addEventListener('blur', stop);
    window.addEventListener('focus', sync);
    return () => {
      stop();
      motion.removeEventListener('change', sync);
      document.removeEventListener('visibilitychange', sync);
      window.removeEventListener('blur', stop);
      window.removeEventListener('focus', sync);
    };
  }, [paused, visible]);

  const action = paused ? 'Play film animation' : 'Pause film animation';
  return <>
    <canvas className="about-film" ref={canvas} aria-hidden="true" />
    <button className="about-clock" aria-label={action} title={action} onClick={() => setPaused(!paused)}>
      <svg width="10" height="10" viewBox="0 0 10 10" fill="currentColor" aria-hidden="true">
        <path d={paused ? 'M2 1 9 5 2 9Z' : 'M1 1H4V9H1ZM6 1H9V9H6Z'} />
      </svg>
      <span ref={code} aria-hidden="true" />
    </button>
  </>;
}
