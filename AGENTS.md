# 墨隐 Inkveil 开发指南

## 项目定位

墨隐是一个只面向 Windows 10/11 的原生透明小说阅读器。当前实现是 Rust 重写版：界面使用 `eframe` / `egui` 0.38.1 与 `wgpu`，平台交互直接调用 Win32。目标是保持原 WPF 版的能力与排版行为一致；界面已精简为章节与显示设置统一收进右上角 `···` 面板，并支持按章节名搜索；自动隐藏只在鼠标离开窗口时触发，不因切换程序隐身。阅读设置文件 `%APPDATA%\Inkveil\settings.json` 与原版双向兼容（PascalCase 字段）。

[`legacy/csharp`](legacy/csharp) 是原 C# / WPF 实现，只作为行为对照与历史参考，不参与当前构建、测试和发布。下面提到的源码、测试与命令均指仓库根目录的 Rust 工程。处理历史代码时另见 `@legacy/csharp/AGENTS.md`（其中构建命令仅适用于旧工程）。

## 目录与职责

- `src/lib.rs`：核心库入口，暴露 `book`、`epub`、`settings`。
- `src/book.rs`：统一书籍模型、TXT 章节与编码识别、文本规范化、章节标题搜索。
- `src/epub.rs`：EPUB 2/3 ZIP/OPF/NCX/Nav 解析、富文本与内嵌图片、非严格 XML 回退。
- `src/settings.rs`：设置默认值、归一化、兼容读写；路径遵循 `%APPDATA%\Inkveil\settings.json`。
- `src/main.rs`：启动参数、窗口几何、图标、eframe 启动；`app.rs`：主界面与交互状态机；`reader_view.rs`：富文本排版、滚动、选词；`fonts.rs`：系统字体；`platform.rs`：Win32；`theme.rs`：配色与透明度。
- `tests/core_tests.rs`：原版核心用例及补充的集成测试。UI / 平台的 `#[cfg(test)]` 单元测试随各自模块放置。
- `third_party/epaint`：带首行缩进补丁的 epaint 0.38.1，说明见 `third_party/epaint/INKVEIL-PATCH.md`。
- `assets/`、`samples/`、`build.rs`、`build.ps1`、`.github/workflows/build.yml`：资源、示例、构建与 CI。

## 构建与测试

前置条件：Windows，Rust 1.95+ 稳定工具链（随附 epaint 使用 edition 2024），已生成并提交 `Cargo.lock`。本机验证环境是 Rust 1.100.1 的 `x86_64-pc-windows-gnu`；MSVC 工具链同样受支持。

```powershell
cargo check --all-targets --locked
cargo test --locked
cargo build --release --locked
.\build.ps1 -Test
```

- `build.ps1` 以 release 配置编译，`-Test` 时运行全部测试，成功后输出 `dist\Inkveil.exe`。
- 发布配置为 `opt-level = 3`、thin LTO、单代码生成单元与 strip；不要改回依赖运行时的发布方式。
- `build.ps1` 必须保存为 **UTF-8 with BOM**（Windows PowerShell 5.1 正确读取中文所必需）。Rust 源码与 Markdown 使用 UTF-8（无 BOM）。
- 不要提交 `target/`、`dist/`、旧 C# 的 `bin/`、`obj/` 或本机测试设置。

## 编码约定

- 标识符用英文；注释、文档与提交说明用中文。缩进 4 空格，尽量保持语句简洁；若工具链带 rustfmt，可运行 `cargo fmt`（本机手工工具链未附带组件）。
- 核心逻辑放在库模块，界面与平台代码留在二进制模块。新增行为先加到相应的纯函数或核心 API，再写针对性测试。
- 原版行为是规格来源：调整排版、快捷键、颜色、透明度、节流保存、显隐或点击穿透时，先核对 `legacy/csharp/src/MainWindow.cs`、`NovelBook.cs`、`EpubBookLoader.cs`、`ReaderSettings.cs`、`NativeMethods.cs` 的对应实现。精简界面、章节搜索与不因切换程序隐身是本项目新增设计。WPF 的 `Math.Round(double)` 是银行家舍入，对应 Rust `round_ties_even()`，不要随手改成 `.round()`。
- 设置必须继续使用原版 PascalCase JSON 字段与默认值（默认自动隐藏开启、窗口置顶、背景全透明、字号 21、浅色文字）；缺失或损坏时回退默认值，保存失败静默。
- 排版数值集中在 `reader_view.rs` 与 `theme.rs`（页面边距 18/10/26/34、正文行高 1.82、首行缩进 2em、标题 1.28 倍等）。不要用“可见全角空格”模拟缩进，对齐器会把行首空白裁掉；使用 `leading_space` 并保留本地 epaint 补丁。
- 全局滚轮依赖 `WH_MOUSE_LL`，回调只做状态判断与入队，绘制线程在 `handle_wheel` 消费。不要把阻塞工作放进钩子回调；打开文件对话框或弹层交互期间要屏蔽钩子。
- 只有用户明确要求时才提交、推送或改动定时任务；通常只在工作树交付并报告测试结果。

## 测试与界面验证

- 核心测试在 `cargo test` 中必须全绿。当前共 32 个：核心库 8、界面/平台单元测试 13、集成测试 11（其中 `reader_view` 的缩进测试依赖本地 epaint 补丁）。
- 修改解析、编码、设置结构或容错时，在 `tests/core_tests.rs` 增加回归用例；修改颜色/透明度、选区、滚动、窗口边界或启动参数时，在对应模块补充不依赖真实桌面的纯逻辑测试。
- 手工验证界面时务必使用隔离的设置目录，避免覆盖真实用户偏好并清理自己启动的进程。例如启动前在测试进程环境设置 `APPDATA` 指向 `%TEMP%` 下的专用目录；不要动真实的 `%APPDATA%\Inkveil`。
- 建议手工核对：示例 TXT 的首行缩进与两端对齐；富文本 EPUB 的标题、居中/右对齐、粗斜体下划线、换行、引用竖线、列表、分隔线、内嵌图片与滚动；右上角章节/设置面板的页签、滑块、字体下拉、章节搜索、主题、置顶、自动隐藏与点击外部关闭；快捷键；选词高亮与 `Ctrl+C`；实际滚轮与 `Ctrl+滚轮`；自动隐藏后的 `WS_EX_TRANSPARENT`、移回显现；切换程序不隐身、仅鼠标离开时隐藏；最小化恢复、右下角缩放与退出保存；无书空态与紧凑宽度布局。
- CI 使用 `windows-latest` 安装稳定 Rust 后运行 `.\build.ps1 -Test` 并上传 `dist/Inkveil.exe`。

## 上游与许可

- 主项目为 MIT。随附 epaint 为 MIT OR Apache-2.0，许可证与修改说明必须随源码保留。
- 升级 egui / eframe / epaint 时同步替换 `third_party/epaint/src` 与 `Cargo.toml`，重新核对 `INKVEIL-PATCH.md` 并运行全部测试与缩进截图检查。
