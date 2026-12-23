//! 桌面悬浮球：一个置顶、不抢焦点的圆形小按钮，点击即可启动屏幕取词，可拖动位置。
//! 使用原生 Win32 窗口（WS_EX_NOACTIVATE），因此点击时不会把前台视频/浏览器切走。

use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::mpsc::channel;
use std::sync::OnceLock;

const WIN_W: i32 = 56;
const WIN_H: i32 = 56;

const WS_POPUP: u32 = 0x8000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WS_EX_TOPMOST: u32 = 0x0000_0008;
const WS_EX_TOOLWINDOW: u32 = 0x0000_0080;
const WS_EX_NOACTIVATE: u32 = 0x0800_0000;

const WM_DESTROY: u32 = 0x0002;
const WM_PAINT: u32 = 0x000F;
const WM_ERASEBKGND: u32 = 0x0014;
const WM_LBUTTONDOWN: u32 = 0x0201;
const WM_MOUSEMOVE: u32 = 0x0200;
const WM_LBUTTONUP: u32 = 0x0202;
const WM_CAPTURECHANGED: u32 = 0x0215;

const SW_HIDE: i32 = 0;
const SW_SHOWNOACTIVATE: i32 = 4;
const HWND_TOPMOST: isize = -1;
const SWP_NOSIZE: u32 = 0x0001;
const SWP_NOACTIVATE: u32 = 0x0010;
const DT_CENTER: u32 = 0x0001;
const DT_VCENTER: u32 = 0x0004;
const DT_SINGLELINE: u32 = 0x0020;

static CLICKED: AtomicBool = AtomicBool::new(false);
/// 用于在 wndproc 收到点击/拖动时直接唤醒 egui，代替主线程 30ms 轮询线程
static REPAINT_CTX: OnceLock<eframe::egui::Context> = OnceLock::new();

fn wake_ui() {
    if let Some(ctx) = REPAINT_CTX.get() {
        ctx.request_repaint();
    }
}
static DRAGGING: AtomicBool = AtomicBool::new(false);
static MOVED: AtomicBool = AtomicBool::new(false);
static START_CUR_X: AtomicI32 = AtomicI32::new(0);
static START_CUR_Y: AtomicI32 = AtomicI32::new(0);
static START_WIN_X: AtomicI32 = AtomicI32::new(0);
static START_WIN_Y: AtomicI32 = AtomicI32::new(0);

#[repr(C)]
struct POINT {
    x: i32,
    y: i32,
}

#[repr(C)]
struct RECT {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
struct WNDCLASSW {
    style: u32,
    lpfn_wnd_proc: usize,
    cb_cls_extra: i32,
    cb_wnd_extra: i32,
    h_instance: isize,
    h_icon: isize,
    h_cursor: isize,
    h_br_background: isize,
    lpsz_menu_name: *const u16,
    lpsz_class_name: *const u16,
}

#[repr(C)]
struct MSG {
    hwnd: isize,
    message: u32,
    w_param: usize,
    l_param: isize,
    time: u32,
    pt: POINT,
    l_private: u32,
}

#[repr(C)]
struct PAINTSTRUCT {
    hdc: isize,
    f_erase: i32,
    rc_paint: RECT,
    f_restore: i32,
    f_inc_update: i32,
    rgb_reserved: [u8; 32],
}

#[link(name = "user32")]
extern "system" {
    fn RegisterClassW(wc: *const WNDCLASSW) -> u16;
    fn CreateWindowExW(
        ex_style: u32,
        class_name: *const u16,
        window_name: *const u16,
        style: u32,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        parent: isize,
        menu: isize,
        instance: isize,
        param: *mut std::ffi::c_void,
    ) -> isize;
    fn DefWindowProcW(hwnd: isize, msg: u32, w: usize, l: isize) -> isize;
    fn GetMessageW(msg: *mut MSG, hwnd: isize, min: u32, max: u32) -> i32;
    fn TranslateMessage(msg: *const MSG) -> i32;
    fn DispatchMessageW(msg: *const MSG) -> isize;
    fn PostQuitMessage(code: i32);
    fn ShowWindow(hwnd: isize, cmd: i32) -> i32;
    fn SetWindowPos(
        hwnd: isize,
        after: isize,
        x: i32,
        y: i32,
        cx: i32,
        cy: i32,
        flags: u32,
    ) -> i32;
    fn GetCursorPos(pt: *mut POINT) -> i32;
    fn SetCapture(hwnd: isize) -> isize;
    fn ReleaseCapture() -> i32;
    fn BeginPaint(hwnd: isize, ps: *mut PAINTSTRUCT) -> isize;
    fn EndPaint(hwnd: isize, ps: *const PAINTSTRUCT) -> i32;
    fn FillRect(hdc: isize, rc: *const RECT, brush: isize) -> i32;
    fn GetClientRect(hwnd: isize, rc: *mut RECT) -> i32;
    fn GetWindowRect(hwnd: isize, rc: *mut RECT) -> i32;
    fn DrawTextW(hdc: isize, text: *const u16, len: i32, rc: *mut RECT, fmt: u32) -> i32;
    fn SetBkMode(hdc: isize, mode: i32) -> i32;
    fn SetTextColor(hdc: isize, color: u32) -> u32;
    fn LoadCursorW(instance: isize, name: *const u16) -> isize;
    fn SetWindowRgn(hwnd: isize, rgn: isize, redraw: i32) -> i32;
    fn InvalidateRect(hwnd: isize, rc: *const RECT, erase: i32) -> i32;
    fn GetSystemMetrics(index: i32) -> i32;
}

#[link(name = "gdi32")]
extern "system" {
    fn CreateSolidBrush(color: u32) -> isize;
    fn DeleteObject(obj: isize) -> i32;
    fn CreateFontW(
        height: i32,
        width: i32,
        escapement: i32,
        orientation: i32,
        weight: i32,
        italic: u32,
        underline: u32,
        strike_out: u32,
        charset: u32,
        out_precision: u32,
        clip_precision: u32,
        quality: u32,
        pitch: u32,
        face: *const u16,
    ) -> isize;
    fn SelectObject(hdc: isize, obj: isize) -> isize;
    fn CreateRoundRectRgn(x1: i32, y1: i32, x2: i32, y2: i32, w: i32, h: i32) -> isize;
}

#[link(name = "kernel32")]
extern "system" {
    fn GetModuleHandleW(name: *const u16) -> isize;
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn pos_file() -> std::path::PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("ScreenTranslate").join("floater_pos.txt")
}

fn load_pos() -> (i32, i32) {
    unsafe {
        let default = (GetSystemMetrics(0) - WIN_W - 22, 240);
        if let Ok(s) = std::fs::read_to_string(pos_file()) {
            let parts: Vec<&str> = s.trim().split(',').collect();
            if parts.len() == 2 {
                if let (Ok(x), Ok(y)) =
                    (parts[0].trim().parse::<i32>(), parts[1].trim().parse::<i32>())
                {
                    let sw = GetSystemMetrics(0);
                    let sh = GetSystemMetrics(1);
                    return (
                        x.clamp(0, (sw - WIN_W).max(0)),
                        y.clamp(0, (sh - WIN_H).max(0)),
                    );
                }
            }
        }
        default
    }
}

fn save_pos(x: i32, y: i32) {
    let p = pos_file();
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(p, format!("{x},{y}"));
}

unsafe extern "system" fn wndproc(hwnd: isize, msg: u32, w: usize, l: isize) -> isize {
    match msg {
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            let mut rc = RECT {
                left: 0,
                top: 0,
                right: WIN_W,
                bottom: WIN_H,
            };
            GetClientRect(hwnd, &mut rc);
            let brush = CreateSolidBrush(0x00EB_6325); // RGB(37, 99, 235)
            FillRect(hdc, &rc, brush);
            DeleteObject(brush);

            // 白色“译”字
            let face = wide("Microsoft YaHei UI");
            let font = CreateFontW(
                -26, 0, 0, 0, 700, 0, 0, 0, 1, 0, 0, 5, 0, face.as_ptr(),
            );
            let old_font = SelectObject(hdc, font);
            SetBkMode(hdc, 1); // TRANSPARENT
            SetTextColor(hdc, 0x00FF_FFFF);
            let text: [u16; 2] = [0x8B_D1, 0]; // “译”
            let mut trc = rc;
            DrawTextW(
                hdc,
                text.as_ptr(),
                1,
                &mut trc,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
            SelectObject(hdc, old_font);
            DeleteObject(font);
            EndPaint(hwnd, &ps);
            0
        }
        WM_ERASEBKGND => 1,
        WM_LBUTTONDOWN => {
            let mut cur = POINT { x: 0, y: 0 };
            let mut wr = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            GetCursorPos(&mut cur);
            GetWindowRect(hwnd, &mut wr);
            START_CUR_X.store(cur.x, Ordering::SeqCst);
            START_CUR_Y.store(cur.y, Ordering::SeqCst);
            START_WIN_X.store(wr.left, Ordering::SeqCst);
            START_WIN_Y.store(wr.top, Ordering::SeqCst);
            MOVED.store(false, Ordering::SeqCst);
            DRAGGING.store(true, Ordering::SeqCst);
            SetCapture(hwnd);
            0
        }
        WM_MOUSEMOVE => {
            if DRAGGING.load(Ordering::SeqCst) {
                let mut cur = POINT { x: 0, y: 0 };
                GetCursorPos(&mut cur);
                let dx = cur.x - START_CUR_X.load(Ordering::SeqCst);
                let dy = cur.y - START_CUR_Y.load(Ordering::SeqCst);
                if !MOVED.load(Ordering::SeqCst) && (dx.abs() + dy.abs() > 4) {
                    MOVED.store(true, Ordering::SeqCst);
                }
                if MOVED.load(Ordering::SeqCst) {
                    let nx = START_WIN_X.load(Ordering::SeqCst) + dx;
                    let ny = START_WIN_Y.load(Ordering::SeqCst) + dy;
                    SetWindowPos(
                        hwnd,
                        HWND_TOPMOST,
                        nx,
                        ny,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOACTIVATE,
                    );
                    // 拖动时让打开的搜索框跟随移动
                    wake_ui();
                }
            }
            0
        }
        WM_LBUTTONUP => {
            if DRAGGING.swap(false, Ordering::SeqCst) {
                ReleaseCapture();
                if MOVED.swap(false, Ordering::SeqCst) {
                    let mut wr = RECT {
                        left: 0,
                        top: 0,
                        right: 0,
                        bottom: 0,
                    };
                    GetWindowRect(hwnd, &mut wr);
                    save_pos(wr.left, wr.top);
                } else {
                    CLICKED.store(true, Ordering::SeqCst);
                    wake_ui();
                }
            }
            0
        }
        WM_CAPTURECHANGED => {
            DRAGGING.store(false, Ordering::SeqCst);
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, w, l),
    }
}

/// 启动悬浮球消息线程，返回悬浮球窗口句柄。
pub fn spawn(visible: bool, ctx: eframe::egui::Context) -> isize {
    let _ = REPAINT_CTX.set(ctx);
    let (tx, rx) = channel::<isize>();
    std::thread::spawn(move || unsafe {
        let h_instance = GetModuleHandleW(std::ptr::null());
        let class_name = wide("ScreenTranslateFloater");
        let wc = WNDCLASSW {
            style: 0,
            lpfn_wnd_proc: wndproc as *const () as usize,
            cb_cls_extra: 0,
            cb_wnd_extra: 0,
            h_instance,
            h_icon: 0,
            h_cursor: LoadCursorW(0, 32649 as *const u16), // IDC_HAND
            h_br_background: 0,
            lpsz_menu_name: std::ptr::null(),
            lpsz_class_name: class_name.as_ptr(),
        };
        let _ = RegisterClassW(&wc);
        let (x, y) = load_pos();
        let title = wide("屏幕取词翻译悬浮球");
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_POPUP | if visible { WS_VISIBLE } else { 0 },
            x,
            y,
            WIN_W,
            WIN_H,
            0,
            0,
            h_instance,
            std::ptr::null_mut(),
        );
        let rgn = CreateRoundRectRgn(0, 0, WIN_W + 1, WIN_H + 1, WIN_W, WIN_H);
        if rgn != 0 && hwnd != 0 {
            SetWindowRgn(hwnd, rgn, 0);
        }
        let _ = tx.send(hwnd);
        if hwnd == 0 {
            return;
        }
        if visible {
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            InvalidateRect(hwnd, std::ptr::null(), 1);
        }
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, 0, 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    });
    rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap_or(0)
}

/// 悬浮球窗口在屏幕上的位置与大小（物理像素）：(x, y, w, h)
pub fn window_rect(hwnd: isize) -> Option<(i32, i32, i32, i32)> {
    if hwnd == 0 {
        return None;
    }
    unsafe {
        let mut r = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        if GetWindowRect(hwnd, &mut r) != 0 && r.right > r.left && r.bottom > r.top {
            Some((r.left, r.top, r.right - r.left, r.bottom - r.top))
        } else {
            None
        }
    }
}

/// 主屏幕尺寸（物理像素）
pub fn screen_size() -> (i32, i32) {
    unsafe { (GetSystemMetrics(0), GetSystemMetrics(1)) }
}

pub fn set_visible(hwnd: isize, visible: bool) {
    if hwnd == 0 {
        return;
    }
    unsafe {
        if visible {
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            InvalidateRect(hwnd, std::ptr::null(), 1);
        } else {
            ShowWindow(hwnd, SW_HIDE);
        }
    }
}

/// 取走并清除一次点击事件
pub fn take_clicked() -> bool {
    CLICKED.swap(false, Ordering::SeqCst)
}