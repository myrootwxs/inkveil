//! EPUB 2 / EPUB 3 解析器（原 `EpubBookLoader.cs` 的 Rust 移植）。
//!
//! 处理流程与行为尽量逐项对齐原版：
//! 1. `META-INF/container.xml` 定位 OPF；
//! 2. 读取 manifest / spine 与元数据标题；
//! 3. 优先 EPUB3 `nav`，回退 NCX 目录；
//! 4. 按 spine 顺序提取 XHTML 块级/行内富文本、图片与对齐方式；
//! 5. 依据目录锚点把单个 XHTML 文件切分为多个章节。

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{Cursor, Read};
use std::path::Path;
use std::sync::{Arc, LazyLock};

use encoding_rs::Encoding;
use regex::Regex;
use roxmltree::{Document, Node, ParsingOptions};

use crate::book::{
    BlockKind, BookError, BookResult, InlineKind, NovelBlock, NovelBook, NovelChapter, NovelImage,
    NovelInline, TextAlignment,
};

const XLINK_NAMESPACE: &str = "http://www.w3.org/1999/xlink";

static ENCODING_DECLARATION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)(?:encoding|charset)\s*=\s*["'](?P<name>[^"']+)["']"#).expect("编码声明正则有效")
});
static NAMED_ENTITY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"&(?P<name>[A-Za-z][A-Za-z0-9]+);").expect("命名实体正则有效")
});
static INLINE_SPACES: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[ \t\f\v\u{00A0}]+").expect("空白正则有效"));
static LINE_SPACES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r" *\n *").expect("行空白正则有效"));
static ALL_WHITESPACE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").expect("空白正则有效"));

/// 读取 EPUB 文件并解析为统一书籍模型。
pub fn load(file_path: &str) -> BookResult<NovelBook> {
    if file_path.is_empty() {
        return Err(BookError::new("文件路径不能为空。"));
    }
    let bytes = fs::read(file_path)?;
    let mut archive = BookArchive::new(bytes)?;
    let fallback_title = Path::new(file_path)
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    load_archive(&mut archive, &fallback_title, file_path)
}

fn load_archive(archive: &mut BookArchive, fallback_title: &str, file_path: &str) -> BookResult<NovelBook> {
    // EPUB 的固定入口是容器文件，再由它定位实际的 OPF 包描述。
    let container_bytes = archive.read_required("META-INF/container.xml", "EPUB 缺少容器信息。")?;
    let container = load_xml(&container_bytes, "META-INF/container.xml")?;
    let package_path = container
        .find_first_descendant("rootfile")
        .and_then(|root_file| root_file.attr("full-path"))
        .filter(|value| !value.is_empty())
        .ok_or_else(|| BookError::new("EPUB 容器中未找到 OPF 文件路径。"))?;
    let package_path = normalize_archive_path(package_path);

    let package_bytes = archive.read_required(&package_path, "EPUB 缺少 OPF 文件。")?;
    let package = load_xml(&package_bytes, &package_path)?;
    let title = read_title(&package, fallback_title);

    let mut manifest: Vec<ManifestItem> = Vec::new();
    let mut manifest_by_id: HashMap<String, usize> = HashMap::new();
    if let Some(manifest_element) = package.find_first_descendant("manifest") {
        for item_element in manifest_element.children_named("item") {
            let id = item_element.attr("id").unwrap_or_default();
            let href = item_element.attr("href").unwrap_or_default();
            if id.is_empty() || href.is_empty() {
                continue;
            }
            let index = manifest.len();
            manifest.push(ManifestItem {
                id: id.to_owned(),
                path: resolve_path(&package_path, href),
                media_type: item_element.attr("media-type").unwrap_or_default().to_owned(),
                properties: item_element.attr("properties").unwrap_or_default().to_owned(),
            });
            manifest_by_id.entry(id.to_owned()).or_insert(index);
        }
    }

    // spine 决定正文阅读顺序，目录只负责命名与章节切分。
    let spine_element = package.find_first_descendant("spine");
    let ncx_id = spine_element.and_then(|spine| spine.attr("toc")).map(str::to_owned);
    let mut spine_items: Vec<ManifestItem> = Vec::new();
    let mut seen_spine_paths: HashSet<String> = HashSet::new();
    if let Some(spine_element) = spine_element {
        for item_ref in spine_element.children_named("itemref") {
            let linear = item_ref.attr("linear").unwrap_or_default();
            if linear.eq_ignore_ascii_case("no") {
                continue;
            }
            let id_ref = item_ref.attr("idref").unwrap_or_default();
            let Some(&index) = manifest_by_id.get(id_ref) else {
                continue;
            };
            let item = &manifest[index];
            if is_content_item(item) && seen_spine_paths.insert(item.path.to_ascii_lowercase()) {
                spine_items.push(item.clone());
            }
        }
    }

    if spine_items.is_empty() {
        for item in &manifest {
            if is_content_item(item) && seen_spine_paths.insert(item.path.to_ascii_lowercase()) {
                spine_items.push(item.clone());
            }
        }
    }
    if spine_items.is_empty() {
        return Err(BookError::new("EPUB 中没有可阅读的 XHTML 内容。"));
    }

    let toc = load_table_of_contents(
        archive,
        &manifest,
        &manifest_by_id,
        ncx_id.as_deref(),
    )?;
    let chapters = build_chapters(archive, &spine_items, &manifest, &toc)?;
    if chapters.is_empty() {
        return Err(BookError::new("EPUB 中没有可显示的章节。"));
    }

    Ok(NovelBook {
        title,
        file_path: file_path.to_owned(),
        chapters,
    })
}

fn read_title(package: &DomNode, fallback_title: &str) -> String {
    let title = package
        .find_first_descendant("metadata")
        .and_then(|metadata| metadata.find_first_descendant("title"))
        .map(|title| clean_text(&title.inner_text()))
        .unwrap_or_default();
    if title.is_empty() {
        fallback_title.to_owned()
    } else {
        title
    }
}

#[derive(Debug, Clone)]
struct ManifestItem {
    #[allow(dead_code)]
    id: String,
    path: String,
    media_type: String,
    properties: String,
}

#[derive(Debug, Clone)]
struct TocEntry {
    label: String,
    file_path: String,
    fragment: String,
    depth: i32,
}

#[derive(Debug, Clone)]
struct TocRange {
    entry: TocEntry,
    start: usize,
}

#[derive(Debug, Clone)]
struct SourceBlock {
    block: NovelBlock,
    end_order: usize,
}

#[derive(Debug, Clone, Default)]
struct ContentDocument {
    blocks: Vec<NovelBlock>,
    source_blocks: Vec<SourceBlock>,
    /// (id 或 name, 文档顺序)，用于把目录锚点映射到切分位置。
    anchors: Vec<(String, usize)>,
}

// ---------------------------------------------------------------------------
// EPUB 容器（ZIP）
// ---------------------------------------------------------------------------

struct BookArchive {
    archive: zip::ZipArchive<Cursor<Vec<u8>>>,
    entries: HashMap<String, usize>,
}

impl BookArchive {
    fn new(bytes: Vec<u8>) -> BookResult<Self> {
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes))
            .map_err(|error| BookError::new(format!("无法读取 EPUB 压缩包：{error}")))?;
        let mut entries: HashMap<String, usize> = HashMap::new();
        for index in 0..archive.len() {
            let path = match archive.by_index(index) {
                Ok(entry) => match entry.name() {
                    Ok(name) => normalize_archive_path(&name),
                    Err(_) => continue,
                },
                Err(_) => continue,
            };
            if !path.is_empty() {
                entries.entry(path.to_ascii_lowercase()).or_insert(index);
            }
        }
        Ok(Self { archive, entries })
    }

    fn exists(&self, path: &str) -> bool {
        self.entries.contains_key(&normalize_archive_path(path).to_ascii_lowercase())
    }

    fn try_read(&mut self, path: &str) -> Option<Vec<u8>> {
        let index = *self
            .entries
            .get(&normalize_archive_path(path).to_ascii_lowercase())?;
        let mut entry = self.archive.by_index(index).ok()?;
        let mut data = Vec::with_capacity(entry.size() as usize);
        entry.read_to_end(&mut data).ok()?;
        Some(data)
    }

    fn read_required(&mut self, path: &str, error_message: &str) -> BookResult<Vec<u8>> {
        self.try_read(path)
            .ok_or_else(|| BookError::new(error_message))
    }
}

// ---------------------------------------------------------------------------
// 轻量 DOM（由 roxmltree 转换，带文档顺序与子树结束顺序）
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct DomAttr {
    namespace: Option<String>,
    local: String,
    value: String,
}

#[derive(Debug, Clone)]
enum DomKind {
    Element {
        name: String,
        attrs: Vec<DomAttr>,
        children: Vec<DomNode>,
    },
    Text(String),
}

#[derive(Debug, Clone)]
struct DomNode {
    kind: DomKind,
    order: usize,
    last_order: usize,
}

impl DomNode {
    fn is_element(&self) -> bool {
        matches!(self.kind, DomKind::Element { .. })
    }

    fn is_text(&self) -> bool {
        matches!(self.kind, DomKind::Text(_))
    }

    fn text(&self) -> Option<&str> {
        match &self.kind {
            DomKind::Text(text) => Some(text),
            _ => None,
        }
    }

    fn name(&self) -> Option<&str> {
        match &self.kind {
            DomKind::Element { name, .. } => Some(name),
            _ => None,
        }
    }

    fn children(&self) -> &[DomNode] {
        match &self.kind {
            DomKind::Element { children, .. } => children,
            _ => &[],
        }
    }

    fn children_named<'a>(&'a self, local_name: &'a str) -> impl Iterator<Item = &'a DomNode> + 'a {
        self.children().iter().filter(move |child| {
            child
                .name()
                .map(|name| name.eq_ignore_ascii_case(local_name))
                .unwrap_or(false)
        })
    }

    fn children_elements(&self) -> impl Iterator<Item = &DomNode> {
        self.children().iter().filter(|child| child.is_element())
    }

    fn attr(&self, local_name: &str) -> Option<&str> {
        self.attr_with_namespace(local_name, None)
    }

    fn attr_with_namespace(&self, local_name: &str, namespace: Option<&str>) -> Option<&str> {
        let DomKind::Element { attrs, .. } = &self.kind else {
            return None;
        };
        for attr in attrs {
            if !attr.local.eq_ignore_ascii_case(local_name) {
                continue;
            }
            if let Some(namespace) = namespace {
                if attr.namespace.as_deref() != Some(namespace) {
                    continue;
                }
            }
            return Some(attr.value.as_str());
        }
        None
    }

    fn inner_text(&self) -> String {
        let mut result = String::new();
        self.collect_text(&mut result);
        result
    }

    fn collect_text(&self, out: &mut String) {
        match &self.kind {
            DomKind::Text(text) => out.push_str(text),
            DomKind::Element { children, .. } => {
                for child in children {
                    child.collect_text(out);
                }
            }
        }
    }

    fn descendants<'a>(&'a self, out: &mut Vec<&'a DomNode>) {
        for child in self.children() {
            if child.is_element() {
                out.push(child);
                child.descendants(out);
            }
        }
    }

    /// 与原版 `FindFirstDescendant` 一致：不包含自身，按文档顺序深度优先。
    fn find_first_descendant(&self, local_name: &str) -> Option<&DomNode> {
        for child in self.children_elements() {
            if child
                .name()
                .map(|name| name.eq_ignore_ascii_case(local_name))
                .unwrap_or(false)
            {
                return Some(child);
            }
            if let Some(found) = child.find_first_descendant(local_name) {
                return Some(found);
            }
        }
        None
    }
}

fn dom_from_document(document: &Document<'_>, counter: &mut usize) -> DomNode {
    convert_node(document.root_element(), counter)
}

fn convert_node(node: Node<'_, '_>, counter: &mut usize) -> DomNode {
    let order = *counter;
    *counter += 1;
    let kind = if node.is_element() {
        let mut name = node.tag_name().name().to_ascii_lowercase();
        if name.is_empty() {
            name = String::new();
        }
        let attrs = node
            .attributes()
            .map(|attribute| DomAttr {
                namespace: attribute.namespace().map(str::to_owned),
                local: attribute.name().to_ascii_lowercase(),
                value: attribute.value().to_owned(),
            })
            .collect();
        let mut children = Vec::new();
        for child in node.children() {
            if child.is_element() || child.is_text() {
                children.push(convert_node(child, counter));
            } else if child.is_comment() || child.is_pi() {
                *counter += 1;
            }
        }
        DomKind::Element {
            name,
            attrs,
            children,
        }
    } else {
        DomKind::Text(node.text().unwrap_or_default().to_owned())
    };
    let last_order = if *counter > order { *counter - 1 } else { order };
    DomNode {
        kind,
        order,
        last_order,
    }
}

fn load_xml(data: &[u8], source_name: &str) -> BookResult<DomNode> {
    let markup = decode_markup(data);
    // XML 解析器不认识 XHTML 常用实体，先转换成等价的 XML 转义文本。
    let markup = replace_named_entities(&markup);
    let options = ParsingOptions {
        allow_dtd: true,
        ..ParsingOptions::default()
    };
    let document = Document::parse_with_options(&markup, options)
        .map_err(|error| BookError::new(format!("{source_name} 不是有效的 XML：{error}")))?;
    let mut counter = 0;
    Ok(dom_from_document(&document, &mut counter))
}

fn decode_markup(data: &[u8]) -> String {
    if data.is_empty() {
        return String::new();
    }
    if has_byte_order_mark(data) {
        return crate::book::decode_text(data)
            .trim_start_matches('\u{FEFF}')
            .to_owned();
    }

    let probe_length = data.len().min(2048);
    let probe = String::from_utf8_lossy(&data[..probe_length]);
    if let Some(captures) = ENCODING_DECLARATION.captures(&probe) {
        if let Some(name) = captures.name("name") {
            if let Some(encoding) = Encoding::for_label(name.as_str().as_bytes()) {
                let (decoded, _, _) = encoding.decode(data);
                return decoded.trim_start_matches('\u{FEFF}').to_owned();
            }
            // 声明了系统不支持的编码时回退到自动识别。
        }
    }
    crate::book::decode_text(data)
        .trim_start_matches('\u{FEFF}')
        .to_owned()
}

fn has_byte_order_mark(data: &[u8]) -> bool {
    (data.len() >= 3 && data[0] == 0xEF && data[1] == 0xBB && data[2] == 0xBF)
        || (data.len() >= 2
            && ((data[0] == 0xFF && data[1] == 0xFE) || (data[0] == 0xFE && data[1] == 0xFF)))
}

fn replace_named_entities(markup: &str) -> String {
    NAMED_ENTITY
        .replace_all(markup, |captures: &regex::Captures<'_>| {
            let source = captures.get(0).map(|m| m.as_str()).unwrap_or("");
            let name = captures.name("name").map(|m| m.as_str()).unwrap_or("");
            if name == "amp" || name == "lt" || name == "gt" || name == "quot" || name == "apos" {
                return source.to_owned();
            }
            let decoded = html_escape::decode_html_entities(source);
            if decoded == source {
                source.to_owned()
            } else {
                escape_xml_text(&decoded)
            }
        })
        .into_owned()
}

fn escape_xml_text(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn extract_fallback_text(data: &[u8]) -> String {
    let markup = decode_markup(data);
    static SCRIPT_STYLE: LazyLock<Regex> = LazyLock::new(|| {
        // Rust regex 不支持反向引用，这里按标签名分别匹配。
        Regex::new(r"(?is)<script\b[^>]*>.*?</script\s*>|<style\b[^>]*>.*?</style\s*>")
            .expect("脚本样式正则有效")
    });
    static LINE_BREAK: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)<br\s*/?>").expect("换行正则有效"));
    static BLOCK_END: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)</(?:p|div|h[1-6]|li|blockquote)\s*>").expect("块结束正则有效")
    });
    static ANY_TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]+>").expect("标签正则有效"));

    let markup = SCRIPT_STYLE.replace_all(&markup, "");
    let markup = LINE_BREAK.replace_all(&markup, "\n");
    let markup = BLOCK_END.replace_all(&markup, "\n");
    let markup = ANY_TAG.replace_all(&markup, "");
    let decoded = html_escape::decode_html_entities(&markup);
    decoded.replace("\r\n", "\n").replace('\r', "\n").trim().to_owned()
}

// ---------------------------------------------------------------------------
// 目录解析
// ---------------------------------------------------------------------------

fn load_table_of_contents(
    archive: &mut BookArchive,
    manifest: &[ManifestItem],
    manifest_by_id: &HashMap<String, usize>,
    ncx_id: Option<&str>,
) -> BookResult<Vec<TocEntry>> {
    let mut entries: Vec<TocEntry> = Vec::new();
    // EPUB3 优先使用 nav 文档，旧版 EPUB2 再回退到 NCX。
    let nav_item = manifest
        .iter()
        .find(|item| contains_token(Some(&item.properties), "nav"));

    if let Some(nav_item) = nav_item {
        if archive.exists(&nav_item.path) {
            let bytes = archive.read_required(&nav_item.path, "EPUB 缺少导航文件。")?;
            let nav = load_xml(&bytes, &nav_item.path)?;
            if let Some(nav_element) = find_toc_nav(&nav) {
                if let Some(list) = nav_element.find_first_descendant("ol") {
                    parse_navigation_list(list, &nav_item.path, 0, &mut entries);
                }
            }
        }
    }
    if !entries.is_empty() {
        return Ok(entries);
    }

    let mut ncx_item: Option<&ManifestItem> = None;
    if let Some(ncx_id) = ncx_id.filter(|id| !id.is_empty()) {
        if let Some(&index) = manifest_by_id.get(ncx_id) {
            ncx_item = manifest.get(index);
        }
    }
    if ncx_item.is_none() {
        ncx_item = manifest.iter().find(|item| {
            item.media_type
                .eq_ignore_ascii_case("application/x-dtbncx+xml")
                || path_extension(&item.path).eq_ignore_ascii_case(".ncx")
        });
    }
    if let Some(ncx_item) = ncx_item {
        if archive.exists(&ncx_item.path) {
            let bytes = archive.read_required(&ncx_item.path, "EPUB 缺少 NCX 目录。")?;
            let ncx = load_xml(&bytes, &ncx_item.path)?;
            if let Some(nav_map) = ncx.find_first_descendant("navmap") {
                for nav_point in nav_map.children_named("navpoint") {
                    parse_nav_point(nav_point, &ncx_item.path, 0, &mut entries);
                }
            }
        }
    }
    Ok(entries)
}

fn find_toc_nav<'a>(root: &'a DomNode) -> Option<&'a DomNode> {
    let mut descendants = Vec::new();
    root.descendants(&mut descendants);
    for element in &descendants {
        if element.name() != Some("nav") {
            continue;
        }
        if contains_token(element.attr("type"), "toc") {
            return Some(element);
        }
    }
    for element in &descendants {
        if element.name() == Some("nav") && element.find_first_descendant("ol").is_some() {
            return Some(element);
        }
    }
    None
}

fn parse_navigation_list(list: &DomNode, base_path: &str, depth: i32, entries: &mut Vec<TocEntry>) {
    for list_item in list.children_named("li") {
        let mut anchor: Option<&DomNode> = None;
        let mut nested_list: Option<&DomNode> = None;
        for child in list_item.children_elements() {
            if anchor.is_none() && child.name() == Some("a") {
                anchor = Some(child);
            } else if nested_list.is_none()
                && (child.name() == Some("ol") || child.name() == Some("ul"))
            {
                nested_list = Some(child);
            }
        }
        if let Some(anchor) = anchor {
            let label = clean_text(&anchor.inner_text());
            if let Some(entry) =
                create_toc_entry(&label, anchor.attr("href"), base_path, depth)
            {
                entries.push(entry);
            }
        }
        if let Some(nested_list) = nested_list {
            parse_navigation_list(nested_list, base_path, depth + 1, entries);
        }
    }
}

fn parse_nav_point(nav_point: &DomNode, base_path: &str, depth: i32, entries: &mut Vec<TocEntry>) {
    let mut label: Option<String> = None;
    if let Some(label_element) = nav_point.find_first_descendant("navlabel") {
        if let Some(text_element) = label_element.find_first_descendant("text") {
            label = Some(clean_text(&text_element.inner_text()));
        }
    }
    if let Some(content) = nav_point.find_first_descendant("content") {
        if let Some(entry) = create_toc_entry(
            label.as_deref().unwrap_or(""),
            content.attr("src"),
            base_path,
            depth,
        ) {
            entries.push(entry);
        }
    }
    for child in nav_point.children_named("navpoint") {
        parse_nav_point(child, base_path, depth + 1, entries);
    }
}

fn create_toc_entry(label: &str, href: Option<&str>, base_path: &str, depth: i32) -> Option<TocEntry> {
    let href = href?;
    if href.trim().is_empty()
        || href.len() >= 5 && href[..5].eq_ignore_ascii_case("http:")
        || href.len() >= 6 && href[..6].eq_ignore_ascii_case("https:")
    {
        return None;
    }
    let (file_part, fragment) = split_href(href);
    Some(TocEntry {
        label: if label.trim().is_empty() {
            "未命名章节".to_owned()
        } else {
            label.to_owned()
        },
        file_path: resolve_path(base_path, &file_part),
        fragment,
        depth,
    })
}

// ---------------------------------------------------------------------------
// 章节构建与内容提取
// ---------------------------------------------------------------------------

fn build_chapters(
    archive: &mut BookArchive,
    spine_items: &[ManifestItem],
    manifest: &[ManifestItem],
    toc: &[TocEntry],
) -> BookResult<Vec<NovelChapter>> {
    let mut chapters: Vec<NovelChapter> = Vec::new();
    for spine_item in spine_items {
        if !archive.exists(&spine_item.path) {
            continue;
        }

        let bytes = archive.read_required(&spine_item.path, "EPUB 缺少正文文件。")?;
        let content = match load_xml(&bytes, &spine_item.path) {
            Ok(document) => extract_content(&document, archive, manifest, &spine_item.path),
            Err(_) => {
                // 容错处理少量不严格符合 XML 的 EPUB 正文。
                let text = extract_fallback_text(&bytes);
                let mut content = ContentDocument::default();
                if !text.trim().is_empty() {
                    content.blocks.push(NovelBlock::new(
                        BlockKind::Paragraph,
                        vec![NovelInline::text(clean_text(&text), false, false, false)],
                    ));
                }
                content
            }
        };

        let matching_toc: Vec<&TocEntry> = toc
            .iter()
            .filter(|entry| entry.file_path.eq_ignore_ascii_case(&spine_item.path))
            .collect();
        if matching_toc.is_empty() {
            add_chapter(
                &mut chapters,
                &get_content_title(&content, &spine_item.path),
                content.blocks,
                0,
            );
            continue;
        }

        let mut ranged_toc: Vec<TocRange> = matching_toc
            .iter()
            .map(|entry| TocRange {
                entry: (*entry).clone(),
                start: find_toc_start(&content, entry),
            })
            .collect();
        ranged_toc.sort_by(|left, right| {
            // 常见多级目录会让父级和子级指向同一文件，保留更具体的子级链接。
            left.start
                .cmp(&right.start)
                .then_with(|| right.entry.depth.cmp(&left.entry.depth))
        });
        let mut unique_ranges: Vec<TocRange> = Vec::new();
        for range in ranged_toc {
            if unique_ranges
                .last()
                .map(|last| last.start != range.start)
                .unwrap_or(true)
            {
                unique_ranges.push(range);
            }
        }
        let ranged_toc = unique_ranges;

        if ranged_toc[0].start > 0 {
            add_chapter(
                &mut chapters,
                "开篇",
                slice_blocks(&content.blocks, 0, ranged_toc[0].start),
                0,
            );
        }
        for (i, current) in ranged_toc.iter().enumerate() {
            let mut end = content.blocks.len();
            for next in ranged_toc.iter().skip(i + 1) {
                if next.start > current.start {
                    end = next.start;
                    break;
                }
            }
            let title = if current.entry.label.trim().is_empty() {
                get_content_title(&content, &spine_item.path)
            } else {
                current.entry.label.clone()
            };
            add_chapter(
                &mut chapters,
                &title,
                slice_blocks(&content.blocks, current.start, end),
                current.entry.depth,
            );
        }
    }
    Ok(chapters)
}

fn add_chapter(chapters: &mut Vec<NovelChapter>, title: &str, blocks: Vec<NovelBlock>, depth: i32) {
    let mut text = String::new();
    for block in &blocks {
        let plain = block.get_plain_text();
        if !plain.is_empty() {
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&plain);
        }
    }
    let title = if title.trim().is_empty() {
        "未命名章节".to_owned()
    } else {
        title.to_owned()
    };
    chapters.push(NovelChapter::rich(title, text, blocks, depth.max(0)));
}

fn slice_blocks(blocks: &[NovelBlock], start: usize, end: usize) -> Vec<NovelBlock> {
    let safe_start = start.min(blocks.len());
    let safe_end = end.max(safe_start).min(blocks.len());
    blocks[safe_start..safe_end].to_vec()
}

fn find_toc_start(content: &ContentDocument, entry: &TocEntry) -> usize {
    if entry.fragment.is_empty() {
        return 0;
    }
    let Some(order) = content
        .anchors
        .iter()
        .find(|(anchor, _)| anchor == &entry.fragment)
        .map(|(_, order)| *order)
    else {
        return 0;
    };
    for (index, source_block) in content.source_blocks.iter().enumerate() {
        if source_block.end_order >= order {
            return index;
        }
    }
    0
}

fn get_content_title(content: &ContentDocument, file_path: &str) -> String {
    for source_block in &content.source_blocks {
        if source_block.block.kind == BlockKind::Heading {
            let title = clean_text(&source_block.block.get_plain_text());
            if !title.is_empty() {
                return title;
            }
        }
    }
    let name = Path::new(file_path)
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    if name.is_empty() {
        "未命名章节".to_owned()
    } else {
        name
    }
}

fn extract_content(
    document: &DomNode,
    archive: &mut BookArchive,
    manifest: &[ManifestItem],
    document_path: &str,
) -> ContentDocument {
    let Some(body) = document.find_first_descendant("body") else {
        return ContentDocument::default();
    };

    let mut anchors = Vec::new();
    collect_anchors(body, &mut anchors);

    let mut source_blocks: Vec<SourceBlock> = Vec::new();
    {
        let mut context = ExtractContext {
            archive,
            manifest,
            document_path,
            list_depth: 0,
            quote_depth: 0,
        };
        extract_container(body, &mut context, &mut source_blocks);
    }
    let blocks = source_blocks.iter().map(|source| source.block.clone()).collect();
    ContentDocument {
        blocks,
        source_blocks,
        anchors,
    }
}

fn collect_anchors(node: &DomNode, anchors: &mut Vec<(String, usize)>) {
    if node.is_element() {
        let id = node.attr("id").filter(|value| !value.is_empty());
        let anchor = id.or_else(|| node.attr("name").filter(|value| !value.is_empty()));
        if let Some(anchor) = anchor {
            anchors.push((anchor.to_owned(), node.order));
        }
        for child in node.children_elements() {
            collect_anchors(child, anchors);
        }
    }
}

struct ExtractContext<'a> {
    archive: &'a mut BookArchive,
    manifest: &'a [ManifestItem],
    document_path: &'a str,
    list_depth: i32,
    quote_depth: i32,
}

fn extract_container(
    container: &DomNode,
    context: &mut ExtractContext<'_>,
    output: &mut Vec<SourceBlock>,
) {
    // 连续的行内节点合并为段落，遇到块级节点时先冲刷当前段落。
    let mut pending: Vec<&DomNode> = Vec::new();
    for child in container.children() {
        if child.is_text() {
            pending.push(child);
            continue;
        }
        let Some(name) = child.name() else {
            continue;
        };
        if is_ignored_element(name) {
            continue;
        }
        if is_block_element(name) || is_image_element(name) {
            flush_inline_nodes(&mut pending, context, output);
            extract_block_element(child, context, output);
        } else {
            pending.push(child);
        }
    }
    flush_inline_nodes(&mut pending, context, output);
}

fn flush_inline_nodes(
    nodes: &mut Vec<&DomNode>,
    context: &mut ExtractContext<'_>,
    output: &mut Vec<SourceBlock>,
) {
    if nodes.is_empty() {
        return;
    }

    let mut inlines: Vec<NovelInline> = Vec::new();
    for node in nodes.iter() {
        if let Some(name) = node.name() {
            if is_image_element(name) {
                if let Some(image) = read_image_element(node, context) {
                    inlines.push(NovelInline::image(Arc::new(image)));
                }
                continue;
            }
            collect_inlines(node, false, false, false, false, context, &mut inlines);
        } else if let Some(text) = node.text() {
            append_text(&mut inlines, text, false, false, false, false);
        }
    }
    remove_empty_inlines(&mut inlines);
    if !inlines.is_empty() {
        let end_order = nodes.last().map(|node| node.last_order).unwrap_or(0);
        let kind = if context.quote_depth > 0 {
            BlockKind::Quote
        } else {
            BlockKind::Paragraph
        };
        output.push(SourceBlock {
            block: NovelBlock::new(kind, inlines),
            end_order,
        });
    }
    nodes.clear();
}

fn extract_block_element(
    element: &DomNode,
    context: &mut ExtractContext<'_>,
    output: &mut Vec<SourceBlock>,
) {
    let name = element.name().unwrap_or_default();
    if is_image_element(name) {
        if let Some(image) = read_image_element(element, context) {
            add_source_block(
                output,
                NovelBlock::new(
                    BlockKind::Paragraph,
                    vec![NovelInline::image(Arc::new(image))],
                ),
                element,
            );
        }
        return;
    }

    if name == "hr" {
        add_source_block(output, NovelBlock::new(BlockKind::Rule, Vec::new()), element);
        return;
    }

    if name == "svg" {
        if let Some(image_element) = element.find_first_descendant("image") {
            if let Some(image) = read_image_element(image_element, context) {
                add_source_block(
                    output,
                    NovelBlock::new(
                        BlockKind::Paragraph,
                        vec![NovelInline::image(Arc::new(image))],
                    ),
                    element,
                );
            }
        }
        return;
    }

    if has_nested_block_elements(element) && name != "pre" {
        let is_quote = name == "blockquote";
        let is_list = name == "ul" || name == "ol";
        if is_quote {
            context.quote_depth += 1;
        }
        if is_list {
            context.list_depth += 1;
        }
        extract_container(element, context, output);
        if is_list {
            context.list_depth -= 1;
        }
        if is_quote {
            context.quote_depth -= 1;
        }
        return;
    }

    let mut inlines: Vec<NovelInline> = Vec::new();
    let preserve_whitespace = name == "pre";
    collect_inlines(
        element,
        false,
        false,
        false,
        preserve_whitespace,
        context,
        &mut inlines,
    );
    remove_empty_inlines(&mut inlines);
    if inlines.is_empty() {
        return;
    }

    let mut kind = BlockKind::Paragraph;
    let mut heading_level = 0;
    let name_bytes = name.as_bytes();
    if name_bytes.len() == 2 && name_bytes[0] == b'h' && (b'1'..=b'6').contains(&name_bytes[1]) {
        kind = BlockKind::Heading;
        heading_level = (name_bytes[1] - b'0') as i32;
    } else if name == "li" {
        kind = BlockKind::ListItem;
        inlines.insert(0, NovelInline::text("• ", false, false, false));
    } else if name == "blockquote" || context.quote_depth > 0 {
        kind = BlockKind::Quote;
    }

    let mut block = NovelBlock::new(kind, inlines);
    block.level = if kind == BlockKind::Heading {
        heading_level
    } else {
        context.list_depth
    };
    apply_alignment(element, &mut block);
    add_source_block(output, block, element);
}

fn collect_inlines(
    node: &DomNode,
    bold: bool,
    italic: bool,
    underline: bool,
    preserve_whitespace: bool,
    context: &mut ExtractContext<'_>,
    output: &mut Vec<NovelInline>,
) {
    if let Some(text) = node.text() {
        append_text(output, text, bold, italic, underline, preserve_whitespace);
        return;
    }
    let Some(name) = node.name() else {
        return;
    };
    if is_ignored_element(name) {
        return;
    }
    if name == "br" {
        output.push(NovelInline::line_break());
        return;
    }
    if is_image_element(name) {
        if let Some(image) = read_image_element(node, context) {
            output.push(NovelInline::image(Arc::new(image)));
        }
        return;
    }
    if name == "svg" {
        if let Some(image_element) = node.find_first_descendant("image") {
            if let Some(image) = read_image_element(image_element, context) {
                output.push(NovelInline::image(Arc::new(image)));
            }
        }
        return;
    }

    let style = node.attr("style");
    let next_bold = bold
        || is_bold_element(name)
        || style_contains(style, "font-weight", "bold")
        || style_contains(style, "font-weight", "700")
        || style_contains(style, "font-weight", "800")
        || style_contains(style, "font-weight", "900");
    let next_italic =
        italic || is_italic_element(name) || style_contains(style, "font-style", "italic");
    let next_underline = underline
        || is_underline_element(name)
        || style_contains(style, "text-decoration", "underline");
    let next_preserve = preserve_whitespace
        || name == "pre"
        || style_contains(style, "white-space", "pre");

    for child in node.children() {
        collect_inlines(
            child,
            next_bold,
            next_italic,
            next_underline,
            next_preserve,
            context,
            output,
        );
    }
}

fn append_text(
    output: &mut Vec<NovelInline>,
    raw_text: &str,
    bold: bool,
    italic: bool,
    underline: bool,
    preserve_whitespace: bool,
) {
    if raw_text.is_empty() {
        return;
    }
    let normalized = raw_text.replace("\r\n", "\n").replace('\r', "\n");
    let mut text = if preserve_whitespace {
        normalized
    } else {
        let collapsed = INLINE_SPACES.replace_all(&normalized, " ");
        LINE_SPACES.replace_all(&collapsed, "\n").into_owned()
    };
    if text.is_empty() {
        return;
    }
    if !preserve_whitespace
        && text.chars().next().map(|ch| ch.is_whitespace()).unwrap_or(false)
        && ends_with_whitespace(output)
    {
        text = text.trim_start().to_owned();
    }
    if !text.is_empty() {
        output.push(NovelInline::text(text, bold, italic, underline));
    }
}

fn ends_with_whitespace(inlines: &[NovelInline]) -> bool {
    let Some(last) = inlines.last() else {
        return true;
    };
    if last.kind != InlineKind::Text || last.text.is_empty() {
        return true;
    }
    last.text
        .chars()
        .last()
        .map(|ch| ch.is_whitespace())
        .unwrap_or(true)
}

fn remove_empty_inlines(inlines: &mut Vec<NovelInline>) {
    let mut index = inlines.len();
    while index > 0 {
        index -= 1;
        if inlines[index].kind != InlineKind::Text {
            continue;
        }
        if index == 0 {
            inlines[index].text = inlines[index].text.trim_start().to_owned();
        }
        if index == inlines.len() - 1 {
            inlines[index].text = inlines[index].text.trim_end().to_owned();
        }
        if inlines[index].text.is_empty() {
            inlines.remove(index);
        }
    }
}

fn read_image_element(element: &DomNode, context: &mut ExtractContext<'_>) -> Option<NovelImage> {
    let source = element
        .attr("src")
        .filter(|value| !value.is_empty())
        .or_else(|| {
            element
                .attr_with_namespace("href", Some(XLINK_NAMESPACE))
                .filter(|value| !value.is_empty())
        })
        .or_else(|| element.attr("href").filter(|value| !value.is_empty()))
        .or_else(|| element.attr("data").filter(|value| !value.is_empty()))?;

    let path = resolve_path(context.document_path, source);
    let data = context.archive.try_read(&path)?;
    let media_type = find_media_type(context.manifest, &path)
        .or_else(|| guess_image_media_type(&path).map(str::to_owned));
    if media_type
        .as_deref()
        .map(|value| value.eq_ignore_ascii_case("image/svg+xml"))
        .unwrap_or(false)
    {
        return None;
    }
    let alt = element.attr("alt").map(str::to_owned);
    Some(NovelImage {
        data,
        media_type,
        alt_text: alt,
    })
}

fn add_source_block(output: &mut Vec<SourceBlock>, block: NovelBlock, element: &DomNode) {
    output.push(SourceBlock {
        block,
        end_order: element.last_order,
    });
}

fn has_nested_block_elements(element: &DomNode) -> bool {
    element.children_elements().any(|child| {
        child
            .name()
            .map(|name| is_block_element(name) || is_image_element(name))
            .unwrap_or(false)
    })
}

fn is_block_element(name: &str) -> bool {
    matches!(
        name,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "body"
            | "caption"
            | "center"
            | "dd"
            | "div"
            | "dl"
            | "dt"
            | "figcaption"
            | "figure"
            | "footer"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "header"
            | "hr"
            | "li"
            | "main"
            | "nav"
            | "ol"
            | "p"
            | "pre"
            | "section"
            | "table"
            | "tbody"
            | "td"
            | "tfoot"
            | "th"
            | "thead"
            | "tr"
            | "ul"
    )
}

fn is_image_element(name: &str) -> bool {
    name.eq_ignore_ascii_case("img") || name.eq_ignore_ascii_case("image")
}

fn is_ignored_element(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "script" | "style" | "noscript" | "head" | "nav" | "audio" | "video"
    )
}

fn is_bold_element(name: &str) -> bool {
    name.eq_ignore_ascii_case("b") || name.eq_ignore_ascii_case("strong")
}

fn is_italic_element(name: &str) -> bool {
    name.eq_ignore_ascii_case("i") || name.eq_ignore_ascii_case("em")
}

fn is_underline_element(name: &str) -> bool {
    name.eq_ignore_ascii_case("u") || name.eq_ignore_ascii_case("ins")
}

fn style_contains(style: Option<&str>, property: &str, value: &str) -> bool {
    let Some(style) = style.filter(|style| !style.is_empty()) else {
        return false;
    };
    for declaration in style.split(';') {
        let Some(colon) = declaration.find(':') else {
            continue;
        };
        if colon == 0 {
            continue;
        }
        let name = declaration[..colon].trim();
        let content = declaration[colon + 1..].trim();
        if name.eq_ignore_ascii_case(property)
            && content.to_ascii_lowercase().contains(&value.to_ascii_lowercase())
        {
            return true;
        }
    }
    false
}

fn get_style_value(style: Option<&str>, property: &str) -> Option<String> {
    let style = style.filter(|style| !style.is_empty())?;
    for declaration in style.split(';') {
        let Some(colon) = declaration.find(':') else {
            continue;
        };
        if colon == 0 {
            continue;
        }
        if declaration[..colon].trim().eq_ignore_ascii_case(property) {
            return Some(declaration[colon + 1..].trim().to_owned());
        }
    }
    None
}

fn apply_alignment(element: &DomNode, block: &mut NovelBlock) {
    let mut alignment = element
        .attr("align")
        .map(str::to_owned)
        .filter(|value| !value.is_empty());
    if alignment.is_none() {
        alignment = get_style_value(element.attr("style"), "text-align").filter(|value| !value.is_empty());
    }
    if alignment.is_none() && element.name() == Some("center") {
        alignment = Some("center".to_owned());
    }
    let Some(alignment) = alignment else {
        return;
    };
    if alignment.eq_ignore_ascii_case("center") {
        block.alignment = TextAlignment::Center;
    } else if alignment.eq_ignore_ascii_case("right") || alignment.eq_ignore_ascii_case("end") {
        block.alignment = TextAlignment::Right;
    } else if alignment.eq_ignore_ascii_case("justify") {
        block.alignment = TextAlignment::Justify;
    } else if alignment.eq_ignore_ascii_case("left") || alignment.eq_ignore_ascii_case("start") {
        block.alignment = TextAlignment::Left;
    }
}

fn find_media_type(manifest: &[ManifestItem], path: &str) -> Option<String> {
    manifest
        .iter()
        .find(|item| item.path.eq_ignore_ascii_case(path))
        .map(|item| item.media_type.clone())
        .filter(|value| !value.is_empty())
}

fn guess_image_media_type(path: &str) -> Option<&'static str> {
    match path_extension(path).to_ascii_lowercase().as_str() {
        ".jpg" | ".jpeg" => Some("image/jpeg"),
        ".png" => Some("image/png"),
        ".gif" => Some("image/gif"),
        ".bmp" => Some("image/bmp"),
        ".webp" => Some("image/webp"),
        ".svg" => Some("image/svg+xml"),
        _ => None,
    }
}

fn is_content_item(item: &ManifestItem) -> bool {
    if item.media_type.eq_ignore_ascii_case("application/xhtml+xml")
        || item.media_type.eq_ignore_ascii_case("text/html")
    {
        return true;
    }
    let extension = path_extension(&item.path);
    extension.eq_ignore_ascii_case(".xhtml")
        || extension.eq_ignore_ascii_case(".html")
        || extension.eq_ignore_ascii_case(".htm")
}

// ---------------------------------------------------------------------------
// 路径与文本工具
// ---------------------------------------------------------------------------

fn resolve_path(base_file: &str, href: &str) -> String {
    if href.trim().is_empty() {
        return normalize_archive_path(base_file);
    }

    let mut clean = href.trim().to_owned();
    if let Some(fragment) = clean.find('#') {
        clean.truncate(fragment);
    }
    if let Some(query) = clean.find('?') {
        clean.truncate(query);
    }
    if clean.is_empty() {
        return normalize_archive_path(base_file);
    }

    if let Ok(decoded) = percent_encoding::percent_decode_str(&clean).decode_utf8() {
        clean = decoded.into_owned();
    }

    let mut directory = get_directory(base_file);
    if clean.starts_with('/') {
        directory = String::new();
        clean = clean.trim_start_matches('/').to_owned();
    }
    normalize_archive_path(&combine_path(&directory, &clean))
}

fn split_href(href: &str) -> (String, String) {
    let (mut file_part, fragment) = match href.find('#') {
        Some(hash) => (href[..hash].to_owned(), href[hash + 1..].to_owned()),
        None => (href.to_owned(), String::new()),
    };
    if let Some(query) = file_part.find('?') {
        file_part.truncate(query);
    }
    let fragment = percent_encoding::percent_decode_str(&fragment)
        .decode_utf8()
        .map(|value| value.into_owned())
        .unwrap_or(fragment);
    (file_part, fragment)
}

fn normalize_archive_path(path: &str) -> String {
    let clean = path.replace('\\', "/");
    let mut parts: Vec<&str> = Vec::new();
    for part in clean.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            parts.pop();
            continue;
        }
        parts.push(part);
    }
    parts.join("/")
}

fn combine_path(directory: &str, path: &str) -> String {
    if directory.is_empty() {
        path.to_owned()
    } else {
        format!("{directory}/{path}")
    }
}

fn get_directory(path: &str) -> String {
    let normalized = normalize_archive_path(path);
    match normalized.rfind('/') {
        Some(slash) => normalized[..slash].to_owned(),
        None => String::new(),
    }
}

fn path_extension(path: &str) -> String {
    let file_name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    match file_name.rfind('.') {
        Some(dot) if dot > 0 => file_name[dot..].to_owned(),
        _ => String::new(),
    }
}

fn contains_token(value: Option<&str>, token: &str) -> bool {
    let Some(value) = value.filter(|value| !value.is_empty()) else {
        return false;
    };
    value
        .split([' ', '\t', '\r', '\n'])
        .filter(|part| !part.is_empty())
        .any(|part| part.eq_ignore_ascii_case(token))
}

fn clean_text(text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    ALL_WHITESPACE.replace_all(text, " ").trim().to_owned()
}
