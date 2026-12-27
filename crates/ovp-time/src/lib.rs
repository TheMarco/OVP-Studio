//! Exact checked rational timing, audio/video boundary mapping B(f),
//! and portable VFR presentation index lookup for OVP v4 (4.0.0-draft.1).

use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::fmt;
use thiserror::Error;

/// Maximum safe IEEE-754 integer permitted on the OVP wire contract (±2^53 - 1).
pub const MAX_SAFE_INT: i64 = 9_007_199_254_740_991;
/// Authoritative OVP audio sample rate (48 kHz).
pub const AUDIO_RATE: i64 = 48_000;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TimeError {
    #[error("NONCANONICAL_RATIONAL: {0}")]
    NonCanonicalRational(String),
    #[error("NUMBER_RANGE: {0}")]
    NumberRange(String),
    #[error("SOURCE_OUT_OF_RANGE: {0}")]
    SourceOutOfRange(String),
    #[error("MISSING_INDEX: {0}")]
    MissingIndex(String),
    #[error("HASH_MISMATCH: {0}")]
    HashMismatch(String),
}

impl TimeError {
    pub fn code(&self) -> &'static str {
        match self {
            TimeError::NonCanonicalRational(_) => "NONCANONICAL_RATIONAL",
            TimeError::NumberRange(_) => "NUMBER_RANGE",
            TimeError::SourceOutOfRange(_) => "SOURCE_OUT_OF_RANGE",
            TimeError::MissingIndex(_) => "MISSING_INDEX",
            TimeError::HashMismatch(_) => "HASH_MISMATCH",
        }
    }
}

/// Wire representation of a reduced rational `{ "n": ..., "d": ... }`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WireRational {
    pub n: i64,
    pub d: i64,
}

impl WireRational {
    pub fn new(n: i64, d: i64) -> Result<Self, TimeError> {
        let r = Rational::from_wire(Self { n, d })?;
        r.to_wire_signed()
    }

    pub fn from_reduced(n: i64, d: i64) -> Self {
        Self { n, d }
    }
}

/// Exact reduced rational number backed by checked `i128` intermediates.
/// Invariant: `d > 0` and `gcd(|n|, d) == 1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rational {
    n: i128,
    d: i128,
}

pub fn gcd_u128(mut a: u128, mut b: u128) -> u128 {
    while b != 0 {
        let t = a % b;
        a = b;
        b = t;
    }
    a
}

impl Rational {
    pub const ZERO: Rational = Rational { n: 0, d: 1 };
    pub const ONE: Rational = Rational { n: 1, d: 1 };

    pub fn new(n: i128, d: i128) -> Result<Self, TimeError> {
        if d == 0 {
            return Err(TimeError::NonCanonicalRational("zero denominator".into()));
        }
        let (n, d) = if d < 0 {
            (
                n.checked_neg()
                    .ok_or_else(|| TimeError::NumberRange("negation overflow".into()))?,
                d.checked_neg()
                    .ok_or_else(|| TimeError::NumberRange("negation overflow".into()))?,
            )
        } else {
            (n, d)
        };
        let g = gcd_u128(n.unsigned_abs(), d.unsigned_abs()) as i128;
        Ok(Self { n: n / g, d: d / g })
    }

    pub fn from_i64(n: i64) -> Self {
        Self { n: n as i128, d: 1 }
    }

    /// Strict wire constructor: requires `d > 0`, safe wire bounds, and `gcd(|n|, d) == 1`.
    pub fn from_wire(w: WireRational) -> Result<Self, TimeError> {
        if w.d <= 0 || w.d > MAX_SAFE_INT || w.n.unsigned_abs() > MAX_SAFE_INT as u64 {
            return Err(TimeError::NumberRange(format!(
                "rational {}/{} out of wire range",
                w.n, w.d
            )));
        }
        if gcd_u128(w.n.unsigned_abs() as u128, w.d as u128) != 1 {
            return Err(TimeError::NonCanonicalRational(format!(
                "rational {}/{} is not reduced",
                w.n, w.d
            )));
        }
        Ok(Self {
            n: w.n as i128,
            d: w.d as i128,
        })
    }

    pub fn from_wire_nonneg(w: WireRational) -> Result<Self, TimeError> {
        if w.n < 0 {
            return Err(TimeError::NumberRange(format!(
                "negative rational {}/{}",
                w.n, w.d
            )));
        }
        Self::from_wire(w)
    }

    pub fn from_wire_positive(w: WireRational) -> Result<Self, TimeError> {
        if w.n <= 0 {
            return Err(TimeError::NumberRange(format!(
                "non-positive rational {}/{}",
                w.n, w.d
            )));
        }
        Self::from_wire(w)
    }

    /// Convert to nonnegative wire rational (used for `sourceIn`, `duration`, etc.).
    pub fn to_wire_nonneg(self) -> Result<WireRational, TimeError> {
        if self.n < 0 || self.n > MAX_SAFE_INT as i128 || self.d > MAX_SAFE_INT as i128 {
            return Err(TimeError::SourceOutOfRange(format!(
                "rational {}/{} outside nonnegative wire bounds",
                self.n, self.d
            )));
        }
        Ok(WireRational {
            n: self.n as i64,
            d: self.d as i64,
        })
    }

    pub fn to_wire_signed(self) -> Result<WireRational, TimeError> {
        if self.n.abs() > MAX_SAFE_INT as i128 || self.d > MAX_SAFE_INT as i128 {
            return Err(TimeError::NumberRange(format!(
                "rational {}/{} outside wire bounds",
                self.n, self.d
            )));
        }
        Ok(WireRational {
            n: self.n as i64,
            d: self.d as i64,
        })
    }

    pub fn numer(self) -> i128 {
        self.n
    }

    pub fn denom(self) -> i128 {
        self.d
    }

    pub fn is_zero(self) -> bool {
        self.n == 0
    }

    pub fn is_negative(self) -> bool {
        self.n < 0
    }

    pub fn to_f64(self) -> f64 {
        (self.n as f64) / (self.d as f64)
    }

    pub fn checked_add(self, rhs: Self) -> Result<Self, TimeError> {
        let g = gcd_u128(self.d as u128, rhs.d as u128) as i128;
        let a = self
            .n
            .checked_mul(rhs.d / g)
            .ok_or_else(|| TimeError::NumberRange("rational add overflow".into()))?;
        let b = rhs
            .n
            .checked_mul(self.d / g)
            .ok_or_else(|| TimeError::NumberRange("rational add overflow".into()))?;
        let num = a
            .checked_add(b)
            .ok_or_else(|| TimeError::NumberRange("rational add overflow".into()))?;
        let den = (self.d / g)
            .checked_mul(rhs.d)
            .ok_or_else(|| TimeError::NumberRange("rational add denom overflow".into()))?;
        Self::new(num, den)
    }

    pub fn checked_sub(self, rhs: Self) -> Result<Self, TimeError> {
        let neg = rhs
            .n
            .checked_neg()
            .ok_or_else(|| TimeError::NumberRange("rational sub overflow".into()))?;
        self.checked_add(Self { n: neg, d: rhs.d })
    }

    pub fn checked_mul(self, rhs: Self) -> Result<Self, TimeError> {
        let g1 = gcd_u128(self.n.unsigned_abs(), rhs.d as u128) as i128;
        let g2 = gcd_u128(rhs.n.unsigned_abs(), self.d as u128) as i128;
        let num = (self.n / g1)
            .checked_mul(rhs.n / g2)
            .ok_or_else(|| TimeError::NumberRange("rational mul overflow".into()))?;
        let den = (self.d / g2)
            .checked_mul(rhs.d / g1)
            .ok_or_else(|| TimeError::NumberRange("rational mul denom overflow".into()))?;
        Self::new(num, den)
    }

    pub fn checked_div(self, rhs: Self) -> Result<Self, TimeError> {
        if rhs.n == 0 {
            return Err(TimeError::NumberRange("division by zero".into()));
        }
        let inv = Self::new(rhs.d, rhs.n)?;
        self.checked_mul(inv)
    }

    /// Exact floor as `i64`, using Euclidean division so negative values round toward -inf.
    pub fn floor_i64(self) -> Result<i64, TimeError> {
        let q = self.n.div_euclid(self.d);
        i64::try_from(q).map_err(|_| TimeError::NumberRange("floor overflow".into()))
    }

    /// Exact ceiling as `i64`, rounding toward +inf.
    pub fn ceil_i64(self) -> Result<i64, TimeError> {
        let q = self.n.div_euclid(self.d);
        let r = self.n.rem_euclid(self.d);
        let c = if r == 0 {
            q
        } else {
            q.checked_add(1)
                .ok_or_else(|| TimeError::NumberRange("ceil overflow".into()))?
        };
        i64::try_from(c).map_err(|_| TimeError::NumberRange("ceil overflow".into()))
    }
}

impl Ord for Rational {
    fn cmp(&self, other: &Self) -> Ordering {
        // Exact comparison without overflow using u128/i128 or cross-multiplication via wide helper.
        // Fall back to reduced cross-multiply with gcd to avoid i128 overflow on huge fractions.
        let g = gcd_u128(self.d as u128, other.d as u128) as i128;
        let lhs = self.n.checked_mul(other.d / g);
        let rhs = other.n.checked_mul(self.d / g);
        match (lhs, rhs) {
            (Some(a), Some(b)) => a.cmp(&b),
            _ => {
                // Big-int exact fallback using Euclidean continued-fraction comparison.
                let q1 = self.n.div_euclid(self.d);
                let q2 = other.n.div_euclid(other.d);
                match q1.cmp(&q2) {
                    Ordering::Equal => {
                        let r1 = self.n.rem_euclid(self.d);
                        let r2 = other.n.rem_euclid(other.d);
                        match (r1 == 0, r2 == 0) {
                            (true, true) => Ordering::Equal,
                            (true, false) => Ordering::Less,
                            (false, true) => Ordering::Greater,
                            (false, false) => {
                                Rational { n: other.d, d: r2 }.cmp(&Rational { n: self.d, d: r1 })
                            }
                        }
                    }
                    ord => ord,
                }
            }
        }
    }
}

impl PartialOrd for Rational {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for Rational {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.n, self.d)
    }
}

/// Exact video-frame to 48 kHz audio-sample boundary mapping:
/// `B(f) = floor(f * 48000 * fps.d / fps.n)`.
pub fn frame_sample(frame: i64, fps: Rational) -> Result<i64, TimeError> {
    if fps.numer() <= 0 {
        return Err(TimeError::NumberRange("non-positive fps".into()));
    }
    let num = (frame as i128)
        .checked_mul(AUDIO_RATE as i128)
        .and_then(|v| v.checked_mul(fps.denom()))
        .ok_or_else(|| TimeError::NumberRange("B(f) overflow".into()))?;
    let res = num.div_euclid(fps.numer());
    if res.abs() > MAX_SAFE_INT as i128 {
        return Err(TimeError::NumberRange(format!(
            "B({frame}) = {res} outside wire range"
        )));
    }
    Ok(res as i64)
}

/// Exact source time evaluation: `sourceIn + (offset / rate) * speed`.
pub fn source_time(
    source_in: Rational,
    offset: i64,
    rate: Rational,
    speed: Rational,
) -> Result<Rational, TimeError> {
    let delta = Rational::new(offset as i128, 1)?
        .checked_div(rate)?
        .checked_mul(speed)?;
    source_in.checked_add(delta)
}

/// Exact CFR source frame index for normalized source seconds: `floor(sourceSeconds * fps)`.
pub fn cfr_frame_index(source_seconds: Rational, fps: Rational) -> Result<i64, TimeError> {
    source_seconds.checked_mul(fps)?.floor_i64()
}

/// Portable VFR presentation index v1 (`timing/<indexHash>.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PresentationIndex {
    pub version: u32,
    pub asset_hash: String,
    pub stream_id: String,
    pub time_base: WireRational,
    pub origin: i64,
    pub end_exclusive: i64,
    pub pts: Vec<i64>,
}

impl PresentationIndex {
    /// Validate monotonic PTS and look up the largest `pts[i] <= origin + source_seconds / time_base`.
    /// Callers must verify the canonical JCS digest separately before invoking `lookup_verified`.
    pub fn lookup_verified(
        &self,
        asset_hash: &str,
        stream_id: &str,
        source_seconds: Rational,
    ) -> Result<usize, TimeError> {
        if self.version != 1 {
            return Err(TimeError::MissingIndex(format!(
                "unsupported index version {}",
                self.version
            )));
        }
        if self.asset_hash != asset_hash || self.stream_id != stream_id {
            return Err(TimeError::HashMismatch(
                "index assetHash or streamId mismatch".into(),
            ));
        }
        if self.pts.is_empty() {
            return Err(TimeError::MissingIndex("empty pts table".into()));
        }
        for pair in self.pts.windows(2) {
            if pair[0] >= pair[1] {
                return Err(TimeError::MissingIndex(
                    "non-strictly-increasing pts".into(),
                ));
            }
        }
        if *self.pts.last().unwrap() >= self.end_exclusive {
            return Err(TimeError::MissingIndex("pts[-1] >= endExclusive".into()));
        }
        let tb = Rational::from_wire_positive(self.time_base)?;
        let tick = Rational::from_i64(self.origin).checked_add(source_seconds.checked_div(tb)?)?;
        let first = Rational::from_i64(self.pts[0]);
        let end = Rational::from_i64(self.end_exclusive);
        if tick < first || tick >= end {
            return Err(TimeError::SourceOutOfRange(
                "tick outside index coverage".into(),
            ));
        }
        // Binary search for largest index where Rational(pts[i]) <= tick.
        let pos = self.pts.partition_point(|&p| Rational::from_i64(p) <= tick);
        if pos == 0 {
            return Err(TimeError::SourceOutOfRange("tick precedes pts[0]".into()));
        }
        Ok(pos - 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ntsc_24000_1001_one_second_is_frame_23() {
        let fps = Rational::new(24000, 1001).unwrap();
        assert_eq!(cfr_frame_index(Rational::ONE, fps).unwrap(), 23);
        let f24 = Rational::new(1001, 1000).unwrap();
        assert_eq!(cfr_frame_index(f24, fps).unwrap(), 24);
    }

    #[test]
    fn ntsc_30000_1001_first_five_frames_audio_cadence() {
        let fps = Rational::new(30000, 1001).unwrap();
        let spans: Vec<i64> = (0..5)
            .map(|i| frame_sample(i + 1, fps).unwrap() - frame_sample(i, fps).unwrap())
            .collect();
        assert_eq!(spans, vec![1601, 1602, 1601, 1602, 1602]);
        assert_eq!(frame_sample(5, fps).unwrap(), 8008);
    }

    #[test]
    fn ntsc_24000_1001_96_frames_is_192192_samples() {
        let fps = Rational::new(24000, 1001).unwrap();
        assert_eq!(frame_sample(96, fps).unwrap(), 192_192);
        // Negative frame works cleanly with floor division for head-ripple delta
        assert_eq!(frame_sample(-10, fps).unwrap(), -20_020);
    }

    #[test]
    fn vfr_presentation_index_matches_v4_test_vector() {
        let idx = PresentationIndex {
            version: 1,
            asset_hash: "a".repeat(64),
            stream_id: "pic".into(),
            time_base: WireRational::from_reduced(1, 1000),
            origin: -50,
            end_exclusive: 101,
            pts: vec![-50, -8, 41, 67],
        };
        let query = |ms: i128| {
            idx.lookup_verified(&"a".repeat(64), "pic", Rational::new(ms, 1000).unwrap())
        };
        let got: Vec<usize> = [0, 41, 42, 90, 91, 150]
            .iter()
            .map(|&t| query(t).unwrap())
            .collect();
        assert_eq!(got, vec![0, 0, 1, 1, 2, 3]);
        assert_eq!(query(151).unwrap_err().code(), "SOURCE_OUT_OF_RANGE");
    }

    #[test]
    fn noncanonical_rational_rejected() {
        let err = Rational::from_wire(WireRational { n: 48, d: 2 }).unwrap_err();
        assert_eq!(err.code(), "NONCANONICAL_RATIONAL");
    }

    #[test]
    fn multi_rate_and_60_minute_zero_drift_release_gate() {
        // 1. All required broadcast & cinema framerates: 24, 25, 30, 23.976, 29.97, 59.94
        let rates: &[(i128, i128, i64)] = &[
            (24, 1, 86_400),        // 60 min exact
            (25, 1, 90_000),        // 60 min exact
            (30, 1, 108_000),       // 60 min exact
            (24000, 1001, 86_314),  // ~60 min NTSC film
            (30000, 1001, 107_892), // ~60 min NTSC video
            (60000, 1001, 215_784), // ~60 min 59.94p
        ];
        for &(num, den, hour_frames) in rates {
            let fps = Rational::new(num, den).unwrap();
            let mut prev = 0i64;
            for f in 1..=1000i64 {
                let s = frame_sample(f, fps).unwrap();
                assert!(s > prev, "B(f) must strictly increase at {num}/{den} f={f}");
                prev = s;
            }
            // Check 60-minute boundary has < 1 sample error against exact continuous rational time
            let at_hour = frame_sample(hour_frames, fps).unwrap();
            let exact = Rational::new(hour_frames as i128 * AUDIO_RATE as i128, 1)
                .unwrap()
                .checked_div(fps)
                .unwrap();
            let diff = exact.checked_sub(Rational::from_i64(at_hour)).unwrap();
            assert!(
                diff >= Rational::ZERO && diff < Rational::ONE,
                "60-min drift exceeded [0,1) sample at {num}/{den}: diff={diff}"
            );
        }

        // Exact zero drift on 24/1 (172,800,000 samples) and 30000/1001 5-frame cadence across 60 min
        assert_eq!(
            frame_sample(86_400, Rational::new(24, 1).unwrap()).unwrap(),
            172_800_000
        );
        let fps_2997 = Rational::new(30000, 1001).unwrap();
        for block in (0..107_890i64).step_by(5000) {
            let span5 =
                frame_sample(block + 5, fps_2997).unwrap() - frame_sample(block, fps_2997).unwrap();
            assert_eq!(
                span5, 8008,
                "29.97 5-frame audio cadence drifted at frame {block}"
            );
        }

        // Exact source_time with non-zero startOffset + speed
        let st = source_time(
            Rational::new(1001, 1000).unwrap(),
            24,
            Rational::new(24000, 1001).unwrap(),
            Rational::new(2, 1).unwrap(),
        )
        .unwrap();
        assert_eq!(st, Rational::new(3003, 1000).unwrap());
    }
}
