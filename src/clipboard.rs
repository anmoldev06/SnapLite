//! Instant native Win32 clipboard operations (`CF_DIB` and `CF_UNICODETEXT`).
//! Allocates directly into `GlobalAlloc(GMEM_MOVEABLE)` with no intermediate copies.

use std::ptr::copy_nonoverlapping;
use windows::Win32::Foundation::{HANDLE, HWND};
use windows::Win32::Graphics::Gdi::{BITMAPINFOHEADER, BI_RGB};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::{CF_DIB, CF_UNICODETEXT};

/// Copies a BGRA32 pixel slice (`width * height` top-down) directly to the Windows clipboard as `CF_DIB`.
pub fn copy_bgra_image(pixels: &[u32], width: i32, height: i32) -> Result<(), String> {
    if width <= 0 || height <= 0 {
        return Err("Empty selection".into());
    }
    let w = width as usize;
    let h = height as usize;
    let header_size = std::mem::size_of::<BITMAPINFOHEADER>();
    let pixel_bytes = w * h * 4;
    let total_bytes = header_size + pixel_bytes;

    unsafe {
        let hmem = GlobalAlloc(GMEM_MOVEABLE, total_bytes)
            .map_err(|e| format!("GlobalAlloc failed: {e}"))?;
        let ptr = GlobalLock(hmem) as *mut u8;
        if ptr.is_null() {
            return Err("GlobalLock failed".into());
        }

        let header = BITMAPINFOHEADER {
            biSize: header_size as u32,
            biWidth: width,
            biHeight: height, // positive = bottom-up DIB for maximum app compatibility
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            biSizeImage: pixel_bytes as u32,
            ..Default::default()
        };
        copy_nonoverlapping(&header as *const BITMAPINFOHEADER as *const u8, ptr, header_size);

        let dst_pixels = ptr.add(header_size) as *mut u32;
        for row in 0..h {
            let src_row = h - 1 - row;
            copy_nonoverlapping(
                pixels.as_ptr().add(src_row * w),
                dst_pixels.add(row * w),
                w,
            );
        }

        let _ = GlobalUnlock(hmem);

        OpenClipboard(HWND::default()).map_err(|e| format!("OpenClipboard failed: {e}"))?;
        let _ = EmptyClipboard();
        let res = SetClipboardData(CF_DIB.0 as u32, HANDLE(hmem.0));
        let _ = CloseClipboard();
        res.map_err(|e| format!("SetClipboardData(CF_DIB) failed: {e}"))?;
    }
    Ok(())
}

/// Copies a UTF-8 string to the Windows clipboard as `CF_UNICODETEXT`.
pub fn copy_text(text: &str) -> Result<(), String> {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let byte_len = wide.len() * std::mem::size_of::<u16>();

    unsafe {
        let hmem = GlobalAlloc(GMEM_MOVEABLE, byte_len)
            .map_err(|e| format!("GlobalAlloc failed: {e}"))?;
        let ptr = GlobalLock(hmem) as *mut u16;
        if ptr.is_null() {
            return Err("GlobalLock failed".into());
        }
        copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
        let _ = GlobalUnlock(hmem);

        OpenClipboard(HWND::default()).map_err(|e| format!("OpenClipboard failed: {e}"))?;
        let _ = EmptyClipboard();
        let res = SetClipboardData(CF_UNICODETEXT.0 as u32, HANDLE(hmem.0));
        let _ = CloseClipboard();
        res.map_err(|e| format!("SetClipboardData(CF_UNICODETEXT) failed: {e}"))?;
    }
    Ok(())
}
