use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Config {
    /// 快捷键字符串，例如 "Alt+Q"、"Ctrl+Shift+D"
    #[serde(default = "default_hotkey")]
    pub hotkey: String,
    /// OCR 前将截图放大的倍数（1.0 表示不放大）
    #[serde(default = "default_ocr_scale")]
    pub ocr_scale: f32,
    /// 是否显示桌面悬浮球（点击即可启动屏幕取词）
    #[serde(default = "default_floater_visible")]
    pub floater_visible: bool,
}

fn default_hotkey() -> String {
    "Alt+Q".to_string()
}

fn default_ocr_scale() -> f32 {
    1.5
}

fn default_floater_visible() -> bool {
    true
}

impl Default for Config {
    fn default() -> Self {
        Self {
            hotkey: default_hotkey(),
            ocr_scale: default_ocr_scale(),
            floater_visible: default_floater_visible(),
        }
    }
}

impl Config {
    pub fn path() -> PathBuf {
        let base = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        base.join("ScreenTranslate").join("config.json")
    }

    pub fn load() -> Self {
        let p = Self::path();
        match std::fs::read_to_string(&p) {
            Ok(s) => serde_json::from_str::<Config>(&s).unwrap_or_default(),
            Err(_) => Config::default(),
        }
    }

    pub fn save(&self) {
        let p = Self::path();
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(s) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(p, s);
        }
    }
}