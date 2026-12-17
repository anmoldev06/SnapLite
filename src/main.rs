#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod annotations;
mod capture;
mod clipboard;
mod config;
mod storage;
mod tray;
mod ui;

use annotations::{
    render_annotations, Annotation, AnnotationData, AnnotationStack, Color, PointI,
    RasterScratch, ToolKind, PALETTE,
};
use capture::{
    active_window_and_monitor, capture_rect, capture_virtual_screen, monitor_rects,
    visible_window_rects, DibSurface, RectI,
};
use config::{ColorCopyMode, Config};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tray::{open_folder_in_explorer, start_tray_and_hotkeys, AppCommand, CaptureMode};
use ui::{
    apply_dim_outside_selection, draw_color_hud, draw_selection_chrome, draw_toast, draw_toolbar,
    layout_toolbar, selection_handles, theme_palette, ToolbarAction, ToolbarButton,
};
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HWND};
use windows::Win32::System::Threading::{AttachThreadInput, CreateMutexW, GetCurrentThreadId};
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, SetFocus, VK_CONTROL, VK_SHIFT};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, GetForegroundWindow, GetWindowThreadProcessId, SetForegroundWindow,
};
use winit::application::ApplicationHandler;
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, KeyCode, ModifiersState, NamedKey, PhysicalKey};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::{CursorIcon, Window, WindowId, WindowLevel};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DragMode {
    None,
    CreatingSelection { anchor: PointI },
    MovingSelection { offset: PointI },
    ResizingHandle { handle_idx: usize },
    DrawingAnnotation { start: PointI },
}

struct TextDraft {
    pos: PointI,
    text: String,
}

struct OverlaySession {
    window: Window,
    hwnd: HWND,
    virtual_bounds: RectI,
    monitors: Vec<RectI>,
    window_rects: Vec<RectI>,
    raw_capture: DibSurface,
    compose_surface: DibSurface,
    scratch: RasterScratch,

    selection: RectI,
    has_selection: bool,
    drag: DragMode,
    cursor: PointI,
    modifiers: ModifiersState,

    active_tool: ToolKind,
    active_color: Color,
    thickness: f32,
    annotations: AnnotationStack,
    live_preview: Option<Annotation>,
    text_draft: Option<TextDraft>,

    toolbar_rect: RectI,
    toolbar_buttons: Vec<ToolbarButton>,
    hovered_btn: Option<usize>,

    toast: Option<(String, Instant)>,
    last_saved_path: Option<PathBuf>,
    in_modal_dialog: bool,
    has_received_focus: bool,
    needs_redraw: bool,
}

impl OverlaySession {
    fn new(
        event_loop: &ActiveEventLoop,
        mode: CaptureMode,
    ) -> Result<Self, String> {
        let (virtual_bounds, raw_capture, selection, has_selection) = match mode {
            CaptureMode::ActiveWindow => {
                let (mon_bounds, win_rect) = active_window_and_monitor();
                let surf = capture_rect(mon_bounds)?;
                let has = win_rect.is_some();
                (mon_bounds, surf, win_rect.unwrap_or_default(), has)
            }
            CaptureMode::Fullscreen => {
                let (vb, surf) = capture_virtual_screen()?;
                let sel = RectI {
                    x: 0,
                    y: 0,
                    w: vb.w,
                    h: vb.h,
                };
                (vb, surf, sel, true)
            }
            CaptureMode::Region => {
                let (vb, surf) = capture_virtual_screen()?;
                (vb, surf, RectI::default(), false)
            }
        };

        let monitors = monitor_rects()
            .into_iter()
            .map(|r| RectI {
                x: r.x - virtual_bounds.x,
                y: r.y - virtual_bounds.y,
                w: r.w,
                h: r.h,
            })
            .filter(|r| !r.clamp_to(RectI { x: 0, y: 0, w: virtual_bounds.w, h: virtual_bounds.h }).is_empty())
            .collect::<Vec<_>>();
        let monitors = if monitors.is_empty() {
            vec![RectI {
                x: 0,
                y: 0,
                w: virtual_bounds.w,
                h: virtual_bounds.h,
            }]
        } else {
            monitors
        };
        let window_rects = visible_window_rects(virtual_bounds);
        let compose_surface = DibSurface::new(raw_capture.width, raw_capture.height)?;

        let attrs = Window::default_attributes()
            .with_title("SnapLite Overlay")
            .with_decorations(false)
            .with_resizable(false)
            .with_window_level(WindowLevel::AlwaysOnTop)
            .with_position(PhysicalPosition::new(virtual_bounds.x, virtual_bounds.y))
            .with_inner_size(PhysicalSize::new(
                virtual_bounds.w as u32,
                virtual_bounds.h as u32,
            ));

        let window = event_loop
            .create_window(attrs)
            .map_err(|e| format!("create_window failed: {e}"))?;

        let hwnd = match window.window_handle().map_err(|e| e.to_string())?.as_raw() {
            RawWindowHandle::Win32(h) => HWND(h.hwnd.get() as *mut std::ffi::c_void),
            _ => return Err("Unsupported window handle".into()),
        };

        window.set_cursor(CursorIcon::Crosshair);
        force_focus_hwnd(hwnd);
        let _ = window.focus_window();

        Ok(Self {
            window,
            hwnd,
            virtual_bounds,
            monitors,
            window_rects,
            raw_capture,
            compose_surface,
            scratch: RasterScratch::default(),
            selection,
            has_selection,
            drag: DragMode::None,
            cursor: PointI { x: 0, y: 0 },
            modifiers: ModifiersState::empty(),
            active_tool: ToolKind::Arrow,
            active_color: PALETTE[0],
            thickness: 3.0,
            annotations: AnnotationStack::new(),
            live_preview: None,
            text_draft: None,
            toolbar_rect: RectI::default(),
            toolbar_buttons: Vec::new(),
            hovered_btn: None,
            toast: None,
            last_saved_path: None,
            in_modal_dialog: false,
            has_received_focus: false,
            needs_redraw: true,
        })
    }

    fn active_monitor(&self, pt: PointI) -> RectI {
        self.monitors
            .iter()
            .copied()
            .find(|m| m.contains(pt.x, pt.y))
            .unwrap_or_else(|| self.monitors[0])
    }

    fn show_toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now() + Duration::from_secs(2)));
        self.needs_redraw = true;
        self.window.request_redraw();
    }

    /// Renders the composed frame onto `compose_surface` and blits to the overlay HWND.
    fn render(&mut self, cfg: &Config) {
        let full = RectI {
            x: 0,
            y: 0,
            w: self.compose_surface.width,
            h: self.compose_surface.height,
        };
        self.compose_surface.copy_from(&self.raw_capture);

        let palette = theme_palette(cfg.theme);

        // Render committed annotations + live preview inside/over capture.
        let draft_ann = self.text_draft.as_ref().map(|d| Annotation {
            color: self.active_color,
            thickness: self.thickness,
            data: AnnotationData::Text {
                pos: d.pos,
                text: format!("{}|", d.text),
                font_size: 18,
            },
        });
        let preview_ref = self.live_preview.as_ref().or(draft_ann.as_ref());
        render_annotations(
            &mut self.compose_surface,
            &self.annotations,
            preview_ref,
            full,
            &mut self.scratch,
        );

        if self.has_selection && !self.selection.is_empty() {
            apply_dim_outside_selection(&mut self.compose_surface, self.selection);
            draw_selection_chrome(&mut self.compose_surface, self.selection, palette);

            if !matches!(self.drag, DragMode::CreatingSelection { .. }) {
                let mon = self.active_monitor(PointI {
                    x: self.selection.x + self.selection.w / 2,
                    y: self.selection.y + self.selection.h / 2,
                });
                let (bar_rect, buttons) = layout_toolbar(
                    self.selection,
                    mon,
                    self.active_tool,
                    self.active_color,
                    self.annotations.can_undo(),
                    self.annotations.can_redo(),
                );
                self.toolbar_rect = bar_rect;
                self.toolbar_buttons = buttons;
                draw_toolbar(
                    &mut self.compose_surface,
                    self.toolbar_rect,
                    &self.toolbar_buttons,
                    self.hovered_btn,
                    palette,
                );
            }
        } else {
            apply_dim_outside_selection(&mut self.compose_surface, RectI::default());
            // Subtle hover snap outline for window capture discovery.
            if let Some(hovered_win) = self
                .window_rects
                .iter()
                .find(|r| r.contains(self.cursor.x, self.cursor.y))
            {
                annotations::stroke_rect(
                    &mut self.compose_surface,
                    *hovered_win,
                    full,
                    palette.accent,
                    2,
                );
            }
            draw_color_hud(&mut self.compose_surface, &self.raw_capture, self.cursor, palette);
        }

        if self.active_tool == ToolKind::ColorPicker && self.has_selection {
            draw_color_hud(&mut self.compose_surface, &self.raw_capture, self.cursor, palette);
        }

        if let Some((msg, until)) = &self.toast {
            if Instant::now() < *until {
                let mon = self.active_monitor(self.cursor);
                draw_toast(&mut self.compose_surface, mon, msg, palette);
            } else {
                self.toast = None;
            }
        }

        self.compose_surface.blit_to_hwnd(self.hwnd, full);
        self.needs_redraw = false;
    }

    /// Exports the cropped + annotated selection into a tightly-packed BGRA `Vec<u32>`.
    fn export_selection_bgra(&mut self) -> Option<(Vec<u32>, i32, i32)> {
        let sel = if self.has_selection && !self.selection.is_empty() {
            self.selection
        } else {
            RectI {
                x: 0,
                y: 0,
                w: self.raw_capture.width,
                h: self.raw_capture.height,
            }
        };
        if sel.is_empty() {
            return None;
        }

        // Render clean image without dim/chrome/toolbar onto compose_surface.
        self.compose_surface.copy_rect_from(&self.raw_capture, sel);
        render_annotations(
            &mut self.compose_surface,
            &self.annotations,
            None,
            sel,
            &mut self.scratch,
        );

        let w = sel.w as usize;
        let h = sel.h as usize;
        let surf_w = self.compose_surface.width as usize;
        let px = self.compose_surface.pixels();
        let mut out = Vec::with_capacity(w * h);
        for row in sel.y..sel.bottom() {
            let start = (row as usize) * surf_w + (sel.x as usize);
            out.extend_from_slice(&px[start..start + w]);
        }
        Some((out, sel.w, sel.h))
    }

    fn copy_selection_to_clipboard(&mut self) -> Result<(), String> {
        let (bgra, w, h) = self
            .export_selection_bgra()
            .ok_or_else(|| "No selection".to_string())?;
        clipboard::copy_bgra_image(&bgra, w, h)
    }

    fn pick_color_at_cursor(&mut self, cfg: &Config) -> bool {
        if self.cursor.x < 0
            || self.cursor.y < 0
            || self.cursor.x >= self.raw_capture.width
            || self.cursor.y >= self.raw_capture.height
        {
            return false;
        }
        let idx =
            (self.cursor.y as usize) * (self.raw_capture.width as usize) + (self.cursor.x as usize);
        let color = Color::from_bgra_u32(self.raw_capture.pixels()[idx]);
        self.active_color = color;

        let hex = color.hex_string();
        let rgb = color.rgb_string();
        let copy_both =
            cfg.color_copy_mode == ColorCopyMode::HexAndRgb || self.modifiers.shift_key();
        let clip_text = if copy_both {
            format!("{hex}\n{rgb}")
        } else {
            hex
        };
        let _ = clipboard::copy_text(&clip_text);
        true
    }

    fn commit_text_draft(&mut self) {
        if let Some(draft) = self.text_draft.take() {
            if !draft.text.trim().is_empty() {
                self.annotations.push(Annotation {
                    color: self.active_color,
                    thickness: self.thickness,
                    data: AnnotationData::Text {
                        pos: draft.pos,
                        text: draft.text,
                        font_size: 18,
                    },
                });
            }
            self.needs_redraw = true;
            self.window.request_redraw();
        }
    }
}

struct SnapLiteApp {
    config: Config,
    proxy: EventLoopProxy<AppCommand>,
    overlay: Option<OverlaySession>,
}

impl SnapLiteApp {
    fn start_capture(&mut self, event_loop: &ActiveEventLoop, mode: CaptureMode) {
        if self.overlay.is_some() {
            return;
        }
        match OverlaySession::new(event_loop, mode) {
            Ok(session) => {
                self.overlay = Some(session);
            }
            Err(e) => {
                eprintln!("SnapLite capture error: {e}");
            }
        }
    }

    fn trigger_quick_save(&mut self, path_override: Option<(PathBuf, config::ImageFormat)>) {
        let Some(ov) = self.overlay.as_mut() else {
            return;
        };
        ov.commit_text_draft();
        let Some((bgra, w, h)) = ov.export_selection_bgra() else {
            return;
        };
        let (path, fmt) = path_override.unwrap_or_else(|| {
            (
                storage::auto_save_path(&self.config.auto_save_dir, self.config.default_format),
                self.config.default_format,
            )
        });
        ov.last_saved_path = Some(path.clone());
        ov.show_toast(format!("Saving {}...", path.file_name().unwrap_or_default().to_string_lossy()));

        let proxy = self.proxy.clone();
        let quality = self.config.jpg_quality;
        storage::save_bgra_async(bgra, w as u32, h as u32, path, fmt, quality, move |res| {
            let _ = proxy.send_event(AppCommand::SaveCompleted(res));
        });
    }

    /// Confirms capture: copies selection to clipboard AND saves to auto_save_dir asynchronously.
    fn confirm_copy_and_save(&mut self) {
        let Some(ov) = self.overlay.as_mut() else {
            return;
        };
        ov.commit_text_draft();
        let Some((bgra, w, h)) = ov.export_selection_bgra() else {
            return;
        };
        let _ = clipboard::copy_bgra_image(&bgra, w, h);
        let path = storage::auto_save_path(&self.config.auto_save_dir, self.config.default_format);
        let fmt = self.config.default_format;
        let quality = self.config.jpg_quality;
        let proxy = self.proxy.clone();
        storage::save_bgra_async(bgra, w as u32, h as u32, path, fmt, quality, move |res| {
            let _ = proxy.send_event(AppCommand::SaveCompleted(res));
        });
        self.overlay = None;
    }
}

impl ApplicationHandler<AppCommand> for SnapLiteApp {
    fn resumed(&mut self, _event_loop: &ActiveEventLoop) {}

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: AppCommand) {
        match event {
            AppCommand::StartCapture(mode) => self.start_capture(event_loop, mode),
            AppCommand::StartDelayedCapture(secs) => {
                let proxy = self.proxy.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_secs(secs as u64));
                    let _ = proxy.send_event(AppCommand::StartCapture(CaptureMode::Region));
                });
            }
            AppCommand::ToggleTheme => {
                self.config.theme = self.config.theme.toggle();
                self.config.save();
                if let Some(ov) = self.overlay.as_mut() {
                    ov.needs_redraw = true;
                    ov.window.request_redraw();
                }
            }
            AppCommand::OpenSaveFolder => {
                open_folder_in_explorer(&self.config.auto_save_dir);
            }
            AppCommand::SaveCompleted(res) => {
                match res {
                    Ok(_p) => {
                        // Close overlay on successful save so user returns to desktop cleanly.
                        self.overlay = None;
                    }
                    Err(e) => {
                        if let Some(ov) = self.overlay.as_mut() {
                            ov.show_toast(format!("Save failed: {e}"));
                        }
                    }
                }
            }
            AppCommand::Exit => {
                self.overlay = None;
                event_loop.exit();
            }
        }
    }

    fn window_event(
        &mut self,
        _event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        let Some(ov) = self.overlay.as_mut() else {
            return;
        };
        if ov.window.id() != window_id {
            return;
        }

        match event {
            WindowEvent::Focused(true) => {
                ov.has_received_focus = true;
            }
            WindowEvent::Focused(false) => {
                // Allow Alt+Tab to switch windows cleanly after the overlay has focused.
                if ov.has_received_focus && !ov.in_modal_dialog && ov.drag == DragMode::None {
                    self.overlay = None;
                }
            }
            WindowEvent::RedrawRequested => {
                ov.render(&self.config);
            }
            WindowEvent::ModifiersChanged(mods) => {
                ov.modifiers = mods.state();
            }
            WindowEvent::CursorMoved { position, .. } => {
                let pt = PointI {
                    x: position.x.round() as i32,
                    y: position.y.round() as i32,
                };
                ov.cursor = pt;

                // Update toolbar hover state.
                let new_hover = if ov.has_selection && ov.toolbar_rect.contains(pt.x, pt.y) {
                    ov.toolbar_buttons.iter().position(|b| b.rect.contains(pt.x, pt.y))
                } else {
                    None
                };
                if new_hover != ov.hovered_btn {
                    ov.hovered_btn = new_hover;
                    ov.needs_redraw = true;
                }

                match ov.drag {
                    DragMode::CreatingSelection { anchor } => {
                        ov.selection = RectI::from_points(anchor.x, anchor.y, pt.x, pt.y);
                        ov.has_selection = true;
                        ov.needs_redraw = true;
                    }
                    DragMode::MovingSelection { offset } => {
                        let bounds = RectI {
                            x: 0,
                            y: 0,
                            w: ov.virtual_bounds.w,
                            h: ov.virtual_bounds.h,
                        };
                        let nx = (pt.x - offset.x).clamp(0, (bounds.w - ov.selection.w).max(0));
                        let ny = (pt.y - offset.y).clamp(0, (bounds.h - ov.selection.h).max(0));
                        ov.selection.x = nx;
                        ov.selection.y = ny;
                        ov.needs_redraw = true;
                    }
                    DragMode::ResizingHandle { handle_idx } => {
                        let mut l = ov.selection.x;
                        let mut t = ov.selection.y;
                        let mut r = ov.selection.right();
                        let mut b = ov.selection.bottom();
                        match handle_idx {
                            0 => { l = pt.x; t = pt.y; }
                            1 => { t = pt.y; }
                            2 => { r = pt.x; t = pt.y; }
                            3 => { r = pt.x; }
                            4 => { r = pt.x; b = pt.y; }
                            5 => { b = pt.y; }
                            6 => { l = pt.x; b = pt.y; }
                            7 => { l = pt.x; }
                            _ => {}
                        }
                        ov.selection = RectI::from_points(l, t, r, b);
                        ov.needs_redraw = true;
                    }
                    DragMode::DrawingAnnotation { start } => {
                        let rect = RectI::from_points(start.x, start.y, pt.x, pt.y);
                        if let Some(preview) = ov.live_preview.as_mut() {
                            match &mut preview.data {
                                AnnotationData::Line { end, .. } => *end = pt,
                                AnnotationData::Rect { rect: r, .. }
                                | AnnotationData::Ellipse { rect: r, .. }
                                | AnnotationData::Blur { rect: r, .. } => *r = rect,
                                AnnotationData::Stroke { points, .. } => {
                                    if let Some(last) = points.last() {
                                        let dx = pt.x - last.x;
                                        let dy = pt.y - last.y;
                                        if dx * dx + dy * dy >= 4 {
                                            points.push(pt);
                                        }
                                    } else {
                                        points.push(pt);
                                    }
                                }
                                _ => {}
                            }
                        }
                        ov.needs_redraw = true;
                    }
                    DragMode::None => {
                        if !ov.has_selection || ov.active_tool == ToolKind::ColorPicker {
                            ov.needs_redraw = true;
                        }
                    }
                }

                if ov.needs_redraw {
                    ov.window.request_redraw();
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let pt = ov.cursor;
                if button == MouseButton::Right && state == ElementState::Pressed {
                    if ov.pick_color_at_cursor(&self.config) {
                        self.overlay = None;
                    }
                    return;
                }
                if button != MouseButton::Left {
                    return;
                }

                if state == ElementState::Pressed {
                    // Check toolbar click first.
                    if ov.has_selection && ov.toolbar_rect.contains(pt.x, pt.y) {
                        if let Some(btn) = ov
                            .toolbar_buttons
                            .iter()
                            .find(|b| b.enabled && b.rect.contains(pt.x, pt.y))
                            .copied()
                        {
                            self.handle_toolbar_action(btn.action);
                            return;
                        }
                    }

                    if !ov.has_selection {
                        ov.drag = DragMode::CreatingSelection { anchor: pt };
                        ov.selection = RectI { x: pt.x, y: pt.y, w: 0, h: 0 };
                        return;
                    }

                    // Check resize handles.
                    if let Some(idx) = selection_handles(ov.selection)
                        .iter()
                        .position(|h| h.inflate(3).contains(pt.x, pt.y))
                    {
                        ov.drag = DragMode::ResizingHandle { handle_idx: idx };
                        return;
                    }

                    // Inside selection: either move or draw annotation.
                    if ov.selection.contains(pt.x, pt.y) {
                        if ov.active_tool == ToolKind::Select {
                            ov.drag = DragMode::MovingSelection {
                                offset: PointI {
                                    x: pt.x - ov.selection.x,
                                    y: pt.y - ov.selection.y,
                                },
                            };
                        } else if ov.active_tool == ToolKind::ColorPicker {
                            if ov.pick_color_at_cursor(&self.config) {
                                self.overlay = None;
                                return;
                            }
                        } else if ov.active_tool == ToolKind::Number {
                            let val = ov.annotations.next_marker_value();
                            ov.annotations.push(Annotation {
                                color: ov.active_color,
                                thickness: ov.thickness,
                                data: AnnotationData::Number {
                                    center: pt,
                                    value: val,
                                },
                            });
                            ov.needs_redraw = true;
                            ov.window.request_redraw();
                        } else if ov.active_tool == ToolKind::Text {
                            ov.commit_text_draft();
                            ov.text_draft = Some(TextDraft {
                                pos: pt,
                                text: String::new(),
                            });
                            ov.needs_redraw = true;
                            ov.window.request_redraw();
                        } else {
                            ov.commit_text_draft();
                            ov.drag = DragMode::DrawingAnnotation { start: pt };
                            let data = match ov.active_tool {
                                ToolKind::Arrow => AnnotationData::Line {
                                    start: pt,
                                    end: pt,
                                    arrow: true,
                                },
                                ToolKind::Line => AnnotationData::Line {
                                    start: pt,
                                    end: pt,
                                    arrow: false,
                                },
                                ToolKind::Rect => AnnotationData::Rect {
                                    rect: RectI::from_points(pt.x, pt.y, pt.x, pt.y),
                                    filled: false,
                                },
                                ToolKind::FilledRect => AnnotationData::Rect {
                                    rect: RectI::from_points(pt.x, pt.y, pt.x, pt.y),
                                    filled: true,
                                },
                                ToolKind::Circle => AnnotationData::Ellipse {
                                    rect: RectI::from_points(pt.x, pt.y, pt.x, pt.y),
                                    filled: false,
                                },
                                ToolKind::FilledCircle => AnnotationData::Ellipse {
                                    rect: RectI::from_points(pt.x, pt.y, pt.x, pt.y),
                                    filled: true,
                                },
                                ToolKind::Freehand => AnnotationData::Stroke {
                                    points: vec![pt],
                                    highlight: false,
                                },
                                ToolKind::Highlight => AnnotationData::Stroke {
                                    points: vec![pt],
                                    highlight: true,
                                },
                                ToolKind::Blur => AnnotationData::Blur {
                                    rect: RectI::from_points(pt.x, pt.y, pt.x, pt.y),
                                    radius: 8,
                                },
                                _ => return,
                            };
                            ov.live_preview = Some(Annotation {
                                color: ov.active_color,
                                thickness: ov.thickness,
                                data,
                            });
                        }
                    } else {
                        // Clicking outside the current selection starts a fresh region selection.
                        ov.commit_text_draft();
                        ov.annotations.clear();
                        ov.drag = DragMode::CreatingSelection { anchor: pt };
                        ov.selection = RectI { x: pt.x, y: pt.y, w: 0, h: 0 };
                        ov.has_selection = false;
                        ov.needs_redraw = true;
                        ov.window.request_redraw();
                    }
                } else {
                    // Mouse released
                    match ov.drag {
                        DragMode::CreatingSelection { anchor } => {
                            let r = RectI::from_points(anchor.x, anchor.y, pt.x, pt.y);
                            if r.w < 6 && r.h < 6 {
                                // Click-to-snap hovered window!
                                if let Some(win_r) =
                                    ov.window_rects.iter().find(|wr| wr.contains(pt.x, pt.y)).copied()
                                {
                                    ov.selection = win_r;
                                    ov.has_selection = true;
                                } else {
                                    ov.has_selection = false;
                                }
                            } else {
                                ov.selection = r;
                                ov.has_selection = true;
                            }
                        }
                        DragMode::DrawingAnnotation { .. } => {
                            if let Some(ann) = ov.live_preview.take() {
                                ov.annotations.push(ann);
                            }
                        }
                        _ => {}
                    }
                    ov.drag = DragMode::None;
                    ov.needs_redraw = true;
                    ov.window.request_redraw();
                }
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                // Handle inline text input first if active.
                if let Some(draft) = ov.text_draft.as_mut() {
                    match &event.logical_key {
                        Key::Named(NamedKey::Escape) => {
                            ov.text_draft = None;
                            ov.needs_redraw = true;
                            ov.window.request_redraw();
                            return;
                        }
                        Key::Named(NamedKey::Enter) => {
                            ov.commit_text_draft();
                            return;
                        }
                        Key::Named(NamedKey::Backspace) => {
                            draft.text.pop();
                            ov.needs_redraw = true;
                            ov.window.request_redraw();
                            return;
                        }
                        Key::Named(NamedKey::Space) => {
                            draft.text.push(' ');
                            ov.needs_redraw = true;
                            ov.window.request_redraw();
                            return;
                        }
                        _ => {
                            if let Some(txt) = &event.text {
                                for ch in txt.chars() {
                                    if !ch.is_control() {
                                        draft.text.push(ch);
                                    }
                                }
                                ov.needs_redraw = true;
                                ov.window.request_redraw();
                                return;
                            }
                        }
                    }
                }

                let ctrl = ov.modifiers.control_key() || is_vk_down(VK_CONTROL.0 as i32);
                let shift = ov.modifiers.shift_key() || is_vk_down(VK_SHIFT.0 as i32);
                if let PhysicalKey::Code(code) = event.physical_key {
                    match code {
                        KeyCode::Escape => {
                            self.overlay = None; // Drops all screen-sized buffers immediately!
                            return;
                        }
                        KeyCode::Enter | KeyCode::NumpadEnter => {
                            self.confirm_copy_and_save();
                            return;
                        }
                        KeyCode::KeyC if ctrl && shift => {
                            if let Some(path) = ov.last_saved_path.clone() {
                                let _ = clipboard::copy_text(&path.to_string_lossy());
                                ov.show_toast("Copied file path to clipboard");
                            } else {
                                let path = storage::auto_save_path(
                                    &self.config.auto_save_dir,
                                    self.config.default_format,
                                );
                                let _ = clipboard::copy_text(&path.to_string_lossy());
                                self.trigger_quick_save(Some((path, self.config.default_format)));
                            }
                        }
                        KeyCode::KeyC if ctrl => {
                            if ov.copy_selection_to_clipboard().is_ok() {
                                self.overlay = None;
                                return;
                            }
                        }
                        KeyCode::KeyS if ctrl && shift => {
                            let hwnd = ov.hwnd;
                            ov.in_modal_dialog = true;
                            ov.window.set_window_level(WindowLevel::Normal);
                            let picked = storage::pick_save_path(
                                hwnd,
                                &self.config.auto_save_dir,
                                self.config.default_format,
                            );
                            if let Some(ov) = self.overlay.as_mut() {
                                ov.in_modal_dialog = false;
                                ov.window.set_window_level(WindowLevel::AlwaysOnTop);
                            }
                            if let Some((path, fmt)) = picked {
                                self.trigger_quick_save(Some((path, fmt)));
                            }
                        }
                        KeyCode::KeyS if ctrl => {
                            self.trigger_quick_save(None);
                        }
                        KeyCode::KeyZ if ctrl && shift => {
                            ov.annotations.redo();
                            ov.needs_redraw = true;
                            ov.window.request_redraw();
                        }
                        KeyCode::KeyZ if ctrl => {
                            ov.annotations.undo();
                            ov.needs_redraw = true;
                            ov.window.request_redraw();
                        }
                        KeyCode::KeyY if ctrl => {
                            ov.annotations.redo();
                            ov.needs_redraw = true;
                            ov.window.request_redraw();
                        }
                        KeyCode::KeyV if !ctrl => ov.active_tool = ToolKind::Select,
                        KeyCode::KeyA if !ctrl => ov.active_tool = ToolKind::Arrow,
                        KeyCode::KeyL if !ctrl => ov.active_tool = ToolKind::Line,
                        KeyCode::KeyR if !ctrl => ov.active_tool = ToolKind::Rect,
                        KeyCode::KeyF if !ctrl => ov.active_tool = ToolKind::FilledRect,
                        KeyCode::KeyC if !ctrl => ov.active_tool = ToolKind::Circle,
                        KeyCode::KeyO if !ctrl => ov.active_tool = ToolKind::FilledCircle,
                        KeyCode::KeyP if !ctrl => ov.active_tool = ToolKind::Freehand,
                        KeyCode::KeyH if !ctrl => ov.active_tool = ToolKind::Highlight,
                        KeyCode::KeyT if !ctrl => ov.active_tool = ToolKind::Text,
                        KeyCode::KeyN if !ctrl => ov.active_tool = ToolKind::Number,
                        KeyCode::KeyB if !ctrl => ov.active_tool = ToolKind::Blur,
                        KeyCode::KeyK if !ctrl => ov.active_tool = ToolKind::ColorPicker,
                        KeyCode::KeyD if !ctrl => {
                            self.config.theme = self.config.theme.toggle();
                            self.config.save();
                        }
                        _ => {}
                    }
                    if let Some(ov) = self.overlay.as_mut() {
                        ov.needs_redraw = true;
                        ov.window.request_redraw();
                    }
                }
            }
            _ => {}
        }
    }
}

impl SnapLiteApp {
    fn handle_toolbar_action(&mut self, action: ToolbarAction) {
        match action {
            ToolbarAction::Tool(t) => {
                if let Some(ov) = self.overlay.as_mut() {
                    ov.commit_text_draft();
                    ov.active_tool = t;
                    ov.needs_redraw = true;
                    ov.window.request_redraw();
                }
            }
            ToolbarAction::Color(c) => {
                if let Some(ov) = self.overlay.as_mut() {
                    ov.active_color = c;
                    ov.needs_redraw = true;
                    ov.window.request_redraw();
                }
            }
            ToolbarAction::Undo => {
                if let Some(ov) = self.overlay.as_mut() {
                    ov.annotations.undo();
                    ov.needs_redraw = true;
                    ov.window.request_redraw();
                }
            }
            ToolbarAction::Redo => {
                if let Some(ov) = self.overlay.as_mut() {
                    ov.annotations.redo();
                    ov.needs_redraw = true;
                    ov.window.request_redraw();
                }
            }
            ToolbarAction::ToggleTheme => {
                self.config.theme = self.config.theme.toggle();
                self.config.save();
                if let Some(ov) = self.overlay.as_mut() {
                    ov.needs_redraw = true;
                    ov.window.request_redraw();
                }
            }
            ToolbarAction::QuickSave => self.trigger_quick_save(None),
            ToolbarAction::SaveAs => {
                if let Some(ov) = self.overlay.as_mut() {
                    let hwnd = ov.hwnd;
                    ov.in_modal_dialog = true;
                    ov.window.set_window_level(WindowLevel::Normal);
                    let picked = storage::pick_save_path(
                        hwnd,
                        &self.config.auto_save_dir,
                        self.config.default_format,
                    );
                    if let Some(ov) = self.overlay.as_mut() {
                        ov.in_modal_dialog = false;
                        ov.window.set_window_level(WindowLevel::AlwaysOnTop);
                    }
                    if let Some((path, fmt)) = picked {
                        self.trigger_quick_save(Some((path, fmt)));
                    }
                }
            }
            ToolbarAction::Copy => {
                self.confirm_copy_and_save();
            }
            ToolbarAction::Cancel => {
                self.overlay = None;
            }
        }
    }
}

#[inline]
fn is_vk_down(vk: i32) -> bool {
    unsafe { GetKeyState(vk) < 0 }
}

/// Reliably gives keyboard focus to the newly created overlay window even when
/// triggered from a background tray/hotkey thread.
fn force_focus_hwnd(hwnd: HWND) {
    unsafe {
        let fg = GetForegroundWindow();
        let cur_tid = GetCurrentThreadId();
        let fg_tid = if !fg.is_invalid() {
            GetWindowThreadProcessId(fg, None)
        } else {
            0
        };
        let attached = fg_tid != 0 && fg_tid != cur_tid && AttachThreadInput(cur_tid, fg_tid, true).as_bool();
        let _ = BringWindowToTop(hwnd);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(hwnd);
        if attached {
            let _ = AttachThreadInput(cur_tid, fg_tid, false);
        }
    }
}

fn ensure_single_instance() -> bool {
    let name: Vec<u16> = "Local\\SnapLite_SingleInstance_Mutex\0"
        .encode_utf16()
        .collect();
    unsafe {
        let _ = CreateMutexW(None, false, windows::core::PCWSTR(name.as_ptr()));
        GetLastError() != ERROR_ALREADY_EXISTS
    }
}

fn main() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    if !ensure_single_instance() {
        return;
    }

    let config = Config::load();
    let event_loop = EventLoop::<AppCommand>::with_user_event()
        .build()
        .expect("Failed to create EventLoop");
    event_loop.set_control_flow(ControlFlow::Wait);

    let proxy = event_loop.create_proxy();
    start_tray_and_hotkeys(proxy.clone(), config.delay_seconds);

    let mut app = SnapLiteApp {
        config,
        proxy,
        overlay: None,
    };
    let _ = event_loop.run_app(&mut app);
}
