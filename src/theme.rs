//! 墨隐的配色与透明度工具，数值取自原 WPF 界面。

use eframe::egui::Color32;

/// 浅色文字（默认主题）：`#F7F1E6`。
pub const LIGHT_TEXT_RGB: (u8, u8, u8) = (0xF7, 0xF1, 0xE6);
/// 深色文字主题：`#17130F`。
pub const DARK_TEXT_RGB: (u8, u8, u8) = (0x17, 0x13, 0x0F);
/// 金色强调。
pub const GOLD: (u8, u8, u8) = (0xD8, 0xA4, 0x5B);

pub fn rgba(color: (u8, u8, u8), alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(color.0, color.1, color.2, alpha)
}

pub fn text_base_rgb(light_text: bool) -> (u8, u8, u8) {
    if light_text {
        LIGHT_TEXT_RGB
    } else {
        DARK_TEXT_RGB
    }
}

/// 文字透明度百分比 → 8 位 alpha（`round(clamp(opacity, 10, 100) * 2.55)`）。
///
/// C# 的 `Math.Round(double)` 使用“四舍六入五成双”，这里对应 `round_ties_even`，
/// 保证 30%、50%、70% 等整数档位生成的 alpha 与原版逐位一致。
pub fn text_alpha(text_opacity: f64) -> u8 {
    let clamped = text_opacity.clamp(10.0, 100.0);
    (clamped * 2.55).round_ties_even() as u8
}

/// 正文与界面元素的文字颜色。
pub fn text_color(light_text: bool, text_opacity: f64) -> Color32 {
    rgba(text_base_rgb(light_text), text_alpha(text_opacity))
}

/// 背景层颜色：浅色文字模式用深色底 `#181613`，深色文字模式用浅色底 `#F7F1E6`。
pub fn background_color(light_text: bool, background_opacity: f64) -> Color32 {
    let base = if light_text {
        (0x18, 0x16, 0x13)
    } else {
        (0xF7, 0xF1, 0xE6)
    };
    let clamped = background_opacity.clamp(0.0, 100.0);
    let alpha = (clamped * 2.55).round_ties_even() as u8;
    rgba(base, alpha)
}

/// 在原 alpha 基础上再乘以一个不透明度系数（模拟 WPF 的 `Opacity` 属性）。
pub fn with_opacity(color: Color32, factor: f32) -> Color32 {
    let [r, g, b, a] = color.to_srgba_unmultiplied();
    let alpha = ((a as f32) * factor.clamp(0.0, 1.0)).round().clamp(0.0, 255.0) as u8;
    Color32::from_rgba_unmultiplied(r, g, b, alpha)
}

pub fn panel_text() -> Color32 {
    Color32::from_rgb(0xF4, 0xEE, 0xE2)
}

pub fn panel_background() -> Color32 {
    Color32::from_rgba_unmultiplied(0x21, 0x1E, 0x1A, 0xF5)
}

pub fn panel_border() -> Color32 {
    Color32::from_rgba_unmultiplied(0xFF, 0xFF, 0xFF, 0x3D)
}

pub fn chapter_popup_background() -> Color32 {
    Color32::from_rgba_unmultiplied(0x1B, 0x19, 0x17, 0xF2)
}

pub fn chapter_popup_border() -> Color32 {
    Color32::from_rgba_unmultiplied(0xFF, 0xFF, 0xFF, 0x36)
}

pub fn scroll_indicator_color(light_text: bool) -> Color32 {
    let base = text_base_rgb(light_text);
    Color32::from_rgba_unmultiplied(base.0, base.1, base.2, 0x66)
}

pub fn selection_background() -> Color32 {
    rgba(GOLD, 0x58)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alpha_uses_the_same_bankers_rounding_as_wpf() {
        // 参考值由 .NET `Math.Round(double)` 对同一 IEEE-754 双精度表达式计算得到。
        assert_eq!(text_alpha(100.0), 255);
        assert_eq!(text_alpha(10.0), 26); // 25.5 → 26
        assert_eq!(text_alpha(30.0), 76); // 76.5 → 76（而非四舍五入的 77）
        assert_eq!(text_alpha(50.0), 127); // 127.49999999999999
        assert_eq!(text_alpha(70.0), 178); // 178.5 → 178
        assert_eq!(text_alpha(90.0), 229); // 229.49999999999997
        assert_eq!(text_alpha(100.0), 255);
    }

    #[test]
    fn alpha_clamps_to_supported_ranges() {
        assert_eq!(text_alpha(-20.0), 26);
        assert_eq!(text_alpha(1.0), 26);
        assert_eq!(text_alpha(500.0), 255);
        assert_eq!(background_color(true, -1.0).to_srgba_unmultiplied()[3], 0);
        assert_eq!(background_color(true, 0.0).to_srgba_unmultiplied()[3], 0);
        assert_eq!(background_color(true, 50.0).to_srgba_unmultiplied()[3], 127);
        assert_eq!(background_color(true, 70.0).to_srgba_unmultiplied()[3], 178);
        assert_eq!(background_color(true, 85.0).to_srgba_unmultiplied()[3], 217);
        assert_eq!(background_color(true, 100.0).to_srgba_unmultiplied()[3], 255);
        assert_eq!(background_color(true, 500.0).to_srgba_unmultiplied()[3], 255);
    }

    #[test]
    fn themes_keep_the_original_palette() {
        assert_eq!(
            text_color(true, 100.0).to_srgba_unmultiplied(),
            [0xF7, 0xF1, 0xE6, 255]
        );
        assert_eq!(
            text_color(false, 100.0).to_srgba_unmultiplied(),
            [0x17, 0x13, 0x0F, 255]
        );
        assert_eq!(
            background_color(true, 100.0).to_srgba_unmultiplied(),
            [0x18, 0x16, 0x13, 255]
        );
        assert_eq!(
            background_color(false, 100.0).to_srgba_unmultiplied(),
            [0xF7, 0xF1, 0xE6, 255]
        );
        assert_eq!(text_color(true, 30.0).to_srgba_unmultiplied()[3], 76);
        assert_eq!(scroll_indicator_color(true).to_srgba_unmultiplied()[3], 0x66);
        assert_eq!(scroll_indicator_color(false).to_srgba_unmultiplied()[3], 0x66);
        assert_eq!(selection_background().to_srgba_unmultiplied()[3], 0x58);
    }

    #[test]
    fn element_opacity_only_scales_alpha() {
        let base = Color32::from_rgba_unmultiplied(0xF7, 0xF1, 0xE6, 200);
        let dimmed = with_opacity(base, 0.5);
        let base_rgba = base.to_srgba_unmultiplied();
        let dimmed_rgba = dimmed.to_srgba_unmultiplied();
        // Color32 为预乘 alpha 存储，反解 RGB 时允许舍入误差；色相通道不应改变。
        assert_eq!(dimmed_rgba[3], 100);
        for channel in 0..3 {
            assert!(
                dimmed_rgba[channel].abs_diff(base_rgba[channel]) <= 1,
                "通道 {channel} 从 {base_rgba:?} 变为 {dimmed_rgba:?}"
            );
        }
        assert_eq!(with_opacity(base, 0.0).to_srgba_unmultiplied()[3], 0);
        assert_eq!(with_opacity(base, 2.0).to_srgba_unmultiplied()[3], 200);
        assert_eq!(with_opacity(base, -1.0).to_srgba_unmultiplied()[3], 0);
    }
}
