//! V5 mixer routing: per-track stereo buses over `Sequence.extensions["ovp.routing"]`.
//!
//! Expected shape (every field optional):
//! ```json
//! { "buses": { "dialogue": { "output": "master", "gainDb": -3.0, "layout": "mono" } },
//!   "tracks": { "a1": { "output": "dialogue", "matrix": [[1, 0], [0, 1]] } },
//!   "master": { "layout": "stereo", "gainDb": 0.0 } }
//! ```
//! Defaults are identity stereo, 0 dB and `master`. Each node folds its
//! effective matrix as `gain * layout * explicit`, where a `mono` layout
//! averages both channels into each (`[[0.5, 0.5], [0.5, 0.5]]`). A track's
//! reduced matrix chains its own node, each bus on its output path, then the
//! master node, so `total = M_master * ... * M_bus * M_track`.

use ovp_format::{ErrorCode, OvpError, OvpResult, Sequence, TrackKind};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};

/// Maximum number of buses in one routing graph.
pub const MAX_BUSES: usize = 64;
/// Allowed `gainDb` range on every routing node.
pub const MIN_GAIN_DB: f64 = -96.0;
/// Allowed `gainDb` range on every routing node.
pub const MAX_GAIN_DB: f64 = 24.0;
/// Allowed range for each explicit matrix coefficient.
pub const MIN_COEF: f64 = -4.0;
/// Allowed range for each explicit matrix coefficient.
pub const MAX_COEF: f64 = 4.0;

/// Row-major linear stereo matrix: `out = M * input`.
pub type StereoMatrix = [[f32; 2]; 2];

/// Identity matrix: stereo passthrough.
pub const IDENTITY_MATRIX: StereoMatrix = [[1.0, 0.0], [0.0, 1.0]];

const EXT_KEY: &str = "ovp.routing";
const MASTER: &str = "master";

#[derive(Debug, Clone)]
struct Node {
    output: String,
    gain: f32,
    mono: bool,
    matrix: StereoMatrix,
}

impl Node {
    fn identity_to_master() -> Self {
        Self {
            output: MASTER.into(),
            gain: 1.0,
            mono: false,
            matrix: IDENTITY_MATRIX,
        }
    }

    /// Node-local matrix: `gain * layout * explicit`.
    fn local(&self) -> StereoMatrix {
        let (a, b, c, d) = (
            self.matrix[0][0],
            self.matrix[0][1],
            self.matrix[1][0],
            self.matrix[1][1],
        );
        // layout * explicit: mono fold averages both explicit-matrix rows.
        let (a, b, c, d) = if self.mono {
            ((a + c) * 0.5, (b + d) * 0.5, (a + c) * 0.5, (b + d) * 0.5)
        } else {
            (a, b, c, d)
        };
        [
            [a * self.gain, b * self.gain],
            [c * self.gain, d * self.gain],
        ]
    }
}

#[derive(Debug, Clone)]
struct Graph {
    buses: BTreeMap<String, Node>,
    tracks: BTreeMap<String, Node>,
    master: Node,
}

impl Graph {
    fn empty() -> Self {
        Self {
            buses: BTreeMap::new(),
            tracks: BTreeMap::new(),
            master: Node {
                output: String::new(),
                gain: 1.0,
                mono: false,
                matrix: IDENTITY_MATRIX,
            },
        }
    }
}

fn path(base: &str) -> String {
    format!("/extensions/{EXT_KEY}{base}")
}

fn mat_mul(late: &StereoMatrix, early: &StereoMatrix) -> StereoMatrix {
    [
        [
            late[0][0] * early[0][0] + late[0][1] * early[1][0],
            late[0][0] * early[0][1] + late[0][1] * early[1][1],
        ],
        [
            late[1][0] * early[0][0] + late[1][1] * early[1][0],
            late[1][0] * early[0][1] + late[1][1] * early[1][1],
        ],
    ]
}

fn parse_gain(value: &Value, where_: &str) -> OvpResult<f32> {
    let Some(n) = value.as_f64() else {
        return Err(OvpError::new(
            ErrorCode::SchemaInvalid,
            format!("{where_} gainDb must be a number"),
        )
        .with_path(path(where_)));
    };
    if !n.is_finite() || n < MIN_GAIN_DB || n > MAX_GAIN_DB {
        return Err(OvpError::new(
            ErrorCode::NumberRange,
            format!("{where_} gainDb {n} out of range [{MIN_GAIN_DB}, {MAX_GAIN_DB}]"),
        )
        .with_path(path(where_)));
    }
    Ok(10.0_f64.powf(n / 20.0) as f32)
}

fn parse_layout(value: &Value, where_: &str) -> OvpResult<bool> {
    match value.as_str() {
        Some("stereo") => Ok(false),
        Some("mono") => Ok(true),
        _ => Err(OvpError::new(
            ErrorCode::SchemaInvalid,
            format!("{where_} layout must be \"stereo\" or \"mono\""),
        )
        .with_path(path(where_))),
    }
}

fn parse_matrix(value: &Value, where_: &str) -> OvpResult<StereoMatrix> {
    let err_shape = |why: &str| {
        OvpError::new(ErrorCode::SchemaInvalid, format!("{where_} matrix {why}"))
            .with_path(path(where_))
    };
    let Value::Array(rows) = value else {
        return Err(err_shape("must be a 2x2 array"));
    };
    if rows.len() != 2 {
        return Err(err_shape("must be a 2x2 array"));
    }
    let mut m = IDENTITY_MATRIX;
    for (i, row) in rows.iter().enumerate() {
        let Value::Array(cols) = row else {
            return Err(err_shape("must be a 2x2 array"));
        };
        if cols.len() != 2 {
            return Err(err_shape("must be a 2x2 array"));
        }
        for (j, cell) in cols.iter().enumerate() {
            let Some(n) = cell.as_f64() else {
                return Err(err_shape("coefficients must be numbers"));
            };
            if !n.is_finite() || n < MIN_COEF || n > MAX_COEF {
                return Err(OvpError::new(
                    ErrorCode::NumberRange,
                    format!(
                        "{where_} matrix coefficient {n} out of range [{MIN_COEF}, {MAX_COEF}]"
                    ),
                )
                .with_path(path(where_)));
            }
            m[i][j] = n as f32;
        }
    }
    Ok(m)
}

/// Parse one routing node. `is_master` forbids `output`; otherwise it defaults to `master`.
fn parse_node(value: &Value, where_: &str, is_master: bool) -> OvpResult<Node> {
    let Value::Object(map) = value else {
        return Err(OvpError::new(
            ErrorCode::SchemaInvalid,
            format!("{where_} must be an object"),
        )
        .with_path(path(where_)));
    };
    let mut node = if is_master {
        Node {
            output: String::new(),
            gain: 1.0,
            mono: false,
            matrix: IDENTITY_MATRIX,
        }
    } else {
        Node::identity_to_master()
    };
    for (key, field) in map {
        let at = format!("{where_}.{key}");
        match key.as_str() {
            "output" => {
                if is_master {
                    return Err(OvpError::new(
                        ErrorCode::SchemaInvalid,
                        "master must not declare an output",
                    )
                    .with_path(path(&at)));
                }
                match field.as_str() {
                    Some(s) if !s.is_empty() => node.output = s.to_string(),
                    _ => {
                        return Err(OvpError::new(
                            ErrorCode::SchemaInvalid,
                            format!("{at} must be a non-empty string"),
                        )
                        .with_path(path(&at)));
                    }
                }
            }
            "gainDb" => node.gain = parse_gain(field, &at)?,
            "layout" => node.mono = parse_layout(field, &at)?,
            "matrix" => node.matrix = parse_matrix(field, &at)?,
            _ => {
                return Err(OvpError::new(
                    ErrorCode::SchemaInvalid,
                    format!("unknown routing key {at}"),
                )
                .with_path(path(&at)));
            }
        }
    }
    Ok(node)
}

fn parse_graph(seq: &Sequence) -> OvpResult<Option<Graph>> {
    let ext = seq.extensions.as_ref().and_then(|e| e.get(EXT_KEY));
    let Some(object) = ext else { return Ok(None) };
    let mut graph = Graph::empty();
    for key in object.keys() {
        if !matches!(key.as_str(), "buses" | "tracks" | "master") {
            return Err(OvpError::new(
                ErrorCode::SchemaInvalid,
                format!("unknown routing section {key}"),
            )
            .with_path(path(&format!("/{key}"))));
        }
    }
    if let Some(buses) = object.get("buses") {
        let Value::Object(map) = buses else {
            return Err(
                OvpError::new(ErrorCode::SchemaInvalid, "routing buses must be an object")
                    .with_path(path("/buses")),
            );
        };
        if map.len() > MAX_BUSES {
            return Err(OvpError::new(
                ErrorCode::NumberRange,
                format!("routing allows at most {MAX_BUSES} buses"),
            )
            .with_path(path("/buses")));
        }
        for (name, node) in map {
            if !ovp_format::is_valid_id(name) || name == MASTER {
                return Err(OvpError::new(
                    ErrorCode::SchemaInvalid,
                    format!("invalid bus name {name}"),
                )
                .with_path(path("/buses")));
            }
            graph.buses.insert(
                name.clone(),
                parse_node(node, &format!("/buses/{name}"), false)?,
            );
        }
    }
    if let Some(tracks) = object.get("tracks") {
        let Value::Object(map) = tracks else {
            return Err(OvpError::new(
                ErrorCode::SchemaInvalid,
                "routing tracks must be an object",
            )
            .with_path(path("/tracks")));
        };
        for (tid, node) in map {
            let track = seq.tracks.get(tid).ok_or_else(|| {
                OvpError::new(
                    ErrorCode::NotFound,
                    format!("routing track {tid} not found"),
                )
                .with_path(path(&format!("/tracks/{tid}")))
            })?;
            if track.kind != TrackKind::Audio {
                return Err(OvpError::new(
                    ErrorCode::TrackKind,
                    format!("routing track {tid} is not an audio track"),
                )
                .with_path(path(&format!("/tracks/{tid}"))));
            }
            graph.tracks.insert(
                tid.clone(),
                parse_node(node, &format!("/tracks/{tid}"), false)?,
            );
        }
    }
    if let Some(master) = object.get("master") {
        graph.master = parse_node(master, "/master", true)?;
    }
    // Every output must name a known bus or master.
    for (name, node) in graph.buses.iter().chain(graph.tracks.iter()) {
        if node.output != MASTER && !graph.buses.contains_key(&node.output) {
            return Err(OvpError::new(
                ErrorCode::NotFound,
                format!("routing output {} of {name} not found", node.output),
            )
            .with_path(path("/output")));
        }
    }
    // Reject cycles anywhere, including buses unreachable from any track.
    let mut color: HashMap<&str, u8> = HashMap::new();
    for name in graph.buses.keys() {
        let mut current = name.as_str();
        let mut chain: Vec<&str> = Vec::new();
        loop {
            match color.get(current) {
                Some(1) => {
                    return Err(OvpError::new(
                        ErrorCode::CycleOrDepth,
                        format!("routing cycle at bus {current}"),
                    )
                    .with_path(path(&format!("/buses/{current}"))));
                }
                Some(2) => break,
                _ => {}
            }
            color.insert(current, 1);
            chain.push(current);
            let next = graph
                .buses
                .get(current)
                .map(|n| n.output.as_str())
                .unwrap_or(MASTER);
            if next == MASTER || !graph.buses.contains_key(next) {
                break;
            }
            current = next;
        }
        for done in chain {
            color.insert(done, 2);
        }
    }
    Ok(Some(graph))
}

/// Validate `Sequence.extensions["ovp.routing"]`; a missing section keeps default behavior.
pub fn validate(seq: &Sequence) -> OvpResult<()> {
    track_matrices(seq).map(|_| ())
}

/// Reduce the acyclic bus graph to one linear stereo 2x2 matrix per audio
/// track, master included. Missing entries default to identity-to-master.
pub fn track_matrices(seq: &Sequence) -> OvpResult<BTreeMap<String, StereoMatrix>> {
    let graph = parse_graph(seq)?.unwrap_or_else(Graph::empty);
    let mut out = BTreeMap::new();
    for (tid, track) in &seq.tracks {
        if track.kind != TrackKind::Audio {
            continue;
        }
        let mut total = IDENTITY_MATRIX;
        let mut node = graph
            .tracks
            .get(tid)
            .cloned()
            .unwrap_or_else(Node::identity_to_master);
        loop {
            total = mat_mul(&node.local(), &total);
            if node.output == MASTER || !graph.buses.contains_key(&node.output) {
                break;
            }
            node = graph.buses[&node.output].clone();
        }
        total = mat_mul(&graph.master.local(), &total);
        if !total.iter().flatten().all(|n| n.is_finite()) {
            return Err(OvpError::new(
                ErrorCode::NumberRange,
                "audio routing gain overflow",
            ));
        }
        out.insert(tid.clone(), total);
    }
    Ok(out)
}
