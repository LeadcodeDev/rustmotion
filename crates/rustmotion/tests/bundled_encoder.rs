use std::path::{Path, PathBuf};
use std::process::Command;

const SAMPLE_RATE: u32 = 44_100;

struct Workdir(PathBuf);

impl Workdir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("rustmotion_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("empty_path")).unwrap();
        Workdir(dir)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Workdir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn write_tone_wav(path: &Path, seconds: f64) {
    let frames = (SAMPLE_RATE as f64 * seconds) as u32;
    let data_len = frames * 4;
    let mut bytes = Vec::with_capacity(44 + data_len as usize);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    bytes.extend_from_slice(&(SAMPLE_RATE * 4).to_le_bytes());
    bytes.extend_from_slice(&4u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_len.to_le_bytes());
    for n in 0..frames {
        let phase = 2.0 * std::f64::consts::PI * 440.0 * n as f64 / SAMPLE_RATE as f64;
        let sample = (phase.sin() * 0.5 * i16::MAX as f64) as i16;
        bytes.extend_from_slice(&sample.to_le_bytes());
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    std::fs::write(path, bytes).unwrap();
}

fn render_without_ffmpeg(work: &Workdir, video_seconds: f64, wav_seconds: f64) -> Vec<u8> {
    let wav = work.path("tone.wav");
    write_tone_wav(&wav, wav_seconds);
    let scenario = work.path("scenario.json");
    let json = format!(
        r#"{{"video": {{"width": 64, "height": 64, "fps": 24}},
            "audio": [{{"src": {wav:?}}}],
            "scenes": [{{"duration": {video_seconds}, "children": []}}]}}"#,
        wav = wav.to_str().unwrap()
    );
    std::fs::write(&scenario, json).unwrap();
    let out = work.path("out.mp4");
    let result = Command::new(env!("CARGO_BIN_EXE_rustmotion"))
        .env("PATH", work.path("empty_path"))
        .args(["render", "-f"])
        .arg(&scenario)
        .arg("-o")
        .arg(&out)
        .arg("--quiet")
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "render failed: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    std::fs::read(&out).unwrap()
}

fn be32(b: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

struct Track {
    handler: [u8; 4],
    seconds: f64,
    sample_sizes: Vec<u32>,
}

fn boxes(data: &[u8]) -> Vec<([u8; 4], &[u8])> {
    let mut out = Vec::new();
    let mut at = 0;
    while at + 8 <= data.len() {
        let size = be32(data, at) as usize;
        let kind = [data[at + 4], data[at + 5], data[at + 6], data[at + 7]];
        if size < 8 || at + size > data.len() {
            break;
        }
        out.push((kind, &data[at + 8..at + size]));
        at += size;
    }
    out
}

fn child<'a>(data: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    boxes(data)
        .into_iter()
        .find(|(k, _)| k == kind)
        .map(|(_, body)| body)
}

fn tracks(mp4: &[u8]) -> Vec<Track> {
    let moov = child(mp4, b"moov").expect("moov");
    boxes(moov)
        .into_iter()
        .filter(|(k, _)| k == b"trak")
        .map(|(_, trak)| {
            let mdia = child(trak, b"mdia").expect("mdia");
            let mdhd = child(mdia, b"mdhd").expect("mdhd");
            let timescale = be32(mdhd, 12) as f64;
            let duration = be32(mdhd, 16) as f64;
            let hdlr = child(mdia, b"hdlr").expect("hdlr");
            let handler = [hdlr[8], hdlr[9], hdlr[10], hdlr[11]];
            let minf = child(mdia, b"minf").expect("minf");
            let stbl = child(minf, b"stbl").expect("stbl");
            let stsz = child(stbl, b"stsz").expect("stsz");
            let count = be32(stsz, 8) as usize;
            let sample_sizes = (0..count).map(|i| be32(stsz, 12 + 4 * i)).collect();
            Track {
                handler,
                seconds: duration / timescale,
                sample_sizes,
            }
        })
        .collect()
}

fn track<'a>(all: &'a [Track], handler: &[u8; 4]) -> &'a Track {
    all.iter().find(|t| &t.handler == handler).expect("track")
}

#[test]
fn bundled_encoder_audio_matches_the_video_duration() {
    let work = Workdir::new("audio_matches");
    let mp4 = render_without_ffmpeg(&work, 1.0, 1.0);
    let all = tracks(&mp4);
    let video = track(&all, b"vide");
    let audio = track(&all, b"soun");
    assert!(
        (audio.seconds - video.seconds).abs() <= 0.1,
        "audio {:.3}s vs video {:.3}s",
        audio.seconds,
        video.seconds
    );
}

#[test]
fn bundled_encoder_keeps_the_tone_across_the_whole_duration() {
    let work = Workdir::new("tone_whole");
    let mp4 = render_without_ffmpeg(&work, 2.0, 2.0);
    let all = tracks(&mp4);
    let audio = track(&all, b"soun");
    let sizes = &audio.sample_sizes;
    let tail = &sizes[sizes.len() * 3 / 4..sizes.len().saturating_sub(2)];
    let head = &sizes[sizes.len() / 8..sizes.len() / 4];
    let average = |s: &[u32]| s.iter().map(|&n| n as f64).sum::<f64>() / s.len() as f64;
    assert!(
        average(tail) > average(head) * 0.5,
        "tail frames average {:.0} bytes, head {:.0}: the tone drops out",
        average(tail),
        average(head)
    );
}

#[test]
fn bundled_encoder_pads_a_wav_shorter_than_the_video() {
    let work = Workdir::new("short_wav");
    let mp4 = render_without_ffmpeg(&work, 2.0, 0.5);
    let all = tracks(&mp4);
    let video = track(&all, b"vide");
    let audio = track(&all, b"soun");
    assert!(
        (audio.seconds - video.seconds).abs() <= 0.1,
        "audio {:.3}s vs video {:.3}s",
        audio.seconds,
        video.seconds
    );
}
