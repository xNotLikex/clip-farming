use ab_glyph::{Font, FontRef, PxScale, ScaleFont};
use image::{Rgba, RgbaImage};
use std::fs;
use std::path::{Path, PathBuf};

fn load_system_font() -> Result<Vec<u8>, String> {
    let candidates = [
        "C:/Windows/Fonts/ariblk.ttf",
        "C:/Windows/Fonts/arialbd.ttf",
        "C:/Windows/Fonts/segoeuib.ttf",
        "C:/Windows/Fonts/arial.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
    ];
    for p in candidates {
        if Path::new(p).exists() {
            if let Ok(bytes) = fs::read(p) {
                return Ok(bytes);
            }
        }
    }
    Err("Keine System-Schriftart für Sticker gefunden.".to_string())
}

fn measure_text_width(font: &FontRef<'_>, scale: PxScale, text: &str) -> f32 {
    let scaled = font.as_scaled(scale);
    let mut width = 0.0f32;
    let mut prev = None;
    for ch in text.chars() {
        let id = font.glyph_id(ch);
        if let Some(p) = prev {
            width += scaled.kern(p, id);
        }
        width += scaled.h_advance(id);
        prev = Some(id);
    }
    width
}

fn draw_text(
    img: &mut RgbaImage,
    font: &FontRef<'_>,
    scale: PxScale,
    start_x: f32,
    baseline_y: f32,
    text: &str,
    color: Rgba<u8>,
) {
    let scaled = font.as_scaled(scale);
    let mut cursor_x = start_x;
    let mut prev = None;
    let img_w = img.width() as i32;
    let img_h = img.height() as i32;

    for ch in text.chars() {
        let id = font.glyph_id(ch);
        if let Some(p) = prev {
            cursor_x += scaled.kern(p, id);
        }
        let glyph = id.with_scale_and_position(scale, ab_glyph::point(cursor_x, baseline_y));
        if let Some(outlined) = font.outline_glyph(glyph) {
            let bounds = outlined.px_bounds();
            outlined.draw(|gx, gy, coverage| {
                let px = bounds.min.x as i32 + gx as i32;
                let py = bounds.min.y as i32 + gy as i32;
                if px >= 0 && px < img_w && py >= 0 && py < img_h && coverage > 0.01 {
                    let dst = img.get_pixel_mut(px as u32, py as u32);
                    let a = coverage.clamp(0.0, 1.0);
                    let inv = 1.0 - a;
                    dst[0] = (color[0] as f32 * a + dst[0] as f32 * inv) as u8;
                    dst[1] = (color[1] as f32 * a + dst[1] as f32 * inv) as u8;
                    dst[2] = (color[2] as f32 * a + dst[2] as f32 * inv) as u8;
                    dst[3] = ((color[3] as f32 * a).max(dst[3] as f32)) as u8;
                }
            });
        }
        cursor_x += scaled.h_advance(id);
        prev = Some(id);
    }
}

fn fill_rounded_rect(img: &mut RgbaImage, w: u32, h: u32, radius: i32, color: Rgba<u8>) {
    let r = radius.min(w as i32 / 2).min(h as i32 / 2);
    let r_sq = (r * r) as f32;
    for y in 0..h as i32 {
        for x in 0..w as i32 {
            let inside = if x < r && y < r {
                let dx = (r - 1 - x) as f32;
                let dy = (r - 1 - y) as f32;
                dx * dx + dy * dy <= r_sq
            } else if x >= w as i32 - r && y < r {
                let dx = (x - (w as i32 - r)) as f32;
                let dy = (r - 1 - y) as f32;
                dx * dx + dy * dy <= r_sq
            } else if x < r && y >= h as i32 - r {
                let dx = (r - 1 - x) as f32;
                let dy = (y - (h as i32 - r)) as f32;
                dx * dx + dy * dy <= r_sq
            } else if x >= w as i32 - r && y >= h as i32 - r {
                let dx = (x - (w as i32 - r)) as f32;
                let dy = (y - (h as i32 - r)) as f32;
                dx * dx + dy * dy <= r_sq
            } else {
                true
            };
            if inside {
                img.put_pixel(x as u32, y as u32, color);
            }
        }
    }
}

fn fill_rounded_rect_border(img: &mut RgbaImage, w: u32, h: u32, radius: i32, color: Rgba<u8>, thickness: i32) {
    let r = radius.min(w as i32 / 2).min(h as i32 / 2);
    let r_outer_sq = (r * r) as f32;
    let r_inner = (r - thickness).max(0);
    let r_inner_sq = (r_inner * r_inner) as f32;

    for y in 0..h as i32 {
        for x in 0..w as i32 {
            let is_edge = x < thickness || x >= w as i32 - thickness || y < thickness || y >= h as i32 - thickness;
            let in_corner = if x < r && y < r {
                let dx = (r - 1 - x) as f32;
                let dy = (r - 1 - y) as f32;
                let d = dx * dx + dy * dy;
                d <= r_outer_sq && d >= r_inner_sq
            } else if x >= w as i32 - r && y < r {
                let dx = (x - (w as i32 - r)) as f32;
                let dy = (r - 1 - y) as f32;
                let d = dx * dx + dy * dy;
                d <= r_outer_sq && d >= r_inner_sq
            } else if x < r && y >= h as i32 - r {
                let dx = (r - 1 - x) as f32;
                let dy = (y - (h as i32 - r)) as f32;
                let d = dx * dx + dy * dy;
                d <= r_outer_sq && d >= r_inner_sq
            } else if x >= w as i32 - r && y >= h as i32 - r {
                let dx = (x - (w as i32 - r)) as f32;
                let dy = (y - (h as i32 - r)) as f32;
                let d = dx * dx + dy * dy;
                d <= r_outer_sq && d >= r_inner_sq
            } else {
                false
            };

            let in_straight_border = is_edge && !(
                (x < r && y < r) || (x >= w as i32 - r && y < r) ||
                (x < r && y >= h as i32 - r) || (x >= w as i32 - r && y >= h as i32 - r)
            );

            if in_corner || in_straight_border {
                img.put_pixel(x as u32, y as u32, color);
            }
        }
    }
}

fn draw_text_outlined(
    img: &mut RgbaImage,
    font: &FontRef<'_>,
    scale: PxScale,
    start_x: f32,
    baseline_y: f32,
    text: &str,
    fill_color: Rgba<u8>,
    outline_color: Rgba<u8>,
    outline_px: i32,
) {
    if outline_px > 0 {
        let r = outline_px as f32;
        for (dx, dy) in [
            (-r, 0.0), (r, 0.0), (0.0, -r), (0.0, r),
            (-r * 0.7, -r * 0.7), (r * 0.7, r * 0.7),
            (-r * 0.7, r * 0.7), (r * 0.7, -r * 0.7),
        ] {
            draw_text(img, font, scale, start_x + dx, baseline_y + dy, text, outline_color);
        }
    }
    draw_text(img, font, scale, start_x, baseline_y, text, fill_color);
}

fn fill_parallelogram(
    img: &mut RgbaImage,
    y0: i32,
    height: i32,
    left_x: f32,
    right_x: f32,
    skew: f32,
    color: Rgba<u8>,
) {
    let w = img.width() as i32;
    let h = img.height() as i32;
    let denom = height.max(1) as f32;
    for dy in 0..height {
        let py = y0 + dy;
        if py < 0 || py >= h {
            continue;
        }
        let frac = dy as f32 / denom;
        let shift = skew * (0.5 - frac);
        let x_start = (left_x + shift).floor().max(0.0) as i32;
        let x_end = (right_x + shift).ceil().min((w - 1) as f32) as i32;
        for px in x_start..=x_end {
            img.put_pixel(px as u32, py as u32, color);
        }
    }
}

fn rotate_rgba_bilinear(src: &RgbaImage, angle_deg: f32) -> RgbaImage {
    let rad = angle_deg.to_radians();
    let (cos_a, sin_a) = (rad.cos(), rad.sin());
    let sw = src.width() as f32;
    let sh = src.height() as f32;
    let dw = (sw * cos_a.abs() + sh * sin_a.abs()).ceil() as u32 + 2;
    let dh = (sw * sin_a.abs() + sh * cos_a.abs()).ceil() as u32 + 2;

    let mut dst = RgbaImage::from_pixel(dw, dh, Rgba([0, 0, 0, 0]));
    let scx = sw / 2.0;
    let scy = sh / 2.0;
    let dcx = dw as f32 / 2.0;
    let dcy = dh as f32 / 2.0;

    for dy in 0..dh {
        for dx in 0..dw {
            let rx = dx as f32 - dcx;
            let ry = dy as f32 - dcy;
            let sx = rx * cos_a + ry * sin_a + scx;
            let sy = -rx * sin_a + ry * cos_a + scy;
            if sx < 0.0 || sy < 0.0 || sx >= sw - 1.0 || sy >= sh - 1.0 {
                continue;
            }
            let x0 = sx.floor() as u32;
            let y0 = sy.floor() as u32;
            let fx = sx - x0 as f32;
            let fy = sy - y0 as f32;
            let p00 = src.get_pixel(x0, y0);
            let p10 = src.get_pixel(x0 + 1, y0);
            let p01 = src.get_pixel(x0, y0 + 1);
            let p11 = src.get_pixel(x0 + 1, y0 + 1);
            let mut out = [0u8; 4];
            for c in 0..4 {
                let top = p00[c] as f32 * (1.0 - fx) + p10[c] as f32 * fx;
                let bot = p01[c] as f32 * (1.0 - fx) + p11[c] as f32 * fx;
                out[c] = (top * (1.0 - fy) + bot * fy).round().clamp(0.0, 255.0) as u8;
            }
            dst.put_pixel(dx, dy, Rgba(out));
        }
    }
    dst
}

fn wrap_banner_lines(font: &FontRef<'_>, scale: PxScale, text: &str, max_line_w: f32) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut curr: Vec<&str> = Vec::new();
    for word in text.split_whitespace() {
        let mut candidate = curr.clone();
        candidate.push(word);
        let test_line = candidate.join(" ");
        if measure_text_width(font, scale, &test_line) > max_line_w && !curr.is_empty() {
            lines.push(curr.join(" "));
            curr = vec![word];
        } else {
            curr.push(word);
        }
    }
    if !curr.is_empty() {
        lines.push(curr.join(" "));
    }
    lines
}

fn render_title_art_v2(
    font: &FontRef<'_>,
    text: &str,
    style: &str,
    font_size: f32,
) -> Result<RgbaImage, String> {
    let upper = text.to_uppercase();
    let scale = PxScale::from(font_size * 1.12);
    let lines = wrap_banner_lines(font, scale, &upper, 820.0);
    if lines.is_empty() {
        return Err("Banner-Text ist leer".to_string());
    }

    let scaled = font.as_scaled(scale);
    let line_h = (scaled.ascent() - scaled.descent()).ceil() as u32 + 16;
    let line_widths: Vec<f32> = lines.iter().map(|l| measure_text_width(font, scale, l)).collect();
    let max_text_w = line_widths.iter().cloned().fold(120.0f32, f32::max).ceil() as u32;

    let pad_x = 56u32;
    let pad_y = 26u32;
    let gap = 10u32;
    let canvas_w = max_text_w + pad_x * 2;
    let canvas_h = (line_h + gap) * (lines.len() as u32) + pad_y * 2;

    let mut img = RgbaImage::from_pixel(canvas_w, canvas_h, Rgba([0, 0, 0, 0]));
    let mut top_y = pad_y as i32;

    for (idx, (line, lw)) in lines.iter().zip(line_widths.iter()).enumerate() {
        let is_last = idx + 1 == lines.len();
        let start_x = ((canvas_w as f32) - lw) / 2.0;
        let baseline_y = top_y as f32 + scaled.ascent();

        match style {
            "title_comic" => {
                let ink = Rgba([11, 15, 23, 255]);
                let fill = Rgba([255, 229, 45, 255]);
                for d in (1..=6).rev() {
                    let off = d as f32;
                    draw_text_outlined(&mut img, font, scale, start_x + off, baseline_y + off, line, ink, ink, 3);
                }
                draw_text_outlined(&mut img, font, scale, start_x, baseline_y, line, fill, ink, 3);
            }
            "title_arena" => {
                let skew = 18.0f32;
                let left_x = start_x - 24.0;
                let right_x = start_x + lw + 24.0;
                let box_h = line_h as i32 + 6;
                fill_parallelogram(&mut img, top_y - 3, box_h, left_x, right_x, skew, Rgba([18, 29, 48, 245]));
                if idx == 0 {
                    fill_parallelogram(&mut img, top_y - 3, box_h, left_x - 12.0, left_x, skew, Rgba([37, 186, 255, 255]));
                }
                let text_col = if is_last {
                    Rgba([223, 255, 0, 255])
                } else {
                    Rgba([255, 255, 255, 255])
                };
                draw_text(&mut img, font, scale, start_x, baseline_y, line, text_col);
            }
            _ => {
                // title_neon_punch: obere Zeilen weiße Konturschrift, letzte Punchline-Zeile Neon-Lime-Balken
                if is_last {
                    let bx = (start_x - 22.0).max(0.0) as u32;
                    let bw = ((lw + 44.0) as u32).min(canvas_w.saturating_sub(bx));
                    let bh = line_h + 6;
                    let mut pill = RgbaImage::from_pixel(bw.max(4), bh.max(4), Rgba([0, 0, 0, 0]));
                    fill_rounded_rect(&mut pill, bw.max(4), bh.max(4), 14, Rgba([204, 255, 0, 255]));
                    image::imageops::overlay(&mut img, &pill, bx as i64, (top_y - 3).max(0) as i64);
                    draw_text(&mut img, font, scale, start_x, baseline_y, line, Rgba([16, 21, 29, 255]));
                } else {
                    draw_text_outlined(
                        &mut img,
                        font,
                        scale,
                        start_x,
                        baseline_y,
                        line,
                        Rgba([255, 255, 255, 255]),
                        Rgba([16, 21, 29, 255]),
                        3,
                    );
                }
            }
        }
        top_y += (line_h + gap) as i32;
    }

    if style == "title_comic" {
        Ok(rotate_rgba_bilinear(&img, -3.0))
    } else {
        Ok(img)
    }
}

/// Erzeugt ein gestyltes Titel-Banner (z.B. TikTok Sprechblase, Dark Modern, Amber Gradient, Red Alert, Clean Text oder Title-Art v2).
pub fn create_styled_banner(
    text: &str,
    output_png_path: &Path,
    style: &str,
    size_preset: &str,
) -> Result<PathBuf, String> {
    let clean_style = style.trim().to_lowercase();
    if clean_style == "none" {
        return Err("Banner ist deaktiviert".to_string());
    }

    let font_bytes = load_system_font()?;
    let font = FontRef::try_from_slice(&font_bytes).map_err(|e| format!("Font error: {}", e))?;

    let font_size = match size_preset.trim().to_lowercase().as_str() {
        "small" => 38.0f32,
        "large" => 64.0f32,
        _ => 50.0f32,
    };

    if matches!(
        clean_style.as_str(),
        "title_comic" | "title_arena" | "title_neon_punch"
    ) {
        let art_img = render_title_art_v2(&font, text, &clean_style, font_size)?;
        if let Some(parent) = output_png_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        art_img
            .save(output_png_path)
            .map_err(|e| format!("Fehler beim Speichern des Stickers: {}", e))?;
        return Ok(output_png_path.to_path_buf());
    }

    let scale = PxScale::from(font_size);
    let max_width = 920.0f32;

    let lines = wrap_banner_lines(&font, scale, text, max_width - 80.0);
    if lines.is_empty() {
        return Err("Banner-Text ist leer".to_string());
    }

    let line_widths: Vec<f32> = lines.iter().map(|l| measure_text_width(&font, scale, l)).collect();
    let max_text_w = line_widths.iter().cloned().fold(100.0f32, f32::max).ceil() as u32;
    let scaled = font.as_scaled(scale);
    let line_h = (scaled.ascent() - scaled.descent()).ceil() as u32 + 14;
    let total_text_h = line_h * (lines.len() as u32);

    let is_clean = clean_style == "clean_text";
    let is_speech_bubble = clean_style == "badge_white" || clean_style.is_empty();

    let pad_x = if is_clean { 20u32 } else { 42u32 };
    let pad_y = if is_clean { 12u32 } else { 24u32 };
    let tail_h = if is_speech_bubble { 24u32 } else { 0u32 };
    let tail_w = 40u32;
    let badge_w = max_text_w + pad_x * 2;
    let box_h = total_text_h + pad_y * 2;
    let total_h = box_h + tail_h;

    let (bg_color, text_color, border_color) = match clean_style.as_str() {
        "badge_dark" => (
            Rgba([15, 23, 42, 245]),
            Rgba([248, 250, 252, 255]),
            Some(Rgba([245, 158, 11, 230])),
        ),
        "badge_gradient" | "badge_amber" => (
            Rgba([245, 158, 11, 255]),
            Rgba([15, 15, 15, 255]),
            Some(Rgba([180, 83, 9, 255])),
        ),
        "badge_red" => (
            Rgba([225, 29, 72, 255]),
            Rgba([255, 255, 255, 255]),
            Some(Rgba([255, 255, 255, 180])),
        ),
        "clean_text" => (
            Rgba([0, 0, 0, 0]),
            Rgba([255, 255, 255, 255]),
            None,
        ),
        _ => (
            // badge_white (Standard)
            Rgba([255, 255, 255, 255]),
            Rgba([15, 15, 15, 255]),
            None,
        ),
    };

    let mut img = RgbaImage::from_pixel(badge_w, total_h, Rgba([0, 0, 0, 0]));

    if !is_clean {
        fill_rounded_rect(&mut img, badge_w, box_h, 28, bg_color);
        if let Some(bc) = border_color {
            fill_rounded_rect_border(&mut img, badge_w, box_h, 28, bc, 3);
        }
    }

    if is_speech_bubble && tail_h > 0 {
        let cx = (badge_w / 2) as f32;
        let half_tw = (tail_w / 2) as f32;
        for y in (box_h.saturating_sub(2))..total_h {
            let progress = (y as f32 - (box_h as f32 - 2.0)) / (tail_h as f32 + 2.0);
            let half_span = (half_tw * (1.0 - progress)).max(0.0);
            let x0 = (cx - half_span).floor().max(0.0) as u32;
            let x1 = (cx + half_span).ceil().min((badge_w - 1) as f32) as u32;
            for x in x0..=x1 {
                img.put_pixel(x, y, bg_color);
            }
        }
    }

    let mut curr_y = pad_y as f32 + scaled.ascent();
    for (line, lw) in lines.iter().zip(line_widths.iter()) {
        let start_x = ((badge_w as f32) - lw) / 2.0;
        if is_clean {
            for (dx, dy) in [
                (-3.0, 0.0), (3.0, 0.0), (0.0, -3.0), (0.0, 3.0),
                (-2.0, -2.0), (2.0, 2.0), (-2.0, 2.0), (2.0, -2.0),
            ] {
                draw_text(&mut img, &font, scale, start_x + dx, curr_y + dy, line, Rgba([0, 0, 0, 255]));
            }
        }
        draw_text(&mut img, &font, scale, start_x, curr_y, line, text_color);
        curr_y += line_h as f32;
    }

    if let Some(parent) = output_png_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    img.save(output_png_path)
        .map_err(|e| format!("Fehler beim Speichern des Stickers: {}", e))?;
    Ok(output_png_path.to_path_buf())
}

/// Erzeugt ein weißes TikTok-Sticker-Badge mit abgerundeten Ecken, Sprechblasen-Spitze und fettem Text.
pub fn create_tiktok_sticker(text: &str, output_png_path: &Path) -> Result<PathBuf, String> {
    create_styled_banner(text, output_png_path, "badge_white", "normal")
}
