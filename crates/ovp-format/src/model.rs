//! Complete OVP v4 (4.0.0-draft.1) wire contract data models.

use ovp_time::WireRational;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// Legacy V4 document and plugin ABI. Existing projects keep their own version.
pub const V5_SCHEMA_VERSION: &str = "5.0.0-draft.1";
pub const SCHEMA_VERSION: &str = "4.0.0-draft.1";
pub const V3_SCHEMA_VERSION: &str = "3.0.0-draft.1";

pub type Extensions = BTreeMap<String, BTreeMap<String, Value>>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Project {
    pub format: String,
    pub schema_version: String,
    pub project_id: String,
    pub revision: i64,
    pub name: String,
    pub blend_space: BlendSpace,
    pub audio_rate: i64,
    pub color: ColorConfig,
    pub main_sequence_id: String,
    pub assets: BTreeMap<String, Asset>,
    pub sequences: BTreeMap<String, Sequence>,
    pub styles: BTreeMap<String, TextStyle>,
    pub required_features: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extensions: Option<Extensions>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BlendSpace {
    #[serde(rename = "linear")]
    Linear,
    #[serde(rename = "encoded709")]
    Encoded709,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum ColorConfig {
    Sdr {
        working: String,
        view: SdrView,
    },
    Ocio {
        #[serde(rename = "configHash")]
        config_hash: String,
        working: String,
        display: String,
        view: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SdrView {
    #[serde(rename = "rec709-bt1886")]
    Rec709Bt1886,
    #[serde(rename = "srgb")]
    Srgb,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Asset {
    pub name: String,
    pub uri: String,
    pub sha256: String,
    pub streams: BTreeMap<String, Stream>,
    pub provenance: Provenance,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extensions: Option<Extensions>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reel: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_timecode: Option<SourceTimecode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub essence_hash: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SourceTimecode {
    pub start_frame: i64,
    pub rate: WireRational,
    pub drop_frame: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Provenance {
    pub origin: ProvenanceOrigin,
    pub parents: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recipe_hash: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub take: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProvenanceOrigin {
    Import,
    Generated,
    Derived,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum Stream {
    #[serde(rename_all = "camelCase")]
    Video {
        index: i64,
        time_base: WireRational,
        duration: WireRational,
        width: i64,
        height: i64,
        nominal_fps: WireRational,
        cadence: Cadence,
        color: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        start_offset: Option<WireRational>,
        #[serde(skip_serializing_if = "Option::is_none")]
        index_hash: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        conform: Option<ConformMode>,
    },
    #[serde(rename_all = "camelCase")]
    Audio {
        index: i64,
        time_base: WireRational,
        duration: WireRational,
        sample_rate: i64,
        channels: i64,
        layout: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        start_offset: Option<WireRational>,
        #[serde(skip_serializing_if = "Option::is_none")]
        sample_count: Option<i64>,
    },
    #[serde(rename_all = "camelCase")]
    Still {
        width: i64,
        height: i64,
        color: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Cadence {
    Cfr,
    Vfr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConformMode {
    Sample,
    Prepared,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Sequence {
    pub name: String,
    pub fps: WireRational,
    pub width: i64,
    pub height: i64,
    pub track_order: Vec<String>,
    pub tracks: BTreeMap<String, Track>,
    pub clips: BTreeMap<String, Clip>,
    pub markers: BTreeMap<String, Marker>,
    pub transitions: BTreeMap<String, Transition>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extensions: Option<Extensions>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Track {
    pub name: String,
    pub kind: TrackKind,
    pub locked: bool,
    pub enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mix: Option<TrackMix>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extensions: Option<Extensions>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TrackKind {
    Video,
    Audio,
    Caption,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrackMix {
    pub gain_db: f64,
    pub pan: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Clip {
    pub name: String,
    pub track_id: String,
    pub source: ClipSource,
    pub start: i64,
    pub length: i64,
    pub source_in: WireRational,
    pub speed: WireRational,
    pub enabled: bool,
    pub effects: BTreeMap<String, Effect>,
    pub effect_order: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link_group: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extensions: Option<Extensions>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fades: Option<ClipFades>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClipFades {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tail: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum ClipSource {
    Generator,
    #[serde(rename_all = "camelCase")]
    Placeholder {
        brief: String,
        media_kind: PlaceholderKind,
    },
    #[serde(rename_all = "camelCase")]
    Asset {
        asset_id: String,
        stream_id: String,
    },
    #[serde(rename_all = "camelCase")]
    Sequence {
        sequence_id: String,
    },
    #[serde(rename_all = "camelCase")]
    Text {
        text: String,
        style_id: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlaceholderKind {
    Video,
    Audio,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Effect {
    #[serde(rename = "type")]
    pub effect_type: String,
    pub version: String,
    pub enabled: bool,
    pub params: BTreeMap<String, Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub package_hash: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ParamValue {
    Scalar(f64),
    Curve(ParamCurve),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParamCurve {
    pub keys: Vec<Keyframe>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Keyframe {
    pub at: i64,
    pub value: f64,
    pub to_next: Interpolation,
    /// Interior easing sample. Explicitly authored keys remain anchors.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub generated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Interpolation {
    Hold,
    Linear,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Transition {
    pub kind: TransitionKind,
    pub left: String,
    pub right: String,
    pub before: i64,
    pub after: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TransitionKind {
    #[serde(rename = "dissolve")]
    Dissolve,
    #[serde(rename = "equalPower")]
    EqualPower,
    #[serde(rename = "envelope")]
    Envelope(MixEnvelope),
    #[serde(rename = "spatial")]
    Spatial(SpatialTransition),
    #[serde(rename = "mask")]
    Mask(TransitionMask),
}

/// Library media, never a host path. Stills are threshold maps and movies
/// provide a time-varying matte. Softness is an integer percentage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TransitionMask {
    pub asset_id: String,
    pub stream_id: String,
    pub softness: u8,
    pub direction: MaskDirection,
    pub invert: bool,
    pub reverse: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MaskDirection {
    Normal,
    MirrorX,
    MirrorY,
    Rotate180,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SpatialTransition {
    Dip,
    Wipe,
    Push,
    Zoom,
}

/// A portable, versioned mix curve. No plugin code or floating-point key times.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MixEnvelope {
    pub id: String,
    pub version: u32,
    pub weights: Vec<u16>,
}

impl TransitionKind {
    pub fn video_weight(&self, t: f32) -> Option<f32> {
        match self {
            Self::EqualPower => None,
            Self::Dissolve | Self::Spatial(_) | Self::Mask(_) => Some(t),
            Self::Envelope(e) if e.weights.len() >= 2 => {
                let x = t.clamp(0., 1.) * (e.weights.len() - 1) as f32;
                let i = (x as usize).min(e.weights.len() - 2);
                let a = f32::from(e.weights[i]);
                let b = f32::from(e.weights[i + 1]);
                Some((a + (b - a) * (x - i as f32)) / 10000.)
            }
            Self::Envelope(_) => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Marker {
    pub label: String,
    pub kind: MarkerKind,
    pub frame: i64,
    pub length: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MarkerKind {
    Note,
    Scene,
    Chapter,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TextStyle {
    pub family: String,
    pub font_hash: String,
    pub size_px: f64,
    pub rgba: String,
    pub align: TextAlign,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TextAlign {
    Left,
    Center,
    Right,
}

// ---- Transactions & 34 Operations ----

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Transaction {
    pub api_version: String,
    pub project_id: String,
    pub branch_id: String,
    pub base_revision: i64,
    pub transaction_id: String,
    pub description: String,
    pub operations: Vec<Operation>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EditMode {
    Place,
    Ripple,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RemoveMode {
    Lift,
    Ripple,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EditEdge {
    Head,
    Tail,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TimeMode {
    Insert,
    Remove,
    /// V5 passage removal also moves, shortens or drops timeline markers.
    Extract,
}

/// Frame blending for retimed picture. `Sample` (default) decodes the single
/// nearest source frame; `Blend` mixes the two bracketing frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FrameInterpolation {
    Sample,
    Blend,
    Flow,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CaptionCue {
    pub clip_id: String,
    pub start: i64,
    pub length: i64,
    pub text: String,
}

/// One edit in a split batch. Coordinates use the target clip's native clock.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SplitPoint {
    pub clip_id: String,
    pub at: i64,
    pub right_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right_link_group: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EffectPlacement {
    pub clip_id: String,
    pub effect_id: String,
    pub effect: Effect,
    pub index: i64,
}

/// The closed set of edits allowed inside one non-rippling timeline batch.
/// No nested operations, changes to track locks or edits to other sequences.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", deny_unknown_fields)]
pub enum TimelineEdit {
    #[serde(rename = "clip.place", rename_all = "camelCase")]
    Place { clip_id: String, clip: Box<Clip> },
    #[serde(rename = "clip.lift", rename_all = "camelCase")]
    Lift { clip_id: String },
    #[serde(rename = "transition.put", rename_all = "camelCase")]
    TransitionPut {
        transition_id: String,
        transition: Transition,
    },
    #[serde(rename = "transition.remove", rename_all = "camelCase")]
    TransitionRemove { transition_id: String },
    #[serde(rename = "marker.put", rename_all = "camelCase")]
    MarkerPut { marker_id: String, marker: Marker },
    #[serde(rename = "marker.remove", rename_all = "camelCase")]
    MarkerRemove { marker_id: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", deny_unknown_fields)]
pub enum Operation {
    #[serde(rename = "project.rename", rename_all = "camelCase")]
    ProjectRename { name: String },

    #[serde(rename = "asset.add", rename_all = "camelCase")]
    AssetAdd { asset_id: String, asset: Asset },

    #[serde(rename = "asset.relink", rename_all = "camelCase")]
    AssetRelink {
        asset_id: String,
        expected_hash: String,
        uri: String,
    },

    #[serde(rename = "asset.organize", rename_all = "camelCase")]
    AssetOrganize {
        asset_id: String,
        library: BTreeMap<String, Value>,
    },

    #[serde(rename = "asset.remove", rename_all = "camelCase")]
    AssetRemove { asset_id: String },

    #[serde(rename = "sequence.add", rename_all = "camelCase")]
    SequenceAdd {
        sequence_id: String,
        sequence: Sequence,
    },

    #[serde(rename = "sequence.remove", rename_all = "camelCase")]
    SequenceRemove { sequence_id: String },

    #[serde(rename = "sequence.settings", rename_all = "camelCase")]
    SequenceSettings {
        sequence_id: String,
        fps: WireRational,
        #[serde(skip_serializing_if = "Option::is_none")]
        width: Option<i64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        height: Option<i64>,
    },

    #[serde(rename = "sequence.conform", rename_all = "camelCase")]
    SequenceConform {
        sequence_id: String,
        fps: WireRational,
        width: i64,
        height: i64,
    },

    #[serde(rename = "sequence.routing", rename_all = "camelCase")]
    SequenceRouting {
        sequence_id: String,
        routing: BTreeMap<String, Value>,
    },

    #[serde(rename = "clip.playback", rename_all = "camelCase")]
    ClipPlayback {
        sequence_id: String,
        clip_id: String,
        source_in: WireRational,
        speed: WireRational,
    },

    #[serde(rename = "sequence.editMany", rename_all = "camelCase")]
    SequenceEditMany {
        sequence_id: String,
        entries: Vec<TimelineEdit>,
    },

    #[serde(rename = "sequence.time", rename_all = "camelCase")]
    SequenceTime {
        sequence_id: String,
        mode: TimeMode,
        at_frame: i64,
        frame_count: i64,
    },

    #[serde(rename = "track.add", rename_all = "camelCase")]
    TrackAdd {
        sequence_id: String,
        track_id: String,
        track: Track,
        index: i64,
    },

    #[serde(rename = "track.remove", rename_all = "camelCase")]
    TrackRemove {
        sequence_id: String,
        track_id: String,
    },

    #[serde(rename = "track.lock", rename_all = "camelCase")]
    TrackLock {
        sequence_id: String,
        track_id: String,
        locked: bool,
    },

    #[serde(rename = "track.order", rename_all = "camelCase")]
    TrackOrder {
        sequence_id: String,
        order: Vec<String>,
    },

    #[serde(rename = "track.mix", rename_all = "camelCase")]
    TrackMix {
        sequence_id: String,
        track_id: String,
        gain_db: f64,
        pan: f64,
    },

    #[serde(rename = "track.enable", rename_all = "camelCase")]
    TrackEnable {
        sequence_id: String,
        track_id: String,
        enabled: bool,
    },

    #[serde(rename = "caption.style", rename_all = "camelCase")]
    CaptionStyle {
        sequence_id: String,
        track_id: String,
        mode: String,
        accent: String,
    },

    #[serde(rename = "caption.insert", rename_all = "camelCase")]
    CaptionInsert {
        sequence_id: String,
        track_id: String,
        style_id: String,
        cues: Vec<CaptionCue>,
    },

    #[serde(rename = "clip.insert", rename_all = "camelCase")]
    ClipInsert {
        sequence_id: String,
        clip_id: String,
        clip: Clip,
        mode: EditMode,
    },

    /// A read dependency for an edit measured against another clip.
    #[serde(rename = "clip.require", rename_all = "camelCase")]
    ClipRequire {
        sequence_id: String,
        clip_id: String,
    },

    #[serde(rename = "clip.move", rename_all = "camelCase")]
    ClipMove {
        sequence_id: String,
        clip_id: String,
        track_id: String,
        start: i64,
    },

    #[serde(rename = "clip.shift", rename_all = "camelCase")]
    ClipShift {
        sequence_id: String,
        track_id: String,
        clip_ids: Vec<String>,
        delta: i64,
    },

    #[serde(rename = "clip.trim", rename_all = "camelCase")]
    ClipTrim {
        sequence_id: String,
        clip_id: String,
        edge: EditEdge,
        #[serde(skip_serializing_if = "Option::is_none")]
        to: Option<i64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        delta: Option<i64>,
        mode: EditMode,
    },

    #[serde(rename = "clip.split", rename_all = "camelCase")]
    ClipSplit {
        sequence_id: String,
        clip_id: String,
        at: i64,
        right_id: String,
    },

    #[serde(rename = "clip.splitMany", rename_all = "camelCase")]
    ClipSplitMany {
        sequence_id: String,
        splits: Vec<SplitPoint>,
    },

    #[serde(rename = "clip.slip", rename_all = "camelCase")]
    ClipSlip {
        sequence_id: String,
        clip_id: String,
        source_in: WireRational,
    },

    #[serde(rename = "clip.replace", rename_all = "camelCase")]
    ClipReplace {
        sequence_id: String,
        clip_id: String,
        source: ClipSource,
        source_in: WireRational,
    },

    #[serde(rename = "clip.remove", rename_all = "camelCase")]
    ClipRemove {
        sequence_id: String,
        clip_id: String,
        mode: RemoveMode,
    },

    #[serde(rename = "clip.enable", rename_all = "camelCase")]
    ClipEnable {
        sequence_id: String,
        clip_id: String,
        enabled: bool,
    },

    #[serde(rename = "clip.rename", rename_all = "camelCase")]
    ClipRename {
        sequence_id: String,
        clip_id: String,
        name: String,
    },

    #[serde(rename = "clip.speed", rename_all = "camelCase")]
    ClipSpeed {
        sequence_id: String,
        clip_id: String,
        speed: WireRational,
    },

    #[serde(rename = "clip.link", rename_all = "camelCase")]
    ClipLink {
        sequence_id: String,
        clip_id: String,
        // Explicit null unlinks. An absent field is not an unlink request.
        #[serde(deserialize_with = "deserialize_link_group")]
        link_group: Option<String>,
    },

    #[serde(rename = "clip.fade", rename_all = "camelCase")]
    ClipFade {
        sequence_id: String,
        clip_id: String,
        edge: EditEdge,
        length: i64,
    },

    #[serde(rename = "clip.interpolation", rename_all = "camelCase")]
    ClipInterpolation {
        sequence_id: String,
        clip_id: String,
        mode: FrameInterpolation,
    },

    #[serde(rename = "effect.put", rename_all = "camelCase")]
    EffectPut {
        sequence_id: String,
        clip_id: String,
        effect_id: String,
        effect: Effect,
        index: i64,
    },

    #[serde(rename = "effect.putMany", rename_all = "camelCase")]
    EffectPutMany {
        sequence_id: String,
        entries: Vec<EffectPlacement>,
    },

    #[serde(rename = "effect.remove", rename_all = "camelCase")]
    EffectRemove {
        sequence_id: String,
        clip_id: String,
        effect_id: String,
    },

    #[serde(rename = "effect.param", rename_all = "camelCase")]
    EffectParam {
        sequence_id: String,
        clip_id: String,
        effect_id: String,
        param: String,
        value: ParamValue,
    },

    #[serde(rename = "marker.put", rename_all = "camelCase")]
    MarkerPut {
        sequence_id: String,
        marker_id: String,
        marker: Marker,
    },

    #[serde(rename = "marker.remove", rename_all = "camelCase")]
    MarkerRemove {
        sequence_id: String,
        marker_id: String,
    },

    #[serde(rename = "transition.put", rename_all = "camelCase")]
    TransitionPut {
        sequence_id: String,
        transition_id: String,
        transition: Transition,
    },

    #[serde(rename = "transition.remove", rename_all = "camelCase")]
    TransitionRemove {
        sequence_id: String,
        transition_id: String,
    },

    #[serde(rename = "style.put", rename_all = "camelCase")]
    StylePut { style_id: String, style: TextStyle },

    #[serde(rename = "style.remove", rename_all = "camelCase")]
    StyleRemove { style_id: String },
}

// ---- Receipts, Proposals, Reviews, Intents, Branches ----

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReceiptStatus {
    Committed,
    Valid,
    Unchanged,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Receipt {
    pub actor: String,
    pub timestamp: String,
    pub result_digest: String,
    pub status: ReceiptStatus,
    pub transaction_id: String,
    pub previous_revision: i64,
    pub revision: i64,
    pub paths: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rebased_from: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approved_by: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path_count: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProposalStatus {
    Pending,
    Accepted,
    Rejected,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Proposal {
    pub project_id: String,
    pub branch_id: String,
    pub proposal_id: String,
    pub run_id: String,
    pub author: String,
    pub base_revision: i64,
    pub status: ProposalStatus,
    pub transaction_digest: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reviewer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub receipt: Option<Receipt>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewResult {
    pub proposal_id: String,
    pub expected_revision: i64,
    pub request_digest: String,
    pub author: String,
    pub run_id: String,
    pub review_digest: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result_digest: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paths: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path_count: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conflict: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warnings: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", deny_unknown_fields)]
pub enum EditorialIntent {
    #[serde(rename = "trim.linked", rename_all = "camelCase")]
    TrimLinked {
        sequence_id: String,
        clip_id: String,
        edge: EditEdge,
        #[serde(skip_serializing_if = "Option::is_none")]
        to_frame: Option<i64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        delta_frames: Option<i64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        mode: Option<EditMode>,
    },
    #[serde(rename = "move.linked", rename_all = "camelCase")]
    MoveLinked {
        sequence_id: String,
        clip_id: String,
        to_start_frame: i64,
        #[serde(skip_serializing_if = "Option::is_none")]
        target_track_id: Option<String>,
    },
    #[serde(rename = "split.linked", rename_all = "camelCase")]
    SplitLinked {
        sequence_id: String,
        clip_id: String,
        at_frame: i64,
        right_ids: BTreeMap<String, String>,
    },
    #[serde(rename = "remove.linked", rename_all = "camelCase")]
    RemoveLinked {
        sequence_id: String,
        clip_id: String,
        mode: RemoveMode,
    },
    #[serde(rename = "roll.cut", rename_all = "camelCase")]
    RollCut {
        sequence_id: String,
        left_clip_id: String,
        right_clip_id: String,
        to_frame: i64,
        #[serde(skip_serializing_if = "Option::is_none")]
        include_linked: Option<bool>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BranchInfo {
    pub project_id: String,
    pub branch_id: String,
    pub base_revision: i64,
    pub head_revision: i64,
    pub author: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
}

// ---- Validation lexical helpers ----

pub fn is_valid_id(s: &str) -> bool {
    if s.is_empty() || s.len() > 80 {
        return false;
    }
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

pub fn is_valid_hash(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

pub fn is_valid_ext_key(s: &str) -> bool {
    if s.is_empty() || s.len() > 120 {
        return false;
    }
    let parts: Vec<&str> = s.split('.').collect();
    if parts.len() < 2 {
        return false;
    }
    let first = parts[0];
    if first.is_empty()
        || !first.starts_with(|c: char| c.is_ascii_lowercase())
        || !first
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    {
        return false;
    }
    parts[1..].iter().all(|seg| {
        !seg.is_empty()
            && seg.starts_with(|c: char| c.is_ascii_lowercase())
            && seg
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
    })
}

pub fn is_valid_rgba_hex(s: &str) -> bool {
    s.len() == 9 && s.starts_with('#') && s.as_bytes()[1..].iter().all(|b| b.is_ascii_hexdigit())
}

fn deserialize_link_group<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<String>, D::Error> {
    Option::<String>::deserialize(d)
}
