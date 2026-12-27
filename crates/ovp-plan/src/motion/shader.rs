use super::*;
use crate::shaders::{gpu, Package};
use ovp_format::{digest_serialize, Sequence};
use serde_json::Value;

fn invalid(s: &str) -> OvpError {
    OvpError::new(ErrorCode::InvalidInput, s)
}

impl SceneRenderer {
    fn rgba8(&mut self, img: &SceneItem, w: u32, h: u32) -> OvpResult<Vec<u8>> {
        self.gpu.composite_encoded(
            w,
            h,
            &[build_layer(img, false)],
            None,
            TransferMode::Srgb,
            false,
            false,
        )
    }

    // Fixed, timeline-aligned analysis blocks give scrubbing and offline
    // export identical envelopes. The preroll settles the attack/release.
    fn shader_bands(
        &mut self,
        project: &Project,
        dir: &Path,
        sid: &str,
        seq: &Sequence,
        sample: i64,
    ) -> OvpResult<[f32; 5]> {
        let audio: Vec<_> = seq
            .clips
            .values()
            .filter(|c| {
                c.enabled
                    && seq
                        .tracks
                        .get(&c.track_id)
                        .is_some_and(|t| t.enabled && t.kind == TrackKind::Audio)
            })
            .collect();
        if audio.is_empty() {
            return Ok([0.; 5]);
        }
        let key = digest_serialize(&(
            &project.project_id,
            project.revision,
            sid,
            &seq.tracks,
            &seq.extensions,
            &audio,
            dir.to_string_lossy(),
        ))?;
        let start = sample / 48000 * 48000;
        if self
            .shader_audio
            .as_ref()
            .is_none_or(|(k, t, _)| k != &key || *t != start)
        {
            let from = (start - 24000).max(0);
            let (buf, _) =
                ovp_media::mix_sequence_from_files(project, sid, from, start + 48000, dir)?;
            let mut a = ovp_audio::music::MusicAnalyzer::new();
            a.push(&buf.left, &buf.right);
            let report = a.finish();
            let mut bands = vec![];
            for f in &report.frames {
                if f.sample < (start - from) as u64 {
                    continue;
                }
                let beat = report
                    .beats
                    .iter()
                    .rev()
                    .find(|&&s| s <= f.sample)
                    .map_or(0., |s| (1. - (f.sample - s) as f32 / 7200.).max(0.));
                bands.push([
                    (f.kick * 8.).min(1.),
                    (f.snare * 12.).min(1.),
                    (f.hat * 18.).min(1.),
                    beat.max((f.kick * 5.).min(1.)),
                    f.rms,
                ]);
            }
            self.shader_audio = Some((key, start, bands));
        }
        Ok(self
            .shader_audio
            .as_ref()
            .unwrap()
            .2
            .get(((sample - start) / 960) as usize)
            .copied()
            .unwrap_or_default())
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn shader_pixels(
        &mut self,
        project: &Project,
        dir: &Path,
        prefix: &Clip,
        p: &Package,
        params: &BTreeMap<String, Value>,
        current: &SceneItem,
        frame: i64,
        fps: Rational,
        w: u32,
        h: u32,
        depth: usize,
        visited: &mut Vec<String>,
        warnings: &mut Vec<String>,
    ) -> OvpResult<Vec<u8>> {
        let sid = visited
            .last()
            .ok_or_else(|| invalid("Missing sequence"))?
            .clone();
        let seq = &project.sequences[&sid];
        let mix = params.get("ovpMix").and_then(Value::as_f64).unwrap_or(1.) as f32;
        let aux = params
            .get("ovpAux")
            .and_then(Value::as_str)
            .map(|key| {
                seq.clips
                    .get(key)
                    .ok_or_else(|| invalid("The second shader input is missing"))
            })
            .transpose()?;
        let mut older = None;
        self.shader_work += 1;
        if self.shader_work > 128 {
            return Err(invalid("Too many nested shader passes for one frame"));
        }
        for f in (frame - p.history()).max(prefix.start)..=frame {
            let at = f - prefix.start;
            let input = if f == frame {
                self.rgba8(current, w, h)?
            } else {
                let first = self.motion_item(
                    project, dir, prefix, f, fps, w, h, depth, visited, warnings, None,
                )?;
                self.rgba8(&first, w, h)?
            };
            // A second input is a clip-local source tap. Do not recursively
            // evaluate its shader stack, even for reciprocal input mappings.
            let secondary = if let Some(other) = aux {
                let mut tap = other.clone();
                tap.effect_order.clear();
                tap.effects
                    .retain(|_, fx| fx.effect_type == "core.timewarp");
                tap.fades = None;
                let other_frame = tap.start + at.clamp(0, tap.length - 1);
                let scene = self.decode_source(
                    project,
                    dir,
                    &tap,
                    other_frame,
                    fps,
                    w,
                    h,
                    depth,
                    visited,
                    warnings,
                )?;
                Some(self.rgba8(&scene, w, h)?)
            } else {
                None
            };
            let audio = if p.source.contains("audio") {
                self.shader_bands(project, dir, &sid, seq, frame_sample(f, fps)?)?
            } else {
                [0.; 5]
            };
            older = Some(gpu::draw(
                p,
                params,
                &gpu::Frame {
                    width: w,
                    height: h,
                    pixels: &input,
                    aux: secondary.as_deref(),
                    previous: older.as_deref(),
                    at,
                    time: at as f32 / fps.to_f64() as f32,
                    progress: (at as f32 / (prefix.length - 1).max(1) as f32).clamp(0., 1.),
                    audio,
                    mix,
                },
            )?);
        }
        older.ok_or_else(|| invalid("Frame precedes shader clip"))
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn shader_preview(
        &mut self,
        project: &Project,
        dir: &Path,
        sid: &str,
        clip: &Clip,
        eid: Option<&str>,
        p: &Package,
        params: &BTreeMap<String, Value>,
        frame: i64,
        before: bool,
    ) -> OvpResult<Vec<u8>> {
        let seq = &project.sequences[sid];
        let fps = Rational::from_wire_positive(seq.fps)?;
        // Run the stack at the sequence's aspect ratio, so resolution, UVs and
        // second inputs all agree. Pad only after rendering the active canvas.
        let (width, height) = fitted_size(seq.width as usize, seq.height as usize, 320, 180);
        let (w, h) = (width as u32, height as u32);
        let mut prefix = clip.clone();
        if let Some(index) = clip
            .effect_order
            .iter()
            .position(|id| Some(id.as_str()) == eid)
        {
            prefix.effect_order.truncate(index);
        }
        prefix.fades = None;
        let frame = frame.clamp(clip.start, clip.start + clip.length - 1);
        let mut visited = vec![sid.to_owned()];
        let mut warnings = vec![];
        let item = self.motion_item(
            project,
            dir,
            &prefix,
            frame,
            fps,
            w,
            h,
            0,
            &mut visited,
            &mut warnings,
            None,
        )?;
        let output = if before {
            self.rgba8(&item, w, h)?
        } else {
            self.shader_pixels(
                project,
                dir,
                &prefix,
                p,
                params,
                &item,
                frame,
                fps,
                w,
                h,
                0,
                &mut visited,
                &mut warnings,
            )?
        };
        if (width, height) == (320, 180) {
            return shaders::png(&output);
        }
        let mut preview = vec![0; 320 * 180 * 4];
        let left = (320 - width) / 2;
        let top = (180 - height) / 2;
        for (row, pixels) in output.chunks_exact(width * 4).enumerate() {
            let start = ((top + row) * 320 + left) * 4;
            preview[start..start + pixels.len()].copy_from_slice(pixels);
        }
        shaders::png(&preview)
    }
}
