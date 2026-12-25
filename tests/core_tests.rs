//! 核心逻辑集成测试：移植原 `tests/CoreTests.cs` 的全部用例，并补充编码与容错场景。

use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use inkveil::book::{BlockKind, InlineKind, NovelBook, TextAlignment};
use inkveil::settings::ReaderSettings;

static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

struct TempEpub {
    path: PathBuf,
}

impl TempEpub {
    fn path(&self) -> String {
        self.path.to_string_lossy().into_owned()
    }
}

impl Drop for TempEpub {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn create_temporary_epub(entries: Vec<(&str, Vec<u8>)>) -> TempEpub {
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut cursor);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (name, data) in entries {
            writer.start_file(name, options).expect("写入 ZIP 条目");
            writer.write_all(&data).expect("写入 ZIP 内容");
        }
        writer.finish().expect("完成 ZIP");
    }
    let id = NEXT_TEMP_ID.fetch_add(1, Ordering::SeqCst);
    let path = std::env::temp_dir().join(format!(
        "inkveil-{}-{}.epub",
        std::process::id(),
        id
    ));
    std::fs::write(&path, cursor.into_inner()).expect("写入临时 EPUB");
    TempEpub { path }
}

fn text_entry(text: &str) -> Vec<u8> {
    text.as_bytes().to_vec()
}

#[test]
fn chapter_parsing() {
    let text = "这是卷首内容。\n\n第一章 雨夜\n\n雨落在旧城的屋檐上。\n\n他翻开了那本书。\n\n第二章 灯火\n\n灯火从长街尽头亮起。";
    let book = NovelBook::parse_text(text, "测试小说", "test.txt");
    assert_eq!(book.chapters.len(), 3, "应识别卷首与两个章节");
    assert_eq!(book.chapters[0].title, "开篇");
    assert_eq!(book.chapters[1].title, "第一章 雨夜");
    assert!(book.chapters[1].text.contains("旧城的屋檐"));
    assert_eq!(book.chapters[2].title, "第二章 灯火");
}

#[test]
fn book_without_headings() {
    let book = NovelBook::parse_text("只有一段正文。\n第二行。", "短篇", "short.txt");
    assert_eq!(book.chapters.len(), 1, "无章节标题时应为单章");
    assert_eq!(book.chapters[0].title, "短篇");
    assert!(book.chapters[0].text.contains("第二行"));
}

#[test]
fn utf8_bom_decoding() {
    let payload = "第一章 春风\n正文".as_bytes();
    let mut data = vec![0xEF, 0xBB, 0xBF];
    data.extend_from_slice(payload);
    assert_eq!(NovelBook::decode_text(&data), "第一章 春风\n正文");
}

#[test]
fn gb18030_decoding() {
    let (data, _, _) = encoding_rs::GB18030.encode("第一章 旧梦\n风从北方来。");
    assert_eq!(NovelBook::decode_text(&data), "第一章 旧梦\n风从北方来。");
}

#[test]
fn utf16_and_utf32_decoding() {
    let text = "第一章 风\n正文";

    // encoding_rs 的 UTF-16 编码器会自行输出 BOM，这里手工按 UTF-16 码元编码，
    // 以便精确构造带/不带 BOM 的测试数据。
    let mut le = Vec::new();
    for unit in text.encode_utf16() {
        le.extend_from_slice(&unit.to_le_bytes());
    }
    let mut with_bom = vec![0xFF, 0xFE];
    with_bom.extend_from_slice(&le);
    assert_eq!(NovelBook::decode_text(&with_bom), text);

    let mut be = Vec::new();
    for unit in text.encode_utf16() {
        be.extend_from_slice(&unit.to_be_bytes());
    }
    let mut with_bom = vec![0xFE, 0xFF];
    with_bom.extend_from_slice(&be);
    assert_eq!(NovelBook::decode_text(&with_bom), text);

    // 无 BOM 的 UTF-16 依赖开头字节的零字节模式判断，因此用换行开头测试。
    let prefixed = format!("\n{text}");
    let mut no_bom_le = Vec::new();
    let mut no_bom_be = Vec::new();
    for unit in prefixed.encode_utf16() {
        no_bom_le.extend_from_slice(&unit.to_le_bytes());
        no_bom_be.extend_from_slice(&unit.to_be_bytes());
    }
    assert_eq!(NovelBook::decode_text(&no_bom_le), prefixed);
    assert_eq!(NovelBook::decode_text(&no_bom_be), prefixed);

    let mut utf32_le = vec![0xFF, 0xFE, 0x00, 0x00];
    for ch in text.chars() {
        utf32_le.extend_from_slice(&(ch as u32).to_le_bytes());
    }
    assert_eq!(NovelBook::decode_text(&utf32_le), text);

    let mut utf32_be = vec![0x00, 0x00, 0xFE, 0xFF];
    for ch in text.chars() {
        utf32_be.extend_from_slice(&(ch as u32).to_be_bytes());
    }
    assert_eq!(NovelBook::decode_text(&utf32_be), text);
}

#[test]
fn epub3_parsing() {
    let epub = create_temporary_epub(vec![
        ("mimetype", text_entry("application/epub+zip")),
        (
            "META-INF/container.xml",
            text_entry(
                r#"<?xml version="1.0" encoding="utf-8"?>
<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
<rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#,
            ),
        ),
        (
            "OEBPS/content.opf",
            text_entry(
                r#"<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>测试 EPUB</dc:title></metadata>
<manifest>
<item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
<item id="c1" href="text/ch1.xhtml" media-type="application/xhtml+xml"/>
<item id="c2" href="text/ch2.xhtml" media-type="application/xhtml+xml"/>
<item id="pic" href="images/pic.png" media-type="image/png"/>
</manifest><spine><itemref idref="c1"/><itemref idref="c2"/></spine></package>"#,
            ),
        ),
        (
            "OEBPS/nav.xhtml",
            text_entry(
                r#"<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops"><body>
<nav epub:type="toc"><ol>
<li><a href="text/ch1.xhtml#start">第一章 雨</a></li>
<li><a href="text/ch2.xhtml">第二章 灯</a></li>
</ol></nav></body></html>"#,
            ),
        ),
        (
            "OEBPS/text/ch1.xhtml",
            text_entry(
                r#"<html xmlns="http://www.w3.org/1999/xhtml"><body>
<h1 id="start">第一章 雨</h1>
<p>雨落在<strong>旧城</strong>，也落在<em>屋檐</em>上。</p>
<img src="../images/pic.png" alt="雨夜插图"/>
</body></html>"#,
            ),
        ),
        (
            "OEBPS/text/ch2.xhtml",
            text_entry(
                r#"<html xmlns="http://www.w3.org/1999/xhtml"><body>
<h2>第二章 灯</h2><p style="text-align: center">灯亮了&nbsp;很久。</p>
</body></html>"#,
            ),
        ),
        (
            "OEBPS/images/pic.png",
            vec![
                0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
                0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x04, 0x00, 0x00,
                0x00, 0xB5, 0x1C, 0x0C, 0x02, 0x00, 0x00, 0x00, 0x0B, 0x49, 0x44, 0x41, 0x54, 0x78,
                0xDA, 0x63, 0x64, 0xF8, 0x0F, 0x00, 0x01, 0x05, 0x01, 0x01, 0x27, 0x18, 0xE3, 0x66,
                0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
            ],
        ),
    ]);

    let book = NovelBook::load(&epub.path()).expect("读取 EPUB3");
    assert_eq!(book.title, "测试 EPUB");
    assert_eq!(book.chapters.len(), 2, "EPUB 目录章节数量");
    assert_eq!(book.chapters[0].title, "第一章 雨");
    assert!(book.chapters[0].text.contains("旧城"));

    let mut found_image = false;
    let mut found_bold = false;
    let mut found_italic = false;
    for block in &book.chapters[0].blocks {
        for inline in &block.inlines {
            found_image |= inline.kind == InlineKind::Image;
            found_bold |= inline.bold;
            found_italic |= inline.italic;
        }
    }
    assert!(found_image, "EPUB 内嵌图片");
    assert!(found_bold, "EPUB 粗体保留");
    assert!(found_italic, "EPUB 斜体保留");
    assert_eq!(
        book.chapters[1].blocks[1].alignment,
        TextAlignment::Center,
        "EPUB 居中排版"
    );
    assert!(book.chapters[1].text.contains("灯亮了 很久"));
}

#[test]
fn epub2_ncx_parsing_and_encoding() {
    let chapter_markup = "<?xml version=\"1.0\" encoding=\"gb18030\"?>\
<html xmlns=\"http://www.w3.org/1999/xhtml\"><body>\
<h1 id=\"one\">第一卷</h1><p>山雨欲来。</p>\
<h1 id=\"two\">第一章</h1><p>旧梦重逢。</p>\
</body></html>";
    let (chapter_bytes, _, _) = encoding_rs::GB18030.encode(chapter_markup);
    let epub = create_temporary_epub(vec![
        ("mimetype", text_entry("application/epub+zip")),
        (
            "META-INF/container.xml",
            text_entry(
                r#"<?xml version="1.0" encoding="utf-8"?>
<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
<rootfiles><rootfile full-path="OPS/book.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#,
            ),
        ),
        (
            "OPS/book.opf",
            text_entry(
                r#"<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="2.0">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>NCX 小说</dc:title></metadata><manifest>
<item id="ncx" href="toc.ncx" media-type="application/x-dtbncx+xml"/>
<item id="main" href="main.xhtml" media-type="application/xhtml+xml"/>
</manifest><spine toc="ncx"><itemref idref="main"/></spine></package>"#,
            ),
        ),
        (
            "OPS/toc.ncx",
            text_entry(
                r#"<?xml version="1.0" encoding="utf-8"?>
<ncx xmlns="http://www.daisy.org/z3986/2005/ncx/"><navMap>
<navPoint id="p1"><navLabel><text>第一卷</text></navLabel><content src="main.xhtml#one"/>
<navPoint id="p2"><navLabel><text>第一章</text></navLabel><content src="main.xhtml#two"/></navPoint>
</navPoint></navMap></ncx>"#,
            ),
        ),
        ("OPS/main.xhtml", chapter_bytes.to_vec()),
    ]);

    let book = NovelBook::load(&epub.path()).expect("读取 EPUB2");
    assert_eq!(book.chapters.len(), 2, "EPUB2 NCX 章节拆分");
    assert_eq!(book.chapters[0].title, "第一卷");
    assert_eq!(book.chapters[0].toc_depth, 0);
    assert_eq!(book.chapters[1].title, "第一章");
    assert_eq!(book.chapters[1].toc_depth, 1);
    assert!(book.chapters[1].text.contains("旧梦重逢"));
}

#[test]
fn epub_nested_nav_preserves_depth() {
    let epub = create_temporary_epub(vec![
        (
            "META-INF/container.xml",
            text_entry(
                r#"<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="book.opf"/></rootfiles></container>"#,
            ),
        ),
        (
            "book.opf",
            text_entry(
                r#"<package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>层级测试</dc:title></metadata><manifest><item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/><item id="c" href="c.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="c"/></spine></package>"#,
            ),
        ),
        (
            "nav.xhtml",
            text_entry(
                r#"<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops"><body><nav epub:type="toc"><ol><li><a href="c.xhtml">卷一</a><ol><li><a href="c.xhtml#s2">第一章</a><ol><li><a href="c.xhtml#s3">第一节</a></li></ol></li></ol></li></ol></nav></body></html>"#,
            ),
        ),
        (
            "c.xhtml",
            text_entry(
                r#"<html xmlns="http://www.w3.org/1999/xhtml"><body><h1>卷一</h1><p>卷首。</p><h2 id="s2">第一章</h2><p>正文。</p><h3 id="s3">第一节</h3><p>细节。</p></body></html>"#,
            ),
        ),
    ]);
    let book = NovelBook::load(&epub.path()).expect("读取层级目录");
    let depths: Vec<i32> = book.chapters.iter().map(|chapter| chapter.toc_depth).collect();
    assert_eq!(depths, vec![0, 1, 2]);
    assert_eq!(book.chapters[0].title, "卷一");
    assert_eq!(book.chapters[1].title, "第一章");
    assert_eq!(book.chapters[2].title, "第一节");
    assert!(book.chapters[2].text.contains("细节"));
}

#[test]
fn epub_malformed_xhtml_falls_back_to_text() {
    let epub = create_temporary_epub(vec![
        (
            "META-INF/container.xml",
            text_entry(
                r#"<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="book.opf"/></rootfiles></container>"#,
            ),
        ),
        (
            "book.opf",
            text_entry(
                r#"<package xmlns="http://www.idpf.org/2007/opf" version="2.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>容错测试</dc:title></metadata><manifest><item id="c" href="c.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="c"/></spine></package>"#,
            ),
        ),
        (
            "c.xhtml",
            text_entry(
                r#"<html><head><style>p{color:red}</style></head><body><h1>标题</h1><p>坏掉的<b>正文</p><script>evil()</script><p>第二段</p></body></html>"#,
            ),
        ),
    ]);
    let book = NovelBook::load(&epub.path()).expect("读取不严格 XHTML");
    assert_eq!(book.chapters.len(), 1);
    // 回退路径没有富文本块，与原版一致：标题取正文文件名而不是 OPF 书名。
    assert_eq!(book.chapters[0].title, "c");
    assert_eq!(book.title, "容错测试");
    assert!(book.chapters[0].text.contains("坏掉的正文"));
    assert!(book.chapters[0].text.contains("第二段"));
    assert!(!book.chapters[0].text.contains("color:red"));
    assert!(!book.chapters[0].text.contains("evil()"));
    assert!(matches!(book.chapters[0].blocks[0].kind, BlockKind::Paragraph));
}

#[test]
fn reader_settings_round_trip() {
    let mut settings = ReaderSettings::default();
    settings.last_book_path = Some(r"C:\Books\长夜.txt".to_owned());
    settings.font_family_name = "正文测试字体".to_owned();
    settings.interface_font_family_name = "界面测试字体".to_owned();
    settings.chapter_index = 12;
    settings.chapter_scroll_ratio = 0.375;

    let json = serde_json::to_string(&settings).expect("序列化设置");
    let restored: ReaderSettings = serde_json::from_str(&json).expect("反序列化设置");
    assert_eq!(
        restored.last_book_path.as_deref(),
        Some(r"C:\Books\长夜.txt"),
        "阅读文件持久化"
    );
    assert_eq!(restored.font_family_name, "正文测试字体", "正文字体持久化");
    assert_eq!(
        restored.interface_font_family_name, "界面测试字体",
        "界面字体独立持久化"
    );
    assert_eq!(restored.chapter_index, 12, "章节进度持久化");
    assert_eq!(restored.chapter_scroll_ratio, 0.375, "章节内进度持久化");
}

#[test]
fn md_files_are_parsed_as_plain_text() {
    let id = NEXT_TEMP_ID.fetch_add(1, Ordering::SeqCst);
    let path = std::env::temp_dir().join(format!("inkveil-{}-{}.md", std::process::id(), id));
    std::fs::write(&path, "# 标题\n\n第一章 起风\n\n正文内容").expect("写入 Markdown");
    let book = NovelBook::load(path.to_string_lossy().as_ref()).expect("读取 Markdown");
    let _ = std::fs::remove_file(Path::new(&path));
    assert_eq!(book.title, path.file_stem().unwrap().to_string_lossy());
    assert_eq!(book.chapters.len(), 2);
    assert_eq!(book.chapters[0].title, "开篇");
    assert_eq!(book.chapters[1].title, "第一章 起风");
}
