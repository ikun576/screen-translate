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

/// 汉英反查列表中的一条英文词条
#[derive(Clone, Debug)]
pub struct WordListItem {
    pub word: String,
    /// 简短中文释义（部分带词性前缀）
    pub gloss: String,
}

/// 中文查词的反查结果：展示多个含该含义的英文单词 / 短语，每条可点击查看详情
#[derive(Clone, Debug)]
pub struct ChineseResult {
    pub query: String,
    pub phonetic: Option<String>,
    pub items: Vec<WordListItem>,
    pub source: String,
}

#[derive(Clone, Debug)]
pub enum LookupOutcome {
    Word(WordResult),
    /// 中文反查英文：相关单词 / 短语列表
    Chinese(ChineseResult),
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
        Query::Word(w) => {
            if contains_cjk(w) {
                lookup_chinese(w)
            } else {
                lookup_word(w)
            }
        }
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

fn contains_cjk(s: &str) -> bool {
    s.chars()
        .any(|c| matches!(c as u32, 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF))
}

fn fetch_jsonapi(query: &str) -> Result<Value, String> {
    let url = format!("https://dict.youdao.com/jsonapi?q={}", urlencode(query));
    let body = agent()
        .get(&url)
        .call()
        .map_err(|e| format!("有道词典请求失败: {e}"))?
        .into_string()
        .map_err(|e| format!("读取词典返回失败: {e}"))?;
    serde_json::from_str(&body).map_err(|e| format!("词典返回内容无法解析: {e}"))
}

fn is_english_term(s: &str) -> bool {
    let s = s.trim();
    !s.is_empty() && s.chars().any(|c| c.is_ascii_alphabetic()) && !contains_cjk(s)
}

fn is_single_word(s: &str) -> bool {
    let s = s.trim();
    !s.is_empty() && !s.contains(char::is_whitespace) && s.chars().all(|c| c.is_ascii_alphabetic() || c == '-' || c == '\'')
}

fn normalize_term(raw: &str) -> String {
    raw.trim()
        .trim_matches(|c| matches!(c, ':' | '：' | ';' | '；' | ',' | '，' | '。'))
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn clean_gloss(raw: &str) -> String {
    let s = raw
        .trim()
        .trim_end_matches(|c| matches!(c, '；' | ';' | '，' | ',' | '。' | '.' | ' '));
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate_chars(&s, 60)
}

fn add_item(items: &mut Vec<WordListItem>, word: &str, gloss: &str) {
    let w = normalize_term(word);
    if !is_english_term(&w) {
        return;
    }
    let g = clean_gloss(gloss);
    if let Some(existing) = items.iter_mut().find(|it| it.word.eq_ignore_ascii_case(&w)) {
        if existing.gloss.is_empty() && !g.is_empty() {
            existing.gloss = g;
        }
        return;
    }
    items.push(WordListItem { word: w, gloss: g });
}

fn collect_i_joined(v: &Value, out: &mut String) {
    match v {
        Value::String(s) => out.push_str(s),
        Value::Array(arr) => {
            for a in arr {
                collect_i_joined(a, out);
            }
        }
        Value::Object(map) => {
            if let Some(t) = map.get("#text").and_then(Value::as_str) {
                out.push_str(t);
            } else if let Some(i) = map.get("i") {
                collect_i_joined(i, out);
            }
        }
        _ => {}
    }
}

fn parse_discriminate(v: &Value, items: &mut Vec<WordListItem>) {
    let Some(data_val) = v.pointer("/discriminate/data") else {
        return;
    };
    let data: Vec<&Value> = if let Some(arr) = data_val.as_array() {
        arr.iter().collect()
    } else if data_val.is_object() {
        vec![data_val]
    } else {
        return;
    };
    for d in data {
        if let Some(usages) = d.get("usages").and_then(Value::as_array) {
            for u in usages {
                let head = u.get("headword").and_then(Value::as_str).unwrap_or("");
                let usage = u.get("usage").and_then(Value::as_str).unwrap_or("");
                add_item(items, head, usage);
            }
        }
    }
}

fn parse_ce(v: &Value, items: &mut Vec<WordListItem>) {
    let Some(words) = v.pointer("/ce/word").and_then(Value::as_array) else {
        return;
    };
    for wobj in words {
        let Some(trs) = wobj.get("trs").and_then(Value::as_array) else {
            continue;
        };
        for group in trs {
            let Some(arr) = group.get("tr").and_then(Value::as_array) else {
                continue;
            };
            for t in arr {
                let mut tran = String::new();
                let mut phrase = String::new();
                if let Some(l) = t.get("l") {
                    if let Some(s) = l.get("#tran").and_then(Value::as_str) {
                        tran = s.to_string();
                    }
                    if let Some(i) = l.get("i") {
                        collect_i_joined(i, &mut phrase);
                    } else if let Some(s) = l.as_str() {
                        phrase.push_str(s);
                    }
                }
                if tran.is_empty() {
                    if let Some(s) = t.get("tran").and_then(Value::as_str) {
                        tran = s.to_string();
                    }
                }
                add_item(items, &phrase, &tran);
            }
        }
    }
}

fn parse_wuguanghua(v: &Value, items: &mut Vec<WordListItem>) {
    let Some(list) = v.pointer("/wuguanghua/dataList").and_then(Value::as_array) else {
        return;
    };
    for entry in list {
        if let Some(trs) = entry.get("trs").and_then(Value::as_array) {
            for t in trs {
                let Some(tr) = t.get("tr") else {
                    continue;
                };
                let mut push_one = |tr: &Value| {
                    let en = tr.get("en").and_then(Value::as_str).unwrap_or("");
                    let cn = tr.get("cn").and_then(Value::as_str).unwrap_or("");
                    for part in en.split([';', '；']) {
                        add_item(items, part, cn);
                    }
                };
                if let Some(arr) = tr.as_array() {
                    for x in arr {
                        push_one(x);
                    }
                } else {
                    push_one(tr);
                }
            }
        }
        if let Some(rel) = entry.get("relatedinfo").and_then(Value::as_array) {
            for r in rel {
                let en = r.get("en").and_then(Value::as_str).unwrap_or("");
                let cn = r.get("cn").and_then(Value::as_str).unwrap_or("");
                let subject = r.get("subject").and_then(Value::as_str).unwrap_or("").trim();
                let gloss = if subject.is_empty() {
                    cn.to_string()
                } else {
                    format!("{cn} {subject}")
                };
                for part in en.split([';', '；']) {
                    add_item(items, part, &gloss);
                }
            }
        }
    }
}

/// 拆分「（成绩） achievement; accomplishment; ...」这类带括号义项标签的行
fn split_group_label(line: &str) -> (String, String) {
    let mut inside = String::new();
    let mut outside = String::new();
    let mut depth = 0i32;
    for ch in line.chars() {
        match ch {
            '（' | '(' => depth += 1,
            '）' | ')' => {
                if depth > 0 {
                    depth -= 1;
                }
            }
            _ => {
                if depth > 0 {
                    inside.push(ch);
                } else {
                    outside.push(ch);
                }
            }
        }
    }
    (inside.trim().to_string(), outside.trim().to_string())
}

fn parse_ce_new(v: &Value, items: &mut Vec<WordListItem>) {
    let Some(words) = v.pointer("/ce_new/word").and_then(Value::as_array) else {
        return;
    };
    for wobj in words {
        if let Some(trs) = wobj.get("trs").and_then(Value::as_array) {
            for group in trs {
                let Some(arr) = group.get("tr").and_then(Value::as_array) else {
                    continue;
                };
                for t in arr {
                    let Some(l) = t.get("l") else {
                        continue;
                    };
                    let mut line_text = String::new();
                    if let Some(i) = l.get("i") {
                        collect_i_joined(i, &mut line_text);
                    } else if let Some(s) = l.as_str() {
                        line_text.push_str(s);
                    }
                    if !line_text.trim().is_empty() {
                        let (label, rest) = split_group_label(&line_text);
                        for part in rest.split([';', '；']) {
                            add_item(items, part, &label);
                        }
                    }
                }
            }
        }
        // 词组：如「成就测验 achievement test;」
        if let Some(phrs) = wobj.get("phrs").and_then(Value::as_array) {
            for p in phrs {
                let Some(i) = p.pointer("/phr/l/i") else {
                    continue;
                };
                let mut joined = String::new();
                collect_i_joined(i, &mut joined);
                for seg in joined.split([';', '；']) {
                    let Some(pos) = seg
                        .char_indices()
                        .find(|(_, c)| c.is_ascii_alphabetic())
                        .map(|(idx, _)| idx)
                    else {
                        continue;
                    };
                    let cn = seg[..pos].trim();
                    let en = seg[pos..].trim();
                    if !cn.is_empty() && is_english_term(en) {
                        add_item(items, en, cn);
                    }
                }
            }
        }
    }
}

fn parse_web_trans_fallback(v: &Value, query: &str, items: &mut Vec<WordListItem>) {
    let Some(arr) = v.pointer("/web_trans/web-translation").and_then(Value::as_array) else {
        return;
    };
    for block in arr {
        let key = block.get("key").and_then(Value::as_str).unwrap_or("").trim();
        if key != query {
            continue;
        }
        if let Some(trans) = block.get("trans").and_then(Value::as_array) {
            for t in trans {
                if let Some(val) = t.get("value").and_then(Value::as_str) {
                    add_item(items, val, query);
                }
            }
        }
    }
}

/// 从单个英文单词的有道 jsonapi 响应里取「词性 + 核心义项」作为列表里的简短释义
fn best_gloss_from_word_json(v: &Value) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    if let Some(words) = v.pointer("/expand_ec/word").and_then(Value::as_array) {
        for w in words {
            let pos = w.get("pos").and_then(Value::as_str).unwrap_or("").trim();
            if pos.contains("【名】") || pos == "comb." {
                continue;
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
            parts.push(line);
            if parts.len() >= 2 {
                break;
            }
        }
    }
    if parts.is_empty() {
        if let Some(trs) = v.pointer("/ec/word/0/trs").and_then(Value::as_array) {
            for group in trs {
                let Some(arr) = group.get("tr").and_then(Value::as_array) else {
                    continue;
                };
                for t in arr {
                    let tran = t
                        .get("l")
                        .and_then(|l| l.get("#tran"))
                        .and_then(Value::as_str)
                        .or_else(|| t.get("tran").and_then(Value::as_str))
                        .unwrap_or("");
                    if !tran.trim().is_empty() {
                        parts.push(clean_gloss(tran));
                        break;
                    }
                }
                if !parts.is_empty() {
                    break;
                }
            }
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(truncate_chars(&parts.join("；"), 72))
    }
}

fn append_synonyms_and_rel(v: &Value, items: &mut Vec<WordListItem>) {
    if let Some(synos) = v.pointer("/syno/synos").and_then(Value::as_array) {
        for item in synos {
            let Some(syn) = item.get("syno") else {
                continue;
            };
            let pos = syn.get("pos").and_then(Value::as_str).unwrap_or("").trim();
            let tran = syn.get("tran").and_then(Value::as_str).unwrap_or("").trim();
            let gloss = if tran.is_empty() {
                pos.to_string()
            } else if pos.is_empty() {
                clean_gloss(tran)
            } else {
                clean_gloss(&format!("{pos} {tran}"))
            };
            if let Some(ws) = syn.get("ws").and_then(Value::as_array) {
                for wd in ws.iter().take(6) {
                    if let Some(w) = wd.get("w").and_then(Value::as_str) {
                        add_item(items, w, &gloss);
                    }
                }
            }
        }
    }
    if let Some(rels) = v.pointer("/rel_word/rels").and_then(Value::as_array) {
        for rel_item in rels {
            let Some(rel) = rel_item.get("rel") else {
                continue;
            };
            let pos = rel.get("pos").and_then(Value::as_str).unwrap_or("").trim();
            if let Some(words) = rel.get("words").and_then(Value::as_array) {
                for wd in words.iter().take(4) {
                    let Some(word) = wd.get("word").and_then(Value::as_str) else {
                        continue;
                    };
                    let tran = wd.get("tran").and_then(Value::as_str).unwrap_or("").trim();
                    let gloss = if tran.is_empty() {
                        pos.to_string()
                    } else if pos.is_empty() {
                        clean_gloss(tran)
                    } else {
                        clean_gloss(&format!("{pos} {tran}"))
                    };
                    add_item(items, word, &gloss);
                }
            }
            if items.len() >= 30 {
                break;
            }
        }
    }
}

/// 中文反查英文：聚合有道词典的汉英词典、辨析、吴光华汉英、新汉英等数据，
/// 再补充常用核心词的近义词与派生词，返回可逐条点击的列表。
fn lookup_chinese(query: &str) -> LookupOutcome {
    let query = query.trim();
    if query.is_empty() {
        return LookupOutcome::Error("没有可查询的中文词语".to_string());
    }
    let v = match fetch_jsonapi(query) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("[translate] 汉英查询失败: {e}");
            return LookupOutcome::Error(e);
        }
    };

    let mut items: Vec<WordListItem> = Vec::new();
    // 先放带用法辨析的核心词，再补充各汉英词典词条与相关短语
    parse_discriminate(&v, &mut items);
    parse_ce(&v, &mut items);
    parse_wuguanghua(&v, &mut items);
    parse_ce_new(&v, &mut items);
    if items.is_empty() {
        parse_web_trans_fallback(&v, query, &mut items);
    }
    if items.is_empty() {
        return LookupOutcome::Error(format!(
            "没有找到「{query}」相关的英文词条，可以换个更短的中文词试试"
        ));
    }

    // 并行获取前几个核心单词的词典数据：补全释义 + 补充近义词 / 派生词
    let top_words: Vec<String> = items
        .iter()
        .filter(|it| is_single_word(&it.word))
        .take(5)
        .map(|it| it.word.clone())
        .collect();
    let fetched: Vec<(String, Option<Value>)> = if top_words.is_empty() {
        Vec::new()
    } else {
        std::thread::scope(|scope| {
            let handles: Vec<_> = top_words
                .iter()
                .cloned()
                .map(|w| {
                    scope.spawn(move || {
                        let json = fetch_jsonapi(&w).ok();
                        (w, json)
                    })
                })
                .collect();
            handles
                .into_iter()
                .filter_map(|h| h.join().ok())
                .collect()
        })
    };
    for (word, json) in &fetched {
        let Some(v) = json else { continue };
        if let Some(gloss) = best_gloss_from_word_json(v) {
            if let Some(it) = items.iter_mut().find(|it| it.word.eq_ignore_ascii_case(word)) {
                if !gloss.is_empty() {
                    it.gloss = gloss;
                }
            }
        }
    }
    for (_, json) in &fetched {
        if let Some(v) = json {
            append_synonyms_and_rel(v, &mut items);
        }
    }
    // 去掉仍然没有释义的条目（例如原词典只有词形没有中文解释的）
    items.retain(|it| !it.gloss.trim().is_empty());
    if items.len() > 30 {
        items.truncate(30);
    }

    let phonetic = v
        .pointer("/ce/word/0/phone")
        .and_then(Value::as_str)
        .or_else(|| v.pointer("/simple/word/0/phone").and_then(Value::as_str))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    LookupOutcome::Chinese(ChineseResult {
        query: query.to_string(),
        phonetic,
        items,
        source: "有道词典 · 汉英".to_string(),
    })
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chinese_lookup_helpers() {
        assert!(contains_cjk("成就"));
        assert!(!contains_cjk("achievement"));
        let (label, rest) = split_group_label("（成绩） achievement; accomplishment;");
        assert_eq!(label, "成绩");
        assert!(rest.contains("achievement"));
        let mut items = Vec::new();
        add_item(&mut items, "achievement", "n. 成就；成绩");
        add_item(&mut items, "Achievement", "重复条目不应覆盖已有释义");
        add_item(&mut items, "  ", "空词忽略");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].gloss, "n. 成就；成绩");
        assert!(is_single_word("achievement"));
        assert!(!is_single_word("achievement test"));
        assert_eq!(normalize_term(" feel happy ;"), "feel happy");
    }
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