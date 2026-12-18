//! Watching the vibration peaks for spikes, with the `spikeguard` crate.
//!
//! Each report's peak is scored against a running baseline that does not learn from the spikes
//! it flags. Flags close together in time count as one event, so a knock that rings for a second
//! is one entry in a list and not ten.

use std::collections::VecDeque;

use serde::Serialize;
use spikeguard::{ZScoreConfig, ZScoreDetector};

/// Default threshold, standard deviations from the baseline.
pub const DEFAULT_THRESHOLD: f64 = 3.5;
/// Reports that only teach the baseline, before anything is flagged (6 s at 5 a second).
pub const WARMUP: usize = 30;
/// Flags at most this far apart belong to one event, ms.
pub const EVENT_GAP_MS: u64 = 2000;
/// Peaks kept so a new threshold can judge them again: 30 minutes at 5 a second.
const KEEP: usize = 30 * 60 * 5;

/// A threshold that can't be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the threshold must be a number above 0")]
pub struct BadThreshold;

/// What the watch makes of one report.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Verdict {
    /// The report's number in this watch, from 0. A new threshold keeps the numbers.
    pub seq: u64,
    /// Standard deviations from the baseline; `None` while the baseline is being learned.
    pub z: Option<f64>,
    /// The peak above which this report would be flagged, g.
    pub high_g: Option<f64>,
    /// The peak below which this report would be flagged, g, when that is above 0.
    pub low_g: Option<f64>,
    /// The event this report belongs to, from 1, if it is flagged.
    pub event: Option<u32>,
}

#[derive(Debug, Clone, Copy)]
struct Sample {
    seq: u64,
    at_ms: u64,
    peak_g: f64,
}

/// Judges reports as they arrive.
#[derive(Debug, Clone)]
pub struct Watch {
    judge: Judge,
    kept: VecDeque<Sample>,
    next_seq: u64,
}

/// The detector and the event it is in.
#[derive(Debug, Clone)]
struct Judge {
    detector: ZScoreDetector,
    events: u32,
    last_flag_ms: Option<u64>,
}

impl Judge {
    fn new(threshold: f64) -> Result<Self, BadThreshold> {
        let detector = ZScoreDetector::new(ZScoreConfig {
            threshold,
            warmup: WARMUP,
            ..ZScoreConfig::default()
        })
        .map_err(|_| BadThreshold)?;
        Ok(Self {
            detector,
            events: 0,
            last_flag_ms: None,
        })
    }

    fn judge(&mut self, sample: Sample) -> Verdict {
        // The detector scores a sample before it learns from it, so read the limits first.
        let learned = self.detector.count() >= WARMUP as u64;
        let reach = self.detector.config().threshold * self.detector.std();
        let mean = self.detector.mean();
        let score = self.detector.update(sample.peak_g);
        let event = score.anomaly.then(|| {
            let same = self
                .last_flag_ms
                .is_some_and(|last| sample.at_ms.saturating_sub(last) <= EVENT_GAP_MS);
            if !same {
                self.events += 1;
            }
            self.last_flag_ms = Some(sample.at_ms);
            self.events
        });
        Verdict {
            seq: sample.seq,
            z: Some(score.z).filter(|z| z.is_finite()),
            high_g: learned.then_some(mean + reach),
            low_g: learned.then_some(mean - reach).filter(|&g| g > 0.0),
            event,
        }
    }
}

impl Watch {
    /// Starts with an empty baseline.
    pub fn new(threshold: f64) -> Result<Self, BadThreshold> {
        Ok(Self {
            judge: Judge::new(threshold)?,
            kept: VecDeque::new(),
            next_seq: 0,
        })
    }

    /// Judges a peak that arrived at `at_ms`.
    pub fn judge(&mut self, at_ms: u64, peak_g: f64) -> Verdict {
        let sample = Sample {
            seq: self.next_seq,
            at_ms,
            peak_g,
        };
        self.next_seq += 1;
        if self.kept.len() == KEEP {
            self.kept.pop_front();
        }
        self.kept.push_back(sample);
        self.judge.judge(sample)
    }

    /// Changes the threshold and judges the kept reports again, oldest first.
    pub fn set_threshold(&mut self, threshold: f64) -> Result<Vec<Verdict>, BadThreshold> {
        let mut judge = Judge::new(threshold)?;
        let verdicts = self.kept.iter().map(|&s| judge.judge(s)).collect();
        self.judge = judge;
        Ok(verdicts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A quiet node: peaks wander between 5 and 7 mg.
    fn quiet(watch: &mut Watch, reports: usize, from_ms: u64) -> u64 {
        for i in 0..reports {
            let peak = 0.005 + 0.001 * [0.0, 1.0, 2.0, 1.0][i % 4];
            let verdict = watch.judge(from_ms + 200 * i as u64, peak);
            assert_eq!(verdict.event, None, "report {i}");
        }
        from_ms + 200 * reports as u64
    }

    #[test]
    fn learns_before_it_flags() {
        let mut watch = Watch::new(DEFAULT_THRESHOLD).unwrap();
        let first = watch.judge(0, 0.9);
        assert_eq!((first.seq, first.z, first.high_g), (0, None, None));
        let mut watch = Watch::new(DEFAULT_THRESHOLD).unwrap();
        let now = quiet(&mut watch, WARMUP, 0);
        let knock = watch.judge(now, 0.15);
        assert_eq!(knock.event, Some(1));
        assert!(knock.z.unwrap() > DEFAULT_THRESHOLD);
        let high = knock.high_g.unwrap();
        assert!(high > 0.007 && high < 0.01, "{high}");
    }

    #[test]
    fn the_limit_is_the_one_the_detector_uses() {
        let mut watch = Watch::new(DEFAULT_THRESHOLD).unwrap();
        let now = quiet(&mut watch, 100, 0);
        let high = watch.clone().judge(now, 0.006).high_g.unwrap();
        assert_eq!(watch.clone().judge(now, high * 0.999).event, None);
        assert_eq!(watch.clone().judge(now, high * 1.001).event, Some(1));
    }

    #[test]
    fn nearby_flags_are_one_event() {
        let mut watch = Watch::new(DEFAULT_THRESHOLD).unwrap();
        let now = quiet(&mut watch, 50, 0);
        assert_eq!(watch.judge(now, 0.15).event, Some(1));
        assert_eq!(watch.judge(now + 200, 0.006).event, None);
        assert_eq!(watch.judge(now + 2000, 0.05).event, Some(1));
        assert_eq!(watch.judge(now + 4200, 0.05).event, Some(2));
    }

    #[test]
    fn a_new_threshold_judges_the_past_again() {
        let mut watch = Watch::new(DEFAULT_THRESHOLD).unwrap();
        let now = quiet(&mut watch, 50, 0);
        let knock = watch.judge(now, 0.02);
        assert_eq!(knock.event, Some(1));

        let strict = watch.set_threshold(1000.0).unwrap();
        assert_eq!(strict.len(), 51);
        assert!(strict.iter().all(|v| v.event.is_none()));
        assert_eq!(strict[50].seq, knock.seq);

        let again = watch.set_threshold(DEFAULT_THRESHOLD).unwrap();
        assert_eq!(again[50], knock);
        // The new threshold also judges what comes next.
        assert_eq!(watch.judge(now + 200, 0.02).event, Some(1));
    }

    #[test]
    fn refuses_thresholds_that_make_no_sense() {
        for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert_eq!(Watch::new(bad).unwrap_err(), BadThreshold);
        }
        let mut watch = Watch::new(DEFAULT_THRESHOLD).unwrap();
        assert_eq!(watch.set_threshold(0.0), Err(BadThreshold));
    }

    #[test]
    fn keeps_a_bounded_history() {
        let mut watch = Watch::new(DEFAULT_THRESHOLD).unwrap();
        quiet(&mut watch, KEEP + 10, 0);
        let verdicts = watch.set_threshold(DEFAULT_THRESHOLD).unwrap();
        assert_eq!(verdicts.len(), KEEP);
        assert_eq!(verdicts[0].seq, 10);
    }
}
