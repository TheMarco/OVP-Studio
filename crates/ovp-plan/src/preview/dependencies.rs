use super::*;
use ovp_format::media_path;
use std::collections::BTreeSet;

// Hash the *visible* graph at this instant, including both handles of a
// transition and the actual sampled time in each child sequence. Do not
// invalidate a shot for a cut elsewhere, a marker, a mix or a revision number.
struct Picture<'a> {
    project: &'a Project,
    dir: &'a Path,
    seen: BTreeSet<(&'a str, i64, Option<&'a str>)>,
    dynamic: bool,
    audio: BTreeSet<(&'a str, i64)>,
    sources: BTreeSet<&'a str>,
    parts: Vec<Value>,
}

impl<'a> Picture<'a> {
    fn collect(
        &mut self,
        sid: &'a str,
        frame: i64,
        depth: usize,
        below: Option<&'a str>,
    ) -> OvpResult<()> {
        if depth > 16 || self.seen.len() > 256 {
            return Err(invalid("Preview nesting limit exceeded"));
        }
        if !self.seen.insert((sid, frame, below)) {
            return Ok(());
        }
        let seq = self
            .project
            .sequences
            .get(sid)
            .ok_or_else(|| invalid("Unknown preview sequence"))?;
        let rate = Rational::from_wire_positive(seq.fps)?;
        self.parts
            .push(json!([sid, frame, seq.width, seq.height, seq.fps]));
        let mut active = BTreeSet::new();
        for (id, c) in &seq.clips {
            if c.enabled && c.start <= frame && frame < c.start + c.length {
                active.insert(id);
            }
        }
        for t in seq.transitions.values() {
            let left = &seq.clips[&t.left];
            let tr = &seq.tracks[&left.track_id];
            if !tr.enabled || tr.kind != TrackKind::Video {
                continue;
            }
            let cut = clip_end(left)?;
            if (cut - t.before..cut + t.after).contains(&frame) {
                self.parts.push(json!(t));
                active.extend([&t.left, &t.right]);
                if let TransitionKind::Mask(m) = &t.kind {
                    self.sources.insert(&m.asset_id);
                }
            }
        }
        for tid in &seq.track_order {
            if below == Some(tid.as_str()) {
                break;
            }
            let track = &seq.tracks[tid];
            if !track.enabled
                || track.kind == TrackKind::Audio
                || (below.is_some() && track.kind != TrackKind::Video)
            {
                continue;
            }
            for &cid in &active {
                let c = &seq.clips[cid];
                if c.track_id != *tid {
                    continue;
                }
                self.parts.push(json!([track.kind, cid, c]));
                if !c.enabled {
                    continue;
                }
                // History passes evaluate the prefix of the stack at earlier
                // instants. Walk backwards so stacked temporal taps compose.
                let mut times = BTreeSet::from([frame]);
                for id in c.effect_order.iter().rev() {
                    let fx = &c.effects[id];
                    if !fx.enabled {
                        continue;
                    }
                    if let Some(hash) = &fx.package_hash {
                        if fx.effect_type == ovp_domain::shader::KIND {
                            self.dynamic = true;
                            let shader = shaders::installed(hash)?;
                            for f in times.clone() {
                                times.extend((f - shader.history()).max(c.start)..=f);
                            }
                            for &f in &times {
                                if let Some(aux) = fx.params.get("ovpAux").and_then(Value::as_str) {
                                    let other = seq
                                        .clips
                                        .get(aux)
                                        .ok_or_else(|| invalid("Missing shader input"))?;
                                    self.parts.push(json!([aux, other]));
                                    let sample =
                                        other.start + (f - c.start).clamp(0, other.length - 1);
                                    self.source(other, sample, rate, depth)?;
                                }
                                if shader.source.contains("audio") {
                                    let block = frame_sample(f, rate)? / 48_000 * 48_000;
                                    self.sound(sid, block)?;
                                }
                            }
                        } else if ovp_domain::validate::studio_package(&fx.effect_type).is_none() {
                            self.dynamic = true;
                            plugins::installed(hash)?;
                        }
                    }
                    if let Some(path) = fx.params.get("lutPath").and_then(Value::as_str) {
                        self.dynamic = true;
                        let path = media_path::resolve(self.dir, path, None)?;
                        self.parts
                            .push(json!(media_path::content_hash(&path, true, |_, _| {})?));
                    }
                    if matches!(fx.effect_type.as_str(), "motion.mask" | "motion.depth") {
                        let id = ovp_domain::motion::option(fx, "assetId");
                        if !id.is_empty()
                            && !ovp_domain::motion::value(fx, "maps")
                                .as_array()
                                .is_some_and(|m| !m.is_empty())
                        {
                            self.sources.insert(id);
                        }
                    }
                    if fx.effect_type == "motion.trail" {
                        for f in times.clone() {
                            let at = f - c.start;
                            let resolved = motion::resolve(c, at);
                            for (_, delta) in motion::trail_taps(&resolved.effects[id], at) {
                                times.insert(f - delta);
                            }
                        }
                    }
                    if times.len() > 256 {
                        return Err(invalid("Preview history limit exceeded"));
                    }
                }
                let adjustment = c
                    .effects
                    .values()
                    .any(|f| f.enabled && f.effect_type == "motion.adjustment");
                for time in times {
                    if adjustment && time != frame {
                        self.collect(sid, time, depth + 1, Some(tid))?;
                    } else {
                        self.source(c, time, rate, depth)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn source(&mut self, c: &'a Clip, frame: i64, rate: Rational, depth: usize) -> OvpResult<()> {
        match &c.source {
            ClipSource::Asset { asset_id, .. } => {
                self.sources.insert(asset_id);
            }
            ClipSource::Text { style_id, .. } => {
                self.parts.push(json!(self.project.styles.get(style_id)))
            }
            ClipSource::Sequence { sequence_id } => {
                let child = &self.project.sequences[sequence_id];
                let time = eval_clip_source_seconds(c, frame - c.start, rate)?;
                self.collect(
                    sequence_id,
                    time.checked_mul(Rational::from_wire_positive(child.fps)?)?
                        .floor_i64()?,
                    depth + 1,
                    None,
                )?;
            }
            _ => {}
        }
        Ok(())
    }

    // Match shader_bands' one-second analysis window and half-second preroll.
    fn sound(&mut self, sid: &'a str, block: i64) -> OvpResult<()> {
        if !self.audio.insert((sid, block)) {
            return Ok(());
        }
        let seq = &self.project.sequences[sid];
        self.parts
            .push(json!([sid, block, seq.track_order, seq.extensions]));
        let mut active = BTreeSet::new();
        for t in seq
            .transitions
            .values()
            .filter(|t| t.kind == TransitionKind::EqualPower)
        {
            let cut = clip_end(&seq.clips[&t.left])?;
            if cut - t.before < block + 48000 && cut + t.after > block - 24000 {
                active.extend([&t.left, &t.right]);
                self.parts.push(json!(t));
            }
        }
        for (id, c) in &seq.clips {
            let track = &seq.tracks[&c.track_id];
            if track.enabled
                && track.kind == TrackKind::Audio
                && c.enabled
                && (active.contains(id)
                    || (c.start < block + 48000 && c.start + c.length > block - 24000))
            {
                self.parts.push(json!([id, c, track.mix]));
                match &c.source {
                    ClipSource::Asset { asset_id, .. } => {
                        self.sources.insert(asset_id);
                    }
                    ClipSource::Sequence { sequence_id } => {
                        // Nested audio can be stretched and crossfaded.
                        self.parts
                            .push(json!(render_dependency_digest(self.project, sequence_id)?));
                        self.sources
                            .extend(self.project.assets.keys().map(String::as_str));
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }
}

#[derive(Clone)]
pub(super) struct Fingerprint {
    pub(super) digest: String,
    pub(super) snapshot: Weak<Project>,
    media: Vec<String>,
    pub(super) dynamic: bool,
}
impl Fingerprint {
    // The live monitor holds immutable Arc snapshots. Within one revision
    // recheck external files, but avoid reserializing the whole visible stack.
    pub(super) fn matches(&self, p: &Project, dir: &Path, sid: &str, at: i64) -> bool {
        if std::ptr::eq(self.snapshot.as_ptr(), p) {
            return self.media.iter().all(|id| {
                let asset = &p.assets[id];
                media_path::verified(dir, &asset.uri, &asset.sha256).is_ok()
            });
        }
        key(p, dir, sid, at).is_ok_and(|k| k.digest == self.digest)
    }
}
pub(super) fn key(p: &Project, dir: &Path, sid: &str, at: i64) -> OvpResult<Fingerprint> {
    let mut picture = Picture {
        project: p,
        dir,
        seen: BTreeSet::new(),
        audio: BTreeSet::new(),
        dynamic: false,
        sources: BTreeSet::new(),
        parts: vec![json!([p.blend_space, p.color])],
    };
    if matches!(p.color, ColorConfig::Ocio { .. }) {
        picture.dynamic = true;
        picture
            .parts
            .push(json!(ocio::DisplayProcessor::preview_digest(&p.color)?));
    }
    picture.collect(sid, at, 0, None)?;
    let mut media = vec![];
    for id in picture.sources {
        let asset = p
            .assets
            .get(id)
            .ok_or_else(|| invalid("Missing preview media"))?;
        media_path::verified(dir, &asset.uri, &asset.sha256)?;
        media.push(id.to_owned());
        picture.parts.push(json!([
            id,
            asset.uri,
            asset.sha256,
            asset.streams,
            asset.extensions.as_ref().and_then(|e| e.get("ovp.probe"))
        ]));
    }
    let digest = digest_json(&Value::Array(picture.parts))?;
    Ok(Fingerprint {
        digest,
        snapshot: Weak::new(),
        media: if picture.dynamic { vec![] } else { media },
        dynamic: picture.dynamic,
    })
}
