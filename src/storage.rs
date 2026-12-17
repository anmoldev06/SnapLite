//! Asynchronous image encoding (PNG, JPG, WEBP) and native Win32 Save As dialog.
//! Uses `GetLocalTime` for timestamped filenames and `comdlg32.dll` lazily on Save As.

use crate::config::ImageFormat;
use image::{codecs::jpeg::JpegEncoder, DynamicImage, ImageBuffer, Rgba};
use std::fs::{self, File};
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Controls::Dialogs::{
    GetSaveFileNameW, OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT, OPENFILENAMEW,
};

/// Generates a timestamped filename in `dir` without external date/time crates.
pub fn auto_save_path(dir: &Path, fmt: ImageFormat) -> PathBuf {
    let st = unsafe { GetLocalTime() };
    let name = format!(
        "SnapLite_{:04}{:02}{:02}_{:02}{:02}{:02}.{}",
        st.wYear,
        st.wMonth,
        st.wDay,
        st.wHour,
        st.wMinute,
        st.wSecond,
        fmt.extension()
    );
    dir.join(name)
}

/// Opens the native Windows Save As dialog. `comdlg32.dll` is only initialized when called.
pub fn pick_save_path(owner: HWND, default_dir: &Path, default_fmt: ImageFormat) -> Option<(PathBuf, ImageFormat)> {
    let _ = fs::create_dir_all(default_dir);
    let default_name = auto_save_path(default_dir, default_fmt);
    let mut file_buf = [0u16; 520];
    let initial: Vec<u16> = default_name
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .encode_utf16()
        .collect();
    let copy_len = initial.len().min(file_buf.len() - 1);
    file_buf[..copy_len].copy_from_slice(&initial[..copy_len]);

    let dir_wide: Vec<u16> = default_dir
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();

    // Double-null-terminated filter string for GetSaveFileNameW.
    let filter: Vec<u16> = "PNG Image (*.png)\0*.png\0JPEG Image (*.jpg)\0*.jpg;*.jpeg\0WebP Image (*.webp)\0*.webp\0\0"
        .encode_utf16()
        .collect();

    let def_ext: Vec<u16> = default_fmt
        .extension()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();

    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: windows::core::PCWSTR(filter.as_ptr()),
        nFilterIndex: match default_fmt {
            ImageFormat::Png => 1,
            ImageFormat::Jpg => 2,
            ImageFormat::Webp => 3,
        },
        lpstrFile: windows::core::PWSTR(file_buf.as_mut_ptr()),
        nMaxFile: file_buf.len() as u32,
        lpstrInitialDir: windows::core::PCWSTR(dir_wide.as_ptr()),
        lpstrDefExt: windows::core::PCWSTR(def_ext.as_ptr()),
        Flags: OFN_OVERWRITEPROMPT | OFN_NOCHANGEDIR,
        ..Default::default()
    };

    let ok = unsafe {
        let com_hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let res = GetSaveFileNameW(&mut ofn).as_bool();
        if com_hr.is_ok() {
            CoUninitialize();
        }
        res
    };
    if !ok {
        return None;
    }

    let end = file_buf.iter().position(|&c| c == 0).unwrap_or(file_buf.len());
    let path = PathBuf::from(String::from_utf16_lossy(&file_buf[..end]));
    let fmt = path
        .extension()
        .and_then(|e| e.to_str())
        .map(ImageFormat::from_str)
        .unwrap_or(default_fmt);
    Some((path, fmt))
}

/// Converts BGRA32 pixels to RGBA8 and encodes to `path` on a background thread.
/// Calls `on_done` with `Ok(path)` or `Err(message)`.
pub fn save_bgra_async<F>(
    bgra: Vec<u32>,
    width: u32,
    height: u32,
    path: PathBuf,
    fmt: ImageFormat,
    jpg_quality: u8,
    on_done: F,
) where
    F: FnOnce(Result<PathBuf, String>) + Send + 'static,
{
    std::thread::spawn(move || {
        let res = save_bgra_sync(&bgra, width, height, &path, fmt, jpg_quality).map(|()| path);
        on_done(res);
    });
}

fn save_bgra_sync(
    bgra: &[u32],
    width: u32,
    height: u32,
    path: &Path,
    fmt: ImageFormat,
    jpg_quality: u8,
) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| format!("Failed to create directory: {e}"))?;
        }
    }

    let mut rgba_bytes = vec![0u8; (width as usize) * (height as usize) * 4];
    for (i, &px) in bgra.iter().enumerate() {
        let o = i * 4;
        rgba_bytes[o] = ((px >> 16) & 0xFF) as u8; // R
        rgba_bytes[o + 1] = ((px >> 8) & 0xFF) as u8; // G
        rgba_bytes[o + 2] = (px & 0xFF) as u8; // B
        rgba_bytes[o + 3] = 255; // Opaque A
    }

    let img: ImageBuffer<Rgba<u8>, Vec<u8>> =
        ImageBuffer::from_raw(width, height, rgba_bytes).ok_or("Invalid image dimensions")?;

    let file = File::create(path).map_err(|e| format!("Failed to create file: {e}"))?;
    let mut writer = BufWriter::new(file);

    match fmt {
        ImageFormat::Png => {
            img.write_to(&mut writer, image::ImageFormat::Png)
                .map_err(|e| format!("PNG encode failed: {e}"))?;
        }
        ImageFormat::Jpg => {
            let rgb = DynamicImage::ImageRgba8(img).to_rgb8();
            let mut enc = JpegEncoder::new_with_quality(&mut writer, jpg_quality);
            enc.encode_image(&rgb)
                .map_err(|e| format!("JPEG encode failed: {e}"))?;
        }
        ImageFormat::Webp => {
            img.write_to(&mut writer, image::ImageFormat::WebP)
                .map_err(|e| format!("WebP encode failed: {e}"))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_bgra_sync_writes_png_jpg_and_webp() {
        let dir = std::env::temp_dir().join("snaplite_storage_test");
        let _ = fs::create_dir_all(&dir);
        let pixels = vec![0xFF4A_8BFFu32; 16 * 16];

        for fmt in [ImageFormat::Png, ImageFormat::Jpg, ImageFormat::Webp] {
            let path = dir.join(format!("test.{}", fmt.extension()));
            let _ = fs::remove_file(&path);
            save_bgra_sync(&pixels, 16, 16, &path, fmt, 90).expect("save failed");
            let meta = fs::metadata(&path).expect("saved file missing");
            assert!(meta.len() > 0, "empty file for {:?}", fmt);
            let _ = fs::remove_file(&path);
        }
        let _ = fs::remove_dir(&dir);
    }
}
