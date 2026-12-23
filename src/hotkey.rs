//! 快捷键字符串解析 / 显示，例如 "Ctrl+Shift+D"、"Alt+Q"、"F8"。

use global_hotkey::hotkey::{Code, HotKey, Modifiers};

fn parse_mod(tok: &str) -> Option<Modifiers> {
    match tok {
        "ctrl" | "control" | "ctl" => Some(Modifiers::CONTROL),
        "alt" => Some(Modifiers::ALT),
        "shift" => Some(Modifiers::SHIFT),
        "win" | "super" | "meta" | "cmd" | "command" => Some(Modifiers::SUPER),
        _ => None,
    }
}

fn mod_name(m: Modifiers) -> &'static str {
    if m == Modifiers::CONTROL {
        "Ctrl"
    } else if m == Modifiers::ALT {
        "Alt"
    } else if m == Modifiers::SHIFT {
        "Shift"
    } else {
        "Win"
    }
}

pub fn parse_key(tok: &str) -> Option<Code> {
    let t = tok.trim();
    let lower = t.to_ascii_lowercase();
    if t.chars().count() == 1 {
        let c = t.chars().next().unwrap();
        if c.is_ascii_alphabetic() {
            return letter_code(c);
        }
        if c.is_ascii_digit() {
            return digit_code(c);
        }
        return match c {
            '`' | '~' => Some(Code::Backquote),
            '-' | '_' => Some(Code::Minus),
            '=' | '+' => Some(Code::Equal),
            '[' | '{' => Some(Code::BracketLeft),
            ']' | '}' => Some(Code::BracketRight),
            '\\' | '|' => Some(Code::Backslash),
            ';' | ':' => Some(Code::Semicolon),
            '\'' | '"' => Some(Code::Quote),
            ',' | '<' => Some(Code::Comma),
            '.' | '>' => Some(Code::Period),
            '/' | '?' => Some(Code::Slash),
            _ => None,
        };
    }
    match lower.as_str() {
        "space" => Some(Code::Space),
        "tab" => Some(Code::Tab),
        "enter" | "return" => Some(Code::Enter),
        "esc" | "escape" => Some(Code::Escape),
        "backspace" => Some(Code::Backspace),
        "delete" | "del" => Some(Code::Delete),
        "insert" | "ins" => Some(Code::Insert),
        "home" => Some(Code::Home),
        "end" => Some(Code::End),
        "pageup" | "pgup" => Some(Code::PageUp),
        "pagedown" | "pgdn" => Some(Code::PageDown),
        "up" | "arrowup" => Some(Code::ArrowUp),
        "down" | "arrowdown" => Some(Code::ArrowDown),
        "left" | "arrowleft" => Some(Code::ArrowLeft),
        "right" | "arrowright" => Some(Code::ArrowRight),
        "printscreen" | "prtsc" | "prtscn" => Some(Code::PrintScreen),
        "pause" => Some(Code::Pause),
        "capslock" | "caps" => Some(Code::CapsLock),
        "backquote" | "grave" | "`" => Some(Code::Backquote),
        "minus" | "-" => Some(Code::Minus),
        "equal" | "equals" | "=" => Some(Code::Equal),
        "bracketleft" | "[" => Some(Code::BracketLeft),
        "bracketright" | "]" => Some(Code::BracketRight),
        "backslash" | "\\" => Some(Code::Backslash),
        "semicolon" | ";" => Some(Code::Semicolon),
        "quote" | "'" => Some(Code::Quote),
        "comma" | "," => Some(Code::Comma),
        "period" | "dot" | "." => Some(Code::Period),
        "slash" | "/" => Some(Code::Slash),
        _ => f_key(&lower),
    }
}

fn f_key(lower: &str) -> Option<Code> {
    let n: u8 = lower.strip_prefix('f')?.parse().ok()?;
    Some(match n {
        1 => Code::F1,
        2 => Code::F2,
        3 => Code::F3,
        4 => Code::F4,
        5 => Code::F5,
        6 => Code::F6,
        7 => Code::F7,
        8 => Code::F8,
        9 => Code::F9,
        10 => Code::F10,
        11 => Code::F11,
        12 => Code::F12,
        13 => Code::F13,
        14 => Code::F14,
        15 => Code::F15,
        16 => Code::F16,
        17 => Code::F17,
        18 => Code::F18,
        19 => Code::F19,
        20 => Code::F20,
        21 => Code::F21,
        22 => Code::F22,
        23 => Code::F23,
        24 => Code::F24,
        _ => return None,
    })
}

fn letter_code(c: char) -> Option<Code> {
    Some(match c.to_ascii_uppercase() {
        'A' => Code::KeyA,
        'B' => Code::KeyB,
        'C' => Code::KeyC,
        'D' => Code::KeyD,
        'E' => Code::KeyE,
        'F' => Code::KeyF,
        'G' => Code::KeyG,
        'H' => Code::KeyH,
        'I' => Code::KeyI,
        'J' => Code::KeyJ,
        'K' => Code::KeyK,
        'L' => Code::KeyL,
        'M' => Code::KeyM,
        'N' => Code::KeyN,
        'O' => Code::KeyO,
        'P' => Code::KeyP,
        'Q' => Code::KeyQ,
        'R' => Code::KeyR,
        'S' => Code::KeyS,
        'T' => Code::KeyT,
        'U' => Code::KeyU,
        'V' => Code::KeyV,
        'W' => Code::KeyW,
        'X' => Code::KeyX,
        'Y' => Code::KeyY,
        'Z' => Code::KeyZ,
        _ => return None,
    })
}

fn digit_code(c: char) -> Option<Code> {
    Some(match c {
        '0' => Code::Digit0,
        '1' => Code::Digit1,
        '2' => Code::Digit2,
        '3' => Code::Digit3,
        '4' => Code::Digit4,
        '5' => Code::Digit5,
        '6' => Code::Digit6,
        '7' => Code::Digit7,
        '8' => Code::Digit8,
        '9' => Code::Digit9,
        _ => return None,
    })
}

pub fn is_function_key(code: Code) -> bool {
    matches!(
        code,
        Code::F1
            | Code::F2
            | Code::F3
            | Code::F4
            | Code::F5
            | Code::F6
            | Code::F7
            | Code::F8
            | Code::F9
            | Code::F10
            | Code::F11
            | Code::F12
            | Code::F13
            | Code::F14
            | Code::F15
            | Code::F16
            | Code::F17
            | Code::F18
            | Code::F19
            | Code::F20
            | Code::F21
            | Code::F22
            | Code::F23
            | Code::F24
    )
}

fn key_display(code: Code) -> String {
    let name = format!("{code:?}");
    if let Some(letter) = name.strip_prefix("Key") {
        if letter.len() == 1 {
            return letter.to_string();
        }
    }
    if let Some(digit) = name.strip_prefix("Digit") {
        if digit.len() == 1 {
            return digit.to_string();
        }
    }
    match code {
        Code::Backquote => "`".to_string(),
        Code::Minus => "-".to_string(),
        Code::Equal => "=".to_string(),
        Code::BracketLeft => "[".to_string(),
        Code::BracketRight => "]".to_string(),
        Code::Backslash => "\\".to_string(),
        Code::Semicolon => ";".to_string(),
        Code::Quote => "'".to_string(),
        Code::Comma => ",".to_string(),
        Code::Period => ".".to_string(),
        Code::Slash => "/".to_string(),
        Code::Space => "Space".to_string(),
        Code::Tab => "Tab".to_string(),
        Code::Enter => "Enter".to_string(),
        Code::Escape => "Esc".to_string(),
        Code::Backspace => "Backspace".to_string(),
        Code::Delete => "Delete".to_string(),
        Code::Insert => "Insert".to_string(),
        Code::Home => "Home".to_string(),
        Code::End => "End".to_string(),
        Code::PageUp => "PageUp".to_string(),
        Code::PageDown => "PageDown".to_string(),
        Code::ArrowUp => "↑".to_string(),
        Code::ArrowDown => "↓".to_string(),
        Code::ArrowLeft => "←".to_string(),
        Code::ArrowRight => "→".to_string(),
        Code::PrintScreen => "PrintScreen".to_string(),
        Code::Pause => "Pause".to_string(),
        Code::CapsLock => "CapsLock".to_string(),
        _ => name,
    }
}

pub fn format_display(mods: &Modifiers, code: Code) -> String {
    let mut parts: Vec<String> = Vec::new();
    for m in [Modifiers::CONTROL, Modifiers::ALT, Modifiers::SHIFT, Modifiers::SUPER] {
        if mods.contains(m) {
            parts.push(mod_name(m).to_string());
        }
    }
    parts.push(key_display(code));
    parts.join("+")
}

pub fn parse_hotkey(input: &str) -> Result<(HotKey, String), String> {
    let tokens: Vec<&str> = input
        .split('+')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if tokens.is_empty() {
        return Err("快捷键不能为空".to_string());
    }
    let mut mods = Modifiers::empty();
    let mut code: Option<Code> = None;
    for tok in tokens {
        let lower = tok.to_ascii_lowercase();
        if let Some(m) = parse_mod(&lower) {
            mods |= m;
            continue;
        }
        if code.is_some() {
            return Err(format!("快捷键里有多个主键：{input}"));
        }
        code = Some(parse_key(tok).ok_or_else(|| format!("无法识别的按键：{tok}"))?);
    }
    let code = code.ok_or_else(|| format!("快捷键缺少主键：{input}"))?;
    let hk = HotKey::new(if mods.is_empty() { None } else { Some(mods) }, code);
    Ok((hk, format_display(&mods, code)))
}