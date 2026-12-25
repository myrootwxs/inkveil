//! 阅读设置的持久化模型。
//!
//! JSON 字段名与原 C# 版 `DataContractJsonSerializer` 生成的文件保持一致（PascalCase），
//! 因此已有的 `%APPDATA%\Inkveil\settings.json` 可以直接复用。

use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

const DEFAULT_FONT: &str = "Microsoft YaHei UI";

fn default_font() -> String {
    DEFAULT_FONT.to_owned()
}

fn default_text_theme() -> String {
    "light".to_owned()
}

fn default_text_opacity() -> f64 {
    100.0
}

fn default_topmost() -> bool {
    true
}

fn default_auto_hide() -> bool {
    true
}

fn default_width() -> f64 {
    880.0
}

fn default_height() -> f64 {
    700.0
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct ReaderSettings {
    pub last_book_path: Option<String>,
    pub chapter_index: i32,
    pub chapter_scroll_ratio: f64,
    pub font_size: f64,
    #[serde(default = "default_font")]
    pub font_family_name: String,
    #[serde(default = "default_font")]
    pub interface_font_family_name: String,
    #[serde(default = "default_text_theme")]
    pub text_theme: String,
    pub background_opacity: f64,
    #[serde(default = "default_text_opacity")]
    pub text_opacity: f64,
    #[serde(default = "default_topmost")]
    pub topmost: bool,
    #[serde(default = "default_auto_hide")]
    pub auto_hide: bool,
    pub has_window_bounds: bool,
    pub left: f64,
    pub top: f64,
    #[serde(default = "default_width")]
    pub width: f64,
    #[serde(default = "default_height")]
    pub height: f64,
}

impl Default for ReaderSettings {
    fn default() -> Self {
        Self {
            last_book_path: None,
            chapter_index: 0,
            chapter_scroll_ratio: 0.0,
            font_size: 21.0,
            font_family_name: default_font(),
            interface_font_family_name: default_font(),
            text_theme: default_text_theme(),
            background_opacity: 0.0,
            text_opacity: 100.0,
            topmost: true,
            auto_hide: true,
            has_window_bounds: false,
            left: 0.0,
            top: 0.0,
            width: 880.0,
            height: 700.0,
        }
    }
}

impl ReaderSettings {
    /// `%APPDATA%\Inkveil\settings.json`
    pub fn path() -> PathBuf {
        let appdata = std::env::var_os("APPDATA")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                let home = std::env::var_os("USERPROFILE")
                    .map(PathBuf::from)
                    .unwrap_or_default();
                home.join("AppData").join("Roaming")
            });
        appdata.join("Inkveil").join("settings.json")
    }

    /// 读取设置；文件不存在、损坏或读取失败时返回默认值，与原版一致。
    pub fn load() -> Self {
        let path = Self::path();
        match fs::read_to_string(&path) {
            Ok(json) => match serde_json::from_str::<ReaderSettings>(&json) {
                Ok(settings) => settings,
                Err(_) => Self::default(),
            },
            Err(_) => Self::default(),
        }
    }

    /// 保存设置；失败时静默忽略，不应影响阅读。
    pub fn save(&self) {
        let path = Self::path();
        if let Some(directory) = path.parent() {
            let _ = fs::create_dir_all(directory);
        }
        if let Ok(json) = serde_json::to_string(self) {
            let _ = fs::write(&path, json);
        }
    }

    /// 与 C# `MainWindow.NormalizeSettings` 相同的取值约束。
    pub fn normalize(&mut self) {
        if self.font_family_name.trim().is_empty() {
            self.font_family_name = DEFAULT_FONT.to_owned();
        }
        if self.interface_font_family_name.trim().is_empty() {
            self.interface_font_family_name = DEFAULT_FONT.to_owned();
        }
        if self.text_theme.trim().is_empty() {
            self.text_theme = "light".to_owned();
        }
        if !self.font_size.is_finite() {
            self.font_size = 21.0;
        }
        if !self.background_opacity.is_finite() {
            self.background_opacity = 0.0;
        }
        if !self.text_opacity.is_finite() {
            self.text_opacity = 100.0;
        }
        self.font_size = clamp_f64(self.font_size, 15.0, 42.0);
        self.background_opacity = clamp_f64(self.background_opacity, 0.0, 100.0);
        self.text_opacity = if self.text_opacity <= 0.0 {
            100.0
        } else {
            clamp_f64(self.text_opacity, 10.0, 100.0)
        };
    }

    /// 浅色文字主题（默认）返回 true；`TextTheme == "dark"` 表示深色文字。
    pub fn uses_light_text(&self) -> bool {
        !self.text_theme.eq_ignore_ascii_case("dark")
    }
}

pub fn clamp_f64(value: f64, minimum: f64, maximum: f64) -> f64 {
    let maximum = if maximum < minimum { minimum } else { maximum };
    value.max(minimum).min(maximum)
}

pub fn clamp_i32(value: i32, minimum: i32, maximum: i32) -> i32 {
    let maximum = if maximum < minimum { minimum } else { maximum };
    value.max(minimum).min(maximum)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_in_memory_uses_original_field_names() {
        let mut settings = ReaderSettings::default();
        settings.last_book_path = Some(r"C:\Books\长夜.txt".to_owned());
        settings.font_family_name = "正文测试字体".to_owned();
        settings.interface_font_family_name = "界面测试字体".to_owned();
        settings.chapter_index = 12;
        settings.chapter_scroll_ratio = 0.375;

        let json = serde_json::to_string(&settings).unwrap();
        assert!(json.contains("\"LastBookPath\""));
        assert!(json.contains("\"InterfaceFontFamilyName\""));
        let restored: ReaderSettings = serde_json::from_str(&json).unwrap();
        assert_eq!(restored, settings);
    }

    #[test]
    fn normalizes_out_of_range_values() {
        let mut settings = ReaderSettings::default();
        settings.font_size = 99.0;
        settings.background_opacity = -5.0;
        settings.text_opacity = 0.0;
        settings.font_family_name = "   ".to_owned();
        settings.interface_font_family_name = String::new();
        settings.text_theme = String::new();
        settings.normalize();
        assert_eq!(settings.font_size, 42.0);
        assert_eq!(settings.background_opacity, 0.0);
        assert_eq!(settings.text_opacity, 100.0);
        assert_eq!(settings.font_family_name, DEFAULT_FONT);
        assert_eq!(settings.interface_font_family_name, DEFAULT_FONT);
        assert_eq!(settings.text_theme, "light");
        assert!(settings.uses_light_text());
    }

    #[test]
    fn accepts_legacy_settings_file_shape() {
        let json = r#"{"LastBookPath":"C:\\a.txt","ChapterIndex":3,"ChapterScrollRatio":0.5,"FontSize":22,"FontFamilyName":"SimSun","InterfaceFontFamilyName":"Microsoft YaHei UI","TextTheme":"dark","BackgroundOpacity":40,"TextOpacity":80,"Topmost":false,"AutoHide":false,"HasWindowBounds":true,"Left":10,"Top":20,"Width":900,"Height":720}"#;
        let settings: ReaderSettings = serde_json::from_str(json).unwrap();
        assert_eq!(settings.chapter_index, 3);
        assert_eq!(settings.font_family_name, "SimSun");
        assert_eq!(settings.text_opacity, 80.0);
        assert!(!settings.topmost);
        assert!(!settings.auto_hide);
        assert!(!settings.uses_light_text());
        assert_eq!(settings.width, 900.0);
    }
}
