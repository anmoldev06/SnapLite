//! Minimal modern Light UI: selection overlay, resize handles, floating compact
//! toolbar with procedural crisp icons, Smart Color Picker loupe, and toast notifications.

use crate::annotations::{
    draw_disc, draw_disc_ring, draw_gdi_text, draw_thick_line, fill_rect_blend, stroke_rect,
    Color, PointI, ToolKind, PALETTE,
};
use crate::capture::{DibSurface, RectI};

#[derive(Debug, Clone, Copy)]
pub struct ThemePalette {
    pub bg: Color,
    pub bg_hover: Color,
    pub bg_active: Color,
    pub border: Color,
    pub text: Color,
    pub muted: Color,
    pub accent: Color,
}

pub fn theme_palette() -> ThemePalette {
    ThemePalette {
        bg: Color::rgba(255, 255, 255, 250),
        bg_hover: Color::rgba(235, 239, 246, 255),
        bg_active: Color::rgba(46, 114, 245, 255),
        border: Color::rgba(214, 219, 230, 255),
        text: Color::rgb(26, 30, 38),
        muted: Color::rgb(112, 120, 136),
        accent: Color::rgb(46, 114, 245),
    }
}

/// Actions triggered by clicking toolbar buttons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolbarAction {
    Tool(ToolKind),
    Color(Color),
    Undo,
    Redo,
    QuickSave,
}

#[derive(Debug, Clone, Copy)]
pub struct ToolbarButton {
    pub rect: RectI,
    pub action: ToolbarAction,
    pub active: bool,
    pub enabled: bool,
}

pub const TOOLBAR_HEIGHT: i32 = 38;
const BTN_SIZE: i32 = 28;
const BTN_GAP: i32 = 3;

/// Computes compact floating toolbar layout clamped to `monitor_rect`.
pub fn layout_toolbar(
    selection: RectI,
    monitor_rect: RectI,
    active_tool: ToolKind,
    active_color: Color,
    can_undo: bool,
    can_redo: bool,
) -> (RectI, Vec<ToolbarButton>) {
    let tools = [
        ToolKind::Arrow,
        ToolKind::Line,
        ToolKind::Rect,
        ToolKind::FilledRect,
        ToolKind::Circle,
        ToolKind::FilledCircle,
        ToolKind::Freehand,
        ToolKind::Highlight,
        ToolKind::Text,
        ToolKind::Number,
        ToolKind::Blur,
        ToolKind::ColorPicker,
    ];

    let utility = [
        (ToolbarAction::Undo, can_undo),
        (ToolbarAction::Redo, can_redo),
        (ToolbarAction::QuickSave, true),
    ];
    let total_btns = tools.len() + utility.len();
    let palette_w = (PALETTE.len() as i32) * 18 + 8;
    let total_w = 8 + (total_btns as i32) * (BTN_SIZE + BTN_GAP) + palette_w + 8;

    let mut bar_x = selection.right() - total_w;
    if bar_x < monitor_rect.x + 8 {
        bar_x = (selection.x).max(monitor_rect.x + 8);
    }
    if bar_x + total_w > monitor_rect.right() - 8 {
        bar_x = (monitor_rect.right() - 8 - total_w).max(monitor_rect.x + 8);
    }

    let mut bar_y = selection.bottom() + 8;
    if bar_y + TOOLBAR_HEIGHT > monitor_rect.bottom() - 8 {
        bar_y = selection.y - TOOLBAR_HEIGHT - 8;
    }
    if bar_y < monitor_rect.y + 8 {
        bar_y = (selection.bottom() - TOOLBAR_HEIGHT - 8).max(monitor_rect.y + 8);
    }

    let bar_rect = RectI {
        x: bar_x,
        y: bar_y,
        w: total_w,
        h: TOOLBAR_HEIGHT,
    };

    let mut buttons = Vec::with_capacity(total_btns + PALETTE.len());
    let mut cx = bar_x + 6;
    let cy = bar_y + (TOOLBAR_HEIGHT - BTN_SIZE) / 2;

    for t in tools {
        buttons.push(ToolbarButton {
            rect: RectI {
                x: cx,
                y: cy,
                w: BTN_SIZE,
                h: BTN_SIZE,
            },
            action: ToolbarAction::Tool(t),
            active: active_tool == t,
            enabled: true,
        });
        cx += BTN_SIZE + BTN_GAP;
    }

    cx += 4;
    for &c in &PALETTE {
        buttons.push(ToolbarButton {
            rect: RectI {
                x: cx,
                y: bar_y + (TOOLBAR_HEIGHT - 14) / 2,
                w: 14,
                h: 14,
            },
            action: ToolbarAction::Color(c),
            active: active_color == c,
            enabled: true,
        });
        cx += 18;
    }
    cx += 6;
    for (act, enabled) in utility {
        buttons.push(ToolbarButton {
            rect: RectI {
                x: cx,
                y: cy,
                w: BTN_SIZE,
                h: BTN_SIZE,
            },
            action: act,
            active: false,
            enabled,
        });
        cx += BTN_SIZE + BTN_GAP;
    }

    (bar_rect, buttons)
}

/// Dims everything outside `sel` on `surface` in a single fast pass over the 4 surrounding strips.
pub fn apply_dim_outside_selection(surface: &mut DibSurface, sel: RectI) {
    let w = surface.width;
    let h = surface.height;
    let clamped = sel.clamp_to(RectI { x: 0, y: 0, w, h });
    let px = surface.pixels_mut();

    let dim_strip = |px: &mut [u32], x0: i32, y0: i32, x1: i32, y1: i32, stride: i32| {
        for y in y0..y1 {
            let row = (y * stride) as usize;
            for x in x0..x1 {
                let idx = row + x as usize;
                let c = px[idx];
                // Fast ~50% darken via bit-shift + mask (zero division!).
                px[idx] = ((c >> 1) & 0x007F_7F7F) | 0xFF00_0000;
            }
        }
    };

    if clamped.is_empty() {
        dim_strip(px, 0, 0, w, h, w);
        return;
    }
    // Top strip
    dim_strip(px, 0, 0, w, clamped.y, w);
    // Bottom strip
    dim_strip(px, 0, clamped.bottom(), w, h, w);
    // Left strip
    dim_strip(px, 0, clamped.y, clamped.x, clamped.bottom(), w);
    // Right strip
    dim_strip(px, clamped.right(), clamped.y, w, clamped.bottom(), w);
}

/// Draws the selection rectangle border, 8 resize handles, and dimension badge.
pub fn draw_selection_chrome(surface: &mut DibSurface, sel: RectI, palette: ThemePalette) {
    if sel.is_empty() {
        return;
    }
    let full_clip = RectI {
        x: 0,
        y: 0,
        w: surface.width,
        h: surface.height,
    };
    stroke_rect(surface, sel, full_clip, palette.accent, 1);

    let handles = selection_handles(sel);
    for hrect in handles {
        fill_rect_blend(surface, hrect, full_clip, Color::rgb(255, 255, 255));
        stroke_rect(surface, hrect, full_clip, palette.accent, 1);
    }

    // Dimension badge above top-left of selection
    let label = format!("{} × {}", sel.w, sel.h);
    let badge_w = (label.len() as i32) * 8 + 14;
    let badge_h = 22;
    let bx = sel.x.max(4);
    let by = if sel.y >= badge_h + 6 {
        sel.y - badge_h - 4
    } else {
        sel.y + 4
    };
    let badge = RectI {
        x: bx,
        y: by,
        w: badge_w,
        h: badge_h,
    };
    fill_rect_blend(surface, badge, full_clip, palette.bg);
    stroke_rect(surface, badge, full_clip, palette.border, 1);
    draw_gdi_text(surface, badge, &label, palette.text, 12, true, true);
}

pub fn selection_handles(sel: RectI) -> [RectI; 8] {
    let hs = 7;
    let half = hs / 2;
    let mx = sel.x + sel.w / 2;
    let my = sel.y + sel.h / 2;
    [
        RectI { x: sel.x - half, y: sel.y - half, w: hs, h: hs },         // NW
        RectI { x: mx - half, y: sel.y - half, w: hs, h: hs },            // N
        RectI { x: sel.right() - half, y: sel.y - half, w: hs, h: hs }, // NE
        RectI { x: sel.right() - half, y: my - half, w: hs, h: hs },    // E
        RectI { x: sel.right() - half, y: sel.bottom() - half, w: hs, h: hs }, // SE
        RectI { x: mx - half, y: sel.bottom() - half, w: hs, h: hs },   // S
        RectI { x: sel.x - half, y: sel.bottom() - half, w: hs, h: hs },// SW
        RectI { x: sel.x - half, y: my - half, w: hs, h: hs },          // W
    ]
}

/// Renders the floating toolbar and crisp vector icons.
pub fn draw_toolbar(
    surface: &mut DibSurface,
    bar_rect: RectI,
    buttons: &[ToolbarButton],
    hovered_idx: Option<usize>,
    palette: ThemePalette,
) {
    let full_clip = RectI {
        x: 0,
        y: 0,
        w: surface.width,
        h: surface.height,
    };
    fill_rect_blend(surface, bar_rect, full_clip, palette.bg);
    stroke_rect(surface, bar_rect, full_clip, palette.border, 1);

    for (i, btn) in buttons.iter().enumerate() {
        let is_hover = hovered_idx == Some(i) && btn.enabled;
        match btn.action {
            ToolbarAction::Color(c) => {
                let cx = btn.rect.x as f32 + btn.rect.w as f32 * 0.5;
                let cy = btn.rect.y as f32 + btn.rect.h as f32 * 0.5;
                draw_disc(surface, cx, cy, 6.0, full_clip, c);
                if btn.active {
                    draw_disc_ring(surface, cx, cy, 7.5, 1.5, full_clip, palette.text);
                }
            }
            _ => {
                if btn.active {
                    fill_rect_blend(surface, btn.rect, full_clip, palette.bg_active);
                } else if is_hover {
                    fill_rect_blend(surface, btn.rect, full_clip, palette.bg_hover);
                }
                let icon_col = if !btn.enabled {
                    palette.muted
                } else if btn.active {
                    Color::rgb(255, 255, 255)
                } else {
                    palette.text
                };
                draw_button_icon(surface, btn.rect, btn.action, icon_col, full_clip);
            }
        }
    }
}

fn draw_button_icon(
    surface: &mut DibSurface,
    r: RectI,
    action: ToolbarAction,
    color: Color,
    clip: RectI,
) {
    let cx = r.x + r.w / 2;
    let cy = r.y + r.h / 2;
    match action {
        ToolbarAction::Tool(ToolKind::Arrow) => {
            draw_thick_line(
                surface,
                PointI { x: r.x + 7, y: r.bottom() - 7 },
                PointI { x: r.right() - 7, y: r.y + 7 },
                clip,
                color,
                1.8,
            );
            draw_thick_line(
                surface,
                PointI { x: r.right() - 7, y: r.y + 7 },
                PointI { x: r.right() - 13, y: r.y + 7 },
                clip,
                color,
                1.8,
            );
            draw_thick_line(
                surface,
                PointI { x: r.right() - 7, y: r.y + 7 },
                PointI { x: r.right() - 7, y: r.y + 13 },
                clip,
                color,
                1.8,
            );
        }
        ToolbarAction::Tool(ToolKind::Line) => {
            draw_thick_line(
                surface,
                PointI { x: r.x + 7, y: r.bottom() - 7 },
                PointI { x: r.right() - 7, y: r.y + 7 },
                clip,
                color,
                1.8,
            );
        }
        ToolbarAction::Tool(ToolKind::Rect) => {
            stroke_rect(surface, r.inflate(-6), clip, color, 2);
        }
        ToolbarAction::Tool(ToolKind::FilledRect) => {
            fill_rect_blend(surface, r.inflate(-7), clip, color);
        }
        ToolbarAction::Tool(ToolKind::Circle) => {
            draw_disc_ring(surface, cx as f32, cy as f32, 7.0, 1.8, clip, color);
        }
        ToolbarAction::Tool(ToolKind::FilledCircle) => {
            draw_disc(surface, cx as f32, cy as f32, 7.0, clip, color);
        }
        ToolbarAction::Tool(ToolKind::Freehand) => {
            // Tilted pen body + nib
            draw_thick_line(
                surface,
                PointI { x: r.x + 8, y: r.bottom() - 8 },
                PointI { x: r.right() - 7, y: r.y + 7 },
                clip,
                color,
                2.2,
            );
            draw_thick_line(
                surface,
                PointI { x: r.x + 6, y: r.bottom() - 6 },
                PointI { x: r.x + 9, y: r.bottom() - 9 },
                clip,
                color,
                1.4,
            );
        }
        ToolbarAction::Tool(ToolKind::Highlight) => {
            // Marker stroke + underline
            draw_thick_line(
                surface,
                PointI { x: r.x + 7, y: r.bottom() - 10 },
                PointI { x: r.right() - 7, y: r.y + 7 },
                clip,
                color,
                4.0,
            );
            draw_thick_line(
                surface,
                PointI { x: r.x + 6, y: r.bottom() - 6 },
                PointI { x: r.right() - 6, y: r.bottom() - 6 },
                clip,
                color,
                1.6,
            );
        }
        ToolbarAction::Tool(ToolKind::Text) => {
            // Crisp vector 'T'
            draw_thick_line(
                surface,
                PointI { x: r.x + 7, y: r.y + 7 },
                PointI { x: r.right() - 7, y: r.y + 7 },
                clip,
                color,
                2.0,
            );
            draw_thick_line(
                surface,
                PointI { x: cx, y: r.y + 7 },
                PointI { x: cx, y: r.bottom() - 7 },
                clip,
                color,
                2.0,
            );
        }
        ToolbarAction::Tool(ToolKind::Number) => {
            draw_disc_ring(surface, cx as f32, cy as f32, 8.0, 1.5, clip, color);
            draw_gdi_text(surface, r, "1", color, 12, true, true);
        }
        ToolbarAction::Tool(ToolKind::Blur) => {
            // Crisp 4x4 checkerboard / pixelate-blur grid inside frame
            let box_r = r.inflate(-6);
            stroke_rect(surface, box_r, clip, color, 1);
            let cell = 3;
            let start_x = box_r.x + 2;
            let start_y = box_r.y + 2;
            for row in 0..4 {
                for col in 0..4 {
                    if (row + col) % 2 == 0 {
                        fill_rect_blend(
                            surface,
                            RectI {
                                x: start_x + col * cell,
                                y: start_y + row * cell,
                                w: cell,
                                h: cell,
                            },
                            clip,
                            color,
                        );
                    }
                }
            }
        }
        ToolbarAction::Tool(ToolKind::ColorPicker) => {
            // Eyedropper pipette: bulb + collar + tube + tip
            draw_disc(surface, (r.right() - 8) as f32, (r.y + 8) as f32, 2.8, clip, color);
            draw_thick_line(
                surface,
                PointI { x: r.right() - 12, y: r.y + 8 },
                PointI { x: r.right() - 8, y: r.y + 12 },
                clip,
                color,
                1.8,
            );
            draw_thick_line(
                surface,
                PointI { x: r.x + 7, y: r.bottom() - 7 },
                PointI { x: r.right() - 10, y: r.y + 10 },
                clip,
                color,
                2.0,
            );
        }
        ToolbarAction::Undo => {
            // Vector curved undo arrow pointing left
            draw_thick_line(
                surface,
                PointI { x: r.x + 7, y: cy - 2 },
                PointI { x: r.right() - 8, y: cy - 2 },
                clip,
                color,
                1.8,
            );
            draw_thick_line(
                surface,
                PointI { x: r.right() - 8, y: cy - 2 },
                PointI { x: r.right() - 8, y: cy + 5 },
                clip,
                color,
                1.8,
            );
            draw_thick_line(
                surface,
                PointI { x: r.x + 7, y: cy - 2 },
                PointI { x: r.x + 12, y: cy - 7 },
                clip,
                color,
                1.8,
            );
            draw_thick_line(
                surface,
                PointI { x: r.x + 7, y: cy - 2 },
                PointI { x: r.x + 12, y: cy + 3 },
                clip,
                color,
                1.8,
            );
        }
        ToolbarAction::Redo => {
            // Vector curved redo arrow pointing right
            draw_thick_line(
                surface,
                PointI { x: r.x + 8, y: cy - 2 },
                PointI { x: r.right() - 7, y: cy - 2 },
                clip,
                color,
                1.8,
            );
            draw_thick_line(
                surface,
                PointI { x: r.x + 8, y: cy - 2 },
                PointI { x: r.x + 8, y: cy + 5 },
                clip,
                color,
                1.8,
            );
            draw_thick_line(
                surface,
                PointI { x: r.right() - 7, y: cy - 2 },
                PointI { x: r.right() - 12, y: cy - 7 },
                clip,
                color,
                1.8,
            );
            draw_thick_line(
                surface,
                PointI { x: r.right() - 7, y: cy - 2 },
                PointI { x: r.right() - 12, y: cy + 3 },
                clip,
                color,
                1.8,
            );
        }
        ToolbarAction::QuickSave => {
            // Classic floppy-disk save icon
            let box_r = r.inflate(-6);
            stroke_rect(surface, box_r, clip, color, 2);
            fill_rect_blend(
                surface,
                RectI { x: box_r.x + 4, y: box_r.y + 2, w: box_r.w - 8, h: 4 },
                clip,
                color,
            );
            stroke_rect(
                surface,
                RectI { x: box_r.x + 4, y: box_r.bottom() - 6, w: box_r.w - 8, h: 5 },
                clip,
                color,
                1,
            );
        }
        ToolbarAction::Color(_) | ToolbarAction::Tool(ToolKind::Select) => {}
    }
}

/// Draws a compact Smart Color Picker HUD near the cursor showing HEX + RGB + color swatch.
pub fn draw_color_hud(
    surface: &mut DibSurface,
    raw_capture: &DibSurface,
    cursor: PointI,
    palette: ThemePalette,
) {
    if cursor.x < 0 || cursor.y < 0 || cursor.x >= raw_capture.width || cursor.y >= raw_capture.height {
        return;
    }
    let idx = (cursor.y as usize) * (raw_capture.width as usize) + (cursor.x as usize);
    let color = Color::from_bgra_u32(raw_capture.pixels()[idx]);
    let hex = color.hex_string();
    let rgb = color.rgb_string();

    let hud_w = 156;
    let hud_h = 42;
    let hx = if cursor.x + 18 + hud_w < surface.width {
        cursor.x + 18
    } else {
        cursor.x - hud_w - 14
    };
    let hy = if cursor.y + 18 + hud_h < surface.height {
        cursor.y + 18
    } else {
        cursor.y - hud_h - 14
    };

    let full_clip = RectI {
        x: 0,
        y: 0,
        w: surface.width,
        h: surface.height,
    };
    let hud = RectI {
        x: hx,
        y: hy,
        w: hud_w,
        h: hud_h,
    };
    fill_rect_blend(surface, hud, full_clip, palette.bg);
    stroke_rect(surface, hud, full_clip, palette.border, 1);

    let swatch = RectI {
        x: hx + 8,
        y: hy + 8,
        w: 24,
        h: 24,
    };
    fill_rect_blend(surface, swatch, full_clip, color);
    stroke_rect(surface, swatch, full_clip, palette.border, 1);

    draw_gdi_text(
        surface,
        RectI { x: hx + 40, y: hy + 5, w: 110, h: 16 },
        &hex,
        palette.text,
        12,
        true,
        false,
    );
    draw_gdi_text(
        surface,
        RectI { x: hx + 40, y: hy + 21, w: 110, h: 16 },
        &rgb,
        palette.muted,
        11,
        false,
        false,
    );
}

/// Draws a non-blocking toast notification at the top center of the primary monitor.
pub fn draw_toast(surface: &mut DibSurface, monitor: RectI, message: &str, palette: ThemePalette) {
    let w = ((message.len() as i32) * 8 + 32).clamp(180, 520);
    let h = 34;
    let rect = RectI {
        x: monitor.x + (monitor.w - w) / 2,
        y: monitor.y + 20,
        w,
        h,
    };
    let full_clip = RectI {
        x: 0,
        y: 0,
        w: surface.width,
        h: surface.height,
    };
    fill_rect_blend(surface, rect, full_clip, palette.bg);
    stroke_rect(surface, rect, full_clip, palette.accent, 1);
    draw_gdi_text(surface, rect, message, palette.text, 13, true, true);
}
