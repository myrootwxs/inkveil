//! 富文本阅读视图：把统一书籍模型排版成可滚动的自绘页面。
//!
//! 对应原 WPF 版 `MainWindow.RenderChapter` / `AppendEpubBlocks` 的排版规则：
//! 正文字号、行高、段间距、标题层级、列表缩进、引用竖线、分隔线、图片缩放
//! 与自定义滚动。文本选择与 `Ctrl+C` 也在这里实现。

use std::collections::HashMap;
use std::sync::Arc;

use eframe::egui::scroll_area::{ScrollBarVisibility, ScrollSource};
use eframe::egui::text::LayoutJob;
use eframe::egui::{
    Align, Color32, ColorImage, Context, CursorIcon, Galley, Layout, Pos2, Rect,
    ScrollArea, Sense, Stroke, TextFormat, TextureHandle, TextureOptions, Ui, UiBuilder, Vec2,
};

use inkveil::book::{BlockKind, InlineKind, NovelBlock, NovelBook, NovelChapter, NovelImage, TextAlignment};
use inkveil::settings::ReaderSettings;

use crate::fonts::{body_bold_font, body_font};
use crate::theme;

const PAGE_LEFT: f32 = 18.0;
const PAGE_RIGHT: f32 = 26.0;
const PAGE_TOP: f32 = 10.0;
const PAGE_BOTTOM: f32 = 34.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Selection {
    anchor: (usize, usize),
    cursor: (usize, usize),
    dragging: bool,
}

struct TextBox {
    galley: Arc<Galley>,
    /// 传给 `Painter::galley` 的 x 坐标（相对文档左边界）。
    anchor_x: f32,
    margin_top: f32,
    margin_bottom: f32,
    /// 引用块的竖线 x 坐标（相对文档左边界）。
    quote_bar_x: Option<f32>,
}

struct ImageBox {
    texture: TextureHandle,
    display_size: Vec2,
    alt: Option<String>,
    /// 图片左上角相对文档左边界的 x 坐标。
    left_x: f32,
    margin_top: f32,
    margin_bottom: f32,
}

struct RuleBox {
    x0: f32,
    x1: f32,
    margin_top: f32,
    margin_bottom: f32,
}

enum FlowItem {
    Text(TextBox),
    Image(ImageBox),
    Rule(RuleBox),
}

impl FlowItem {
    fn margin_top(&self) -> f32 {
        match self {
            Self::Text(item) => item.margin_top,
            Self::Image(item) => item.margin_top,
            Self::Rule(item) => item.margin_top,
        }
    }

    fn set_margin_top(&mut self, value: f32) {
        match self {
            Self::Text(item) => item.margin_top = value,
            Self::Image(item) => item.margin_top = value,
            Self::Rule(item) => item.margin_top = value,
        }
    }

    fn margin_bottom(&self) -> f32 {
        match self {
            Self::Text(item) => item.margin_bottom,
            Self::Image(item) => item.margin_bottom,
            Self::Rule(item) => item.margin_bottom,
        }
    }

    fn set_margin_bottom(&mut self, value: f32) {
        match self {
            Self::Text(item) => item.margin_bottom = value,
            Self::Image(item) => item.margin_bottom = value,
            Self::Rule(item) => item.margin_bottom = value,
        }
    }

    fn content_height(&self) -> f32 {
        match self {
            Self::Text(item) => item.galley.size().y,
            Self::Image(item) => item.display_size.y,
            Self::Rule(_) => 1.0,
        }
    }

    fn total_height(&self) -> f32 {
        self.margin_top() + self.content_height() + self.margin_bottom()
    }
}

struct ReaderModel {
    items: Vec<FlowItem>,
    doc_width: f32,
    total_height: f32,
    text_color: Color32,
}

impl ReaderModel {
    fn finish(items: Vec<FlowItem>, doc_width: f32, text_color: Color32) -> Self {
        let content: f32 = items.iter().map(FlowItem::total_height).sum();
        Self {
            items,
            doc_width,
            total_height: PAGE_TOP + content + PAGE_BOTTOM,
            text_color,
        }
    }
}

struct TextFrame {
    item_index: usize,
    rect: Rect,
    /// 文本的 galley 原点（屏幕坐标），也是 `cursor_from_pos` 的参考点。
    origin: Pos2,
    galley: Arc<Galley>,
}

/// 阅读视图状态。只保存排版结果、滚动偏移和选区；书本身由 `app` 持有。
pub struct ReaderView {
    model: Option<ReaderModel>,
    desired_offset: f32,
    max_scroll: f32,
    viewport_height: f32,
    pending_ratio: Option<f64>,
    selection: Option<Selection>,
    image_cache: HashMap<usize, (TextureHandle, Vec2)>,
}

impl Default for ReaderView {
    fn default() -> Self {
        Self::new()
    }
}

impl ReaderView {
    pub fn new() -> Self {
        Self {
            model: None,
            desired_offset: 0.0,
            max_scroll: 0.0,
            viewport_height: 0.0,
            pending_ratio: None,
            selection: None,
            image_cache: HashMap::new(),
        }
    }

    /// 新书装载时调用：清空模型、选区和图片纹理缓存。
    pub fn clear(&mut self) {
        self.model = None;
        self.desired_offset = 0.0;
        self.max_scroll = 0.0;
        self.pending_ratio = None;
        self.selection = None;
        self.image_cache.clear();
    }

    pub fn total_height(&self) -> f32 {
        self.model.as_ref().map_or(0.0, |model| model.total_height)
    }

    pub fn viewport_height(&self) -> f32 {
        self.viewport_height
    }

    /// 只有内容高度超过视口（允许半像素误差）时才显示滚动指示条。
    pub fn is_scrollable(&self) -> bool {
        self.max_scroll > 0.5
    }

    /// 当前阅读比例。短章节（无滚动余量）按原版返回 100%。
    pub fn ratio(&self) -> f64 {
        if let Some(pending) = self.pending_ratio {
            return pending.clamp(0.0, 1.0);
        }
        if self.max_scroll <= 0.5 {
            return 1.0;
        }
        (self.desired_offset / self.max_scroll).clamp(0.0, 1.0) as f64
    }

    /// 按像素滚动（WPF 一个滚轮刻度为 120）。返回偏移是否发生变化。
    pub fn scroll_by(&mut self, delta: f32) -> bool {
        if self.model.is_none() {
            return false;
        }
        let target = (self.desired_offset - delta).clamp(0.0, self.max_scroll.max(0.0));
        if (target - self.desired_offset).abs() > 0.01 {
            self.desired_offset = target;
            true
        } else {
            false
        }
    }

    /// 重建当前章节的排版。`ratio` 是恢复滚动位置所用的阅读比例。
    pub fn rebuild(
        &mut self,
        ctx: &Context,
        book: &NovelBook,
        chapter_index: usize,
        settings: &ReaderSettings,
        doc_width: f32,
        viewport_height: f32,
        ratio: f64,
    ) {
        let Some(chapter) = book.chapters.get(chapter_index) else {
            self.model = None;
            return;
        };
        let model = self.build_model(ctx, chapter, settings, doc_width);
        let total = model.total_height;
        self.model = Some(model);
        self.selection = None;
        self.viewport_height = viewport_height;
        self.max_scroll = (total - viewport_height).max(0.0);
        self.desired_offset = 0.0;
        self.pending_ratio = Some(ratio.clamp(0.0, 1.0));
    }

    fn build_model(
        &mut self,
        ctx: &Context,
        chapter: &NovelChapter,
        settings: &ReaderSettings,
        doc_width: f32,
    ) -> ReaderModel {
        let doc_width = doc_width.max(80.0);
        let wrap_width = (doc_width - PAGE_LEFT - PAGE_RIGHT).max(40.0);
        let size = settings.font_size.clamp(15.0, 42.0) as f32;
        let light = settings.uses_light_text();
        let color = theme::text_color(light, settings.text_opacity);
        let mut items: Vec<FlowItem> = Vec::new();

        // 章节标题：1.28 倍字号、半粗、左对齐、行高 1.55、段后 1.25 倍。
        let mut title_job = fresh_job(wrap_width, Align::LEFT, false);
        title_job.append(
            &chapter.title,
            0.0,
            TextFormat {
                font_id: body_bold_font(size * 1.28),
                color,
                line_height: Some(size * 1.55),
                ..Default::default()
            },
        );
        let title_galley = ctx.fonts_mut(|fonts| fonts.layout_job(title_job));
        items.push(FlowItem::Text(TextBox {
            galley: title_galley,
            anchor_x: PAGE_LEFT,
            margin_top: 0.0,
            margin_bottom: size * 1.25,
            quote_bar_x: None,
        }));

        let image_area_width = doc_width;
        let image_max_width = ((image_area_width - 72.0).clamp(260.0, 760.0)).max(40.0);
        let image_max_height = (image_max_width * 1.4).max(320.0);
        let mut has_content = false;

        if !chapter.blocks.is_empty() {
            let mut is_first_block = true;
            for block in &chapter.blocks {
                let plain_text = block.get_plain_text();
                if block.kind == BlockKind::Heading
                    && is_first_block
                    && clean_heading(&plain_text) == clean_heading(&chapter.title)
                {
                    is_first_block = false;
                    continue;
                }
                if block.kind == BlockKind::Rule {
                    items.push(FlowItem::Rule(RuleBox {
                        x0: PAGE_LEFT + size * 2.0,
                        x1: PAGE_LEFT + wrap_width - size * 2.0,
                        margin_top: size * 0.5,
                        margin_bottom: size,
                    }));
                    has_content = true;
                    is_first_block = false;
                    continue;
                }
                if block.kind == BlockKind::Paragraph
                    && contains_only_images(block)
                    && !plain_text.is_empty()
                {
                    for inline in &block.inlines {
                        if inline.kind != InlineKind::Image {
                            continue;
                        }
                        let Some(image) = &inline.image else {
                            continue;
                        };
                        let Some((texture, pixel_size)) = self.load_image(ctx, image) else {
                            continue;
                        };
                        let display = fit_image(pixel_size, image_max_width, image_max_height);
                        items.push(FlowItem::Image(ImageBox {
                            texture,
                            display_size: display,
                            alt: image.alt_text.clone(),
                            left_x: PAGE_LEFT + (wrap_width - display.x).max(0.0) / 2.0,
                            margin_top: size * 0.35,
                            margin_bottom: size * 0.7,
                        }));
                        has_content = true;
                    }
                    is_first_block = false;
                    continue;
                }

                let pieces = self.build_block(
                    ctx,
                    block,
                    size,
                    color,
                    wrap_width,
                    image_max_width,
                );
                if !pieces.is_empty() {
                    items.extend(pieces);
                    has_content = true;
                }
                is_first_block = false;
            }
        } else {
            for raw in chapter.text.split('\n') {
                let text = raw.trim();
                if text.is_empty() {
                    continue;
                }
                let mut job = fresh_job(wrap_width, Align::LEFT, true);
                let format = TextFormat {
                    font_id: body_font(size),
                    color,
                    line_height: Some(size * 1.82),
                    ..Default::default()
                };
                // 与原版 WPF TextIndent = fontSize * 2 对应；本地 epaint 补丁保证
                // leading_space 在两端对齐、居中、右对齐时同样保留。
                job.append(text, size * 2.0, format);
                let galley = ctx.fonts_mut(|fonts| fonts.layout_job(job));
                items.push(FlowItem::Text(TextBox {
                    galley,
                    anchor_x: PAGE_LEFT,
                    margin_top: 0.0,
                    margin_bottom: size * 0.35,
                    quote_bar_x: None,
                }));
                has_content = true;
            }
        }

        if !has_content {
            let mut job = fresh_job(wrap_width, Align::LEFT, false);
            job.append(
                "本章暂无内容。",
                0.0,
                TextFormat {
                    font_id: body_font(size),
                    color,
                    line_height: Some(size * 1.82),
                    ..Default::default()
                },
            );
            let galley = ctx.fonts_mut(|fonts| fonts.layout_job(job));
            items.push(FlowItem::Text(TextBox {
                galley,
                anchor_x: PAGE_LEFT,
                margin_top: 0.0,
                margin_bottom: size * 0.35,
                quote_bar_x: None,
            }));
        }

        ReaderModel::finish(items, doc_width, color)
    }

    #[allow(clippy::too_many_arguments)]
    fn build_block(
        &mut self,
        ctx: &Context,
        block: &NovelBlock,
        size: f32,
        color: Color32,
        wrap_width: f32,
        image_max_width: f32,
    ) -> Vec<FlowItem> {
        let mut align = match block.alignment {
            TextAlignment::Center => Align::Center,
            TextAlignment::Right => Align::Max,
            _ => Align::LEFT,
        };
        let mut justify = matches!(
            block.alignment,
            TextAlignment::Default | TextAlignment::Justify
        );
        let mut font_size = size;
        let mut line_height = size * 1.82;
        let mut bold = false;
        let mut italic = false;
        let mut left_margin = 0.0_f32;
        let mut right_margin = 0.0_f32;
        let mut top = 0.0_f32;
        let mut bottom = size * 0.35;
        let mut indent = size * 2.0;
        let mut quote_padding = 0.0_f32;
        let mut quote_bar = false;

        match block.kind {
            BlockKind::Paragraph | BlockKind::Rule => {}
            BlockKind::Heading => {
                let level = block.level.clamp(1, 6);
                let scale = (1.34 - (level - 1) as f32 * 0.055).max(1.06);
                font_size = size * scale;
                line_height = size * scale * 1.5;
                bold = true;
                indent = 0.0;
                top = size * 0.25;
                bottom = size * 0.7;
                if block.alignment == TextAlignment::Default {
                    align = Align::LEFT;
                    justify = false;
                }
            }
            BlockKind::ListItem => {
                indent = 0.0;
                left_margin = size * (1.1 + block.level as f32 * 0.7);
                top = 0.0;
                bottom = size * 0.25;
            }
            BlockKind::Quote => {
                italic = true;
                indent = 0.0;
                left_margin = size * 1.2;
                right_margin = size * 0.8;
                top = size * 0.2;
                bottom = size * 0.55;
                quote_padding = size * 0.7;
                quote_bar = true;
            }
        }
        if block.kind != BlockKind::Heading {
            // Paragraph / ListItem / Quote 的 Default 对齐原本走文档默认两端对齐。
            justify = matches!(
                block.alignment,
                TextAlignment::Default | TextAlignment::Justify
            );
        }

        let bar_extra = if quote_bar { 1.0 + quote_padding } else { 0.0 };
        let content_width = (wrap_width - left_margin - right_margin - bar_extra).max(1.0);
        let text_left = PAGE_LEFT + left_margin + bar_extra;
        let anchor_x = match align {
            Align::Center => text_left + content_width * 0.5,
            Align::Max => text_left + content_width,
            _ => text_left,
        };
        let quote_bar_x = if quote_bar {
            Some(PAGE_LEFT + left_margin)
        } else {
            None
        };

        let halign = align;
        let mut job = fresh_job(content_width, halign, justify);
        let mut indent_pending = indent > 0.0;
        let mut pieces: Vec<FlowItem> = Vec::new();

        for inline in &block.inlines {
            match inline.kind {
                InlineKind::Text => {
                    if inline.text.is_empty() {
                        continue;
                    }
                    let font = if inline.bold || bold {
                        body_bold_font(font_size)
                    } else {
                        body_font(font_size)
                    };
                    let format = TextFormat {
                        font_id: font,
                        color,
                        line_height: Some(line_height),
                        italics: inline.italic || italic,
                        underline: if inline.underline {
                            Stroke::new(1.0, color)
                        } else {
                            Stroke::NONE
                        },
                        ..Default::default()
                    };
                    let leading_space = if indent_pending {
                        indent_pending = false;
                        indent
                    } else {
                        0.0
                    };
                    job.append(&inline.text, leading_space, format);
                }
                InlineKind::LineBreak => {
                    let font = if bold {
                        body_bold_font(font_size)
                    } else {
                        body_font(font_size)
                    };
                    let format = TextFormat {
                        font_id: font,
                        color,
                        line_height: Some(line_height),
                        italics: italic,
                        ..Default::default()
                    };
                    job.append("\n", 0.0, format);
                    indent_pending = false;
                }
                InlineKind::Image => {
                    let Some(image) = &inline.image else {
                        continue;
                    };
                    if !job.text.is_empty() {
                        let galley =
                            ctx.fonts_mut(|fonts| fonts.layout_job(std::mem::take(&mut job)));
                        pieces.push(FlowItem::Text(TextBox {
                            galley,
                            anchor_x,
                            margin_top: 0.0,
                            margin_bottom: 0.0,
                            quote_bar_x,
                        }));
                        job = fresh_job(content_width, halign, justify);
                    }
                    let Some((texture, pixel_size)) = self.load_image(ctx, image) else {
                        continue;
                    };
                    let max_w = 320.0_f32.min(image_max_width).max(40.0);
                    let max_h = (max_w * 1.4).max(320.0);
                    let display = fit_image(pixel_size, max_w, max_h);
                    pieces.push(FlowItem::Image(ImageBox {
                        texture,
                        display_size: display,
                        alt: image.alt_text.clone(),
                        left_x: text_left + (content_width - display.x).max(0.0) / 2.0,
                        margin_top: 0.0,
                        margin_bottom: 0.0,
                    }));
                }
            }
        }
        if !job.text.is_empty() {
            let galley = ctx.fonts_mut(|fonts| fonts.layout_job(job));
            pieces.push(FlowItem::Text(TextBox {
                galley,
                anchor_x,
                margin_top: 0.0,
                margin_bottom: 0.0,
                quote_bar_x,
            }));
        }

        let count = pieces.len();
        if count > 1 {
            for (index, piece) in pieces.iter_mut().enumerate() {
                if let FlowItem::Image(image) = piece {
                    if index > 0 {
                        image.margin_top = size * 0.15;
                    }
                    if index + 1 < count {
                        image.margin_bottom = size * 0.15;
                    }
                }
            }
        }
        if let Some(first) = pieces.first_mut() {
            first.set_margin_top(top);
        }
        if let Some(last) = pieces.last_mut() {
            last.set_margin_bottom(bottom);
        }
        pieces
    }

    fn load_image(&mut self, ctx: &Context, image: &NovelImage) -> Option<(TextureHandle, Vec2)> {
        let key = image as *const NovelImage as usize;
        if let Some(cached) = self.image_cache.get(&key) {
            return Some(cached.clone());
        }
        if image.data.is_empty() {
            return None;
        }
        if image
            .media_type
            .as_deref()
            .is_some_and(|media| media.eq_ignore_ascii_case("image/svg+xml"))
        {
            return None;
        }
        let decoded = image::load_from_memory(&image.data).ok()?;
        let mut rgba = decoded.to_rgba8();
        let (mut width, mut height) = rgba.dimensions();
        if width == 0 || height == 0 {
            return None;
        }
        let original = Vec2::new(width as f32, height as f32);
        // 避免超出常见的 GPU 纹理上限；显示尺寸仍按原始像素计算。
        const MAX_TEXTURE_SIDE: u32 = 4096;
        if width > MAX_TEXTURE_SIDE || height > MAX_TEXTURE_SIDE {
            let scale = (MAX_TEXTURE_SIDE as f64 / width.max(height) as f64) as f32;
            let new_width = ((width as f32 * scale).round() as u32).max(1);
            let new_height = ((height as f32 * scale).round() as u32).max(1);
            rgba = image::imageops::resize(
                &rgba,
                new_width,
                new_height,
                image::imageops::FilterType::Triangle,
            );
            width = new_width;
            height = new_height;
        }
        let color_image = ColorImage::from_rgba_unmultiplied(
            [width as usize, height as usize],
            rgba.as_raw(),
        );
        let texture = ctx.load_texture(
            format!("inkveil-image-{key}"),
            color_image,
            TextureOptions::LINEAR,
        );
        let entry = (texture, original);
        self.image_cache.insert(key, entry.clone());
        Some(entry)
    }

    /// 绘制当前章节。返回滚动偏移是否变化（用于延迟保存设置）。
    pub fn show(
        &mut self,
        ui: &mut Ui,
        reader_rect: Rect,
        pointer_enabled: bool,
        opacity: f32,
    ) -> bool {
        let Some(model) = self.model.as_ref() else {
            return false;
        };
        let viewport_height = reader_rect.height().max(0.0);
        self.viewport_height = viewport_height;
        let estimated_max = (model.total_height - viewport_height).max(0.0);
        self.max_scroll = estimated_max;
        if let Some(ratio) = self.pending_ratio.take() {
            self.desired_offset = (ratio.clamp(0.0, 1.0) as f32) * estimated_max;
        }
        self.desired_offset = self.desired_offset.clamp(0.0, estimated_max);
        let saved_offset = self.desired_offset;
        let requested_offset = self.desired_offset;
        let selection = self.selection;
        let doc_width = model.doc_width;
        let text_color = model.text_color;
        let mut frames: Vec<TextFrame> = Vec::new();

        let scroll_output = ui
            .scope_builder(
                UiBuilder::new()
                    .max_rect(reader_rect)
                    .layout(Layout::top_down(Align::Min)),
                |ui| {
                    ui.set_opacity(opacity);
                    ScrollArea::vertical()
                        .id_salt("inkveil_reader_scroll")
                        .max_height(viewport_height)
                        .auto_shrink([false, false])
                        .scroll_bar_visibility(ScrollBarVisibility::AlwaysHidden)
                        .scroll_source(ScrollSource::NONE)
                        .vertical_scroll_offset(requested_offset)
                        .show(ui, |ui| {
                            ui.set_opacity(opacity);
                            ui.add_space(PAGE_TOP);
                            for (index, item) in model.items.iter().enumerate() {
                                let total = item.total_height();
                                let (rect, _) = ui.allocate_exact_size(
                                    Vec2::new(doc_width, total),
                                    Sense::hover(),
                                );
                                let origin = rect.left_top();
                                let painter = ui.painter();
                                match item {
                                    FlowItem::Text(text) => {
                                        let top = text.margin_top;
                                        let anchor = Pos2::new(
                                            origin.x + text.anchor_x,
                                            origin.y + top,
                                        );
                                        if let Some(bar_x) = text.quote_bar_x {
                                            painter.line_segment(
                                                [
                                                    Pos2::new(origin.x + bar_x, anchor.y),
                                                    Pos2::new(
                                                        origin.x + bar_x,
                                                        anchor.y + text.galley.size().y,
                                                    ),
                                                ],
                                                Stroke::new(1.0, text_color),
                                            );
                                        }
                                        if let Some(selection) = selection {
                                            paint_selection(
                                                painter,
                                                text,
                                                anchor,
                                                index,
                                                selection,
                                            );
                                        }
                                        painter.galley(anchor, text.galley.clone(), Color32::WHITE);
                                        frames.push(TextFrame {
                                            item_index: index,
                                            rect,
                                            origin: anchor,
                                            galley: text.galley.clone(),
                                        });
                                    }
                                    FlowItem::Image(image) => {
                                        let image_rect = Rect::from_min_size(
                                            Pos2::new(
                                                origin.x + image.left_x,
                                                origin.y + image.margin_top,
                                            ),
                                            image.display_size,
                                        );
                                        painter.image(
                                            image.texture.id(),
                                            image_rect,
                                            Rect::from_min_max(
                                                Pos2::new(0.0, 0.0),
                                                Pos2::new(1.0, 1.0),
                                            ),
                                            Color32::WHITE,
                                        );
                                        if let Some(alt) = &image.alt {
                                            if !alt.trim().is_empty() {
                                                let response = ui.interact(
                                                    image_rect,
                                                    ui.make_persistent_id((
                                                        "inkveil_reader_image_tip",
                                                        index,
                                                    )),
                                                    Sense::hover(),
                                                );
                                                let _ = response.on_hover_text(alt);
                                            }
                                        }
                                    }
                                    FlowItem::Rule(rule) => {
                                        let y = origin.y + rule.margin_top;
                                        painter.line_segment(
                                            [
                                                Pos2::new(origin.x + rule.x0, y),
                                                Pos2::new(origin.x + rule.x1, y),
                                            ],
                                            Stroke::new(1.0, text_color),
                                        );
                                    }
                                }
                            }
                            ui.add_space(PAGE_BOTTOM);
                        })
                },
            )
            .inner;

        let actual_max =
            (scroll_output.content_size.y - scroll_output.inner_rect.height()).max(0.0);
        self.max_scroll = actual_max;
        self.desired_offset = scroll_output.state.clamped_offset().y.clamp(0.0, actual_max);
        self.viewport_height = scroll_output.inner_rect.height();
        if self.viewport_height <= 0.0 {
            self.viewport_height = viewport_height;
        }

        if pointer_enabled {
            self.update_selection(ui, reader_rect, &frames);
        }

        let changed = (self.desired_offset - saved_offset).abs() > 0.01;
        changed
    }

    fn update_selection(&mut self, ui: &mut Ui, reader_rect: Rect, frames: &[TextFrame]) {
        let (pointer, primary_pressed, primary_down, primary_released) = ui.input(|i| {
            (
                i.pointer.interact_pos(),
                i.pointer.primary_pressed(),
                i.pointer.primary_down(),
                i.pointer.primary_released(),
            )
        });
        let before = self.selection;
        let mut changed = false;

        if primary_pressed {
            if let Some(point) = pointer {
                if reader_rect.contains(point) {
                    if let Some(frame) = hit_text_frame(frames, point) {
                        let char_index = frame
                            .galley
                            .cursor_from_pos(point - frame.origin)
                            .index
                            .0;
                        self.selection = Some(Selection {
                            anchor: (frame.item_index, char_index),
                            cursor: (frame.item_index, char_index),
                            dragging: true,
                        });
                    } else {
                        self.selection = None;
                    }
                    changed = true;
                }
            }
        } else if primary_down {
            if let Some(point) = pointer {
                if let Some(selection) = self.selection {
                    if selection.dragging {
                        if let Some(frame) = nearest_text_frame(frames, point) {
                            let char_index = frame
                                .galley
                                .cursor_from_pos(point - frame.origin)
                                .index
                                .0;
                            if self.selection != Some(Selection {
                                cursor: (frame.item_index, char_index),
                                ..selection
                            }) {
                                self.selection = Some(Selection {
                                    cursor: (frame.item_index, char_index),
                                    ..selection
                                });
                                changed = true;
                            }
                        }
                    }
                }
            }
        } else if primary_released {
            if let Some(mut selection) = self.selection {
                if selection.dragging {
                    selection.dragging = false;
                    if selection.anchor == selection.cursor {
                        self.selection = None;
                    } else {
                        self.selection = Some(selection);
                    }
                    changed = true;
                }
            }
        }

        let hovering_text = pointer.is_some_and(|point| {
            reader_rect.contains(point)
                && hit_text_frame(frames, point).is_some()
        });
        if hovering_text || self.selection.is_some_and(|selection| selection.dragging) {
            ui.ctx().set_cursor_icon(CursorIcon::Text);
        }
        if changed || before != self.selection {
            ui.ctx().request_repaint();
        }
    }

    /// 返回当前选区对应的纯文本（跨段落用换行连接）。
    pub fn selected_text(&self) -> Option<String> {
        let selection = self.selection?;
        if selection.anchor == selection.cursor {
            return None;
        }
        let start = selection.anchor.min(selection.cursor);
        let end = selection.anchor.max(selection.cursor);
        let model = self.model.as_ref()?;
        let mut pieces: Vec<String> = Vec::new();
        for (index, item) in model.items.iter().enumerate() {
            let FlowItem::Text(text) = item else {
                continue;
            };
            if index < start.0 || index > end.0 {
                continue;
            }
            let chars: Vec<char> = text.galley.job.text.chars().collect();
            let total = chars.len();
            let from = if index == start.0 {
                start.1.min(total)
            } else {
                0
            };
            let to = if index == end.0 {
                end.1.min(total)
            } else {
                total
            };
            if from < to {
                pieces.push(chars[from..to].iter().collect());
            }
        }
        if pieces.is_empty() {
            None
        } else {
            Some(pieces.join("\n"))
        }
    }

}

fn paint_selection(
    painter: &eframe::egui::Painter,
    text: &TextBox,
    anchor: Pos2,
    item_index: usize,
    selection: Selection,
) {
    let start = selection.anchor.min(selection.cursor);
    let end = selection.anchor.max(selection.cursor);
    if item_index < start.0 || item_index > end.0 {
        return;
    }
    let total_chars = text.galley.job.text.chars().count();
    let sel_start = if item_index == start.0 {
        start.1.min(total_chars)
    } else {
        0
    };
    let sel_end = if item_index == end.0 {
        end.1.min(total_chars)
    } else {
        total_chars
    };
    if sel_start >= sel_end {
        return;
    }
    let color = theme::selection_background();
    let mut char_cursor = 0usize;
    for row in &text.galley.rows {
        let glyph_count = row.glyphs.len();
        let row_start = char_cursor;
        let row_end = row_start + glyph_count;
        let overlap_start = sel_start.max(row_start);
        let overlap_end = sel_end.min(row_end);
        if overlap_start < overlap_end && glyph_count > 0 {
            let first = overlap_start - row_start;
            let last = overlap_end - row_start - 1;
            let first_glyph = &row.glyphs[first];
            let last_glyph = &row.glyphs[last];
            let x0 = anchor.x + row.pos.x + first_glyph.pos.x;
            let x1 = anchor.x + row.pos.x + last_glyph.pos.x + last_glyph.advance_width;
            let y0 = anchor.y + row.pos.y;
            let y1 = anchor.y + row.pos.y + row.size.y;
            painter.rect_filled(
                Rect::from_min_max(Pos2::new(x0, y0), Pos2::new(x1.max(x0 + 2.0), y1)),
                0.0,
                color,
            );
        }
        char_cursor = row_end + usize::from(row.ends_with_newline);
    }
}

fn hit_text_frame(frames: &[TextFrame], point: Pos2) -> Option<&TextFrame> {
    frames.iter().find(|frame| frame.rect.contains(point))
}

fn nearest_text_frame(frames: &[TextFrame], point: Pos2) -> Option<&TextFrame> {
    if let Some(frame) = hit_text_frame(frames, point) {
        return Some(frame);
    }
    frames.iter().min_by(|left, right| {
        let distance = |frame: &TextFrame| {
            let dy = if point.y < frame.rect.top() {
                frame.rect.top() - point.y
            } else if point.y > frame.rect.bottom() {
                point.y - frame.rect.bottom()
            } else {
                0.0
            };
            dy
        };
        distance(left)
            .partial_cmp(&distance(right))
            .unwrap_or(std::cmp::Ordering::Equal)
    })
}

fn fresh_job(max_width: f32, halign: Align, justify: bool) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap.max_width = max_width;
    job.halign = halign;
    job.justify = justify;
    job.break_on_newline = true;
    job
}

fn fit_image(pixel_size: Vec2, max_width: f32, max_height: f32) -> Vec2 {
    if pixel_size.x <= 0.0 || pixel_size.y <= 0.0 {
        return Vec2::ZERO;
    }
    let scale = (max_width / pixel_size.x)
        .min(max_height / pixel_size.y)
        .min(1.0);
    pixel_size * scale.max(0.01)
}

fn contains_only_images(block: &NovelBlock) -> bool {
    !block.inlines.is_empty() && block.inlines.iter().all(|inline| inline.kind == InlineKind::Image)
}

fn clean_heading(text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    text.replace([' ', '\u{3000}'], "").trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::FontId;

    fn test_item(ctx: &Context, text: &str) -> FlowItem {
        let mut job = fresh_job(400.0, Align::LEFT, false);
        job.append(
            text,
            0.0,
            TextFormat::simple(FontId::proportional(16.0), Color32::WHITE),
        );
        let galley = ctx.fonts_mut(|fonts| fonts.layout_job(job));
        FlowItem::Text(TextBox {
            galley,
            anchor_x: 0.0,
            margin_top: 0.0,
            margin_bottom: 0.0,
            quote_bar_x: None,
        })
    }

    #[test]
    fn first_row_indent_survives_justification_and_wrapping() {
        let ctx = Context::default();
        let mut job = fresh_job(240.0, Align::LEFT, true);
        job.append(
            "alpha beta gamma delta epsilon zeta eta theta iota kappa",
            40.0,
            TextFormat::simple(FontId::proportional(20.0), Color32::WHITE),
        );
        let galley = ctx.fonts_mut(|fonts| fonts.layout_job(job));
        assert!(galley.rows.len() >= 2, "测试文本应当换行");

        let first = &galley.rows[0];
        assert_eq!(first.glyphs[0].chr, 'a');
        let first_left = first.pos.x + first.glyphs[0].pos.x;
        assert!(
            (first_left - 40.0).abs() < 0.6,
            "首行应从 40px 缩进处开始，实际 {first_left}"
        );
        let first_right = first.pos.x + first.size.x;
        assert!(
            (first_right - 240.0).abs() < 0.6,
            "两端对齐的首行应铺满缩进之后的宽度，实际右边界 {first_right}"
        );

        let second = &galley.rows[1];
        let second_left = second.pos.x + second.glyphs[0].pos.x;
        assert!(
            second_left.abs() < 0.6,
            "换行后的行应回到正文左边界，实际 {second_left}"
        );
    }

    #[test]
    fn short_indented_paragraph_keeps_indent_on_its_only_row() {
        let ctx = Context::default();
        let mut job = fresh_job(240.0, Align::LEFT, true);
        job.append(
            "Hello world",
            40.0,
            TextFormat::simple(FontId::proportional(20.0), Color32::WHITE),
        );
        let galley = ctx.fonts_mut(|fonts| fonts.layout_job(job));
        assert_eq!(galley.rows.len(), 1);
        let row = &galley.rows[0];
        let left = row.pos.x + row.glyphs[0].pos.x;
        assert!((left - 40.0).abs() < 0.6, "实际左边界 {left}");
        let right = row.pos.x + row.glyphs.last().unwrap().max_x();
        assert!(right <= 240.6, "单行不应超出排版宽度，实际右边界 {right}");
    }

    #[test]
    fn selected_text_joins_paragraphs_and_skips_non_text_items() {
        let ctx = Context::default();
        let items = vec![
            test_item(&ctx, "Alpha"),
            FlowItem::Rule(RuleBox {
                x0: 0.0,
                x1: 100.0,
                margin_top: 4.0,
                margin_bottom: 4.0,
            }),
            test_item(&ctx, "Beta"),
            test_item(&ctx, "Gamma"),
        ];
        let mut view = ReaderView::new();
        view.model = Some(ReaderModel::finish(items, 400.0, Color32::WHITE));

        view.selection = Some(Selection {
            anchor: (0, 3),
            cursor: (3, 2),
            dragging: false,
        });
        assert_eq!(view.selected_text().as_deref(), Some("ha\nBeta\nGa"));

        // 反向拖选与正向选择结果一致。
        view.selection = Some(Selection {
            anchor: (3, 2),
            cursor: (0, 3),
            dragging: false,
        });
        assert_eq!(view.selected_text().as_deref(), Some("ha\nBeta\nGa"));

        // 超出范围的光标索引按文本长度截断。
        view.selection = Some(Selection {
            anchor: (0, 0),
            cursor: (0, 999),
            dragging: false,
        });
        assert_eq!(view.selected_text().as_deref(), Some("Alpha"));

        view.selection = Some(Selection {
            anchor: (2, 1),
            cursor: (2, 1),
            dragging: false,
        });
        assert_eq!(view.selected_text(), None);
    }

    #[test]
    fn ratio_and_scroll_offset_follow_legacy_clamping_rules() {
        let ctx = Context::default();
        let mut view = ReaderView::new();
        view.model = Some(ReaderModel::finish(
            vec![test_item(&ctx, "scroll")],
            400.0,
            Color32::WHITE,
        ));
        view.desired_offset = 50.0;
        view.max_scroll = 200.0;
        view.viewport_height = 100.0;
        assert!((view.ratio() - 0.25).abs() < 1e-9);

        view.pending_ratio = Some(0.7);
        assert!((view.ratio() - 0.7).abs() < 1e-9);
        view.pending_ratio = None;

        assert!(view.scroll_by(20.0));
        assert!((view.desired_offset - 30.0).abs() < 1e-6);
        assert!(!view.scroll_by(0.0));
        // 对应滚轮向下：传入负增量，阅读偏移增加。
        assert!(view.scroll_by(-40.0));
        assert!((view.desired_offset - 70.0).abs() < 1e-6);
        assert!(view.scroll_by(1000.0));
        assert_eq!(view.desired_offset, 0.0);
        assert!(view.scroll_by(-1000.0));
        assert_eq!(view.desired_offset, 200.0);
        assert!(!view.scroll_by(-10.0), "向下越界应被钳制为无变化");
        assert_eq!(view.desired_offset, 200.0);

        view.max_scroll = 0.0;
        view.desired_offset = 0.0;
        assert_eq!(view.ratio(), 1.0, "无滚动余量的短章节按原版记为已读 100%");
        assert!(!view.is_scrollable());
        view.max_scroll = 0.6;
        assert!(view.is_scrollable());
    }

    #[test]
    fn image_fitting_preserves_aspect_ratio_and_never_upscales() {
        assert_eq!(fit_image(Vec2::ZERO, 320.0, 448.0), Vec2::ZERO);
        assert_eq!(
            fit_image(Vec2::new(100.0, 80.0), 320.0, 448.0),
            Vec2::new(100.0, 80.0)
        );
        let wide = fit_image(Vec2::new(400.0, 200.0), 320.0, 448.0);
        assert!((wide.x - 320.0).abs() < 1e-4);
        assert!((wide.y - 160.0).abs() < 1e-4);
        let tall = fit_image(Vec2::new(300.0, 1000.0), 320.0, 448.0);
        assert!((tall.y - 448.0).abs() < 1e-4);
        assert!((tall.x - 134.4).abs() < 1e-3);
    }

    #[test]
    fn heading_cleanup_ignores_ascii_and_full_width_spaces() {
        assert_eq!(clean_heading(""), "");
        assert_eq!(clean_heading(" 第 一 章\u{3000}雨夜 "), "第一章雨夜");
        assert_eq!(clean_heading("Chapter 1"), "Chapter1");
    }
}
