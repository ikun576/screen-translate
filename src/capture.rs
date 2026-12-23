//! 使用 GDI BitBlt 抓取主屏幕画面（BGRA 像素，自上而下）。

use std::ffi::c_void;
use std::ptr::null_mut;

#[link(name = "user32")]
extern "system" {
    fn GetDC(hwnd: *mut c_void) -> *mut c_void;
    fn ReleaseDC(hwnd: *mut c_void, hdc: *mut c_void) -> i32;
    fn GetSystemMetrics(index: i32) -> i32;
}

#[link(name = "gdi32")]
extern "system" {
    fn CreateCompatibleDC(hdc: *mut c_void) -> *mut c_void;
    fn CreateCompatibleBitmap(hdc: *mut c_void, cx: i32, cy: i32) -> *mut c_void;
    fn SelectObject(hdc: *mut c_void, obj: *mut c_void) -> *mut c_void;
    fn BitBlt(
        hdc_dst: *mut c_void,
        x: i32,
        y: i32,
        cx: i32,
        cy: i32,
        hdc_src: *mut c_void,
        x1: i32,
        y1: i32,
        rop: u32,
    ) -> i32;
    fn GetDIBits(
        hdc: *mut c_void,
        hbm: *mut c_void,
        start: u32,
        c_lines: u32,
        bits: *mut c_void,
        bmi: *mut BitmapInfo,
        usage: u32,
    ) -> i32;
    fn DeleteObject(obj: *mut c_void) -> i32;
    fn DeleteDC(hdc: *mut c_void) -> i32;
}

const SM_CXSCREEN: i32 = 0;
const SM_CYSCREEN: i32 = 1;
const SRCCOPY: u32 = 0x00CC_0020;
const CAPTUREBLT: u32 = 0x4000_0000;
const DIB_RGB_COLORS: u32 = 0;

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct BitmapInfoHeader {
    size: u32,
    width: i32,
    height: i32,
    planes: u16,
    bit_count: u16,
    compression: u32,
    size_image: u32,
    x_pels_per_meter: i32,
    y_pels_per_meter: i32,
    clr_used: u32,
    clr_important: u32,
}

#[repr(C)]
struct BitmapInfo {
    header: BitmapInfoHeader,
    colors: [u32; 3],
}

pub struct ScreenImage {
    pub width: usize,
    pub height: usize,
    /// BGRA，自上而下，每像素 4 字节
    pub bgra: Vec<u8>,
}

pub fn capture_primary_screen() -> Result<ScreenImage, String> {
    unsafe {
        let width = GetSystemMetrics(SM_CXSCREEN);
        let height = GetSystemMetrics(SM_CYSCREEN);
        if width <= 0 || height <= 0 {
            return Err("无法获取屏幕尺寸".to_string());
        }
        let hdc_screen = GetDC(null_mut());
        if hdc_screen.is_null() {
            return Err("GetDC 失败".to_string());
        }
        let hdc_mem = CreateCompatibleDC(hdc_screen);
        if hdc_mem.is_null() {
            ReleaseDC(null_mut(), hdc_screen);
            return Err("CreateCompatibleDC 失败".to_string());
        }
        let hbmp = CreateCompatibleBitmap(hdc_screen, width, height);
        if hbmp.is_null() {
            DeleteDC(hdc_mem);
            ReleaseDC(null_mut(), hdc_screen);
            return Err("CreateCompatibleBitmap 失败".to_string());
        }
        let old = SelectObject(hdc_mem, hbmp);
        let blt = BitBlt(
            hdc_mem,
            0,
            0,
            width,
            height,
            hdc_screen,
            0,
            0,
            SRCCOPY | CAPTUREBLT,
        );
        // GetDIBits 要求位图不能被选入 DC
        SelectObject(hdc_mem, old);

        let mut buf = vec![0u8; width as usize * height as usize * 4];
        let mut info = BitmapInfo {
            header: BitmapInfoHeader {
                size: std::mem::size_of::<BitmapInfoHeader>() as u32,
                width,
                height: -height, // 负值 = 自上而下
                planes: 1,
                bit_count: 32,
                compression: 0, // BI_RGB
                ..Default::default()
            },
            colors: [0; 3],
        };
        let lines = if blt != 0 {
            GetDIBits(
                hdc_mem,
                hbmp,
                0,
                height as u32,
                buf.as_mut_ptr() as *mut c_void,
                &mut info,
                DIB_RGB_COLORS,
            )
        } else {
            0
        };

        DeleteObject(hbmp);
        DeleteDC(hdc_mem);
        ReleaseDC(null_mut(), hdc_screen);

        if blt == 0 {
            return Err("BitBlt 抓屏失败".to_string());
        }
        if lines == 0 {
            return Err("GetDIBits 读取像素失败".to_string());
        }
        Ok(ScreenImage {
            width: width as usize,
            height: height as usize,
            bgra: buf,
        })
    }
}