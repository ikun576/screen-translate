//! 翻译查询：单词走有道词典接口，整句走 MyMemory 免费接口（带 HTML 实体解码）。

use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

#[derive(Clone, Debug)]
pub enum Query {
    Word(String),
    Sentence(String),
}

#[derive(Clone, Debug, Default)]
pub struct SynoGroup {
    pub pos: String,
    pub words: Vec<String>,
    pub tran: String,
}

#[derive(Clone, Debug, Default)]
pub struct DeriveEntry {
    pub word: String,
    pub tran: String,
}

#[derive(Clone, Debug, Default)]
pub struct WordResult {
    pub word: String,
    pub us_phone: Option<String>,
    pub uk_phone: Option<String>,
    /// 精简后的主要释义（每个词性一行，只保留前几个核心义项）
    pub lines: Vec<String>,
    pub translation: Option<String>,
    pub source: String,
    /// 词形变化：(名称, 形式)，例如 ("过去式", "saw")
    pub forms: Vec<(String, String)>,
    /// 词根 / 词源简述
    pub root_note: Option<String>,
    /// 派生词 / 同根词：(词性, [派生词条目])
    pub derivatives: Vec<(String, Vec<DeriveEntry>)>,
    /// 近义词组
    pub synonyms: Vec<SynoGroup>,
    /// 词组搭配：(短语, 中文释义)
    pub phrases: Vec<(String, String)>,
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

/// 全局复用一个 HTTP Agent（含系统 TLS 连接器与连接池），避免每次查词都重新握手。
fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        let tls = ureq::native_tls::TlsConnector::new().expect("初始化系统 TLS 失败");
        ureq::AgentBuilder::new()
            .tls_connector(Arc::new(tls))
            .timeout_connect(Duration::from_secs(6))
            .timeout(Duration::from_secs(12))
            .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) ScreenTranslate/0.1")
            .build()
    })
}

const CACHE_LIMIT: usize = 256;

fn cache() -> &'static Mutex<HashMap<String, Arc<LookupOutcome>>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Arc<LookupOutcome>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cache_key(query: &Query) -> String {
    match query {
        Query::Word(w) => format!("w:{}", w.trim().to_lowercase()),
        Query::Sentence(s) => format!("s:{}", s.trim()),
    }
}

/// 查词 / 翻译入口：命中内存缓存直接返回，失败结果不缓存。
pub fn lookup(query: &Query) -> LookupOutcome {
    let key = cache_key(query);
    if let Ok(map) = cache().lock() {
        if let Some(hit) = map.get(&key) {
            return (**hit).clone();
        }
    }
    let outcome = match query {
        Query::Word(w) => lookup_word(w),
        Query::Sentence(s) => lookup_sentence(s),
    };
    if !matches!(outcome, LookupOutcome::Error(_)) {
        if let Ok(mut map) = cache().lock() {
            if map.len() >= CACHE_LIMIT {
                if let Some(oldest) = map.keys().next().cloned() {
                    map.remove(&oldest);
                }
            }
            map.insert(key, Arc::new(outcome.clone()));
        }
    }
    outcome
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

    // ec.word[0]：音标 + 释义 + 词形变化
    if let Some(w0) = v.pointer("/ec/word").and_then(first_entry) {
        if let Some(p) = get_nonempty_str(w0, "usphone") {
            res.us_phone = Some(p);
        }
        if let Some(p) = get_nonempty_str(w0, "ukphone") {
            res.uk_phone = Some(p);
        }
        // 词形变化兜底：ec.word[0].wfs
        if let Some(arr) = w0.get("wfs").and_then(Value::as_array) {
            for item in arr {
                if let Some(wf) = item.get("wf") {
                    push_form(
                        &mut res.forms,
                        wf.get("name").and_then(Value::as_str).unwrap_or(""),
                        wf.get("value").and_then(Value::as_str).unwrap_or(""),
                    );
                }
            }
        }
        // 老结构释义（仅在没有 expand_ec 时作为兜底，并压缩为「主要翻译」）
        if let Some(trs) = w0.get("trs").and_then(Value::as_array) {
            for item in trs {
                let Some(tr_arr) = item.get("tr").and_then(Value::as_array) else {
                    continue;
                };
                for tr in tr_arr {
                    if let Some(is) = tr.pointer("/l/i").and_then(Value::as_array) {
                        for s in is {
                            if let Some(s) = s.as_str() {
                                if let Some(line) = compact_ec_line(s) {
                                    res.lines.push(line);
                                }
                            }
                        }
                    } else if let Some(s) = tr.get("tran").and_then(Value::as_str) {
                        let pos = tr.get("pos").and_then(Value::as_str).unwrap_or("");
                        let raw = if pos.is_empty() {
                            s.trim().to_string()
                        } else {
                            format!("{}. {}", pos.trim(), s.trim())
                        };
                        if let Some(line) = compact_ec_line(&raw) {
                            res.lines.push(line);
                        }
                    }
                }
            }
        }
    }

    // expand_ec：新版简明释义（按词性分组，只含核心义项）+ 完整词形变化
    let mut compact_lines: Vec<String> = Vec::new();
    let mut expand_forms: Vec<(String, String)> = Vec::new();
    if let Some(words) = v.pointer("/expand_ec/word").and_then(Value::as_array) {
        for w in words {
            let pos = w.get("pos").and_then(Value::as_str).unwrap_or("").trim();
            if pos.contains("【名】") || pos == "comb." {
                continue;
            }
            if let Some(arr) = w.get("wfs").and_then(Value::as_array) {
                for item in arr {
                    push_form(
                        &mut expand_forms,
                        item.get("name").and_then(Value::as_str).unwrap_or(""),
                        item.get("value").and_then(Value::as_str).unwrap_or(""),
                    );
                }
            }
            let mut trans: Vec<String> = Vec::new();
            let mut total = 0usize;
            if let Some(list) = w.get("transList").and_then(Value::as_array) {
                for item in list {
                    let Some(t) = item.get("trans").and_then(Value::as_str) else {
                        continue;
                    };
                    let t = t.trim();
                    if t.is_empty() || t.contains("人名") {
                        continue;
                    }
                    total += 1;
                    if trans.len() < 3 {
                        trans.push(t.to_string());
                    }
                }
            }
            if trans.is_empty() {
                continue;
            }
            let mut line = if pos.is_empty() {
                String::new()
            } else {
                format!("{pos} ")
            };
            line.push_str(&trans.join("；"));
            if total > trans.len() {
                line.push('…');
            }
            compact_lines.push(line);
        }
    }
    if !compact_lines.is_empty() {
        // 只保留最主要的几个词性，避免多词性单词（如 up）占满卡片
        compact_lines.truncate(4);
        res.lines = compact_lines;
    }
    if !expand_forms.is_empty() {
        res.forms = expand_forms;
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

    // 词形变化排序：过去式 / 过去分词 / 现在分词 / 第三人称单数 / 复数 / 比较级 / 最高级 / 其他
    res.forms.sort_by_key(|(name, _)| form_rank(name));

    // 派生词 / 同根词：rel_word.rels
    if let Some(rels) = v.pointer("/rel_word/rels").and_then(Value::as_array) {
        for rel_item in rels {
            let Some(rel) = rel_item.get("rel") else {
                continue;
            };
            let pos = rel.get("pos").and_then(Value::as_str).unwrap_or("").trim().to_string();
            let mut words: Vec<DeriveEntry> = Vec::new();
            if let Some(arr) = rel.get("words").and_then(Value::as_array) {
                for wd in arr {
                    let Some(word) = get_nonempty_str(wd, "word") else {
                        continue;
                    };
                    let tran = wd
                        .get("tran")
                        .and_then(Value::as_str)
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .map(|t| truncate_chars(&t, 22))
                        .unwrap_or_default();
                    words.push(DeriveEntry { word, tran });
                    if words.len() >= 4 {
                        break;
                    }
                }
            }
            if !words.is_empty() {
                res.derivatives.push((pos, words));
            }
            if res.derivatives.len() >= 4 {
                break;
            }
        }
    }

    // 近义词 / 同近义词：syno.synos
    if let Some(synos) = v.pointer("/syno/synos").and_then(Value::as_array) {
        for item in synos {
            let Some(syn) = item.get("syno") else {
                continue;
            };
            let pos = syn.get("pos").and_then(Value::as_str).unwrap_or("").trim().to_string();
            let mut words: Vec<String> = Vec::new();
            if let Some(ws) = syn.get("ws").and_then(Value::as_array) {
                for wd in ws {
                    if let Some(w) = get_nonempty_str(wd, "w") {
                        words.push(w);
                    }
                    if words.len() >= 6 {
                        break;
                    }
                }
            }
            if words.is_empty() {
                continue;
            }
            let tran = syn
                .get("tran")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            res.synonyms.push(SynoGroup { pos, words, tran });
            if res.synonyms.len() >= 3 {
                break;
            }
        }
    }

    // 词组搭配：phrs.phrs
    if let Some(phrs) = v.pointer("/phrs/phrs").and_then(Value::as_array) {
        for item in phrs {
            let Some(phr) = item.get("phr") else {
                continue;
            };
            let Some(head) = phr.pointer("/headword/l/i") else {
                continue;
            };
            let phrase = match head {
                Value::String(s) => s.trim().to_string(),
                Value::Array(arr) => arr
                    .first()
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string(),
                _ => String::new(),
            };
            if phrase.is_empty() {
                continue;
            }
            let mut trans: Vec<String> = Vec::new();
            if let Some(trs) = phr.get("trs").and_then(Value::as_array) {
                for tr_item in trs {
                    if let Some(t) = tr_item.pointer("/tr/l/i").and_then(Value::as_str) {
                        let t = t.trim();
                        if !t.is_empty() {
                            trans.push(t.to_string());
                        }
                    }
                }
            }
            let tran = truncate_chars(&trans.join("；"), 36);
            if !res.phrases.iter().any(|(p, _)| p == &phrase) {
                res.phrases.push((phrase, tran));
            }
            if res.phrases.len() >= 6 {
                break;
            }
        }
    }

    // 词根 / 词源简述：etym.etyms.zh 或 en
    let etym_text = v
        .pointer("/etym/etyms/zh/0/value")
        .and_then(Value::as_str)
        .or_else(|| v.pointer("/etym/etyms/en/0/value").and_then(Value::as_str));
    res.root_note = etym_text.and_then(summarize_etym);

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

fn push_form(forms: &mut Vec<(String, String)>, name: &str, value: &str) {
    let name = name.trim();
    let value = value.trim();
    if name.is_empty() || value.is_empty() {
        return;
    }
    if !forms.iter().any(|(n, v)| n == name && v == value) {
        forms.push((name.to_string(), value.to_string()));
    }
}

fn form_rank(name: &str) -> u8 {
    match name {
        "过去式" => 0,
        "过去分词" => 1,
        "现在分词" => 2,
        "第三人称单数" => 3,
        "复数" => 4,
        "比较级" => 5,
        "最高级" => 6,
        _ => 7,
    }
}

pub fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max).collect();
        out.push('…');
        out
    }
}

/// 把有道长释义压缩成「词性 + 前 3 个核心义项」，过滤人名等无关条目。
fn compact_ec_line(raw: &str) -> Option<String> {
    let s = raw.trim();
    if s.is_empty() || s.contains("【名】") || s.contains("人名") {
        return None;
    }
    let mut pos = "";
    let mut rest = s;
    if let Some(idx) = s.find('.') {
        let prefix = s[..idx].trim();
        if !prefix.is_empty()
            && prefix.len() <= 5
            && prefix.chars().all(|c| c.is_ascii_alphabetic())
        {
            pos = prefix;
            rest = s[idx + 1..].trim_start();
        }
    }
    let parts: Vec<&str> = rest
        .split('；')
        .map(|p| p.trim())
        .filter(|p| !p.is_empty())
        .collect();
    if parts.is_empty() {
        return None;
    }
    let total = parts.len();
    let joined = parts.iter().take(3).copied().collect::<Vec<_>>().join("；");
    let mut line = if pos.is_empty() {
        String::new()
    } else {
        format!("{pos} ")
    };
    line.push_str(&truncate_chars(&joined, 64));
    if total > 3 && !line.ends_with('…') {
        line.push('…');
    }
    Some(line)
}

/// 从长篇词源中挑出一句最能说明词根 / 构词的信息，并截断到合适长度。
fn summarize_etym(text: &str) -> Option<String> {
    let mut best: Option<(i32, &str)> = None;
    for raw in text.split(|c: char| c == '\n' || c == '。') {
        let s = raw.trim();
        if s.chars().count() < 8 {
            continue;
        }
        let mut score = 0i32;
        if s.contains("词根") {
            score += 10;
        }
        if s.contains("前缀") || s.contains("后缀") {
            score += 6;
        }
        if s.contains("源自") || s.contains("来源于") || s.contains("来自") {
            score += 5;
        }
        if s.contains("追溯") {
            score += 4;
        }
        if s.contains("组成") || s.contains("构成") || s.contains("复合") {
            score += 5;
        }
        if s.contains("词性") && !s.contains("源") {
            score -= 4;
        }
        if score > 0 && best.map_or(true, |(bs, _)| score > bs) {
            best = Some((score, s));
        }
    }
    let (_, sentence) = best?;
    Some(truncate_chars(sentence, 96))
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