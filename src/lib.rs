//! 墨隐 Inkveil 的核心库：书籍模型、TXT/EPUB 解析与设置持久化。
//! 界面与 Windows 平台交互位于二进制目标（`main.rs`、`app.rs`、`platform.rs` 等）。

pub mod book;
pub mod epub;
pub mod settings;
