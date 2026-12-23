# 屏幕取词翻译（Screen Translate）

一个用 Rust 编写的 Windows 屏幕取词翻译小工具：按全局快捷键冻结屏幕，用 Windows OCR 识别屏幕上的英文，单击单词查词（音标 / 词形变化 / 派生词 / 释义 / 发音），拖选句子整句翻译并展示句子结构。

## 功能特性

- **全局快捷键取词**：默认 `Alt+Q`，可在面板中点击「重新录制」自定义组合键。
- **屏幕冻结 + OCR 识别**：基于 Windows 自带 OCR（`Windows.Media.Ocr`，英文识别），先放大截图再识别以提高小字命中率。
- **荧光笔高亮**：取词层鼠标悬停单词时以荧光黄高亮，不再是生硬的蓝框。
- **单击查词**：单词卡片展示英式 / 美式音标（可点击播放发音）、主要词性及中文释义，并包含：
  - 词形变化（过去式、过去分词、现在分词、第三人称单数、复数等）；
  - 派生词 / 同根词、词根词源、近义词、词组搭配。
- **拖选整句翻译**：按住左键拖动框选句子，松开后显示整句中文翻译，可一键复制。
- **句子结构分析**：整句翻译下方展示五种基本句型（主谓、主谓宾、主谓双宾、主谓宾补、主系表）及对应成分（主语 / 谓语 / 宾语 / 间接宾语 / 直接宾语 / 宾语补足语 / 表语 / 状语），并列句按分句展示，句首 / 句尾状语从句单独标注。
- **查词结果内单词可点击跳转**：单词卡片、句子原文、句子结构成分中的英文单词均可点击，直接跳转到该单词的释义。
- **手动查词**：面板提供搜索框，输入英文单词、短语或句子后按 `Enter` 或点击「查询」；支持「清空」按钮一键清除，支持在搜索框内右键直接粘贴（自动替换原有内容，类似 Windows 终端）。
- **桌面悬浮球**：桌面常驻圆形悬浮球，可拖动；点击后在悬浮球旁边弹出贴附式长方形搜索框，直接输入即可查词（不触发截屏取词）。
- **视频自动暂停**：观看视频时按 `Alt+Q` 取词，通过 Windows 系统媒体传输控件（SMTC）自动暂停正在播放的视频，退出取词后恢复播放，并且不抢占前台窗口。
- **收藏夹**：取词卡片与手动查词结果均可点「☆ 收藏」；面板底部可展开收藏夹、删除条目，并导出为 CSV（UTF-8 带 BOM，可用 Excel 直接打开）。
- **窗口贴靠**：窗口可自由缩放，像记事本一样拖到屏幕左 / 右边缘贴靠半屏。
- **轻量原生界面**：基于 `eframe`（egui），单个 exe，无需运行时。

## 使用方法

1. 运行 `屏幕取词翻译.exe`（或 `cargo run --release` 启动）。
2. 按 `Alt+Q`（或点击桌面悬浮球旁边的搜索框进入手动查词），屏幕冻结并识别当前画面中的英文。
3. 鼠标悬停单词会高亮：
   - **单击单词** → 弹出单词卡片（音标、词性、释义、英 / 美发音、词形变化、派生词、词根、近义词、词组搭配）；
   - **按住左键拖动** → 框选句子，松开后显示整句中文翻译与句子结构。
4. **右键或 `Esc`** 退出取词层。
5. 面板搜索框可直接手动查词，无需进入取词层。

## 快捷键

| 操作 | 说明 |
| --- | --- |
| `Alt+Q` | 进入取词层（默认，可自定义） |
| `Esc` / 鼠标右键 | 退出取词层 |
| `Enter` | 提交手动查词 |
| 搜索框内右键 | 用剪贴板内容替换搜索框文字 |

## 数据与配置位置

- 配置：`%APPDATA%\ScreenTranslate\config.json`（快捷键、OCR 缩放倍数、悬浮球显隐等）
- 悬浮球位置：`%APPDATA%\ScreenTranslate\floater_pos.txt`
- 收藏数据：`%APPDATA%\ScreenTranslate\favorites.json`
- 收藏导出：`文档\屏幕取词翻译收藏.csv`

## 构建（Windows）

环境要求：Windows 10 1903+ / Windows 11，已安装英文 OCR 语言包；Rust 工具链（stable）。

```powershell
# 安装 Rust 后，在项目目录执行
cargo build --release
# 产物位于 target\release\screen-translate.exe

# 可选：写入应用图标和文件版本信息（不依赖 rc.exe / windres）
pwsh scripts\stamp-resources.ps1 -ExePath target\release\screen-translate.exe
```

> 说明：本工具依赖 Windows 系统 OCR，需要在「设置 → 时间和语言 → 语言和区域」中安装英文（English）语言包；否则会提示当前系统不支持英文 OCR。
> `assets/icon.ico` 由 `scripts/make-icon.ps1` 生成，可自行替换；`scripts/stamp-resources.ps1` 会把图标和版本资源直接写入 PE 文件。

## 依赖与接口说明

- 界面：`eframe` 0.31（glow）
- 全局快捷键：`global-hotkey` 0.6
- OCR：`windows` crate（`Windows.Media.Ocr`）
- 媒体暂停 / 恢复：`windows` crate（`Windows.Media.Control`，SMTC）
- 单词查询 / 音标 / 发音：有道词典 `dict.youdao.com`（英式 `type=1` / 美式 `type=2`）
- 整句翻译：MyMemory 免费翻译接口 `api.mymemory.translated.net`
- JSON 序列化：`serde` / `serde_json`

查词与翻译需要联网，发音通过 Windows MCI 播放下载的 MP3。

## 目录结构

```
src/
  main.rs       界面与主流程（面板、取词覆盖层、结果卡片、悬浮搜索框、收藏夹区域）
  capture.rs    屏幕截取（GDI）
  ocr.rs        Windows OCR 封装与多词 token 拆分
  translate.rs  单词查询、整句翻译、词形变化 / 派生词 / 近义词 / 词组搭配
  sentence.rs   句子结构分析（五种基本句型与成分）
  clipboard.rs  读取 Windows 剪贴板（右键粘贴）
  audio.rs      发音播放（MCI）
  media.rs      视频自动暂停 / 恢复（SMTC）
  floater.rs    桌面悬浮球（Win32 原生窗口）
  hotkey.rs     全局快捷键
  config.rs     配置读写
  favorites.rs  收藏夹与 CSV 导出
assets/
  icon.ico      应用图标（由 scripts/make-icon.ps1 生成）
scripts/
  make-icon.ps1         生成多尺寸图标
  stamp-resources.ps1   向 exe 写入图标与版本信息
```

## 免责声明

本项目仅用于个人学习与日常英语阅读辅助，词典释义与翻译结果来自第三方公开接口，仅供参考；句子结构由本地规则启发式分析，复杂句可能存在误差。