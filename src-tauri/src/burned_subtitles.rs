use std::collections::HashSet;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

use crate::config::resolve_binary;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;

pub const BAND_WIDTH: usize = 480;
pub const BAND_HEIGHT: usize = 96;
const SAMPLES: usize = 5;
const BRIGHT_THRESHOLD: u8 = 200;
const DARK_THRESHOLD: u8 = 80;
const EDGE_REACH: usize = 2;
const MARGIN_PCT: usize = 15;
const MIN_TEXT_FRACTION: f64 = 0.0012;
const MIN_FRAMES_RATIO: f64 = 0.5;
const MAX_MEDIAN_OVERLAP: f64 = 0.55;

fn sample_bottom_band(video_path: &Path, at_secs: f64) -> Option<Vec<u8>> {
    let ffmpeg = resolve_binary("ffmpeg");
    let vf = format!(
        "crop=iw:ih*0.35:0:ih*0.65,scale={BAND_WIDTH}:{BAND_HEIGHT},format=gray"
    );
    let mut cmd = Command::new(&ffmpeg);
    cmd.args([
        "-v",
        "error",
        "-ss",
        &format!("{at_secs:.2}"),
        "-i",
    ])
    .arg(video_path)
    .args([
        "-frames:v",
        "1",
        "-vf",
        &vf,
        "-f",
        "rawvideo",
        "-",
    ])
    .stdout(Stdio::piped())
    .stderr(Stdio::null());

    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let mut child = cmd.spawn().ok()?;
    let stdout = child.stdout.take()?;
    let reader_handle = std::thread::spawn(move || {
        let mut buf = Vec::with_capacity(BAND_WIDTH * BAND_HEIGHT);
        let mut r = stdout;
        let _ = r.read_to_end(&mut buf);
        buf
    });

    let deadline = Instant::now() + Duration::from_secs(6);
    loop {
        match child.try_wait() {
            Ok(Some(st)) => {
                let buf = reader_handle.join().ok()?;
                if st.success() && buf.len() == BAND_WIDTH * BAND_HEIGHT {
                    return Some(buf);
                }
                return None;
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(30));
            }
            Err(_) => {
                let _ = child.kill();
                return None;
            }
        }
    }
}

/// Findet Pixel-Indizes heller Text-Glyphen, die auf derselben Zeile direkt neben einem dunklen Rand liegen.
pub fn extract_text_mask(pixels: &[u8], width: usize, height: usize) -> HashSet<usize> {
    let mut mask = HashSet::new();
    if pixels.len() < width * height || width == 0 || height == 0 {
        return mask;
    }
    let left = (width * MARGIN_PCT) / 100;
    let right = width.saturating_sub((width * MARGIN_PCT) / 100);

    for y in 0..height {
        let row_offset = y * width;
        let row = &pixels[row_offset..row_offset + width];
        for (x, &val) in row.iter().enumerate() {
            if val < BRIGHT_THRESHOLD || x < left || x >= right {
                continue;
            }
            let lo = x.saturating_sub(EDGE_REACH);
            let hi = (x + EDGE_REACH + 1).min(width);
            if row[lo..hi].iter().any(|&p| p < DARK_THRESHOLD) {
                mask.insert(row_offset + x);
            }
        }
    }
    mask
}

/// Entscheidet anhand gesammelter Text-Masken, ob dynamische, bereits eingebrannte Untertitel vorliegen.
/// Statische Streamer-Overlays oder HUDs haben hohe Überschneidung (~1.0) und werden ignoriert.
pub fn decide_burned_captions(
    masks: &[HashSet<usize>],
    width: usize,
    height: usize,
) -> bool {
    if masks.is_empty() || width == 0 || height == 0 {
        return false;
    }
    let threshold = (MIN_TEXT_FRACTION * (width * height) as f64).ceil() as usize;
    let texty: Vec<&HashSet<usize>> = masks.iter().filter(|m| m.len() >= threshold).collect();

    let min_frames = ((masks.len() as f64) * MIN_FRAMES_RATIO).ceil() as usize;
    if texty.len() < 3 || texty.len() < min_frames {
        return false;
    }

    let mut overlaps: Vec<f64> = Vec::with_capacity(texty.len().saturating_sub(1));
    for pair in texty.windows(2) {
        let a = pair[0];
        let b = pair[1];
        let inter = a.intersection(b).count();
        let union = a.len() + b.len() - inter;
        overlaps.push(inter as f64 / union.max(1) as f64);
    }
    if overlaps.is_empty() {
        return false;
    }
    overlaps.sort_by(|x, y| x.total_cmp(y));
    let median = overlaps[overlaps.len() / 2];
    median < MAX_MEDIAN_OVERLAP
}

/// Erkennt lokal und ohne OCR, ob das Quellvideo im unteren Bildbereich bereits eingebrannte Untertitel besitzt.
pub fn detect_burned_subtitles(video_path: &Path, duration: f64) -> bool {
    if !video_path.exists() || !duration.is_finite() || duration < 3.0 {
        return false;
    }
    let start = duration * 0.10;
    let span = (duration * 0.80).max(1.0);
    let mut masks = Vec::with_capacity(SAMPLES);

    for i in 0..SAMPLES {
        let t = start + (span * (i as f64) / ((SAMPLES - 1).max(1) as f64));
        if let Some(pixels) = sample_bottom_band(video_path, t) {
            masks.push(extract_text_mask(&pixels, BAND_WIDTH, BAND_HEIGHT));
        }
    }

    decide_burned_captions(&masks, BAND_WIDTH, BAND_HEIGHT)
}
