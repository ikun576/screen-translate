//! 收藏夹：保存收藏的单词，支持导出 CSV（Excel 可直接打开）。

use crate::translate::WordResult;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Serialize, Deserialize)]
pub struct FavoriteWord {
    pub word: String,
    #[serde(default)]
    pub uk_phone: Option<String>,
    #[serde(default)]
    pub us_phone: Option<String>,
    #[serde(default)]
    pub lines: Vec<String>,
    #[serde(default)]
    pub translation: Option<String>,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub added_at: String,
}

pub struct Favorites {
    pub items: Vec<FavoriteWord>,
    path: PathBuf,
}

impl Favorites {
    pub fn load() -> Self {
        let path = Self::path();
        let items = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str::<Vec<FavoriteWord>>(&s).ok())
            .unwrap_or_default();
        Self { items, path }
    }

    pub fn path() -> PathBuf {
        let base = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        base.join("ScreenTranslate").join("favorites.json")
    }

    fn save(&self) {
        if let Some(dir) = self.path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(s) = serde_json::to_string_pretty(&self.items) {
            let _ = std::fs::write(&self.path, s);
        }
    }

    pub fn contains(&self, word: &str) -> bool {
        let key = word.trim();
        self.items.iter().any(|f| f.word.eq_ignore_ascii_case(key))
    }

    /// 收藏 / 取消收藏。返回 true 表示切换后为已收藏状态。
    pub fn toggle(&mut self, wr: &WordResult) -> bool {
        let key = wr.word.trim();
        if key.is_empty() {
            return false;
        }
        if let Some(pos) = self
            .items
            .iter()
            .position(|f| f.word.eq_ignore_ascii_case(key))
        {
            self.items.remove(pos);
            self.save();
            false
        } else {
            self.items.insert(
                0,
                FavoriteWord {
                    word: key.to_string(),
                    uk_phone: wr.uk_phone.clone(),
                    us_phone: wr.us_phone.clone(),
                    lines: wr.lines.clone(),
                    translation: wr.translation.clone(),
                    source: wr.source.clone(),
                    added_at: now_local_string(),
                },
            );
            self.save();
            true
        }
    }

    pub fn remove(&mut self, word: &str) {
        let key = word.trim();
        let before = self.items.len();
        self.items.retain(|f| !f.word.eq_ignore_ascii_case(key));
        if self.items.len() != before {
            self.save();
        }
    }

    /// 导出为 CSV（UTF-8 带 BOM），保存到「文档」目录，返回文件路径。
    pub fn export_csv(&self) -> Result<PathBuf, String> {
        if self.items.is_empty() {
            return Err("收藏夹还是空的，先收藏一些单词再导出".to_string());
        }
        let dir = documents_dir();
        std::fs::create_dir_all(&dir).map_err(|e| format!("创建导出目录失败：{e}"))?;
        let path = dir.join("屏幕取词翻译收藏.csv");
        let mut out = String::new();
        out.push('\u{FEFF}');
        out.push_str("序号,单词,英式音标,美式音标,词性及释义,翻译,来源,收藏时间\r\n");
        for (i, f) in self.items.iter().enumerate() {
            let cols = [
                (i + 1).to_string(),
                f.word.clone(),
                f.uk_phone.clone().unwrap_or_default(),
                f.us_phone.clone().unwrap_or_default(),
                f.lines.join("\n"),
                f.translation.clone().unwrap_or_default(),
                f.source.clone(),
                f.added_at.clone(),
            ];
            let line: Vec<String> = cols.iter().map(|c| csv_escape(c)).collect();
            out.push_str(&line.join(","));
            out.push_str("\r\n");
        }
        std::fs::write(&path, out.as_bytes()).map_err(|e| format!("写入导出文件失败：{e}"))?;
        Ok(path)
    }
}

fn csv_escape(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

fn documents_dir() -> PathBuf {
    if let Some(home) = std::env::var_os("USERPROFILE") {
        let docs = PathBuf::from(home).join("Documents");
        if docs.is_dir() {
            return docs;
        }
    }
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(std::env::temp_dir)
}

#[repr(C)]
struct WinSystemTime {
    year: u16,
    month: u16,
    day_of_week: u16,
    day: u16,
    hour: u16,
    minute: u16,
    second: u16,
    milliseconds: u16,
}

#[link(name = "kernel32")]
extern "system" {
    fn GetLocalTime(lp_system_time: *mut WinSystemTime);
}

pub fn now_local_string() -> String {
    let mut t = WinSystemTime {
        year: 0,
        month: 0,
        day_of_week: 0,
        day: 0,
        hour: 0,
        minute: 0,
        second: 0,
        milliseconds: 0,
    };
    unsafe { GetLocalTime(&mut t) };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        t.year, t.month, t.day, t.hour, t.minute
    )
}