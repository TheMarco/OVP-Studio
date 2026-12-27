//! Closed OVP v4 error codes (46 stable wire spellings) and error response envelope.

use ovp_time::TimeError;
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ErrorCode {
    ApprovalRequired,
    Cancelled,
    ClaimConflict,
    CycleOrDepth,
    DetachTransition,
    DuplicateKey,
    DuplicateStream,
    EffectTarget,
    EffectUnavailable,
    EmptyClip,
    HashMismatch,
    IdReuse,
    InUse,
    InvalidCurve,
    InvalidFade,
    InvalidInput,
    InvalidMix,
    InvalidOrder,
    InvalidTransition,
    IoFailure,
    LinkAmbiguous,
    MediaMissing,
    MissingDuration,
    MissingIndex,
    NestedRate,
    NoHandles,
    NoUndo,
    NoncanonicalRational,
    NotFound,
    NumberRange,
    Overlap,
    PermissionDenied,
    PlaceholderUnresolved,
    RevertConflict,
    RevisionConflict,
    SchemaInvalid,
    Scope,
    SourceOutOfRange,
    StaleReview,
    StaticTime,
    StreamType,
    TimeCrossing,
    TrackKind,
    TrackLocked,
    TransitionOverlap,
    UnsupportedFeature,
    WorkerCrash,
}

impl ErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ApprovalRequired => "APPROVAL_REQUIRED",
            Self::Cancelled => "CANCELLED",
            Self::ClaimConflict => "CLAIM_CONFLICT",
            Self::CycleOrDepth => "CYCLE_OR_DEPTH",
            Self::DetachTransition => "DETACH_TRANSITION",
            Self::DuplicateKey => "DUPLICATE_KEY",
            Self::DuplicateStream => "DUPLICATE_STREAM",
            Self::EffectTarget => "EFFECT_TARGET",
            Self::EffectUnavailable => "EFFECT_UNAVAILABLE",
            Self::EmptyClip => "EMPTY_CLIP",
            Self::HashMismatch => "HASH_MISMATCH",
            Self::IdReuse => "ID_REUSE",
            Self::InUse => "IN_USE",
            Self::InvalidCurve => "INVALID_CURVE",
            Self::InvalidFade => "INVALID_FADE",
            Self::InvalidInput => "INVALID_INPUT",
            Self::InvalidMix => "INVALID_MIX",
            Self::InvalidOrder => "INVALID_ORDER",
            Self::InvalidTransition => "INVALID_TRANSITION",
            Self::IoFailure => "IO_FAILURE",
            Self::LinkAmbiguous => "LINK_AMBIGUOUS",
            Self::MediaMissing => "MEDIA_MISSING",
            Self::MissingDuration => "MISSING_DURATION",
            Self::MissingIndex => "MISSING_INDEX",
            Self::NestedRate => "NESTED_RATE",
            Self::NoHandles => "NO_HANDLES",
            Self::NoUndo => "NO_UNDO",
            Self::NoncanonicalRational => "NONCANONICAL_RATIONAL",
            Self::NotFound => "NOT_FOUND",
            Self::NumberRange => "NUMBER_RANGE",
            Self::Overlap => "OVERLAP",
            Self::PermissionDenied => "PERMISSION_DENIED",
            Self::PlaceholderUnresolved => "PLACEHOLDER_UNRESOLVED",
            Self::RevertConflict => "REVERT_CONFLICT",
            Self::RevisionConflict => "REVISION_CONFLICT",
            Self::SchemaInvalid => "SCHEMA_INVALID",
            Self::Scope => "SCOPE",
            Self::SourceOutOfRange => "SOURCE_OUT_OF_RANGE",
            Self::StaleReview => "STALE_REVIEW",
            Self::StaticTime => "STATIC_TIME",
            Self::StreamType => "STREAM_TYPE",
            Self::TimeCrossing => "TIME_CROSSING",
            Self::TrackKind => "TRACK_KIND",
            Self::TrackLocked => "TRACK_LOCKED",
            Self::TransitionOverlap => "TRANSITION_OVERLAP",
            Self::UnsupportedFeature => "UNSUPPORTED_FEATURE",
            Self::WorkerCrash => "WORKER_CRASH",
        }
    }

    pub fn is_retryable(self) -> bool {
        matches!(
            self,
            Self::RevisionConflict
                | Self::StaleReview
                | Self::ClaimConflict
                | Self::IoFailure
                | Self::WorkerCrash
        )
    }

    pub fn cli_exit_code(self) -> i32 {
        match self {
            Self::RevisionConflict | Self::StaleReview | Self::RevertConflict => 3,
            Self::PermissionDenied | Self::Scope | Self::ApprovalRequired | Self::ClaimConflict => {
                4
            }
            Self::MediaMissing
            | Self::HashMismatch
            | Self::MissingIndex
            | Self::MissingDuration
            | Self::EffectUnavailable
            | Self::UnsupportedFeature
            | Self::PlaceholderUnresolved => 5,
            Self::IoFailure | Self::Cancelled | Self::WorkerCrash => 6,
            _ => 2,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AffectedRange {
    pub sequence_id: String,
    pub unit: RangeUnit,
    pub start: i64,
    pub end: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub track_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RangeUnit {
    Frame,
    Sample,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Error)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[error("{code:?}: {message}")]
pub struct OvpError {
    pub code: ErrorCode,
    pub message: String,
    pub retryable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_revision: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub operation_index: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paths: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ranges: Option<Vec<AffectedRange>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub more_changes: Option<bool>,
}

impl OvpError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        let mut msg = message.into();
        if msg.is_empty() {
            msg = code.as_str().to_string();
        }
        if msg.len() > 1000 {
            msg.truncate(msg.floor_char_boundary(1000));
        }
        Self {
            code,
            message: msg,
            retryable: code.is_retryable(),
            current_revision: None,
            path: None,
            operation_index: None,
            paths: None,
            ranges: None,
            more_changes: None,
        }
    }

    pub fn with_path(mut self, path: impl Into<String>) -> Self {
        let mut p = path.into();
        if p.len() > 500 {
            p.truncate(p.floor_char_boundary(500));
        }
        self.path = Some(p);
        self
    }

    pub fn with_current_revision(mut self, rev: i64) -> Self {
        self.current_revision = Some(rev);
        self
    }

    pub fn with_op_index(mut self, idx: usize) -> Self {
        self.operation_index = Some(idx);
        self
    }
}

impl From<TimeError> for OvpError {
    fn from(e: TimeError) -> Self {
        let code = match e {
            TimeError::NonCanonicalRational(_) => ErrorCode::NoncanonicalRational,
            TimeError::NumberRange(_) => ErrorCode::NumberRange,
            TimeError::SourceOutOfRange(_) => ErrorCode::SourceOutOfRange,
            TimeError::MissingIndex(_) => ErrorCode::MissingIndex,
            TimeError::HashMismatch(_) => ErrorCode::HashMismatch,
        };
        OvpError::new(code, e.to_string())
    }
}

pub type OvpResult<T> = Result<T, OvpError>;
