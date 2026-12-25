# 墨隐 Inkveil

一个原生、轻量的 Windows TXT / EPUB 小说阅读器，现已完整重写为 Rust。窗口没有实体背景，只显示文字；鼠标进入窗口时文字显现，鼠标离开窗口后整个窗口隐入桌面，隐藏时允许鼠标点击穿透。切换程序不会让窗口隐身。

原 WPF / C# 实现保存在 [`legacy/csharp`](legacy/csharp)，仅作行为对照与历史参考；当前应用、构建脚本、测试与 CI 全部使用 Rust。

## 截图

> 截图中的深色底仅为演示效果；默认背景为全透明，只显示文字。

| 阅读界面 | 章节 · 搜索章节名 |
| --- | --- |
| ![阅读界面](docs/screenshot-reading.png) | ![搜索章节](docs/screenshot-search.png) |

| 章节 · 目录 | 设置 |
| --- | --- |
| ![章节目录](docs/screenshot-chapters.png) | ![设置面板](docs/screenshot-settings.png) |

## 特性

- **悬停显示**：鼠标进入即淡入，鼠标离开窗口后完全透明；切换程序时保持可见，不遮挡桌面。
- **点击穿透**：窗口隐藏后不会拦截下方程序的鼠标操作。
- **简洁界面**：章节列表、字号与显示设置统一收进右上角 `···` 面板；顶栏仅保留品牌、文件名与窗口按钮，底栏只保留阅读进度。
- **章节搜索**：`···` 面板的章节页可按章节名即时筛选，支持空格分隔的多关键词匹配。
- **透明背景**：背景和文字不透明度可分别调节，默认背景全透明、文字完全不透明。
- **系统字体**：正文字体与界面字体可分别选择 Windows 中安装的全部字体。
- **原生 Rust**：使用 `eframe` / `egui` 与 `wgpu` 渲染，发布为单个 `Inkveil.exe`，不需要 .NET 运行时或浏览器内核。
- **TXT / EPUB 阅读**：支持拖入文件、章节识别、章节搜索与跳转、字号调整，重启后自动打开上次小说并恢复章节与阅读位置。
- **EPUB 2/3**：读取 NCX 或 EPUB3 导航目录，保留目录层级、语义排版、粗体/斜体/下划线、引用、列表、分隔线与内嵌图片。
- **编码兼容**：自动识别 UTF-8、UTF-16、UTF-32、GB18030/GBK，并遵循 EPUB 文档的编码声明。
- **整窗滚动**：鼠标位于窗口任意位置（右上角面板与字体下拉除外）均可使用滚轮阅读。
- **透明滚动指示**：只显示细窄进度滑块，不出现白色滚动条轨道。
- **选词复制**：在正文中拖动选中文字，按 `Ctrl+C` 复制纯文本，跨段自动以换行连接。

## 使用

1. 运行 `dist\Inkveil.exe` 启动。
2. 将 TXT、MD 或 EPUB 小说拖入窗口，或按 `Ctrl+O` 选择文件，也可以把小说路径作为启动参数；空态也可直接点击打开。
3. 点击右上角 `···` 打开章节与设置面板：
   - **章节**：搜索章节名、浏览目录、跳转到上一章或下一章。
   - **设置**：调整字号、背景/文字不透明度、正文字体、界面字体与窗口行为，或打开其他小说、退出程序。
4. 鼠标移出窗口后自动隐身；切换程序不会触发隐身，鼠标移回窗口区域即可重新显示。
5. 拖动窗口右下角的手柄可调整大小，拖动顶部空白区域可移动窗口。

系统要求：Windows 10/11 x64。发布版是独立可执行文件，无需安装 .NET Framework 或其它运行时。

## 快捷键

| 快捷键 | 功能 |
| --- | --- |
| `Ctrl+O` | 打开小说 |
| `Alt+←` / `Alt+→` | 上一章 / 下一章 |
| `Ctrl++` / `Ctrl+-` | 调整字号 |
| `Ctrl+滚轮` | 调整字号 |
| `滚轮` | 在窗口任意位置滚动正文 |
| `Ctrl+T` | 切换浅色文字 / 深色文字 |
| `Ctrl+P` | 切换窗口置顶 |
| `Ctrl+H` | 切换“鼠标离开窗口时隐藏” |
| `Ctrl+C` | 复制选中的正文 |
| `Esc` | 关闭章节/设置面板、字体下拉 |

阅读设置保存在 `%APPDATA%\Inkveil\settings.json`，字段格式与原版兼容（PascalCase），升级后可以直接沿用原有偏好。

## 构建

需要 Rust 1.95 或更高版本的稳定工具链（已在 Rust 1.100.1 验证），Windows 目标使用 MSVC 或 GNU 工具链均可。首次构建需要联网下载 `Cargo.lock` 中锁定的 crate。

```powershell
.\build.ps1 -Test
```

脚本会以 release 配置编译、运行全部测试，并把可执行文件复制到 `dist\Inkveil.exe`。只构建不测试可省略 `-Test`。

也可以直接使用 Cargo：

```powershell
cargo test --locked
cargo build --release --locked
cargo run --release --locked -- "samples\雨巷书店.txt"
```

`Cargo.toml` 的 release 配置启用了 `opt-level = 3`、thin LTO、单代码生成单元与符号剥离。

### 关于 `third_party/epaint`

项目在 [`third_party/epaint`](third_party/epaint) 随源码附带了一份上游 `epaint 0.38.1`（MIT OR Apache-2.0）。本项目仅做一处最小修复：上游在两端对齐或非左对齐时会裁掉 `LayoutSection::leading_space`，导致首行不缩进；补丁让缩进作为行盒的一部分保留，并只对剩余宽度进行对齐/拉伸。通过 `[patch.crates-io]` 生效，修复说明与具体改动见 [`third_party/epaint/INKVEIL-PATCH.md`](third_party/epaint/INKVEIL-PATCH.md)。

## 测试

```powershell
cargo test --locked
```

- `src/book.rs`、`src/settings.rs`、`tests/core_tests.rs`：TXT 章节与编码识别、章节标题搜索、EPUB 2/3 目录/富文本/图片解析、设置兼容与持久化。
- `src/theme.rs`：与原版一致的配色、透明度钳制及银行家舍入。
- `src/reader_view.rs`：首行缩进与换行排版、选区复制、滚动比例、图片等比缩放。
- `src/platform.rs`：窗口矩形命中规则。
- `src/main.rs`：启动参数与多显示器窗口边界恢复。

当前共 32 个自动化测试：核心库 8 个、界面/平台纯逻辑 13 个、集成测试 11 个。

## 项目结构

```text
src/
  lib.rs             核心库入口（book / epub / settings）
  book.rs            统一书籍模型、TXT 解析、编码识别与章节标题搜索
  epub.rs            EPUB 2/3 解析与容错
  settings.rs        settings.json 兼容读写与默认值
  main.rs            Windows 入口、窗口几何、图标
  app.rs             egui 主界面、右上角章节/设置面板与交互状态机
  reader_view.rs     富文本排版、滚动、选词复制
  fonts.rs           系统字体枚举与加载
  platform.rs        Win32 显隐、穿透、全局滚轮钩子等
  theme.rs           配色与透明度工具
tests/core_tests.rs  核心逻辑集成测试
third_party/epaint   带首行缩进补丁的上游 epaint 0.38.1
assets/              应用图标与清单
docs/                README 展示截图
samples/             示例小说
legacy/csharp/       原 WPF / C# 实现（历史参考）
build.ps1            Rust 构建与测试脚本
build.rs             嵌入 Windows 图标、清单与版本资源
Cargo.toml           包清单与 release 配置
```

## 开源协议

本项目使用 [MIT License](LICENSE) 完全开源。随附的 `epaint` 遵循其自身的 MIT OR Apache-2.0 双许可。
