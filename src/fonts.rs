//! 系统字体枚举与 egui 字体族注册。
//!
//! egui 的 `FontFamily::Name` 用来把「界面字体 / 界面粗体 / 正文字体 / 正文粗体」
//! 注册为独立字体族，从而支持与原版相同的独立界面字体与正文字体设置。

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui::{FontData, FontDefinitions, FontFamily, FontId};
use fontdb::{Database, Family, Query, Source, Weight};

const DEFAULT_FAMILY: &str = "Microsoft YaHei UI";
const UI_KEY: &str = "inkveil-ui";
const UI_BOLD_KEY: &str = "inkveil-ui-bold";
const BODY_KEY: &str = "inkveil-body";
const BODY_BOLD_KEY: &str = "inkveil-body-bold";
const FALLBACK_KEY: &str = "inkveil-fallback";

#[derive(Clone)]
struct LoadedFont {
    bytes: Arc<Vec<u8>>,
    index: u32,
}

pub fn ui_family() -> FontFamily {
    FontFamily::Name("inkveil-ui".into())
}

pub fn ui_bold_family() -> FontFamily {
    FontFamily::Name("inkveil-ui-bold".into())
}

pub fn body_family() -> FontFamily {
    FontFamily::Name("inkveil-body".into())
}

pub fn body_bold_family() -> FontFamily {
    FontFamily::Name("inkveil-body-bold".into())
}

pub fn ui_font(size: f32) -> FontId {
    FontId::new(size, ui_family())
}

pub fn ui_bold_font(size: f32) -> FontId {
    FontId::new(size, ui_bold_family())
}

pub fn body_font(size: f32) -> FontId {
    FontId::new(size, body_family())
}

pub fn body_bold_font(size: f32) -> FontId {
    FontId::new(size, body_bold_family())
}

/// 系统字体数据库与已加载字体缓存。
pub struct FontBook {
    db: Option<Database>,
    families: Vec<String>,
    cache: HashMap<(String, bool), Option<LoadedFont>>,
}

impl Default for FontBook {
    fn default() -> Self {
        Self::new()
    }
}

impl FontBook {
    pub fn new() -> Self {
        Self {
            db: None,
            families: Vec::new(),
            cache: HashMap::new(),
        }
    }

    /// 延迟加载系统字体列表（首次打开设置面板或解析字体时调用）。
    pub fn ensure_loaded(&mut self) {
        if self.db.is_some() {
            return;
        }
        let mut db = Database::new();
        db.load_system_fonts();

        let mut names: Vec<String> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for face in db.faces() {
            let Some((name, _)) = face.families.first() else {
                continue;
            };
            let name = name.trim();
            if name.is_empty() {
                continue;
            }
            let key = name.to_lowercase();
            if seen.insert(key) {
                names.push(name.to_owned());
            }
        }
        // 保证默认字体名存在（即使系统字体数据库未按预期报告）。
        for extra in [DEFAULT_FAMILY, "Microsoft YaHei"] {
            if seen.insert(extra.to_lowercase()) {
                names.push(extra.to_owned());
            }
        }
        names.sort_by(|left, right| {
            left.to_lowercase()
                .cmp(&right.to_lowercase())
                .then_with(|| left.cmp(right))
        });

        self.families = names;
        self.db = Some(db);
    }

    pub fn families(&self) -> &[String] {
        &self.families
    }

    fn resolve(&mut self, family: &str, bold: bool) -> Option<LoadedFont> {
        self.ensure_loaded();
        let key = (family.to_ascii_lowercase(), bold);
        if let Some(cached) = self.cache.get(&key) {
            return cached.clone();
        }

        let mut loaded: Option<LoadedFont> = None;
        if let Some(db) = &self.db {
            let families = [Family::Name(family)];
            let query = Query {
                families: &families,
                weight: if bold { Weight::BOLD } else { Weight::NORMAL },
                stretch: fontdb::Stretch::Normal,
                style: fontdb::Style::Normal,
            };
            let id = db.query(&query).or_else(|| {
                db.query(&Query {
                    weight: Weight::NORMAL,
                    style: fontdb::Style::Normal,
                    ..query
                })
            });
            if let Some(id) = id {
                if let Some(face) = db.face(id) {
                    let bytes = match &face.source {
                        Source::File(path) | Source::SharedFile(path, _) => fs::read(path).ok(),
                        Source::Binary(data) => {
                            Some(data.as_ref().as_ref().to_vec())
                        }
                    };
                    if let Some(bytes) = bytes {
                        loaded = Some(LoadedFont {
                            bytes: Arc::new(bytes),
                            index: face.index,
                        });
                    }
                }
            }
        }

        if loaded.is_none() {
            loaded = load_known_windows_font(family, bold);
        }
        self.cache.insert(key, loaded.clone());
        loaded
    }

    /// 依据当前设置构建 egui 字体定义。
    pub fn build_definitions(&mut self, body_family_name: &str, ui_family_name: &str) -> FontDefinitions {
        let mut fonts = FontDefinitions::default();

        let default_ui = self.resolve(DEFAULT_FAMILY, false);
        let ui_regular = self.resolve(ui_family_name, false).or_else(|| default_ui.clone());
        let ui_bold = self.resolve(ui_family_name, true).or_else(|| ui_regular.clone());
        let body_regular = self
            .resolve(body_family_name, false)
            .or_else(|| default_ui.clone());
        let body_bold = self
            .resolve(body_family_name, true)
            .or_else(|| body_regular.clone());
        let fallback = default_ui.or_else(|| body_regular.clone());

        add_font(&mut fonts, UI_KEY, ui_regular);
        add_font(&mut fonts, UI_BOLD_KEY, ui_bold);
        add_font(&mut fonts, BODY_KEY, body_regular);
        add_font(&mut fonts, BODY_BOLD_KEY, body_bold);
        add_font(&mut fonts, FALLBACK_KEY, fallback);

        let default_proportional: Vec<String> = fonts
            .families
            .get(&FontFamily::Proportional)
            .cloned()
            .unwrap_or_default();
        let symbols: Vec<String> = default_proportional
            .into_iter()
            .filter(|key| fonts.font_data.contains_key(key))
            .collect();

        let build = |primary: &[&str], fonts: &FontDefinitions| -> Vec<String> {
            let mut list: Vec<String> = Vec::new();
            for key in primary {
                if fonts.font_data.contains_key(*key) && !list.iter().any(|item| item == key) {
                    list.push((*key).to_owned());
                }
            }
            for key in &symbols {
                if !list.contains(key) {
                    list.push(key.clone());
                }
            }
            list
        };

        let ui_chain = build(&[UI_KEY, FALLBACK_KEY, UI_BOLD_KEY], &fonts);
        let ui_bold_chain = build(&[UI_BOLD_KEY, UI_KEY, FALLBACK_KEY], &fonts);
        let body_chain = build(&[BODY_KEY, FALLBACK_KEY, BODY_BOLD_KEY], &fonts);
        let body_bold_chain = build(&[BODY_BOLD_KEY, BODY_KEY, FALLBACK_KEY], &fonts);

        fonts
            .families
            .insert(FontFamily::Proportional, ui_chain.clone());
        fonts.families.insert(ui_family(), ui_chain);
        fonts.families.insert(ui_bold_family(), ui_bold_chain);
        fonts.families.insert(body_family(), body_chain);
        fonts.families.insert(body_bold_family(), body_bold_chain);
        fonts
    }
}

fn add_font(fonts: &mut FontDefinitions, key: &str, loaded: Option<LoadedFont>) {
    let Some(loaded) = loaded else {
        return;
    };
    let mut data = FontData::from_owned((*loaded.bytes).clone());
    data.index = loaded.index;
    fonts.font_data.insert(key.to_owned(), Arc::new(data));
}

/// 字体数据库未命中时的兜底：直接读取 Windows 自带的微软雅黑字体文件。
fn load_known_windows_font(family: &str, bold: bool) -> Option<LoadedFont> {
    let fonts_dir = std::env::var_os("WINDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
        .join("Fonts");
    let candidates: &[(&str, u32)] = if family.eq_ignore_ascii_case("Microsoft YaHei UI") {
        if bold {
            &[("msyhbd.ttc", 1), ("msyhbd.ttf", 0), ("msyh.ttc", 1)]
        } else {
            &[("msyh.ttc", 1), ("msyh.ttf", 0)]
        }
    } else if family.eq_ignore_ascii_case("Microsoft YaHei") {
        if bold {
            &[("msyhbd.ttc", 0), ("msyhbd.ttf", 0), ("msyh.ttc", 0)]
        } else {
            &[("msyh.ttc", 0), ("msyh.ttf", 0)]
        }
    } else {
        return None;
    };
    for (file_name, index) in candidates {
        if let Ok(bytes) = fs::read(fonts_dir.join(file_name)) {
            return Some(LoadedFont {
                bytes: Arc::new(bytes),
                index: *index,
            });
        }
    }
    None
}
