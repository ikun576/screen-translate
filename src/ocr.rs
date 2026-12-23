//! Windows 自带 OCR（Windows.Media.Ocr）识别屏幕文字，返回带坐标的单词列表。

use std::ffi::c_void;
use std::ptr::null_mut;
use windows::core::HSTRING;
use windows::Globalization::Language;
use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Security::Cryptography::CryptographicBuffer;

#[link(name = "ole32")]
extern "system" {
    fn CoInitializeEx(reserved: *mut c_void, coinit: u32) -> i32;
}

#[derive(Clone, Debug)]
pub struct OcrWord {
    pub text: String,
    /// 原始截图坐标系（像素）中的外接矩形
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// 所属文本行序号（用于按阅读顺序排序）
    pub line: usize,
}

pub struct OcrMsg {
    pub gen: u64,
    pub result: Result<Vec<OcrWord>, String>,
}

pub fn recognize(
    bgra: &[u8],
    width: usize,
    height: usize,
    scale: f32,
) -> Result<Vec<OcrWord>, String> {
    unsafe {
        // 0x0 = COINIT_MULTITHREADED
        let _ = CoInitializeEx(null_mut(), 0);
    }

    let scale = if scale.is_finite() && scale > 1.05 {
        scale.clamp(1.0, 3.0)
    } else {
        1.0
    };
    let (data, ow, oh) = if scale > 1.05 && bgra.len() >= width * height * 4 {
        upscale_bgra(bgra, width, height, scale)
    } else {
        (bgra.to_vec(), width, height)
    };

    let engine = create_engine()?;
    let buffer = CryptographicBuffer::CreateFromByteArray(&data)
        .map_err(|e| format!("创建图像缓冲区失败: {e}"))?;
    let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
        &buffer,
        BitmapPixelFormat::Bgra8,
        ow as i32,
        oh as i32,
    )
    .map_err(|e| format!("创建 SoftwareBitmap 失败: {e}"))?;
    let result = engine
        .RecognizeAsync(&bitmap)
        .map_err(|e| format!("OCR 调用失败: {e}"))?
        .get()
        .map_err(|e| format!("OCR 识别失败: {e}"))?;

    let lines = result.Lines().map_err(|e| format!("读取 OCR 结果失败: {e}"))?;
    let line_count = lines.Size().map_err(|e| e.to_string())?;
    let inv = 1.0 / scale;
    let mut words = Vec::new();
    for li in 0..line_count {
        let line = lines.GetAt(li).map_err(|e| e.to_string())?;
        let line_words = line.Words().map_err(|e| e.to_string())?;
        let wc = line_words.Size().map_err(|e| e.to_string())?;
        for wi in 0..wc {
            let word = line_words.GetAt(wi).map_err(|e| e.to_string())?;
            let text = word.Text().map_err(|e| e.to_string())?.to_string();
            if text.trim().is_empty() {
                continue;
            }
            let r = word.BoundingRect().map_err(|e| e.to_string())?;
            words.push(OcrWord {
                text,
                x: r.X * inv,
                y: r.Y * inv,
                w: r.Width * inv,
                h: r.Height * inv,
                line: li as usize,
            });
        }
    }
    Ok(words)
}

fn create_engine() -> Result<OcrEngine, String> {
    if let Ok(lang) = Language::CreateLanguage(&HSTRING::from("en-US")) {
        if let Ok(engine) = OcrEngine::TryCreateFromLanguage(&lang) {
            return Ok(engine);
        }
    }
    if let Ok(engine) = OcrEngine::TryCreateFromUserProfileLanguages() {
        return Ok(engine);
    }
    Err("无法创建 OCR 引擎，请确认 Windows 已安装英文语言包（设置 → 时间和语言 → 语言）".to_string())
}

/// 双线性放大 BGRA 图像，放大后的小字号文字更容易被 OCR 正确识别。
fn upscale_bgra(src: &[u8], sw: usize, sh: usize, factor: f32) -> (Vec<u8>, usize, usize) {
    let dw = ((sw as f32 * factor).round() as usize).max(1);
    let dh = ((sh as f32 * factor).round() as usize).max(1);
    let mut dst = vec![0u8; dw * dh * 4];
    let fx = sw as f32 / dw as f32;
    let fy = sh as f32 / dh as f32;
    for y in 0..dh {
        let syf = (y as f32 + 0.5) * fy - 0.5;
        let y0 = (syf.floor().max(0.0) as usize).min(sh - 1);
        let y1 = (y0 + 1).min(sh - 1);
        let ty = (syf - y0 as f32).clamp(0.0, 1.0);
        for x in 0..dw {
            let sxf = (x as f32 + 0.5) * fx - 0.5;
            let x0 = (sxf.floor().max(0.0) as usize).min(sw - 1);
            let x1 = (x0 + 1).min(sw - 1);
            let tx = (sxf - x0 as f32).clamp(0.0, 1.0);
            let i00 = (y0 * sw + x0) * 4;
            let i10 = (y0 * sw + x1) * 4;
            let i01 = (y1 * sw + x0) * 4;
            let i11 = (y1 * sw + x1) * 4;
            let o = (y * dw + x) * 4;
            for c in 0..4 {
                let top = src[i00 + c] as f32 * (1.0 - tx) + src[i10 + c] as f32 * tx;
                let bot = src[i01 + c] as f32 * (1.0 - tx) + src[i11 + c] as f32 * tx;
                dst[o + c] = (top * (1.0 - ty) + bot * ty).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    (dst, dw, dh)
}