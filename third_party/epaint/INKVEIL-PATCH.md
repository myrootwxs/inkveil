# Inkveil 对 epaint 0.38.1 的本地补丁

本目录来自 crates.io 上 `epaint` 0.38.1 的发布源码，仅用于修复墨隐阅读区首行缩进在
对齐/两端对齐时丢失的问题。上游许可证为 `MIT OR Apache-2.0`，原文保留在同目录的
`LICENSE-MIT` 与 `LICENSE-APACHE`。

## 问题

原版 WPF 用 `Paragraph.TextIndent = fontSize * 2` 实现正文首行缩进。epaint 的
`LayoutSection::leading_space` 与之对应：排版阶段它会被计入首行字形位置或
`PlacedRow.pos.x`，换行时也正确占用首行宽度。

但是布局末尾的 `halign_and_justify_row`（`src/text/text_layout.rs`）在计算对齐时，
从首个非空白字形重新起算并把 `placed_row.pos.x` 重置为左对齐的 `0.0`，于是缩进被
裁掉；两端对齐时首行还会被直接拉伸到整个 `wrap_width`。表现就是截图里标题和每个
段落的首行都顶格、只有 `<br/>` 换行后的行看起来正常。单纯换成全角空格占位也会被这段
逻辑当作空白裁掉，因此不能靠正文里加空格解决。

## 本地改动

仅修改 `src/text/text_layout.rs` 中的 `fn halign_and_justify_row`：

- 把对齐前首行可见内容相对原点的位置记为 `leading_indent`（`placed_row.pos.x + original_min_x`）。
- 两端对齐时，目标宽度改为 `wrap_width - leading_indent`，只拉伸缩进之后的有效区域。
- 左对齐以 `leading_indent` 为起点；居中与右对齐把缩进计入整个行盒宽度，再计算行盒位置。
- 其余字形拉伸、空格分配、像素取整、行尺寸与后续行换行规则均未改动（仍全部使用上游实现）。

根目录 `Cargo.toml` 通过以下配置使整个依赖图使用该副本：

```toml
[patch.crates-io]
epaint = { path = "third_party/epaint" }
```

## 验证

`src/reader_view.rs` 的单元测试
`first_row_indent_survives_justification_and_wrapping` 与
`short_indented_paragraph_keeps_indent_on_its_only_row` 会在未打补丁的 epaint 上失败：
它们断言两端对齐的换行首行从 40px 开始且右边界到达 240px、第二行回到 0px，并覆盖只有
一行但 `justify = true` 的短段落。界面层再用示例 TXT 与富文本 EPUB 截图核对。

## 升级上游时

升级 `eframe` / `egui` / `epaint` 时须同步将同版本的上游源码替换到本目录并重新应用上述
最小改动。如果新版本已正确处理 `leading_space`，可以删除本目录和 `Cargo.toml` 中的
`[patch.crates-io]`，再运行全部测试并检查首行缩进截图。
