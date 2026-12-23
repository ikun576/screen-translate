#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod capture;
mod config;
mod favorites;
mod hotkey;
mod ocr;
mod translate;

use eframe::egui::{
    self, Color32, ColorImage, CursorIcon, Id, LayerId, Order, Pos2, Rect, RichText, Stroke,
    TextureHandle, TextureOptions, Vec2,
};
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

static HOTKEY_PRESSED: AtomicBool = AtomicBool::new(false);

/// 设置环境变量 ST_DEBUG_LOG=1 时，把调试信息追加到 %TEMP%\screen_translate_debug.log
pub fn debug_log(msg: &str) {
    if std::env::var_os("ST_DEBUG_LOG").is_none() {
        return;
    }
    use std::io::Write;
    let path = std::env::temp_dir().join("screen_translate_debug.log");
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let _ = writeln!(f, "[{ms}] {msg}");
    }
}

const PANEL_W: f32 = 500.0;
const PANEL_H: f32 = 780.0;
const MIN_PANEL_W: f32 = 420.0;
const MIN_PANEL_H: f32 = 600.0;

fn main() -> eframe::Result<()> {
    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([PANEL_W, PANEL_H])
            .with_min_inner_size([MIN_PANEL_W, MIN_PANEL_H])
            // 可调整大小，配合 Windows 11 的贴靠：Win+← / Win+→ 或拖到屏幕左右边缘
            .with_resizable(true)
            .with_title("屏幕取词翻译"),
        ..Default::default()
    };
    eframe::run_native(
        "ScreenTranslate",
        native_options,
        Box::new(|cc| Ok(Box::new(App::new(cc)))),
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Panel,
    PendingCapture { at: Instant },
    Overlay,
}

struct PressState {
    start: Pos2,
    dragging: bool,
}

struct Card {
    anchor: Rect,
    state: CardState,
    size: Vec2,
    copied: bool,
}

enum CardState {
    Loading,
    Word(translate::WordResult),
    Sentence {
        source: String,
        translation: String,
        engine: String,
    },
    Error(String),
}

struct LookupMsg {
    req_id: u64,
    /// true = 控制面板手动搜索框发起的查询；false = 全屏覆盖层里点选发起的查询
    manual: bool,
    outcome: translate::LookupOutcome,
}

/// 控制面板「手动查词」的显示状态
enum ManualState {
    Idle,
    Loading,
    Word(translate::WordResult),
    Sentence {
        source: String,
        translation: String,
        engine: String,
    },
    Error(String),
}

struct OverlayState {
    gen: u64,
    img_w: usize,
    img_h: usize,
    texture: TextureHandle,
    words: Vec<ocr::OcrWord>,
    ocr_done: bool,
    ocr_error: Option<String>,
    hover: Option<usize>,
    press: Option<PressState>,
    card: Option<Card>,
    req_id: u64,
    card_rect: Rect,
    hint_rect: Rect,
}

struct App {
    cfg: config::Config,
    hotkey_manager: Option<GlobalHotKeyManager>,
    current_hotkey: Option<HotKey>,
    hotkey_display: String,
    notice_error: Option<String>,
    recording: bool,
    record_notice: Option<String>,
    phase: Phase,
    overlay: Option<OverlayState>,
    ocr_rx: Option<Receiver<ocr::OcrMsg>>,
    lookup_rx: Receiver<LookupMsg>,
    lookup_tx: Sender<LookupMsg>,
    audio_tx: Sender<audio::AudioCmd>,
    next_gen: u64,
    saved_panel_pos: Option<Pos2>,
    saved_panel_size: Option<Vec2>,
    saved_panel_maximized: bool,
    manual_input: String,
    manual_state: ManualState,
    manual_req_id: u64,
    manual_copied: bool,
    /// 覆盖层打开期间到达的手动查询结果，暂存到这里，回到面板后再显示
    manual_inbox: Vec<LookupMsg>,
    favorites: favorites::Favorites,
    favorites_expanded: bool,
    fav_notice: Option<String>,
    fav_notice_ok: bool,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        setup_fonts(&cc.egui_ctx);
        let cfg = config::Config::load();
        let (lookup_tx, lookup_rx) = channel();
        let audio_tx = audio::spawn_worker();

        let manager = match GlobalHotKeyManager::new() {
            Ok(m) => Some(m),
            Err(e) => {
                eprintln!("[hotkey] 热键管理器初始化失败: {e}");
                None
            }
        };

        let mut app = App {
            hotkey_display: cfg.hotkey.clone(),
            cfg,
            hotkey_manager: manager,
            current_hotkey: None,
            notice_error: None,
            recording: false,
            record_notice: None,
            phase: Phase::Panel,
            overlay: None,
            ocr_rx: None,
            lookup_rx,
            lookup_tx,
            audio_tx,
            next_gen: 1,
            saved_panel_pos: None,
            saved_panel_size: None,
            saved_panel_maximized: false,
            manual_input: String::new(),
            manual_state: ManualState::Idle,
            manual_req_id: 0,
            manual_copied: false,
            manual_inbox: Vec::new(),
            favorites: favorites::Favorites::load(),
            favorites_expanded: false,
            fav_notice: None,
            fav_notice_ok: true,
        };

        if app.hotkey_manager.is_none() {
            app.notice_error = Some("系统热键管理器初始化失败，无法注册全局快捷键".to_string());
        } else {
            let want = app.cfg.hotkey.clone();
            if let Err(e) = app.apply_hotkey(&want) {
                app.notice_error = Some(format!(
                    "默认快捷键 {want} 注册失败：{e}。请点击「重新录制」换一个。"
                ));
                app.hotkey_display = want;
            }
        }

        // 后台线程等待全局热键事件并唤醒 egui
        let ctx = cc.egui_ctx.clone();
        std::thread::spawn(move || {
            let rx = GlobalHotKeyEvent::receiver();
            loop {
                match rx.recv() {
                    Ok(ev) => {
                        if ev.state == HotKeyState::Pressed {
                            HOTKEY_PRESSED.store(true, Ordering::SeqCst);
                            ctx.request_repaint();
                        }
                    }
                    Err(_) => break,
                }
            }
        });

        app
    }

    fn apply_hotkey(&mut self, input: &str) -> Result<String, String> {
        let (hk, disp) = hotkey::parse_hotkey(input)?;
        let mgr = self
            .hotkey_manager
            .as_ref()
            .ok_or_else(|| "热键管理器不可用".to_string())?;
        if let Some(old) = self.current_hotkey {
            let _ = mgr.unregister(old);
        }
        match mgr.register(hk) {
            Ok(()) => {
                self.current_hotkey = Some(hk);
                self.hotkey_display = disp.clone();
                Ok(disp)
            }
            Err(e) => {
                if let Some(old) = self.current_hotkey {
                    let _ = mgr.register(old);
                }
                Err(format!("快捷键 {disp} 注册失败（可能被其他程序占用）：{e}"))
            }
        }
    }

    fn start_capture_sequence(&mut self, ctx: &egui::Context) {
        debug_log("hotkey triggered -> PendingCapture");
        self.phase = Phase::PendingCapture {
            at: Instant::now(),
        };
        self.overlay = None;
        self.ocr_rx = None;
        // 把窗口移到屏幕外，避免控制面板出现在待抓取的截图里；
        // 不隐藏窗口（隐藏后窗口不再收到重绘，状态机无法继续推进）。
        ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(
            -6000.0, -6000.0,
        )));
        ctx.request_repaint_after(Duration::from_millis(10));
    }

    fn start_overlay(&mut self, ctx: &egui::Context) {
        let img = match capture::capture_primary_screen() {
            Ok(i) => i,
            Err(e) => {
                self.notice_error = Some(format!("截屏失败：{e}"));
                self.phase = Phase::Panel;
                let pos = self.saved_panel_pos.unwrap_or_else(|| {
                    let s = ctx.screen_rect();
                    egui::pos2(((s.width() - PANEL_W) * 0.5).max(20.0), ((s.height() - PANEL_H) * 0.5).max(20.0))
                });
                ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos));
                ctx.request_repaint();
                return;
            }
        };
        eprintln!(
            "[capture] {}x{} ({} bytes)",
            img.width,
            img.height,
            img.bgra.len()
        );
        debug_log(&format!(
            "capture {}x{} ppp={} logical={}x{}",
            img.width,
            img.height,
            ctx.pixels_per_point(),
            img.width as f32 / ctx.pixels_per_point().max(0.1),
            img.height as f32 / ctx.pixels_per_point().max(0.1)
        ));

        let pixels: Vec<Color32> = img
            .bgra
            .chunks_exact(4)
            .map(|c| Color32::from_rgb(c[2], c[1], c[0]))
            .collect();
        let color_image = ColorImage {
            size: [img.width, img.height],
            pixels,
        };
        let texture = ctx.load_texture("screenshot", color_image, TextureOptions::LINEAR);

        let ppp = ctx.pixels_per_point().max(0.1);
        let logical_w = img.width as f32 / ppp;
        let logical_h = img.height as f32 / ppp;

        let gen = self.next_gen;
        self.next_gen += 1;
        let (tx, rx) = channel();
        let ctx2 = ctx.clone();
        let scale = self.cfg.ocr_scale;
        let (w, h) = (img.width, img.height);
        let bgra = img.bgra;
        std::thread::spawn(move || {
            let result = ocr::recognize(&bgra, w, h, scale);
            if let Ok(words) = &result {
                eprintln!("[ocr] 识别到 {} 个单词", words.len());
            }
            let _ = tx.send(ocr::OcrMsg { gen, result });
            ctx2.request_repaint();
        });
        self.ocr_rx = Some(rx);

        self.overlay = Some(OverlayState {
            gen,
            img_w: img.width,
            img_h: img.height,
            texture,
            words: Vec::new(),
            ocr_done: false,
            ocr_error: None,
            hover: None,
            press: None,
            card: None,
            req_id: 0,
            card_rect: Rect::NOTHING,
            hint_rect: Rect::NOTHING,
        });
        self.phase = Phase::Overlay;

        ctx.send_viewport_cmd(egui::ViewportCommand::Decorations(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(
            egui::WindowLevel::AlwaysOnTop,
        ));
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(
            logical_w, logical_h,
        )));
        ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(0.0, 0.0)));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        ctx.request_repaint();
    }

    fn close_overlay(&mut self, ctx: &egui::Context) {
        debug_log("close_overlay -> Panel");
        let screen = ctx.screen_rect();
        let size = self
            .saved_panel_size
            .unwrap_or(egui::vec2(PANEL_W, PANEL_H));
        let fallback = egui::pos2(
            ((screen.width() - size.x) * 0.5).max(20.0),
            ((screen.height() - size.y) * 0.5).max(20.0),
        );
        let pos = self.saved_panel_pos.unwrap_or(fallback);
        let was_maximized = self.saved_panel_maximized;
        self.phase = Phase::Panel;
        self.overlay = None;
        self.ocr_rx = None;
        ctx.send_viewport_cmd(egui::ViewportCommand::Decorations(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(egui::WindowLevel::Normal));
        if was_maximized {
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true));
        } else {
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
            ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos));
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        ctx.request_repaint();
    }

    /// 控制面板手动搜索：单词/短语走词典（有道），长句走整句翻译（MyMemory）
    fn start_manual_lookup(&mut self, ctx: &egui::Context) {
        let text = self.manual_input.trim().to_string();
        if text.is_empty() {
            return;
        }
        self.manual_req_id += 1;
        let req_id = self.manual_req_id;
        self.manual_copied = false;
        self.manual_state = ManualState::Loading;
        let query = classify_manual_query(&text);
        debug_log(&format!("manual lookup: {text:?} -> {query:?}"));
        let tx = self.lookup_tx.clone();
        let c = ctx.clone();
        std::thread::spawn(move || {
            let outcome = translate::lookup(&query);
            debug_log(&format!("manual lookup done for {query:?}"));
            let _ = tx.send(LookupMsg {
                req_id,
                manual: true,
                outcome,
            });
            c.request_repaint();
        });
    }

    fn show_panel(&mut self, ctx: &egui::Context) {
        // 记录面板的位置与大小（贴靠左/右半屏、自由缩放后的尺寸），从全屏取词返回时原样恢复
        let maximized = ctx.input(|i| i.viewport().maximized).unwrap_or(false);
        self.saved_panel_maximized = maximized;
        if let Some(r) = ctx.input(|i| i.viewport().outer_rect) {
            if !maximized
                && r.width() > 200.0
                && r.width() <= 4000.0
                && r.height() > 200.0
                && r.height() <= 3000.0
            {
                self.saved_panel_pos = Some(r.min);
                let inner = ctx.input(|i| i.viewport().inner_rect).unwrap_or(r);
                if inner.width() > 150.0 && inner.height() > 150.0 {
                    self.saved_panel_size = Some(inner.size());
                }
            }
        }

        if self.recording {
            let events = ctx.input(|i| i.events.clone());
            for ev in events {
                if let egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } = ev
                {
                    if key == egui::Key::Escape {
                        self.recording = false;
                        self.record_notice = None;
                        break;
                    }
                    let Some(code) = egui_key_to_code(key) else {
                        continue;
                    };
                    let mods = Modifiers::from_bits_truncate(
                        (if modifiers.ctrl {
                            Modifiers::CONTROL.bits()
                        } else {
                            0
                        }) | (if modifiers.alt { Modifiers::ALT.bits() } else { 0 })
                            | (if modifiers.shift {
                                Modifiers::SHIFT.bits()
                            } else {
                                0
                            }),
                    );
                    if mods.is_empty() && !hotkey::is_function_key(code) {
                        self.record_notice = Some(
                            "字母、数字等普通键需要搭配 Ctrl / Alt / Shift；F1–F24 可单按"
                                .to_string(),
                        );
                        continue;
                    }
                    let disp = hotkey::format_display(&mods, code);
                    match self.apply_hotkey(&disp) {
                        Ok(ok_disp) => {
                            self.cfg.hotkey = ok_disp;
                            self.cfg.save();
                            self.recording = false;
                            self.record_notice = None;
                            self.notice_error = None;
                        }
                        Err(e) => {
                            self.record_notice = Some(e);
                        }
                    }
                    break;
                }
            }
        }

        let mut start_recording = false;
        let mut cancel_recording = false;
        let mut submit_manual = false;
        let mut do_export = false;
        let mut remove_fav: Option<String> = None;
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("屏幕取词翻译")
                        .size(24.0)
                        .strong()
                        .color(Color32::from_rgb(22, 30, 46)),
                );
                ui.add_space(8.0);
                ui.label(
                    RichText::new("Screen Translate")
                        .size(12.0)
                        .color(Color32::from_gray(145)),
                );
            });
            ui.label(
                RichText::new("按快捷键冻结屏幕并识别英文，单击查词、拖选译句")
                    .size(13.5)
                    .color(Color32::from_gray(105)),
            );
            ui.add_space(8.0);
            ui.separator();
            ui.add_space(4.0);

            ui.label(
                RichText::new("全局快捷键")
                    .size(13.0)
                    .strong()
                    .color(Color32::from_gray(75)),
            );
            ui.add_space(3.0);
            ui.horizontal(|ui| {
                egui::Frame::NONE
                    .fill(Color32::from_rgb(234, 241, 255))
                    .corner_radius(egui::CornerRadius::same(8))
                    .inner_margin(egui::Margin::symmetric(12, 7))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(&self.hotkey_display)
                                .size(21.0)
                                .strong()
                                .color(Color32::from_rgb(37, 99, 235)),
                        );
                    });
                ui.add_space(8.0);
                if self.recording {
                    if ui.button("取消录制").clicked() {
                        cancel_recording = true;
                    }
                } else if ui.button("重新录制").clicked() {
                    start_recording = true;
                }
            });
            if self.recording {
                ui.add_space(4.0);
                ui.label(
                    RichText::new("请直接按下新的按键或组合键…（Esc 取消）")
                        .size(14.0)
                        .strong()
                        .color(Color32::from_rgb(37, 99, 235)),
                );
                ui.label(
                    RichText::new("普通按键需搭配 Ctrl / Alt / Shift；F1–F24 可单按")
                        .size(12.0)
                        .color(Color32::from_gray(120)),
                );
            }
            if let Some(msg) = &self.record_notice {
                ui.add_space(3.0);
                ui.label(
                    RichText::new(msg)
                        .size(12.5)
                        .color(Color32::from_rgb(205, 75, 30)),
                );
            }
            if let Some(err) = &self.notice_error {
                ui.add_space(3.0);
                ui.label(
                    RichText::new(err)
                        .size(12.5)
                        .color(Color32::from_rgb(210, 55, 55)),
                );
            }
            ui.add_space(7.0);
            ui.separator();
            ui.add_space(5.0);

            // ---------- 手动查词 ----------
            ui.label(
                RichText::new("手动查词")
                    .size(13.0)
                    .strong()
                    .color(Color32::from_gray(75)),
            );
            ui.add_space(3.0);
            ui.horizontal(|ui| {
                let input_w = (ui.available_width() - 76.0).max(120.0);
                let input_resp = ui.add(
                    egui::TextEdit::singleline(&mut self.manual_input)
                        .hint_text("输入英文单词、短语或句子…")
                        .desired_width(input_w)
                        .margin(egui::Margin::symmetric(10, 7)),
                );
                let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                if enter && (input_resp.has_focus() || input_resp.lost_focus()) {
                    submit_manual = true;
                }
                ui.add_space(4.0);
                let btn = egui::Button::new(
                    RichText::new("查询")
                        .size(14.0)
                        .strong()
                        .color(Color32::WHITE),
                )
                .fill(Color32::from_rgb(37, 99, 235))
                .corner_radius(egui::CornerRadius::same(6))
                .min_size(egui::vec2(64.0, 31.0));
                if ui.add(btn).clicked() {
                    submit_manual = true;
                }
            });
            ui.add_space(7.0);
            // 结果区高度自适应：占满窗口剩余空间，给下方收藏夹、说明与页脚留出位置
            let mut reserve = 245.0_f32;
            if self.fav_notice.is_some() {
                reserve += 40.0;
            }
            if self.favorites_expanded {
                reserve += 154.0;
            }
            let result_inner_h = (ui.available_height() - reserve).max(120.0);
            egui::Frame::NONE
                .fill(Color32::from_rgb(248, 250, 254))
                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(214, 222, 236)))
                .corner_radius(egui::CornerRadius::same(10))
                .inner_margin(egui::Margin::symmetric(14, 10))
                .show(ui, |ui| {
                    ui.set_min_height(result_inner_h);
                    ui.set_max_height(result_inner_h);
                    egui::ScrollArea::vertical()
                        .id_salt("manual_result_scroll")
                        .auto_shrink([false, false])
                        .show(ui, |ui| match &self.manual_state {
                            ManualState::Idle => {
                                ui.add_space(78.0);
                                ui.vertical_centered(|ui| {
                                    ui.label(
                                        RichText::new("在上方输入英文，按 Enter 或点击「查询」")
                                            .size(13.5)
                                            .color(Color32::from_gray(140)),
                                    );
                                    ui.add_space(4.0);
                                    ui.label(
                                        RichText::new(
                                            "单词 / 短语：音标 · 词性 · 释义 · 发音",
                                        )
                                        .size(12.0)
                                        .color(Color32::from_gray(160)),
                                    );
                                    ui.label(
                                        RichText::new("句子：中文翻译，可一键复制")
                                            .size(12.0)
                                            .color(Color32::from_gray(160)),
                                    );
                                });
                            }
                            ManualState::Loading => {
                                ui.add_space(78.0);
                                ui.vertical_centered(|ui| {
                                    ui.add(egui::Spinner::new());
                                    ui.add_space(6.0);
                                    ui.label(
                                        RichText::new("正在查询…")
                                            .size(14.0)
                                            .color(Color32::from_gray(120)),
                                    );
                                });
                            }
                            ManualState::Word(w) => {
                                draw_word_card(ui, w, &self.audio_tx, None, &mut self.favorites);
                            }
                            ManualState::Sentence {
                                source,
                                translation,
                                engine,
                            } => {
                                draw_sentence_card(
                                    ui,
                                    source,
                                    translation,
                                    engine,
                                    &mut self.manual_copied,
                                );
                            }
                            ManualState::Error(e) => {
                                ui.label(
                                    RichText::new("查询失败")
                                        .size(16.0)
                                        .strong()
                                        .color(Color32::from_rgb(205, 55, 55)),
                                );
                                ui.add_space(2.0);
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(e.as_str())
                                            .size(13.5)
                                            .color(Color32::from_rgb(125, 60, 60)),
                                    )
                                    .wrap(),
                                );
                                ui.add_space(2.0);
                                ui.label(
                                    RichText::new("请检查输入或网络连接后重试")
                                        .size(11.5)
                                        .color(Color32::from_gray(140)),
                                );
                            }
                        });
                });

            ui.add_space(7.0);
            ui.separator();
            ui.add_space(5.0);

            // ---------- 收藏夹 ----------
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("收藏夹（{}）", self.favorites.items.len()))
                        .size(13.0)
                        .strong()
                        .color(Color32::from_gray(75)),
                );
                // 手动计算剩余宽度把两个按钮推到最右，避免子布局溢出窗口右边缘
                let toggle_w = 54.0_f32;
                let export_w = 84.0_f32;
                let gap_w = 6.0_f32;
                let free = ui.available_width();
                ui.add_space((free - toggle_w - export_w - gap_w - 4.0).max(6.0));
                let toggle_label = if self.favorites_expanded { "收起" } else { "展开" };
                if ui
                    .add(
                        egui::Button::new(RichText::new(toggle_label).size(12.5))
                            .corner_radius(egui::CornerRadius::same(6))
                            .min_size(egui::vec2(toggle_w, 25.0)),
                    )
                    .clicked()
                {
                    self.favorites_expanded = !self.favorites_expanded;
                }
                let export_btn = egui::Button::new(
                    RichText::new("导出 CSV")
                        .size(12.5)
                        .strong()
                        .color(Color32::from_rgb(37, 99, 235)),
                )
                .fill(Color32::from_rgb(234, 241, 255))
                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(202, 221, 255)))
                .corner_radius(egui::CornerRadius::same(6))
                .min_size(egui::vec2(export_w, 25.0));
                if ui
                    .add(export_btn)
                    .on_hover_text("导出到「文档」目录，可用 Excel 打开")
                    .clicked()
                {
                    do_export = true;
                }
            });
            if let Some(msg) = &self.fav_notice {
                ui.add_space(2.0);
                let col = if self.fav_notice_ok {
                    Color32::from_rgb(30, 130, 70)
                } else {
                    Color32::from_rgb(205, 75, 30)
                };
                ui.label(RichText::new(msg.as_str()).size(12.0).color(col));
            }
            if self.favorites_expanded {
                ui.add_space(4.0);
                egui::Frame::NONE
                    .fill(Color32::from_rgb(250, 251, 254))
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(220, 228, 240)))
                    .corner_radius(egui::CornerRadius::same(8))
                    .inner_margin(egui::Margin::symmetric(10, 8))
                    .show(ui, |ui| {
                        ui.set_min_height(132.0);
                        ui.set_max_height(132.0);
                        egui::ScrollArea::vertical()
                            .id_salt("fav_scroll")
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                if self.favorites.items.is_empty() {
                                    ui.add_space(44.0);
                                    ui.vertical_centered(|ui| {
                                        ui.label(
                                            RichText::new("还没有收藏的单词，查词时点「☆ 收藏」即可")
                                                .size(13.0)
                                                .color(Color32::from_gray(140)),
                                        );
                                    });
                                } else {
                                    for item in &self.favorites.items {
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new(&item.word)
                                                    .size(14.5)
                                                    .strong()
                                                    .color(Color32::from_rgb(28, 64, 145)),
                                            );
                                            let brief = item
                                                .lines
                                                .first()
                                                .cloned()
                                                .or_else(|| item.translation.clone())
                                                .unwrap_or_default();
                                            let brief_w = (ui.available_width() - 54.0).max(60.0);
                                            ui.allocate_ui_with_layout(
                                                egui::vec2(brief_w, 20.0),
                                                egui::Layout::left_to_right(egui::Align::Center),
                                                |ui| {
                                                    ui.add(
                                                        egui::Label::new(
                                                            RichText::new(brief)
                                                                .size(12.0)
                                                                .color(Color32::from_gray(110)),
                                                        )
                                                        .truncate(),
                                                    );
                                                },
                                            );
                                            let del_btn = egui::Button::new(
                                                RichText::new("删除")
                                                    .size(11.5)
                                                    .color(Color32::from_rgb(185, 70, 70)),
                                            )
                                            .fill(Color32::from_rgb(253, 242, 242))
                                            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(240, 210, 210)))
                                            .corner_radius(egui::CornerRadius::same(5));
                                            if ui.add(del_btn).clicked() {
                                                remove_fav = Some(item.word.clone());
                                            }
                                        });
                                        ui.add_space(2.0);
                                    }
                                }
                            });
                    });
            }

            ui.add_space(7.0);
            ui.separator();
            ui.add_space(5.0);

            for line in [
                "· 搜索框：直接输入单词、短语或句子，按 Enter 查询",
                "1. 按下快捷键：冻结屏幕并识别画面中的所有英文单词",
                "2. 鼠标悬停单词会高亮，单击即可查词：音标、词性、释义",
                "3. 按住左键拖动框选句子，松开后显示整句中文翻译",
                "4. 结果框内点击「英 / 美」按钮播放发音；右键或 Esc 退出取词",
            ] {
                ui.label(
                    RichText::new(line)
                        .size(13.0)
                        .color(Color32::from_gray(55)),
                );
                ui.add_space(3.0);
            }
            ui.add_space(2.0);
            ui.separator();
            ui.add_space(3.0);
            ui.label(
                RichText::new("单词：有道词典（音标 / 词性 / 释义 / 发音）")
                    .size(11.5)
                    .color(Color32::from_gray(135)),
            );
            ui.label(
                RichText::new("整句：MyMemory 免费翻译 · 关闭窗口即退出程序")
                    .size(11.5)
                    .color(Color32::from_gray(135)),
            );
        });

        if start_recording {
            self.recording = true;
            self.record_notice = None;
            self.notice_error = None;
        }
        if cancel_recording {
            self.recording = false;
            self.record_notice = None;
        }
        if submit_manual {
            self.start_manual_lookup(ctx);
        }
        if do_export {
            match self.favorites.export_csv() {
                Ok(p) => {
                    self.fav_notice = Some(format!("已导出：{}", p.display()));
                    self.fav_notice_ok = true;
                }
                Err(e) => {
                    self.fav_notice = Some(e);
                    self.fav_notice_ok = false;
                }
            }
        }
        if let Some(w) = remove_fav {
            self.favorites.remove(&w);
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if HOTKEY_PRESSED.swap(false, Ordering::SeqCst) && matches!(self.phase, Phase::Panel) {
            self.start_capture_sequence(ctx);
        }

        match self.phase {
            Phase::Panel => {
                // 收取手动查询结果（以及覆盖层期间暂存的）
                let mut manual_msgs: Vec<LookupMsg> = std::mem::take(&mut self.manual_inbox);
                loop {
                    match self.lookup_rx.try_recv() {
                        Ok(m) => {
                            if m.manual {
                                manual_msgs.push(m);
                            }
                        }
                        Err(TryRecvError::Empty) => break,
                        Err(TryRecvError::Disconnected) => break,
                    }
                }
                for m in manual_msgs {
                    if m.req_id == self.manual_req_id {
                        self.manual_copied = false;
                        self.manual_state = match m.outcome {
                            translate::LookupOutcome::Word(w) => ManualState::Word(w),
                            translate::LookupOutcome::Sentence {
                                source_text,
                                translation,
                                engine,
                            } => ManualState::Sentence {
                                source: source_text,
                                translation,
                                engine,
                            },
                            translate::LookupOutcome::Error(e) => ManualState::Error(e),
                        };
                        ctx.request_repaint();
                    }
                }
                self.show_panel(ctx);
            }
            Phase::PendingCapture { at } => {
                if at.elapsed() >= Duration::from_millis(120) {
                    self.start_overlay(ctx);
                } else {
                    ctx.request_repaint_after(Duration::from_millis(8));
                }
            }
            Phase::Overlay => {
                // 接收 OCR 结果
                let mut ocr_msgs = Vec::new();
                let mut ocr_closed = false;
                if let Some(rx) = &self.ocr_rx {
                    loop {
                        match rx.try_recv() {
                            Ok(m) => ocr_msgs.push(m),
                            Err(TryRecvError::Empty) => break,
                            Err(TryRecvError::Disconnected) => {
                                ocr_closed = true;
                                break;
                            }
                        }
                    }
                }
                if ocr_closed {
                    self.ocr_rx = None;
                }
                // 接收查询结果
                let mut lookup_msgs = Vec::new();
                loop {
                    match self.lookup_rx.try_recv() {
                        Ok(m) => {
                            if m.manual {
                                // 面板手动查询的结果先存起来，回到面板后显示
                                self.manual_inbox.push(m);
                            } else {
                                lookup_msgs.push(m);
                            }
                        }
                        Err(TryRecvError::Empty) => break,
                        Err(TryRecvError::Disconnected) => break,
                    }
                }

                let mut close = false;
                if let Some(ov) = self.overlay.as_mut() {
                    for m in ocr_msgs {
                        if m.gen == ov.gen {
                            ov.ocr_done = true;
                            match m.result {
                                Ok(words) => {
                                    debug_log(&format!(
                                        "ocr raw: {}",
                                        words
                                            .iter()
                                            .map(|w| w.text.as_str())
                                            .collect::<Vec<_>>()
                                            .join(" | ")
                                    ));
                                    ov.words = split_multiword_tokens(words);
                                }
                                Err(e) => ov.ocr_error = Some(e),
                            }
                        }
                    }
                    for m in lookup_msgs {
                        if ov.req_id == m.req_id {
                            if let Some(card) = ov.card.as_mut() {
                                card.copied = false;
                                card.state = match m.outcome {
                                    translate::LookupOutcome::Word(w) => CardState::Word(w),
                                    translate::LookupOutcome::Sentence {
                                        source_text,
                                        translation,
                                        engine,
                                    } => CardState::Sentence {
                                        source: source_text,
                                        translation,
                                        engine,
                                    },
                                    translate::LookupOutcome::Error(e) => CardState::Error(e),
                                };
                            }
                        }
                    }
                    overlay_frame(
                        ctx,
                        ov,
                        &self.audio_tx,
                        &self.lookup_tx,
                        &mut self.favorites,
                        &mut close,
                    );
                } else {
                    close = true;
                }
                if close {
                    self.close_overlay(ctx);
                }
            }
        }
    }
}

fn setup_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let mut prefix: Vec<String> = Vec::new();
    let mut fallbacks: Vec<String> = Vec::new();

    if let Ok(bytes) = std::fs::read("C:\\Windows\\Fonts\\segoeui.ttf") {
        fonts.font_data.insert(
            "segoe-ui".to_string(),
            Arc::new(egui::FontData::from_owned(bytes)),
        );
        prefix.push("segoe-ui".to_string());
    }
    for name in ["Deng.ttf", "simhei.ttf", "msyh.ttc", "simsun.ttc"] {
        let p = format!("C:\\Windows\\Fonts\\{name}");
        if let Ok(bytes) = std::fs::read(&p) {
            fonts.font_data.insert(
                "cjk".to_string(),
                Arc::new(egui::FontData::from_owned(bytes)),
            );
            fallbacks.push("cjk".to_string());
            break;
        }
    }
    if let Some(fam) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
        for name in prefix.iter().rev() {
            fam.insert(0, name.clone());
        }
        for name in &fallbacks {
            fam.push(name.clone());
        }
    }
    if let Some(fam) = fonts.families.get_mut(&egui::FontFamily::Monospace) {
        for name in &fallbacks {
            fam.push(name.clone());
        }
    }
    ctx.set_fonts(fonts);
}

fn egui_key_to_code(key: egui::Key) -> Option<Code> {
    use egui::Key as K;
    Some(match key {
        K::A => Code::KeyA,
        K::B => Code::KeyB,
        K::C => Code::KeyC,
        K::D => Code::KeyD,
        K::E => Code::KeyE,
        K::F => Code::KeyF,
        K::G => Code::KeyG,
        K::H => Code::KeyH,
        K::I => Code::KeyI,
        K::J => Code::KeyJ,
        K::K => Code::KeyK,
        K::L => Code::KeyL,
        K::M => Code::KeyM,
        K::N => Code::KeyN,
        K::O => Code::KeyO,
        K::P => Code::KeyP,
        K::Q => Code::KeyQ,
        K::R => Code::KeyR,
        K::S => Code::KeyS,
        K::T => Code::KeyT,
        K::U => Code::KeyU,
        K::V => Code::KeyV,
        K::W => Code::KeyW,
        K::X => Code::KeyX,
        K::Y => Code::KeyY,
        K::Z => Code::KeyZ,
        K::Num0 => Code::Digit0,
        K::Num1 => Code::Digit1,
        K::Num2 => Code::Digit2,
        K::Num3 => Code::Digit3,
        K::Num4 => Code::Digit4,
        K::Num5 => Code::Digit5,
        K::Num6 => Code::Digit6,
        K::Num7 => Code::Digit7,
        K::Num8 => Code::Digit8,
        K::Num9 => Code::Digit9,
        K::F1 => Code::F1,
        K::F2 => Code::F2,
        K::F3 => Code::F3,
        K::F4 => Code::F4,
        K::F5 => Code::F5,
        K::F6 => Code::F6,
        K::F7 => Code::F7,
        K::F8 => Code::F8,
        K::F9 => Code::F9,
        K::F10 => Code::F10,
        K::F11 => Code::F11,
        K::F12 => Code::F12,
        K::Space => Code::Space,
        K::Tab => Code::Tab,
        K::Enter => Code::Enter,
        K::Escape => Code::Escape,
        K::Backspace => Code::Backspace,
        K::Delete => Code::Delete,
        K::Insert => Code::Insert,
        K::Home => Code::Home,
        K::End => Code::End,
        K::PageUp => Code::PageUp,
        K::PageDown => Code::PageDown,
        K::ArrowUp => Code::ArrowUp,
        K::ArrowDown => Code::ArrowDown,
        K::ArrowLeft => Code::ArrowLeft,
        K::ArrowRight => Code::ArrowRight,
        K::Minus => Code::Minus,
        K::Plus => Code::Equal,
        K::Equals => Code::Equal,
        K::Comma => Code::Comma,
        K::Period => Code::Period,
        K::Slash => Code::Slash,
        K::Backslash => Code::Backslash,
        K::Semicolon => Code::Semicolon,
        K::Quote => Code::Quote,
        K::Backtick => Code::Backquote,
        K::OpenBracket => Code::BracketLeft,
        K::CloseBracket => Code::BracketRight,
        _ => return None,
    })
}

/// 左键按下到释放的移动距离超过该值（逻辑像素）才算拖选，否则按单击处理。
const CLICK_MOVE_TOLERANCE: f32 = 12.0;

/// Windows OCR 偶尔会把一个短语（如 "give up"）当成单个词返回，
/// 这里按字符数比例把它的矩形拆成多个单词，保证可以单独点选短语里的某个词。
fn split_multiword_tokens(words: Vec<ocr::OcrWord>) -> Vec<ocr::OcrWord> {
    let mut out = Vec::with_capacity(words.len());
    for w in words {
        let parts: Vec<&str> = w.text.split_whitespace().collect();
        if parts.len() <= 1 {
            out.push(w);
            continue;
        }
        debug_log(&format!("split phrase token: {:?}", w.text));
        let total_chars: usize = parts.iter().map(|p| p.chars().count()).sum();
        let gaps = (parts.len() - 1) as f32;
        // 估算：空格按 0.45 个普通字符宽度计
        let unit = w.w / (total_chars as f32 + gaps * 0.45).max(1.0);
        let mut cx = w.x;
        for p in parts {
            let pw = p.chars().count() as f32 * unit;
            out.push(ocr::OcrWord {
                text: p.to_string(),
                x: cx,
                y: w.y,
                w: pw.max(1.0),
                h: w.h,
                line: w.line,
            });
            cx += pw + unit * 0.45;
        }
    }
    out
}

fn hit_word(words: &[ocr::OcrWord], p_img: Pos2) -> Option<usize> {
    let mut best: Option<(usize, f32)> = None;
    for (i, w) in words.iter().enumerate() {
        let r = Rect::from_min_size(Pos2::new(w.x, w.y), Vec2::new(w.w, w.h)).expand(2.0);
        if r.contains(p_img) {
            let area = r.width() * r.height();
            if best.map_or(true, |(_, a)| area < a) {
                best = Some((i, area));
            }
        }
    }
    best.map(|(i, _)| i)
}

fn img_rect_to_screen(screen: Rect, iw: usize, ih: usize, w: &ocr::OcrWord) -> Rect {
    let sx = screen.width() / iw.max(1) as f32;
    let sy = screen.height() / ih.max(1) as f32;
    Rect::from_min_size(
        Pos2::new(screen.min.x + w.x * sx, screen.min.y + w.y * sy),
        Vec2::new(w.w * sx, w.h * sy),
    )
}

fn words_in_rect(
    words: &[ocr::OcrWord],
    screen: Rect,
    iw: usize,
    ih: usize,
    sel: Rect,
) -> Vec<usize> {
    let mut v: Vec<usize> = words
        .iter()
        .enumerate()
        .filter(|(_, w)| {
            let r = img_rect_to_screen(screen, iw, ih, w);
            sel.contains(r.center())
        })
        .map(|(i, _)| i)
        .collect();
    // 选区较小、没有完整覆盖任何词的中心时，退回按相交判断
    if v.is_empty() {
        v = words
            .iter()
            .enumerate()
            .filter(|(_, w)| img_rect_to_screen(screen, iw, ih, w).intersects(sel))
            .map(|(i, _)| i)
            .collect();
    }
    v.sort_by(|&a, &b| {
        words[a].line.cmp(&words[b].line).then(
            words[a]
                .x
                .partial_cmp(&words[b].x)
                .unwrap_or(std::cmp::Ordering::Equal),
        )
    });
    v
}

fn clean_word(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut a = 0usize;
    let mut b = chars.len();
    while a < b && !(chars[a].is_ascii_alphanumeric() || chars[a] == '\'') {
        a += 1;
    }
    while b > a && !(chars[b - 1].is_ascii_alphanumeric() || chars[b - 1] == '\'') {
        b -= 1;
    }
    while a < b && chars[a] == '\'' {
        a += 1;
    }
    while b > a && chars[b - 1] == '\'' {
        b -= 1;
    }
    chars[a..b].iter().collect()
}

fn join_words(parts: &[&str]) -> String {
    let mut out = String::new();
    for (i, p) in parts.iter().enumerate() {
        if i == 0 {
            out.push_str(p);
        } else {
            let starts_punct = p.starts_with([',', '.', ';', ':', '!', '?', ')', ']', '}', '%'])
                || p.starts_with('\'');
            if !starts_punct {
                out.push(' ');
            }
            out.push_str(p);
        }
    }
    out
}

fn start_lookup(
    ctx: &egui::Context,
    ov: &mut OverlayState,
    lookup_tx: &Sender<LookupMsg>,
    query: translate::Query,
    anchor: Rect,
) {
    ov.req_id += 1;
    let req_id = ov.req_id;
    ov.card = Some(Card {
        anchor,
        state: CardState::Loading,
        size: Vec2::new(320.0, 110.0),
        copied: false,
    });
    let tx = lookup_tx.clone();
    let c = ctx.clone();
    std::thread::spawn(move || {
        let outcome = translate::lookup(&query);
        debug_log(&format!("lookup done for {query:?}"));
        let _ = tx.send(LookupMsg {
            req_id,
            manual: false,
            outcome,
        });
        c.request_repaint();
    });
}

fn overlay_frame(
    ctx: &egui::Context,
    ov: &mut OverlayState,
    audio_tx: &Sender<audio::AudioCmd>,
    lookup_tx: &Sender<LookupMsg>,
    favorites: &mut favorites::Favorites,
    close: &mut bool,
) {
    let screen_rect = ctx.screen_rect();
    if screen_rect.width() < 10.0 || screen_rect.height() < 10.0 {
        ctx.request_repaint();
        return;
    }
    let sx = (screen_rect.width() / ov.img_w.max(1) as f32).max(0.01);
    let sy = (screen_rect.height() / ov.img_h.max(1) as f32).max(0.01);
    let pointer = ctx.input(|i| i.pointer.hover_pos());
    let events = ctx.input(|i| i.events.clone());

    // ---------- 事件处理 ----------
    for ev in events {
        match &ev {
            egui::Event::Key {
                key: egui::Key::Escape,
                pressed: true,
                ..
            } => {
                debug_log("event: Escape pressed");
                if ov.card.is_some() {
                    ov.card = None;
                } else {
                    *close = true;
                }
            }
            egui::Event::PointerButton {
                pos,
                button,
                pressed,
                ..
            } => {
                debug_log(&format!(
                    "event: PointerButton button={button:?} pressed={pressed} pos=({:.1},{:.1})",
                    pos.x, pos.y
                ));
                match (button, pressed) {
                    (egui::PointerButton::Secondary, true) => {
                        if ov.card.is_some() {
                            ov.card = None;
                        } else if !ov.card_rect.contains(*pos) {
                            *close = true;
                        }
                    }
                    (egui::PointerButton::Primary, true) => {
                        if !ov.card_rect.contains(*pos) && !ov.hint_rect.contains(*pos) {
                            ov.press = Some(PressState {
                                start: *pos,
                                dragging: false,
                            });
                        }
                    }
                    (egui::PointerButton::Primary, false) => {
                        if let Some(press) = ov.press.take() {
                            let pos = *pos;
                            let dist = pos.distance(press.start);
                            let is_drag = dist > CLICK_MOVE_TOLERANCE;
                            if is_drag {
                                let sel = Rect::from_two_pos(press.start, pos);
                                let idxs = words_in_rect(
                                    &ov.words, screen_rect, ov.img_w, ov.img_h, sel,
                                );
                                debug_log(&format!(
                                    "drag release dist={:.1} from=({:.1},{:.1}) to=({:.1},{:.1}) words={}",
                                    dist,
                                    press.start.x,
                                    press.start.y,
                                    pos.x,
                                    pos.y,
                                    idxs.len()
                                ));
                                if !idxs.is_empty() {
                                    if idxs.len() == 1 {
                                        let w = &ov.words[idxs[0]];
                                        let q = clean_word(&w.text);
                                        if !q.is_empty() {
                                            let anchor = img_rect_to_screen(
                                                screen_rect, ov.img_w, ov.img_h, w,
                                            );
                                            start_lookup(
                                                ctx,
                                                ov,
                                                lookup_tx,
                                                translate::Query::Word(q),
                                                anchor,
                                            );
                                        }
                                    } else {
                                        let mut parts: Vec<&str> = Vec::new();
                                        let mut union: Option<Rect> = None;
                                        for &i in &idxs {
                                            let w = &ov.words[i];
                                            parts.push(w.text.as_str());
                                            let r = img_rect_to_screen(
                                                screen_rect, ov.img_w, ov.img_h, w,
                                            );
                                            union = Some(match union {
                                                Some(u) => u.union(r),
                                                None => r,
                                            });
                                        }
                                        let text = join_words(&parts);
                                        let anchor = union.unwrap_or(sel);
                                        start_lookup(
                                            ctx,
                                            ov,
                                            lookup_tx,
                                            translate::Query::Sentence(text),
                                            anchor,
                                        );
                                    }
                                }
                            } else {
                                let p_img = Pos2::new(
                                    (press.start.x - screen_rect.min.x) / sx,
                                    (press.start.y - screen_rect.min.y) / sy,
                                );
                                if let Some(i) = hit_word(&ov.words, p_img) {
                                    let w = &ov.words[i];
                                    let q = clean_word(&w.text);
                                    if !q.is_empty() {
                                        let anchor = img_rect_to_screen(
                                            screen_rect, ov.img_w, ov.img_h, w,
                                        );
                                        start_lookup(
                                            ctx,
                                            ov,
                                            lookup_tx,
                                            translate::Query::Word(q),
                                            anchor,
                                        );
                                    }
                                } else {
                                    ov.card = None;
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    // ---------- 更新悬停 / 拖选状态 ----------
    if let Some(ps) = ov.press.as_mut() {
        if let Some(p) = pointer {
            if p.distance(ps.start) > CLICK_MOVE_TOLERANCE {
                ps.dragging = true;
            }
        }
    }
    let dragging = ov.press.as_ref().map_or(false, |p| p.dragging);
    let pointer_img = pointer.map(|p| {
        Pos2::new(
            (p.x - screen_rect.min.x) / sx,
            (p.y - screen_rect.min.y) / sy,
        )
    });
    if dragging {
        ov.hover = None;
    } else if let Some(p) = pointer {
        if ov.card_rect.contains(p) || ov.hint_rect.contains(p) {
            ov.hover = None;
        } else {
            ov.hover = pointer_img.and_then(|pi| hit_word(&ov.words, pi));
        }
    } else {
        ov.hover = None;
    }

    let drag_sel: Option<Rect> = if dragging {
        match (ov.press.as_ref(), pointer) {
            (Some(ps), Some(p)) => Some(Rect::from_two_pos(ps.start, p)),
            _ => None,
        }
    } else {
        None
    };
    let drag_idxs: Vec<usize> = match drag_sel {
        Some(sel) => words_in_rect(&ov.words, screen_rect, ov.img_w, ov.img_h, sel),
        None => Vec::new(),
    };

    // ---------- 绘制：截图 + 高亮 ----------
    let painter = ctx.layer_painter(LayerId::new(Order::Background, Id::new("overlay_canvas")));
    let full_uv = Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1.0, 1.0));
    painter.image(ov.texture.id(), screen_rect, full_uv, Color32::WHITE);
    painter.rect_filled(
        screen_rect,
        egui::CornerRadius::ZERO,
        Color32::from_black_alpha(88),
    );

    if let Some(sel) = drag_sel {
        for &i in &drag_idxs {
            draw_word_highlight(
                &painter,
                ov.texture.id(),
                screen_rect,
                ov.img_w,
                ov.img_h,
                &ov.words[i],
                true,
            );
        }
        painter.rect_filled(
            sel,
            egui::CornerRadius::same(5),
            Color32::from_rgba_unmultiplied(255, 232, 60, 20),
        );
        painter.rect_stroke(
            sel,
            egui::CornerRadius::same(5),
            Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(250, 205, 20, 150)),
            egui::StrokeKind::Inside,
        );
    } else if let Some(hi) = ov.hover {
        draw_word_highlight(
            &painter,
            ov.texture.id(),
            screen_rect,
            ov.img_w,
            ov.img_h,
            &ov.words[hi],
            false,
        );
    }

    // 光标
    let over_card = pointer.map_or(false, |p| ov.card_rect.contains(p));
    if !over_card {
        if dragging || ov.press.is_some() {
            ctx.set_cursor_icon(CursorIcon::Crosshair);
        } else if ov.hover.is_some() {
            ctx.set_cursor_icon(CursorIcon::PointingHand);
        } else {
            ctx.set_cursor_icon(CursorIcon::Crosshair);
        }
    }

    // ---------- 顶部提示条 ----------
    let hint_text = if let Some(err) = &ov.ocr_error {
        format!("文字识别失败：{err}    ·    右键 / Esc 退出")
    } else if !ov.ocr_done {
        "正在识别屏幕文字…    ·    右键 / Esc 取消".to_string()
    } else if ov.words.is_empty() {
        "没有识别到英文单词    ·    右键 / Esc 退出".to_string()
    } else {
        format!(
            "单击单词查词  ·  按住左键框选句子翻译  ·  已识别 {} 词  ·  右键 / Esc 退出",
            ov.words.len()
        )
    };
    let hint_resp = egui::Area::new(Id::new("hint_pill"))
        .order(Order::Tooltip)
        .anchor(egui::Align2::CENTER_TOP, [0.0, 18.0])
        .show(ctx, |ui| {
            egui::Frame::NONE
                .fill(Color32::from_black_alpha(205))
                .corner_radius(egui::CornerRadius::same(18))
                .inner_margin(egui::Margin::symmetric(18, 9))
                .show(ui, |ui| {
                    ui.label(RichText::new(&hint_text).size(14.0).color(Color32::WHITE));
                });
        });
    ov.hint_rect = hint_resp.response.rect;

    // ---------- 查询结果卡片 ----------
    draw_card(ctx, ov, audio_tx, favorites, screen_rect);

    ctx.request_repaint();
}

fn draw_word_highlight(
    painter: &egui::Painter,
    tex: egui::TextureId,
    screen: Rect,
    iw: usize,
    ih: usize,
    w: &ocr::OcrWord,
    strong: bool,
) {
    let r = img_rect_to_screen(screen, iw, ih, w);
    let fiw = iw.max(1) as f32;
    let fih = ih.max(1) as f32;
    let uv = Rect::from_min_max(
        Pos2::new(w.x / fiw, w.y / fih),
        Pos2::new((w.x + w.w) / fiw, (w.y + w.h) / fih),
    );
    // 荧光笔式高亮：
    // 1) 单词外围一圈柔和的黄色光晕
    painter.rect_filled(
        r.expand(3.5),
        egui::CornerRadius::same(6),
        Color32::from_rgba_unmultiplied(255, 232, 60, if strong { 46 } else { 30 }),
    );
    // 2) 还原该区域原图（不叠加深色遮罩），保证文字清晰
    painter.image(tex, r, uv, Color32::WHITE);
    // 3) 叠一层半透明荧光黄，像荧光笔划过一样
    let (cr, cg, cb, ca) = if strong {
        (255, 224, 36, 128)
    } else {
        (255, 238, 86, 96)
    };
    painter.rect_filled(
        r,
        egui::CornerRadius::same(3),
        Color32::from_rgba_unmultiplied(cr, cg, cb, ca),
    );
}

fn draw_card(
    ctx: &egui::Context,
    ov: &mut OverlayState,
    audio_tx: &Sender<audio::AudioCmd>,
    favorites: &mut favorites::Favorites,
    screen: Rect,
) {
    let Some(card) = ov.card.as_mut() else {
        ov.card_rect = Rect::NOTHING;
        return;
    };
    let w = card.size.x.max(120.0);
    let h = card.size.y;
    let anchor = card.anchor;

    let mut x = anchor.center().x - w * 0.5;
    let max_x = (screen.max.x - w - 10.0).max(screen.min.x + 10.0);
    x = x.clamp(screen.min.x + 10.0, max_x);
    let mut y = anchor.max.y + 10.0;
    if y + h > screen.max.y - 10.0 {
        y = anchor.min.y - 10.0 - h;
    }
    let max_y = (screen.max.y - h - 10.0).max(screen.min.y + 10.0);
    y = y.clamp(screen.min.y + 10.0, max_y);
    let pos = Pos2::new(x, y);

    let resp = egui::Area::new(Id::new("result_card"))
        .order(Order::Foreground)
        .fixed_pos(pos)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style())
                .fill(Color32::from_rgb(251, 251, 253))
                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(190, 200, 222)))
                .corner_radius(egui::CornerRadius::same(10))
                .inner_margin(egui::Margin::symmetric(16, 12))
                .show(ui, |ui| {
                    ui.set_min_width(260.0);
                    ui.set_max_width(420.0);
                    match &mut card.state {
                        CardState::Loading => {
                            ui.horizontal(|ui| {
                                ui.add(egui::Spinner::new());
                                ui.add_space(6.0);
                                ui.label(RichText::new("正在查询…").size(15.0));
                            });
                        }
                        CardState::Word(wr) => {
                            draw_word_card(ui, wr, audio_tx, Some(230.0), favorites);
                        }
                        CardState::Sentence {
                            source,
                            translation,
                            engine,
                        } => {
                            draw_sentence_card(ui, source, translation, engine, &mut card.copied);
                        }
                        CardState::Error(e) => {
                            ui.label(
                                RichText::new("查询失败")
                                    .size(16.0)
                                    .strong()
                                    .color(Color32::from_rgb(205, 55, 55)),
                            );
                            ui.add_space(2.0);
                            ui.add(
                                egui::Label::new(
                                    RichText::new(e.as_str())
                                        .size(13.5)
                                        .color(Color32::from_rgb(125, 60, 60)),
                                )
                                .wrap(),
                            );
                            ui.add_space(2.0);
                            ui.label(
                                RichText::new("请检查网络连接后重试")
                                    .size(11.5)
                                    .color(Color32::from_gray(140)),
                            );
                        }
                    }
                });
        });

    let rect = resp.response.rect;
    ov.card_rect = rect;
    if let Some(card) = ov.card.as_mut() {
        card.size = rect.size();
    }
}

fn draw_word_card(
    ui: &mut egui::Ui,
    wr: &translate::WordResult,
    audio_tx: &Sender<audio::AudioCmd>,
    def_max_height: Option<f32>,
    favorites: &mut favorites::Favorites,
) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(&wr.word)
                .size(24.0)
                .strong()
                .color(Color32::from_rgb(20, 26, 38)),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let is_fav = favorites.contains(&wr.word);
            let (label, fg, fill, stroke_col) = if is_fav {
                (
                    "★ 已收藏",
                    Color32::from_rgb(176, 116, 0),
                    Color32::from_rgb(255, 246, 212),
                    Color32::from_rgb(244, 203, 104),
                )
            } else {
                (
                    "☆ 收藏",
                    Color32::from_rgb(92, 103, 122),
                    Color32::from_rgb(245, 247, 251),
                    Color32::from_rgb(214, 222, 236),
                )
            };
            let btn = egui::Button::new(RichText::new(label).size(12.5).strong().color(fg))
                .fill(fill)
                .stroke(Stroke::new(1.0_f32, stroke_col))
                .corner_radius(egui::CornerRadius::same(7));
            if ui
                .add(btn)
                .on_hover_text(if is_fav {
                    "点击取消收藏"
                } else {
                    "收藏这个单词"
                })
                .clicked()
            {
                favorites.toggle(wr);
            }
        });
    });
    if wr.uk_phone.is_some() || wr.us_phone.is_some() {
        ui.add_space(3.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let encoded = translate::urlencode(&wr.word);
            if let Some(uk) = &wr.uk_phone {
                let b = egui::Button::new(RichText::new(format!("英 /{uk}/  ▶")).size(14.0));
                if ui.add(b).on_hover_text("点击播放英式发音").clicked() {
                    let _ = audio_tx.send(audio::AudioCmd::PlayUrl(format!(
                        "https://dict.youdao.com/dictvoice?audio={encoded}&type=1"
                    )));
                }
            }
            if let Some(us) = &wr.us_phone {
                let b = egui::Button::new(RichText::new(format!("美 /{us}/  ▶")).size(14.0));
                if ui.add(b).on_hover_text("点击播放美式发音").clicked() {
                    let _ = audio_tx.send(audio::AudioCmd::PlayUrl(format!(
                        "https://dict.youdao.com/dictvoice?audio={encoded}&type=2"
                    )));
                }
            }
        });
    }
    if !wr.lines.is_empty() {
        ui.add_space(5.0);
        ui.separator();
        ui.add_space(3.0);
        if let Some(max_h) = def_max_height {
            egui::ScrollArea::vertical()
                .id_salt("word_card_defs")
                .max_height(max_h)
                .show(ui, |ui| draw_word_lines(ui, wr));
        } else {
            draw_word_lines(ui, wr);
        }
    }
    if let Some(tr) = &wr.translation {
        if !wr.lines.is_empty() {
            ui.add_space(2.0);
            ui.separator();
        }
        ui.add_space(3.0);
        ui.label(
            RichText::new("翻译")
                .size(12.5)
                .color(Color32::from_gray(130)),
        );
        ui.add(
            egui::Label::new(
                RichText::new(tr.as_str())
                    .size(15.5)
                    .color(Color32::from_rgb(30, 36, 48)),
            )
            .wrap(),
        );
    }
    ui.add_space(4.0);
    ui.label(
        RichText::new(format!("来源：{}", wr.source))
            .size(11.0)
            .color(Color32::from_gray(140)),
    );
}

fn draw_word_lines(ui: &mut egui::Ui, wr: &translate::WordResult) {
    for line in &wr.lines {
        let (pos, def) = split_pos(line);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 7.0;
            if let Some(p) = &pos {
                ui.label(
                    RichText::new(p)
                        .size(15.0)
                        .strong()
                        .color(Color32::from_rgb(37, 99, 235)),
                );
            }
            ui.label(
                RichText::new(def)
                    .size(15.0)
                    .color(Color32::from_rgb(30, 36, 48)),
            );
        });
        ui.add_space(3.0);
    }
}

fn draw_sentence_card(
    ui: &mut egui::Ui,
    source: &str,
    translation: &str,
    engine: &str,
    copied: &mut bool,
) {
    ui.label(
        RichText::new("整句翻译")
            .size(14.0)
            .strong()
            .color(Color32::from_rgb(37, 99, 235)),
    );
    ui.add_space(3.0);
    ui.add(
        egui::Label::new(
            RichText::new(source)
                .size(12.5)
                .color(Color32::from_gray(115)),
        )
        .wrap(),
    );
    ui.add_space(4.0);
    ui.separator();
    ui.add_space(4.0);
    ui.add(
        egui::Label::new(
            RichText::new(translation)
                .size(18.0)
                .color(Color32::from_rgb(20, 26, 38)),
        )
        .wrap(),
    );
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        let label = if *copied { "已复制 ✓" } else { "复制译文" };
        if ui.button(label).clicked() {
            ui.ctx().copy_text(translation.to_string());
            *copied = true;
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(
                RichText::new(format!("来源：{engine}"))
                    .size(11.0)
                    .color(Color32::from_gray(140)),
            );
        });
    });
}

/// 控制面板手动搜索的查询类型判断：
/// 1~4 个词且不含句末标点 → 按词典词条查（支持短语）；否则按整句翻译
fn classify_manual_query(text: &str) -> translate::Query {
    let tokens: Vec<&str> = text.split_whitespace().collect();
    let phrase_like = !tokens.is_empty()
        && tokens.len() <= 4
        && text.chars().count() <= 40
        && !text
            .chars()
            .any(|c| matches!(c, '.' | '!' | '?' | ';' | ',' | '\n' | '，' | '。' | '！' | '？'));
    if phrase_like {
        translate::Query::Word(text.to_string())
    } else {
        translate::Query::Sentence(text.to_string())
    }
}

fn split_pos(line: &str) -> (Option<String>, String) {
    if let Some(idx) = line.find('.') {
        let prefix = line[..idx].trim();
        if !prefix.is_empty()
            && prefix.len() <= 5
            && prefix.chars().all(|c| c.is_ascii_alphabetic())
        {
            let rest = line[idx + 1..].trim_start();
            return (Some(format!("{prefix}.")), rest.to_string());
        }
    }
    (None, line.to_string())
}