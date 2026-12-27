//! Refill hardware playback independently of UI polling. The callback only
//! consumes the SPSC ring. Seeking replaces the clock and its queued samples.
use super::{audio_cursor::Windows, mix_with_windows};
use ovp_audio::{AudioBuffer48k, AudioClockController};
use ovp_format::{ErrorCode, OvpError, OvpResult, Project};
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

const SECOND: i64 = 48_000;
const WINDOW: i64 = 2 * SECOND;
type Window = (i64, Arc<AudioBuffer48k>);
pub struct SequencePlayback {
    pub fps: ovp_time::WireRational,
    started: std::time::Instant,
    start: i64,
    clock: Arc<AudioClockController>,
    recent: Arc<Mutex<VecDeque<Window>>>,
}

impl std::ops::Deref for SequencePlayback {
    type Target = AudioClockController;
    fn deref(&self) -> &Self::Target {
        &self.clock
    }
}

impl Drop for SequencePlayback {
    fn drop(&mut self) {
        self.clock.set_playing(false);
    }
}

fn slice(buffer: &AudioBuffer48k, offset: usize, count: usize) -> AudioBuffer48k {
    let range = offset..offset + count;
    AudioBuffer48k {
        left: buffer.left[range.clone()].to_vec(),
        right: buffer.right[range].to_vec(),
        is_mono: false,
    }
}

impl SequencePlayback {
    pub fn start(project: Project, sequence: String, start: i64, dir: PathBuf) -> OvpResult<Self> {
        let fps = project
            .sequences
            .get(&sequence)
            .ok_or_else(|| OvpError::new(ErrorCode::NotFound, "Sequence not found"))?
            .fps;
        let mut windows = Windows::playback();
        let mut read = move |pos: i64| {
            let end = pos
                .checked_add(WINDOW)
                .ok_or_else(|| OvpError::new(ErrorCode::NumberRange, "playback time overflow"))?;
            mix_with_windows(&project, &sequence, pos, end, &dir, &mut windows)
                .map(|(buf, _)| Arc::new(buf))
        };
        let mut window = read(start)?;
        let clock = Arc::new(AudioClockController::spawn()?);
        clock.seek_samples(start);
        let recent = Arc::new(Mutex::new(VecDeque::from([(start, window.clone())])));
        clock.push_buffer(slice(&window, 0, SECOND as usize));
        clock.set_playing(true);
        if clock.hardware_active() {
            let weak = Arc::downgrade(&clock);
            let meters = recent.clone();
            thread::Builder::new()
                .name("ovp-mix-ahead".into())
                .spawn(move || {
                    let mut begin = start;
                    let mut fed = start + SECOND;
                    while let Some(clock) = weak.upgrade() {
                        if !clock.is_playing() {
                            break;
                        }
                        let target = clock.position_samples().saturating_add(SECOND);
                        if fed >= target {
                            thread::sleep(Duration::from_millis(20));
                            continue;
                        }
                        if fed == begin + WINDOW {
                            begin = fed;
                            window = match read(begin) {
                                Ok(buf) => buf,
                                Err(_) => {
                                    clock.set_playing(false);
                                    break;
                                }
                            };
                            let mut queue = meters.lock().unwrap();
                            if queue.len() >= 2 {
                                queue.pop_front();
                            }
                            queue.push_back((begin, window.clone()));
                        }
                        let end = target.min(begin + WINDOW);
                        clock.push_buffer(slice(
                            &window,
                            (fed - begin) as usize,
                            (end - fed) as usize,
                        ));
                        fed = end;
                    }
                })
                .map_err(|e| OvpError::new(ErrorCode::WorkerCrash, e.to_string()))?;
        }
        Ok(Self {
            clock,
            recent,
            fps,
            started: std::time::Instant::now(),
            start,
        })
    }

    pub fn position_samples(&self) -> i64 {
        if self.clock.hardware_active() {
            self.clock.position_samples()
        } else {
            self.start + (self.started.elapsed().as_secs_f64() * SECOND as f64) as i64
        }
    }

    pub fn meter_buffer(&self, pos: i64) -> Option<Window> {
        self.recent
            .lock()
            .ok()?
            .iter()
            .find(|(start, buf)| pos >= *start && pos - start < buf.len() as i64)
            .cloned()
    }
}
