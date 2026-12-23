//! 读取 Windows 剪贴板中的文本（用于“右键直接粘贴”）。

use std::ffi::c_void;

const CF_UNICODETEXT: u32 = 13;

#[link(name = "user32")]
extern "system" {
    fn OpenClipboard(hwnd: isize) -> i32;
    fn CloseClipboard() -> i32;
    fn IsClipboardFormatAvailable(format: u32) -> i32;
    fn GetClipboardData(format: u32) -> isize;
}

#[link(name = "kernel32")]
extern "system" {
    fn GlobalLock(mem: isize) -> *const c_void;
    fn GlobalUnlock(mem: isize) -> i32;
}

/// 读取剪贴板文本；剪贴板被其他程序短暂占用时会重试几次。
pub fn get_text() -> Option<String> {
    unsafe {
        let mut opened = false;
        for _ in 0..10 {
            if OpenClipboard(0) != 0 {
                opened = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(12));
        }
        if !opened {
            return None;
        }
        let result = (|| {
            if IsClipboardFormatAvailable(CF_UNICODETEXT) == 0 {
                return None;
            }
            let handle = GetClipboardData(CF_UNICODETEXT);
            if handle == 0 {
                return None;
            }
            let ptr = GlobalLock(handle) as *const u16;
            if ptr.is_null() {
                return None;
            }
            let mut len = 0usize;
            while *ptr.add(len) != 0 {
                len += 1;
                if len > 2_000_000 {
                    break;
                }
            }
            let slice = std::slice::from_raw_parts(ptr, len);
            let s = String::from_utf16_lossy(slice);
            GlobalUnlock(handle);
            Some(s)
        })();
        CloseClipboard();
        result.and_then(|s| {
            let t = s.trim_matches(|c| c == '\r' || c == '\n' || c == ' ' || c == '\t');
            if t.is_empty() {
                None
            } else {
                Some(t.to_string())
            }
        })
    }
}