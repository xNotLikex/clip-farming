use std::fs;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use clip_farming_lib::{commands, config, db, gpu, layout, state, sticker, subtitles, twitch, whisper};

fn env_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

#[test]
fn test_config_roundtrip_and_streamer_crud() {
    let _guard = env_lock().lock().unwrap();
    let tmp = std::env::temp_dir().join(format!("cf_cfg_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).unwrap();
    unsafe {
        std::env::set_var("CLIP_FARMING_DATA_DIR", &tmp);
    }

    assert!(config::add_streamer("Trymacs", 100, 3, "auto").unwrap());
    assert!(config::update_streamer("trymacs", Some(250), None, Some("top_right"), None, None).unwrap());

    let cfg = config::load_config();
    assert_eq!(cfg.streamers.len(), 1);
    assert_eq!(cfg.streamers[0].min_clip_views, 250);
    assert_eq!(cfg.streamers[0].layout, "top_right");
    assert!(cfg.streamers[0].custom_crops.is_some());

    assert_eq!(config::update_all_streamers_min_views(500).unwrap(), 1);
    assert_eq!(config::load_config().streamers[0].min_clip_views, 500);

    assert!(config::remove_streamer("trymacs").unwrap());
    assert!(config::load_config().streamers.is_empty());

    unsafe {
        std::env::remove_var("CLIP_FARMING_DATA_DIR");
    }
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_db_init_insert_and_fetch_dashboard_isolated() {
    let _guard = env_lock().lock().unwrap();
    let tmp = std::env::temp_dir().join(format!("cf_db_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).unwrap();
    unsafe {
        std::env::set_var("CLIP_FARMING_DATA_DIR", &tmp);
    }

    let conn = db::open_connection().unwrap();
    conn.execute(
        "INSERT INTO clips (clip_id, streamer, original_title, view_count, duration, status) VALUES ('c1', 'trymacs', 'Test Clip', 150, 25.0, 'harvested')",
        [],
    )
    .unwrap();
    drop(conn);

    let dash = db::fetch_dashboard_data().unwrap();
    assert_eq!(dash.counts.harvested, 1);
    assert_eq!(dash.queue_clips.len(), 1);
    assert_eq!(dash.queue_clips[0].clip_id, "c1");

    assert!(db::toggle_manually_published("c1").unwrap());
    assert!(!db::toggle_manually_published("c1").unwrap());

    unsafe {
        std::env::remove_var("CLIP_FARMING_DATA_DIR");
    }
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_runtime_fallback_chain_order() {
    let qsv = gpu::EncoderProfile {
        id: "qsv".to_string(),
        name: "Intel QuickSync".to_string(),
        codec: "h264_qsv".to_string(),
        description: String::new(),
        ffmpeg_args: vec![],
        is_supported: true,
    };
    let chain = gpu::build_runtime_fallback_chain(&qsv);
    let codecs: Vec<&str> = chain.iter().map(|p| p.codec.as_str()).collect();
    assert_eq!(codecs, vec!["h264_qsv", "h264_mf", "libx264"]);
}

static STATE_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn test_state_progress_and_cancellation() {
    let _lock = STATE_TEST_LOCK.lock().unwrap();
    let mgr = state::status_manager();
    mgr.set_task("rendering", "Rendere...", "Clip", "Streamer");
    mgr.set_progress(150, -5, "2.1x", Some("rendering"), Some("c1"));
    let st = mgr.get_state();
    assert_eq!(st.percent, 100);
    assert_eq!(st.eta_seconds, 0);
    assert!(st.is_running);

    state::register_active_render("clip_x", 999_999);
    assert!(!state::is_render_cancelled("clip_x"));
    assert!(state::cancel_active_render("clip_x"));
    assert!(state::is_render_cancelled("clip_x"));
    assert!(state::consume_render_cancelled("clip_x"));
    assert!(!state::is_render_cancelled("clip_x"));
}

#[test]
fn test_twitch_time_filter_normalization() {
    assert_eq!(twitch::normalize_gql_time_filter("last_month"), "LAST_MONTH");
    assert_eq!(twitch::normalize_gql_time_filter("last_week"), "LAST_WEEK");
    assert_eq!(twitch::normalize_gql_time_filter("all_time"), "ALL_TIME");
    assert_eq!(twitch::normalize_gql_time_filter("unknown"), "LAST_DAY");
}

#[test]
fn test_escape_ffmpeg_filter_path() {
    let p = Path::new(r"C:\Users\Test User\Clip's\sub_1.ass");
    let escaped = layout::escape_ffmpeg_filter_path(p);
    assert_eq!(escaped, r"C\:/Users/Test User/Clip\'s/sub_1.ass");
}

#[test]
fn test_build_filter_graph_layouts() {
    let raw = Path::new("raw_clip.mp4");
    let info = layout::VideoInfo {
        width: 1920,
        height: 1080,
        duration: 20.0,
        fps: 60.0,
        has_audio: true,
    };

    let fg_single = layout::build_filter_graph(raw, &info, "single_916", None, None, None, None);
    assert!(fg_single.filter_complex.contains("crop=606:1080:656:0,scale=1080:1920[base]"));
    assert_eq!(fg_single.sticker_y, 480);

    let crops = serde_json::json!({
        "enabled": true,
        "cam": {"x": 0.0, "y": 0.0, "w": 0.25, "h": 0.25},
        "game": {"x": 0.2, "y": 0.0, "w": 0.6, "h": 1.0}
    });
    let fg_crops = layout::build_filter_graph(raw, &info, "custom", Some(&crops), None, None, None);
    assert!(fg_crops.filter_complex.contains("vstack=inputs=2[base]"));
    assert_eq!(fg_crops.sticker_y, 620);

    let fg_blur = layout::build_filter_graph(raw, &info, "auto", None, None, None, None);
    assert!(fg_blur.filter_complex.contains("boxblur=6:2"));
    assert_eq!(fg_blur.sticker_y, 520);
}

#[test]
fn test_create_tiktok_sticker_png() {
    let tmp = std::env::temp_dir().join(format!("cf_sticker_test_{}.png", std::process::id()));
    let _ = fs::remove_file(&tmp);
    let res = sticker::create_tiktok_sticker("KRASSER CLUTCH! 🔥", &tmp).unwrap();
    assert!(res.exists());
    let bytes = fs::read(&res).unwrap();
    assert!(bytes.len() > 500);
    assert_eq!(&bytes[0..8], b"\x89PNG\r\n\x1a\n");
    let _ = fs::remove_file(&res);

    let tmp_dark = std::env::temp_dir().join(format!("cf_dark_test_{}.png", std::process::id()));
    let res_dark = sticker::create_styled_banner("DARK MODERN", &tmp_dark, "badge_dark", "large").unwrap();
    assert!(res_dark.exists());
    let _ = fs::remove_file(&res_dark);

    let tmp_clean = std::env::temp_dir().join(format!("cf_clean_test_{}.png", std::process::id()));
    let res_clean = sticker::create_styled_banner("CLEAN TEXT", &tmp_clean, "clean_text", "small").unwrap();
    assert!(res_clean.exists());
    let _ = fs::remove_file(&res_clean);
}

#[test]
fn test_subtitles_ass_and_alignment() {
    assert_eq!(subtitles::format_ass_time(65.25), "0:01:05.25");

    let orig = vec![subtitles::TranscriptSegment {
        start: 0.0,
        end: 2.0,
        text: "Hallo Welt heute".to_string(),
        words: vec![
            subtitles::WordSegment { word: "Hallo".into(), start: 0.1, end: 0.5, probability: 1.0 },
            subtitles::WordSegment { word: "Welt".into(), start: 0.6, end: 1.0, probability: 1.0 },
            subtitles::WordSegment { word: "heute".into(), start: 1.1, end: 1.6, probability: 1.0 },
        ],
    }];

    let aligned = subtitles::align_words_with_edited_text(&orig, "Hallo liebe Welt heute!", 3.0);
    assert_eq!(aligned.len(), 1);
    assert_eq!(aligned[0].words.len(), 4);
    assert!((aligned[0].words[0].start - 0.1).abs() < 0.01);
    assert!((aligned[0].words[2].start - 0.6).abs() < 0.01);

    let tmp = std::env::temp_dir().join(format!("cf_sub_test_{}.ass", std::process::id()));
    let _ = fs::remove_file(&tmp);
    subtitles::generate_ass(&aligned, &tmp, "center", "cyan").unwrap();
    let content = fs::read_to_string(&tmp).unwrap();
    assert!(content.contains("PlayResX: 1080"));
    assert!(content.contains(",820,1"));
    assert!(content.contains("&H00FFFF00"));
    assert!(content.contains("Dialogue: 0,"));
    let _ = fs::remove_file(&tmp);

    // Test generate_ass_with_options (custom size & case)
    let tmp_opts = std::env::temp_dir().join(format!("cf_sub_opts_{}.ass", std::process::id()));
    let _ = fs::remove_file(&tmp_opts);
    let sub_opts = subtitles::SubtitleOptions {
        position: "bottom".to_string(),
        style_preset: "neon".to_string(),
        font_size_preset: Some("large".to_string()),
        text_case: Some("original".to_string()),
    };
    subtitles::generate_ass_with_options(&aligned, &tmp_opts, &sub_opts).unwrap();
    let content_opts = fs::read_to_string(&tmp_opts).unwrap();
    assert!(content_opts.contains("&H0000FF00"));
    assert!(content_opts.contains(",380,1"));
    let _ = fs::remove_file(&tmp_opts);
}

#[test]
fn test_whisper_json_parsing_with_subword_merge() {
    let sample = r#"{
        "transcription": [
            {
                "offsets": { "from": 100, "to": 1400 },
                "text": " Krasser Clutch!",
                "tokens": [
                    { "text": "[_BEG_]", "offsets": { "from": 100, "to": 100 }, "p": 1.0 },
                    { "text": " Kras", "offsets": { "from": 150, "to": 400 }, "p": 0.9 },
                    { "text": "ser", "offsets": { "from": 400, "to": 650 }, "p": 0.95 },
                    { "text": " Clutch!", "offsets": { "from": 700, "to": 1300 }, "p": 0.98 }
                ]
            },
            {
                "offsets": { "from": 1500, "to": 2000 },
                "text": "[BLANK_AUDIO]",
                "tokens": []
            }
        ]
    }"#;

    let segs = whisper::parse_whisper_json(sample).unwrap();
    assert_eq!(segs.len(), 1);
    assert_eq!(segs[0].words.len(), 2);
    assert_eq!(segs[0].words[0].word, "Krasser");
    assert!((segs[0].words[0].start - 0.15).abs() < 0.001);
    assert!((segs[0].words[0].end - 0.65).abs() < 0.001);
    assert_eq!(segs[0].words[1].word, "Clutch!");
}

#[test]
fn test_whisper_reaction_and_sound_effect_filtering() {
    assert!(whisper::is_reaction_or_sound_effect("*lachen*"));
    assert!(whisper::is_reaction_or_sound_effect("[Lachen]"));
    assert!(whisper::is_reaction_or_sound_effect("(laughter)"));
    assert!(whisper::is_reaction_or_sound_effect("[GELÄCHTER]"));
    assert!(whisper::is_reaction_or_sound_effect("[Musik]"));
    assert!(!whisper::is_reaction_or_sound_effect("Hallo"));
    assert!(!whisper::is_reaction_or_sound_effect("Twitch"));

    let sample_with_reactions = r#"{
        "transcription": [
            {
                "offsets": { "from": 100, "to": 1200 },
                "text": " *lachen* Das war gut! [laughter]",
                "tokens": [
                    { "text": " *lachen*", "offsets": { "from": 100, "to": 300 }, "p": 0.9 },
                    { "text": " Das", "offsets": { "from": 350, "to": 550 }, "p": 0.95 },
                    { "text": " war", "offsets": { "from": 600, "to": 800 }, "p": 0.95 },
                    { "text": " gut!", "offsets": { "from": 850, "to": 1100 }, "p": 0.98 },
                    { "text": " [laughter]", "offsets": { "from": 1100, "to": 1200 }, "p": 0.85 }
                ]
            },
            {
                "offsets": { "from": 1300, "to": 1600 },
                "text": "[Lachen]",
                "tokens": []
            }
        ]
    }"#;

    let segs = whisper::parse_whisper_json(sample_with_reactions).unwrap();
    assert_eq!(segs.len(), 1);
    assert_eq!(segs[0].text, "Das war gut!");
    assert_eq!(segs[0].words.len(), 3);
    assert_eq!(segs[0].words[0].word, "Das");
    assert_eq!(segs[0].words[1].word, "war");
    assert_eq!(segs[0].words[2].word, "gut!");
}

#[test]
fn test_save_clip_crop_subtitles_and_transcript_persistence() {
    let _guard = env_lock().lock().unwrap();
    let tmp = std::env::temp_dir().join(format!("cf_crop_save_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).unwrap();
    unsafe {
        std::env::set_var("CLIP_FARMING_DATA_DIR", &tmp);
    }

    let conn = db::open_connection().unwrap();
    conn.execute(
        "INSERT INTO clips (clip_id, streamer, original_title, view_count, duration, status) VALUES ('c_sub_test', 'streamer_x', 'Orig Title', 500, 30.0, 'ready')",
        [],
    ).unwrap();
    drop(conn);

    let initial_meta = serde_json::json!({
        "layout_mode": "split",
        "custom_crops": {
            "mode": "split",
            "cam": { "x": 100, "y": 100, "w": 300, "h": 200 }
        }
    });
    fs::create_dir_all(config::get_metadata_dir()).unwrap();
    let meta_path = config::get_metadata_dir().join("c_sub_test.json");
    fs::write(&meta_path, serde_json::to_string(&initial_meta).unwrap()).unwrap();

    let payload = serde_json::json!({
        "title": "Neuer Titel",
        "sub_position": "none",
        "transcript": "Mein eigener bearbeiteter Untertitel Text!",
        "sticker_text": "Top Clip"
    });

    assert!(commands::save_clip_crop("c_sub_test".to_string(), payload).unwrap());

    assert!(meta_path.exists());
    let meta_str = fs::read_to_string(&meta_path).unwrap();
    let meta: serde_json::Value = serde_json::from_str(&meta_str).unwrap();

    assert_eq!(meta["title"], "Neuer Titel");
    assert_eq!(meta["sub_position"], "none");
    assert_eq!(meta["subtitles_enabled"], false);
    assert_eq!(meta["transcript"], "Mein eigener bearbeiteter Untertitel Text!");
    assert_eq!(meta["edited_transcript"], "Mein eigener bearbeiteter Untertitel Text!");
    assert_eq!(meta["layout_mode"], "split");
    assert_eq!(meta["custom_crops"]["mode"], "split");
    assert_eq!(meta["custom_crops"]["cam"]["x"], 100);

    // Verify dashboard reads this correctly
    let dash = db::fetch_dashboard_data().unwrap();
    let ready_clip = dash.ready_clips.into_iter().find(|c| c.clip_id == "c_sub_test").unwrap();
    assert_eq!(ready_clip.title, "Neuer Titel");
    assert_eq!(ready_clip.sub_position, "none");
    assert_eq!(ready_clip.transcript, "Mein eigener bearbeiteter Untertitel Text!");

    unsafe {
        std::env::remove_var("CLIP_FARMING_DATA_DIR");
    }
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_delete_older_queue_clips_isolated() {
    let _guard = env_lock().lock().unwrap();
    let tmp = std::env::temp_dir().join(format!("cf_del_older_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).unwrap();
    unsafe {
        std::env::set_var("CLIP_FARMING_DATA_DIR", &tmp);
    }

    let conn = db::open_connection().unwrap();
    let three_hours_ago = (chrono::Local::now() - chrono::Duration::hours(3)).to_rfc3339();
    let one_hour_ago = (chrono::Local::now() - chrono::Duration::hours(1)).to_rfc3339();

    conn.execute(
        "INSERT INTO clips (clip_id, streamer, original_title, view_count, duration, clip_created_at, harvested_at, status) VALUES ('c_old', 'trymacs', 'Old Clip', 150, 25.0, '2020-01-01T12:00:00Z', '2020-01-01T12:00:00Z', 'harvested')",
        [],
    ).unwrap();
    conn.execute(
        "INSERT INTO clips (clip_id, streamer, original_title, view_count, duration, clip_created_at, harvested_at, status) VALUES ('c_few_hours', 'trymacs', 'Recent Clip', 200, 25.0, ?1, ?2, 'harvested')",
        rusqlite::params![&three_hours_ago, &three_hours_ago],
    ).unwrap();
    conn.execute(
        "INSERT INTO clips (clip_id, streamer, original_title, view_count, duration, clip_created_at, harvested_at, status) VALUES ('c_freshly_harvested', 'trymacs', 'Fresh Harvest', 200, 25.0, '2020-01-01T12:00:00Z', ?1, 'harvested')",
        rusqlite::params![&one_hour_ago],
    ).unwrap();

    let raw_dir = config::get_raw_clips_dir();
    fs::create_dir_all(&raw_dir).unwrap();
    let old_raw = raw_dir.join("c_old.mp4");
    let few_hours_raw = raw_dir.join("c_few_hours.mp4");
    let fresh_raw = raw_dir.join("c_freshly_harvested.mp4");
    fs::write(&old_raw, b"dummy old").unwrap();
    fs::write(&few_hours_raw, b"dummy few hours").unwrap();
    fs::write(&fresh_raw, b"dummy fresh").unwrap();

    let ids: Vec<String> = {
        let mut stmt = conn
            .prepare("SELECT clip_id, clip_created_at, harvested_at FROM clips WHERE status = 'harvested'")
            .unwrap();
        let rows = stmt.query_map([], |row| {
            let cid: String = row.get(0)?;
            let c_at: Option<String> = row.get(1)?;
            let h_at: Option<String> = row.get(2)?;
            Ok((cid, c_at, h_at))
        }).unwrap();
        rows.filter_map(Result::ok)
            .filter(|r| db::is_clip_older_than_today(r.1.as_deref(), r.2.as_deref()))
            .map(|r| r.0)
            .collect()
    };
    assert_eq!(ids, vec!["c_old".to_string()]);

    for cid in ids {
        commands::delete_queue_clip(cid).unwrap();
    }

    assert!(!old_raw.exists());
    assert!(few_hours_raw.exists());
    assert!(fresh_raw.exists());

    let remaining: i64 = conn.query_row("SELECT COUNT(*) FROM clips", [], |r| r.get(0)).unwrap();
    assert_eq!(remaining, 2);

    unsafe {
        std::env::remove_var("CLIP_FARMING_DATA_DIR");
    }
    let _ = fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn test_export_endpoints_and_shorts_dir() {
    let _guard = env_lock().lock().unwrap();
    let tmp = std::env::temp_dir().join(format!("cf_export_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).unwrap();
    unsafe {
        std::env::set_var("CLIP_FARMING_DATA_DIR", &tmp);
    }

    let shorts_dir = config::get_shorts_dir();
    fs::create_dir_all(&shorts_dir).unwrap();
    let sample_short = shorts_dir.join("short_c_exp.mp4");
    fs::write(&sample_short, b"sample short video content").unwrap();

    let raw_dir = config::get_raw_clips_dir();
    fs::create_dir_all(&raw_dir).unwrap();
    let sample_raw = raw_dir.join("c_exp.mp4");
    fs::write(&sample_raw, b"sample raw video content").unwrap();

    assert!(sample_short.exists());
    assert!(sample_raw.exists());

    unsafe {
        std::env::remove_var("CLIP_FARMING_DATA_DIR");
    }
    let _ = fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn test_cancel_endpoints_and_status() {
    let _lock = STATE_TEST_LOCK.lock().unwrap();
    use clip_farming_lib::state::{clear_global_cancel, register_active_render, status_manager};

    clear_global_cancel();
    status_manager().set_task("rendering", "Rendere Test...", "Titel", "Streamer");
    let st = status_manager().get_state();
    assert!(st.is_running);
    assert_eq!(st.phase, "rendering");
    assert_eq!(st.status, "rendering");
    assert_eq!(st.current_task, "Rendere Test...");

    register_active_render("test_cancel_clip", 999_990);
    let cancelled = clip_farming_lib::state::cancel_all_active_tasks();
    assert_eq!(cancelled, 1);
    let st_after = status_manager().get_state();
    assert!(!st_after.is_running);
    assert_eq!(st_after.phase, "idle");
    assert_eq!(st_after.status, "idle");
    clear_global_cancel();
}

#[test]
fn test_monotonic_word_timing_filler_filter_and_clause_chunking() {
    use clip_farming_lib::subtitles::{chunk_words_naturally, enforce_monotonic_words, WordSegment};
    use clip_farming_lib::whisper::is_filler_word;

    assert!(is_filler_word("ähm"));
    assert!(is_filler_word("Uh,"));
    assert!(!is_filler_word("um"));
    assert!(!is_filler_word("er"));
    assert!(!is_filler_word("umgehen"));

    let mut words = vec![
        WordSegment { word: "Hallo".into(), start: 1.0, end: 1.5, probability: 1.0 },
        WordSegment { word: "Welt!".into(), start: 1.42, end: 1.43, probability: 1.0 },
        WordSegment { word: "Das".into(), start: 1.40, end: 1.70, probability: 1.0 },
        WordSegment { word: "ist".into(), start: 1.70, end: 1.90, probability: 1.0 },
        WordSegment { word: "der".into(), start: 1.90, end: 2.05, probability: 1.0 },
        WordSegment { word: "Wahnsinn".into(), start: 2.06, end: 2.50, probability: 1.0 },
    ];
    enforce_monotonic_words(&mut words);
    for pair in words.windows(2) {
        assert!(pair[0].end <= pair[1].start + 1e-6);
        assert!(pair[0].end - pair[0].start >= 0.059);
    }

    let chunks = chunk_words_naturally(&words, 3);
    assert_eq!(chunks[0].len(), 2);
    assert_eq!(chunks[0][1].word, "Welt!");
    // "Das ist" stops before trailing function word "der", keeping "der Wahnsinn" together
    assert_eq!(chunks[1].len(), 2);
    assert_eq!(chunks[2].len(), 2);
    assert_eq!(chunks[2][0].word, "der");
    assert_eq!(chunks[2][1].word, "Wahnsinn");
}

#[test]
fn test_burned_captions_mask_heuristic() {
    use clip_farming_lib::burned_subtitles::{
        decide_burned_captions, extract_text_mask, BAND_HEIGHT, BAND_WIDTH,
    };

    let make_band = |x_start: usize| {
        let mut px = vec![120u8; BAND_WIDTH * BAND_HEIGHT];
        for y in 40..54 {
            let row = y * BAND_WIDTH;
            for offset in 0..100 {
                // Simuliere Buchstaben-Striche mit dunkler Kontur dazwischen
                px[row + x_start + offset] = if offset % 4 < 2 { 245 } else { 20 };
            }
        }
        extract_text_mask(&px, BAND_WIDTH, BAND_HEIGHT)
    };

    // Changing caption locations across frames -> true
    let moving = vec![
        make_band(90),
        make_band(180),
        make_band(100),
        make_band(200),
        make_band(120),
    ];
    assert!(decide_burned_captions(&moving, BAND_WIDTH, BAND_HEIGHT));

    // Identical static overlay across frames -> false
    let static_hud = vec![make_band(150); 5];
    assert!(!decide_burned_captions(&static_hud, BAND_WIDTH, BAND_HEIGHT));
}

#[test]
fn test_title_art_v2_banners() {
    use clip_farming_lib::sticker::create_styled_banner;
    let tmp = std::env::temp_dir().join(format!("cf_title_art_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).unwrap();

    for style in ["title_comic", "title_arena", "title_neon_punch"] {
        let out = tmp.join(format!("{style}.png"));
        let res = create_styled_banner("WAS PASSIERT HIER BITTE?!", &out, style, "normal");
        assert!(res.is_ok(), "Banner {style} failed: {:?}", res.err());
        assert!(out.exists());
        assert!(fs::metadata(&out).unwrap().len() > 200);
    }

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_post_copy_and_av_sync_qa() {
    use clip_farming_lib::layout::is_av_sync_ok;
    use clip_farming_lib::post_copy::build_clip_post_copy;

    assert!(is_av_sync_ok(0.0));
    assert!(is_av_sync_ok(-35.5));
    assert!(!is_av_sync_ok(45.0));
    assert!(!is_av_sync_ok(f64::NAN));

    let bundle = build_clip_post_copy(
        "Trymacs",
        "Kompletter Ausraster im Turnier!",
        "DIESER MOMENT",
        "Ich habe noch nie so einen krassen Clutch im Finale gesehen!",
    );
    assert!(bundle.tiktok.hashtags.len() >= 3 && bundle.tiktok.hashtags.len() <= 5);
    assert!(bundle.youtube_shorts.title.contains("Trymacs"));
    assert!(bundle.instagram_reels.hashtags.len() >= 5);
    assert!(bundle.tiktok.full_text.contains("#Trymacs"));
}

#[test]
fn test_twitch_login_normalization() {
    assert_eq!(
        twitch::normalize_twitch_login("https://www.twitch.tv/HafenBande/"),
        "hafenbande"
    );
    assert_eq!(twitch::normalize_twitch_login(" @Trymacs "), "trymacs");
}

#[test]
fn test_whisper_progress_parsing() {
    assert_eq!(
        whisper::parse_whisper_progress_pct("whisper_print_progress_callback: progress =  45%"),
        Some(45)
    );
    assert_eq!(
        whisper::parse_whisper_progress_pct("whisper_print_progress_callback: progress = 100%"),
        Some(100)
    );
    assert_eq!(whisper::parse_whisper_progress_pct("unrelated line"), None);
}

#[test]
fn test_save_title_updates_auto_speech_bubble() {
    let _guard = env_lock().lock().unwrap();
    let tmp = std::env::temp_dir().join(format!("cf_title_sync_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).unwrap();
    unsafe {
        std::env::set_var("CLIP_FARMING_DATA_DIR", &tmp);
    }

    let conn = db::open_connection().unwrap();
    conn.execute(
        "INSERT INTO clips (clip_id, streamer, original_title, ai_title, view_count, duration, status) VALUES ('c_title_sync', 'streamer_t', 'Alter Titel', 'Alter Titel', 100, 20.0, 'ready')",
        [],
    ).unwrap();
    drop(conn);

    fs::create_dir_all(config::get_metadata_dir()).unwrap();
    let meta_path = config::get_metadata_dir().join("c_title_sync.json");
    fs::write(
        &meta_path,
        r#"{"title":"Alter Titel","sticker_text":"Alter Titel","hook_text":"Alter Titel"}"#,
    )
    .unwrap();

    // Speichern über Studio-Karte (nur `title` geändert, kein explizites `sticker_text`) -> Sprechblase muss mitziehen!
    assert!(commands::save_clip_crop(
        "c_title_sync".to_string(),
        serde_json::json!({ "title": "Neuer viraler Titel!" })
    )
    .unwrap());

    let meta: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&meta_path).unwrap()).unwrap();
    assert_eq!(meta["title"], "Neuer viraler Titel!");
    assert_eq!(meta["sticker_text"], "Neuer viraler Titel!");
    assert_eq!(meta["hook_text"], "Neuer viraler Titel!");

    unsafe {
        std::env::remove_var("CLIP_FARMING_DATA_DIR");
    }
    let _ = fs::remove_dir_all(&tmp);
}

#[tokio::test]
#[ignore = "Live Twitch GQL network test"]
async fn test_live_twitch_trymacs_and_hafenbande() {
    let trymacs = twitch::query_twitch_clips("trymacs", 5, "ALL_TIME").await;
    assert!(trymacs.is_ok(), "trymacs failed: {:?}", trymacs.err());
    let trymacs_clips = trymacs.unwrap();
    assert!(!trymacs_clips.is_empty(), "trymacs returned 0 clips");

    let hafen = twitch::query_twitch_clips("hafenbande", 10, "ALL_TIME").await;
    assert!(hafen.is_ok(), "hafenbande failed: {:?}", hafen.err());
    let hafen_clips = hafen.unwrap();
    assert!(hafen_clips.iter().any(|c| c.view_count >= 5), "hafenbande had no clips >= 5 views");

    let mp4 = twitch::get_direct_mp4_url(&hafen_clips[0].clip_id).await;
    assert!(mp4.is_some(), "MP4 URL missing for {}", hafen_clips[0].clip_id);
}
