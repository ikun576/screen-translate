#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod capture;
mod clipboard;
mod config;
mod favorites;
mod floater;
mod hotkey;
mod media;
mod ocr;
mod sentence;
mod translate;

/// 前台窗口记录与恢复：退出取词后把焦点还给之前的视频 / 浏览器窗口，而不是跳到面板。
mod winfocus {
    #[link(name = "user32")]
    extern "system" {
        fn GetForegroundWindow() -> isize;
        fn SetForegroundWindow(hwnd: isize) -> i32;
        fn IsWindow(hwnd: isize) -> i32;
        fn IsIconic(hwnd: isize) -> i32;
        fn ShowWindow(hwnd: isize, cmd: i32) -> i32;
        fn BringWindowToTop(hwnd: isize) -> i32;
        fn GetWindowThreadProcessId(hwnd: isize, pid: *mut u32) -> u32;
        fn AttachThreadInput(id_attach: u32, id_attach_to: u32, attach: i32) -> i32;
        fn keybd_event(vk: u8, scan: u8, flags: u32, extra: usize);
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentThreadId() -> u32;
        fn GetCurrentProcessId() -> u32;
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> isize;
        fn QueryFullProcessImageNameW(h: isize, flags: u32, buf: *mut u16, size: *mut u32) -> i32;
        fn CloseHandle(h: isize) -> i32;
    }

    pub fn foreground() -> isize {
        unsafe { GetForegroundWindow() }
    }

    fn process_name(hwnd: isize) -> Option<String> {
        unsafe {
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, &mut pid);
            if pid == 0 {
                return None;
            }
            let h = OpenProcess(0x1000, 0, pid);
            if h == 0 {
                return None;
            }
            let mut buf = [0u16; 1024];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len) != 0;
            CloseHandle(h);
            if !ok {
                return None;
            }
            let full = String::from_utf16_lossy(&buf[..len as usize]);
            Some(
                full.rsplit('\\')
                    .next()
                    .unwrap_or(full.as_str())
                    .to_string(),
            )
        }
    }

    fn is_own_process(hwnd: isize) -> bool {
        unsafe {
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, &mut pid);
            pid == GetCurrentProcessId()
        }
    }

    /// 判断前台窗口是否是需要用空格兜底暂停的媒体客户端：
/// 浏览器（Edge / Chrome 等）接入 SMTC，由系统媒体接口暂停，不走空格，避免普通网页被空格滚动；
/// 抖音、PotPlayer 等未接入 SMTC 的客户端则用空格暂停。
    fn is_media_app(hwnd: isize) -> bool {
        if hwnd == 0 || is_own_process(hwnd) {
            return false;
        }
        let Some(name) = process_name(hwnd) else {
            return false;
        };
        let n = name.to_lowercase();
        let n = n.strip_suffix(".exe").unwrap_or(&n);
        const BROWSERS: &[&str] = &[
            "msedge", "chrome", "firefox", "brave", "opera", "vivaldi",
            "360se", "360chrome", "qqbrowser", "sogouexplorer", "2345explorer",
        ];
        if BROWSERS.iter().any(|k| n == *k || n.contains(k)) {
            return false;
        }
        const KEYS: &[&str] = &[
            "bilibili", "哔哩哔哩", "douyin", "抖音", "qyclient", "qqlive",
            "tenvideo", "youku", "mgtv", "iqiyi", "potplayer", "vlc", "mpv",
            "wmplayer", "cloudmusic", "kugou", "qqmusic", "thunderplayer",
        ];
        KEYS.iter().any(|k| n == *k || n.contains(k))
    }

    /// 给当前前台窗口发送一次空格键（用于暂停 / 恢复没有接入 SMTC 的视频）
    pub fn tap_space() {
        unsafe {
            keybd_event(0x20, 0x39, 0, 0);
            std::thread::sleep(std::time::Duration::from_millis(35));
            keybd_event(0x20, 0x39, 2, 0);
        }
    }

    /// 如果前台窗口是媒体类应用且不是本程序，发送空格尝试暂停；返回是否发送了空格
    pub fn try_space_pause_foreground(hwnd: isize) -> bool {
        if !is_media_app(hwnd) {
            return false;
        }
        let name = process_name(hwnd).unwrap_or_default();
        crate::debug_log(&format!("media space fallback: foreground={name:?}"));
        tap_space();
        true
    }

    /// 把指定窗口恢复到前台（不激活本程序窗口）
    pub fn restore_foreground(hwnd: isize) {
        if hwnd == 0 {
            return;
        }
        unsafe {
            if IsWindow(hwnd) == 0 {
                return;
            }
            if IsIconic(hwnd) != 0 {
                ShowWindow(hwnd, 9); // SW_RESTORE
            }
            let fg = GetForegroundWindow();
            let fg_tid = if fg != 0 {
                GetWindowThreadProcessId(fg, std::ptr::null_mut())
            } else {
                0
            };
            let cur = GetCurrentThreadId();
            let attached = fg_tid != 0 && fg_tid != cur && AttachThreadInput(cur, fg_tid, 1) != 0;
            BringWindowToTop(hwnd);
            SetForegroundWindow(hwnd);
            if attached {
                AttachThreadInput(cur, fg_tid, 0);
            }
        }
    }
}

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
    Capturing,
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

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum LookupKind {
    /// 全屏覆盖层里点选单词/拖选句子
    Overlay,
    /// 控制面板手动查词
    Manual,
    /// 悬浮球弹出的搜索框
    Search,
}

impl LookupKind {
    fn index(self) -> usize {
        match self {
            LookupKind::Overlay => 0,
            LookupKind::Manual => 1,
            LookupKind::Search => 2,
        }
    }
}

/// 发给查词工作线程的请求
struct LookupJob {
    req_id: u64,
    kind: LookupKind,
    query: translate::Query,
}

struct LookupMsg {
    req_id: u64,
    kind: LookupKind,
    outcome: translate::LookupOutcome,
}

fn outcome_to_manual_state(outcome: translate::LookupOutcome) -> ManualState {
    match outcome {
        translate::LookupOutcome::Word(w) => ManualState::Word(w),
        translate::LookupOutcome::Chinese(c) => ManualState::WordList(c),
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
    }
}

/// 唯一查词工作线程：串行处理请求、内存缓存命中直接返回；
/// 忙时只保留每一类（覆盖层/手动/悬浮搜索）最新的一次请求，中间连点自动合并丢弃。
fn spawn_lookup_worker(
    rx: Receiver<LookupJob>,
    tx: Sender<LookupMsg>,
    ctx: egui::Context,
) {
    std::thread::spawn(move || {
        let mut pending: [Option<LookupJob>; 3] = [None, None, None];
        loop {
            if pending.iter().all(|p| p.is_none()) {
                match rx.recv() {
                    Ok(job) => {
                        let idx = job.kind.index();
                        pending[idx] = Some(job);
                    }
                    Err(_) => break,
                }
            }
            while let Ok(job) = rx.try_recv() {
                let idx = job.kind.index();
                pending[idx] = Some(job);
            }
            let Some(job) = pending.iter_mut().find_map(|p| p.take()) else {
                continue;
            };
            let outcome = translate::lookup(&job.query);
            let _ = tx.send(LookupMsg {
                req_id: job.req_id,
                kind: job.kind,
                outcome,
            });
            ctx.request_repaint();
        }
    });
}

type CaptureRx = Receiver<Result<(capture::ScreenImage, Vec<Color32>), String>>;

/// 控制面板「手动查词」的显示状态
enum ManualState {
    Idle,
    Loading,
    Word(translate::WordResult),
    /// 中文反查英文：多个相关单词 / 短语列表
    WordList(translate::ChineseResult),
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
    capture_rx: Option<CaptureRx>,
    lookup_rx: Receiver<LookupMsg>,
    lookup_job_tx: Sender<LookupJob>,
    audio_tx: Sender<audio::AudioCmd>,
    next_gen: u64,
    saved_panel_pos: Option<Pos2>,
    saved_panel_size: Option<Vec2>,
    saved_panel_maximized: bool,
    manual_input: String,
    manual_state: ManualState,
    manual_req_id: u64,
    manual_copied: bool,
    /// 从中文反查列表点进二级详情页时保存的列表快照：(原始查询词, 列表结果)
    manual_back: Option<(String, translate::ChineseResult)>,
    /// 覆盖层打开期间到达的手动查询结果，暂存到这里，回到面板后再显示
    manual_inbox: Vec<LookupMsg>,
    favorites: favorites::Favorites,
    favorites_expanded: bool,
    fav_notice: Option<String>,
    fav_notice_ok: bool,
    /// 媒体控制工作线程（取词时暂停视频，退出时恢复）
    media_tx: Sender<media::MediaCmd>,
    media_pause_rx: Option<Receiver<bool>>,
    media_pause_ack_at: Option<Instant>,
    /// 触发取词前的前台窗口句柄，退出取词后把焦点还给该窗口
    prev_foreground: isize,
    /// 是否通过“向前台媒体窗口发送空格”来暂停（用于没有 SMTC 的播放器）
    used_space_pause: bool,
    /// 暂停回执是否已处理（避免重复触发空格兜底）
    media_pause_handled: bool,
    /// 延迟再次恢复焦点（等窗口状态命令全部生效后用）；第三个值表示是否补发空格恢复播放
    pending_focus_restore: Option<(Instant, isize, bool)>,
    /// 桌面悬浮球窗口句柄与开关状态
    floater_hwnd: isize,
    floater_visible: bool,
    /// 点击悬浮球弹出的「悬浮查词」小窗
    search_open: bool,
    search_input: String,
    search_state: ManualState,
    search_req_id: u64,
    /// 悬浮搜索框里从中文反查列表点进详情页时保存的列表快照
    search_back: Option<(String, translate::ChineseResult)>,
    search_focus: bool,
    search_copied: bool,
    /// 上次吸附的悬浮球位置（物理像素），用于球被拖动时让小窗跟随
    search_last_ball: Option<(i32, i32)>,
    /// 用于后台查询线程唤醒重绘
    repaint_ctx: egui::Context,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        setup_fonts(&cc.egui_ctx);
        let cfg = config::Config::load();
        let (lookup_tx, lookup_rx) = channel::<LookupMsg>();
        let (lookup_job_tx, lookup_job_rx) = channel::<LookupJob>();
        spawn_lookup_worker(lookup_job_rx, lookup_tx, cc.egui_ctx.clone());
        let audio_tx = audio::spawn_worker();
        let media_tx = media::spawn_worker();
        let floater_visible = cfg.floater_visible;
        // 悬浮球点击/拖动事件在 wndproc 内直接调用 egui::Context::request_repaint 唤醒界面，无需轮询线程
        let floater_hwnd = floater::spawn(floater_visible, cc.egui_ctx.clone());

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
            capture_rx: None,
            lookup_rx,
            lookup_job_tx,
            audio_tx,
            next_gen: 1,
            saved_panel_pos: None,
            saved_panel_size: None,
            saved_panel_maximized: false,
            manual_input: String::new(),
            manual_state: ManualState::Idle,
            manual_req_id: 0,
            manual_copied: false,
            manual_back: None,
            manual_inbox: Vec::new(),
            favorites: favorites::Favorites::load(),
            favorites_expanded: false,
            fav_notice: None,
            fav_notice_ok: true,
            media_tx,
            media_pause_rx: None,
            media_pause_ack_at: None,
            prev_foreground: 0,
            used_space_pause: false,
            media_pause_handled: false,
            pending_focus_restore: None,
            floater_hwnd,
            floater_visible,
            search_open: false,
            search_input: String::new(),
            search_state: ManualState::Idle,
            search_req_id: 0,
            search_back: None,
            search_focus: false,
            search_copied: false,
            search_last_ball: None,
            repaint_ctx: cc.egui_ctx.clone(),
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
        // 取词时收起悬浮查词小窗
        self.search_open = false;
        // 抓屏前先隐藏悬浮球，避免它出现在冻结画面里
        floater::set_visible(self.floater_hwnd, false);
        // 记录当前前台窗口（视频 / 浏览器等），退出取词后把焦点还回去
        self.prev_foreground = winfocus::foreground();
        self.pending_focus_restore = None;
        self.used_space_pause = false;
        self.media_pause_handled = false;
        // 若正在播放视频/音乐，先让媒体线程暂停它，暂停确认（或超时）后再截图，保证截到静止画面
        let (tx, rx) = channel();
        if self.media_tx.send(media::MediaCmd::Pause(tx)).is_ok() {
            self.media_pause_rx = Some(rx);
            self.media_pause_ack_at = None;
        } else {
            self.media_pause_rx = None;
            self.media_pause_ack_at = None;
        }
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

    /// 在后台线程完成 GDI 截屏 + BGRA→Color32 像素转换，避免卡住 UI 主线程
fn start_capture_async(&mut self, ctx: &egui::Context) {
    let (tx, rx) = channel::<Result<(capture::ScreenImage, Vec<Color32>), String>>();
    self.capture_rx = Some(rx);
    self.phase = Phase::Capturing;
    let c = ctx.clone();
    std::thread::spawn(move || {
        let res = capture::capture_primary_screen().map(|img| {
            let pixels: Vec<Color32> = img
                .bgra
                .chunks_exact(4)
                .map(|p| Color32::from_rgb(p[2], p[1], p[0]))
                .collect();
            (img, pixels)
        });
        let _ = tx.send(res);
        c.request_repaint();
    });
    ctx.request_repaint();
}

fn capture_failed(&mut self, ctx: &egui::Context, e: String) {
    self.notice_error = Some(format!("截屏失败：{e}"));
    self.phase = Phase::Panel;
    if self.floater_visible {
        floater::set_visible(self.floater_hwnd, true);
    }
    self.media_pause_rx = None;
    self.media_pause_ack_at = None;
    let _ = self.media_tx.send(media::MediaCmd::Resume);
    if self.used_space_pause {
        self.used_space_pause = false;
        let prev = self.prev_foreground;
        if prev != 0 {
            winfocus::restore_foreground(prev);
            self.pending_focus_restore =
                Some((Instant::now() + Duration::from_millis(120), prev, true));
        }
    }
    let pos = self.saved_panel_pos.unwrap_or_else(|| {
        let s = ctx.screen_rect();
        egui::pos2(
            ((s.width() - PANEL_W) * 0.5).max(20.0),
            ((s.height() - PANEL_H) * 0.5).max(20.0),
        )
    });
    ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos));
    ctx.request_repaint();
}

/// 收到后台截屏结果后：主线程只上传纹理，再交给 OCR 线程识别
fn enter_overlay(
    &mut self,
    ctx: &egui::Context,
    img: capture::ScreenImage,
    pixels: Vec<Color32>,
) {
    let width = img.width;
    let height = img.height;
    eprintln!("[capture] {}x{} ({} bytes)", width, height, img.bgra.len());
    debug_log(&format!(
        "capture {}x{} ppp={} logical={}x{}",
        width,
        height,
        ctx.pixels_per_point(),
        width as f32 / ctx.pixels_per_point().max(0.1),
        height as f32 / ctx.pixels_per_point().max(0.1)
    ));

    let color_image = ColorImage {
        size: [width, height],
        pixels,
    };
    let texture = ctx.load_texture("screenshot", color_image, TextureOptions::LINEAR);

    let ppp = ctx.pixels_per_point().max(0.1);
    let logical_w = width as f32 / ppp;
    let logical_h = height as f32 / ppp;

    let gen = self.next_gen;
    self.next_gen += 1;
    let (tx, rx) = channel();
    let ctx2 = ctx.clone();
    let scale = self.cfg.ocr_scale;
    let bgra = img.bgra;
    std::thread::spawn(move || {
        let result = ocr::recognize(&bgra, width, height, scale);
        if let Ok(words) = &result {
            eprintln!("[ocr] 识别到 {} 个单词", words.len());
        }
        let _ = tx.send(ocr::OcrMsg { gen, result });
        ctx2.request_repaint();
    });
    self.ocr_rx = Some(rx);

    self.overlay = Some(OverlayState {
        gen,
        img_w: width,
        img_h: height,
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
        if self.floater_visible {
            floater::set_visible(self.floater_hwnd, true);
        }
        self.media_pause_rx = None;
        self.media_pause_ack_at = None;
        // 恢复取词时暂停的视频
        let _ = self.media_tx.send(media::MediaCmd::Resume);
        ctx.send_viewport_cmd(egui::ViewportCommand::Decorations(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(egui::WindowLevel::Normal));
        if was_maximized {
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true));
        } else {
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
            ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos));
        }
        // 不再把面板 Focus 到前台：把焦点还给取词前的窗口（浏览器 / 视频播放器）
        let prev = self.prev_foreground;
        let resume_space = self.used_space_pause;
        self.prev_foreground = 0;
        self.used_space_pause = false;
        if prev != 0 {
            winfocus::restore_foreground(prev);
            self.pending_focus_restore =
                Some((Instant::now() + Duration::from_millis(120), prev, resume_space));
            ctx.request_repaint_after(Duration::from_millis(140));
        } else if resume_space {
            winfocus::tap_space();
        }
        ctx.request_repaint();
    }

    /// 控制面板手动搜索：单词/短语走词典（有道），长句走整句翻译（MyMemory）
    fn start_manual_lookup(&mut self, _ctx: &egui::Context) {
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
        let _ = self.lookup_job_tx.send(LookupJob {
            req_id,
            kind: LookupKind::Manual,
            query,
        });
    }

    /// 悬浮球弹出的搜索框：发起查词
    fn start_search_lookup(&mut self) {
        let text = self.search_input.trim().to_string();
        if text.is_empty() {
            return;
        }
        self.search_req_id += 1;
        let req_id = self.search_req_id;
        self.search_copied = false;
        self.search_state = ManualState::Loading;
        let query = classify_manual_query(&text);
        debug_log(&format!("floater search: {text:?} -> {query:?}"));
        let _ = self.lookup_job_tx.send(LookupJob {
            req_id,
            kind: LookupKind::Search,
            query,
        });
        self.repaint_ctx.request_repaint();
    }

    /// 悬浮查词小窗（无边框置顶长方形面板）：紧贴在悬浮球旁，搜索框 + 结果，卡片内英文单词可点击跳转
    fn show_search_viewport(&mut self, ctx: &egui::Context) {
        const BOX_W: f32 = 400.0;
        const BOX_H: f32 = 500.0;

        // 根据悬浮球当前屏幕位置计算小窗位置：优先贴在球的左侧，左边放不下就贴右侧，并夹在屏幕内
        let ppp = ctx.pixels_per_point().max(0.1);
        let (sw_px, sh_px) = floater::screen_size();
        let (sw, sh) = (sw_px as f32 / ppp, sh_px as f32 / ppp);
        let ball = floater::window_rect(self.floater_hwnd);
        let (bx, by, bw, bh) = match ball {
            Some((x, y, w, h)) => (
                x as f32 / ppp,
                y as f32 / ppp,
                w as f32 / ppp,
                h as f32 / ppp,
            ),
            None => (sw - 78.0, 240.0, 56.0, 56.0),
        };
        let mut px = bx - BOX_W - 10.0;
        if px < 8.0 {
            px = bx + bw + 10.0;
        }
        if px + BOX_W > sw - 8.0 {
            px = (sw - BOX_W - 8.0).max(8.0);
        }
        let py = (by + bh * 0.5 - 28.0).clamp(8.0, (sh - BOX_H - 8.0).max(8.0));
        let target_pos = egui::pos2(px, py);

        let ball_key = ball.map(|b| (b.0, b.1));
        let moved = matches!((ball_key, self.search_last_ball), (Some(a), Some(b)) if a != b);
        self.search_last_ball = ball_key;

        let viewport_id = egui::ViewportId::from_hash_of("floater_search_viewport");
        let builder = egui::ViewportBuilder::default()
            .with_title("悬浮查词")
            .with_inner_size([BOX_W, BOX_H])
            .with_always_on_top()
            .with_decorations(false)
            .with_resizable(false)
            .with_position(target_pos)
            .with_app_id("screen-translate-search");

        let mut close = false;
        ctx.show_viewport_immediate(viewport_id, builder, |vctx, _class| {
            if moved {
                vctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(target_pos));
            }
            if vctx.input(|i| i.viewport().close_requested()) {
                close = true;
            }
            if vctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                close = true;
            }

            let mut submit = false;
            let mut jump: Option<String> = None;
            let mut list_click: Option<String> = None;
            let mut list_snapshot: Option<(String, translate::ChineseResult)> = None;
            let mut back_clicked = false;
            let focus_now = self.search_focus;
            self.search_focus = false;

            egui::CentralPanel::default()
                .frame(
                    egui::Frame::NONE
                        .fill(Color32::WHITE)
                        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(203, 213, 225)))
                        .corner_radius(egui::CornerRadius::same(10))
                        .inner_margin(egui::Margin::symmetric(12, 10)),
                )
                .show(vctx, |ui| {
                    ui.horizontal(|ui| {
                        let btn_w = 60.0;
                        let close_w = 26.0;
                        let clear_w = 48.0;
                        let input_w =
                            (ui.available_width() - btn_w - close_w - clear_w - 24.0).max(120.0);
                        let search_id = egui::Id::new("floater_search_input");
                        let mut search_out = egui::TextEdit::singleline(&mut self.search_input)
                            .id(search_id)
                            .hint_text("输入英文 / 中文词语或句子…（右键粘贴）")
                            .desired_width(input_w)
                            .margin(egui::Margin::symmetric(10, 7))
                            .show(ui);
                        if search_out.response.secondary_clicked() {
                            if let Some(clip) = clipboard::get_text() {
                                paste_into_text_edit(
                                    vctx,
                                    &mut search_out,
                                    search_id,
                                    &mut self.search_input,
                                    &clip,
                                );
                            } else {
                                search_out.response.request_focus();
                            }
                        }
                        let resp = search_out.response.clone();
                        if focus_now {
                            resp.request_focus();
                            vctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                        }
                        let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                        if enter && (resp.has_focus() || resp.lost_focus()) {
                            submit = true;
                        }
                        ui.add_space(4.0);
                        let clear_btn = egui::Button::new(
                            RichText::new("清空").size(12.5).color(Color32::from_gray(95)),
                        )
                        .fill(Color32::from_rgb(241, 245, 249))
                        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(214, 222, 236)))
                        .corner_radius(egui::CornerRadius::same(6))
                        .min_size(egui::vec2(clear_w, 31.0));
                        if ui
                            .add(clear_btn)
                            .on_hover_text("清空输入框")
                            .clicked()
                        {
                            clear_text_edit(
                                vctx,
                                &mut search_out,
                                search_id,
                                &mut self.search_input,
                            );
                        }
                        ui.add_space(4.0);
                        let btn = egui::Button::new(
                            RichText::new("查询").size(14.0).strong().color(Color32::WHITE),
                        )
                        .fill(Color32::from_rgb(37, 99, 235))
                        .corner_radius(egui::CornerRadius::same(6))
                        .min_size(egui::vec2(btn_w, 31.0));
                        if ui.add(btn).clicked() {
                            submit = true;
                        }
                        ui.add_space(2.0);
                        let close_btn = egui::Button::new(
                            RichText::new("✕").size(13.0).color(Color32::from_gray(120)),
                        )
                        .frame(false)
                        .min_size(egui::vec2(close_w, 28.0));
                        if ui
                            .add(close_btn)
                            .on_hover_text("关闭（Esc）")
                            .clicked()
                        {
                            close = true;
                        }
                    });
                    ui.add_space(8.0);
                    ui.separator();
                    ui.add_space(6.0);
                    egui::ScrollArea::vertical()
                        .id_salt("floater_search_scroll")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            if let Some((orig, _)) = &self.search_back {
                                let label = format!(
                                    "← 返回「{}」相关词",
                                    translate::truncate_chars(orig, 12)
                                );
                                let btn = egui::Button::new(
                                    RichText::new(label)
                                        .size(12.0)
                                        .color(Color32::from_rgb(37, 99, 235)),
                                )
                                .fill(Color32::from_rgb(234, 241, 255))
                                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(202, 221, 255)))
                                .corner_radius(egui::CornerRadius::same(6));
                                if ui.add(btn).clicked() {
                                    back_clicked = true;
                                }
                                ui.add_space(6.0);
                            }
                            match &self.search_state {
                            ManualState::Idle => {
                                ui.add_space(60.0);
                                ui.vertical_centered(|ui| {
                                    ui.label(
                                        RichText::new("输入英文单词、中文词语或句子，按 Enter 查询")
                                            .size(13.0)
                                            .color(Color32::from_gray(140)),
                                    );
                                    ui.add_space(4.0);
                                    ui.label(
                                        RichText::new("查中文会列出多个相关英文词，点击可看详情")
                                            .size(11.5)
                                            .color(Color32::from_gray(160)),
                                    );
                                });
                            }
                            ManualState::Loading => {
                                ui.add_space(60.0);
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
                                if let Some(jw) = draw_word_card(
                                    ui,
                                    w,
                                    &self.audio_tx,
                                    None,
                                    &mut self.favorites,
                                ) {
                                    jump = Some(jw);
                                }
                            }
                            ManualState::WordList(list) => {
                                if let Some(w) = draw_word_list(ui, list) {
                                    list_click = Some(w);
                                    list_snapshot = Some((list.query.clone(), list.clone()));
                                }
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
                                    &mut self.search_copied,
                                    &mut jump,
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
                                            .size(13.0)
                                            .color(Color32::from_rgb(125, 60, 60)),
                                    )
                                    .wrap(),
                                );
                            }
                            }
                        });
                });

            if back_clicked {
                if let Some((orig, list)) = self.search_back.take() {
                    // 作废可能还在途中的详情查询结果，避免回来后又把列表覆盖掉
                    self.search_req_id += 1;
                    self.search_input = orig;
                    self.search_state = ManualState::WordList(list);
                    self.search_copied = false;
                }
            } else if submit {
                self.search_back = None;
                self.start_search_lookup();
            } else if let Some(w) = list_click {
                self.search_back = list_snapshot.take();
                self.search_input = w;
                self.start_search_lookup();
            } else if let Some(w) = jump {
                self.search_input = w;
                self.start_search_lookup();
            }
        });

        if close {
            self.search_open = false;
        }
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
        let mut jump_word: Option<String> = None;
        let mut list_click: Option<String> = None;
        let mut list_snapshot: Option<(String, translate::ChineseResult)> = None;
        let mut back_clicked = false;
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
            // ---------- 悬浮窗开关 ----------
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("悬浮窗")
                        .size(13.0)
                        .strong()
                        .color(Color32::from_gray(75)),
                );
                ui.add_space(4.0);
                let on = self.floater_visible;
                let (label, fg, fill, stroke_col) = if on {
                    (
                        "● 已开启",
                        Color32::from_rgb(30, 130, 70),
                        Color32::from_rgb(232, 248, 238),
                        Color32::from_rgb(170, 224, 190),
                    )
                } else {
                    (
                        "○ 已关闭",
                        Color32::from_rgb(110, 118, 132),
                        Color32::from_rgb(245, 247, 251),
                        Color32::from_rgb(214, 222, 236),
                    )
                };
                let btn = egui::Button::new(RichText::new(label).size(12.5).strong().color(fg))
                    .fill(fill)
                    .stroke(Stroke::new(1.0_f32, stroke_col))
                    .corner_radius(egui::CornerRadius::same(6))
                    .min_size(egui::vec2(78.0, 25.0));
                if ui
                    .add(btn)
                    .on_hover_text("点击开启 / 关闭桌面悬浮窗")
                    .clicked()
                {
                    self.floater_visible = !self.floater_visible;
                    self.cfg.floater_visible = self.floater_visible;
                    self.cfg.save();
                    floater::set_visible(self.floater_hwnd, self.floater_visible);
                }
                ui.add_space(4.0);
                ui.label(
                    RichText::new("置顶小圆钮，点击打开搜索框，可拖动")
                        .size(11.5)
                        .color(Color32::from_gray(140)),
                );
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
                let clear_w = 48.0;
                let input_w = (ui.available_width() - 64.0 - clear_w - 16.0).max(120.0);
                let manual_id = ui.make_persistent_id("manual_query_input");
                let mut manual_out = egui::TextEdit::singleline(&mut self.manual_input)
                    .id(manual_id)
                    .hint_text("输入英文 / 中文词语或句子…（右键粘贴）")
                    .desired_width(input_w)
                    .margin(egui::Margin::symmetric(10, 7))
                    .show(ui);
                if manual_out.response.secondary_clicked() {
                    if let Some(clip) = clipboard::get_text() {
                        paste_into_text_edit(
                            ui.ctx(),
                            &mut manual_out,
                            manual_id,
                            &mut self.manual_input,
                            &clip,
                        );
                    } else {
                        manual_out.response.request_focus();
                    }
                }
                let input_resp = manual_out.response.clone();
                let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                if enter && (input_resp.has_focus() || input_resp.lost_focus()) {
                    submit_manual = true;
                }
                ui.add_space(4.0);
                let clear_btn = egui::Button::new(
                    RichText::new("清空").size(12.5).color(Color32::from_gray(95)),
                )
                .fill(Color32::from_rgb(241, 245, 249))
                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(214, 222, 236)))
                .corner_radius(egui::CornerRadius::same(6))
                .min_size(egui::vec2(clear_w, 31.0));
                if ui.add(clear_btn).on_hover_text("清空输入框").clicked() {
                    clear_text_edit(
                        ui.ctx(),
                        &mut manual_out,
                        manual_id,
                        &mut self.manual_input,
                    );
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
            let mut reserve = 275.0_f32;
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
                        .show(ui, |ui| {
                            if let Some((orig, _)) = &self.manual_back {
                                let label = format!(
                                    "← 返回「{}」相关词",
                                    translate::truncate_chars(orig, 12)
                                );
                                let btn = egui::Button::new(
                                    RichText::new(label)
                                        .size(12.5)
                                        .strong()
                                        .color(Color32::from_rgb(37, 99, 235)),
                                )
                                .fill(Color32::from_rgb(234, 241, 255))
                                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(202, 221, 255)))
                                .corner_radius(egui::CornerRadius::same(6));
                                if ui.add(btn).clicked() {
                                    back_clicked = true;
                                }
                                ui.add_space(6.0);
                            }
                            match &self.manual_state {
                            ManualState::Idle => {
                                ui.add_space(78.0);
                                ui.vertical_centered(|ui| {
                                    ui.label(
                                        RichText::new("在上方输入英文或中文词语，按 Enter 或点击「查询」")
                                            .size(13.5)
                                            .color(Color32::from_gray(140)),
                                    );
                                    ui.add_space(4.0);
                                    ui.label(
                                        RichText::new(
                                            "英文：音标 · 词性 · 释义 · 发音；中文：列出多个相关英文词",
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
                                if let Some(jw) =
                                    draw_word_card(ui, w, &self.audio_tx, None, &mut self.favorites)
                                {
                                    jump_word = Some(jw);
                                }
                            }
                            ManualState::WordList(list) => {
                                if let Some(w) = draw_word_list(ui, list) {
                                    list_click = Some(w);
                                    list_snapshot = Some((list.query.clone(), list.clone()));
                                }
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
                                    &mut jump_word,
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
        if back_clicked {
            if let Some((orig, list)) = self.manual_back.take() {
                // 作废可能还在途中的详情查询结果，避免回来后又把列表覆盖掉
                self.manual_req_id += 1;
                self.manual_input = orig;
                self.manual_state = ManualState::WordList(list);
                self.manual_copied = false;
            }
        } else if submit_manual {
            self.manual_back = None;
            self.start_manual_lookup(ctx);
        } else if let Some(w) = list_click {
            self.manual_back = list_snapshot.take();
            self.manual_input = w;
            self.start_manual_lookup(ctx);
        } else if let Some(w) = jump_word {
            self.manual_input = w;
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
        let hotkey_pressed = HOTKEY_PRESSED.swap(false, Ordering::SeqCst);
        let floater_clicked = floater::take_clicked();
        if matches!(self.phase, Phase::Panel) {
            if hotkey_pressed {
                self.start_capture_sequence(ctx);
            }
            if floater_clicked {
                // 点击悬浮球：在悬浮球旁边展开/收起查词搜索框（不触发截屏取词）
                debug_log(&format!(
                    "floater clicked -> toggle search box (open={})",
                    self.search_open
                ));
                if self.search_open {
                    self.search_open = false;
                } else {
                    self.search_open = true;
                    self.search_focus = true;
                    self.search_last_ball = None;
                }
                ctx.request_repaint();
            }
        }

        match self.phase {
            Phase::Panel => {
                // 收取手动查询结果（以及覆盖层期间暂存的）
                let mut manual_msgs: Vec<LookupMsg> = std::mem::take(&mut self.manual_inbox);
                let mut search_msgs: Vec<LookupMsg> = Vec::new();
                loop {
                    match self.lookup_rx.try_recv() {
                        Ok(m) => match m.kind {
                            LookupKind::Manual => manual_msgs.push(m),
                            LookupKind::Search => search_msgs.push(m),
                            LookupKind::Overlay => {}
                        },
                        Err(TryRecvError::Empty) => break,
                        Err(TryRecvError::Disconnected) => break,
                    }
                }
                for m in manual_msgs {
                    if m.req_id == self.manual_req_id {
                        self.manual_copied = false;
                        if matches!(&m.outcome, translate::LookupOutcome::Chinese(_)) {
                            self.manual_back = None;
                        }
                        self.manual_state = outcome_to_manual_state(m.outcome);
                        ctx.request_repaint();
                    }
                }
                for m in search_msgs {
                    if m.req_id == self.search_req_id {
                        self.search_copied = false;
                        if matches!(&m.outcome, translate::LookupOutcome::Chinese(_)) {
                            self.search_back = None;
                        }
                        self.search_state = outcome_to_manual_state(m.outcome);
                        ctx.request_repaint();
                    }
                }
                self.show_panel(ctx);
                // 退出取词后延迟再恢复一次前台窗口，防止窗口状态命令把面板重新激活
                if let Some((when, hwnd, send_space)) = self.pending_focus_restore {
                    let now = Instant::now();
                    if now >= when {
                        self.pending_focus_restore = None;
                        winfocus::restore_foreground(hwnd);
                        if send_space {
                            // 让焦点稳定回到视频窗口后再补发空格恢复播放
                            std::thread::sleep(Duration::from_millis(45));
                            winfocus::tap_space();
                            debug_log("media space resume sent");
                        }
                    } else {
                        ctx.request_repaint_after(when - now);
                    }
                }
                if self.search_open {
                    self.show_search_viewport(ctx);
                }
            }
            Phase::PendingCapture { at } => {
                let mut pause_acked = false;
                let mut pause_result: Option<bool> = None;
                if let Some(rx) = &self.media_pause_rx {
                    match rx.try_recv() {
                        Ok(ok) => {
                            debug_log(&format!("media pause ack: {ok}"));
                            self.media_pause_ack_at = Some(Instant::now());
                            pause_acked = true;
                            pause_result = Some(ok);
                        }
                        Err(TryRecvError::Empty) => {}
                        Err(TryRecvError::Disconnected) => {
                            self.media_pause_ack_at = Some(Instant::now());
                            pause_acked = true;
                            pause_result = Some(false);
                        }
                    }
                }
                if pause_acked {
                    self.media_pause_rx = None;
                }
                // SMTC 没有找到正在播放的会话（例如未接入 SMTC 的客户端）：向前台视频窗口发送空格暂停
                if let Some(ok) = pause_result {
                    if !self.media_pause_handled {
                        self.media_pause_handled = true;
                        if !ok && self.prev_foreground != 0 {
                            self.used_space_pause =
                                winfocus::try_space_pause_foreground(self.prev_foreground);
                            if self.used_space_pause {
                                self.media_pause_ack_at = Some(Instant::now());
                            }
                        }
                    }
                }
                let elapsed = at.elapsed();
                // 面板移出屏幕后至少等 120ms；若暂停了视频，再等 70ms 让画面稳定在暂停帧；最多等 350ms
                let paused_ready = match self.media_pause_ack_at {
                    Some(t) => t.elapsed() >= Duration::from_millis(70) || elapsed >= Duration::from_millis(400),
                    None => elapsed >= Duration::from_millis(350),
                };
                if elapsed >= Duration::from_millis(120) && paused_ready {
                    self.start_capture_async(ctx);
                } else {
                    ctx.request_repaint_after(Duration::from_millis(8));
                }
            }
            Phase::Capturing => {
                // 接收后台截屏 + 像素转换结果
                let mut frame: Option<Result<(capture::ScreenImage, Vec<Color32>), String>> =
                    None;
                if let Some(rx) = &self.capture_rx {
                    match rx.try_recv() {
                        Ok(res) => frame = Some(res),
                        Err(TryRecvError::Empty) => {}
                        Err(TryRecvError::Disconnected) => {
                            frame = Some(Err("截屏线程异常退出".to_string()));
                        }
                    }
                }
                if let Some(res) = frame {
                    self.capture_rx = None;
                    match res {
                        Ok((img, pixels)) => self.enter_overlay(ctx, img, pixels),
                        Err(e) => self.capture_failed(ctx, e),
                    }
                } else if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                    // 截屏等待期间按 Esc 取消
                    self.capture_rx = None;
                    self.close_overlay(ctx);
                } else {
                    // 正常情况下工作线程完成后会 request_repaint；这里仅作兜底
                    ctx.request_repaint_after(Duration::from_millis(40));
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
                let mut search_msgs = Vec::new();
                loop {
                    match self.lookup_rx.try_recv() {
                        Ok(m) => match m.kind {
                            LookupKind::Manual => {
                                // 面板手动查询的结果先存起来，回到面板后显示
                                self.manual_inbox.push(m);
                            }
                            LookupKind::Search => search_msgs.push(m),
                            LookupKind::Overlay => lookup_msgs.push(m),
                        },
                        Err(TryRecvError::Empty) => break,
                        Err(TryRecvError::Disconnected) => break,
                    }
                }
                for m in search_msgs {
                    if m.req_id == self.search_req_id {
                        self.search_copied = false;
                        if matches!(&m.outcome, translate::LookupOutcome::Chinese(_)) {
                            self.search_back = None;
                        }
                        self.search_state = outcome_to_manual_state(m.outcome);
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
                                    translate::LookupOutcome::Chinese(_) => {
                                        CardState::Error("中文反查请在主界面或悬浮搜索框使用".to_string())
                                    }
                                    translate::LookupOutcome::Error(e) => CardState::Error(e),
                                };
                            }
                        }
                    }
                    overlay_frame(
                        ctx,
                        ov,
                        &self.audio_tx,
                        &self.lookup_job_tx,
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
    _ctx: &egui::Context,
    ov: &mut OverlayState,
    lookup_job_tx: &Sender<LookupJob>,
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
    let _ = lookup_job_tx.send(LookupJob {
        req_id,
        kind: LookupKind::Overlay,
        query,
    });
}

fn overlay_frame(
    ctx: &egui::Context,
    ov: &mut OverlayState,
    audio_tx: &Sender<audio::AudioCmd>,
    lookup_job_tx: &Sender<LookupJob>,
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
                                                lookup_job_tx,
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
                                            lookup_job_tx,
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
                                            lookup_job_tx,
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
    draw_card(ctx, ov, audio_tx, lookup_job_tx, favorites, screen_rect);

    // 不再无条件 request_repaint：指针/键盘事件与后台查询、OCR 完成时会自然唤醒重绘，
    // 静止悬停在取词层上时保持零重绘，避免满帧空转。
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
    lookup_job_tx: &Sender<LookupJob>,
    favorites: &mut favorites::Favorites,
    screen: Rect,
) {
    let Some(card) = ov.card.as_mut() else {
        ov.card_rect = Rect::NOTHING;
        return;
    };
    let mut jumped: Option<String> = None;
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
                            if let Some(jw) =
                                draw_word_card(ui, wr, audio_tx, Some(300.0), favorites)
                            {
                                jumped = Some(jw);
                            }
                        }
                        CardState::Sentence {
                            source,
                            translation,
                            engine,
                        } => {
                            draw_sentence_card(
                                ui,
                                source,
                                translation,
                                engine,
                                &mut card.copied,
                                &mut jumped,
                            );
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
    // 点击了卡片里的某个英文单词：跳转到这个单词的翻译（卡片位置保持不变）
    if let Some(w) = jumped {
        debug_log(&format!("card word jump -> {w}"));
        start_lookup(ctx, ov, lookup_job_tx, translate::Query::Word(w), anchor);
    }
}

/// 中文反查结果列表：展示所有相关英文单词 / 短语，整行可点击进入二级详情页
fn draw_word_list(ui: &mut egui::Ui, res: &translate::ChineseResult) -> Option<String> {
    let mut clicked: Option<String> = None;
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(&res.query)
                .size(22.0)
                .strong()
                .color(Color32::from_rgb(20, 26, 38)),
        );
        if let Some(p) = &res.phonetic {
            ui.add_space(6.0);
            ui.label(
                RichText::new(format!("/{p}/"))
                    .size(13.0)
                    .color(Color32::from_gray(120)),
            );
        }
    });
    ui.add_space(2.0);
    ui.label(
        RichText::new(format!(
            "汉英相关词 · {} 个 · 点击任意词条查看详细释义",
            res.items.len()
        ))
        .size(12.0)
        .color(Color32::from_gray(140)),
    );
    ui.add_space(4.0);
    ui.separator();
    ui.add_space(2.0);

    let row_h = 34.0_f32;
    for (i, item) in res.items.iter().enumerate() {
        let full_w = ui.available_width();
        let pos = ui.cursor().min;
        let rect_guess = egui::Rect::from_min_size(pos, egui::vec2(full_w, row_h));
        let hovered = ui.rect_contains_pointer(rect_guess);
        if hovered {
            ui.painter().rect_filled(
                rect_guess,
                egui::CornerRadius::same(6),
                Color32::from_rgb(232, 240, 255),
            );
        }
        let inner = ui.allocate_ui_with_layout(
            egui::vec2(full_w, row_h),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.add_space(8.0);
                ui.label(
                    RichText::new(&item.word)
                        .size(16.0)
                        .strong()
                        .color(if hovered {
                            Color32::from_rgb(20, 72, 190)
                        } else {
                            Color32::from_rgb(28, 64, 145)
                        }),
                );
                ui.add_space(8.0);
                let rem = ui.available_width();
                let gloss_w = (rem - 18.0).max(30.0);
                ui.allocate_ui_with_layout(
                    egui::vec2(gloss_w, row_h),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(&item.gloss)
                                    .size(12.5)
                                    .color(Color32::from_gray(105)),
                            )
                            .truncate(),
                        );
                    },
                );
                ui.label(
                    RichText::new("›")
                        .size(17.0)
                        .color(Color32::from_gray(150)),
                );
            },
        );
        let rect = inner.response.rect;
        let resp = ui.interact(
            rect,
            ui.make_persistent_id(("cn_word_item", i, &item.word)),
            egui::Sense::click(),
        );
        if resp.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        if resp.clicked() {
            clicked = Some(item.word.clone());
        }
        ui.add_space(1.0);
    }
    ui.add_space(4.0);
    ui.label(
        RichText::new(format!("来源：{}", res.source))
            .size(11.0)
            .color(Color32::from_gray(140)),
    );
    clicked
}

fn draw_word_card(
    ui: &mut egui::Ui,
    wr: &translate::WordResult,
    audio_tx: &Sender<audio::AudioCmd>,
    def_max_height: Option<f32>,
    favorites: &mut favorites::Favorites,
) -> Option<String> {
    let mut jumped: Option<String> = None;
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(&wr.word)
                .size(24.0)
                .strong()
                .color(Color32::from_rgb(20, 26, 38)),
        );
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
        // 固定宽度并靠右放置，避免子 right_to_left 布局溢出卡片右边缘
        let btn_w = 86.0_f32;
        let free = ui.available_width();
        ui.add_space((free - btn_w - 4.0).max(6.0));
        let btn = egui::Button::new(RichText::new(label).size(12.5).strong().color(fg))
            .fill(fill)
            .stroke(Stroke::new(1.0_f32, stroke_col))
            .corner_radius(egui::CornerRadius::same(7))
            .min_size(egui::vec2(btn_w, 25.0));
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
    let has_body = !wr.lines.is_empty()
        || !wr.forms.is_empty()
        || !wr.derivatives.is_empty()
        || wr.root_note.is_some()
        || !wr.synonyms.is_empty()
        || !wr.phrases.is_empty();
    if has_body {
        ui.add_space(5.0);
        ui.separator();
        ui.add_space(3.0);
        if let Some(max_h) = def_max_height {
            egui::ScrollArea::vertical()
                .id_salt("word_card_defs")
                .max_height(max_h)
                .auto_shrink([false, true])
                .show(ui, |ui| draw_word_body(ui, wr, &mut jumped));
        } else {
            draw_word_body(ui, wr, &mut jumped);
        }
    }
    if let Some(tr) = &wr.translation {
        if has_body {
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
        RichText::new("点击卡片里的英文单词可继续查询")
            .size(11.0)
            .color(Color32::from_gray(145)),
    );
    ui.add_space(1.0);
    ui.label(
        RichText::new(format!("来源：{}", wr.source))
            .size(11.0)
            .color(Color32::from_gray(140)),
    );
    jumped
}

const LINK_BLUE: Color32 = Color32::from_rgb(29, 78, 216);

fn has_ascii_alpha(s: &str) -> bool {
    s.chars().any(|c| c.is_ascii_alphabetic())
}

fn set_jump(jumped: &mut Option<String>, word: &str) {
    if jumped.is_none() {
        let w = word.trim();
        if !w.is_empty() {
            *jumped = Some(w.to_string());
        }
    }
}

/// 右键直接粘贴（类似 Windows 终端）：直接用剪贴板内容替换整个输入框（原有内容自动清除，不叠加），
/// 单行输入框里换行会转成空格；粘贴后光标停在末尾并保持焦点。
fn paste_into_text_edit(
    ctx: &egui::Context,
    out: &mut egui::text_edit::TextEditOutput,
    id: egui::Id,
    text: &mut String,
    clip: &str,
) {
    let insert: String = clip
        .chars()
        .map(|c| if c == '\r' || c == '\n' || c == '\t' { ' ' } else { c })
        .collect();
    let insert = insert.trim().to_string();
    if insert.is_empty() {
        return;
    }
    *text = insert;
    let new_idx = text.chars().count();
    out.state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::one(
            egui::text::CCursor::new(new_idx),
        )));
    out.state.clone().store(ctx, id);
    out.response.request_focus();
    ctx.request_repaint();
}

/// 一键清空输入框：清掉文字、光标回到开头并保持焦点
fn clear_text_edit(
    ctx: &egui::Context,
    out: &mut egui::text_edit::TextEditOutput,
    id: egui::Id,
    text: &mut String,
) {
    text.clear();
    out.state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::one(
            egui::text::CCursor::new(0),
        )));
    out.state.clone().store(ctx, id);
    out.response.request_focus();
    ctx.request_repaint();
}

/// 可点击的英文单词：悬停变手型 + 下划线 + 提示，点击后写入 jumped
fn word_link(
    ui: &mut egui::Ui,
    word: &str,
    size: f32,
    color: Color32,
    strong: bool,
    jumped: &mut Option<String>,
) {
    let w = word.trim();
    if w.is_empty() {
        return;
    }
    let mut rt = RichText::new(w).size(size).color(color);
    if strong {
        rt = rt.strong();
    }
    let resp = ui
        .add(
            egui::Label::new(rt)
                .sense(egui::Sense::click())
                .selectable(false),
        )
        .on_hover_text(format!("点击查询「{w}」"));
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        let r = resp.rect;
        let y = (r.bottom() - 1.5).min(r.center().y + size * 0.55);
        ui.painter().line_segment(
            [egui::pos2(r.left(), y), egui::pos2(r.right(), y)],
            Stroke::new(1.3_f32, color),
        );
    }
    if resp.clicked() {
        set_jump(jumped, w);
    }
}

/// 把中英混排文本切成（片段, 是否英文单词）：
/// 连续英文字母（允许中间带 ' 或 -）算一个单词；其余文本按标点/最多 6 字符切块，便于在横向流式布局中自动换行。
fn split_mixed_tokens(s: &str) -> Vec<(&str, bool)> {
    let chars: Vec<(usize, char)> = s.char_indices().collect();
    let n = chars.len();
    let mut out: Vec<(&str, bool)> = Vec::new();
    let mut i = 0usize;
    while i < n {
        let (start_byte, c) = chars[i];
        if c.is_ascii_alphabetic() {
            let mut j = i + 1;
            while j < n {
                let cj = chars[j].1;
                if cj.is_ascii_alphabetic() {
                    j += 1;
                } else if (cj == '\'' || cj == '’' || cj == '-')
                    && j + 1 < n
                    && chars[j + 1].1.is_ascii_alphabetic()
                {
                    j += 1;
                } else {
                    break;
                }
            }
            let end_byte = if j < n { chars[j].0 } else { s.len() };
            out.push((&s[start_byte..end_byte], true));
            i = j;
        } else {
            let mut j = i;
            while j < n {
                let cj = chars[j].1;
                if cj.is_ascii_alphabetic() {
                    break;
                }
                j += 1;
                if matches!(cj, '，' | '。' | '；' | '：' | '、' | '）' | '】' | '》' | '\n') {
                    break;
                }
                if j - i >= 6 {
                    break;
                }
            }
            let end_byte = if j < n { chars[j].0 } else { s.len() };
            let seg = &s[start_byte..end_byte];
            if !seg.is_empty() {
                out.push((seg, false));
            }
            i = j;
        }
    }
    out
}

/// 在横向流式布局（调用方需设 item_spacing.x = 0.0）中渲染中英混排文本，英文单词全部可点击
fn render_mixed_links(
    ui: &mut egui::Ui,
    text: &str,
    size: f32,
    base_color: Color32,
    link_color: Color32,
    strong_links: bool,
    jumped: &mut Option<String>,
) {
    for (seg, is_word) in split_mixed_tokens(text) {
        if is_word {
            word_link(ui, seg, size, link_color, strong_links, jumped);
        } else {
            let cleaned: String = seg
                .chars()
                .map(|c| if c == '\n' { ' ' } else { c })
                .collect();
            if cleaned.trim().is_empty() && seg.contains('\n') {
                continue;
            }
            ui.label(RichText::new(cleaned).size(size).color(base_color));
        }
    }
}

/// 单词卡片正文：主要翻译 + 变形 / 派生词 / 词根 / 近义词 / 词组搭配（英文均可用鼠标点击跳转查词）
fn draw_word_body(
    ui: &mut egui::Ui,
    wr: &translate::WordResult,
    jumped: &mut Option<String>,
) {
    let def_color = Color32::from_rgb(30, 36, 48);
    for line in &wr.lines {
        let (pos, def) = split_pos(line);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 7.0;
            ui.spacing_mut().item_spacing.y = 2.0;
            if let Some(p) = &pos {
                ui.label(
                    RichText::new(p)
                        .size(15.0)
                        .strong()
                        .color(Color32::from_rgb(37, 99, 235)),
                );
            }
            if has_ascii_alpha(&def) {
                ui.spacing_mut().item_spacing.x = 0.0;
                render_mixed_links(ui, &def, 15.0, def_color, LINK_BLUE, false, jumped);
            } else {
                ui.label(RichText::new(&def).size(15.0).color(def_color));
            }
        });
        ui.add_space(3.0);
    }

    if !wr.forms.is_empty() {
        draw_section_title(ui, "变形");
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            ui.spacing_mut().item_spacing.y = 2.0;
            for (i, (name, value)) in wr.forms.iter().enumerate() {
                if i > 0 {
                    ui.label(
                        RichText::new("·")
                            .size(12.0)
                            .color(Color32::from_gray(165)),
                    );
                }
                ui.label(
                    RichText::new(name.as_str())
                        .size(12.5)
                        .color(Color32::from_gray(115)),
                );
                if has_ascii_alpha(value) {
                    render_mixed_links(
                        ui,
                        value,
                        13.5,
                        Color32::from_rgb(28, 64, 145),
                        LINK_BLUE,
                        true,
                        jumped,
                    );
                } else {
                    ui.label(
                        RichText::new(value.as_str())
                            .size(13.5)
                            .strong()
                            .color(Color32::from_rgb(28, 64, 145)),
                    );
                }
            }
        });
    }

    if !wr.derivatives.is_empty() {
        draw_section_title(ui, "派生词");
        for (pos, words) in &wr.derivatives {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                ui.spacing_mut().item_spacing.y = 2.0;
                if !pos.is_empty() {
                    ui.label(
                        RichText::new(pos.as_str())
                            .size(13.0)
                            .strong()
                            .color(Color32::from_rgb(37, 99, 235)),
                    );
                }
                for (idx, e) in words.iter().enumerate() {
                    if idx > 0 {
                        ui.label(
                            RichText::new("；")
                                .size(13.0)
                                .color(Color32::from_gray(160)),
                        );
                    }
                    render_mixed_links(
                        ui,
                        &e.word,
                        13.2,
                        Color32::from_rgb(40, 48, 62),
                        LINK_BLUE,
                        true,
                        jumped,
                    );
                    if !e.tran.is_empty() {
                        let t = translate::truncate_chars(&e.tran, 20);
                        ui.label(
                            RichText::new(format!("（{t}）"))
                                .size(12.0)
                                .color(Color32::from_gray(125)),
                        );
                    }
                }
            });
            ui.add_space(1.0);
        }
    }

    if let Some(note) = &wr.root_note {
        draw_section_title(ui, "词根 · 词源");
        if has_ascii_alpha(note) {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.spacing_mut().item_spacing.y = 2.0;
                render_mixed_links(
                    ui,
                    note,
                    12.8,
                    Color32::from_rgb(62, 72, 90),
                    LINK_BLUE,
                    false,
                    jumped,
                );
            });
        } else {
            ui.add(
                egui::Label::new(
                    RichText::new(note.as_str())
                        .size(12.8)
                        .color(Color32::from_rgb(62, 72, 90)),
                )
                .wrap(),
            );
        }
    }

    if !wr.synonyms.is_empty() {
        draw_section_title(ui, "近义词");
        for g in &wr.synonyms {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.spacing_mut().item_spacing.y = 2.0;
                if !g.pos.is_empty() {
                    ui.label(
                        RichText::new(g.pos.as_str())
                            .size(13.0)
                            .strong()
                            .color(Color32::from_rgb(37, 99, 235)),
                    );
                    ui.add_space(5.0);
                }
                for (i, w) in g.words.iter().enumerate() {
                    if i > 0 {
                        ui.label(
                            RichText::new(", ")
                                .size(13.2)
                                .color(Color32::from_gray(150)),
                        );
                    }
                    render_mixed_links(
                        ui,
                        w,
                        13.2,
                        Color32::from_rgb(40, 48, 62),
                        LINK_BLUE,
                        true,
                        jumped,
                    );
                }
                if !g.tran.is_empty() {
                    ui.add_space(3.0);
                    let t = translate::truncate_chars(&g.tran, 26);
                    ui.label(
                        RichText::new(format!("（{t}）"))
                            .size(12.0)
                            .color(Color32::from_gray(125)),
                    );
                }
            });
            ui.add_space(1.0);
        }
    }

    if !wr.phrases.is_empty() {
        draw_section_title(ui, "词组搭配");
        for (ph, tr) in &wr.phrases {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.spacing_mut().item_spacing.y = 2.0;
                render_mixed_links(
                    ui,
                    ph,
                    13.2,
                    Color32::from_rgb(28, 64, 145),
                    LINK_BLUE,
                    true,
                    jumped,
                );
                if !tr.is_empty() {
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(tr.as_str())
                            .size(13.0)
                            .color(Color32::from_rgb(70, 80, 96)),
                    );
                }
            });
            ui.add_space(1.0);
        }
    }
}

fn draw_section_title(ui: &mut egui::Ui, title: &str) {
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        egui::Frame::NONE
            .fill(Color32::from_rgb(236, 241, 249))
            .corner_radius(egui::CornerRadius::same(4))
            .inner_margin(egui::Margin::symmetric(7, 2))
            .show(ui, |ui| {
                ui.label(
                    RichText::new(title)
                        .size(12.0)
                        .strong()
                        .color(Color32::from_rgb(84, 101, 130)),
                );
            });
    });
    ui.add_space(3.0);
}

fn draw_sentence_card(
    ui: &mut egui::Ui,
    source: &str,
    translation: &str,
    engine: &str,
    copied: &mut bool,
    jumped: &mut Option<String>,
) {
    ui.label(
        RichText::new("整句翻译")
            .size(14.0)
            .strong()
            .color(Color32::from_rgb(37, 99, 235)),
    );
    ui.add_space(3.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.spacing_mut().item_spacing.y = 2.0;
        render_mixed_links(
            ui,
            source,
            12.5,
            Color32::from_gray(115),
            LINK_BLUE,
            false,
            jumped,
        );
    });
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
    let structure = sentence::analyze(source);
    draw_sentence_structure(ui, &structure, jumped);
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

fn role_style(role: &str) -> (Color32, Color32) {
    match role {
        "主语" => (Color32::from_rgb(219, 234, 254), Color32::from_rgb(30, 64, 175)),
        "谓语" => (Color32::from_rgb(255, 237, 213), Color32::from_rgb(154, 52, 18)),
        "宾语" => (Color32::from_rgb(220, 252, 231), Color32::from_rgb(22, 101, 52)),
        "间接宾语" => (Color32::from_rgb(209, 250, 229), Color32::from_rgb(6, 95, 70)),
        "直接宾语" => (Color32::from_rgb(220, 252, 231), Color32::from_rgb(22, 101, 52)),
        "宾语补足语" => (Color32::from_rgb(204, 251, 241), Color32::from_rgb(15, 118, 110)),
        "表语" => (Color32::from_rgb(233, 213, 255), Color32::from_rgb(107, 33, 168)),
        _ => (Color32::from_rgb(241, 245, 249), Color32::from_rgb(71, 85, 105)),
    }
}

/// 句子结构区块：句型标签（主谓 / 主谓宾 / 主谓双宾 / 主谓宾补 / 主系表）+ 对应成分。
/// 成分里的英文单词同样可点击跳转查词。
fn draw_sentence_structure(
    ui: &mut egui::Ui,
    st: &sentence::SentenceStructure,
    jumped: &mut Option<String>,
) {
    if st.clauses.is_empty() && st.lead_clause.is_none() && st.tail_clause.is_none() {
        return;
    }
    let draw_sub_clause = |ui: &mut egui::Ui, text: &str, jumped: &mut Option<String>| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.spacing_mut().item_spacing.y = 2.0;
            egui::Frame::NONE
                .fill(Color32::from_rgb(241, 245, 249))
                .corner_radius(egui::CornerRadius::same(5))
                .inner_margin(egui::Margin::symmetric(6, 1))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new("从句")
                            .size(11.0)
                            .strong()
                            .color(Color32::from_rgb(71, 85, 105)),
                    );
                });
            ui.add_space(6.0);
            render_mixed_links(
                ui,
                text,
                12.0,
                Color32::from_gray(105),
                LINK_BLUE,
                false,
                jumped,
            );
        });
    };

    ui.horizontal(|ui| {
        ui.label(
            RichText::new("句子结构")
                .size(12.5)
                .strong()
                .color(Color32::from_rgb(90, 102, 122)),
        );
    });
    ui.add_space(3.0);

    if let Some(lead) = &st.lead_clause {
        draw_sub_clause(ui, lead, jumped);
        ui.add_space(4.0);
    }

    let multi = st.clauses.len() > 1;
    for (idx, c) in st.clauses.iter().enumerate() {
        if idx > 0 {
            ui.add_space(5.0);
        }
        ui.horizontal(|ui| {
            if multi {
                let mut lab = c.label.clone().unwrap_or_else(|| format!("分句 {}", idx + 1));
                if let Some(conj) = &c.conj {
                    lab.push_str(&format!("（{conj}）"));
                }
                ui.label(
                    RichText::new(lab)
                        .size(11.5)
                        .strong()
                        .color(Color32::from_gray(110)),
                );
                ui.add_space(4.0);
            }
            egui::Frame::NONE
                .fill(Color32::from_rgb(219, 234, 254))
                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(147, 197, 253)))
                .corner_radius(egui::CornerRadius::same(6))
                .inner_margin(egui::Margin::symmetric(7, 2))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(c.pattern.as_str())
                            .size(12.0)
                            .strong()
                            .color(Color32::from_rgb(30, 64, 175)),
                    );
                });
            if !c.pattern_code.is_empty() {
                ui.label(
                    RichText::new(c.pattern_code.as_str())
                        .size(10.5)
                        .color(Color32::from_gray(135)),
                );
            }
        });
        ui.add_space(3.0);
        egui::Frame::NONE
            .fill(Color32::from_rgb(247, 249, 252))
            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(228, 233, 242)))
            .corner_radius(egui::CornerRadius::same(7))
            .inner_margin(egui::Margin::symmetric(8, 6))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                for (pi, (role, text)) in c.parts.iter().enumerate() {
                    if pi > 0 {
                        ui.add_space(3.0);
                    }
                    let (bg, fg) = role_style(role);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        ui.spacing_mut().item_spacing.y = 3.0;
                        egui::Frame::NONE
                            .fill(bg)
                            .corner_radius(egui::CornerRadius::same(5))
                            .inner_margin(egui::Margin::symmetric(6, 1))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(role.as_str())
                                        .size(11.0)
                                        .strong()
                                        .color(fg),
                                );
                            });
                        ui.add_space(6.0);
                        render_mixed_links(
                            ui,
                            text,
                            13.0,
                            Color32::from_rgb(30, 41, 59),
                            LINK_BLUE,
                            false,
                            jumped,
                        );
                    });
                }
            });
        if let Some(n) = &c.note {
            ui.add_space(2.0);
            ui.label(
                RichText::new(n.as_str())
                    .size(11.0)
                    .color(Color32::from_gray(135)),
            );
        }
    }

    if let Some(tail) = &st.tail_clause {
        ui.add_space(4.0);
        draw_sub_clause(ui, tail, jumped);
    }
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