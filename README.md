# 屏幕取词翻译（Screen Translate）

一个用 Rust 编写的 Windows 屏幕取词翻译小工具：按全局快捷键冻结屏幕，用 Windows OCR 识别屏幕上的英文，单击单词查词（音标 / 词性 / 释义 / 发音），拖选句子整句翻译。

## 功能特性

- **全局快捷键取词**：默认 `Alt+Q`，可在面板中点击「重新录制」自定义组合键。
- **屏幕冻结 + OCR 识别**：基于 Windows 自带 OCR（`Windows.Media.Ocr`，英文识别），先放大截图再识别以提高小字命中率。
- **荧光笔高亮**：取词层鼠标悬停单词时以荧光黄高亮，不再是生硬的蓝框。
- **单击查词**：单词卡片展示英式 / 美式音标（可点击播放发音）、词性及中文释义。
- **拖选整句翻译**：按住左键拖动框选句子，松开后显示整句中文翻译，可一键复制。
- **手动查词**：面板提供搜索框，输入英文单词、短语或句子后按 `Enter` 或点击「查询」。
- **收藏夹**：取词卡片与手动查词结果均可点「☆ 收藏」；面板底部可展开收藏夹、删除条目，并导出为 CSV（UTF-8 带 BOM，可用 Excel 直接打开）。
- **窗口贴靠**：窗口可自由缩放，像记事本一样拖到屏幕左 / 右边缘贴靠半屏。
- **轻量原生界面**：基于 `eframe`（egui），单个 exe，无需运行时。

## 使用方法

1. 运行 `屏幕取词翻译.exe`（或 `cargo run --release` 启动）。
2. 按 `Alt+Q`，屏幕冻结并识别当前画面中的英文。
3. 鼠标悬停单词会高亮：
   - **单击单词** → 弹出单词卡片（音标、词性、释义、英 / 美发音）；
   - **按住左键拖动** → 框选句子，松开后显示整句中文翻译。
4. **右键或 `Esc`** 退出取词层。
5. 面板搜索框可直接手动查词，无需进入取词层。

## 快捷键

| 操作 | 说明 |
| --- | --- |
| `Alt+Q` | 进入取词层（默认，可自定义） |
| `Esc` / 鼠标右键 | 退出取词层 |
| `Enter` | 提交手动查词 |

## 数据与配置位置

- 配置：`%APPDATA%\ScreenTranslate\config.json`（快捷键、OCR 缩放倍数等）
- 收藏数据：`%APPDATA%\ScreenTranslate\favorites.json`
- 收藏导出：`文档\屏幕取词翻译收藏.csv`

## 构建（Windows）

环境要求：Windows 10 1903+ / Windows 11，已安装英文 OCR 语言包；Rust 工具链（stable）。

```powershell
# 安装 Rust 后，在项目目录执行
cargo build --release
# 产物位于 target\release\screen-translate.exe
```

> 说明：本工具依赖 Windows 系统 OCR，需要在「设置 → 时间和语言 → 语言和区域」中安装英文（English）语言包；否则会提示当前系统不支持英文 OCR。

## 依赖与接口说明

- 界面：`eframe` 0.31（glow）
- 全局快捷键：`global-hotkey` 0.6
- OCR：`windows` crate（`Windows.Media.Ocr`）
- 单词查询 / 音标 / 发音：有道词典 `dict.youdao.com`（英式 `type=1` / 美式 `type=2`）
- 整句翻译：MyMemory 免费翻译接口 `api.mymemory.translated.net`
- JSON 序列化：`serde` / `serde_json`

查词与翻译需要联网，发音通过 Windows MCI 播放下载的 MP3。

## 目录结构

```
src/
  main.rs       界面与主流程（面板、取词覆盖层、结果卡片、收藏夹区域）
  capture.rs    屏幕截取（GDI）
  ocr.rs        Windows OCR 封装与多词 token 拆分
  translate.rs  单词查询与整句翻译
  audio.rs      发音播放（MCI）
  hotkey.rs     全局快捷键
  config.rs     配置读写
  favorites.rs  收藏夹与 CSV 导出
```

## 免责声明

本项目仅用于个人学习与日常英语阅读辅助，词典释义与翻译结果来自第三方公开接口，仅供参考。