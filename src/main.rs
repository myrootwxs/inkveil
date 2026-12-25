//! 墨隐 Inkveil 的 Windows 入口：窗口几何、图标、eframe 启动。

#![cfg_attr(all(not(debug_assertions), not(test)), windows_subsystem = "windows")]

mod app;
mod fonts;
mod platform;
mod reader_view;
mod theme;

use std::path::{Path, PathBuf};

use eframe::egui;
use inkveil::settings::ReaderSettings;

fn find_startup_file(args: &[String]) -> Option<String> {
    for arg in args {
        // 与原版 `File.Exists` 一致：目录、设备等存在但非普通文件的参数应跳过。
        if !arg.trim().is_empty() && Path::new(arg).is_file() {
            let absolute = std::path::absolute(arg).unwrap_or_else(|_| PathBuf::from(arg));
            return Some(absolute.to_string_lossy().into_owned());
        }
    }
    None
}

fn is_usable_bounds(
    left: f64,
    top: f64,
    width: f64,
    height: f64,
    virtual_screen: (f64, f64, f64, f64),
) -> bool {
    if !left.is_finite() || !top.is_finite() || width <= 0.0 || height <= 0.0 {
        return false;
    }
    let (vx, vy, vw, vh) = virtual_screen;
    let intersection_left = left.max(vx);
    let intersection_top = top.max(vy);
    let intersection_right = (left + width).min(vx + vw);
    let intersection_bottom = (top + height).min(vy + vh);
    let intersection_width = (intersection_right - intersection_left).max(0.0);
    let intersection_height = (intersection_bottom - intersection_top).max(0.0);
    intersection_width >= 120.0 && intersection_height >= 100.0
}

fn load_icon() -> Option<egui::IconData> {
    let bytes = include_bytes!("../assets/app.ico");
    let image = image::load_from_memory_with_format(bytes, image::ImageFormat::Ico).ok()?;
    let rgba = image.to_rgba8();
    let (width, height) = rgba.dimensions();
    Some(egui::IconData {
        rgba: rgba.into_raw(),
        width,
        height,
    })
}

fn build_viewport(settings: &ReaderSettings) -> egui::ViewportBuilder {
    let (work_left, work_top, work_width, work_height) = platform::primary_work_area_logical();
    let width = settings.width.clamp(360.0, (work_width - 40.0).max(360.0));
    let height = settings.height.clamp(240.0, (work_height - 40.0).max(240.0));
    let virtual_screen = platform::virtual_screen_logical();
    let (left, top) = if settings.has_window_bounds
        && is_usable_bounds(settings.left, settings.top, width, height, virtual_screen)
    {
        (settings.left, settings.top)
    } else {
        (
            work_left + (work_width - width) / 2.0,
            work_top + (work_height - height) / 2.0,
        )
    };

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("墨隐")
        .with_app_id("Inkveil")
        .with_decorations(false)
        .with_transparent(true)
        .with_resizable(true)
        .with_taskbar(true)
        .with_min_inner_size([360.0_f32, 240.0_f32])
        .with_inner_size([width as f32, height as f32])
        .with_position([left as f32, top as f32])
        .with_window_level(if settings.topmost {
            egui::WindowLevel::AlwaysOnTop
        } else {
            egui::WindowLevel::Normal
        });
    if let Some(icon) = load_icon() {
        viewport = viewport.with_icon(icon);
    }
    viewport
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let startup = find_startup_file(&args);
    let mut settings = ReaderSettings::load();
    settings.normalize();
    let viewport = build_viewport(&settings);
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    let result = eframe::run_native(
        "墨隐",
        options,
        Box::new(move |cc| Ok(Box::new(app::InkveilApp::new(cc, settings, startup)))),
    );
    if let Err(error) = result {
        eprintln!("墨隐无法启动：{error}");
        platform::show_message_box(
            0,
            "墨隐无法启动",
            &format!("无法启动图形界面：{error}"),
        );
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_file_accepts_only_existing_regular_files() {
        let root = std::env::temp_dir().join(format!("inkveil-main-tests-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("创建测试目录");
        let novel = root.join("小说.txt");
        std::fs::write(&novel, "正文").expect("写入测试文件");

        let missing = root.join("不存在.txt").to_string_lossy().into_owned();
        let directory = root.to_string_lossy().into_owned();
        let novel_arg = novel.to_string_lossy().into_owned();
        let args = vec![
            "   ".to_owned(),
            missing.clone(),
            directory.clone(),
            novel_arg.clone(),
        ];
        let picked = find_startup_file(&args).expect("应选中第一个存在的普通文件");
        assert_eq!(
            Path::new(&picked),
            std::path::absolute(&novel).expect("绝对路径").as_path()
        );

        assert_eq!(
            find_startup_file(&["".to_owned(), missing, directory]),
            None,
            "空参数、不存在的路径与目录都应被忽略"
        );
        assert_eq!(find_startup_file(&[]), None);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn saved_window_bounds_need_enough_visible_area() {
        let screen = (0.0, 0.0, 1920.0, 1080.0);
        assert!(is_usable_bounds(100.0, 80.0, 880.0, 700.0, screen));
        // 左边界越出屏幕 700px，剩余可见宽度 180px，仍可使用。
        assert!(is_usable_bounds(-700.0, 100.0, 880.0, 700.0, screen));
        // 只剩 80px 可见宽度时不可用。
        assert!(!is_usable_bounds(-800.0, 100.0, 880.0, 700.0, screen));
        assert!(!is_usable_bounds(1900.0, 100.0, 880.0, 700.0, screen));
        assert!(!is_usable_bounds(100.0, 1060.0, 880.0, 700.0, screen));

        // 与虚拟屏幕的交集恰好为 120 × 100 时仍可用，任一方向再少则不可用。
        assert!(is_usable_bounds(1800.0, 980.0, 500.0, 500.0, screen));
        assert!(!is_usable_bounds(1801.0, 980.0, 500.0, 500.0, screen));
        assert!(!is_usable_bounds(1800.0, 981.0, 500.0, 500.0, screen));

        // 多显示器布局允许负坐标，交集按整个虚拟桌面计算。
        let dual = (-1920.0, 0.0, 3840.0, 1080.0);
        assert!(is_usable_bounds(-1800.0, 100.0, 880.0, 700.0, dual));
        assert!(!is_usable_bounds(-5000.0, 100.0, 880.0, 700.0, dual));

        assert!(!is_usable_bounds(f64::NAN, 0.0, 880.0, 700.0, screen));
        assert!(!is_usable_bounds(0.0, f64::INFINITY, 880.0, 700.0, screen));
        assert!(!is_usable_bounds(0.0, 0.0, 0.0, 700.0, screen));
        assert!(!is_usable_bounds(0.0, 0.0, 880.0, -1.0, screen));
    }
}
