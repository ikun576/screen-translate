//! 通过 Windows 系统媒体传输控件（SMTC）在取词时自动暂停正在播放的视频，退出取词后恢复播放。
//! 支持浏览器（Chrome / Edge 等）、系统媒体播放器以及接入了 SMTC 的视频客户端。

use std::ffi::c_void;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::thread;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession, GlobalSystemMediaTransportControlsSessionManager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus,
};

#[link(name = "ole32")]
extern "system" {
    fn CoInitializeEx(reserved: *mut c_void, coinit: u32) -> i32;
    fn CoUninitialize();
}

pub enum MediaCmd {
    /// 尝试暂停当前正在播放的媒体会话，完成后通过回调返回是否成功暂停
    Pause(Sender<bool>),
    /// 恢复之前被暂停的媒体会话
    Resume,
}

/// 启动媒体控制工作线程（独立 MTA 线程，避免阻塞界面与不同 STA 线程的异步问题）
pub fn spawn_worker() -> Sender<MediaCmd> {
    let (tx, rx) = channel::<MediaCmd>();
    thread::spawn(move || {
        let hr = unsafe { CoInitializeEx(std::ptr::null_mut(), 0x0) };
        let mut paused: Option<GlobalSystemMediaTransportControlsSession> = None;
        worker_loop(rx, &mut paused);
        if hr >= 0 {
            unsafe { CoUninitialize() };
        }
    });
    tx
}

fn worker_loop(rx: Receiver<MediaCmd>, paused: &mut Option<GlobalSystemMediaTransportControlsSession>) {
    while let Ok(cmd) = rx.recv() {
        match cmd {
            MediaCmd::Pause(reply) => {
                // 上一次暂停还没恢复就再次取词：先把旧会话恢复，再处理新会话
                if let Some(old) = paused.take() {
                    let _ = try_play(&old);
                }
                match find_playing_session() {
                    Some(session) => {
                        let ok = match session.TryPauseAsync() {
                            Ok(op) => op.get().unwrap_or(false),
                            Err(_) => false,
                        };
                        let app = session
                            .SourceAppUserModelId()
                            .map(|s| s.to_string())
                            .unwrap_or_default();
                        crate::debug_log(&format!(
                            "media pause: app={app:?} paused={ok}"
                        ));
                        if ok {
                            *paused = Some(session);
                        }
                        let _ = reply.send(ok);
                    }
                    None => {
                        crate::debug_log("media pause: no playing session");
                        let _ = reply.send(false);
                    }
                }
            }
            MediaCmd::Resume => {
                if let Some(session) = paused.take() {
                    let ok = try_play(&session);
                    crate::debug_log(&format!("media resume: ok={ok}"));
                }
            }
        }
    }
}

fn find_playing_session() -> Option<GlobalSystemMediaTransportControlsSession> {
    let manager = GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
        .ok()?
        .get()
        .ok()?;
    if let Ok(sessions) = manager.GetSessions() {
        let n = sessions.Size().unwrap_or(0);
        for i in 0..n {
            if let Ok(s) = sessions.GetAt(i) {
                if is_playing(&s) {
                    return Some(s);
                }
            }
        }
    }
    // 兜底：当前活动会话
    if let Ok(s) = manager.GetCurrentSession() {
        if is_playing(&s) {
            return Some(s);
        }
    }
    None
}

fn is_playing(session: &GlobalSystemMediaTransportControlsSession) -> bool {
    session
        .GetPlaybackInfo()
        .ok()
        .and_then(|info| info.PlaybackStatus().ok())
        .map(|st| st == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing)
        .unwrap_or(false)
}

fn try_play(session: &GlobalSystemMediaTransportControlsSession) -> bool {
    match session.TryPlayAsync() {
        Ok(op) => op.get().unwrap_or(false),
        Err(_) => false,
    }
}