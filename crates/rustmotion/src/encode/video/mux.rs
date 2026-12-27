use minimp4::Mp4Muxer;
use std::fs::File;
use std::io::BufWriter;

use crate::error::Result;
use crate::schema::ResolvedScenario as Scenario;

const AAC_BIT_RATE: u32 = 128000;
const AAC_FRAME_SAMPLES: u64 = 1024;
const PCM_BYTES_PER_AAC_FRAME: usize = 2048 * 2;
const MP4E_TIME_SCALE: u64 = 90000;

struct SplitStream {
    parameter_sets: Vec<u8>,
    slices: Vec<u8>,
    slice_count: u64,
}

fn start_code_len(data: &[u8], at: usize) -> Option<usize> {
    if data[at..].starts_with(&[0, 0, 0, 1]) {
        Some(4)
    } else if data[at..].starts_with(&[0, 0, 1]) {
        Some(3)
    } else {
        None
    }
}

fn nal_units(data: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut at = 0;
    while at < data.len() {
        match start_code_len(data, at) {
            Some(len) => {
                starts.push(at);
                at += len;
            }
            None => at += 1,
        }
    }
    let mut units = Vec::with_capacity(starts.len());
    for (i, &start) in starts.iter().enumerate() {
        let end = starts.get(i + 1).copied().unwrap_or(data.len());
        units.push(&data[start..end]);
    }
    units
}

fn nal_type(unit: &[u8]) -> Option<u8> {
    let header = start_code_len(unit, 0)?;
    unit.get(header).map(|b| b & 0x1f)
}

fn split_parameter_sets(h264: &[u8]) -> SplitStream {
    let mut stream = SplitStream {
        parameter_sets: Vec::new(),
        slices: Vec::new(),
        slice_count: 0,
    };
    let mut seen_sps = false;
    let mut seen_pps = false;
    for unit in nal_units(h264) {
        match nal_type(unit) {
            Some(7) if !seen_sps => {
                seen_sps = true;
                stream.parameter_sets.extend_from_slice(unit);
            }
            Some(8) if !seen_pps => {
                seen_pps = true;
                stream.parameter_sets.extend_from_slice(unit);
            }
            Some(1) | Some(5) => {
                stream.slice_count += 1;
                stream.slices.extend_from_slice(unit);
            }
            _ => {}
        }
    }
    stream
}

fn aac_frames_covering(slice_count: u64, fps: u32) -> u64 {
    let video_ticks = slice_count * (MP4E_TIME_SCALE / fps as u64);
    let sample_rate = crate::encode::audio::OUTPUT_SAMPLE_RATE as u64;
    let mut frames = 0u64;
    while frames * AAC_FRAME_SAMPLES * MP4E_TIME_SCALE / sample_rate < video_ticks {
        frames += 1;
    }
    frames
}

fn fit_pcm_to_slices(pcm: &[u8], slice_count: u64, fps: u32) -> Vec<u8> {
    let wanted = aac_frames_covering(slice_count, fps).max(1) as usize * PCM_BYTES_PER_AAC_FRAME;
    let mut fitted = Vec::with_capacity(wanted);
    fitted.extend_from_slice(&pcm[..pcm.len().min(wanted)]);
    fitted.resize(wanted, 0);
    fitted
}

#[allow(clippy::too_many_arguments)]
pub(super) fn mux_h264_to_mp4(
    h264_data: &[u8],
    output_path: &str,
    width: u32,
    height: u32,
    fps: u32,
    scenario: &Scenario,
    segment_duration: f64,
    scenario_total_duration: f64,
    segment_start: f64,
) -> Result<()> {
    let video_tracks = super::super::video_audio::collect_video_audio_tracks(scenario);
    let merged_audio: Vec<crate::schema::AudioTrack> = {
        let mut all = scenario.audio.clone();
        all.extend(video_tracks);
        all
    };

    let pcm_data = if !merged_audio.is_empty() {
        super::super::audio::mix_audio_tracks_segment(
            &merged_audio,
            scenario_total_duration,
            segment_start,
            segment_duration,
        )?
    } else {
        None
    };

    let file = File::create(output_path)?;
    let writer = BufWriter::new(file);
    let mut muxer = Mp4Muxer::new(writer);
    muxer.init_video(width as i32, height as i32, false, "rustmotion");
    if let Some(ref pcm) = pcm_data {
        let stream = split_parameter_sets(h264_data);
        muxer.init_audio(AAC_BIT_RATE, crate::encode::audio::OUTPUT_SAMPLE_RATE, 2);
        muxer.write_video_with_fps(&stream.parameter_sets, fps);
        let pcm = fit_pcm_to_slices(pcm, stream.slice_count, fps);
        muxer.write_video_with_audio(&stream.slices, fps, &pcm);
    } else {
        muxer.write_video_with_fps(h264_data, fps);
    }
    muxer.close();

    Ok(())
}
