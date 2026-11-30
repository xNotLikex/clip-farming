use serde::Serialize;
use std::collections::HashSet;

#[derive(Debug, Clone, Serialize)]
pub struct PlatformPostCopy {
    pub platform: String,
    pub title: String,
    pub description: String,
    pub hashtags: Vec<String>,
    pub full_text: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ClipPostCopyBundle {
    pub tiktok: PlatformPostCopy,
    pub youtube_shorts: PlatformPostCopy,
    pub instagram_reels: PlatformPostCopy,
}

struct PostRules {
    platform: &'static str,
    title_max: usize,
    desc_max: usize,
    min_tags: usize,
    max_tags: usize,
}

const TIKTOK_RULES: PostRules = PostRules {
    platform: "tiktok",
    title_max: 100,
    desc_max: 300,
    min_tags: 3,
    max_tags: 5,
};

const SHORTS_RULES: PostRules = PostRules {
    platform: "youtube_shorts",
    title_max: 100,
    desc_max: 300,
    min_tags: 3,
    max_tags: 5,
};

const REELS_RULES: PostRules = PostRules {
    platform: "instagram_reels",
    title_max: 100,
    desc_max: 400,
    min_tags: 5,
    max_tags: 8,
};

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let trimmed = s.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    let mut out: String = trimmed.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn sanitize_hashtag(raw: &str) -> String {
    let alnum: String = raw
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == '_')
        .collect();
    alnum.chars().take(20).collect()
}

fn is_stopword(w: &str) -> bool {
    matches!(
        w,
        "der" | "die" | "das" | "den" | "dem" | "des" | "ein" | "eine" | "einen" | "einem" | "einer"
            | "und" | "oder" | "aber" | "auch" | "noch" | "nur" | "schon" | "mal" | "hier" | "dort"
            | "was" | "wie" | "war" | "ist" | "sind" | "hat" | "hab" | "habe" | "mit" | "auf" | "für"
            | "von" | "aus" | "bei" | "nach" | "über" | "unter" | "nicht" | "kein" | "keine"
            | "the" | "and" | "for" | "that" | "this" | "with" | "from" | "what" | "when" | "you"
            | "ich" | "du" | "wir" | "ihr" | "man" | "sich" | "dass" | "weil" | "wenn" | "dann"
    )
}

fn push_tag(
    tags: &mut Vec<String>,
    seen: &mut HashSet<String>,
    candidate: &str,
    max_tags: usize,
) {
    if tags.len() >= max_tags {
        return;
    }
    let cleaned = sanitize_hashtag(candidate);
    if cleaned.chars().count() < 2 {
        return;
    }
    let key = cleaned.to_lowercase();
    if seen.insert(key) {
        tags.push(format!("#{cleaned}"));
    }
}

fn build_hashtags(streamer: &str, title: &str, transcript: &str, rules: &PostRules) -> Vec<String> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut tags: Vec<String> = Vec::new();

    push_tag(&mut tags, &mut seen, streamer, rules.max_tags);

    for word in title.split_whitespace().chain(transcript.split_whitespace()) {
        if tags.len() >= rules.max_tags.saturating_sub(2) {
            break;
        }
        let clean = sanitize_hashtag(word);
        let lower = clean.to_lowercase();
        if clean.chars().count() >= 4 && !is_stopword(&lower) {
            push_tag(&mut tags, &mut seen, &clean, rules.max_tags);
        }
    }

    let defaults: &[&str] = match rules.platform {
        "tiktok" => &["twitchclips", "gaming", "twitchde", "fyp", "viral"],
        "youtube_shorts" => &["shorts", "twitch", "gaming", "clips", "highlights"],
        _ => &["reels", "twitch", "gaming", "clips", "gamer", "streamhighlights", "viral"],
    };
    for &d in defaults {
        if tags.len() >= rules.max_tags && tags.len() >= rules.min_tags {
            break;
        }
        push_tag(&mut tags, &mut seen, d, rules.max_tags);
    }

    tags
}

fn format_for_platform(
    streamer: &str,
    title: &str,
    hook: &str,
    transcript: &str,
    rules: &PostRules,
) -> PlatformPostCopy {
    let base_hook = if !hook.trim().is_empty() {
        hook.trim()
    } else if !title.trim().is_empty() {
        title.trim()
    } else {
        streamer
    };

    let clean_title = match rules.platform {
        "youtube_shorts" => truncate_chars(&format!("{base_hook} ({streamer}) #shorts"), rules.title_max),
        _ => truncate_chars(base_hook, rules.title_max),
    };

    let excerpt = if transcript.trim().is_empty() {
        String::new()
    } else {
        let short_tr: String = transcript
            .split_whitespace()
            .take(16)
            .collect::<Vec<_>>()
            .join(" ");
        format!("\n„{short_tr}…“")
    };

    let raw_desc = match rules.platform {
        "tiktok" => format!("{base_hook} — @{streamer} auf Twitch! Was sagt ihr dazu?{excerpt}"),
        "youtube_shorts" => format!("Clip von {streamer} (Twitch): {base_hook}{excerpt}"),
        _ => format!("{base_hook}\n\nClip von {streamer} auf Twitch!{excerpt}"),
    };
    let description = truncate_chars(&raw_desc, rules.desc_max);
    let hashtags = build_hashtags(streamer, title, transcript, rules);
    let tag_line = hashtags.join(" ");

    let full_text = match rules.platform {
        "youtube_shorts" => format!("{clean_title}\n\n{description}\n\n{tag_line}"),
        _ => format!("{description}\n\n{tag_line}"),
    };

    PlatformPostCopy {
        platform: rules.platform.to_string(),
        title: clean_title,
        description,
        hashtags,
        full_text,
    }
}

/// Erzeugt plattformspezifische Titel, Beschreibungen und Hashtags nach Plattform-Limits.
pub fn build_clip_post_copy(
    streamer: &str,
    title: &str,
    hook: &str,
    transcript: &str,
) -> ClipPostCopyBundle {
    ClipPostCopyBundle {
        tiktok: format_for_platform(streamer, title, hook, transcript, &TIKTOK_RULES),
        youtube_shorts: format_for_platform(streamer, title, hook, transcript, &SHORTS_RULES),
        instagram_reels: format_for_platform(streamer, title, hook, transcript, &REELS_RULES),
    }
}
