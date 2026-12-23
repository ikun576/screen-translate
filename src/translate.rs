//! 翻译查询：单词走有道词典接口，整句走 MyMemory 免费接口（带 HTML 实体解码）。

use serde_json::Value;
use std::time::Duration;

#[derive(Clone, Debug)]
pub enum Query {
    Word(String),
    Sentence(String),
}

#[derive(Clone, Debug, Default)]
pub struct WordResult {
    pub word: String,
    pub us_phone: Option<String>,
    pub uk_phone: Option<String>,
    pub lines: Vec<String>,
    pub translation: Option<String>,
    pub source: String,
}

#[derive(Clone, Debug)]
pub enum LookupOutcome {
    Word(WordResult),
    Sentence {
        source_text: String,
        translation: String,
        engine: String,
    },
    Error(String),
}

fn agent() -> ureq::Agent {
    let tls = ureq::native_tls::TlsConnector::new().expect("初始化系统 TLS 失败");
    ureq::AgentBuilder::new()
        .tls_connector(std::sync::Arc::new(tls))
        .timeout_connect(Duration::from_secs(6))
        .timeout(Duration::from_secs(12))
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) ScreenTranslate/0.1")
        .build()
}

pub fn lookup(query: &Query) -> LookupOutcome {
    match query {
        Query::Word(w) => lookup_word(w),
        Query::Sentence(s) => lookup_sentence(s),
    }
}

fn lookup_word(word: &str) -> LookupOutcome {
    let word = word.trim();
    if word.is_empty() {
        return LookupOutcome::Error("没有可查询的单词".to_string());
    }
    let url = format!(
        "https://dict.youdao.com/jsonapi?q={}",
        urlencode(word)
    );
    let body = match agent().get(&url).call().and_then(|r| r.into_string().map_err(Into::into)) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("[translate] 有道词典请求失败: {e}");
            // 词典接口失败时尝试整句接口兜底
            return match lookup_sentence(word) {
                LookupOutcome::Sentence { translation, engine, .. } => LookupOutcome::Word(WordResult {
                    word: word.to_string(),
                    lines: vec![],
                    translation: Some(translation),
                    source: engine,
                    ..Default::default()
                }),
                other => other,
            };
        }
    };
    let v: Value = match serde_json::from_str(&body) {
        Ok(v) => v,
        Err(e) => return LookupOutcome::Error(format!("词典返回内容无法解析: {e}")),
    };

    let mut res = WordResult {
        word: word.to_string(),
        source: "有道词典".to_string(),
        ..Default::default()
    };

    // ec.word[0]：英汉释义 + 音标
    if let Some(w0) = v.pointer("/ec/word").and_then(first_entry) {
        if let Some(p) = get_nonempty_str(w0, "usphone") {
            res.us_phone = Some(p);
        }
        if let Some(p) = get_nonempty_str(w0, "ukphone") {
            res.uk_phone = Some(p);
        }
        if let Some(trs) = w0.get("trs").and_then(Value::as_array) {
            for item in trs {
                let Some(tr_arr) = item.get("tr").and_then(Value::as_array) else {
                    continue;
                };
                for tr in tr_arr {
                    // 新结构：tr[].l.i = ["v. 抛弃；…"]
                    if let Some(is) = tr.pointer("/l/i").and_then(Value::as_array) {
                        for s in is {
                            if let Some(s) = s.as_str() {
                                let s = s.trim();
                                if !s.is_empty() {
                                    res.lines.push(s.to_string());
                                }
                            }
                        }
                    } else if let Some(s) = tr.get("tran").and_then(Value::as_str) {
                        // 旧结构：pos + tran
                        let pos = tr.get("pos").and_then(Value::as_str).unwrap_or("");
                        let line = if pos.is_empty() {
                            s.trim().to_string()
                        } else {
                            format!("{}. {}", pos.trim(), s.trim())
                        };
                        if !line.is_empty() && line != "." {
                            res.lines.push(line);
                        }
                    }
                }
            }
        }
        if res.lines.is_empty() {
            // 部分词条无 ec 释义，改用 web_trans 的首条释义
            if let Some(val) = v
                .pointer("/web_trans/web-translation/0/trans/0/value")
                .and_then(Value::as_str)
            {
                if !val.trim().is_empty() {
                    res.translation = Some(val.trim().to_string());
                }
            }
        }
    }

    // simple.word[0]：音标兜底
    if res.us_phone.is_none() || res.uk_phone.is_none() {
        if let Some(w0) = v.pointer("/simple/word").and_then(first_entry) {
            if res.us_phone.is_none() {
                res.us_phone = get_nonempty_str(w0, "usphone");
            }
            if res.uk_phone.is_none() {
                res.uk_phone = get_nonempty_str(w0, "ukphone");
            }
        }
    }
    if let Some(w0) = v.pointer("/ec/word").and_then(first_entry) {
        if let Some(entry) = w0.pointer("/return-phrase/l/i").and_then(Value::as_str) {
            if !entry.trim().is_empty() {
                res.word = entry.trim().to_string();
            }
        }
    } else if let Some(entry) = v
        .pointer("/simple/word/0/return-phrase")
        .and_then(Value::as_str)
    {
        if !entry.trim().is_empty() {
            res.word = entry.trim().to_string();
        }
    }

    if res.lines.is_empty() && res.translation.is_none() {
        // 词典里没有该词（可能是专有名词/缩写/变形），用整句翻译兜底
        match lookup_sentence(word) {
            LookupOutcome::Sentence { translation, engine, .. } => {
                res.translation = Some(translation);
                res.source = format!("{engine}（词典无词条）");
            }
            LookupOutcome::Error(e) => {
                return LookupOutcome::Error(format!("未收录该词条，翻译接口也失败：{e}"));
            }
            other => return other,
        }
    }
    LookupOutcome::Word(res)
}

fn lookup_sentence(text: &str) -> LookupOutcome {
    let text = text.trim();
    if text.is_empty() {
        return LookupOutcome::Error("没有可翻译的内容".to_string());
    }
    let url = format!(
        "https://api.mymemory.translated.net/get?q={}&langpair=en%7Czh-CN",
        urlencode(text)
    );
    let body = match agent().get(&url).call().and_then(|r| r.into_string().map_err(Into::into)) {
        Ok(b) => b,
        Err(e) => return LookupOutcome::Error(format!("网络请求失败：{e}")),
    };
    let v: Value = match serde_json::from_str(&body) {
        Ok(v) => v,
        Err(e) => return LookupOutcome::Error(format!("翻译结果无法解析：{e}")),
    };
    let status = v
        .pointer("/responseStatus")
        .and_then(|s| s.as_i64().or_else(|| s.as_str().and_then(|x| x.parse().ok())))
        .unwrap_or(0);
    let translated = v
        .pointer("/responseData/translatedText")
        .and_then(Value::as_str)
        .map(decode_entities)
        .unwrap_or_default();
    if status != 200 || translated.trim().is_empty() {
        let msg = v
            .pointer("/responseDetails")
            .and_then(Value::as_str)
            .unwrap_or("翻译接口返回异常");
        return LookupOutcome::Error(format!("整句翻译失败（状态 {status}）：{msg}"));
    }
    LookupOutcome::Sentence {
        source_text: text.to_string(),
        translation: translated.trim().to_string(),
        engine: "MyMemory".to_string(),
    }
}

fn first_entry(v: &Value) -> Option<&Value> {
    if let Some(arr) = v.as_array() {
        arr.first()
    } else if v.is_object() {
        Some(v)
    } else {
        None
    }
}

fn get_nonempty_str(v: &Value, key: &str) -> Option<String> {
    v.get(key)
        .and_then(Value::as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub fn urlencode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push_str("%20"),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let after = &rest[i..];
        if let Some(semi) = after.find(';') {
            let ent = &after[1..semi];
            let decoded = match ent {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                _ => {
                    if let Some(hex) = ent.strip_prefix("#x").or_else(|| ent.strip_prefix("#X")) {
                        u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
                    } else if let Some(dec) = ent.strip_prefix('#') {
                        dec.parse::<u32>().ok().and_then(char::from_u32)
                    } else {
                        None
                    }
                }
            };
            if let Some(c) = decoded {
                out.push(c);
                rest = &after[semi + 1..];
                continue;
            }
        }
        out.push('&');
        rest = &after[1..];
    }
    out.push_str(rest);
    out
}