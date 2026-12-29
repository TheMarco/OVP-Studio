import { useEffect, useRef, useState, useSyncExternalStore } from 'react';
import { useProjectInvoke } from '../projectIPC';
import { takeShelf, type PlaceTake } from '../voiceoverTakes';
import './motion.css';

type Props = {
  scope: string;
  frame: number;
  branch: string;
  revision: number;
  onTake: PlaceTake;
};

function Audition({wav}: {wav: Uint8Array}) {
  const audio = useRef<HTMLAudioElement>(null);
  useEffect(() => {
    const url = URL.createObjectURL(new Blob([wav.buffer as ArrayBuffer], { type: 'audio/wav' }));
    if (audio.current) audio.current.src = url;
    return () => URL.revokeObjectURL(url);
  }, [wav]);
  return <audio controls ref={audio}/>;
}

function encodeWav(samples: Float32Array, sampleRate: number): Uint8Array {
  const buffer = new ArrayBuffer(44 + samples.length * 2);
  const view = new DataView(buffer);
  const writeText = (offset: number, text: string) => {
    for (let i = 0; i < text.length; i++) view.setUint8(offset + i, text.charCodeAt(i));
  };
  writeText(0, 'RIFF');
  view.setUint32(4, 36 + samples.length * 2, true);
  writeText(8, 'WAVE');
  writeText(12, 'fmt ');
  view.setUint32(16, 16, true);
  view.setUint16(20, 1, true);
  view.setUint16(22, 1, true);
  view.setUint32(24, sampleRate, true);
  view.setUint32(28, sampleRate * 2, true);
  view.setUint16(32, 2, true);
  view.setUint16(34, 16, true);
  writeText(36, 'data');
  view.setUint32(40, samples.length * 2, true);
  for (let i = 0; i < samples.length; i++) {
    const s = Math.max(-1, Math.min(1, samples[i]));
    view.setInt16(44 + i * 2, s < 0 ? s * 0x8000 : s * 0x7fff, true);
  }
  return new Uint8Array(buffer);
}

export function VoiceoverPanel({ scope, frame, branch, revision, onTake }: Props) {
  const invoke = useProjectInvoke();
  const [phase, setPhase] = useState<'idle' | 'countdown' | 'recording' | 'saving'>('idle');
  const [count, setCount] = useState(3);
  const [level, setLevel] = useState(0);
  const [elapsed, setElapsed] = useState(0);
  const takes = useSyncExternalStore(takeShelf.subscribe, () => takeShelf.read(scope));
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState('');
  const streamRef = useRef<MediaStream | null>(null);
  const recorderRef = useRef<MediaRecorder | null>(null);
  const chunksRef = useRef<Blob[]>([]);
  const pcmStop = useRef<((keep:boolean)=>void) | null>(null);
  const analyserRef = useRef<AnalyserNode | null>(null);
  const audioRef = useRef<AudioContext | null>(null);
  const timerRef = useRef<number | null>(null);
  const startRef = useRef(0);
  const revisionRef = useRef(0);
  const maxSeconds = 600;
  const recording=useRef(0);

  function stopTracks() {
    streamRef.current?.getTracks().forEach(t => t.stop());
    streamRef.current = null;
  }

  function clearTimer() {
    if (timerRef.current !== null) { window.clearInterval(timerRef.current); timerRef.current = null; }
  }

  useEffect(() => () => { // unmount: never leave the mic open
    ++recording.current;
    pcmStop.current?.(true);
    // Let onstop finish writing to the original shelf even after unmount.
    clearTimer();
    recorderRef.current?.state !== undefined && recorderRef.current?.state !== 'inactive' && recorderRef.current?.stop();
    stopTracks();
    void audioRef.current?.close();
  }, []);

  async function begin() {
    setMessage('');
    const token=++recording.current;
    startRef.current = frame; // original playhead: the take is placed here
    revisionRef.current = revision;
    setPhase('countdown');
    setCount(3);
    try {
      if (!navigator.mediaDevices?.getUserMedia || typeof AudioContext === 'undefined') {
        setPhase('idle');
        setMessage('Recording is unavailable in this webview. Check your system media components.');
        return;
      }
      const stream = await navigator.mediaDevices.getUserMedia({ audio: true });
      if(token!==recording.current){stream.getTracks().forEach(t=>t.stop());return}
      streamRef.current = stream;
    } catch (error) {
      if (token!==recording.current) return;
      setPhase('idle');
      setMessage(error instanceof DOMException && error.name==='NotAllowedError'
        ? 'Microphone access was denied. Allow recording, then try again.'
        : 'Could not open the microphone. Check your input device. '+String(error));
      return;
    }
    let remaining = 3;
    timerRef.current = window.setInterval(() => {
      remaining -= 1;
      if (remaining <= 0) {
        clearTimer();
        void startRecording().catch(()=>{cancel();setMessage('Recording is unavailable on this device.')});
      } else {
        setCount(remaining);
      }
    }, 1000);
  }

  async function startRecording() {
    const stream = streamRef.current;
    if (!stream) { setPhase('idle'); return; }
    chunksRef.current = [];
    const ctx = new AudioContext({sampleRate:48000});
    audioRef.current = ctx;
    const source = ctx.createMediaStreamSource(stream);
    const analyser = ctx.createAnalyser();
    analyser.fftSize = 512;
    source.connect(analyser);
    analyserRef.current = analyser;
    // With a real PulseAudio source WebKitGTK can start MediaRecorder
    // successfully and return zero bytes at stop. Capture the samples
    // directly on Linux, without monitoring the mic or requiring a codec.
    recorderRef.current = null;
    if (!/Linux/.test(navigator.platform) || typeof ctx.createScriptProcessor !== 'function') {
      try {
        const recorder = new MediaRecorder(stream);
        recorder.ondataavailable = e => { if (e.data.size > 0) chunksRef.current.push(e.data); };
        recorder.onstop = () => { void finishTake(); };
        recorder.start(250);
        recorderRef.current = recorder;
      } catch {
        // A missing encoder can also prevent startup on other platforms.
      }
    }
    if (!recorderRef.current) {
      const node = ctx.createScriptProcessor(1024,1,1);
      const blocks: Float32Array[] = [];
      let samples = 0;
      node.onaudioprocess = event => {
        const input = event.inputBuffer.getChannelData(0);
        const count = Math.min(input.length, maxSeconds*ctx.sampleRate - samples);
        if (count>0) { blocks.push(input.slice(0,count)); samples += count; }
      };
      source.connect(node);
      node.connect(ctx.destination);
      pcmStop.current = keep => {
        pcmStop.current = null;
        node.onaudioprocess = null;
        node.disconnect();
        if (!keep) return;
        if (samples) {
          const frames = new Float32Array(samples);
          let i = 0;
          for (const block of blocks) { frames.set(block,i); i += block.length; }
          takeShelf.keep(scope, encodeWav(frames,ctx.sampleRate), startRef.current,revisionRef.current);
        } else setMessage('No samples captured. Check the microphone and system audio output.');
        setPhase('idle');
      };
      void ctx.resume();
    }
    setPhase('recording');
    setElapsed(0);
    const started = Date.now();
    const data = new Uint8Array(analyser.fftSize);
    timerRef.current = window.setInterval(() => {
      analyser.getByteTimeDomainData(data);
      let peak = 0;
      for (const v of data) peak = Math.max(peak, Math.abs(v - 128) / 128);
      setLevel(peak);
      const s = (Date.now() - started) / 1000;
      setElapsed(s);
      if (s >= maxSeconds) stopRecorder();
    }, 100);
  }

  function stopRecorder() {
    clearTimer();
    setPhase('saving');
    if (pcmStop.current) {
      pcmStop.current(true);
      stopTracks();
      setLevel(0);
    }
    if (recorderRef.current?.state === 'recording' || recorderRef.current?.state === 'paused') {
      recorderRef.current.stop();
    }
    void audioRef.current?.close();
    audioRef.current = null;
  }

  async function finishTake() {
    stopTracks();
    setLevel(0);
    const blob = new Blob(chunksRef.current, { type: recorderRef.current?.mimeType || chunksRef.current[0]?.type || 'application/octet-stream' });
    const start = startRef.current, atRevision = revisionRef.current;
    chunksRef.current = [];
    if (blob.size === 0) { setPhase('idle'); setMessage('Empty take discarded.'); return; }
    let ctx: AudioContext | undefined;
    try {
      ctx = new AudioContext();
      const raw = await ctx.decodeAudioData(await blob.arrayBuffer());
      const offline = new OfflineAudioContext(1, Math.max(1, Math.ceil(raw.duration * 48000)), 48000);
      const src = offline.createBufferSource();
      src.buffer = raw;
      src.connect(offline.destination);
      src.start();
      const rendered = await offline.startRendering();
      const wav = encodeWav(rendered.getChannelData(0), 48000);
      takeShelf.keep(scope, wav, start, atRevision);
    } catch {
      // Keep the untouched recorder output, including after a panel change.
      // Passing a new ArrayBuffer to the decoder left the Blob intact.
      takeShelf.keepOriginal(scope, blob, start, atRevision);
    } finally {
      void ctx?.close().catch(() => {});
      setPhase('idle');
    }
  }

  async function saveOriginal(original: Blob) {
    setBusy(true);
    setMessage('');
    try {
      const dataUrl = await new Promise<string>((resolve, reject) => {
        const reader = new FileReader();
        reader.onload = () => resolve(String(reader.result));
        reader.onerror = () => reject(reader.error);
        reader.readAsDataURL(original);
      });
      const saved = await invoke<boolean>('save_original_take', {dataUrl});
      setMessage(saved ? 'Original recording saved.' : 'Recording kept in Takes.');
    } catch (error) {
      setMessage('Recording kept in Takes. Could not save the file. ' + String(error));
    } finally {
      setBusy(false);
    }
  }

  function cancel() {
    ++recording.current;
    pcmStop.current?.(false);
    clearTimer();
    if (recorderRef.current?.state === 'recording' || recorderRef.current?.state === 'paused') {
      recorderRef.current.onstop = null; // discard: skip take assembly
      recorderRef.current.stop();
    }
    chunksRef.current = [];
    stopTracks();
    void audioRef.current?.close();
    audioRef.current = null;
    setLevel(0);
    setPhase('idle');
    setMessage('Take cancelled.');
  }

  async function submitTake(id: number) {
    setMessage('');
    await takeShelf.submit(scope, id, onTake);
  }

  return (
    <fieldset className="motion-panel" disabled={busy}>
      <output aria-live="polite">{phase === 'recording' ? `Recording from frame ${startRef.current}` : message}</output>
      <h3>Microphone</h3>
      <p>Records mono 48 kHz WAV at the playhead. Branch: {branch}.</p>
      {phase === 'idle' && <div><button onClick={() => void begin()}>Record voiceover</button></div>}
      {phase === 'saving' && <p>Saving take…</p>}
      {phase === 'countdown' && <div><span>Starting in {count}…</span><button onClick={cancel}>Cancel</button></div>}
      {phase === 'recording' && <div>
        <progress value={Math.min(level, 1)} max={1} aria-label="Input level" />
        <span>{Math.floor(elapsed)}s of {maxSeconds}s max</span>
        <button onClick={() => stopRecorder()}>Stop &amp; keep take</button>
        <button onClick={cancel}>Cancel</button>
      </div>}
      {takes.length > 0 && <>
        <h3>Takes</h3>
        {takes.map(t => <div key={t.id}>
          <span>f{t.start}{t.revision !== revision ? ' · project changed since take' : ''}</span>
          {'original' in t ? <>
            <p role="status">Studio couldn’t decode this take. Save the original recording before quitting.</p>
            <button onClick={() => void saveOriginal(t.original)}>Save original…</button>
          </> : <>
            <Audition wav={t.wav} />
            {t.error && <p role="alert">Take kept. {t.error}</p>}
            {t.submitted ? <span>✓ placed</span>
              : <button disabled={t.placing} onClick={() => void submitTake(t.id)}>
                  {t.placing ? 'Placing…' : 'Use take'}
                </button>}
          </>}
          <button disabled={'wav' in t && t.placing} onClick={() => takeShelf.discard(scope, t.id)}>Discard</button>
        </div>)}
      </>}
    </fieldset>
  );
}
