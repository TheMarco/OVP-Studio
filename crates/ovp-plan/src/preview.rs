//! Disposable background monitor frames. Each open workspace owns its cache.
//! Only the live monitor consults it. Masters, tools and comparisons bypass it.
use super::*;
use serde_json::{json, Value};
use std::io::{Read, Seek, SeekFrom};
use std::sync::{Arc, Mutex, Weak};

const BUDGET: u64 = 1024 * 1024 * 1024;
const MAX_FRAMES: i64 = 1800;

pub(crate) fn dimensions(w: u32, h: u32) -> (u32, u32) {
    let scale = (1280. / w as f64).min(720. / h as f64).min(1.);
    (
        ((w as f64 * scale).round() as u32).max(1),
        ((h as f64 * scale).round() as u32).max(1),
    )
}

fn invalid(msg: impl Into<String>) -> OvpError {
    OvpError::new(ErrorCode::InvalidInput, msg.into())
}

fn io(e: std::io::Error) -> OvpError {
    OvpError::new(
        ErrorCode::IoFailure,
        format!("Temporary preview storage: {e}"),
    )
}

mod dependencies;
use dependencies::{key, Fingerprint};

pub struct Frame {
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub warnings: Vec<String>,
}

#[derive(Clone)]
struct Entry {
    key: Fingerprint,
    warnings: Vec<String>,
}

struct Range {
    id: u64,
    branch: String,
    sid: String,
    owner: Option<String>,
    start: i64,
    end: i64,
    width: u32,
    height: u32,
    file: File,
    frames: BTreeMap<i64, Entry>,
    state: &'static str,
    error: Option<String>,
}

impl Range {
    fn size(&self) -> u64 {
        self.width as u64 * self.height as u64 * 4
    }
    fn capacity(&self) -> u64 {
        self.size() * (self.end - self.start) as u64
    }
    fn offset(&self, at: i64) -> u64 {
        self.size() * (at - self.start) as u64
    }
    fn matches(&self, branch: &str, sid: &str) -> bool {
        self.branch == branch && self.sid == sid
    }
    fn owned(&self, owner: Option<&str>) -> bool {
        owner.is_none() || owner == self.owner.as_deref()
    }
}

#[derive(Default)]
struct Storage {
    ranges: Vec<Range>,
    generation: u64,
}

#[derive(Clone, Default)]
pub struct PreviewCache(Arc<Mutex<Storage>>);

impl PreviewCache {
    /// The caller has already authorized this cut and snapshot. No client
    /// supplies a cache path, a project id to look up, or a worker identity.
    pub fn request(
        &self,
        p: Arc<Project>,
        dir: &Path,
        branch: &str,
        args: &Value,
        owner: Option<&str>,
    ) -> OvpResult<Value> {
        let sid = args["sequenceId"]
            .as_str()
            .unwrap_or(&p.main_sequence_id)
            .to_owned();
        let seq = p
            .sequences
            .get(&sid)
            .ok_or_else(|| invalid("Unknown preview sequence"))?;
        let cmd = args["command"]
            .as_str()
            .ok_or_else(|| invalid("Choose a preview command"))?;
        let mut cache = self.0.lock().unwrap();
        match cmd {
            // Only the local editor manages the shared project budget. Agent
            // commands stay scoped to the granted cut, sequence and owner.
            "clearProject" if owner.is_none() => cache.ranges.clear(),
            "clear" => cache
                .ranges
                .retain(|r| !r.matches(branch, &sid) || !r.owned(owner)),
            "cancel" => {
                for r in &mut cache.ranges {
                    if r.matches(branch, &sid) && r.owned(owner) && r.state == "rendering" {
                        r.state = "cancelled";
                    }
                }
            }
            "status" => {}
            "render" => {
                let start = args["start"]
                    .as_i64()
                    .ok_or_else(|| invalid("Set a preview In frame"))?;
                let end = args["end"]
                    .as_i64()
                    .ok_or_else(|| invalid("Set an exclusive preview end"))?;
                let duration = sequence_duration(seq)?
                    .checked_mul(Rational::from_wire_positive(seq.fps)?)?
                    .ceil_i64()?;
                if start < 0 || end <= start || end > duration {
                    return Err(invalid("Choose a nonempty range inside the sequence"));
                }
                if cache.ranges.iter().any(|r| r.state == "rendering") {
                    return Err(invalid("A preview is already rendering in this project"));
                }
                let (w, h) = dimensions(seq.width as u32, seq.height as u32);
                let stride = w as u64 * h as u64 * 4;
                let max = MAX_FRAMES.min((BUDGET / stride) as i64);
                if end - start > max {
                    return Err(invalid(format!(
                        "Choose up to {max} frames for this preview"
                    )));
                }
                let existing = cache.ranges.iter().position(|r| {
                    r.matches(branch, &sid)
                        && r.owner.as_deref() == owner
                        && r.start == start
                        && r.end == end
                        && r.width == w
                        && r.height == h
                });
                let used: u64 = cache.ranges.iter().map(Range::capacity).sum();
                if existing.is_none()
                    && (used + stride * (end - start) as u64 > BUDGET || cache.ranges.len() >= 32)
                {
                    return Err(invalid("Preview storage is full. Clear previews in the editor or choose a shorter range."));
                }
                cache.generation += 1;
                let id = cache.generation;
                let mut range = if let Some(i) = existing {
                    cache.ranges.remove(i)
                } else {
                    Range {
                        id,
                        branch: branch.into(),
                        sid: sid.clone(),
                        owner: owner.map(str::to_owned),
                        start,
                        end,
                        width: w,
                        height: h,
                        file: tempfile::tempfile().map_err(io)?,
                        frames: Default::default(),
                        state: "rendering",
                        error: None,
                    }
                };
                range.state = "rendering";
                range.id = id;
                range.error = None;
                cache.ranges.push(range);
                let weak = Arc::downgrade(&self.0);
                let project = p.clone();
                let dir = dir.to_owned();
                let sequence = sid.clone();
                if let Err(e) = std::thread::Builder::new()
                    .name("ovp-preview".into())
                    .spawn(move || {
                        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            render(&weak, id, &project, &dir, &sequence, start, end)
                        }))
                        .unwrap_or_else(|_| Err(invalid("Preview worker stopped")));
                        if let Some(store) = weak.upgrade() {
                            let mut store = store.lock().unwrap();
                            if let Some(r) = running(&mut store, id) {
                                r.state = if result.is_ok() { "ready" } else { "failed" };
                                r.error = result.err().map(|e| e.message);
                            }
                        }
                    })
                {
                    cache.ranges.pop();
                    return Err(io(e));
                }
            }
            _ => return Err(invalid("Unknown preview command")),
        }
        let ranges: Vec<_> = cache
            .ranges
            .iter()
            .filter(|r| r.matches(branch, &sid) && r.owned(owner))
            .collect();
        let bytes: u64 = ranges.iter().map(|r| r.capacity()).sum();
        let mut report = json!({"state":"idle","ranges":ranges.len(),"bytes":bytes});
        if owner.is_none() {
            report["otherRanges"] = json!(cache.ranges.len() - ranges.len());
            report["otherBytes"] =
                json!(cache.ranges.iter().map(Range::capacity).sum::<u64>() - bytes);
        }
        let Some(r) = ranges.last() else {
            return Ok(json!({"revision":p.revision,"report":report}));
        };
        report["state"] = json!(r.state);
        report["start"] = json!(r.start);
        report["end"] = json!(r.end);
        report["total"] = json!(r.end - r.start);
        report["ready"] = json!(r.frames.len());
        report["error"] = json!(r.error);
        let keys: Vec<_> = r
            .frames
            .iter()
            .map(|(&at, e)| (at, e.key.clone()))
            .collect();
        drop(cache);
        if cmd == "status" {
            let ready = keys
                .iter()
                .filter(|(at, k)| k.matches(&p, dir, &sid, *at))
                .count();
            report["ready"] = json!(ready);
            if ready < keys.len() && report["state"] == "ready" {
                report["state"] = json!("stale");
            }
        }
        Ok(json!({"revision":p.revision,"report":report}))
    }

    /// On any miss, invalidation, contention or read error use live playback.
    pub fn lookup(
        &self,
        p: &Project,
        dir: &Path,
        branch: &str,
        sid: &str,
        at: i64,
    ) -> Option<Frame> {
        let cache = self.0.try_lock().ok()?;
        let candidates: Vec<_> = cache
            .ranges
            .iter()
            .rev()
            .filter(|r| r.matches(branch, sid))
            .filter_map(|r| Some((r.id, r.frames.get(&at)?.key.clone())))
            .collect();
        drop(cache);
        let (id, matched) = candidates
            .into_iter()
            .find(|(_, k)| k.matches(p, dir, sid, at))?;
        let mut cache = self.0.try_lock().ok()?;
        let r = cache.ranges.iter_mut().find(|r| {
            r.id == id
                && r.frames
                    .get(&at)
                    .is_some_and(|e| e.key.digest == matched.digest)
        })?;
        let mut rgba = vec![0; r.size() as usize];
        let offset = r.offset(at);
        r.file.seek(SeekFrom::Start(offset)).ok()?;
        r.file.read_exact(&mut rgba).ok()?;
        Some(Frame {
            rgba,
            width: r.width,
            height: r.height,
            warnings: r.frames[&at].warnings.clone(),
        })
    }
}

fn running(store: &mut Storage, id: u64) -> Option<&mut Range> {
    store
        .ranges
        .iter_mut()
        .find(|r| r.id == id && r.state == "rendering")
}

fn render(
    weak: &Weak<Mutex<Storage>>,
    id: u64,
    p: &Arc<Project>,
    dir: &Path,
    sid: &str,
    start: i64,
    end: i64,
) -> OvpResult<()> {
    if weak
        .upgrade()
        .is_none_or(|store| running(&mut store.lock().unwrap(), id).is_none())
    {
        return Ok(());
    }
    let mut renderer = SceneRenderer::new(true)?;
    renderer.prepare_timeline(p);
    renderer.ensure_display(p)?;
    for at in start..end {
        let Some(store) = weak.upgrade() else { break };
        let previous = {
            let mut cache = store.lock().unwrap();
            let Some(range) = running(&mut cache, id) else {
                break;
            };
            range.frames.get(&at).map(|e| e.key.digest.clone())
        };
        drop(store);
        let mut digest = key(p, dir, sid, at)?;
        if !digest.dynamic {
            digest.snapshot = Arc::downgrade(p);
        }
        if previous.as_ref() == Some(&digest.digest) {
            if let Some(store) = weak.upgrade() {
                if let Some(r) = running(&mut store.lock().unwrap(), id) {
                    if let Some(entry) = r.frames.get_mut(&at) {
                        entry.key = digest;
                    }
                }
            }
            continue;
        }
        let (rgba, w, h, warnings) = renderer.render_monitor_rgba(p, sid, at, dir)?;
        if digest.dynamic && !digest.matches(p, dir, sid, at) {
            return Err(invalid(
                "Preview inputs changed while rendering. Render again.",
            ));
        }
        let Some(store) = weak.upgrade() else { break };
        let mut cache = store.lock().unwrap();
        let Some(r) = running(&mut cache, id) else {
            break;
        };
        if (w, h) != (r.width, r.height) || rgba.len() as u64 != r.size() {
            return Err(invalid("Invalid preview dimensions"));
        }
        let offset = r.offset(at);
        r.frames.remove(&at);
        r.file.seek(SeekFrom::Start(offset)).map_err(io)?;
        r.file.write_all(&rgba).map_err(io)?;
        r.frames.insert(
            at,
            Entry {
                key: digest,
                warnings,
            },
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests;
