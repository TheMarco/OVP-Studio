//! Editor commands and proposal compilation share the same package and control checks.
use super::*;
use crate::shaders;
use base64::{engine::general_purpose::STANDARD, Engine};
use ovp_domain::shader::KIND;

fn controls(
    p: &shaders::Package,
    a: &Value,
    existing: Option<&Effect>,
) -> OvpResult<BTreeMap<String, Value>> {
    let mut raw = json!({});
    if let Some(fx) = existing {
        for (k, v) in &fx.params {
            if p.controls().contains_key(k) {
                raw[k] = v.clone()
            }
        }
    }
    if let Some(preset) = a.get("preset") {
        let name = preset.as_str().ok_or_else(|| err("Invalid preset"))?;
        let preset = p.manifest["presets"][name]
            .as_object()
            .ok_or_else(|| err("Unknown shader preset"))?;
        for (k, v) in preset {
            raw[k] = v.clone()
        }
    }
    if let Some(values) = a.get("params") {
        for (k, v) in values
            .as_object()
            .ok_or_else(|| err("Expected a control map"))?
        {
            raw[k] = v.clone()
        }
    }
    let mut params = p.params(&raw, true)?;
    let prior = |k: &str| existing.and_then(|fx| fx.params.get(k)).cloned();
    let mix = a
        .get("mix")
        .cloned()
        .or_else(|| prior("ovpMix"))
        .unwrap_or(json!(1.0));
    if !mix.as_f64().is_some_and(|v| (0.0..=1.0).contains(&v)) {
        return Err(err("Mix must be between zero and one"));
    }
    params.insert("ovpMix".into(), mix);
    if let Some(id) = a.get("auxClipId").cloned().or_else(|| prior("ovpAux")) {
        if id != "" {
            if !id.as_str().is_some_and(is_valid_id) {
                return Err(err("Invalid second clip ID"));
            }
            params.insert("ovpAux".into(), id);
        }
    }
    Ok(params)
}
pub(super) fn command(
    project: &Project,
    dir: &Path,
    sid: &str,
    a: &Value,
    ops: &mut Vec<Operation>,
) -> OvpResult<Value> {
    // Editors send the original text. Parsing in Swift or JavaScript first
    // would discard duplicate keys before the package could be checked.
    let draft;
    let package = if a.get("manifestText").is_some() {
        if a.get("package").is_some() {
            return Err(err("Choose a package or a draft manifest"));
        }
        draft = json!({
            "manifest": shaders::editor_json(string(a, "manifestText")?)?,
            "source": string(a, "source")?,
        });
        Some(&draft)
    } else {
        a.get("package")
    };
    let required = || package.ok_or_else(|| err("Missing shader package"));
    let action = string(a, "action")?;
    let hash = || string(a, "hash");
    match action {
        "shader_list" => return shaders::list(),
        "shader_validate" => return Ok(json!({"hash":shaders::validate(required()?)?})),
        "shader_install" => return shaders::save(required()?, false),
        "shader_submit" => return shaders::save(required()?, true),
        "shader_reject" => return shaders::reject(hash()?),
        "shader_import" => {
            let package = match (a.get("path"), a.get("text"), package) {
                (Some(_), None, None) => shaders::import(Path::new(string(a, "path")?))?,
                (None, Some(_), None) => shaders::editor_json(string(a, "text")?)?,
                (None, None, Some(draft)) => draft.clone(),
                _ => return Err(err("Choose one shader file, pasted package or draft")),
            };
            return Ok(json!({"hash":shaders::validate(&package)?,"package":package}));
        }
        "shader_export" => {
            shaders::export(required()?, Path::new(string(a, "path")?))?;
            return Ok(json!({"exported":true}));
        }
        "shader_apply" | "shader_remove" | "shader_preview" => {}
        _ => return Err(err("Unknown shader action")),
    }
    let seq = &project.sequences[sid];
    let clip_id = a.get("clipId").map(|_| string(a, "clipId")).transpose()?;
    let clip = clip_id
        .map(|k| {
            seq.clips
                .get(k)
                .ok_or_else(|| err("Select a clip in this sequence"))
        })
        .transpose()?;
    if clip.is_some_and(|c| seq.tracks[&c.track_id].kind != TrackKind::Video) {
        return Err(err("Select a video clip"));
    }
    let eid = a
        .get("effectId")
        .map(|_| string(a, "effectId"))
        .transpose()?;
    let existing = eid
        .map(|id| {
            clip.and_then(|c| c.effects.get(id))
                .filter(|fx| fx.effect_type == KIND)
                .ok_or_else(|| err("Select an existing shader effect"))
        })
        .transpose()?;
    if action == "shader_remove" {
        let cid = string(a, "clipId")?;
        let id = string(a, "effectId")?;
        ops.push(Operation::EffectRemove {
            sequence_id: sid.into(),
            clip_id: cid.into(),
            effect_id: id.into(),
        });
        return Ok(json!({"clipId":cid,"effectId":id}));
    }
    if action == "shader_preview" {
        let p = match (package, a.get("hash")) {
            (Some(raw), None) => std::sync::Arc::new(shaders::checked(raw)?),
            (None, Some(_)) => shaders::installed(hash()?)?,
            _ => {
                return Err(err(
                    "Preview needs either a package or an installed shader hash",
                ))
            }
        };
        let before = a["before"].as_bool().unwrap_or(false);
        let frame = a["frame"].as_i64().unwrap_or(0);
        let mut values = controls(&p, a, existing)?;
        if let Some(id) = values.get("ovpAux").and_then(Value::as_str) {
            if Some(id) == clip_id
                || seq
                    .clips
                    .get(id)
                    .and_then(|c| seq.tracks.get(&c.track_id))
                    .is_none_or(|t| t.kind != TrackKind::Video)
            {
                return Err(err("Choose a different video clip for the second input"));
            }
        }
        let pixels = if let Some(clip) = clip {
            SceneRenderer::new(true)?
                .shader_preview(project, dir, sid, clip, eid, &p, &values, frame, before)?
        } else {
            let mix = values.remove("ovpMix").unwrap().as_f64().unwrap() as f32;
            values.remove("ovpAux");
            shaders::demo_preview(&p, &json!(values), frame, mix, before)?
        };
        return Ok(json!({"hash":p.hash,"png":STANDARD.encode(pixels)}));
    }

    let p = shaders::installed(hash()?)?;
    if existing.is_some_and(|fx| fx.package_hash.as_ref() != Some(&p.hash)) {
        return Err(err("Select the same installed shader to update an effect"));
    }
    let params = controls(&p, a, existing)?;
    if p.kind() == "transition" && (clip.is_none() || !params.contains_key("ovpAux")) {
        return Err(err("Select two video clips to apply a transition"));
    }
    if clip.is_none() && p.kind() == "effect" {
        return Err(err("Select a video clip for this effect"));
    }
    let fx = Effect {
        effect_type: KIND.into(),
        package_hash: Some(p.hash.clone()),
        version: p.manifest["version"].as_str().unwrap().into(),
        params,
        enabled: a["enabled"]
            .as_bool()
            .unwrap_or_else(|| existing.is_none_or(|fx| fx.enabled)),
    };
    if let (Some(cid), Some(c)) = (clip_id, clip) {
        let id = eid
            .map(str::to_owned)
            .unwrap_or_else(|| fresh(&c.effects, "shader"));
        ops.push(put(sid, cid, c, &id, fx));
        return Ok(json!({"clipId":cid,"effectId":id}));
    }
    let name = p.manifest["name"].as_str().unwrap();
    let tid = fresh(&seq.tracks, "shader");
    let cid = fresh(&seq.clips, "shader");
    let mut c = layer(
        ClipSource::Generator,
        name,
        &tid,
        a["start"].as_i64().unwrap_or(0),
        a["length"].as_i64().unwrap_or(96),
    );
    add(&mut c, "shader_1", fx);
    ops.push(Operation::TrackAdd {
        sequence_id: sid.into(),
        track_id: tid.clone(),
        track: track(name, TrackKind::Video),
        index: seq.track_order.len() as i64,
    });
    ops.push(Operation::ClipInsert {
        sequence_id: sid.into(),
        clip_id: cid.clone(),
        clip: c,
        mode: EditMode::Place,
    });
    Ok(json!({"clipId":cid,"effectId":"shader_1","trackId":tid}))
}
