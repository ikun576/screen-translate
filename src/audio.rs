//! 发音播放：下载有道发音 mp3 到临时文件，再用 MCI（winmm）异步播放。
//!
//! 注意：MCI 打开文件后会一直占着该文件直到 `close`。所以每次播放必须
//! 「先 stop + close 旧别名 → 删除旧文件 → 写入新的唯一文件名 → open → play」，
//! 否则第二次播放会因旧文件仍被占用而写文件失败，表现为只有第一次能响。

use std::ffi::c_void;
use std::io::Read;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::Duration;

#[link(name = "winmm")]
extern "system" {
    fn mciSendStringW(
        command: *const u16,
        return_string: *mut u16,
        return_length: u32,
        callback: *mut c_void,
    ) -> u32;
}

pub enum AudioCmd {
    /// 播放指定 URL（有道 dictvoice 音频）
    PlayUrl(String),
}

pub fn spawn_worker() -> Sender<AudioCmd> {
    let (tx, rx): (Sender<AudioCmd>, Receiver<AudioCmd>) = channel();
    std::thread::spawn(move || {
        let mut last_path: Option<PathBuf> = None;
        let mut seq: u64 = 0;
        while let Ok(mut cmd) = rx.recv() {
            // 连点多次时只播放最后一次请求，避免排队延迟
            while let Ok(newer) = rx.try_recv() {
                cmd = newer;
            }
            match cmd {
                AudioCmd::PlayUrl(url) => {
                    // 先关闭上一次的 MCI 会话并释放/删除旧临时文件
                    mci(&["stop stvoice", "close stvoice"]);
                    if let Some(p) = last_path.take() {
                        let _ = std::fs::remove_file(&p);
                    }
                    seq = seq.wrapping_add(1);
                    if let Some(p) = play_url(&url, seq) {
                        last_path = Some(p);
                    }
                }
            }
        }
    });
    tx
}

fn play_url(url: &str, seq: u64) -> Option<PathBuf> {
    let tls = match ureq::native_tls::TlsConnector::new() {
        Ok(t) => t,
        Err(e) => {
            eprintln!("[audio] 初始化 TLS 失败: {e}");
            return None;
        }
    };
    let agent = ureq::AgentBuilder::new()
        .tls_connector(std::sync::Arc::new(tls))
        .timeout_connect(Duration::from_secs(5))
        .timeout(Duration::from_secs(10))
        .build();
    let resp = match agent.get(url).call() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("[audio] 下载发音失败: {e}");
            return None;
        }
    };
    let mut bytes = Vec::new();
    if let Err(e) = resp.into_reader().read_to_end(&mut bytes) {
        eprintln!("[audio] 读取发音数据失败: {e}");
        return None;
    }
    if bytes.is_empty() {
        return None;
    }
    // 每次使用新的文件名，彻底避免旧文件被 MCI 占用导致的写入失败
    let path = std::env::temp_dir().join(format!("screen_translate_voice_{seq}.mp3"));
    if let Err(e) = std::fs::write(&path, &bytes) {
        eprintln!("[audio] 写入临时音频失败: {e}");
        return None;
    }
    let path_str = path.to_string_lossy().replace('"', "");
    let open_cmd = format!("open \"{path_str}\" type mpegvideo alias stvoice");
    let opened = unsafe {
        if mci_send(&open_cmd) == 0 {
            true
        } else {
            // 有些系统需指定 type mpegvideo 失败时退回不指定类型
            mci_send(&format!("open \"{path_str}\" alias stvoice")) == 0
        }
    };
    if !opened {
        eprintln!("[audio] MCI 打开音频失败");
        let _ = std::fs::remove_file(&path);
        return None;
    }
    if unsafe { mci_send("play stvoice") } != 0 {
        eprintln!("[audio] MCI 播放失败");
    }
    Some(path)
}

fn mci(cmds: &[&str]) {
    for c in cmds {
        unsafe {
            mci_send(c);
        }
    }
}

unsafe fn mci_send(cmd: &str) -> u32 {
    let wide: Vec<u16> = cmd.encode_utf16().chain(std::iter::once(0)).collect();
    mciSendStringW(wide.as_ptr(), std::ptr::null_mut(), 0, std::ptr::null_mut())
}