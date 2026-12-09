use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

use crate::config::{get_models_dir, load_config, resolve_binary};
use crate::state::{
    clear_active_render, consume_render_cancelled, is_global_cancel_requested, is_render_cancelled,
    register_active_render, status_manager,
};
use crate::subtitles::{enforce_monotonic_words, TranscriptSegment, WordSegment};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;

/// Lädt bei Bedarf das GGML-Modell für whisper.cpp herunter (mit Live-Fortschritt & Timeout-Schutz).
pub async fn ensure_whisper_model(model_name: &str) -> Result<PathBuf, String> {
    let clean_name = match model_name.trim().to_lowercase().as_str() {
        "tiny" => "tiny",
        "base" => "base",
        "small" => "small",
        "medium" => "medium",
        "large" | "large-v3" => "large-v3",
        "large-v3-turbo" | "turbo" => "large-v3-turbo",
        _ => "small",
    };

    let models_dir = get_models_dir();
    std::fs::create_dir_all(&models_dir).map_err(|e| e.to_string())?;
    let model_path = models_dir.join(format!("ggml-{clean_name}.bin"));

    if let Ok(meta) = std::fs::metadata(&model_path) {
        if meta.len() > 10_000_000 {
            return Ok(model_path);
        }
    }

    let url = format!(
        "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-{clean_name}.bin"
    );
    let tmp_path = models_dir.join(format!("ggml-{clean_name}.bin.tmp"));
    let mgr = status_manager();
    mgr.log(&format!(
        "[Whisper] Lade KI-Sprachmodell ggml-{clean_name}.bin (einmalig)..."
    ));
    mgr.set_progress(11, 0, "Modell-Download", Some("processing"), None);

    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(900))
        .build()
        .map_err(|e| format!("HTTP-Client Fehler: {e}"))?;

    let mut resp = client
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("Whisper-Modell Download fehlgeschlagen ({clean_name}): {e}"))?;

    if !resp.status().is_success() {
        return Err(format!(
            "Whisper-Modell Download HTTP-Fehler {} für {}",
            resp.status(),
            clean_name
        ));
    }

    let total_bytes = resp.content_length().unwrap_or(0);
    let mut downloaded: u64 = 0;
    let mut last_ui_update = Instant::now();
    let started_at = Instant::now();

    let mut file = std::fs::File::create(&tmp_path).map_err(|e| e.to_string())?;
    loop {
        if is_global_cancel_requested() {
            drop(file);
            let _ = std::fs::remove_file(&tmp_path);
            return Err("Whisper-Modell Download abgebrochen.".to_string());
        }

        let chunk_res = tokio::time::timeout(Duration::from_secs(30), resp.chunk()).await;
        let chunk = match chunk_res {
            Ok(Ok(Some(c))) => c,
            Ok(Ok(None)) => break,
            Ok(Err(e)) => {
                drop(file);
                let _ = std::fs::remove_file(&tmp_path);
                return Err(format!("Whisper-Modell Stream-Fehler: {e}"));
            }
            Err(_) => {
                drop(file);
                let _ = std::fs::remove_file(&tmp_path);
                return Err("Whisper-Modell Download Zeitüberschreitung (30s keine Daten).".to_string());
            }
        };

        file.write_all(&chunk).map_err(|e| e.to_string())?;
        downloaded += chunk.len() as u64;

        if last_ui_update.elapsed() >= Duration::from_millis(750) {
            let mb_done = downloaded as f64 / (1024.0 * 1024.0);
            let elapsed_s = started_at.elapsed().as_secs_f64().max(0.2);
            let speed_mb_s = mb_done / elapsed_s;
            if total_bytes > 0 {
                let mb_total = total_bytes as f64 / (1024.0 * 1024.0);
                let dl_pct = ((downloaded as f64 / total_bytes as f64) * 100.0).clamp(0.0, 100.0);
                let ui_pct = 11 + ((dl_pct * 0.14) as i32);
                let rem_mb = (mb_total - mb_done).max(0.0);
                let eta = if speed_mb_s > 0.05 {
                    (rem_mb / speed_mb_s) as i64
                } else {
                    0
                };
                mgr.set_progress(
                    ui_pct,
                    eta,
                    &format!("{mb_done:.0}/{mb_total:.0} MB"),
                    None,
                    None,
                );
            } else {
                mgr.set_progress(14, 0, &format!("{mb_done:.0} MB"), None, None);
            }
            last_ui_update = Instant::now();
        }
    }
    file.flush().map_err(|e| e.to_string())?;
    drop(file);

    if downloaded < 10_000_000 {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(format!(
            "Whisper-Modell Download unvollständig ({downloaded} Bytes)."
        ));
    }

    if model_path.exists() {
        let _ = std::fs::remove_file(&model_path);
    }
    std::fs::rename(&tmp_path, &model_path).map_err(|e| e.to_string())?;
    mgr.log(&format!(
        "[Whisper] Modell ggml-{clean_name}.bin bereit ({:.0} MB).",
        downloaded as f64 / (1024.0 * 1024.0)
    ));
    Ok(model_path)
}

/// Extrahiert 16kHz Mono PCM WAV für whisper-cli.
pub fn extract_wav_16k(video_path: &Path, wav_path: &Path) -> Result<(), String> {
    let ffmpeg = resolve_binary("ffmpeg");
    let mut cmd = Command::new(&ffmpeg);
    cmd.args(["-y", "-i"])
        .arg(video_path)
        .args(["-vn", "-ar", "16000", "-ac", "1", "-c:a", "pcm_s16le"])
        .arg(wav_path)
        .stdout(Stdio::null())
        .stderr(Stdio::piped());

    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let output = cmd
        .output()
        .map_err(|e| format!("FFmpeg Audio-Extraktion fehlgeschlagen: {e}"))?;

    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        return Err(format!("FFmpeg Audio-Extraktion Fehler: {}", err.trim()));
    }
    Ok(())
}

/// Prüft, ob ein alleinstehendes Wort ein reines Sprach-Füllwort (z.B. "äh", "ähm", "uh", "erm") ist.
/// Hinweis: Wörter wie "um" oder "er" werden NICHT gefiltert, da sie im Deutschen reguläre Wörter sind.
pub fn is_filler_word(s: &str) -> bool {
    let clean = s
        .trim()
        .trim_matches(|c: char| ".,!?:;\"'()[]{}*…-".contains(c))
        .to_lowercase();
    matches!(
        clean.as_str(),
        "uh" | "uhh" | "uhhh" | "uhm" | "uhmm" | "umm" | "erm" | "eh" | "äh" | "ähh" | "ähhh" | "ähm" | "öhm" | "hm" | "hmm" | "mhm"
    )
}

/// Prüft, ob ein Wort oder Token ein nicht-verbaler Sound- oder Reaktionseffekt ist (z.B. *lachen*, [Lachen], [laughter], [Musik]).
pub fn is_reaction_or_sound_effect(s: &str) -> bool {
    let trimmed = s.trim();
    if is_filler_word(trimmed) {
        return true;
    }
    let t = trimmed
        .trim_matches(|c: char| c == '*' || c == '[' || c == ']' || c == '(' || c == ')' || c == '{' || c == '}' || c == '.' || c == '!' || c == '?' || c == ',' || c == '"' || c == '\'');
    let lower = t.to_lowercase();
    matches!(
        lower.as_str(),
        "lachen"
            | "gelächter"
            | "gelaechter"
            | "kichern"
            | "gekicher"
            | "schluchzen"
            | "weinen"
            | "husten"
            | "applaus"
            | "beifall"
            | "musik"
            | "music"
            | "blank_audio"
            | "laughter"
            | "laughing"
            | "laughs"
            | "giggle"
            | "giggles"
            | "chuckle"
            | "chuckles"
            | "applause"
            | "cough"
            | "coughing"
            | "sigh"
            | "sighs"
            | "groan"
            | "groans"
            | "gasp"
            | "gasps"
            | "cheering"
            | "screaming"
            | "snicker"
            | "snickering"
            | "clearing throat"
            | "throat clearing"
    )
}

/// Parst die JSON-Ausgabe (`-ojf`) von whisper.cpp in Wort-Segmente.
pub fn parse_whisper_json(json_str: &str) -> Result<Vec<TranscriptSegment>, String> {
    let root: Value = serde_json::from_str(json_str)
        .map_err(|e| format!("Whisper JSON konnte nicht geparst werden: {e}"))?;

    let items = root
        .get("transcription")
        .and_then(|v| v.as_array())
        .ok_or_else(|| "Whisper JSON enthält kein 'transcription'-Feld".to_string())?;

    let mut segments = Vec::new();

    for item in items {
        let seg_text = item
            .get("text")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();

        if seg_text.is_empty()
            || seg_text.eq_ignore_ascii_case("[BLANK_AUDIO]")
            || seg_text.eq_ignore_ascii_case("[MUSIK]")
            || is_reaction_or_sound_effect(&seg_text)
        {
            continue;
        }

        let seg_from_ms = item
            .get("offsets")
            .and_then(|o| o.get("from"))
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        let seg_to_ms = item
            .get("offsets")
            .and_then(|o| o.get("to"))
            .and_then(|v| v.as_f64())
            .unwrap_or(seg_from_ms + 500.0);

        let mut words: Vec<WordSegment> = Vec::new();

        if let Some(tokens) = item.get("tokens").and_then(|t| t.as_array()) {
            for tok in tokens {
                let raw_tok = tok.get("text").and_then(|v| v.as_str()).unwrap_or("");
                let trimmed = raw_tok.trim();
                if trimmed.is_empty()
                    || (trimmed.starts_with("[_") && trimmed.ends_with(']'))
                    || trimmed.starts_with("<|")
                    || is_reaction_or_sound_effect(trimmed)
                {
                    continue;
                }

                let t_from = tok
                    .get("offsets")
                    .and_then(|o| o.get("from"))
                    .and_then(|v| v.as_f64())
                    .unwrap_or(seg_from_ms)
                    / 1000.0;
                let t_to = tok
                    .get("offsets")
                    .and_then(|o| o.get("to"))
                    .and_then(|v| v.as_f64())
                    .unwrap_or(t_from * 1000.0 + 120.0)
                    / 1000.0;
                let prob = tok.get("p").and_then(|v| v.as_f64()).unwrap_or(1.0);

                let starts_new_word = raw_tok.starts_with(' ') || words.is_empty();
                if starts_new_word {
                    words.push(WordSegment {
                        word: trimmed.to_string(),
                        start: t_from,
                        end: t_to.max(t_from + 0.06),
                        probability: prob,
                    });
                } else if let Some(last) = words.last_mut() {
                    last.word.push_str(trimmed);
                    last.end = last.end.max(t_to);
                }
            }
        }

        words.retain(|w| !is_reaction_or_sound_effect(&w.word));

        if words.is_empty() {
            let split_words: Vec<&str> = seg_text
                .split_whitespace()
                .filter(|w| !is_reaction_or_sound_effect(w))
                .collect();
            if split_words.is_empty() {
                continue;
            }
            let count = split_words.len().max(1) as f64;
            let start_s = seg_from_ms / 1000.0;
            let end_s = (seg_to_ms / 1000.0).max(start_s + 0.2);
            let step = (end_s - start_s) / count;
            for (i, w) in split_words.iter().enumerate() {
                let ws = start_s + i as f64 * step;
                let we = (ws + step * 0.92).max(ws + 0.06);
                words.push(WordSegment {
                    word: (*w).to_string(),
                    start: ws,
                    end: we,
                    probability: 1.0,
                });
            }
        }

        if words.is_empty() {
            continue;
        }

        enforce_monotonic_words(&mut words);

        let clean_text = words
            .iter()
            .map(|w| w.word.as_str())
            .collect::<Vec<_>>()
            .join(" ");

        segments.push(TranscriptSegment {
            start: seg_from_ms / 1000.0,
            end: seg_to_ms / 1000.0,
            text: clean_text,
            words,
        });
    }

    Ok(segments)
}

pub fn parse_whisper_progress_pct(line: &str) -> Option<i32> {
    let idx = line.find("progress")?;
    let rest = &line[idx..];
    let eq_idx = rest.find('=')?;
    let after_eq = rest[eq_idx + 1..].trim();
    let num_str = after_eq.split('%').next()?.trim();
    num_str.parse::<i32>().ok().map(|v| v.clamp(0, 100))
}

/// Transkribiert ein Video lokal über `whisper-cli.exe` mit Wort-Zeitstempeln und Live-Fortschritt.
pub async fn transcribe_video_with_id(
    video_path: &Path,
    clip_id: Option<&str>,
) -> Result<Vec<TranscriptSegment>, String> {
    if !video_path.exists() {
        return Err(format!(
            "Video für Transkription nicht gefunden: {}",
            video_path.display()
        ));
    }

    let cfg = load_config();
    let model_name = if cfg.video.whisper_model.trim().is_empty() {
        "small".to_string()
    } else {
        cfg.video.whisper_model.clone()
    };
    let language = cfg
        .video
        .extra
        .get("whisper_language")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("auto")
        .to_string();

    let model_path = ensure_whisper_model(&model_name).await?;
    let whisper_bin = resolve_binary("whisper-cli");
    let threads = std::thread::available_parallelism()
        .map(|n| n.get().clamp(2, 8))
        .unwrap_or(4);

    let cancel_key = clip_id.unwrap_or("__whisper__").to_string();
    let clip_id_owned = clip_id.map(str::to_string);
    let video_path_owned = video_path.to_path_buf();
    let model_name_log = model_name.clone();

    tokio::task::spawn_blocking(move || {
        let mgr = status_manager();
        let stem = video_path_owned
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("clip");
        let work_dir = video_path_owned.parent().unwrap_or_else(|| Path::new("."));
        let wav_path = work_dir.join(format!("temp_whisper_{stem}.wav"));
        let out_prefix = work_dir.join(format!("temp_whisper_{stem}_out"));
        let json_path = PathBuf::from(format!("{}.json", out_prefix.display()));

        mgr.set_progress(15, 12, "Audio", None, clip_id_owned.as_deref());
        extract_wav_16k(&video_path_owned, &wav_path)?;

        mgr.log(&format!(
            "[Whisper] Starte Transkription (Modell: {}, {} Threads, Sprache: {})...",
            model_name_log, threads, language
        ));
        mgr.set_progress(18, 10, "Whisper", None, clip_id_owned.as_deref());

        let mut cmd = Command::new(&whisper_bin);
        cmd.arg("-m")
            .arg(&model_path)
            .arg("-f")
            .arg(&wav_path)
            .args(["-l", &language, "-t", &threads.to_string(), "-pp", "-ojf", "-of"])
            .arg(&out_prefix)
            .stdout(Stdio::null())
            .stderr(Stdio::piped());

        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("whisper-cli Startfehler ({}): {e}", whisper_bin.display()))?;

        register_active_render(&cancel_key, child.id());

        let (tx, rx) = std::sync::mpsc::channel::<String>();
        let stderr_handle = child.stderr.take().map(|stderr| {
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stderr);
                let mut line = String::new();
                let mut full_log = String::new();
                while let Ok(n) = reader.read_line(&mut line) {
                    if n == 0 {
                        break;
                    }
                    let trimmed = line.trim().to_string();
                    if !trimmed.is_empty() {
                        if full_log.len() < 4000 {
                            full_log.push_str(&trimmed);
                            full_log.push('\n');
                        }
                        let _ = tx.send(trimmed);
                    }
                    line.clear();
                }
                full_log
            })
        });

        let started_at = Instant::now();
        let mut last_activity = Instant::now();
        let mut timed_out = false;
        let mut cancelled = false;

        loop {
            if is_render_cancelled(&cancel_key) || is_global_cancel_requested() {
                cancelled = true;
                let _ = child.kill();
                break;
            }

            match rx.recv_timeout(Duration::from_millis(400)) {
                Ok(line) => {
                    last_activity = Instant::now();
                    if let Some(wpct) = parse_whisper_progress_pct(&line) {
                        let ui_pct = 18 + (wpct * 16 / 100);
                        let elapsed = started_at.elapsed().as_secs_f64();
                        let eta = if wpct >= 5 {
                            ((elapsed * (100 - wpct) as f64) / wpct as f64) as i64
                        } else {
                            10
                        };
                        mgr.set_progress(
                            ui_pct,
                            eta,
                            &format!("Whisper {wpct}%"),
                            None,
                            clip_id_owned.as_deref(),
                        );
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    if last_activity.elapsed() > Duration::from_secs(90)
                        || started_at.elapsed() > Duration::from_secs(240)
                    {
                        timed_out = true;
                        let _ = child.kill();
                        break;
                    }
                    if let Ok(Some(_)) = child.try_wait() {
                        break;
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    break;
                }
            }
        }

        let status = child.wait();
        clear_active_render(&cancel_key);
        let _ = consume_render_cancelled(&cancel_key);
        let stderr_log = stderr_handle
            .and_then(|h| h.join().ok())
            .unwrap_or_default();
        let _ = std::fs::remove_file(&wav_path);

        if cancelled {
            let _ = std::fs::remove_file(&json_path);
            return Err("Transkription durch Benutzer abgebrochen.".to_string());
        }
        if timed_out {
            let _ = std::fs::remove_file(&json_path);
            return Err("whisper-cli Zeitüberschreitung (keine Reaktion innerhalb 90s).".to_string());
        }

        let exit_ok = status.as_ref().map(|s| s.success()).unwrap_or(false);
        if !exit_ok {
            let _ = std::fs::remove_file(&json_path);
            let code_info = status
                .ok()
                .and_then(|s| s.code())
                .map(|c| format!("Exit-Code {c}"))
                .unwrap_or_else(|| "Unbekannter Exit-Code".to_string());
            return Err(format!("whisper-cli Fehler ({code_info}): {}", stderr_log.trim()));
        }

        let json_raw = std::fs::read_to_string(&json_path)
            .map_err(|e| format!("Whisper JSON-Ausgabe fehlt: {e}"))?;
        let _ = std::fs::remove_file(&json_path);

        let segs = parse_whisper_json(&json_raw)?;
        mgr.log(&format!(
            "[Whisper] Transkription abgeschlossen ({} Segmente).",
            segs.len()
        ));
        mgr.set_progress(35, 0, "Whisper OK", None, clip_id_owned.as_deref());
        Ok(segs)
    })
    .await
    .map_err(|e| format!("Whisper Task Fehler: {e}"))?
}

/// Transkribiert ein Video lokal über `whisper-cli.exe` mit Wort-Zeitstempeln.
pub async fn transcribe_video(video_path: &Path) -> Result<Vec<TranscriptSegment>, String> {
    transcribe_video_with_id(video_path, None).await
}
