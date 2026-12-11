//! Arena-backed annotation model, O(1) undo/redo stack, and anti-aliased BGRA rasterizer.
//! Undo/redo never clones bitmaps: it only moves `active_len` within a flat `Vec<Annotation>`.

use crate::capture::{DibSurface, RectI};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Gdi::{
    CreateFontW, DeleteObject, DrawTextW, SelectObject, SetBkMode, SetTextColor,
    CLEARTYPE_QUALITY, DEFAULT_CHARSET, DEFAULT_PITCH, DT_CENTER, DT_LEFT, DT_NOCLIP,
    DT_SINGLELINE, DT_VCENTER, FF_SWISS, FW_BOLD, FW_NORMAL, OUT_DEFAULT_PRECIS, TRANSPARENT,
};

/// Active annotation tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolKind {
    Select,
    Arrow,
    Line,
    Rect,
    FilledRect,
    Circle,
    FilledCircle,
    Freehand,
    Text,
    Number,
    Blur,
    Highlight,
    ColorPicker,
}

impl ToolKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Select => "Select (V)",
            Self::Arrow => "Arrow (A)",
            Self::Line => "Line (L)",
            Self::Rect => "Rectangle (R)",
            Self::FilledRect => "Filled Rect (F)",
            Self::Circle => "Circle (C)",
            Self::FilledCircle => "Filled Circle (O)",
            Self::Freehand => "Pen (P)",
            Self::Text => "Text (T)",
            Self::Number => "Number (N)",
            Self::Blur => "Blur (B)",
            Self::Highlight => "Highlight (H)",
            Self::ColorPicker => "Eyedropper (K)",
        }
    }
}

/// 32-bit BGRA color (`0xAARRGGBB`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Color {
    pub b: u8,
    pub g: u8,
    pub r: u8,
    pub a: u8,
}

impl Color {
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { b, g, r, a }
    }

    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { b, g, r, a: 255 }
    }

    pub const fn from_bgra_u32(v: u32) -> Self {
        Self {
            b: (v & 0xFF) as u8,
            g: ((v >> 8) & 0xFF) as u8,
            r: ((v >> 16) & 0xFF) as u8,
            a: ((v >> 24) & 0xFF) as u8,
        }
    }

    pub const fn to_bgra_u32(self) -> u32 {
        ((self.a as u32) << 24) | ((self.r as u32) << 16) | ((self.g as u32) << 8) | (self.b as u32)
    }

    pub const fn to_colorref(self) -> u32 {
        ((self.b as u32) << 16) | ((self.g as u32) << 8) | (self.r as u32)
    }

    pub fn hex_string(self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }

    pub fn rgb_string(self) -> String {
        format!("RGB({},{},{})", self.r, self.g, self.b)
    }
}

/// Default compact color palette.
pub const PALETTE: [Color; 8] = [
    Color::rgb(255, 59, 48),   // Red
    Color::rgb(255, 149, 0),   // Orange
    Color::rgb(255, 214, 10),  // Yellow
    Color::rgb(52, 199, 89),   // Green
    Color::rgb(74, 139, 255),  // Blue
    Color::rgb(175, 82, 222),  // Purple
    Color::rgb(255, 255, 255), // White
    Color::rgb(28, 28, 30),    // Charcoal
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PointI {
    pub x: i32,
    pub y: i32,
}

#[derive(Debug, Clone)]
pub enum AnnotationData {
    Line { start: PointI, end: PointI, arrow: bool },
    Rect { rect: RectI, filled: bool },
    Ellipse { rect: RectI, filled: bool },
    Stroke { points: Vec<PointI>, highlight: bool },
    Text { pos: PointI, text: String, font_size: i32 },
    Number { center: PointI, value: u32 },
    Blur { rect: RectI, radius: i32 },
}

#[derive(Debug, Clone)]
pub struct Annotation {
    pub color: Color,
    pub thickness: f32,
    pub data: AnnotationData,
}

impl Annotation {
    /// Conservative bounding box in surface coordinates for dirty-rect invalidation.
    pub fn bounds(&self) -> RectI {
        let pad = (self.thickness.ceil() as i32).max(4) + 12;
        match &self.data {
            AnnotationData::Line { start, end, .. } => {
                RectI::from_points(start.x, start.y, end.x, end.y).inflate(pad + 10)
            }
            AnnotationData::Rect { rect, .. } | AnnotationData::Ellipse { rect, .. } => {
                rect.inflate(pad)
            }
            AnnotationData::Blur { rect, .. } => rect.inflate(4),
            AnnotationData::Stroke { points, .. } => {
                if points.is_empty() {
                    return RectI::default();
                }
                let mut min_x = points[0].x;
                let mut min_y = points[0].y;
                let mut max_x = points[0].x;
                let mut max_y = points[0].y;
                for p in points {
                    min_x = min_x.min(p.x);
                    min_y = min_y.min(p.y);
                    max_x = max_x.max(p.x);
                    max_y = max_y.max(p.y);
                }
                RectI::from_points(min_x, min_y, max_x, max_y).inflate(pad + 12)
            }
            AnnotationData::Text { pos, text, font_size } => {
                let lines = text.lines().count().max(1) as i32;
                let max_chars = text.lines().map(|l| l.len()).max().unwrap_or(1).max(4) as i32;
                RectI {
                    x: pos.x - 4,
                    y: pos.y - 4,
                    w: max_chars * (*font_size * 3 / 4) + 24,
                    h: lines * (*font_size + 6) + 16,
                }
            }
            AnnotationData::Number { center, .. } => RectI {
                x: center.x - 20,
                y: center.y - 20,
                w: 40,
                h: 40,
            },
        }
    }
}

/// Flat undo/redo arena. Zero bitmap snapshots.
#[derive(Debug, Default)]
pub struct AnnotationStack {
    items: Vec<Annotation>,
    active_len: usize,
    next_number: u32,
}

impl AnnotationStack {
    pub fn new() -> Self {
        Self {
            items: Vec::with_capacity(32),
            active_len: 0,
            next_number: 1,
        }
    }

    pub fn active(&self) -> &[Annotation] {
        &self.items[..self.active_len]
    }

    pub fn push(&mut self, ann: Annotation) {
        self.items.truncate(self.active_len);
        if matches!(ann.data, AnnotationData::Number { .. }) {
            self.next_number += 1;
        }
        self.items.push(ann);
        self.active_len += 1;
    }

    pub fn next_marker_value(&self) -> u32 {
        self.next_number
    }

    pub fn can_undo(&self) -> bool {
        self.active_len > 0
    }

    pub fn can_redo(&self) -> bool {
        self.active_len < self.items.len()
    }

    pub fn undo(&mut self) -> Option<RectI> {
        if self.active_len == 0 {
            return None;
        }
        self.active_len -= 1;
        let ann = &self.items[self.active_len];
        if matches!(ann.data, AnnotationData::Number { .. }) && self.next_number > 1 {
            self.next_number -= 1;
        }
        Some(ann.bounds())
    }

    pub fn redo(&mut self) -> Option<RectI> {
        if self.active_len >= self.items.len() {
            return None;
        }
        let ann = &self.items[self.active_len];
        if matches!(ann.data, AnnotationData::Number { .. }) {
            self.next_number += 1;
        }
        let b = ann.bounds();
        self.active_len += 1;
        Some(b)
    }

    pub fn clear(&mut self) {
        self.items.clear();
        self.active_len = 0;
        self.next_number = 1;
    }
}

/// Reusable scratch buffer for blur operations to avoid repeated heap allocations.
#[derive(Default)]
pub struct RasterScratch {
    blur_tmp: Vec<u32>,
}

/// Renders all active annotations (plus optional live preview) onto `surface`,
/// clipped to `dirty_rect` where possible.
pub fn render_annotations(
    surface: &mut DibSurface,
    stack: &AnnotationStack,
    preview: Option<&Annotation>,
    clip: RectI,
    scratch: &mut RasterScratch,
) {
    let bounds = clip.clamp_to(RectI {
        x: 0,
        y: 0,
        w: surface.width,
        h: surface.height,
    });
    if bounds.is_empty() {
        return;
    }

    for ann in stack.active() {
        if !ann.bounds().clamp_to(bounds).is_empty() {
            draw_annotation(surface, ann, bounds, scratch);
        }
    }
    if let Some(ann) = preview {
        if !ann.bounds().clamp_to(bounds).is_empty() {
            draw_annotation(surface, ann, bounds, scratch);
        }
    }
}

pub fn draw_annotation(
    surface: &mut DibSurface,
    ann: &Annotation,
    clip: RectI,
    scratch: &mut RasterScratch,
) {
    match &ann.data {
        AnnotationData::Blur { rect, radius } => {
            apply_box_blur(surface, rect.clamp_to(clip), *radius, scratch);
        }
        AnnotationData::Rect { rect, filled } => {
            if *filled {
                fill_rect_blend(surface, *rect, clip, ann.color);
            } else {
                stroke_rect(surface, *rect, clip, ann.color, ann.thickness.round() as i32);
            }
        }
        AnnotationData::Ellipse { rect, filled } => {
            draw_ellipse(surface, *rect, clip, ann.color, ann.thickness, *filled);
        }
        AnnotationData::Line { start, end, arrow } => {
            draw_thick_line(surface, *start, *end, clip, ann.color, ann.thickness);
            if *arrow {
                draw_arrow_head(surface, *start, *end, clip, ann.color, ann.thickness);
            }
        }
        AnnotationData::Stroke { points, highlight } => {
            let mut color = ann.color;
            let width = if *highlight {
                color.a = 96;
                (ann.thickness * 4.5).max(16.0)
            } else {
                ann.thickness
            };
            if points.len() == 1 {
                draw_disc(surface, points[0].x as f32, points[0].y as f32, width * 0.5, clip, color);
            } else {
                for pair in points.windows(2) {
                    draw_thick_line(surface, pair[0], pair[1], clip, color, width);
                }
            }
        }
        AnnotationData::Number { center, value } => {
            let r = 14.0_f32;
            draw_disc(surface, center.x as f32, center.y as f32, r, clip, ann.color);
            draw_disc_ring(
                surface,
                center.x as f32,
                center.y as f32,
                r,
                1.5,
                clip,
                Color::rgb(255, 255, 255),
            );
            let label = value.to_string();
            draw_gdi_text(
                surface,
                RectI {
                    x: center.x - 14,
                    y: center.y - 14,
                    w: 28,
                    h: 28,
                },
                &label,
                Color::rgb(255, 255, 255),
                15,
                true,
                true,
            );
        }
        AnnotationData::Text { pos, text, font_size } => {
            if !text.is_empty() {
                let mut y = pos.y;
                for line in text.split('\n') {
                    draw_gdi_text(
                        surface,
                        RectI {
                            x: pos.x,
                            y,
                            w: surface.width - pos.x,
                            h: *font_size + 8,
                        },
                        line,
                        ann.color,
                        *font_size,
                        false,
                        false,
                    );
                    y += *font_size + 4;
                }
            }
        }
    }
}

/// Blends a single pixel (`cov` in `0.0..=1.0`) onto `dst`.
#[inline(always)]
pub fn blend_pixel(dst: &mut u32, src: Color, cov: f32) {
    let a = ((src.a as f32) * cov).clamp(0.0, 255.0) as u32;
    if a == 0 {
        return;
    }
    if a == 255 {
        *dst = src.to_bgra_u32() | 0xFF00_0000;
        return;
    }
    let inv = 255 - a;
    let d = *dst;
    let db = d & 0xFF;
    let dg = (d >> 8) & 0xFF;
    let dr = (d >> 16) & 0xFF;

    let ob = (src.b as u32 * a + db * inv) / 255;
    let og = (src.g as u32 * a + dg * inv) / 255;
    let or = (src.r as u32 * a + dr * inv) / 255;
    *dst = 0xFF00_0000 | (or << 16) | (og << 8) | ob;
}

pub fn fill_rect_blend(surface: &mut DibSurface, rect: RectI, clip: RectI, color: Color) {
    let r = rect.clamp_to(clip);
    if r.is_empty() {
        return;
    }
    let w = surface.width as usize;
    let px = surface.pixels_mut();
    if color.a == 255 {
        let packed = color.to_bgra_u32();
        for y in r.y..r.bottom() {
            let row = (y as usize) * w;
            px[row + r.x as usize..row + r.right() as usize].fill(packed);
        }
    } else {
        for y in r.y..r.bottom() {
            let row = (y as usize) * w;
            for x in r.x..r.right() {
                blend_pixel(&mut px[row + x as usize], color, 1.0);
            }
        }
    }
}

pub fn stroke_rect(surface: &mut DibSurface, rect: RectI, clip: RectI, color: Color, thickness: i32) {
    let t = thickness.max(1);
    let r = rect;
    if r.w <= 0 || r.h <= 0 {
        return;
    }
    fill_rect_blend(surface, RectI { x: r.x, y: r.y, w: r.w, h: t }, clip, color);
    fill_rect_blend(
        surface,
        RectI {
            x: r.x,
            y: r.bottom() - t,
            w: r.w,
            h: t,
        },
        clip,
        color,
    );
    fill_rect_blend(surface, RectI { x: r.x, y: r.y, w: t, h: r.h }, clip, color);
    fill_rect_blend(
        surface,
        RectI {
            x: r.right() - t,
            y: r.y,
            w: t,
            h: r.h,
        },
        clip,
        color,
    );
}

pub fn draw_disc(surface: &mut DibSurface, cx: f32, cy: f32, r: f32, clip: RectI, color: Color) {
    let min_x = ((cx - r - 1.0).floor() as i32).max(clip.x);
    let max_x = ((cx + r + 1.0).ceil() as i32).min(clip.right() - 1);
    let min_y = ((cy - r - 1.0).floor() as i32).max(clip.y);
    let max_y = ((cy + r + 1.0).ceil() as i32).min(clip.bottom() - 1);
    let w = surface.width as usize;
    let px = surface.pixels_mut();
    for y in min_y..=max_y {
        let dy = y as f32 + 0.5 - cy;
        let row = (y as usize) * w;
        for x in min_x..=max_x {
            let dx = x as f32 + 0.5 - cx;
            let dist = (dx * dx + dy * dy).sqrt();
            let cov = (r + 0.5 - dist).clamp(0.0, 1.0);
            if cov > 0.0 {
                blend_pixel(&mut px[row + x as usize], color, cov);
            }
        }
    }
}

pub fn draw_disc_ring(
    surface: &mut DibSurface,
    cx: f32,
    cy: f32,
    r: f32,
    thickness: f32,
    clip: RectI,
    color: Color,
) {
    let half_t = (thickness * 0.5).max(0.5);
    let outer = r + half_t + 1.0;
    let min_x = ((cx - outer).floor() as i32).max(clip.x);
    let max_x = ((cx + outer).ceil() as i32).min(clip.right() - 1);
    let min_y = ((cy - outer).floor() as i32).max(clip.y);
    let max_y = ((cy + outer).ceil() as i32).min(clip.bottom() - 1);
    let w = surface.width as usize;
    let px = surface.pixels_mut();
    for y in min_y..=max_y {
        let dy = y as f32 + 0.5 - cy;
        let row = (y as usize) * w;
        for x in min_x..=max_x {
            let dx = x as f32 + 0.5 - cx;
            let dist = (dx * dx + dy * dy).sqrt();
            let cov = (half_t + 0.5 - (dist - r).abs()).clamp(0.0, 1.0);
            if cov > 0.0 {
                blend_pixel(&mut px[row + x as usize], color, cov);
            }
        }
    }
}

pub fn draw_ellipse(
    surface: &mut DibSurface,
    rect: RectI,
    clip: RectI,
    color: Color,
    thickness: f32,
    filled: bool,
) {
    if rect.w <= 1 || rect.h <= 1 {
        return;
    }
    let rx = rect.w as f32 * 0.5;
    let ry = rect.h as f32 * 0.5;
    let cx = rect.x as f32 + rx;
    let cy = rect.y as f32 + ry;
    let half_t = (thickness * 0.5).max(0.5);

    let bounds = rect.inflate(half_t.ceil() as i32 + 2).clamp_to(clip);
    let w = surface.width as usize;
    let px = surface.pixels_mut();

    for y in bounds.y..bounds.bottom() {
        let dy = (y as f32 + 0.5 - cy) / ry;
        let row = (y as usize) * w;
        for x in bounds.x..bounds.right() {
            let dx = (x as f32 + 0.5 - cx) / rx;
            let d = (dx * dx + dy * dy).sqrt();
            // Approximate Euclidean distance to ellipse boundary using gradient magnitude.
            let gx = dx / rx;
            let gy = dy / ry;
            let grad = (gx * gx + gy * gy).sqrt().max(1e-5);
            let signed_dist = (d - 1.0) / grad;

            let cov = if filled {
                (0.5 - signed_dist).clamp(0.0, 1.0)
            } else {
                (half_t + 0.5 - signed_dist.abs()).clamp(0.0, 1.0)
            };
            if cov > 0.0 {
                blend_pixel(&mut px[row + x as usize], color, cov);
            }
        }
    }
}

pub fn draw_thick_line(
    surface: &mut DibSurface,
    p0: PointI,
    p1: PointI,
    clip: RectI,
    color: Color,
    thickness: f32,
) {
    let half_t = (thickness * 0.5).max(0.6);
    let pad = half_t.ceil() as i32 + 2;
    let bounds = RectI::from_points(p0.x, p0.y, p1.x, p1.y)
        .inflate(pad)
        .clamp_to(clip);
    if bounds.is_empty() {
        return;
    }

    let x0 = p0.x as f32 + 0.5;
    let y0 = p0.y as f32 + 0.5;
    let x1 = p1.x as f32 + 0.5;
    let y1 = p1.y as f32 + 0.5;
    let vx = x1 - x0;
    let vy = y1 - y0;
    let len_sq = vx * vx + vy * vy;

    let w = surface.width as usize;
    let px = surface.pixels_mut();

    for y in bounds.y..bounds.bottom() {
        let py = y as f32 + 0.5;
        let row = (y as usize) * w;
        for x in bounds.x..bounds.right() {
            let px_f = x as f32 + 0.5;
            let t = if len_sq > 1e-4 {
                (((px_f - x0) * vx + (py - y0) * vy) / len_sq).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let proj_x = x0 + t * vx;
            let proj_y = y0 + t * vy;
            let dist = ((px_f - proj_x).powi(2) + (py - proj_y).powi(2)).sqrt();
            let cov = (half_t + 0.5 - dist).clamp(0.0, 1.0);
            if cov > 0.0 {
                blend_pixel(&mut px[row + x as usize], color, cov);
            }
        }
    }
}

fn draw_arrow_head(
    surface: &mut DibSurface,
    start: PointI,
    end: PointI,
    clip: RectI,
    color: Color,
    thickness: f32,
) {
    let dx = (end.x - start.x) as f32;
    let dy = (end.y - start.y) as f32;
    let len = (dx * dx + dy * dy).sqrt();
    if len < 4.0 {
        return;
    }
    let ux = dx / len;
    let uy = dy / len;
    let head_len = (thickness * 4.2).clamp(12.0, 26.0);
    let head_w = head_len * 0.55;

    let bx = end.x as f32 - ux * head_len;
    let by = end.y as f32 - uy * head_len;
    let left = PointI {
        x: (bx - uy * head_w).round() as i32,
        y: (by + ux * head_w).round() as i32,
    };
    let right = PointI {
        x: (bx + uy * head_w).round() as i32,
        y: (by - ux * head_w).round() as i32,
    };

    draw_thick_line(surface, end, left, clip, color, thickness);
    draw_thick_line(surface, end, right, clip, color, thickness);
}

/// Fast 2-pass separable box blur on `rect` using a single reusable scratch buffer.
pub fn apply_box_blur(
    surface: &mut DibSurface,
    rect: RectI,
    radius: i32,
    scratch: &mut RasterScratch,
) {
    if rect.w <= 1 || rect.h <= 1 {
        return;
    }
    let r = radius.clamp(2, 24);
    let rw = rect.w as usize;
    let rh = rect.h as usize;
    let surf_w = surface.width as usize;

    scratch.blur_tmp.resize(rw * rh, 0);
    let px = surface.pixels_mut();

    // Horizontal pass: surface -> blur_tmp
    for y in 0..rh {
        let src_row = (rect.y as usize + y) * surf_w + rect.x as usize;
        let dst_row = y * rw;
        for x in 0..rw {
            let x0 = x.saturating_sub(r as usize);
            let x1 = (x + r as usize).min(rw - 1);
            let count = (x1 - x0 + 1) as u32;
            let (mut sb, mut sg, mut sr) = (0u32, 0u32, 0u32);
            for k in x0..=x1 {
                let c = px[src_row + k];
                sb += c & 0xFF;
                sg += (c >> 8) & 0xFF;
                sr += (c >> 16) & 0xFF;
            }
            scratch.blur_tmp[dst_row + x] =
                0xFF00_0000 | ((sr / count) << 16) | ((sg / count) << 8) | (sb / count);
        }
    }

    // Vertical pass: blur_tmp -> surface
    for x in 0..rw {
        for y in 0..rh {
            let y0 = y.saturating_sub(r as usize);
            let y1 = (y + r as usize).min(rh - 1);
            let count = (y1 - y0 + 1) as u32;
            let (mut sb, mut sg, mut sr) = (0u32, 0u32, 0u32);
            for k in y0..=y1 {
                let c = scratch.blur_tmp[k * rw + x];
                sb += c & 0xFF;
                sg += (c >> 8) & 0xFF;
                sr += (c >> 16) & 0xFF;
            }
            let dst_idx = (rect.y as usize + y) * surf_w + (rect.x as usize + x);
            px[dst_idx] = 0xFF00_0000 | ((sr / count) << 16) | ((sg / count) << 8) | (sb / count);
        }
    }
}

/// Draws crisp ClearType text directly onto the `DibSurface` using Win32 GDI.
/// Zero external font-parsing crates or glyph atlas RAM needed.
pub fn draw_gdi_text(
    surface: &DibSurface,
    rect: RectI,
    text: &str,
    color: Color,
    font_size: i32,
    bold: bool,
    centered: bool,
) {
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    if wide.is_empty() {
        return;
    }
    let face: Vec<u16> = "Segoe UI\0".encode_utf16().collect();
    unsafe {
        let weight = if bold { FW_BOLD.0 } else { FW_NORMAL.0 };
        let hfont = CreateFontW(
            -font_size,
            0,
            0,
            0,
            weight as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET.0 as u32,
            OUT_DEFAULT_PRECIS.0 as u32,
            0,
            CLEARTYPE_QUALITY.0 as u32,
            (DEFAULT_PITCH.0 | FF_SWISS.0) as u32,
            windows::core::PCWSTR(face.as_ptr()),
        );
        let old_font = SelectObject(surface.mem_dc, hfont);
        let _ = SetBkMode(surface.mem_dc, TRANSPARENT);
        let _ = SetTextColor(surface.mem_dc, windows::Win32::Foundation::COLORREF(color.to_colorref()));

        let mut rc = RECT {
            left: rect.x,
            top: rect.y,
            right: rect.right(),
            bottom: rect.bottom(),
        };
        let flags = if centered {
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOCLIP
        } else {
            DT_LEFT | DT_SINGLELINE | DT_NOCLIP
        };
        let _ = DrawTextW(surface.mem_dc, &mut wide, &mut rc, flags);

        SelectObject(surface.mem_dc, old_font);
        let _ = DeleteObject(hfont);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undo_redo_preserves_arena_and_number_counter() {
        let mut stack = AnnotationStack::new();
        assert_eq!(stack.next_marker_value(), 1);
        stack.push(Annotation {
            color: PALETTE[0],
            thickness: 2.0,
            data: AnnotationData::Number {
                center: PointI { x: 10, y: 10 },
                value: 1,
            },
        });
        assert_eq!(stack.next_marker_value(), 2);
        assert!(stack.can_undo());
        assert!(!stack.can_redo());

        stack.undo();
        assert_eq!(stack.next_marker_value(), 1);
        assert!(stack.can_redo());

        stack.redo();
        assert_eq!(stack.next_marker_value(), 2);
        assert_eq!(stack.active().len(), 1);
    }
}
