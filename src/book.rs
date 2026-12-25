//! 统一的书籍模型与 TXT 解析。
//!
//! 模型结构与原 C# 版保持一致：`NovelBook → NovelChapter → NovelBlock → NovelInline`，
//! EPUB 会填充富文本块，TXT 仅填充章节文本。

use std::fmt;
use std::fs;
use std::path::Path;
use std::sync::{Arc, LazyLock};

use encoding_rs::{GB18030, UTF_16BE, UTF_16LE};
use regex::Regex;

/// 解析或读取书籍时的错误。消息直接展示给用户。
#[derive(Debug, Clone)]
pub struct BookError {
    pub message: String,
}

impl BookError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for BookError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for BookError {}

impl From<std::io::Error> for BookError {
    fn from(error: std::io::Error) -> Self {
        Self::new(error.to_string())
    }
}

pub type BookResult<T> = Result<T, BookError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockKind {
    Paragraph,
    Heading,
    ListItem,
    Quote,
    Rule,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TextAlignment {
    #[default]
    Default,
    Left,
    Center,
    Right,
    Justify,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InlineKind {
    Text,
    LineBreak,
    Image,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NovelImage {
    pub data: Vec<u8>,
    pub media_type: Option<String>,
    pub alt_text: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NovelInline {
    pub kind: InlineKind,
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub image: Option<Arc<NovelImage>>,
}

impl NovelInline {
    pub fn text(text: impl Into<String>, bold: bool, italic: bool, underline: bool) -> Self {
        Self {
            kind: InlineKind::Text,
            text: text.into(),
            bold,
            italic,
            underline,
            image: None,
        }
    }

    pub fn line_break() -> Self {
        Self {
            kind: InlineKind::LineBreak,
            text: String::new(),
            bold: false,
            italic: false,
            underline: false,
            image: None,
        }
    }

    pub fn image(image: Arc<NovelImage>) -> Self {
        Self {
            kind: InlineKind::Image,
            text: String::new(),
            bold: false,
            italic: false,
            underline: false,
            image: Some(image),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct NovelBlock {
    pub kind: BlockKind,
    pub level: i32,
    pub alignment: TextAlignment,
    pub inlines: Vec<NovelInline>,
}

impl NovelBlock {
    pub fn new(kind: BlockKind, inlines: Vec<NovelInline>) -> Self {
        Self {
            kind,
            level: 0,
            alignment: TextAlignment::Default,
            inlines,
        }
    }

    /// 与 C# `GetPlainText` 一致：换行转 `\n`，图片占位为 `[图片]`，最后 Trim。
    pub fn get_plain_text(&self) -> String {
        let mut text = String::new();
        for inline in &self.inlines {
            match inline.kind {
                InlineKind::Text => text.push_str(&inline.text),
                InlineKind::LineBreak => text.push('\n'),
                InlineKind::Image => text.push_str("[图片]"),
            }
        }
        text.trim().to_string()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct NovelChapter {
    pub title: String,
    pub text: String,
    pub blocks: Vec<NovelBlock>,
    pub toc_depth: i32,
}

impl NovelChapter {
    /// TXT 章节：只含纯文本，没有富文本块。
    pub fn plain(title: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            text: text.into(),
            blocks: Vec::new(),
            toc_depth: 0,
        }
    }

    /// EPUB 章节：保留富文本块与目录层级。
    pub fn rich(
        title: impl Into<String>,
        text: impl Into<String>,
        blocks: Vec<NovelBlock>,
        toc_depth: i32,
    ) -> Self {
        Self {
            title: title.into(),
            text: text.into(),
            blocks,
            toc_depth,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct NovelBook {
    pub title: String,
    pub file_path: String,
    pub chapters: Vec<NovelChapter>,
}

static CHINESE_HEADING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(第[0-9〇零一二三四五六七八九十百千万两]+[章回节卷部篇集幕](?:[\s　:：·\-—].*)?)$")
        .expect("章节正则有效")
});

static SPECIAL_HEADING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(序章|楔子|引子|前言|序言|后记|尾声|终章|完本感言|番外(?:篇)?|外传)(?:[\s　:：·\-—].*)?$")
        .expect("特殊章节正则有效")
});

static ENGLISH_HEADING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^chapter\s+[0-9ivxlcdm]+(?:\s*[:：.\-—].*)?$").expect("英文章节正则有效")
});

impl NovelBook {
    /// 按扩展名分流：`.epub` 交给 EPUB 解析器，其余按 TXT 文本解析。
    pub fn load(file_path: &str) -> BookResult<Self> {
        if file_path.is_empty() {
            return Err(BookError::new("文件路径不能为空。"));
        }

        let is_epub = Path::new(file_path)
            .extension()
            .and_then(|extension| extension.to_str())
            .map(|extension| extension.eq_ignore_ascii_case("epub"))
            .unwrap_or(false);
        if is_epub {
            return crate::epub::load(file_path);
        }

        let data = fs::read(file_path)?;
        let text = decode_text(&data);
        let title = Path::new(file_path)
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default();
        Ok(parse_text(&text, &title, file_path))
    }

    /// 自动识别 UTF-8 / UTF-16 / UTF-32 / GB18030 并解码。
    pub fn decode_text(data: &[u8]) -> String {
        decode_text(data)
    }

    pub fn parse_text(content: &str, title: &str, file_path: &str) -> Self {
        parse_text(content, title, file_path)
    }
}

/// 解码文本，规则与原版 `NovelBook.DecodeText` 一致。
pub fn decode_text(data: &[u8]) -> String {
    if data.is_empty() {
        return String::new();
    }

    let encoding = detect_encoding(data);
    let offset = bom_length(data);
    let body = &data[offset.min(data.len())..];
    let decoded = match encoding {
        DetectedEncoding::Utf32Le => decode_utf32(body, false),
        DetectedEncoding::Utf32Be => decode_utf32(body, true),
        DetectedEncoding::Utf16Le => UTF_16LE.decode(body).0.into_owned(),
        DetectedEncoding::Utf16Be => UTF_16BE.decode(body).0.into_owned(),
        DetectedEncoding::Utf8 => match std::str::from_utf8(body) {
            Ok(text) => text.to_owned(),
            Err(_) => String::from_utf8_lossy(body).into_owned(),
        },
        DetectedEncoding::LegacyChinese => GB18030.decode(body).0.into_owned(),
    };
    decoded.trim_start_matches('\u{FEFF}').to_owned()
}

enum DetectedEncoding {
    Utf32Le,
    Utf32Be,
    Utf16Le,
    Utf16Be,
    Utf8,
    LegacyChinese,
}

fn detect_encoding(data: &[u8]) -> DetectedEncoding {
    if data.len() >= 4 {
        if data[0] == 0xFF && data[1] == 0xFE && data[2] == 0x00 && data[3] == 0x00 {
            return DetectedEncoding::Utf32Le;
        }
        if data[0] == 0x00 && data[1] == 0x00 && data[2] == 0xFE && data[3] == 0xFF {
            return DetectedEncoding::Utf32Be;
        }
    }
    if data.len() >= 3 && data[0] == 0xEF && data[1] == 0xBB && data[2] == 0xBF {
        return DetectedEncoding::Utf8;
    }
    if data.len() >= 2 {
        if data[0] == 0xFF && data[1] == 0xFE {
            return DetectedEncoding::Utf16Le;
        }
        if data[0] == 0xFE && data[1] == 0xFF {
            return DetectedEncoding::Utf16Be;
        }

        // 无 BOM 的 UTF-16 通常会出现大量交替的空字节。
        if data[0] != 0 && data[1] == 0 {
            return DetectedEncoding::Utf16Le;
        }
        if data[0] == 0 && data[1] != 0 {
            return DetectedEncoding::Utf16Be;
        }
    }

    if std::str::from_utf8(data).is_ok() {
        return DetectedEncoding::Utf8;
    }
    DetectedEncoding::LegacyChinese
}

fn bom_length(data: &[u8]) -> usize {
    if data.len() >= 4
        && ((data[0] == 0xFF && data[1] == 0xFE && data[2] == 0x00 && data[3] == 0x00)
            || (data[0] == 0x00 && data[1] == 0x00 && data[2] == 0xFE && data[3] == 0xFF))
    {
        return 4;
    }
    if data.len() >= 3 && data[0] == 0xEF && data[1] == 0xBB && data[2] == 0xBF {
        return 3;
    }
    if data.len() >= 2
        && ((data[0] == 0xFF && data[1] == 0xFE) || (data[0] == 0xFE && data[1] == 0xFF))
    {
        return 2;
    }
    0
}

fn decode_utf32(data: &[u8], big_endian: bool) -> String {
    let mut result = String::with_capacity(data.len() / 2);
    for chunk in data.chunks_exact(4) {
        let value = if big_endian {
            u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]])
        } else {
            u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]])
        };
        match char::from_u32(value) {
            Some(ch) => result.push(ch),
            None => result.push('\u{FFFD}'),
        }
    }
    result
}

/// 与 C# `NovelBook.ParseText` 一致地按章节标题切分 TXT。
pub fn parse_text(content: &str, title: &str, file_path: &str) -> NovelBook {
    let normalized = content.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = normalized.split('\n').collect();
    let mut headings = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        if is_heading(line.trim()) {
            headings.push(index);
        }
    }

    let mut chapters = Vec::new();
    if headings.is_empty() {
        let all_text = normalize_chapter_text(&lines.join("\n"));
        chapters.push(NovelChapter::plain(title, all_text));
        return NovelBook {
            title: title.to_owned(),
            file_path: file_path.to_owned(),
            chapters,
        };
    }

    if headings[0] > 0 {
        let preface = normalize_chapter_text(&lines[..headings[0]].join("\n"));
        if !preface.is_empty() {
            chapters.push(NovelChapter::plain("开篇", preface));
        }
    }

    for (position, &start) in headings.iter().enumerate() {
        let end = if position + 1 < headings.len() {
            headings[position + 1]
        } else {
            lines.len()
        };
        let chapter_title = lines[start].trim().to_owned();
        let body = if start + 1 < end {
            normalize_chapter_text(&lines[start + 1..end].join("\n"))
        } else {
            String::new()
        };
        chapters.push(NovelChapter::plain(chapter_title, body));
    }

    if chapters.is_empty() {
        chapters.push(NovelChapter::plain(title, String::new()));
    }

    NovelBook {
        title: title.to_owned(),
        file_path: file_path.to_owned(),
        chapters,
    }
}

fn is_heading(line: &str) -> bool {
    if line.is_empty() || line.chars().count() > 60 {
        return false;
    }
    CHINESE_HEADING.is_match(line) || SPECIAL_HEADING.is_match(line) || ENGLISH_HEADING.is_match(line)
}

/// 按章节标题筛选章节索引。
///
/// 查询按空白拆分为多个关键词，标题需包含全部关键词（不区分大小写）；
/// 空查询返回全部章节索引，结果保持原书章节顺序。
pub fn filter_chapter_indices(chapters: &[NovelChapter], query: &str) -> Vec<usize> {
    let tokens: Vec<String> = query
        .split_whitespace()
        .map(|token| token.to_lowercase())
        .collect();
    if tokens.is_empty() {
        return (0..chapters.len()).collect();
    }
    chapters
        .iter()
        .enumerate()
        .filter_map(|(index, chapter)| {
            let title = chapter.title.to_lowercase();
            tokens
                .iter()
                .all(|token| title.contains(token))
                .then_some(index)
        })
        .collect()
}

fn normalize_chapter_text(text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut result = String::with_capacity(text.len());
    for raw_line in normalized.split('\n') {
        let line = raw_line.trim();
        if line.is_empty() {
            if !result.is_empty() && !result.ends_with('\n') {
                result.push('\n');
            }
            continue;
        }
        if !result.is_empty() && !result.ends_with('\n') {
            result.push('\n');
        }
        result.push_str(line);
    }
    result.trim_matches('\n').to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapters_and_preface() {
        let text = "这是卷首内容。\n\n第一章 雨夜\n\n雨落在旧城的屋檐上。\n\n他翻开了那本书。\n\n第二章 灯火\n\n灯火从长街尽头亮起。";
        let book = parse_text(text, "测试小说", "test.txt");
        assert_eq!(book.chapters.len(), 3);
        assert_eq!(book.chapters[0].title, "开篇");
        assert_eq!(book.chapters[1].title, "第一章 雨夜");
        assert!(book.chapters[1].text.contains("旧城的屋檐"));
        assert_eq!(book.chapters[2].title, "第二章 灯火");
    }

    #[test]
    fn book_without_headings_is_single_chapter() {
        let book = parse_text("只有一段正文。\n第二行。", "短篇", "short.txt");
        assert_eq!(book.chapters.len(), 1);
        assert_eq!(book.chapters[0].title, "短篇");
        assert!(book.chapters[0].text.contains("第二行"));
    }

    #[test]
    fn special_and_english_headings() {
        let text = "序章\n第一段\nChapter 12: Dawn\nHello\n番外篇 归途\n归途";
        let book = parse_text(text, "book", "book.txt");
        let titles: Vec<&str> = book.chapters.iter().map(|c| c.title.as_str()).collect();
        assert_eq!(titles, vec!["序章", "Chapter 12: Dawn", "番外篇 归途"]);
    }

    #[test]
    fn blank_lines_collapse_like_original() {
        // 原版 NormalizeChapterText 会把连续空行压缩为一个换行。
        assert_eq!(normalize_chapter_text("a\r\n\r\n\r\nb\r\n"), "a\nb");
        assert_eq!(normalize_chapter_text("  a  \n \n b "), "a\nb");
        assert_eq!(normalize_chapter_text(" \n \n"), "");
    }

    #[test]
    fn filter_chapter_indices_matches_titles_case_insensitively() {
        let text = "第一章 雨夜\n正文\n第二章 灯火\n正文\nChapter 3: 雨夜重逢\n正文";
        let book = parse_text(text, "测试", "test.txt");
        assert_eq!(filter_chapter_indices(&book.chapters, ""), vec![0, 1, 2]);
        assert_eq!(filter_chapter_indices(&book.chapters, "  　"), vec![0, 1, 2]);
        assert_eq!(filter_chapter_indices(&book.chapters, "雨夜"), vec![0, 2]);
        assert_eq!(filter_chapter_indices(&book.chapters, "chapter"), vec![2]);
        assert_eq!(filter_chapter_indices(&book.chapters, "雨夜 Chapter"), vec![2]);
        assert_eq!(filter_chapter_indices(&book.chapters, "　灯火　"), vec![1]);
        assert!(filter_chapter_indices(&book.chapters, "不存在").is_empty());
    }
}
