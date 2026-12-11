//! Portable configuration backed by `snaplite.ini` next to the executable.
//! Avoids registry writes and external serialization crates to keep binary size
//! and startup latency minimal.

use std::fs;
use std::path::{Path, PathBuf};

/// Supported output image formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageFormat {
    Png,
    Jpg,
    Webp,
}

impl ImageFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpg => "jpg",
            Self::Webp => "webp",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "jpg" | "jpeg" => Self::Jpg,
            "webp" => Self::Webp,
            _ => Self::Png,
        }
    }
}

/// UI color theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeMode {
    Dark,
    Light,
}

impl ThemeMode {
    pub fn toggle(self) -> Self {
        match self {
            Self::Dark => Self::Light,
            Self::Light => Self::Dark,
        }
    }
}

/// Color picker clipboard format when right-clicking in capture mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorCopyMode {
    HexOnly,
    HexAndRgb,
}

/// Application settings loaded from `snaplite.ini`.
#[derive(Debug, Clone)]
pub struct Config {
    pub theme: ThemeMode,
    pub default_format: ImageFormat,
    pub jpg_quality: u8,
    pub auto_save_dir: PathBuf,
    pub delay_seconds: u32,
    pub color_copy_mode: ColorCopyMode,
    pub portable_mode: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            theme: ThemeMode::Light,
            default_format: ImageFormat::Png,
            jpg_quality: 92,
            auto_save_dir: default_pictures_dir(),
            delay_seconds: 3,
            color_copy_mode: ColorCopyMode::HexOnly,
            portable_mode: true,
        }
    }
}

impl Config {
    /// Returns the path to `snaplite.ini` in the executable directory.
    pub fn ini_path() -> PathBuf {
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| PathBuf::from("."));
        exe_dir.join("snaplite.ini")
    }

    /// Loads configuration from `snaplite.ini`, falling back to defaults on missing keys.
    pub fn load() -> Self {
        let mut cfg = Self::default();
        let path = Self::ini_path();
        let Ok(contents) = fs::read_to_string(&path) else {
            return cfg;
        };

        for raw_line in contents.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') || line.starts_with('[') {
                continue;
            }
            if let Some((k, v)) = line.split_once('=') {
                let key = k.trim();
                let val = v.trim();
                match key {
                    "theme" => {
                        cfg.theme = if val.eq_ignore_ascii_case("light") {
                            ThemeMode::Light
                        } else {
                            ThemeMode::Dark
                        };
                    }
                    "default_format" => cfg.default_format = ImageFormat::from_str(val),
                    "jpg_quality" => {
                        if let Ok(q) = val.parse::<u8>() {
                            cfg.jpg_quality = q.clamp(10, 100);
                        }
                    }
                    "auto_save_dir" => {
                        if !val.is_empty() {
                            cfg.auto_save_dir = PathBuf::from(val);
                        }
                    }
                    "delay_seconds" => {
                        if let Ok(d) = val.parse::<u32>() {
                            cfg.delay_seconds = d.clamp(1, 30);
                        }
                    }
                    "color_copy_mode" => {
                        cfg.color_copy_mode = if val.eq_ignore_ascii_case("hex_and_rgb") {
                            ColorCopyMode::HexAndRgb
                        } else {
                            ColorCopyMode::HexOnly
                        };
                    }
                    "portable_mode" => {
                        cfg.portable_mode = val.eq_ignore_ascii_case("true") || val == "1";
                    }
                    _ => {}
                }
            }
        }
        cfg
    }

    /// Persists current configuration to `snaplite.ini`. Best-effort; ignores I/O errors.
    pub fn save(&self) {
        let theme = match self.theme {
            ThemeMode::Dark => "dark",
            ThemeMode::Light => "light",
        };
        let color_mode = match self.color_copy_mode {
            ColorCopyMode::HexOnly => "hex",
            ColorCopyMode::HexAndRgb => "hex_and_rgb",
        };
        let content = format!(
            "# SnapLite Portable Configuration\n\
             [general]\n\
             theme={theme}\n\
             default_format={}\n\
             jpg_quality={}\n\
             auto_save_dir={}\n\
             delay_seconds={}\n\
             color_copy_mode={color_mode}\n\
             portable_mode={}\n",
            self.default_format.extension(),
            self.jpg_quality,
            self.auto_save_dir.display(),
            self.delay_seconds,
            self.portable_mode,
        );
        let _ = fs::write(Self::ini_path(), content);
    }
}

fn default_pictures_dir() -> PathBuf {
    if let Ok(profile) = std::env::var("USERPROFILE") {
        return PathBuf::from(profile).join("Pictures");
    }
    PathBuf::from("Pictures")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_parsing_defaults_to_png() {
        assert_eq!(ImageFormat::from_str("jpg"), ImageFormat::Jpg);
        assert_eq!(ImageFormat::from_str("JPEG"), ImageFormat::Jpg);
        assert_eq!(ImageFormat::from_str("webp"), ImageFormat::Webp);
        assert_eq!(ImageFormat::from_str("unknown"), ImageFormat::Png);
    }
}
