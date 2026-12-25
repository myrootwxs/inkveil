//! 墨隐的主界面与交互状态机（egui/eframe），逐项对应原 WPF `MainWindow`。

use std::path::Path;
use std::time::{Duration, Instant};

use eframe::egui::scroll_area::ScrollBarVisibility;
use eframe::egui::text::LayoutJob;
use eframe::egui::{
    self, Align, Color32, Context, CornerRadius, CursorIcon, FontId, Id, Key, Layout, Margin,
    Modifiers, Order, Pos2, Rect, RichText, ScrollArea, Sense, Shadow, Stroke, TextFormat, Ui,
    Vec2, ViewportCommand, WindowLevel,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use inkveil::book::{BookResult, NovelBook};
use inkveil::settings::ReaderSettings;

use crate::fonts::{self, FontBook};
use crate::platform;
use crate::reader_view::ReaderView;
use crate::theme;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TopAction {
    More,
    Minimize,
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MenuTab {
    Chapters,
    Settings,
}

#[derive(Clone, Copy, Debug)]
struct Fade {
    start: Instant,
    from: f32,
    to: f32,
    duration_secs: f32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct LayoutKey {
    chapter_index: usize,
    font_size_bits: u64,
    doc_width_bits: u32,
    light_text: bool,
    text_opacity_byte: u8,
    fonts_generation: u64,
}

struct SettingsOutcome {
    background_opacity: f64,
    text_opacity: f64,
    font_size: f64,
    topmost: bool,
    auto_hide: bool,
    dark_text: bool,
    body_font: Option<String>,
    interface_font: Option<String>,
    exit: bool,
    combo_ids: Vec<Id>,
    font_scroll_pending: bool,
}

/// 墨隐应用状态。
pub struct InkveilApp {
    settings: ReaderSettings,
    hwnd: isize,
    hook_installed: bool,
    book: Option<NovelBook>,
    chapter_index: usize,
    menu_open: bool,
    menu_tab: MenuTab,
    chapter_search: String,
    scroll_chapter_to_current: bool,
    font_popup_open: bool,
    font_combo_ids: Vec<Id>,
    font_scroll_pending: bool,
    is_visible: bool,
    opacity: f32,
    fade: Option<Fade>,
    initial_reveal_until: Instant,
    suppress_hide_until: Instant,
    is_choosing_file: bool,
    save_deadline: Option<Instant>,
    fonts: FontBook,
    fonts_generation: u64,
    reader: ReaderView,
    layout_key: Option<LayoutKey>,
    pending_render_ratio: Option<f64>,
    pending_error: Option<(String, String)>,
    frames_rendered: u32,
    more_button_rect: Rect,
    menu_panel_rect: Rect,
    reader_rect: Rect,
    last_inner_rect: Option<Rect>,
    last_outer_rect: Option<Rect>,
}

impl InkveilApp {
    pub fn new(cc: &eframe::CreationContext<'_>, settings: ReaderSettings, startup: Option<String>) -> Self {
        let ctx = &cc.egui_ctx;
        let hwnd = cc
            .window_handle()
            .ok()
            .and_then(|handle| match handle.as_raw() {
                RawWindowHandle::Win32(win32) => Some(win32.hwnd.get() as isize),
                _ => None,
            })
            .unwrap_or(0);
        let hook_installed = platform::install_mouse_wheel_hook();
        platform::set_click_through(hwnd, false);

        let mut fonts = FontBook::new();
        let definitions =
            fonts.build_definitions(&settings.font_family_name, &settings.interface_font_family_name);
        ctx.set_fonts(definitions);
        apply_global_style(ctx);

        let now = Instant::now();
        let zero = Rect::from_min_size(Pos2::ZERO, Vec2::ZERO);
        let mut app = Self {
            settings,
            hwnd,
            hook_installed,
            book: None,
            chapter_index: 0,
            menu_open: false,
            menu_tab: MenuTab::Settings,
            chapter_search: String::new(),
            scroll_chapter_to_current: false,
            font_popup_open: false,
            font_combo_ids: Vec::new(),
            font_scroll_pending: true,
            is_visible: true,
            opacity: 1.0,
            fade: None,
            initial_reveal_until: now + Duration::from_millis(1100),
            suppress_hide_until: now,
            is_choosing_file: false,
            save_deadline: None,
            fonts,
            fonts_generation: 0,
            reader: ReaderView::new(),
            layout_key: None,
            pending_render_ratio: None,
            pending_error: None,
            frames_rendered: 0,
            more_button_rect: zero,
            menu_panel_rect: zero,
            reader_rect: zero,
            last_inner_rect: None,
            last_outer_rect: None,
        };

        let path_to_open = startup
            .filter(|path| !path.trim().is_empty() && Path::new(path).exists())
            .or_else(|| {
                app.settings
                    .last_book_path
                    .clone()
                    .filter(|path| !path.trim().is_empty() && Path::new(path).exists())
            });
        if let Some(path) = path_to_open {
            let restore_progress = app
                .settings
                .last_book_path
                .as_deref()
                .is_some_and(|last| last.eq_ignore_ascii_case(&path));
            let preferred_index = if restore_progress {
                app.settings.chapter_index
            } else {
                0
            };
            let preferred_ratio = if restore_progress {
                app.settings.chapter_scroll_ratio
            } else {
                0.0
            };
            if let Err(error) = app.load_book(&path, preferred_index, preferred_ratio, now) {
                app.pending_error = Some(("读取小说失败".to_owned(), error.message));
            }
        }
        platform::update_hook_state(hwnd, true, app.book.is_some(), false);
        app
    }

    fn light_text(&self) -> bool {
        self.settings.uses_light_text()
    }

    fn chrome_text(&self) -> Color32 {
        theme::text_color(self.light_text(), self.settings.text_opacity)
    }

    // ------------------------------------------------------------------
    // 显隐动画
    // ------------------------------------------------------------------

    fn update_fade(&mut self, now: Instant) {
        let Some(fade) = self.fade else {
            return;
        };
        let elapsed = now.saturating_duration_since(fade.start).as_secs_f32();
        let t = (elapsed / fade.duration_secs).clamp(0.0, 1.0);
        if t >= 1.0 {
            self.opacity = fade.to;
            self.fade = None;
            if fade.to <= 0.0 && !self.is_visible {
                self.opacity = 0.0;
                platform::set_click_through(self.hwnd, true);
            }
            return;
        }
        let shaped = if fade.to > fade.from {
            // QuadraticEase EaseOut
            1.0 - (1.0 - t) * (1.0 - t)
        } else {
            // QuadraticEase EaseIn
            t * t
        };
        self.opacity = fade.from + (fade.to - fade.from) * shaped;
    }

    fn reveal_window(&mut self, now: Instant) {
        self.is_visible = true;
        platform::set_click_through(self.hwnd, false);
        self.update_fade(now);
        if self.opacity < 0.01 {
            self.opacity = 0.0;
        }
        if self.opacity < 0.999 {
            self.fade = Some(Fade {
                start: now,
                from: self.opacity,
                to: 1.0,
                duration_secs: 0.170,
            });
        } else {
            self.opacity = 1.0;
            self.fade = None;
        }
    }

    fn close_menu(&mut self, ctx: &Context) {
        self.menu_open = false;
        self.chapter_search.clear();
        self.close_font_popups(ctx);
        self.font_popup_open = false;
        self.font_combo_ids.clear();
        self.font_scroll_pending = true;
    }

    fn hide_window(&mut self, now: Instant, ctx: &Context) {
        if !self.is_visible {
            return;
        }
        self.is_visible = false;
        let had_menu = self.menu_open;
        self.close_menu(ctx);
        if had_menu {
            self.suppress_hide_until = now + Duration::from_millis(450);
        }
        self.update_fade(now);
        if self.opacity <= 0.0 {
            self.opacity = 0.0;
            self.fade = None;
            platform::set_click_through(self.hwnd, true);
        } else {
            self.fade = Some(Fade {
                start: now,
                from: self.opacity,
                to: 0.0,
                duration_secs: 0.240,
            });
        }
    }

    fn visibility_tick(&mut self, now: Instant, ctx: &Context) {
        if self.hwnd == 0 || platform::is_minimized(self.hwnd) {
            return;
        }
        let minimized = ctx.input(|i| i.viewport().minimized.unwrap_or(false));
        if minimized {
            return;
        }
        let Some(cursor) = platform::get_cursor_position() else {
            return;
        };
        let Some(bounds) = platform::get_window_rect(self.hwnd) else {
            return;
        };
        let inside = bounds.contains(cursor);

        if !self.settings.auto_hide {
            if !self.is_visible {
                self.reveal_window(now);
            }
            return;
        }
        // 只有鼠标离开窗口时才自动隐身；切换程序不会触发隐藏。
        if inside {
            if !self.is_visible {
                self.reveal_window(now);
            }
            return;
        }
        let interaction_open = self.menu_open;
        if self.is_visible
            && !interaction_open
            && !self.is_choosing_file
            && now >= self.initial_reveal_until
            && now >= self.suppress_hide_until
        {
            self.hide_window(now, ctx);
        }
    }

    // ------------------------------------------------------------------
    // 状态与操作
    // ------------------------------------------------------------------

    fn capture_viewport(&mut self, ctx: &Context) {
        let info = ctx.input(|i| i.viewport().clone());
        if let Some(inner) = info.inner_rect {
            self.last_inner_rect = Some(inner);
        }
        if let Some(outer) = info.outer_rect {
            self.last_outer_rect = Some(outer);
        }
    }

    fn queue_save(&mut self, now: Instant) {
        self.save_deadline = Some(now + Duration::from_millis(1100));
    }

    fn save_settings_now(&mut self) {
        if let Some(book) = &self.book {
            self.settings.last_book_path = Some(book.file_path.clone());
            self.settings.chapter_index = self.chapter_index as i32;
            self.settings.chapter_scroll_ratio = self
                .pending_render_ratio
                .unwrap_or_else(|| self.reader.ratio());
        }
        self.settings.font_size = self.settings.font_size.clamp(15.0, 42.0);
        self.settings.text_theme = if self.light_text() {
            "light".to_owned()
        } else {
            "dark".to_owned()
        };
        self.settings.background_opacity = self.settings.background_opacity.clamp(0.0, 100.0);
        self.settings.text_opacity = self.settings.text_opacity.clamp(10.0, 100.0);
        self.settings.has_window_bounds = true;
        if let Some(inner) = self.last_inner_rect {
            if inner.width() > 0.0 && inner.height() > 0.0 {
                self.settings.width = inner.width() as f64;
                self.settings.height = inner.height() as f64;
            }
        }
        if let Some(outer) = self.last_outer_rect {
            if outer.left().is_finite() && outer.top().is_finite() {
                self.settings.left = outer.left() as f64;
                self.settings.top = outer.top() as f64;
            }
        } else if let Some(inner) = self.last_inner_rect {
            if inner.left().is_finite() && inner.top().is_finite() {
                self.settings.left = inner.left() as f64;
                self.settings.top = inner.top() as f64;
            }
        }
        self.settings.save();
    }

    fn load_book(
        &mut self,
        path: &str,
        preferred_index: i32,
        preferred_scroll_ratio: f64,
        now: Instant,
    ) -> BookResult<()> {
        let loaded = NovelBook::load(path)?;
        let last_index = loaded.chapters.len().saturating_sub(1) as i32;
        self.book = Some(loaded);
        self.chapter_index = preferred_index.clamp(0, last_index) as usize;
        self.pending_render_ratio = Some(preferred_scroll_ratio.clamp(0.0, 1.0));
        self.reader.clear();
        self.layout_key = None;
        self.menu_open = false;
        self.chapter_search.clear();
        self.scroll_chapter_to_current = false;
        self.font_popup_open = false;
        self.reveal_window(now);
        self.suppress_hide_until = now + Duration::from_millis(700);
        self.queue_save(now);
        Ok(())
    }

    fn go_to_chapter(&mut self, index: i32, now: Instant) {
        let Some(book) = &self.book else {
            return;
        };
        if book.chapters.is_empty() {
            return;
        }
        let last = book.chapters.len().saturating_sub(1) as i32;
        let target = index.clamp(0, last) as usize;
        if target == self.chapter_index {
            return;
        }
        self.chapter_index = target;
        self.pending_render_ratio = Some(0.0);
        self.layout_key = None;
        self.suppress_hide_until = now + Duration::from_millis(400);
        self.queue_save(now);
    }

    fn change_font_size(&mut self, delta: f64, now: Instant) {
        let next = (self.settings.font_size + delta).clamp(15.0, 42.0);
        if (next - self.settings.font_size).abs() < 0.01 {
            return;
        }
        self.pending_render_ratio = Some(self.reader.ratio());
        self.settings.font_size = next;
        self.layout_key = None;
        self.queue_save(now);
    }

    fn toggle_theme(&mut self, now: Instant) {
        let light = self.light_text();
        self.pending_render_ratio = Some(self.reader.ratio());
        self.settings.text_theme = if light { "dark" } else { "light" }.to_owned();
        self.layout_key = None;
        self.queue_save(now);
    }

    fn toggle_topmost(&mut self, ctx: &Context, now: Instant) {
        self.settings.topmost = !self.settings.topmost;
        ctx.send_viewport_cmd(ViewportCommand::WindowLevel(if self.settings.topmost {
            WindowLevel::AlwaysOnTop
        } else {
            WindowLevel::Normal
        }));
        self.queue_save(now);
    }

    fn toggle_auto_hide(&mut self, now: Instant) {
        self.settings.auto_hide = !self.settings.auto_hide;
        if !self.settings.auto_hide {
            self.reveal_window(now);
        } else {
            self.suppress_hide_until = now + Duration::from_millis(250);
        }
        self.queue_save(now);
    }

    fn apply_fonts(&mut self, ctx: &Context) {
        let definitions = self
            .fonts
            .build_definitions(&self.settings.font_family_name, &self.settings.interface_font_family_name);
        ctx.set_fonts(definitions);
        self.fonts_generation = self.fonts_generation.wrapping_add(1);
        self.pending_render_ratio = Some(self.reader.ratio());
        self.layout_key = None;
        ctx.request_repaint();
    }

    fn show_error(&mut self, title: &str, message: &str, now: Instant) {
        self.reveal_window(now);
        platform::update_hook_state(
            self.hwnd,
            self.is_visible,
            self.book.is_some(),
            true,
        );
        platform::show_message_box(self.hwnd, title, message);
    }

    fn close_font_popups(&mut self, ctx: &Context) {
        for id in self.font_combo_ids.drain(..) {
            egui::Popup::close_id(ctx, id.with("popup"));
        }
    }

    fn open_novel(&mut self, frame: &eframe::Frame, now: Instant) {
        self.is_choosing_file = true;
        self.reveal_window(now);
        // 模态对话框会阻塞本帧的结束逻辑，先原子地标记为 blocked，避免钩子拦截滚轮。
        platform::update_hook_state(self.hwnd, self.is_visible, self.book.is_some(), true);
        let picked = rfd::FileDialog::new()
            .set_title("选择小说")
            .set_parent(frame)
            .add_filter("小说文件 (*.txt;*.md;*.epub)", &["txt", "md", "epub"])
            .add_filter("EPUB 小说 (*.epub)", &["epub"])
            .add_filter("文本小说 (*.txt;*.md)", &["txt", "md"])
            .add_filter("所有文件 (*.*)", &["*"])
            .pick_file();
        self.is_choosing_file = false;
        let after = Instant::now();
        self.suppress_hide_until = after + Duration::from_millis(500);
        if let Some(path) = picked {
            let path = path.to_string_lossy().into_owned();
            if let Err(error) = self.load_book(&path, 0, 0.0, after) {
                self.show_error("读取小说失败", &error.message, after);
            }
        }
        platform::update_hook_state(
            self.hwnd,
            self.is_visible,
            self.book.is_some(),
            self.menu_open || self.font_popup_open,
        );
    }

    fn handle_dropped_files(&mut self, ctx: &Context) {
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        if dropped.is_empty() {
            return;
        }
        for file in dropped {
            let path = file.path();
            if !is_novel_path(path) {
                continue;
            }
            let path = path.to_string_lossy().into_owned();
            let now = Instant::now();
            if let Err(error) = self.load_book(&path, 0, 0.0, now) {
                self.show_error("读取小说失败", &error.message, now);
            }
            break;
        }
    }

    fn handle_shortcuts(&mut self, ui: &mut Ui, frame: &eframe::Frame, now: Instant) {
        let ctx = ui.ctx().clone();
        let escape_available = self.menu_open && !self.font_popup_open;
        let escape = escape_available
            && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        if escape {
            self.close_menu(&ctx);
            self.suppress_hide_until = now + Duration::from_millis(450);
            return;
        }

        let open = ui.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::O));
        if open {
            self.open_novel(frame, now);
            return;
        }
        let plus = ui.input_mut(|i| {
            i.consume_key(Modifiers::CTRL, Key::Plus) || i.consume_key(Modifiers::CTRL, Key::Equals)
        });
        if plus {
            self.change_font_size(1.0, now);
            return;
        }
        let minus = ui.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::Minus));
        if minus {
            self.change_font_size(-1.0, now);
            return;
        }
        let theme_key = ui.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::T));
        if theme_key {
            self.toggle_theme(now);
            return;
        }
        let topmost_key = ui.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::P));
        if topmost_key {
            self.toggle_topmost(&ctx, now);
            return;
        }
        let hide_key = ui.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::H));
        if hide_key {
            self.toggle_auto_hide(now);
            return;
        }
        let left = ui.input_mut(|i| i.consume_key(Modifiers::ALT, Key::ArrowLeft));
        if left {
            self.go_to_chapter(self.chapter_index as i32 - 1, now);
            return;
        }
        let right = ui.input_mut(|i| i.consume_key(Modifiers::ALT, Key::ArrowRight));
        if right {
            self.go_to_chapter(self.chapter_index as i32 + 1, now);
            return;
        }
        // egui-winit 会把 Ctrl+C 优先转换为 Event::Copy，而不是普通按键事件；
        // 同时保留对 Key::C 的判断，兼容未启用剪贴板快捷键的输入路径。
        let copy = ui.input(|i| {
            i.events.iter().any(|event| matches!(event, egui::Event::Copy))
                || (i.modifiers.ctrl && i.key_pressed(Key::C))
        });
        if copy && ctx.memory(|memory| memory.focused().is_none()) {
            if let Some(text) = self.reader.selected_text() {
                ctx.copy_text(text);
            }
        }
    }

    fn handle_wheel(&mut self, ui: &mut Ui, now: Instant) {
        let events = platform::take_wheel_events();
        if !events.is_empty() {
            for event in events {
                if event.control {
                    self.change_font_size(if event.delta > 0 { 1.0 } else { -1.0 }, now);
                } else if self.book.is_some() && self.reader.scroll_by(event.delta as f32) {
                    self.queue_save(now);
                }
            }
            return;
        }
        if self.hook_installed {
            return;
        }
        // 低级钩子安装失败时的回退：只处理未被 egui 滚动区域接管的滚轮。
        let (scroll, ctrl, pointer) = ui.input(|i| {
            (
                i.smooth_scroll_delta.y,
                i.modifiers.ctrl,
                i.pointer.hover_pos(),
            )
        });
        if scroll == 0.0 || self.is_choosing_file {
            return;
        }
        let Some(pointer) = pointer else {
            return;
        };
        let over_panel = self.menu_open && self.menu_panel_rect.contains(pointer);
        let over_other_popup =
            self.font_popup_open || egui::Popup::is_any_open(ui.ctx());
        if over_panel || over_other_popup {
            return;
        }
        if ctrl {
            self.change_font_size(if scroll > 0.0 { 1.0 } else { -1.0 }, now);
        } else if self.book.is_some() && self.reader.scroll_by(scroll) {
            self.queue_save(now);
        }
    }

    fn ensure_reader(&mut self, ctx: &Context, doc_width: f32, viewport_height: f32) {
        let Some(book) = self.book.as_ref() else {
            self.layout_key = None;
            return;
        };
        let key = LayoutKey {
            chapter_index: self.chapter_index,
            font_size_bits: self.settings.font_size.to_bits(),
            doc_width_bits: doc_width.to_bits(),
            light_text: self.light_text(),
            text_opacity_byte: theme::text_alpha(self.settings.text_opacity),
            fonts_generation: self.fonts_generation,
        };
        if self.layout_key.as_ref() == Some(&key) {
            return;
        }
        let ratio = self
            .pending_render_ratio
            .take()
            .unwrap_or_else(|| self.reader.ratio());
        self.reader.rebuild(
            ctx,
            book,
            self.chapter_index,
            &self.settings,
            doc_width,
            viewport_height,
            ratio,
        );
        self.layout_key = Some(key);
    }

    // ------------------------------------------------------------------
    // 顶栏、空态、底栏
    // ------------------------------------------------------------------

    fn show_top_bar(&mut self, ui: &mut Ui, now: Instant, screen: Rect) {
        let ctx = ui.ctx().clone();
        let origin = screen.min;
        let width = screen.width();
        let compact = width < 520.0;
        let base = self.chrome_text();
        let file_label = match &self.book {
            Some(book) => format!("{}   {} 章", book.title, book.chapters.len()),
            None => "尚未打开小说".to_owned(),
        };

        let labels = [
            ("···", "章节与设置", 14.0_f32, false),
            ("—", "最小化", 12.0, false),
            ("×", "退出", 17.0, true),
        ];
        let actions = [TopAction::More, TopAction::Minimize, TopAction::Close];
        let widths = [32.0_f32, 28.0, 28.0];
        let gaps = [0.0_f32, 4.0, 2.0];
        let stack_width: f32 = widths.iter().sum::<f32>() + gaps.iter().sum::<f32>();
        let stack_start = origin.x + width - 16.0 - stack_width;

        // 品牌与文件名标签（窄屏隐藏）。
        if !compact {
            let brand_galley = ui.painter().layout_no_wrap(
                "墨隐".to_owned(),
                fonts::ui_bold_font(18.0),
                base,
            );
            let center_y = origin.y + 33.0;
            let brand_pos = Pos2::new(
                origin.x + 16.0,
                center_y - brand_galley.size().y / 2.0,
            );
            ui.painter().galley(brand_pos, brand_galley.clone(), base);
            let file_x = origin.x + 16.0 + brand_galley.size().x + 12.0;
            let file_max = stack_start - file_x - 4.0;
            if file_max > 8.0 {
                let file_color = theme::with_opacity(base, 0.7);
                let file_galley = truncated_galley(
                    ui.painter(),
                    &file_label,
                    fonts::ui_font(11.5),
                    file_color,
                    file_max,
                );
                let file_pos = Pos2::new(
                    file_x,
                    center_y - file_galley.size().y / 2.0,
                );
                ui.painter().galley(file_pos, file_galley, file_color);
            }
        }

        // 顶部留白拖动区域。
        if stack_start > origin.x + 16.0 {
            let drag_rect = Rect::from_min_max(
                Pos2::new(origin.x + 16.0, origin.y + 12.0),
                Pos2::new(stack_start, origin.y + 54.0),
            );
            let drag_response = ui.interact(
                drag_rect,
                ui.make_persistent_id("inkveil_topbar_drag"),
                Sense::click_and_drag(),
            );
            if drag_response.hovered() {
                ctx.set_cursor_icon(CursorIcon::AllScroll);
            }
            if drag_response.is_pointer_button_down_on()
                && ui.input(|i| i.pointer.primary_pressed())
            {
                ctx.send_viewport_cmd(ViewportCommand::StartDrag);
            }
        }

        let mut x = stack_start;
        let mut triggered: Vec<TopAction> = Vec::new();
        for index in 0..actions.len() {
            x += gaps[index];
            let action = actions[index];
            let button_width = widths[index];
            let rect = Rect::from_min_size(
                Pos2::new(x, origin.y + 19.0),
                Vec2::new(button_width, 28.0),
            );
            x += button_width;
            if action == TopAction::More {
                self.more_button_rect = rect;
            }
            let response = ui.interact(
                rect,
                ui.make_persistent_id(("inkveil_top_action", index)),
                Sense::click(),
            );
            let (label, tooltip, font_size, danger) = labels[index];
            let pressed = response.is_pointer_button_down_on();
            let hovered = response.hovered();
            if hovered || (action == TopAction::More && self.menu_open) {
                let hover_color = if danger {
                    Color32::from_rgba_unmultiplied(0xC8, 0x4A, 0x43, 0x66)
                } else {
                    Color32::from_rgba_unmultiplied(0xD8, 0xA4, 0x5B, 0x38)
                };
                let fill = if pressed {
                    theme::with_opacity(hover_color, 0.64)
                } else {
                    hover_color
                };
                ui.painter().rect_filled(rect, CornerRadius::same(9), fill);
            }
            let color = theme::with_opacity(base, if pressed { 0.64 } else { 1.0 });
            let galley = ui
                .painter()
                .layout_no_wrap(label.to_owned(), fonts::ui_font(font_size), color);
            let pos = rect.center() - galley.size() / 2.0;
            ui.painter().galley(pos, galley, color);
            let response = response
                .on_hover_cursor(CursorIcon::PointingHand)
                .on_hover_text(tooltip);
            if response.clicked() {
                triggered.push(action);
            }
        }

        for action in triggered {
            self.apply_top_action(action, &ctx, now);
        }
    }

    fn apply_top_action(&mut self, action: TopAction, ctx: &Context, now: Instant) {
        match action {
            TopAction::More => {
                if self.menu_open {
                    self.close_menu(ctx);
                    self.suppress_hide_until = now + Duration::from_millis(450);
                } else {
                    self.menu_open = true;
                    self.menu_tab = if self.book.is_some() {
                        MenuTab::Chapters
                    } else {
                        MenuTab::Settings
                    };
                    self.chapter_search.clear();
                    self.scroll_chapter_to_current = self.menu_tab == MenuTab::Chapters;
                    self.font_scroll_pending = true;
                }
            }
            TopAction::Minimize => ctx.send_viewport_cmd(ViewportCommand::Minimized(true)),
            TopAction::Close => ctx.send_viewport_cmd(ViewportCommand::Close),
        }
    }

    fn show_empty_state(
        &mut self,
        ui: &mut Ui,
        frame: &eframe::Frame,
        now: Instant,
        screen: Rect,
    ) {
        let ctx = ui.ctx().clone();
        let origin = screen.min;
        let content_rect = Rect::from_min_max(
            Pos2::new(origin.x + 22.0, origin.y + 58.0),
            Pos2::new(origin.x + screen.width() - 10.0, origin.y + screen.height() - 36.0),
        );
        let base = self.chrome_text();
        let max_width = content_rect.width().min(520.0).max(80.0);
        let center_x = content_rect.center().x;

        let mut title_job = centered_job(max_width);
        title_job.append(
            "把小说放进这片空白",
            0.0,
            TextFormat {
                font_id: fonts::ui_font(30.0),
                color: base,
                ..Default::default()
            },
        );
        let subtitle_color = theme::with_opacity(base, 0.78);
        let mut subtitle_job = centered_job(max_width);
        subtitle_job.append(
            "拖入 TXT 或 EPUB 文件，或按 Ctrl+O 选择\n鼠标离开后，窗口会完全隐入桌面",
            0.0,
            TextFormat {
                font_id: fonts::ui_font(14.0),
                color: subtitle_color,
                line_height: Some(25.0),
                ..Default::default()
            },
        );
        let (title_galley, subtitle_galley) = ctx.fonts_mut(|fonts| {
            (
                fonts.layout_job(title_job),
                fonts.layout_job(subtitle_job),
            )
        });
        let total_height =
            title_galley.size().y + 18.0 + 1.0 + 18.0 + subtitle_galley.size().y;
        let mut y = content_rect.center().y - total_height / 2.0;
        ui.painter().galley(
            Pos2::new(center_x, y),
            title_galley.clone(),
            base,
        );
        y += title_galley.size().y + 18.0;
        ui.painter().rect_filled(
            Rect::from_min_size(Pos2::new(center_x - 26.0, y), Vec2::new(52.0, 1.0)),
            0.0,
            Color32::from_rgba_unmultiplied(0xD8, 0xA4, 0x5B, 0x88),
        );
        y += 1.0 + 18.0;
        ui.painter().galley(
            Pos2::new(center_x, y),
            subtitle_galley,
            subtitle_color,
        );

        let response = ui.interact(
            content_rect,
            ui.make_persistent_id("inkveil_empty_panel"),
            Sense::click(),
        );
        if response.hovered() {
            ctx.set_cursor_icon(CursorIcon::PointingHand);
        }
        if response.clicked() {
            self.open_novel(frame, now);
        }
    }

    fn show_bottom_bar(&mut self, ui: &mut Ui, screen: Rect) {
        let origin = screen.min;
        let width = screen.width();
        let base = self.chrome_text();
        let status_text = match &self.book {
            Some(book) => {
                let percent = (self.reader.ratio() * 100.0)
                    .round_ties_even()
                    .clamp(0.0, 100.0) as i32;
                format!(
                    "第 {} / {} 章   ·   已读 {}%",
                    self.chapter_index + 1,
                    book.chapters.len(),
                    percent
                )
            }
            None => "拖入 TXT 或 EPUB 小说，或按 Ctrl+O 打开".to_owned(),
        };
        let center_y = origin.y + screen.height() - 24.0;
        let status_x = origin.x + 22.0;
        let right_edge = origin.x + width - 24.0;
        let status_color = theme::with_opacity(base, 0.72);
        let status_galley = truncated_galley(
            ui.painter(),
            &status_text,
            fonts::ui_font(11.0),
            status_color,
            (right_edge - status_x).max(1.0),
        );
        let status_pos = Pos2::new(
            status_x,
            center_y - status_galley.size().y / 2.0,
        );
        ui.painter()
            .galley(status_pos, status_galley, status_color);
    }

    fn draw_scroll_indicator(&self, ui: &mut Ui, screen: Rect, reader_rect: Rect) {
        if self.book.is_none() || !self.reader.is_scrollable() {
            return;
        }
        let total = self.reader.total_height();
        let viewport = self.reader.viewport_height();
        if total <= 0.0 || viewport <= 0.0 {
            return;
        }
        let available = (reader_rect.height() - 48.0).max(0.0);
        if available <= 0.0 {
            return;
        }
        let ratio = self.reader.ratio() as f32;
        let thumb_height = (available * (viewport / total)).max(24.0).min(available);
        let top = reader_rect.top() + 18.0 + (available - thumb_height) * ratio.clamp(0.0, 1.0);
        let x = screen.max.x - 15.0;
        ui.painter().rect_filled(
            Rect::from_min_size(Pos2::new(x, top), Vec2::new(3.0, thumb_height)),
            CornerRadius::same(2),
            theme::scroll_indicator_color(self.light_text()),
        );
    }

    // ------------------------------------------------------------------
    // 右上角章节与设置面板
    // ------------------------------------------------------------------

    fn show_menu_panel(
        &mut self,
        ctx: &Context,
        frame: &eframe::Frame,
        now: Instant,
        screen: Rect,
    ) {
        if self.menu_tab == MenuTab::Settings {
            self.fonts.ensure_loaded();
        }
        let families = self.fonts.families();
        let panel_width = 360.0_f32.min((screen.width() - 36.0).max(0.0));
        let max_panel_height = (screen.height() - 68.0).max(0.0);
        if panel_width <= 0.0 || max_panel_height <= 0.0 {
            return;
        }
        let position = Pos2::new(
            screen.right() - 18.0 - panel_width,
            screen.top() + 58.0,
        );
        let content_width = (panel_width - 36.0).max(0.0);
        let max_view_height = (max_panel_height - 36.0).max(0.0);
        let opacity = self.opacity;
        let current_tab = self.menu_tab;
        let book = self.book.as_ref();
        let chapter_index = self.chapter_index;
        let scroll_now = self.scroll_chapter_to_current;
        let mut search = std::mem::take(&mut self.chapter_search);

        let mut new_tab: Option<MenuTab> = None;
        let mut close_panel = false;
        let mut chosen_chapter: Option<usize> = None;
        let mut goto_prev = false;
        let mut goto_next = false;
        let mut open_book = false;
        let mut exit_clicked = false;
        let mut combo_ids: Vec<Id> = Vec::new();
        let mut font_scroll_pending = self.font_scroll_pending;
        let current_body = self.settings.font_family_name.clone();
        let current_interface = self.settings.interface_font_family_name.clone();
        let mut background_opacity = self.settings.background_opacity.round_ties_even();
        let mut text_opacity = self.settings.text_opacity.round_ties_even();
        let mut font_size = self
            .settings
            .font_size
            .round_ties_even()
            .clamp(15.0, 42.0);
        let mut topmost = self.settings.topmost;
        let mut auto_hide = self.settings.auto_hide;
        let mut dark_text = !self.light_text();
        let mut chosen_body: Option<String> = None;
        let mut chosen_interface: Option<String> = None;

        let area = egui::Area::new(Id::unique("inkveil_menu_area"))
            .order(Order::Foreground)
            .fixed_pos(position)
            .interactable(true)
            .movable(false)
            .constrain(true)
            .show(ctx, |ui| {
                ui.set_opacity(opacity);
                ui.set_width(panel_width);
                egui::Frame::NONE
                    .fill(theme::panel_background())
                    .stroke(Stroke::new(1.0, theme::panel_border()))
                    .corner_radius(CornerRadius::same(15))
                    .inner_margin(Margin::same(18))
                    .shadow(Shadow {
                        offset: [0, 5],
                        blur: 24,
                        spread: 0,
                        color: Color32::from_black_alpha(130),
                    })
                    .show(ui, |ui| {
                        ui.set_width(content_width);
                        ui.set_min_width(content_width);
                        ui.set_max_width(content_width);
                        ui.spacing_mut().item_spacing = Vec2::ZERO;
                        ui.style_mut().visuals.override_text_color =
                            Some(theme::panel_text());

                        // 页签与关闭按钮
                        let (header_rect, _) = ui.allocate_exact_size(
                            Vec2::new(content_width, 28.0),
                            Sense::hover(),
                        );
                        let tab_width = 50.0_f32;
                        let chapters_tab_rect = Rect::from_min_size(
                            header_rect.min,
                            Vec2::new(tab_width, 28.0),
                        );
                        let settings_tab_rect = Rect::from_min_size(
                            Pos2::new(header_rect.left() + tab_width + 2.0, header_rect.top()),
                            Vec2::new(tab_width, 28.0),
                        );
                        if menu_tab_button(
                            ui,
                            chapters_tab_rect,
                            "章节",
                            current_tab == MenuTab::Chapters,
                            "inkveil_tab_chapters",
                        ) && current_tab != MenuTab::Chapters
                        {
                            new_tab = Some(MenuTab::Chapters);
                        }
                        if menu_tab_button(
                            ui,
                            settings_tab_rect,
                            "设置",
                            current_tab == MenuTab::Settings,
                            "inkveil_tab_settings",
                        ) && current_tab != MenuTab::Settings
                        {
                            new_tab = Some(MenuTab::Settings);
                        }
                        let close_rect = Rect::from_min_size(
                            Pos2::new(header_rect.right() - 28.0, header_rect.top()),
                            Vec2::new(28.0, 28.0),
                        );
                        if panel_hover_button(
                            ui,
                            close_rect,
                            "×",
                            fonts::ui_font(15.0),
                            "关闭（Esc）",
                            "inkveil_menu_close",
                        ) {
                            close_panel = true;
                        }
                        ui.add_space(10.0);

                        match current_tab {
                            MenuTab::Chapters => {
                                // 搜索框
                                let search_id = Id::unique("inkveil_chapter_search");
                                let focused =
                                    ui.ctx().memory(|memory| memory.has_focus(search_id));
                                let border = if focused {
                                    Color32::from_rgba_unmultiplied(0xD8, 0xA4, 0x5B, 0xCC)
                                } else {
                                    Color32::from_rgba_unmultiplied(0xFF, 0xFF, 0xFF, 0x38)
                                };
                                egui::Frame::NONE
                                    .fill(Color32::from_rgb(0x2A, 0x26, 0x21))
                                    .stroke(Stroke::new(1.0, border))
                                    .corner_radius(CornerRadius::same(8))
                                    .inner_margin(Margin::symmetric(10, 6))
                                    .show(ui, |ui| {
                                        let inner_width = (content_width - 20.0).max(0.0);
                                        ui.set_width(inner_width);
                                        ui.spacing_mut().item_spacing = Vec2::ZERO;
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing =
                                                Vec2::new(4.0, 0.0);
                                            let clear_width = if search.is_empty() {
                                                0.0
                                            } else {
                                                20.0
                                            };
                                            let edit_width =
                                                (inner_width - clear_width - 4.0).max(30.0);
                                            let response = ui.add_sized(
                                                Vec2::new(edit_width, 20.0),
                                                egui::TextEdit::singleline(&mut search)
                                                    .id(search_id)
                                                    .hint_text(
                                                        RichText::new("搜索章节名…")
                                                            .font(fonts::ui_font(13.0))
                                                            .color(theme::with_opacity(
                                                                theme::panel_text(),
                                                                0.42,
                                                            )),
                                                    )
                                                    .font(fonts::ui_font(13.0))
                                                    .text_color(theme::panel_text())
                                                    .frame(egui::Frame::NONE)
                                                    .margin(Margin::ZERO)
                                                    .align(egui::Align2::LEFT_CENTER),
                                            );
                                            let _ = response;
                                            if !search.is_empty() {
                                                let (clear_rect, clear_response) =
                                                    ui.allocate_exact_size(
                                                        Vec2::new(20.0, 20.0),
                                                        Sense::click(),
                                                    );
                                                let hovered = clear_response.hovered();
                                                if hovered {
                                                    ui.painter().rect_filled(
                                                        clear_rect,
                                                        CornerRadius::same(6),
                                                        Color32::from_rgba_unmultiplied(
                                                            0xD8, 0xA4, 0x5B, 0x30,
                                                        ),
                                                    );
                                                }
                                                let clear_color = theme::with_opacity(
                                                    theme::panel_text(),
                                                    if hovered { 1.0 } else { 0.65 },
                                                );
                                                let clear_galley =
                                                    ui.painter().layout_no_wrap(
                                                        "×".to_owned(),
                                                        fonts::ui_font(12.0),
                                                        clear_color,
                                                    );
                                                ui.painter().galley(
                                                    clear_rect.center()
                                                        - clear_galley.size() / 2.0,
                                                    clear_galley,
                                                    clear_color,
                                                );
                                                if clear_response
                                                    .on_hover_cursor(
                                                        CursorIcon::PointingHand,
                                                    )
                                                    .on_hover_text("清空搜索")
                                                    .clicked()
                                                {
                                                    search.clear();
                                                    ui.ctx().memory_mut(|memory| {
                                                        memory.request_focus(search_id);
                                                    });
                                                }
                                            }
                                        });
                                    });
                                ui.add_space(8.0);

                                if let Some(book) = book {
                                    let total = book.chapters.len();
                                    let filtered = inkveil::book::filter_chapter_indices(
                                        &book.chapters,
                                        &search,
                                    );
                                    let has_query = !search.trim().is_empty();
                                    if has_query {
                                        let (stats_rect, _) = ui.allocate_exact_size(
                                            Vec2::new(content_width, 20.0),
                                            Sense::hover(),
                                        );
                                        let stats_text = if filtered.is_empty() {
                                            "没有匹配的章节".to_owned()
                                        } else {
                                            format!("匹配 {} / {} 章", filtered.len(), total)
                                        };
                                        let color =
                                            theme::with_opacity(theme::panel_text(), 0.56);
                                        let galley = ui.painter().layout_no_wrap(
                                            stats_text,
                                            fonts::ui_font(10.5),
                                            color,
                                        );
                                        ui.painter().galley(
                                            Pos2::new(
                                                stats_rect.left(),
                                                stats_rect.center().y
                                                    - galley.size().y / 2.0,
                                            ),
                                            galley,
                                            color,
                                        );
                                        ui.add_space(4.0);
                                    }
                                    let stats_height = if has_query { 24.0 } else { 0.0 };
                                    let list_max_height = (max_view_height
                                        - 28.0
                                        - 10.0
                                        - 34.0
                                        - 8.0
                                        - stats_height
                                        - 6.0
                                        - 28.0)
                                        .max(20.0)
                                        .min(420.0);
                                    if filtered.is_empty() {
                                        let (empty_rect, _) = ui.allocate_exact_size(
                                            Vec2::new(content_width, 64.0),
                                            Sense::hover(),
                                        );
                                        let empty_text = if has_query {
                                            "没有匹配的章节"
                                        } else {
                                            "没有可显示的章节"
                                        };
                                        let color =
                                            theme::with_opacity(theme::panel_text(), 0.5);
                                        let galley = ui.painter().layout_no_wrap(
                                            empty_text.to_owned(),
                                            fonts::ui_font(12.0),
                                            color,
                                        );
                                        ui.painter().galley(
                                            Pos2::new(
                                                empty_rect.center().x - galley.size().x / 2.0,
                                                empty_rect.center().y - galley.size().y / 2.0,
                                            ),
                                            galley,
                                            color,
                                        );
                                    } else {
                                        let list_height = ((filtered.len() as f32) * 34.0)
                                            .min(list_max_height)
                                            .max(34.0);
                                        ScrollArea::vertical()
                                            .id_salt("inkveil_chapter_list")
                                            .max_height(list_height)
                                            .auto_shrink([false, false])
                                            .scroll_bar_visibility(
                                                ScrollBarVisibility::AlwaysHidden,
                                            )
                                            .show(ui, |ui| {
                                                ui.set_width(content_width);
                                                ui.spacing_mut().item_spacing = Vec2::ZERO;
                                                for &index in &filtered {
                                                    let chapter = &book.chapters[index];
                                                    let (row_rect, response) =
                                                        ui.allocate_exact_size(
                                                            Vec2::new(content_width, 34.0),
                                                            Sense::click(),
                                                        );
                                                    let selected = index == chapter_index;
                                                    let bg_rect = Rect::from_min_max(
                                                        Pos2::new(
                                                            row_rect.left(),
                                                            row_rect.top() + 1.0,
                                                        ),
                                                        Pos2::new(
                                                            row_rect.right(),
                                                            row_rect.bottom() - 1.0,
                                                        ),
                                                    );
                                                    if selected {
                                                        ui.painter().rect_filled(
                                                            bg_rect,
                                                            CornerRadius::same(7),
                                                            Color32::from_rgba_unmultiplied(
                                                                0xD8, 0xA4, 0x5B, 0x42,
                                                            ),
                                                        );
                                                    } else if response.hovered() {
                                                        ui.painter().rect_filled(
                                                            bg_rect,
                                                            CornerRadius::same(7),
                                                            Color32::from_rgba_unmultiplied(
                                                                0xD8, 0xA4, 0x5B, 0x24,
                                                            ),
                                                        );
                                                    }
                                                    let depth = chapter
                                                        .toc_depth
                                                        .max(0)
                                                        .min(3)
                                                        as usize;
                                                    let label = format!(
                                                        "{:03}   {}{}",
                                                        index + 1,
                                                        "　".repeat(depth),
                                                        chapter.title
                                                    );
                                                    let color = theme::panel_text();
                                                    let galley = truncated_galley(
                                                        ui.painter(),
                                                        &label,
                                                        fonts::ui_font(13.0),
                                                        color,
                                                        (content_width - 20.0).max(1.0),
                                                    );
                                                    let pos = Pos2::new(
                                                        row_rect.left() + 10.0,
                                                        row_rect.center().y
                                                            - galley.size().y / 2.0,
                                                    );
                                                    ui.painter().galley(pos, galley, color);
                                                    if scroll_now && selected {
                                                        ui.scroll_to_rect(
                                                            row_rect,
                                                            Some(Align::Center),
                                                        );
                                                    }
                                                    let response = response.on_hover_cursor(
                                                        CursorIcon::PointingHand,
                                                    );
                                                    if response.clicked() {
                                                        chosen_chapter = Some(index);
                                                    }
                                                }
                                            });
                                    }
                                    ui.add_space(6.0);
                                    let (footer_rect, _) = ui.allocate_exact_size(
                                        Vec2::new(content_width, 28.0),
                                        Sense::hover(),
                                    );
                                    let half = (content_width - 6.0) / 2.0;
                                    let prev_rect = Rect::from_min_size(
                                        footer_rect.min,
                                        Vec2::new(half, 28.0),
                                    );
                                    let next_rect = Rect::from_min_size(
                                        Pos2::new(
                                            footer_rect.left() + half + 6.0,
                                            footer_rect.top(),
                                        ),
                                        Vec2::new(half, 28.0),
                                    );
                                    if panel_action_button(
                                        ui,
                                        prev_rect,
                                        "‹  上一章",
                                        fonts::ui_font(12.0),
                                        chapter_index > 0,
                                        "上一章 (Alt+←)",
                                        "inkveil_chapter_prev",
                                    ) {
                                        goto_prev = true;
                                    }
                                    if panel_action_button(
                                        ui,
                                        next_rect,
                                        "下一章  ›",
                                        fonts::ui_font(12.0),
                                        chapter_index + 1 < total,
                                        "下一章 (Alt+→)",
                                        "inkveil_chapter_next",
                                    ) {
                                        goto_next = true;
                                    }
                                } else {
                                    ui.add_space(24.0);
                                    let (notice_rect, _) = ui.allocate_exact_size(
                                        Vec2::new(content_width, 22.0),
                                        Sense::hover(),
                                    );
                                    let color =
                                        theme::with_opacity(theme::panel_text(), 0.62);
                                    let galley = ui.painter().layout_no_wrap(
                                        "尚未打开小说".to_owned(),
                                        fonts::ui_font(13.0),
                                        color,
                                    );
                                    ui.painter().galley(
                                        Pos2::new(
                                            notice_rect.center().x - galley.size().x / 2.0,
                                            notice_rect.center().y - galley.size().y / 2.0,
                                        ),
                                        galley,
                                        color,
                                    );
                                    ui.add_space(12.0);
                                    let (open_rect, _) = ui.allocate_exact_size(
                                        Vec2::new(content_width, 32.0),
                                        Sense::hover(),
                                    );
                                    if panel_hover_button(
                                        ui,
                                        open_rect,
                                        "打开小说…",
                                        fonts::ui_font(12.0),
                                        "打开小说 (Ctrl+O)",
                                        "inkveil_menu_open_empty",
                                    ) {
                                        open_book = true;
                                    }
                                    ui.add_space(20.0);
                                }
                            }
                            MenuTab::Settings => {
                                ScrollArea::vertical()
                                    .id_salt("inkveil_settings_scroll")
                                    .max_height(max_view_height)
                                    .auto_shrink([false, true])
                                    .show(ui, |ui| {
                                        ui.set_width(content_width);
                                        ui.spacing_mut().item_spacing = Vec2::ZERO;

                                        settings_label(ui, "字号");
                                        ui.add_space(6.0);
                                        let (row_rect, _) = ui.allocate_exact_size(
                                            Vec2::new(content_width, 30.0),
                                            Sense::hover(),
                                        );
                                        let step_button = 34.0_f32;
                                        let minus_rect = Rect::from_min_size(
                                            row_rect.min,
                                            Vec2::new(step_button, 30.0),
                                        );
                                        let plus_rect = Rect::from_min_size(
                                            Pos2::new(
                                                row_rect.right() - step_button,
                                                row_rect.top(),
                                            ),
                                            Vec2::new(step_button, 30.0),
                                        );
                                        if panel_action_button(
                                            ui,
                                            minus_rect,
                                            "A−",
                                            fonts::ui_font(11.5),
                                            font_size > 15.0,
                                            "缩小字号 (Ctrl+-)",
                                            "inkveil_font_minus",
                                        ) {
                                            font_size = (font_size - 1.0).clamp(15.0, 42.0);
                                        }
                                        if panel_action_button(
                                            ui,
                                            plus_rect,
                                            "A+",
                                            fonts::ui_font(11.5),
                                            font_size < 42.0,
                                            "放大字号 (Ctrl++)",
                                            "inkveil_font_plus",
                                        ) {
                                            font_size = (font_size + 1.0).clamp(15.0, 42.0);
                                        }
                                        let size_galley = ui.painter().layout_no_wrap(
                                            format!("{:.0}", font_size),
                                            fonts::ui_font(12.5),
                                            theme::panel_text(),
                                        );
                                        ui.painter().galley(
                                            row_rect.center() - size_galley.size() / 2.0,
                                            size_galley,
                                            theme::panel_text(),
                                        );
                                        ui.add_space(14.0);

                                        settings_label(ui, "背景不透明度");
                                        opacity_row(
                                            ui,
                                            &mut background_opacity,
                                            0.0..=100.0,
                                            content_width,
                                            "background_opacity_slider",
                                        );
                                        ui.add_space(13.0);
                                        settings_label(ui, "文字不透明度");
                                        opacity_row(
                                            ui,
                                            &mut text_opacity,
                                            10.0..=100.0,
                                            content_width,
                                            "text_opacity_slider",
                                        );
                                        ui.add_space(14.0);

                                        settings_label(ui, "正文字体");
                                        ui.add_space(6.0);
                                        let body_id = font_combo(
                                            ui,
                                            "inkveil_body_font",
                                            "inkveil_body_font_list",
                                            content_width,
                                            &current_body,
                                            families,
                                            &mut chosen_body,
                                            &mut font_scroll_pending,
                                        );
                                        combo_ids.push(body_id);
                                        ui.add_space(14.0);

                                        settings_label(ui, "界面字体");
                                        ui.add_space(6.0);
                                        let interface_id = font_combo(
                                            ui,
                                            "inkveil_interface_font",
                                            "inkveil_interface_font_list",
                                            content_width,
                                            &current_interface,
                                            families,
                                            &mut chosen_interface,
                                            &mut font_scroll_pending,
                                        );
                                        combo_ids.push(interface_id);
                                        ui.add_space(15.0);

                                        ui.scope(|ui| {
                                            style_checkboxes(ui);
                                            ui.spacing_mut().item_spacing =
                                                Vec2::new(6.0, 0.0);
                                            ui.vertical(|ui| {
                                                ui.spacing_mut().item_spacing = Vec2::ZERO;
                                                ui.add_space(4.0);
                                                let _ = ui.checkbox(
                                                    &mut topmost,
                                                    RichText::new("窗口置顶")
                                                        .font(fonts::ui_font(12.0))
                                                        .color(theme::panel_text()),
                                                );
                                                ui.add_space(8.0);
                                                let _ = ui.checkbox(
                                                    &mut auto_hide,
                                                    RichText::new("鼠标离开窗口时隐藏")
                                                        .font(fonts::ui_font(12.0))
                                                        .color(theme::panel_text()),
                                                );
                                                ui.add_space(8.0);
                                                let _ = ui.checkbox(
                                                    &mut dark_text,
                                                    RichText::new("使用深色文字")
                                                        .font(fonts::ui_font(12.0))
                                                        .color(theme::panel_text()),
                                                );
                                                ui.add_space(4.0);
                                            });
                                        });
                                        ui.add_space(13.0);
                                        ui.painter().rect_filled(
                                            Rect::from_min_size(
                                                ui.cursor().min,
                                                Vec2::new(content_width, 1.0),
                                            ),
                                            0.0,
                                            Color32::from_rgba_unmultiplied(
                                                0xFF, 0xFF, 0xFF, 0x28,
                                            ),
                                        );
                                        ui.add_space(1.0);
                                        ui.add_space(13.0);
                                        let (open_rect, _) = ui.allocate_exact_size(
                                            Vec2::new(content_width, 31.0),
                                            Sense::hover(),
                                        );
                                        if panel_hover_button(
                                            ui,
                                            open_rect,
                                            "打开小说…",
                                            fonts::ui_font(12.0),
                                            "打开小说 (Ctrl+O)",
                                            "inkveil_menu_open",
                                        ) {
                                            open_book = true;
                                        }
                                        ui.add_space(6.0);
                                        let (exit_rect, _) = ui.allocate_exact_size(
                                            Vec2::new(content_width, 31.0),
                                            Sense::hover(),
                                        );
                                        if panel_hover_button(
                                            ui,
                                            exit_rect,
                                            "退出墨隐",
                                            fonts::ui_font(12.0),
                                            "关闭程序",
                                            "inkveil_menu_exit",
                                        ) {
                                            exit_clicked = true;
                                        }
                                    });
                            }
                        }
                    });
            });
        self.menu_panel_rect = area.response.rect;
        self.chapter_search = search;
        self.scroll_chapter_to_current = false;

        if close_panel {
            self.close_menu(ctx);
            self.suppress_hide_until = now + Duration::from_millis(450);
            return;
        }
        if let Some(tab) = new_tab {
            self.menu_tab = tab;
            self.chapter_search.clear();
            self.scroll_chapter_to_current = tab == MenuTab::Chapters;
            self.close_font_popups(ctx);
            self.font_popup_open = false;
            self.font_combo_ids.clear();
            self.font_scroll_pending = true;
            return;
        }
        match current_tab {
            MenuTab::Chapters => {
                if open_book {
                    self.close_menu(ctx);
                    self.open_novel(frame, now);
                    return;
                }
                if let Some(index) = chosen_chapter {
                    self.close_menu(ctx);
                    self.suppress_hide_until = now + Duration::from_millis(450);
                    self.go_to_chapter(index as i32, now);
                    return;
                }
                if goto_prev {
                    self.close_menu(ctx);
                    self.suppress_hide_until = now + Duration::from_millis(450);
                    self.go_to_chapter(self.chapter_index as i32 - 1, now);
                    return;
                }
                if goto_next {
                    self.close_menu(ctx);
                    self.suppress_hide_until = now + Duration::from_millis(450);
                    self.go_to_chapter(self.chapter_index as i32 + 1, now);
                    return;
                }
            }
            MenuTab::Settings => {
                if open_book {
                    self.close_menu(ctx);
                    self.open_novel(frame, now);
                    return;
                }
                let outcome = SettingsOutcome {
                    background_opacity,
                    text_opacity,
                    font_size,
                    topmost,
                    auto_hide,
                    dark_text,
                    body_font: chosen_body,
                    interface_font: chosen_interface,
                    exit: exit_clicked,
                    combo_ids,
                    font_scroll_pending,
                };
                self.apply_settings_outcome(ctx, now, outcome);
            }
        }
    }

    fn apply_settings_outcome(&mut self, ctx: &Context, now: Instant, outcome: SettingsOutcome) {
        let mut changed = false;
        let mut needs_fonts = false;
        let old_light_text = self.light_text();
        let old_text_opacity = self.settings.text_opacity;
        let mut appearance_changed = false;

        let new_size = outcome.font_size.round_ties_even().clamp(15.0, 42.0);
        if (new_size - self.settings.font_size).abs() > 0.001 {
            self.change_font_size(new_size - self.settings.font_size, now);
            changed = true;
        }
        let new_bg = outcome.background_opacity.round_ties_even().clamp(0.0, 100.0);
        if (new_bg - self.settings.background_opacity).abs() > 0.001 {
            self.settings.background_opacity = new_bg;
            changed = true;
        }
        let new_text = outcome.text_opacity.round_ties_even().clamp(10.0, 100.0);
        if (new_text - self.settings.text_opacity).abs() > 0.001 {
            self.settings.text_opacity = new_text;
            appearance_changed |= (new_text - old_text_opacity).abs() > 0.001;
            changed = true;
        }
        if outcome.topmost != self.settings.topmost {
            self.settings.topmost = outcome.topmost;
            ctx.send_viewport_cmd(ViewportCommand::WindowLevel(if self.settings.topmost {
                WindowLevel::AlwaysOnTop
            } else {
                WindowLevel::Normal
            }));
            changed = true;
        }
        if outcome.auto_hide != self.settings.auto_hide {
            self.settings.auto_hide = outcome.auto_hide;
            if !self.settings.auto_hide {
                self.reveal_window(now);
            } else {
                self.suppress_hide_until = now + Duration::from_millis(250);
            }
            changed = true;
        }
        if outcome.dark_text != !old_light_text {
            self.settings.text_theme = if outcome.dark_text { "dark" } else { "light" }.to_owned();
            appearance_changed = true;
            changed = true;
        }
        if let Some(font) = outcome.body_font {
            if !font.eq_ignore_ascii_case(&self.settings.font_family_name) {
                self.settings.font_family_name = font;
                needs_fonts = true;
                changed = true;
            }
        }
        if let Some(font) = outcome.interface_font {
            if !font.eq_ignore_ascii_case(&self.settings.interface_font_family_name) {
                self.settings.interface_font_family_name = font;
                needs_fonts = true;
                changed = true;
            }
        }
        if needs_fonts {
            self.apply_fonts(ctx);
        }
        self.font_combo_ids = outcome.combo_ids;
        let any_open = self.font_combo_ids.iter().any(|id| egui::ComboBox::is_open(ctx, *id));
        self.font_popup_open = any_open;
        self.font_scroll_pending = if any_open {
            outcome.font_scroll_pending
        } else {
            true
        };
        if outcome.exit {
            ctx.send_viewport_cmd(ViewportCommand::Close);
            changed = false;
        }
        if appearance_changed {
            self.pending_render_ratio = Some(self.reader.ratio());
            self.layout_key = None;
        }
        if changed {
            self.queue_save(now);
            ctx.request_repaint();
        }
    }

    fn show_resize_grip(&self, ctx: &Context, screen: Rect) {
        let position = Pos2::new(screen.right() - 20.0, screen.bottom() - 20.0);
        let opacity = self.opacity;
        let base = theme::with_opacity(self.chrome_text(), 0.45);
        let _ = egui::Area::new(Id::unique("inkveil_resize_grip_area"))
            .order(Order::Foreground)
            .fixed_pos(position)
            .interactable(true)
            .movable(false)
            .show(ctx, |ui| {
                ui.set_opacity(opacity);
                let (rect, response) =
                    ui.allocate_exact_size(Vec2::new(18.0, 18.0), Sense::click_and_drag());
                let painter = ui.painter();
                let right = rect.right() - 4.0;
                let bottom = rect.bottom() - 4.0;
                for index in 0..3 {
                    let offset = index as f32 * 4.0;
                    painter.line_segment(
                        [
                            Pos2::new(right - 3.0 - offset, bottom),
                            Pos2::new(right, bottom - 3.0 - offset),
                        ],
                        Stroke::new(1.0, base),
                    );
                }
                if response.is_pointer_button_down_on()
                    && ui.input(|i| i.pointer.primary_pressed())
                {
                    ctx.send_viewport_cmd(ViewportCommand::BeginResize(
                        egui::ResizeDirection::SouthEast,
                    ));
                }
                let _ = response.on_hover_cursor(CursorIcon::ResizeNwSe);
            });
    }
}

impl eframe::App for InkveilApp {
    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let now = Instant::now();
        let screen = ui.max_rect();
        let origin = screen.min;
        let width = screen.width();
        let height = screen.height();

        self.update_fade(now);
        self.capture_viewport(&ctx);

        let primary_pressed = ui.input(|i| i.pointer.primary_pressed());
        if primary_pressed && self.menu_open && !self.font_popup_open {
            if let Some(pointer) = ui.input(|i| i.pointer.hover_pos()) {
                if !self.menu_panel_rect.contains(pointer)
                    && !self.more_button_rect.contains(pointer)
                {
                    self.close_menu(&ctx);
                    self.suppress_hide_until = now + Duration::from_millis(450);
                }
            }
        }

        self.handle_dropped_files(&ctx);
        self.handle_shortcuts(ui, frame, now);
        self.handle_wheel(ui, now);
        self.visibility_tick(now, &ctx);

        let doc_width = 920.0_f32.min((width - 32.0).max(0.0));
        let doc_left = origin.x + 22.0 + ((width - 32.0) - doc_width) / 2.0;
        let reader_rect = Rect::from_min_size(
            Pos2::new(doc_left, origin.y + 58.0),
            Vec2::new(doc_width, (height - 94.0).max(0.0)),
        );
        self.reader_rect = reader_rect;

        self.ensure_reader(&ctx, doc_width, reader_rect.height());

        ui.set_opacity(self.opacity);

        // 背景层
        let background = theme::background_color(self.light_text(), self.settings.background_opacity);
        if background.a() > 0 {
            ui.painter()
                .rect_filled(screen, CornerRadius::same(18), background);
        }

        // 顶栏
        self.show_top_bar(ui, now, screen);

        // 阅读区 / 空态
        if self.book.is_some() {
            let pointer_enabled = !self.menu_open;
            let opacity = self.opacity;
            if self.reader.show(ui, reader_rect, pointer_enabled, opacity) {
                self.queue_save(now);
            }
            self.draw_scroll_indicator(ui, screen, reader_rect);
        } else {
            self.show_empty_state(ui, frame, now, screen);
        }

        // 底栏
        self.show_bottom_bar(ui, screen);

        // 缩放手柄位于面板之下。
        self.show_resize_grip(&ctx, screen);

        // 右上角章节与设置面板
        if self.menu_open {
            self.show_menu_panel(&ctx, frame, now, screen);
        }

        // 首帧绘制完成后再弹出启动错误，避免窗口尚未显示就阻塞。
        if self.frames_rendered > 0 {
            if let Some((title, message)) = self.pending_error.take() {
                self.show_error(&title, &message, Instant::now());
            }
        } else {
            self.frames_rendered = 1;
            if self.pending_error.is_some() {
                ctx.request_repaint();
            }
        }

        // 延迟保存
        if let Some(deadline) = self.save_deadline {
            if now >= deadline {
                self.save_settings_now();
                self.save_deadline = None;
            }
        }

        // 更新低级钩子状态
        let minimized = ctx.input(|i| i.viewport().minimized.unwrap_or(false))
            || platform::is_minimized(self.hwnd);
        let pointer = ui.input(|i| i.pointer.hover_pos());
        let blocked = self.is_choosing_file
            || self.font_popup_open
            || (self.menu_open
                && pointer.is_some_and(|point| self.menu_panel_rect.contains(point)));
        platform::update_hook_state(
            self.hwnd,
            self.is_visible && !minimized,
            self.book.is_some(),
            blocked,
        );

        let delay = if self.fade.is_some() {
            Duration::from_millis(16)
        } else {
            Duration::from_millis(90)
        };
        ctx.request_repaint_after(delay);
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn on_exit(&mut self) {
        self.save_settings_now();
        if self.hook_installed {
            platform::uninstall_mouse_wheel_hook();
            self.hook_installed = false;
        }
    }
}

// ----------------------------------------------------------------------
// 样式与绘制辅助函数
// ----------------------------------------------------------------------

fn apply_global_style(ctx: &Context) {
    let mut style = (*ctx.global_style()).clone();
    style.animation_time = 0.0;
    style.visuals.dark_mode = true;
    style.visuals.panel_fill = Color32::TRANSPARENT;
    style.visuals.window_fill = Color32::from_rgb(0x1C, 0x19, 0x16);
    style.visuals.window_stroke = Stroke::new(
        1.0,
        Color32::from_rgba_unmultiplied(0xD8, 0xA4, 0x5B, 0x66),
    );
    style.visuals.window_corner_radius = CornerRadius::same(8);
    style.visuals.menu_corner_radius = CornerRadius::same(8);
    style.visuals.override_text_color = None;
    style.visuals.selection.bg_fill =
        Color32::from_rgba_unmultiplied(0xD8, 0xA4, 0x5B, 0x72);
    style.visuals.selection.stroke = Stroke::new(1.0, Color32::WHITE);
    style.visuals.slider_trailing_fill = true;
    let text = theme::panel_text();
    style.visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, text);
    style.visuals.widgets.noninteractive.bg_fill = Color32::TRANSPARENT;
    style.visuals.widgets.noninteractive.bg_stroke = Stroke::NONE;
    style.visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, text);
    style.visuals.widgets.inactive.bg_fill =
        Color32::from_rgb(0x2A, 0x26, 0x21);
    style.visuals.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
    style.visuals.widgets.inactive.bg_stroke = Stroke::new(
        1.0,
        Color32::from_rgba_unmultiplied(0xD8, 0xA4, 0x5B, 0x66),
    );
    style.visuals.widgets.inactive.corner_radius = CornerRadius::same(8);
    style.visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, text);
    style.visuals.widgets.hovered.bg_fill =
        Color32::from_rgb(0x34, 0x30, 0x2A);
    style.visuals.widgets.hovered.weak_bg_fill =
        Color32::from_rgba_unmultiplied(0xD8, 0xA4, 0x5B, 0x54);
    style.visuals.widgets.hovered.bg_stroke = Stroke::new(
        1.0,
        Color32::from_rgba_unmultiplied(0xD8, 0xA4, 0x5B, 0x99),
    );
    style.visuals.widgets.hovered.corner_radius = CornerRadius::same(8);
    style.visuals.widgets.active.fg_stroke = Stroke::new(1.0, Color32::WHITE);
    style.visuals.widgets.active.bg_fill =
        Color32::from_rgba_unmultiplied(0xD8, 0xA4, 0x5B, 0x54);
    style.visuals.widgets.active.weak_bg_fill =
        Color32::from_rgba_unmultiplied(0xD8, 0xA4, 0x5B, 0x72);
    style.visuals.widgets.active.bg_stroke = Stroke::new(
        1.0,
        Color32::from_rgba_unmultiplied(0xD8, 0xA4, 0x5B, 0xCC),
    );
    style.visuals.widgets.active.corner_radius = CornerRadius::same(8);
    style.visuals.widgets.open = style.visuals.widgets.inactive;
    style.visuals.widgets.open.bg_stroke = Stroke::new(
        1.0,
        Color32::from_rgba_unmultiplied(0xD8, 0xA4, 0x5B, 0xCC),
    );
    style.spacing.button_padding = Vec2::new(10.0, 6.0);
    style.spacing.interact_size = Vec2::new(0.0, 28.0);
    style.spacing.item_spacing = Vec2::new(6.0, 4.0);
    style
        .text_styles
        .insert(egui::TextStyle::Body, fonts::ui_font(12.0));
    style
        .text_styles
        .insert(egui::TextStyle::Button, fonts::ui_font(12.0));
    style
        .text_styles
        .insert(egui::TextStyle::Small, fonts::ui_font(10.5));
    ctx.set_global_style(style);
}

fn centered_job(max_width: f32) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap.max_width = max_width.max(1.0);
    job.halign = Align::Center;
    job.break_on_newline = true;
    job
}

fn truncated_galley(
    painter: &egui::Painter,
    text: &str,
    font_id: FontId,
    color: Color32,
    max_width: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = LayoutJob::default();
    job.wrap.max_width = max_width.max(1.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    job.break_on_newline = false;
    job.append(
        text,
        0.0,
        TextFormat {
            font_id,
            color,
            ..Default::default()
        },
    );
    painter.layout_job(job)
}

fn settings_label(ui: &mut Ui, text: &str) {
    ui.label(
        RichText::new(text)
            .font(fonts::ui_font(12.0))
            .color(theme::panel_text()),
    );
}

fn opacity_row(
    ui: &mut Ui,
    value: &mut f64,
    range: std::ops::RangeInclusive<f64>,
    content_width: f32,
    id_salt: &'static str,
) {
    let slider_width = (content_width - 45.0).max(40.0);
    ui.add_space(7.0);
    ui.allocate_ui_with_layout(
        Vec2::new(content_width, 24.0),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            ui.scope(|ui| {
                ui.push_id(id_salt, |ui| {
                    ui.spacing_mut().slider_width = (slider_width - 4.0).max(20.0);
                    let visuals = &mut ui.style_mut().visuals;
                    visuals.slider_trailing_fill = true;
                    visuals.selection.bg_fill =
                        Color32::from_rgba_unmultiplied(0xD8, 0xA4, 0x5B, 0xCC);
                    ui.add_sized(
                        Vec2::new((slider_width - 2.0).max(20.0), 24.0),
                        egui::Slider::new(value, range)
                            .step_by(1.0)
                            .show_value(false),
                    );
                });
            });
            ui.allocate_ui_with_layout(
                Vec2::new(45.0, 24.0),
                Layout::right_to_left(Align::Center),
                |ui| {
                    ui.label(
                        RichText::new(format!("{:.0}%", *value))
                            .font(fonts::ui_font(11.0))
                            .color(theme::with_opacity(theme::panel_text(), 0.7)),
                    );
                },
            );
        },
    );
}

fn font_combo(
    ui: &mut Ui,
    id_salt: &'static str,
    list_salt: &'static str,
    width: f32,
    current: &str,
    families: &[String],
    chosen: &mut Option<String>,
    scroll_to_selected: &mut bool,
) -> Id {
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = 36.0;
        ui.spacing_mut().button_padding = Vec2::new(10.0, 6.0);
        {
            let visuals = &mut ui.style_mut().visuals;
            visuals.override_text_color = Some(theme::panel_text());
            visuals.selection.bg_fill =
                Color32::from_rgba_unmultiplied(0xD8, 0xA4, 0x5B, 0x72);
            visuals.selection.stroke = Stroke::new(1.0, Color32::WHITE);
            visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(0x2A, 0x26, 0x21);
            visuals.widgets.inactive.bg_fill = Color32::from_rgb(0x2A, 0x26, 0x21);
            visuals.widgets.inactive.bg_stroke = Stroke::new(
                1.0,
                Color32::from_rgba_unmultiplied(0xD8, 0xA4, 0x5B, 0x66),
            );
            visuals.widgets.inactive.corner_radius = CornerRadius::same(8);
            visuals.widgets.inactive.fg_stroke =
                Stroke::new(1.0, theme::panel_text());
            visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(0x34, 0x30, 0x2A);
            visuals.widgets.hovered.bg_fill = Color32::from_rgb(0x34, 0x30, 0x2A);
            visuals.widgets.hovered.bg_stroke = Stroke::new(
                1.0,
                Color32::from_rgba_unmultiplied(0xD8, 0xA4, 0x5B, 0x99),
            );
            visuals.widgets.hovered.corner_radius = CornerRadius::same(8);
            visuals.widgets.hovered.fg_stroke =
                Stroke::new(1.0, theme::panel_text());
            visuals.widgets.open.weak_bg_fill = Color32::from_rgb(0x2A, 0x26, 0x21);
            visuals.widgets.open.bg_fill = Color32::from_rgb(0x2A, 0x26, 0x21);
            visuals.widgets.open.bg_stroke = Stroke::new(
                1.0,
                Color32::from_rgba_unmultiplied(0xD8, 0xA4, 0x5B, 0xCC),
            );
            visuals.widgets.open.corner_radius = CornerRadius::same(8);
        }
        let combo = egui::ComboBox::from_id_salt(id_salt)
            .width(width)
            .height(330.0)
            .selected_text(
                RichText::new(current)
                    .font(fonts::ui_font(13.0))
                    .color(theme::panel_text()),
            )
            .show_ui(ui, |ui| {
                ui.spacing_mut().item_spacing = Vec2::new(0.0, 0.0);
                ui.spacing_mut().button_padding = Vec2::new(10.0, 7.0);
                ui.spacing_mut().interact_size.y = 29.0;
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                {
                    let visuals = &mut ui.style_mut().visuals;
                    visuals.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
                    visuals.widgets.inactive.bg_fill = Color32::TRANSPARENT;
                    visuals.widgets.inactive.bg_stroke = Stroke::NONE;
                    visuals.widgets.inactive.corner_radius = CornerRadius::same(5);
                    visuals.widgets.inactive.fg_stroke =
                        Stroke::new(1.0, theme::panel_text());
                    visuals.widgets.hovered.weak_bg_fill =
                        Color32::from_rgba_unmultiplied(0xD8, 0xA4, 0x5B, 0x54);
                    visuals.widgets.hovered.bg_fill =
                        Color32::from_rgba_unmultiplied(0xD8, 0xA4, 0x5B, 0x54);
                    visuals.widgets.hovered.bg_stroke = Stroke::NONE;
                    visuals.widgets.hovered.corner_radius = CornerRadius::same(5);
                    visuals.widgets.hovered.fg_stroke =
                        Stroke::new(1.0, theme::panel_text());
                    visuals.widgets.active.weak_bg_fill =
                        Color32::from_rgba_unmultiplied(0xD8, 0xA4, 0x5B, 0x72);
                    visuals.widgets.active.bg_fill =
                        Color32::from_rgba_unmultiplied(0xD8, 0xA4, 0x5B, 0x72);
                    visuals.widgets.active.bg_stroke = Stroke::NONE;
                    visuals.widgets.active.corner_radius = CornerRadius::same(5);
                    visuals.selection.bg_fill =
                        Color32::from_rgba_unmultiplied(0xD8, 0xA4, 0x5B, 0x72);
                    visuals.selection.stroke = Stroke::new(1.0, Color32::WHITE);
                }
                ui.push_id(list_salt, |ui| {
                    for name in families {
                        let selected = name.eq_ignore_ascii_case(current);
                        let text = RichText::new(name)
                            .font(fonts::ui_font(13.0))
                            .color(if selected {
                                Color32::WHITE
                            } else {
                                theme::panel_text()
                            });
                        let response = ui.selectable_label(selected, text);
                        if selected && *scroll_to_selected {
                            ui.scroll_to_rect(response.rect, Some(Align::Center));
                        }
                        if response.clicked() && !selected {
                            *chosen = Some(name.clone());
                        }
                    }
                });
                *scroll_to_selected = false;
            });
        combo.response.id
    })
    .inner
}

fn style_checkboxes(ui: &mut Ui) {
    let visuals = &mut ui.style_mut().visuals;
    visuals.widgets.inactive.bg_fill = Color32::from_rgba_unmultiplied(0x2A, 0x26, 0x21, 0xCC);
    visuals.widgets.inactive.weak_bg_fill =
        Color32::from_rgba_unmultiplied(0x2A, 0x26, 0x21, 0xCC);
    visuals.widgets.inactive.bg_stroke = Stroke::new(
        1.0,
        Color32::from_rgba_unmultiplied(0xD8, 0xA4, 0x5B, 0x99),
    );
    visuals.widgets.inactive.corner_radius = CornerRadius::same(4);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, theme::panel_text());
    visuals.widgets.hovered.bg_fill =
        Color32::from_rgba_unmultiplied(0xD8, 0xA4, 0x5B, 0x38);
    visuals.widgets.hovered.weak_bg_fill =
        Color32::from_rgba_unmultiplied(0xD8, 0xA4, 0x5B, 0x38);
    visuals.widgets.hovered.bg_stroke = Stroke::new(
        1.0,
        Color32::from_rgba_unmultiplied(0xD8, 0xA4, 0x5B, 0xCC),
    );
    visuals.widgets.hovered.corner_radius = CornerRadius::same(4);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, theme::panel_text());
    visuals.widgets.active.bg_fill =
        Color32::from_rgba_unmultiplied(0xD8, 0xA4, 0x5B, 0x99);
    visuals.widgets.active.weak_bg_fill =
        Color32::from_rgba_unmultiplied(0xD8, 0xA4, 0x5B, 0x99);
    visuals.widgets.active.bg_stroke = Stroke::new(
        1.0,
        Color32::from_rgba_unmultiplied(0xD8, 0xA4, 0x5B, 0xCC),
    );
    visuals.widgets.active.corner_radius = CornerRadius::same(4);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, Color32::WHITE);
    visuals.selection.bg_fill =
        Color32::from_rgba_unmultiplied(0xD8, 0xA4, 0x5B, 0xCC);
    visuals.selection.stroke = Stroke::new(1.0, Color32::WHITE);
}

fn panel_hover_button(
    ui: &mut Ui,
    rect: Rect,
    label: &str,
    font_id: FontId,
    tooltip: &str,
    salt: &'static str,
) -> bool {
    let response = ui.interact(rect, ui.make_persistent_id(salt), Sense::click());
    if response.hovered() {
        ui.painter().rect_filled(
            rect,
            CornerRadius::same(9),
            Color32::from_rgba_unmultiplied(0xD8, 0xA4, 0x5B, 0x38),
        );
    }
    let color = if response.is_pointer_button_down_on() {
        theme::with_opacity(theme::panel_text(), 0.64)
    } else {
        theme::panel_text()
    };
    let galley = ui.painter().layout_no_wrap(label.to_owned(), font_id, color);
    let position = rect.center() - galley.size() / 2.0;
    ui.painter().galley(position, galley, color);
    response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(tooltip)
        .clicked()
}

fn menu_tab_button(
    ui: &mut Ui,
    rect: Rect,
    label: &str,
    selected: bool,
    salt: &'static str,
) -> bool {
    let response = ui.interact(rect, ui.make_persistent_id(salt), Sense::click());
    if response.hovered() && !selected {
        ui.painter().rect_filled(
            rect,
            CornerRadius::same(7),
            Color32::from_rgba_unmultiplied(0xD8, 0xA4, 0x5B, 0x24),
        );
    }
    let color = if selected {
        theme::rgba(theme::GOLD, 0xFF)
    } else {
        theme::with_opacity(
            theme::panel_text(),
            if response.hovered() { 0.9 } else { 0.62 },
        )
    };
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), fonts::ui_font(13.5), color);
    let pos = rect.center()
        - galley.size() / 2.0
        - Vec2::new(0.0, if selected { 1.0 } else { 0.0 });
    ui.painter().galley(pos, galley, color);
    if selected {
        let line_rect = Rect::from_min_size(
            Pos2::new(rect.center().x - 11.0, rect.bottom() - 2.0),
            Vec2::new(22.0, 2.0),
        );
        ui.painter().rect_filled(
            line_rect,
            CornerRadius::same(1),
            theme::rgba(theme::GOLD, 0xCC),
        );
    }
    response
        .on_hover_cursor(CursorIcon::PointingHand)
        .clicked()
}

fn panel_action_button(
    ui: &mut Ui,
    rect: Rect,
    label: &str,
    font_id: FontId,
    enabled: bool,
    tooltip: &str,
    salt: &'static str,
) -> bool {
    if !enabled {
        let color = theme::with_opacity(theme::panel_text(), 0.28);
        let galley = ui
            .painter()
            .layout_no_wrap(label.to_owned(), font_id, color);
        let pos = rect.center() - galley.size() / 2.0;
        ui.painter().galley(pos, galley, color);
        return false;
    }
    panel_hover_button(ui, rect, label, font_id, tooltip, salt)
}

fn is_novel_path(path: &Path) -> bool {
    path.is_file()
        && path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| {
                extension.eq_ignore_ascii_case("txt")
                    || extension.eq_ignore_ascii_case("md")
                    || extension.eq_ignore_ascii_case("epub")
            })
}
