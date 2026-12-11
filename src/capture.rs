//! Native Win32 screen capture, multi-monitor geometry, and DIBSection frame surface.
//! Uses a top-down 32-bit BGRA DIBSection so Rust pixel loops and Win32 GDI
//! (e.g. ClearType text) can share the same memory with zero extra copies.

use std::ptr::{copy_nonoverlapping, null_mut};
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, EnumDisplayMonitors,
    GetDC, GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, ReleaseDC, SelectObject,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CAPTUREBLT, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
    MONITORINFO, MONITOR_DEFAULTTONEAREST, SRCCOPY,
};
use windows::Win32::Foundation::POINT;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetCursorPos, GetForegroundWindow, GetSystemMetrics,
    GetWindowLongW, IsIconic, IsWindowVisible, GWL_EXSTYLE, SM_CXVIRTUALSCREEN,
    SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, WS_EX_TOOLWINDOW,
};

/// Integer rectangle in virtual desktop coordinates (or surface-local coordinates).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RectI {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl RectI {
    pub fn from_points(x0: i32, y0: i32, x1: i32, y1: i32) -> Self {
        let min_x = x0.min(x1);
        let min_y = y0.min(y1);
        let max_x = x0.max(x1);
        let max_y = y0.max(y1);
        Self {
            x: min_x,
            y: min_y,
            w: max_x - min_x,
            h: max_y - min_y,
        }
    }

    pub fn right(self) -> i32 {
        self.x + self.w
    }

    pub fn bottom(self) -> i32 {
        self.y + self.h
    }

    pub fn is_empty(self) -> bool {
        self.w <= 0 || self.h <= 0
    }

    pub fn contains(self, px: i32, py: i32) -> bool {
        px >= self.x && px < self.right() && py >= self.y && py < self.bottom()
    }

    pub fn clamp_to(self, bounds: RectI) -> Self {
        let x0 = self.x.max(bounds.x);
        let y0 = self.y.max(bounds.y);
        let x1 = self.right().min(bounds.right());
        let y1 = self.bottom().min(bounds.bottom());
        Self {
            x: x0,
            y: y0,
            w: (x1 - x0).max(0),
            h: (y1 - y0).max(0),
        }
    }

    pub fn union(self, other: Self) -> Self {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        let x0 = self.x.min(other.x);
        let y0 = self.y.min(other.y);
        let x1 = self.right().max(other.right());
        let y1 = self.bottom().max(other.bottom());
        Self {
            x: x0,
            y: y0,
            w: x1 - x0,
            h: y1 - y0,
        }
    }

    pub fn inflate(self, pad: i32) -> Self {
        Self {
            x: self.x - pad,
            y: self.y - pad,
            w: self.w + pad * 2,
            h: self.h + pad * 2,
        }
    }
}

/// Top-down 32-bit BGRA DIBSection surface for zero-copy GDI presentation.
pub struct DibSurface {
    pub width: i32,
    pub height: i32,
    pub mem_dc: HDC,
    bitmap: HBITMAP,
    old_obj: HGDIOBJ,
    bits: *mut u32,
}

impl DibSurface {
    /// Allocates a top-down 32-bit BGRA DIBSection of `width x height`.
    pub fn new(width: i32, height: i32) -> Result<Self, String> {
        let w = width.max(1);
        let h = height.max(1);
        unsafe {
            let screen_dc = GetDC(HWND::default());
            let mem_dc = CreateCompatibleDC(screen_dc);
            ReleaseDC(HWND::default(), screen_dc);
            if mem_dc.is_invalid() {
                return Err("CreateCompatibleDC failed".into());
            }

            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h, // negative height = top-down DIB
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };

            let mut raw_bits: *mut std::ffi::c_void = null_mut();
            let bitmap = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut raw_bits, None, 0)
                .map_err(|e| format!("CreateDIBSection failed: {e}"))?;

            if raw_bits.is_null() {
                let _ = DeleteDC(mem_dc);
                let _ = DeleteObject(bitmap);
                return Err("CreateDIBSection returned null bits".into());
            }

            let old_obj = SelectObject(mem_dc, bitmap);
            Ok(Self {
                width: w,
                height: h,
                mem_dc,
                bitmap,
                old_obj,
                bits: raw_bits as *mut u32,
            })
        }
    }

    #[inline]
    pub fn pixels(&self) -> &[u32] {
        let len = (self.width as usize) * (self.height as usize);
        unsafe { std::slice::from_raw_parts(self.bits, len) }
    }

    #[inline]
    pub fn pixels_mut(&mut self) -> &mut [u32] {
        let len = (self.width as usize) * (self.height as usize);
        unsafe { std::slice::from_raw_parts_mut(self.bits, len) }
    }

    /// Fast memcpy from another surface of identical dimensions.
    #[inline]
    pub fn copy_from(&mut self, src: &DibSurface) {
        debug_assert_eq!(self.width, src.width);
        debug_assert_eq!(self.height, src.height);
        let len = (self.width as usize) * (self.height as usize);
        unsafe {
            copy_nonoverlapping(src.bits, self.bits, len);
        }
    }

    /// Copies only a rectangular region from `src` to `self`.
    pub fn copy_rect_from(&mut self, src: &DibSurface, rect: RectI) {
        let clamped = rect.clamp_to(RectI {
            x: 0,
            y: 0,
            w: self.width,
            h: self.height,
        });
        if clamped.is_empty() {
            return;
        }
        let w = self.width as usize;
        let rw = clamped.w as usize;
        for row in clamped.y..clamped.bottom() {
            let offset = (row as usize) * w + (clamped.x as usize);
            unsafe {
                copy_nonoverlapping(src.bits.add(offset), self.bits.add(offset), rw);
            }
        }
    }

    /// Blits a dirty rectangle of this surface onto a target HWND.
    pub fn blit_to_hwnd(&self, hwnd: HWND, rect: RectI) {
        let clamped = rect.clamp_to(RectI {
            x: 0,
            y: 0,
            w: self.width,
            h: self.height,
        });
        if clamped.is_empty() {
            return;
        }
        unsafe {
            let dst_dc = GetDC(hwnd);
            if !dst_dc.is_invalid() {
                let _ = BitBlt(
                    dst_dc,
                    clamped.x,
                    clamped.y,
                    clamped.w,
                    clamped.h,
                    self.mem_dc,
                    clamped.x,
                    clamped.y,
                    SRCCOPY,
                );
                ReleaseDC(hwnd, dst_dc);
            }
        }
    }
}

impl Drop for DibSurface {
    fn drop(&mut self) {
        unsafe {
            if !self.mem_dc.is_invalid() {
                SelectObject(self.mem_dc, self.old_obj);
                let _ = DeleteDC(self.mem_dc);
            }
            if !self.bitmap.is_invalid() {
                let _ = DeleteObject(self.bitmap);
            }
        }
    }
}

/// Returns the virtual desktop bounding rectangle across all monitors.
pub fn virtual_screen_rect() -> RectI {
    unsafe {
        RectI {
            x: GetSystemMetrics(SM_XVIRTUALSCREEN),
            y: GetSystemMetrics(SM_YVIRTUALSCREEN),
            w: GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1),
            h: GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1),
        }
    }
}

/// Enumerates all monitor rects in virtual desktop coordinates.
pub fn monitor_rects() -> Vec<RectI> {
    let mut rects: Vec<RectI> = Vec::with_capacity(4);
    unsafe extern "system" fn callback(
        _hmon: windows::Win32::Graphics::Gdi::HMONITOR,
        _hdc: HDC,
        _rc: *mut RECT,
        data: LPARAM,
    ) -> BOOL {
        let list = &mut *(data.0 as *mut Vec<RectI>);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if windows::Win32::Graphics::Gdi::GetMonitorInfoW(_hmon, &mut info).as_bool() {
            let r = info.rcMonitor;
            list.push(RectI {
                x: r.left,
                y: r.top,
                w: r.right - r.left,
                h: r.bottom - r.top,
            });
        }
        BOOL(1)
    }

    unsafe {
        let _ = EnumDisplayMonitors(
            HDC::default(),
            None,
            Some(callback),
            LPARAM(&mut rects as *mut Vec<RectI> as isize),
        );
    }
    if rects.is_empty() {
        rects.push(virtual_screen_rect());
    }
    rects
}

/// Enumerates visible top-level window rects (in virtual desktop coordinates) for window snapping.
pub fn visible_window_rects(virtual_bounds: RectI) -> Vec<RectI> {
    struct Ctx {
        bounds: RectI,
        out: Vec<RectI>,
    }
    let mut ctx = Ctx {
        bounds: virtual_bounds,
        out: Vec::with_capacity(32),
    };

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam.0 as *mut Ctx);
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return BOOL(1);
        }
        let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if (ex_style & WS_EX_TOOLWINDOW.0) != 0 {
            return BOOL(1);
        }
        let mut cloaked: u32 = 0;
        let _ = DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut std::ffi::c_void,
            std::mem::size_of::<u32>() as u32,
        );
        if cloaked != 0 {
            return BOOL(1);
        }

        let mut rect = RECT::default();
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut rect as *mut RECT as *mut std::ffi::c_void,
            std::mem::size_of::<RECT>() as u32,
        )
        .is_ok()
        {
            let r = RectI {
                x: rect.left - ctx.bounds.x,
                y: rect.top - ctx.bounds.y,
                w: rect.right - rect.left,
                h: rect.bottom - rect.top,
            }
            .clamp_to(RectI {
                x: 0,
                y: 0,
                w: ctx.bounds.w,
                h: ctx.bounds.h,
            });
            if r.w >= 24 && r.h >= 24 {
                ctx.out.push(r);
            }
        }
        BOOL(1)
    }

    unsafe {
        let _ = EnumWindows(Some(enum_proc), LPARAM(&mut ctx as *mut Ctx as isize));
    }
    ctx.out
}

/// Returns `(monitor_bounds, window_rect_local_to_monitor)` for the foreground window.
/// Falls back to the monitor under the cursor if no foreground window rect is available.
pub fn active_window_and_monitor() -> (RectI, Option<RectI>) {
    unsafe {
        let fg = GetForegroundWindow();
        let hmon = if !fg.is_invalid() {
            MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST)
        } else {
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST)
        };

        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let mon_rect = if GetMonitorInfoW(hmon, &mut info).as_bool() {
            let r = info.rcMonitor;
            RectI {
                x: r.left,
                y: r.top,
                w: (r.right - r.left).max(1),
                h: (r.bottom - r.top).max(1),
            }
        } else {
            virtual_screen_rect()
        };

        if fg.is_invalid() {
            return (mon_rect, None);
        }

        // Do not auto-select shell, desktop, or Alt+Tab switcher windows so the user
        // gets normal region selection instead of locking the full screen.
        let mut cls_buf = [0u16; 128];
        let cls_len = GetClassNameW(fg, &mut cls_buf) as usize;
        let cls_name = String::from_utf16_lossy(&cls_buf[..cls_len]);
        if matches!(
            cls_name.as_str(),
            "XamlExplorerHostIslandWindow"
                | "MultitaskingViewFrame"
                | "TaskSwitcherWnd"
                | "Progman"
                | "WorkerW"
                | "Shell_TrayWnd"
        ) {
            return (mon_rect, None);
        }

        let mut rect = RECT::default();
        if DwmGetWindowAttribute(
            fg,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut rect as *mut RECT as *mut std::ffi::c_void,
            std::mem::size_of::<RECT>() as u32,
        )
        .is_ok()
        {
            let r = RectI {
                x: rect.left - mon_rect.x,
                y: rect.top - mon_rect.y,
                w: rect.right - rect.left,
                h: rect.bottom - rect.top,
            }
            .clamp_to(RectI {
                x: 0,
                y: 0,
                w: mon_rect.w,
                h: mon_rect.h,
            });
            let is_full_monitor = r.w >= mon_rect.w - 4 && r.h >= mon_rect.h - 4;
            if !r.is_empty() && !is_full_monitor {
                return (mon_rect, Some(r));
            }
        }
        (mon_rect, None)
    }
}

/// Captures a specific desktop `bounds` rectangle into a `DibSurface` with opaque alpha (`0xFF`).
pub fn capture_rect(bounds: RectI) -> Result<DibSurface, String> {
    let mut surface = DibSurface::new(bounds.w, bounds.h)?;
    unsafe {
        let screen_dc = GetDC(HWND::default());
        if screen_dc.is_invalid() {
            return Err("GetDC(NULL) failed".into());
        }
        let ok = BitBlt(
            surface.mem_dc,
            0,
            0,
            bounds.w,
            bounds.h,
            screen_dc,
            bounds.x,
            bounds.y,
            SRCCOPY | CAPTUREBLT,
        );
        ReleaseDC(HWND::default(), screen_dc);
        if let Err(e) = ok {
            return Err(format!("BitBlt screen capture failed: {e}"));
        }
    }
    // Ensure alpha channel is 0xFF for all captured pixels.
    for px in surface.pixels_mut() {
        *px |= 0xFF00_0000;
    }
    Ok(surface)
}

/// Captures the entire virtual desktop into a `DibSurface` with opaque alpha (`0xFF`).
pub fn capture_virtual_screen() -> Result<(RectI, DibSurface), String> {
    let bounds = virtual_screen_rect();
    let surface = capture_rect(bounds)?;
    Ok((bounds, surface))
}
