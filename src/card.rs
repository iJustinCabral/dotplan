use crate::plan::{parse_document, EntryKind, PlanEntry, PlanSection};
use ab_glyph::{Font, FontRef, PxScale, ScaleFont};
use anyhow::{anyhow, Context, Result};
use clap::ValueEnum;
use std::fs::File;
use std::io::BufWriter;
use std::path::Path;

const FONT_REGULAR_BYTES: &[u8] = include_bytes!("../assets/fonts/IBMPlexMono-Regular.ttf");
const FONT_BOLD_BYTES: &[u8] = include_bytes!("../assets/fonts/IBMPlexMono-Bold.ttf");

pub const CARD_WIDTH: u32 = 1200;
pub const CARD_HEIGHT: u32 = 675;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CardTheme {
    /// P1 phosphor green (default)
    Green,
    /// P3 warm amber phosphor
    Amber,
    /// P4 cyan/ice phosphor
    Ice,
}

#[derive(Debug, Clone)]
pub struct CardOptions {
    pub date: Option<String>,
    pub project: Option<String>,
    pub theme: CardTheme,
    pub handle: Option<String>,
    pub crt: bool,
}

#[derive(Debug, Clone, Copy)]
struct Rgba(u8, u8, u8, u8);

struct Palette {
    badge_label: &'static str,
    accent: Rgba,
    accent_bg: Rgba,
    well_bg: Rgba,
    well_glow: Rgba,
    sym_done: Rgba,
    sym_fix: Rgba,
    sym_open: Rgba,
    date_fg: Rgba,
}

impl CardTheme {
    pub fn from_config_str(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "green" | "p1" => Some(CardTheme::Green),
            "amber" | "p3" => Some(CardTheme::Amber),
            "ice" | "cyan" | "p4" => Some(CardTheme::Ice),
            _ => None,
        }
    }

    fn palette(self) -> Palette {
        match self {
            CardTheme::Green => Palette {
                badge_label: "P1 · GREEN",
                accent: Rgba(74, 246, 126, 255),
                accent_bg: Rgba(74, 246, 126, 30),
                well_bg: Rgba(4, 7, 5, 255),
                well_glow: Rgba(74, 246, 126, 24),
                sym_done: Rgba(74, 246, 126, 255),
                sym_fix: Rgba(102, 227, 255, 255),
                sym_open: Rgba(245, 185, 81, 255),
                date_fg: Rgba(102, 227, 255, 255),
            },
            CardTheme::Amber => Palette {
                badge_label: "P3 · AMBER",
                accent: Rgba(245, 185, 81, 255),
                accent_bg: Rgba(245, 185, 81, 32),
                well_bg: Rgba(6, 5, 3, 255),
                well_glow: Rgba(245, 185, 81, 24),
                sym_done: Rgba(124, 232, 139, 255),
                sym_fix: Rgba(212, 148, 255, 255),
                sym_open: Rgba(245, 185, 81, 255),
                date_fg: Rgba(245, 185, 81, 255),
            },
            CardTheme::Ice => Palette {
                badge_label: "P4 · ICE",
                accent: Rgba(88, 224, 245, 255),
                accent_bg: Rgba(88, 224, 245, 30),
                well_bg: Rgba(3, 5, 8, 255),
                well_glow: Rgba(88, 224, 245, 24),
                sym_done: Rgba(94, 242, 194, 255),
                sym_fix: Rgba(185, 166, 255, 255),
                sym_open: Rgba(255, 209, 122, 255),
                date_fg: Rgba(88, 224, 245, 255),
            },
        }
    }
}

struct Canvas {
    w: usize,
    h: usize,
    px: Vec<u8>, // RGBA
}

impl Canvas {
    fn new(w: u32, h: u32, fill: Rgba) -> Self {
        let px = [fill.0, fill.1, fill.2, fill.3].repeat((w as usize) * (h as usize));
        Self {
            w: w as usize,
            h: h as usize,
            px,
        }
    }

    #[inline]
    fn blend_pixel(&mut self, x: i32, y: i32, c: Rgba) {
        if x < 0 || y < 0 || x >= self.w as i32 || y >= self.h as i32 || c.3 == 0 {
            return;
        }
        let idx = ((y as usize) * self.w + (x as usize)) * 4;
        if c.3 == 255 {
            self.px[idx] = c.0;
            self.px[idx + 1] = c.1;
            self.px[idx + 2] = c.2;
            self.px[idx + 3] = 255;
            return;
        }
        let a = c.3 as f32 / 255.0;
        let inv = 1.0 - a;
        self.px[idx] = (c.0 as f32 * a + self.px[idx] as f32 * inv) as u8;
        self.px[idx + 1] = (c.1 as f32 * a + self.px[idx + 1] as f32 * inv) as u8;
        self.px[idx + 2] = (c.2 as f32 * a + self.px[idx + 2] as f32 * inv) as u8;
        self.px[idx + 3] = 255;
    }

    fn fill_rect(&mut self, x: i32, y: i32, w: i32, h: i32, c: Rgba) {
        let x0 = x.max(0);
        let y0 = y.max(0);
        let x1 = (x + w).min(self.w as i32);
        let y1 = (y + h).min(self.h as i32);
        for py in y0..y1 {
            for px in x0..x1 {
                self.blend_pixel(px, py, c);
            }
        }
    }

    fn fill_rounded_rect(&mut self, x: i32, y: i32, w: i32, h: i32, r: f32, c: Rgba) {
        let x0 = (x - 1).max(0);
        let y0 = (y - 1).max(0);
        let x1 = (x + w + 1).min(self.w as i32);
        let y1 = (y + h + 1).min(self.h as i32);
        let cx = x as f32 + w as f32 * 0.5;
        let cy = y as f32 + h as f32 * 0.5;
        let bx = w as f32 * 0.5 - r;
        let by = h as f32 * 0.5 - r;

        for py in y0..y1 {
            let dy = (py as f32 + 0.5 - cy).abs() - by;
            for px in x0..x1 {
                let dx = (px as f32 + 0.5 - cx).abs() - bx;
                let dist = (dx.max(0.0).hypot(dy.max(0.0))) + dx.max(dy).min(0.0) - r;
                let cov = (0.5 - dist).clamp(0.0, 1.0);
                if cov > 0.0 {
                    let alpha = ((c.3 as f32) * cov).round() as u8;
                    self.blend_pixel(px, py, Rgba(c.0, c.1, c.2, alpha));
                }
            }
        }
    }

    fn stroke_rounded_rect(&mut self, x: i32, y: i32, w: i32, h: i32, r: f32, c: Rgba) {
        let x0 = (x - 2).max(0);
        let y0 = (y - 2).max(0);
        let x1 = (x + w + 2).min(self.w as i32);
        let y1 = (y + h + 2).min(self.h as i32);
        let cx = x as f32 + w as f32 * 0.5;
        let cy = y as f32 + h as f32 * 0.5;
        let bx = w as f32 * 0.5 - r;
        let by = h as f32 * 0.5 - r;

        for py in y0..y1 {
            let dy = (py as f32 + 0.5 - cy).abs() - by;
            for px in x0..x1 {
                let dx = (px as f32 + 0.5 - cx).abs() - bx;
                let dist = (dx.max(0.0).hypot(dy.max(0.0))) + dx.max(dy).min(0.0) - r;
                let ring = (1.0 - dist.abs()).clamp(0.0, 1.0);
                if ring > 0.0 {
                    let alpha = ((c.3 as f32) * ring).round() as u8;
                    self.blend_pixel(px, py, Rgba(c.0, c.1, c.2, alpha));
                }
            }
        }
    }

    fn add_radial_glow(&mut self, cx: f32, cy: f32, rx: f32, ry: f32, c: Rgba) {
        let x0 = ((cx - rx).floor() as i32).max(0);
        let x1 = ((cx + rx).ceil() as i32).min(self.w as i32);
        let y0 = ((cy - ry).floor() as i32).max(0);
        let y1 = ((cy + ry).ceil() as i32).min(self.h as i32);
        for py in y0..y1 {
            let ny = (py as f32 - cy) / ry;
            let ny2 = ny * ny;
            for px in x0..x1 {
                let nx = (px as f32 - cx) / rx;
                let d2 = nx * nx + ny2;
                if d2 < 1.0 {
                    let falloff = (1.0 - d2).powi(2);
                    let a = ((c.3 as f32) * falloff).round() as u8;
                    if a > 0 {
                        self.blend_pixel(px, py, Rgba(c.0, c.1, c.2, a));
                    }
                }
            }
        }
    }

    fn draw_text(
        &mut self,
        font: &FontRef<'_>,
        size: f32,
        x: f32,
        baseline_y: f32,
        text: &str,
        color: Rgba,
    ) -> f32 {
        let scale = PxScale::from(size);
        let scaled = font.as_scaled(scale);
        let mut caret_x = x;
        let mut prev: Option<ab_glyph::GlyphId> = None;

        for ch in text.chars() {
            let gid = font.glyph_id(ch);
            if let Some(p) = prev {
                caret_x += scaled.kern(p, gid);
            }
            let glyph = gid.with_scale_and_position(scale, ab_glyph::point(caret_x, baseline_y));
            if let Some(outlined) = font.outline_glyph(glyph) {
                let bounds = outlined.px_bounds();
                outlined.draw(|gx, gy, cov| {
                    let alpha = ((color.3 as f32) * cov).round() as u8;
                    if alpha > 0 {
                        self.blend_pixel(
                            bounds.min.x as i32 + gx as i32,
                            bounds.min.y as i32 + gy as i32,
                            Rgba(color.0, color.1, color.2, alpha),
                        );
                    }
                });
            }
            caret_x += scaled.h_advance(gid);
            prev = Some(gid);
        }
        caret_x
    }

    fn measure_text(font: &FontRef<'_>, size: f32, text: &str) -> f32 {
        let scale = PxScale::from(size);
        let scaled = font.as_scaled(scale);
        let mut w = 0.0f32;
        let mut prev: Option<ab_glyph::GlyphId> = None;
        for ch in text.chars() {
            let gid = font.glyph_id(ch);
            if let Some(p) = prev {
                w += scaled.kern(p, gid);
            }
            w += scaled.h_advance(gid);
            prev = Some(gid);
        }
        w
    }

    fn write_png(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).with_context(|| {
                    format!("failed to create directory {}", parent.display())
                })?;
            }
        }
        let file = File::create(path)
            .with_context(|| format!("failed to create PNG file {}", path.display()))?;
        let mut encoder = png::Encoder::new(BufWriter::new(file), self.w as u32, self.h as u32);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().context("failed to write PNG header")?;
        writer
            .write_image_data(&self.px)
            .context("failed to write PNG pixel data")?;
        Ok(())
    }
}

/// Resolve which date section to render onto the recap card (explicit `--date`, or latest available).
pub fn resolve_card_date(content: &str, requested_date: Option<&str>) -> Option<String> {
    let doc = parse_document(content);
    if let Some(req) = requested_date.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(req.to_string());
    }
    doc.sections
        .into_iter()
        .find(|s| !s.date.is_empty() && !s.entries.is_empty())
        .map(|s| s.date)
        .or(doc.updated)
}

/// Render a 1200×675 (16:9) machined CRT recap card PNG from `plan.txt` to `output_path`.
/// Returns `(rendered_date, entry_count)`.
pub fn render_plan_card_png(
    content: &str,
    options: &CardOptions,
    output_path: &Path,
) -> Result<(String, usize)> {
    let font_reg = FontRef::try_from_slice(FONT_REGULAR_BYTES)
        .map_err(|e| anyhow!("failed to load embedded regular font: {e}"))?;
    let font_bold = FontRef::try_from_slice(FONT_BOLD_BYTES)
        .map_err(|e| anyhow!("failed to load embedded bold font: {e}"))?;

    let doc = parse_document(content);
    let pal = options.theme.palette();

    let target_section: Option<PlanSection> = if let Some(req) = options.date.as_deref() {
        doc.sections.into_iter().find(|s| s.date == req)
    } else {
        doc.sections
            .into_iter()
            .find(|s| !s.entries.is_empty())
    };

    let (date_label, raw_entries): (String, Vec<PlanEntry>) = match target_section {
        Some(sec) => (
            if sec.date.is_empty() {
                doc.updated.clone().unwrap_or_else(|| "plan".to_string())
            } else {
                sec.date
            },
            sec.entries,
        ),
        None => (
            options
                .date
                .clone()
                .or(doc.updated.clone())
                .unwrap_or_else(|| "plan".to_string()),
            Vec::new(),
        ),
    };

    let proj_filter = options.project.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let entries: Vec<PlanEntry> = raw_entries
        .into_iter()
        .filter(|e| {
            if let Some(pf) = proj_filter {
                let eff = e.project.as_deref().or(doc.project.as_deref());
                eff.is_some_and(|p| p.eq_ignore_ascii_case(pf))
            } else {
                true
            }
        })
        .collect();

    let done_count = entries.iter().filter(|e| e.kind == EntryKind::Done).count();
    let fix_count = entries.iter().filter(|e| e.kind == EntryKind::Fix).count();
    let open_count = entries.iter().filter(|e| e.kind == EntryKind::Todo).count();

    let mut canvas = Canvas::new(CARD_WIDTH, CARD_HEIGHT, Rgba(6, 7, 9, 255));

    // Subtle backdrop phosphor halo & 40px vector coordinate grid
    canvas.add_radial_glow(600.0, 290.0, 620.0, 340.0, pal.well_glow);
    for gx in (0..CARD_WIDTH as i32).step_by(40) {
        canvas.fill_rect(gx, 0, 1, CARD_HEIGHT as i32, Rgba(255, 255, 255, 6));
    }
    for gy in (0..CARD_HEIGHT as i32).step_by(40) {
        canvas.fill_rect(0, gy, CARD_WIDTH as i32, 1, Rgba(255, 255, 255, 6));
    }

    // Floating machined terminal chassis
    let wx = 56;
    let wy = 44;
    let ww = 1088;
    let wh = 587;
    let bezel_h = 50;
    let foot_h = 52;

    // Soft drop shadow
    canvas.fill_rounded_rect(wx + 2, wy + 12, ww, wh, 12.0, Rgba(0, 0, 0, 125));
    // Outer chassis fill
    canvas.fill_rounded_rect(wx, wy, ww, wh, 10.0, Rgba(18, 20, 24, 255));

    // Recessed CRT glass interior
    let gx = wx + 1;
    let gy = wy + bezel_h;
    let gw = ww - 2;
    let gh = wh - bezel_h - foot_h;
    canvas.fill_rect(gx, gy, gw, gh, pal.well_bg);
    canvas.add_radial_glow(
        (gx + gw / 2) as f32,
        (gy + gh / 3) as f32,
        gw as f32 * 0.55,
        gh as f32 * 0.65,
        pal.well_glow,
    );

    // Subtle bezel dividers + crisp outer hairline
    canvas.fill_rect(wx + 1, gy, ww - 2, 1, Rgba(255, 255, 255, 24));
    canvas.fill_rect(wx + 1, gy + gh, ww - 2, 1, Rgba(255, 255, 255, 24));

    // Top bezel LEDs (3 machined squares)
    let led_y = wy + 20;
    canvas.fill_rect(wx + 22, led_y, 10, 10, Rgba(255, 84, 104, 255));
    canvas.fill_rect(wx + 39, led_y, 10, 10, Rgba(245, 185, 81, 255));
    canvas.add_radial_glow((wx + 61) as f32, (led_y + 5) as f32, 12.0, 12.0, pal.accent_bg);
    canvas.fill_rect(wx + 56, led_y, 10, 10, pal.accent);

    // Top bezel title
    let tx = canvas.draw_text(
        &font_bold,
        16.0,
        (wx + 82) as f32,
        (wy + 31) as f32,
        "TTY0 // DOTPLAN",
        Rgba(242, 244, 245, 255),
    );
    canvas.draw_text(
        &font_reg,
        16.0,
        tx + 10.0,
        (wy + 31) as f32,
        &format!("·  {date_label}"),
        Rgba(142, 149, 158, 255),
    );

    // Top-right theme pill
    let badge_w = Canvas::measure_text(&font_bold, 13.5, pal.badge_label) + 24.0;
    let bx = (wx + ww) as f32 - badge_w - 20.0;
    canvas.fill_rounded_rect(bx as i32, wy + 12, badge_w as i32, 26, 3.0, pal.accent_bg);
    canvas.stroke_rounded_rect(
        bx as i32,
        wy + 12,
        badge_w as i32,
        26,
        3.0,
        Rgba(pal.accent.0, pal.accent.1, pal.accent.2, 120),
    );
    canvas.draw_text(
        &font_bold,
        13.5,
        bx + 12.0,
        (wy + 30) as f32,
        pal.badge_label,
        pal.accent,
    );

    // Interior header metadata row (Login + Project + counters)
    let pad_x = (gx + 34) as f32;
    let meta_y = (gy + 42) as f32;
    let mut cx = pad_x;
    if let Some(login) = doc.login.as_deref() {
        cx = canvas.draw_text(&font_bold, 17.5, cx, meta_y, "Login: ", Rgba(242, 244, 245, 255));
        cx = canvas.draw_text(&font_reg, 17.5, cx, meta_y, login, Rgba(205, 212, 220, 255));
        cx += 26.0;
    }
    let proj_display = proj_filter
        .or(doc.project.as_deref())
        .unwrap_or("Daily Log");
    cx = canvas.draw_text(&font_bold, 17.5, cx, meta_y, "Project: ", Rgba(242, 244, 245, 255));
    canvas.draw_text(
        &font_bold,
        17.5,
        cx,
        meta_y,
        &truncate_chars(proj_display, 30),
        pal.accent,
    );

    // Right-aligned counters (`* N  + N  - N`)
    let stat_done = format!("* {done_count}");
    let stat_fix = format!("+ {fix_count}");
    let stat_open = format!("- {open_count}");
    let sw_open = Canvas::measure_text(&font_bold, 17.0, &stat_open);
    let sw_fix = Canvas::measure_text(&font_bold, 17.0, &stat_fix);
    let sw_done = Canvas::measure_text(&font_bold, 17.0, &stat_done);
    let right_edge = (gx + gw - 34) as f32;
    let ox = right_edge - sw_open;
    let fx = ox - 20.0 - sw_fix;
    let dx = fx - 20.0 - sw_done;
    canvas.draw_text(&font_bold, 17.0, dx, meta_y, &stat_done, pal.sym_done);
    canvas.draw_text(&font_bold, 17.0, fx, meta_y, &stat_fix, pal.sym_fix);
    canvas.draw_text(&font_bold, 17.0, ox, meta_y, &stat_open, pal.sym_open);

    // Subtle divider under metadata
    canvas.fill_rect(gx + 34, gy + 62, gw - 68, 1, Rgba(255, 255, 255, 18));

    // Date heading
    let mut cur_y = (gy + 102) as f32;
    canvas.draw_text(
        &font_bold,
        22.0,
        pad_x,
        cur_y,
        &format!("[{date_label}]"),
        pal.date_fg,
    );
    cur_y += 38.0;

    // Render entries with clean hanging-indent wrapping and zero vertical overflow
    let max_y = (gy + gh - 26) as f32;
    let line_h = 30.0f32;
    let entry_size = 19.5f32;
    let max_chars = 84usize;

    if entries.is_empty() {
        canvas.draw_text(
            &font_reg,
            19.5,
            pad_x,
            cur_y + 10.0,
            "(No entries recorded for this date yet.)",
            Rgba(142, 149, 158, 255),
        );
    } else {
        let mut last_proj: Option<String> = None;
        let show_proj_headers = {
            let mut distinct = std::collections::HashSet::new();
            for e in &entries {
                if let Some(p) = e.project.as_deref() {
                    distinct.insert(p.to_lowercase());
                }
            }
            distinct.len() > 1
        };

        for (idx, entry) in entries.iter().enumerate() {
            if show_proj_headers {
                if let Some(p) = entry.project.as_deref() {
                    if last_proj.as_deref() != Some(p) {
                        if cur_y + line_h > max_y - 24.0 {
                            break;
                        }
                        if last_proj.is_some() {
                            cur_y += 8.0;
                        }
                        let hx = canvas.draw_text(
                            &font_bold,
                            18.0,
                            pad_x,
                            cur_y,
                            "# ",
                            Rgba(95, 104, 118, 255),
                        );
                        let end_x = canvas.draw_text(
                            &font_bold,
                            18.0,
                            hx,
                            cur_y,
                            &truncate_chars(p, 52),
                            Rgba(242, 244, 245, 255),
                        );
                        canvas.fill_rect(
                            hx as i32,
                            (cur_y + 4.0) as i32,
                            (end_x - hx) as i32,
                            1,
                            Rgba(255, 255, 255, 95),
                        );
                        cur_y += 30.0;
                        last_proj = Some(p.to_string());
                    }
                }
            }

            let wrapped = wrap_text(&entry.text, max_chars);
            let remaining = entries.len().saturating_sub(idx);
            let reserve = if remaining > 1 { 26.0 } else { 0.0 };
            let needed_h = (wrapped.len() as f32) * line_h;
            if cur_y + needed_h > max_y - reserve && idx > 0 {
                let more = entries.len() - idx;
                canvas.draw_text(
                    &font_reg,
                    16.5,
                    pad_x + 24.0,
                    max_y - 4.0,
                    &format!("... +{more} more {} in plan.txt", if more == 1 { "entry" } else { "entries" }),
                    Rgba(120, 128, 140, 255),
                );
                break;
            }

            let (sym, sym_color, text_color) = match entry.kind {
                EntryKind::Done => ("* ", pal.sym_done, Rgba(238, 242, 246, 255)),
                EntryKind::Fix => ("+ ", pal.sym_fix, Rgba(238, 242, 246, 255)),
                EntryKind::Todo => ("- ", pal.sym_open, Rgba(238, 242, 246, 255)),
                EntryKind::Note => ("  ", Rgba(142, 149, 158, 255), Rgba(150, 158, 168, 255)),
            };

            let indent_x = canvas.draw_text(&font_bold, entry_size, pad_x, cur_y, sym, sym_color);
            for line_txt in &wrapped {
                if cur_y > max_y {
                    break;
                }
                canvas.draw_text(&font_reg, entry_size, indent_x, cur_y, line_txt, text_color);
                cur_y += line_h;
            }
            cur_y += 4.0;
        }
    }

    // Subtle CRT scanlines inside the glass screen only
    if options.crt {
        for sy in (gy..gy + gh).step_by(3) {
            canvas.fill_rect(gx, sy, gw, 1, Rgba(0, 0, 0, 34));
        }
    }

    // Bottom bezel strip (`>. dotplan.sh` on left, SSH handle on right)
    let foot_y = (wy + wh - 19) as f32;
    let fx0 = canvas.draw_text(&font_bold, 19.0, (wx + 24) as f32, foot_y, ">", pal.accent);
    let fx1 = canvas.draw_text(&font_bold, 19.0, fx0, foot_y, ".", Rgba(242, 244, 245, 255));
    let fx2 = canvas.draw_text(
        &font_bold,
        17.5,
        fx1 + 10.0,
        foot_y,
        "dotplan.sh",
        Rgba(242, 244, 245, 255),
    );
    canvas.draw_text(
        &font_reg,
        15.0,
        fx2 + 12.0,
        foot_y,
        "·  plain text in git",
        Rgba(106, 114, 126, 255),
    );

    let right_label = match options.handle.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(h) => h.to_string(),
        None => match doc.login.as_deref() {
            Some(u) => format!("ssh {u}@plan.dotplan.sh"),
            None => "brew install iJustinCabral/tap/dotplan".to_string(),
        },
    };
    let rw = Canvas::measure_text(&font_bold, 16.0, &right_label);
    canvas.draw_text(
        &font_bold,
        16.0,
        (wx + ww - 24) as f32 - rw,
        foot_y,
        &right_label,
        pal.accent,
    );

    // Final outer crisp machined border
    canvas.stroke_rounded_rect(wx, wy, ww, wh, 10.0, Rgba(255, 255, 255, 44));

    canvas.write_png(output_path)?;
    Ok((date_label, entries.len()))
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

fn wrap_text(text: &str, max_chars: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut current = String::new();

    for word in text.split_whitespace() {
        let wlen = word.chars().count();
        if current.is_empty() {
            if wlen <= max_chars {
                current.push_str(word);
            } else {
                // Hard-break an overly long token (e.g. long URL)
                let mut rest = word;
                while rest.chars().count() > max_chars {
                    let split_at = rest
                        .char_indices()
                        .nth(max_chars)
                        .map(|(i, _)| i)
                        .unwrap_or(rest.len());
                    lines.push(rest[..split_at].to_string());
                    rest = &rest[split_at..];
                }
                current.push_str(rest);
            }
        } else if current.chars().count() + 1 + wlen <= max_chars {
            current.push(' ');
            current.push_str(word);
        } else {
            lines.push(current);
            current = word.to_string();
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn renders_valid_16x9_png_recap_card_for_all_themes() {
        let sample = "\
Login: justin                          Name: Justin (Byte Science)
Project: dotplan
Updated: 2026-12-21

Plan:
[2026-12-21]
* Shipped v0.7.0 pure-Rust 16:9 PNG recap card generator
* Added dotplan from-git commit importer and Windows release target
+ Fixed live auto-reload mtime edge case on coarse filesystems
- Record a quick livestream showing MCP live updates in Zen mode
";
        let dir = tempdir().unwrap();

        for (theme, name) in [
            (CardTheme::Green, "green.png"),
            (CardTheme::Amber, "amber.png"),
            (CardTheme::Ice, "ice.png"),
        ] {
            let out = dir.path().join(name);
            let (date, count) = render_plan_card_png(
                sample,
                &CardOptions {
                    date: None,
                    project: None,
                    theme,
                    handle: Some("ssh justin@plan.bytescience.org".to_string()),
                    crt: true,
                },
                &out,
            )
            .unwrap();

            assert_eq!(date, "2026-12-21");
            assert_eq!(count, 4);

            let bytes = std::fs::read(&out).unwrap();
            assert!(bytes.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]));
            let decoder = png::Decoder::new(File::open(&out).unwrap());
            let reader = decoder.read_info().unwrap();
            assert_eq!(reader.info().width, CARD_WIDTH);
            assert_eq!(reader.info().height, CARD_HEIGHT);
        }
    }
}
