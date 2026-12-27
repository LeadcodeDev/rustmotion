use crate::schema::time::TimeCtx;

use super::dsp;
use super::score::{Score, ScoreError};

pub const SYNTH_SAMPLE_RATE: u32 = 48_000;

const MAX_SYNTH_SECONDS: f64 = 1_800.0;

const MAX_MIXED_SAMPLES: usize = 2_000_000_000;

pub fn render(score: &Score, ctx: TimeCtx, duration_secs: f64) -> Result<Vec<f32>, ScoreError> {
    let duration_secs = duration_secs.max(0.0);
    if duration_secs > MAX_SYNTH_SECONDS {
        return Err(ScoreError::TooLong {
            duration: duration_secs,
            limit: MAX_SYNTH_SECONDS,
        });
    }
    let num_samples = (duration_secs * SYNTH_SAMPLE_RATE as f64).ceil() as usize;
    let mut mono = vec![0.0f32; num_samples];

    let hits = score.resolve_hits(&ctx, duration_secs)?;

    let mut voice_names: Vec<&String> = hits.keys().collect();
    voice_names.sort();

    let mut mixed_samples = 0usize;
    for name in voice_names {
        let Some(voice) = score.voices.get(name) else {
            continue;
        };
        let grain = voice.render_grain(SYNTH_SAMPLE_RATE, mono.len());
        mixed_samples = mixed_samples.saturating_add(grain.len());
        for &t in &hits[name] {
            let start = (t.max(0.0) * SYNTH_SAMPLE_RATE as f64).round() as usize;
            let Some(tail) = mono.get_mut(start..) else {
                continue;
            };
            mixed_samples = mixed_samples.saturating_add(grain.len().min(tail.len()));
            if mixed_samples > MAX_MIXED_SAMPLES {
                return Err(ScoreError::TooDense {
                    voice: name.clone(),
                    limit: MAX_MIXED_SAMPLES,
                });
            }
            for (mixed, &sample) in tail.iter_mut().zip(&grain) {
                *mixed += sample;
            }
        }
    }

    if let Some(gain_db) = score.master.gain {
        let gain = 10f32.powf(gain_db / 20.0);
        for sample in mono.iter_mut() {
            *sample *= gain;
        }
    }
    if let Some(comp) = &score.master.compressor {
        dsp::apply_compressor(
            &mut mono,
            dsp::CompressorParams {
                threshold_db: comp.threshold,
                ratio: comp.ratio,
                attack_ms: comp.attack,
                release_ms: comp.release,
            },
            SYNTH_SAMPLE_RATE,
        );
    }
    if score.master.limiter {
        dsp::apply_limiter(&mut mono, SYNTH_SAMPLE_RATE);
    }

    let mut stereo = Vec::with_capacity(mono.len() * 2);
    for sample in mono {
        stereo.push(sample);
        stereo.push(sample);
    }
    Ok(stereo)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::score::{CompressorConfig, MasterBus, ScoreEvent};
    use crate::audio::voices::{FilterKind, FilterSpec, FreqSpec, OscKind, Voice};
    use crate::schema::time::TimePoint;
    use std::collections::HashMap;

    fn issue_example_score() -> Score {
        let mut voices = HashMap::new();
        voices.insert(
            "kick".to_string(),
            Voice {
                kind: OscKind::Sine,
                freq: Some(FreqSpec::Sweep([150.0, 42.0])),
                sweep: Some(0.14),
                filter: None,
                attack: 0.002,
                decay: 0.38,
                sustain: 0.0,
                hold: 0.0,
                release: 0.0,
                gain: 1.0,
                seed: None,
            },
        );
        voices.insert(
            "hat".to_string(),
            Voice {
                kind: OscKind::Noise,
                freq: None,
                sweep: None,
                filter: Some(FilterSpec {
                    kind: FilterKind::Highpass,
                    freq: 7500.0,
                    q: 0.707,
                }),
                attack: 0.002,
                decay: 0.05,
                sustain: 0.0,
                hold: 0.0,
                release: 0.0,
                gain: 1.0,
                seed: Some(11),
            },
        );
        Score {
            voices,
            score: vec![
                ScoreEvent {
                    voice: "kick".to_string(),
                    at: None,
                    every: Some(TimePoint::Spec("1b".to_string())),
                    from: Some(TimePoint::Spec("@2.2s".to_string())),
                    to: Some(TimePoint::Spec("@12.6s".to_string())),
                    offset: None,
                    gain: None,
                },
                ScoreEvent {
                    voice: "hat".to_string(),
                    at: None,
                    every: Some(TimePoint::Spec("1b".to_string())),
                    from: Some(TimePoint::Spec("@2.2s".to_string())),
                    to: None,
                    offset: Some(TimePoint::Spec("0.5b".to_string())),
                    gain: None,
                },
            ],
            master: MasterBus {
                gain: None,
                compressor: Some(CompressorConfig {
                    threshold: -14.0,
                    ratio: 4.0,
                    attack: 5.0,
                    release: 50.0,
                }),
                limiter: true,
            },
        }
    }

    fn ctx() -> TimeCtx {
        TimeCtx {
            bpm: Some(115.0),
            beat_offset: 0.0,
            scene_start: 0.0,
        }
    }

    fn single_voice_score(voice: serde_json::Value, events: serde_json::Value) -> Score {
        serde_json::from_value(serde_json::json!({ "voices": { "v": voice }, "score": events }))
            .expect("score fixture")
    }

    #[test]
    fn an_endless_hold_is_cut_at_the_end_of_the_scenario() {
        let score = single_voice_score(
            serde_json::json!({ "type": "sine", "freq": 440, "sustain": 1.0, "hold": 1.0e9 }),
            serde_json::json!([{ "voice": "v", "at": 0.0 }]),
        );
        let stereo = render(&score, ctx(), 0.5).expect("renders");
        assert_eq!(stereo.len(), SYNTH_SAMPLE_RATE as usize);
        assert!(stereo[stereo.len() - 2_000..].iter().any(|s| s.abs() > 0.1));
    }

    #[test]
    fn a_score_longer_than_the_synth_limit_is_refused_before_allocating() {
        let score = single_voice_score(
            serde_json::json!({ "type": "sine" }),
            serde_json::json!([{ "voice": "v", "at": 0.0 }]),
        );
        let err = render(&score, ctx(), 1.0e6).unwrap_err();
        assert!(matches!(err, ScoreError::TooLong { .. }), "{err}");
    }

    #[test]
    fn dense_overlapping_hits_are_refused_by_voice() {
        let score = single_voice_score(
            serde_json::json!({ "type": "sine", "hold": 1.0e6 }),
            serde_json::json!([{ "voice": "v", "every": 0.0005 }]),
        );
        let err = render(&score, ctx(), 20.0).unwrap_err();
        assert!(
            matches!(&err, ScoreError::TooDense { voice, .. } if voice == "v"),
            "{err}"
        );
    }

    #[test]
    fn hits_are_capped_across_events_not_only_per_event() {
        let event = serde_json::json!({ "voice": "v", "every": 0.0002 });
        let score = single_voice_score(
            serde_json::json!({ "type": "sine" }),
            serde_json::Value::Array(vec![event; 40]),
        );
        let err = render(&score, ctx(), 10.0).unwrap_err();
        assert!(
            matches!(err, ScoreError::TooManyHitsInTotal { .. }),
            "{err}"
        );
    }

    #[test]
    fn render_produces_a_nonsilent_stereo_buffer_of_the_requested_length() {
        let buf = render(&issue_example_score(), ctx(), 13.0).expect("render must succeed");
        assert_eq!(
            buf.len(),
            (13.0 * SYNTH_SAMPLE_RATE as f64).ceil() as usize * 2
        );
        assert!(buf.iter().any(|&s| s.abs() > 0.01), "must not be silent");
    }

    #[test]
    fn render_is_deterministic_across_two_calls() {
        let a = render(&issue_example_score(), ctx(), 13.0).unwrap();
        let b = render(&issue_example_score(), ctx(), 13.0).unwrap();
        assert_eq!(a, b);
    }

    #[test]
    fn render_with_limiter_on_never_exceeds_the_limiter_ceiling() {
        let buf = render(&issue_example_score(), ctx(), 13.0).unwrap();
        let ceiling = 10f32.powf(dsp::LIMITER_CEILING_DB / 20.0);
        assert!(buf.iter().all(|&s| s.abs() <= ceiling + 1e-6));
    }

    #[test]
    fn stereo_channels_are_identical_mono_duplicated() {
        let buf = render(&issue_example_score(), ctx(), 13.0).unwrap();
        for pair in buf.as_chunks::<2>().0 {
            assert_eq!(pair[0], pair[1]);
        }
    }

    #[test]
    fn unknown_voice_propagates_as_a_score_error() {
        let mut score = issue_example_score();
        score.score.push(ScoreEvent {
            voice: "cowbell".to_string(),
            at: Some(TimePoint::Seconds(1.0)),
            every: None,
            from: None,
            to: None,
            offset: None,
            gain: None,
        });
        let err = render(&score, ctx(), 13.0).unwrap_err();
        assert!(matches!(err, ScoreError::UnknownVoice(v) if v == "cowbell"));
    }
}
