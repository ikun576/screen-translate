//! 英语句子结构分析：识别五种基本句型（主谓 / 主谓宾 / 主谓双宾 / 主谓宾补 / 主系表）及对应成分。
//! 采用规则 + 常用词表启发式分析，面向学习场景的常见简单句 / 并列句 / 含状语从句的句子。

#[derive(Clone, Debug)]
pub struct ClauseStructure {
    pub label: Option<String>,
    pub conj: Option<String>,
    pub pattern: String,
    pub pattern_code: String,
    /// (成分名称, 原文片段)
    pub parts: Vec<(String, String)>,
    pub note: Option<String>,
}

#[derive(Clone, Debug)]
pub struct SentenceStructure {
    pub clauses: Vec<ClauseStructure>,
    /// 句首的状语从句（如 When I got home, ...）
    pub lead_clause: Option<String>,
    /// 句尾的状语从句（如 ... because they are sweet）
    pub tail_clause: Option<String>,
}

#[derive(Clone, Debug)]
struct Tok {
    text: String,
    low: String,
    end_punct: Option<char>,
}

// ---------------------------------------------------------------------------
// 词表
// ---------------------------------------------------------------------------

const BE_FORMS: &[&str] = &[
    "am", "is", "are", "was", "were", "be", "been", "being", "isn't", "aren't", "wasn't",
    "weren't",
];
const AUX_DO: &[&str] = &["do", "does", "did", "don't", "doesn't", "didn't"];
const AUX_HAVE: &[&str] = &["have", "has", "had", "haven't", "hasn't", "hadn't"];
const MODALS: &[&str] = &[
    "will", "would", "shall", "should", "can", "could", "may", "might", "must", "won't",
    "wouldn't", "can't", "couldn't", "shouldn't", "mustn't", "shan't", "mightn't",
];

const DETERMINERS: &[&str] = &[
    "a", "an", "the", "this", "that", "these", "those", "my", "your", "his", "her", "its",
    "our", "their", "some", "any", "no", "every", "each", "another", "both", "all", "many",
    "much", "few", "several", "one", "two", "three", "four", "five", "six", "seven", "eight",
    "nine", "ten", "such", "more", "most", "other", "either", "neither",
];

const SUBJECT_PRONOUNS: &[&str] = &[
    "i", "you", "he", "she", "it", "we", "they", "who", "there", "this", "that", "these",
    "those", "what", "which", "someone", "somebody", "everyone", "everybody", "nobody",
    "nothing", "something", "anything", "everything", "one",
];

const OBJECT_PRONOUNS: &[&str] = &[
    "me", "you", "him", "her", "it", "us", "them", "myself", "yourself", "himself", "herself",
    "itself", "ourselves", "yourselves", "themselves", "one", "ones",
];

const PREPOSITIONS: &[&str] = &[
    "in", "on", "at", "to", "for", "from", "with", "by", "of", "about", "under", "over",
    "between", "among", "into", "onto", "during", "without", "through", "across", "along",
    "around", "behind", "beside", "near", "against", "upon", "since", "until", "till", "than",
    "past", "toward", "towards", "throughout", "despite", "except", "besides", "beyond",
    "within", "inside", "outside", "above", "below",
];

/// 明确副词（不会引起“形容词/名词”歧义）
const COMMON_ADVERBS: &[&str] = &[
    "very", "too", "also", "just", "only", "even", "always", "usually", "often", "sometimes",
    "never", "seldom", "rarely", "hardly", "already", "still", "yet", "ago", "soon", "again",
    "once", "twice", "here", "there", "now", "then", "today", "tomorrow", "yesterday",
    "tonight", "away", "back", "together", "alone", "abroad", "outside", "inside",
    "everywhere", "anywhere", "somewhere", "nowhere", "however", "therefore", "instead",
    "perhaps", "maybe", "probably", "certainly", "really", "actually", "almost", "nearly",
    "quite", "rather", "enough", "well",
];

/// 既可作副词也可作形容词的词（需要看上下文判断）
const AMBIG_ADVERBS: &[&str] = &["fast", "hard", "late", "early", "high", "low", "deep", "wide", "home"];

/// 以 -ly 结尾但不是副词的词
const NOT_ADVERB_LY: &[&str] = &[
    "friendly", "lovely", "lonely", "lively", "costly", "daily", "weekly", "monthly", "yearly",
    "likely", "family", "reply", "supply", "apply", "multiply", "rely", "comply", "july", "italy",
    "ugly", "silly", "holy", "bully", "belly", "jelly", "rally", "tally", "ally", "assembly",
    "anomaly", "monopoly", "butterfly", "firefly", "chilly", "orderly", "timely", "elderly",
    "curly", "oily", "smelly", "deadly", "manly", "womanly", "scholarly",
];

const COMMON_ADJS: &[&str] = &[
    "good", "bad", "big", "small", "large", "little", "huge", "tiny", "long", "short", "tall",
    "high", "low", "hot", "cold", "warm", "cool", "new", "old", "young", "fresh", "nice",
    "beautiful", "pretty", "handsome", "ugly", "important", "interesting", "difficult", "easy",
    "hard", "soft", "busy", "free", "happy", "sad", "angry", "tired", "hungry", "thirsty",
    "ready", "sure", "right", "wrong", "red", "blue", "green", "black", "white", "yellow",
    "brown", "rich", "poor", "strong", "weak", "healthy", "sick", "ill", "late", "early",
    "fast", "slow", "quick", "quiet", "noisy", "clean", "dirty", "dark", "bright", "heavy",
    "thin", "fat", "wide", "narrow", "deep", "shallow", "safe", "dangerous", "careful",
    "careless", "useful", "useless", "helpful", "harmful", "wonderful", "terrible", "horrible",
    "delicious", "sweet", "sour", "bitter", "salty", "spicy", "popular", "famous", "serious",
    "nervous", "excited", "exciting", "bored", "boring", "surprised", "surprising", "worried",
    "worrying", "pleased", "satisfied", "proud", "afraid", "sorry", "glad", "lucky", "friendly",
    "lovely", "lonely", "kind", "polite", "rude", "honest", "clever", "smart", "stupid",
    "silly", "foolish", "wise", "brave", "shy", "confident", "patient", "impatient", "lazy",
    "diligent", "hardworking", "modern", "ancient", "public", "private", "main", "major",
    "minor", "special", "common", "usual", "unusual", "different", "similar", "same",
    "possible", "impossible", "necessary", "unnecessary", "clear", "obvious", "certain",
    "uncertain", "true", "false", "real", "whole", "full", "empty", "open", "closed", "wet",
    "dry", "dead", "alive", "awake", "asleep", "alone", "silent", "calm", "crowded", "national",
    "international", "local", "foreign", "fun", "crazy", "bright", "dark", "done", "finished",
    "broken", "interested", "boring", "missing", "present", "absent", "worth", "able", "unable",
];

const ING_ADJS: &[&str] = &[
    "interesting", "exciting", "boring", "surprising", "tiring", "amazing", "relaxing",
    "satisfying", "embarrassing", "confusing", "disappointing", "worrying", "frightening",
    "moving", "touching", "charming", "missing", "encouraging", "inspiring", "shocking",
    "annoying", "pleasing", "terrifying",
];

const ED_ADJS: &[&str] = &[
    "interested", "excited", "tired", "surprised", "bored", "worried", "scared", "frightened",
    "amazed", "confused", "disappointed", "satisfied", "pleased", "married", "crowded",
    "broken", "closed", "dressed", "lost", "finished", "done",
];

const DEGREE_ADVERBS: &[&str] = &["very", "so", "too", "quite", "really", "rather", "extremely", "pretty", "much"];

const SUBORDINATORS: &[&str] = &[
    "when", "while", "if", "because", "although", "though", "since", "after", "before",
    "until", "unless", "whenever", "wherever", "once", "whether", "as",
];

const TAIL_SUBORDINATORS: &[&str] = &[
    "because", "when", "while", "if", "although", "though", "since", "until", "unless",
    "whenever", "wherever",
];

const COORDINATORS: &[&str] = &["and", "but", "or", "so", "yet"];

const BASE_VERBS: &[&str] = &[
    "be", "have", "do", "like", "love", "hate", "want", "need", "make", "take", "get", "give",
    "know", "think", "say", "tell", "speak", "talk", "read", "write", "learn", "study", "teach",
    "work", "live", "play", "go", "come", "see", "watch", "look", "listen", "hear", "eat",
    "drink", "sleep", "run", "walk", "swim", "buy", "sell", "pay", "cost", "spend", "help",
    "use", "find", "keep", "leave", "start", "stop", "begin", "finish", "enjoy", "prefer",
    "hope", "wish", "expect", "decide", "try", "plan", "agree", "refuse", "choose", "forget",
    "remember", "understand", "believe", "feel", "seem", "become", "turn", "grow", "show",
    "bring", "send", "lend", "borrow", "pass", "hand", "offer", "promise", "allow", "ask",
    "invite", "encourage", "force", "order", "remind", "warn", "cause", "enable", "consider",
    "call", "name", "elect", "appoint", "appear", "remain", "stay", "prove", "happen", "occur",
    "arrive", "reach", "enter", "discuss", "marry", "serve", "follow", "lead", "contain",
    "include", "mean", "matter", "change", "open", "close", "drive", "ride", "fly", "rise",
    "raise", "lie", "lay", "sit", "stand", "fall", "break", "catch", "throw", "carry", "put",
    "cut", "hit", "hurt", "win", "lose", "beat", "fight", "wait", "return", "travel", "visit",
    "answer", "reply", "smile", "laugh", "cry", "die", "exist", "belong", "depend", "rely",
    "refer", "deal", "care", "smell", "taste", "sound", "suggest", "advise", "permit",
    "require", "prepare", "provide", "support", "protect", "improve", "develop", "increase",
    "reduce", "create", "build", "design", "produce", "compare", "describe", "explain",
    "express", "introduce", "mention", "report", "notice", "observe", "realize", "recognize",
    "accept", "achieve", "add", "afford", "aim", "apply", "argue", "avoid", "attend", "attract",
    "balance", "benefit", "blame", "bother", "celebrate", "challenge", "claim", "collect",
    "combine", "communicate", "compete", "complain", "complete", "concentrate", "concern",
    "conclude", "confirm", "connect", "consist", "contact", "continue", "contribute", "control",
    "convince", "count", "cover", "cross", "dare", "deliver", "demand", "deny", "deserve",
    "determine", "differ", "disappear", "discover", "divide", "doubt", "earn", "educate",
    "employ", "empty", "end", "ensure", "entertain", "escape", "establish", "estimate",
    "examine", "exchange", "expand", "experience", "face", "fail", "fear", "fit", "focus",
    "forbid", "form", "gain", "gather", "guarantee", "guess", "guide", "handle", "hang", "hire",
    "hold", "identify", "ignore", "imagine", "imply", "impress", "inform", "injure", "insist",
    "inspire", "install", "instruct", "intend", "interrupt", "invest", "involve", "judge",
    "justify", "knock", "lack", "last", "launch", "manage", "mark", "match", "measure", "mind",
    "miss", "mix", "move", "note", "obey", "object", "obtain", "operate", "oppose", "organize",
    "pack", "paint", "part", "participate", "perform", "persuade", "pick", "place", "point",
    "practice", "praise", "predict", "present", "preserve", "press", "pretend", "prevent",
    "print", "proceed", "process", "promote", "propose", "pull", "punish", "push", "quit",
    "react", "recommend", "record", "recover", "reflect", "regret", "reject", "relate", "relax",
    "release", "remove", "repair", "repeat", "replace", "represent", "request", "rescue",
    "respond", "rest", "restrict", "result", "retire", "review", "succeed", "suffer", "supply",
    "suppose", "surprise", "survive", "suspect", "switch", "tend", "test", "thank", "treat",
    "trust", "unite", "value", "vary", "volunteer", "wash", "waste", "wonder", "worry", "wake",
    "wear", "tear", "steal", "hide", "bite", "blow", "draw", "freeze", "stick", "strike",
    "sweep", "feed", "bend", "forgive", "dive", "hurry", "rush", "step", "knock", "tap", "drop",
    "clean", "tidy", "warm", "cool", "dry", "narrow", "slow",
];

fn is_adverb(w: &str) -> bool {
    if COMMON_ADVERBS.contains(&w) {
        return true;
    }
    w.len() > 3 && w.ends_with("ly") && !NOT_ADVERB_LY.contains(&w)
}

fn is_ambiguous_adverb(w: &str) -> bool {
    AMBIG_ADVERBS.contains(&w)
}

fn is_preposition(w: &str) -> bool {
    PREPOSITIONS.contains(&w)
}

fn is_be_form(w: &str) -> bool {
    BE_FORMS.contains(&w)
}

fn is_aux(w: &str) -> bool {
    is_be_form(w) || AUX_DO.contains(&w) || AUX_HAVE.contains(&w) || MODALS.contains(&w)
}

fn is_base_verb(w: &str) -> bool {
    BASE_VERBS.contains(&w)
}

fn is_determiner_like(w: &str) -> bool {
    DETERMINERS.contains(&w) || w.ends_with("'s") || w.ends_with("s'")
}

fn is_subject_pronoun(w: &str) -> bool {
    SUBJECT_PRONOUNS.contains(&w)
}

fn is_object_pronoun(w: &str) -> bool {
    OBJECT_PRONOUNS.contains(&w)
}

fn is_adjective_like(w: &str) -> bool {
    if COMMON_ADJS.contains(&w) || ING_ADJS.contains(&w) || ED_ADJS.contains(&w) {
        return true;
    }
    if w.len() > 4
        && (w.ends_with("ful")
            || w.ends_with("ous")
            || w.ends_with("able")
            || w.ends_with("ible")
            || w.ends_with("less")
            || w.ends_with("ish"))
    {
        return true;
    }
    if w.len() > 4
        && w.ends_with("ive")
        && !matches!(w, "live" | "give" | "drive" | "arrive" | "survive" | "forgive" | "dive")
    {
        return true;
    }
    false
}

fn is_degree_adverb(w: &str) -> bool {
    DEGREE_ADVERBS.contains(&w)
}

fn irregular_base(w: &str) -> Option<&'static str> {
    Some(match w {
        "went" | "gone" => "go",
        "came" => "come",
        "saw" | "seen" => "see",
        "ate" | "eaten" => "eat",
        "took" | "taken" => "take",
        "gave" | "given" => "give",
        "made" => "make",
        "got" | "gotten" => "get",
        "had" => "have",
        "did" | "done" => "do",
        "said" => "say",
        "told" => "tell",
        "found" => "find",
        "thought" => "think",
        "knew" | "known" => "know",
        "felt" => "feel",
        "left" => "leave",
        "kept" => "keep",
        "became" => "become",
        "began" | "begun" => "begin",
        "brought" => "bring",
        "bought" => "buy",
        "caught" => "catch",
        "taught" => "teach",
        "sent" => "send",
        "spent" => "spend",
        "built" => "build",
        "wrote" | "written" => "write",
        "spoke" | "spoken" => "speak",
        "broke" | "broken" => "break",
        "chose" | "chosen" => "choose",
        "wore" | "worn" => "wear",
        "ran" => "run",
        "sat" => "sit",
        "stood" => "stand",
        "slept" => "sleep",
        "swam" | "swum" => "swim",
        "sang" | "sung" => "sing",
        "drank" | "drunk" => "drink",
        "drove" | "driven" => "drive",
        "fell" | "fallen" => "fall",
        "flew" | "flown" => "fly",
        "grew" | "grown" => "grow",
        "heard" => "hear",
        "held" => "hold",
        "met" => "meet",
        "paid" => "pay",
        "rode" | "ridden" => "ride",
        "rose" | "risen" => "rise",
        "sold" => "sell",
        "showed" | "shown" => "show",
        "shut" => "shut",
        "understood" => "understand",
        "won" => "win",
        "lost" => "lose",
        "put" => "put",
        "cut" => "cut",
        "let" => "let",
        "set" => "set",
        "hit" => "hit",
        "hurt" => "hurt",
        "cost" => "cost",
        "read" => "read",
        "lay" | "laid" => "lay",
        "led" => "lead",
        "fed" => "feed",
        "fought" => "fight",
        "threw" | "thrown" => "throw",
        "woke" | "woken" => "wake",
        "tore" | "torn" => "tear",
        "stole" | "stolen" => "steal",
        "hid" | "hidden" => "hide",
        "bit" | "bitten" => "bite",
        "blew" | "blown" => "blow",
        "drew" | "drawn" => "draw",
        "froze" | "frozen" => "freeze",
        "hung" => "hang",
        "stuck" => "stick",
        "struck" => "strike",
        "swept" => "sweep",
        "meant" => "mean",
        "dealt" => "deal",
        "lent" => "lend",
        "bent" => "bend",
        "born" => "bear",
        "dreamed" | "dreamt" => "dream",
        _ => return None,
    })
}

fn base_from_third(w: &str) -> Option<String> {
    if w == "has" {
        return Some("have".to_string());
    }
    if w == "does" {
        return Some("do".to_string());
    }
    if w.ends_with("ies") && w.len() > 3 {
        let c = format!("{}y", &w[..w.len() - 3]);
        if is_base_verb(&c) {
            return Some(c);
        }
    }
    if w.ends_with('s') && !w.ends_with("ss") && w.len() > 2 {
        let c1 = &w[..w.len() - 1];
        if is_base_verb(c1) {
            return Some(c1.to_string());
        }
        if w.ends_with("es") && w.len() > 3 {
            let c2 = &w[..w.len() - 2];
            if is_base_verb(c2) {
                return Some(c2.to_string());
            }
        }
    }
    None
}

fn verb_lemma(w: &str) -> String {
    if is_base_verb(w) {
        return w.to_string();
    }
    if let Some(b) = irregular_base(w) {
        return b.to_string();
    }
    if let Some(b) = base_from_third(w) {
        return b;
    }
    if w.len() > 3 && w.ends_with("ied") {
        let c = format!("{}y", &w[..w.len() - 3]);
        if is_base_verb(&c) {
            return c;
        }
    }
    if w.len() > 3 && w.ends_with("ed") {
        let stem = &w[..w.len() - 2];
        if is_base_verb(stem) {
            return stem.to_string();
        }
        let stem_e = format!("{stem}e");
        if is_base_verb(&stem_e) {
            return stem_e;
        }
        if stem.len() > 2 {
            let chars: Vec<char> = stem.chars().collect();
            let n = chars.len();
            if chars[n - 1] == chars[n - 2] {
                let cut: String = chars[..n - 1].iter().collect();
                if is_base_verb(&cut) {
                    return cut;
                }
            }
        }
    }
    if w.len() > 4 && w.ends_with("ing") {
        let stem = &w[..w.len() - 3];
        if is_base_verb(stem) {
            return stem.to_string();
        }
        let stem_e = format!("{stem}e");
        if is_base_verb(&stem_e) {
            return stem_e;
        }
        if stem.len() > 2 {
            let chars: Vec<char> = stem.chars().collect();
            let n = chars.len();
            if chars[n - 1] == chars[n - 2] {
                let cut: String = chars[..n - 1].iter().collect();
                if is_base_verb(&cut) {
                    return cut;
                }
            }
        }
    }
    w.to_string()
}

fn is_finite_candidate(w: &str) -> bool {
    if is_aux(w) || is_base_verb(w) || irregular_base(w).is_some() {
        return true;
    }
    if w.len() >= 4 && w.ends_with("ed") {
        // 排除常见 -ed 形容词（除非作谓语）
        if !ED_ADJS.contains(&w) {
            return true;
        }
    }
    if let Some(b) = base_from_third(w) {
        if is_base_verb(&b) {
            return true;
        }
    }
    false
}

/// 短语动词的动词原形 → 可跟的介词/副词小品词
fn phrasal_particles(lemma: &str) -> &'static [&'static str] {
    match lemma {
        "look" => &["at", "for", "after", "like", "up", "forward"],
        "listen" => &["to"],
        "wait" => &["for"],
        "depend" => &["on", "upon"],
        "laugh" => &["at"],
        "agree" => &["with", "on", "to"],
        "think" => &["about", "of"],
        "talk" => &["about", "of"],
        "care" => &["about", "for"],
        "deal" => &["with"],
        "belong" => &["to"],
        "refer" => &["to"],
        "ask" => &["for"],
        "give" => &["up", "out", "away"],
        "put" => &["on", "off", "up", "down", "away", "out"],
        "turn" => &["on", "off", "up", "down"],
        "take" => &["off", "on", "up"],
        "pick" => &["up"],
        "wake" => &["up"],
        "find" => &["out"],
        "work" => &["out"],
        "carry" => &["out", "on"],
        "try" => &["on"],
        "throw" => &["away"],
        "clean" => &["up"],
        "fill" => &["in"],
        "hand" => &["in"],
        "check" => &["in", "out"],
        "set" => &["up"],
        "cut" => &["down", "off", "out"],
        "write" => &["down"],
        "warm" => &["up"],
        "hurry" => &["up"],
        "come" => &["back", "out", "in", "on"],
        "go" => &["on", "out", "back"],
        "get" => &["up", "on", "off", "along", "over"],
        "show" => &["up"],
        "stay" => &["up"],
        "send" => &["up"],
        "break" => &["down"],
        "die" => &["out"],
        "run" => &["out", "away"],
        "pass" => &["away", "on"],
        "hold" => &["on"],
        "keep" => &["on"],
        "stand" => &["for"],
        _ => &[],
    }
}

/// 1 = 必然系动词；2 = 需看后面是不是形容词/介词短语；None = 不是系动词
fn linking_kind(lemma: &str) -> Option<u8> {
    match lemma {
        "become" | "seem" | "appear" | "prove" | "remain" => Some(1),
        "look" | "feel" | "sound" | "taste" | "smell" | "grow" | "turn" | "get" | "keep"
        | "stay" => Some(2),
        _ => None,
    }
}

fn allows_double_object(lemma: &str) -> bool {
    matches!(
        lemma,
        "give" | "tell" | "show" | "send" | "bring" | "lend" | "pass" | "offer" | "hand"
            | "teach" | "buy" | "get" | "make" | "cook" | "read" | "write" | "ask" | "pay"
            | "promise" | "owe" | "wish" | "save" | "sing" | "draw" | "do" | "play" | "leave"
            | "choose" | "find"
    )
}

fn allows_to_inf_comp(lemma: &str) -> bool {
    matches!(
        lemma,
        "want" | "ask" | "tell" | "allow" | "encourage" | "force" | "invite" | "order"
            | "remind" | "warn" | "cause" | "enable" | "advise" | "permit" | "require"
            | "expect" | "intend" | "prefer" | "get" | "help" | "teach" | "beg" | "persuade"
            | "urge" | "request" | "instruct" | "choose" | "like" | "love" | "hate" | "wish"
            | "mean"
    )
}

fn bare_inf_verbs(lemma: &str) -> bool {
    matches!(
        lemma,
        "make" | "let" | "have" | "help" | "see" | "hear" | "watch" | "notice" | "feel"
            | "observe"
    )
}

fn allows_noun_comp(lemma: &str) -> bool {
    matches!(
        lemma,
        "call" | "name" | "elect" | "choose" | "appoint" | "consider" | "believe" | "think"
            | "find" | "make" | "keep"
    )
}

// ---------------------------------------------------------------------------
// 分词
// ---------------------------------------------------------------------------

fn tokenize(s: &str) -> Vec<Tok> {
    let mut out: Vec<Tok> = Vec::new();
    for raw in s.split_whitespace() {
        let mut piece = raw.trim();
        // 处理行首破折号等
        piece = piece.trim_start_matches(|c: char| matches!(c, '—' | '–' | '-' if piece.len() > 1));
        let mut end_punct: Option<char> = None;
        loop {
            let mut changed = false;
            if let Some(c) = piece.chars().last() {
                if matches!(c, ',' | '.' | '!' | '?' | ';' | ':' | '"' | '“' | '”' | ')' | ']' | '…') {
                    if matches!(c, ',' | '.' | '!' | '?' | ';' | ':' | '…') {
                        end_punct = Some(c);
                    }
                    piece = &piece[..piece.len() - c.len_utf8()];
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        piece = piece.trim_start_matches(|c: char| matches!(c, '"' | '“' | '”' | '(' | '[' | '\''));
        piece = piece.trim_end_matches('\'');
        if piece.is_empty() {
            continue;
        }
        let expanded = expand_contraction(piece);
        let n = expanded.len();
        for (i, p) in expanded.into_iter().enumerate() {
            let low = p.to_lowercase();
            out.push(Tok {
                text: p,
                low,
                end_punct: if i + 1 == n { end_punct } else { None },
            });
        }
    }
    out
}

fn expand_contraction(piece: &str) -> Vec<String> {
    let low = piece.to_lowercase();
    if low.ends_with("n't") {
        return vec![piece.to_string()];
    }
    if low.ends_with("'s") && piece.len() > 2 {
        let base = &piece[..piece.len() - 2];
        let bl = base.to_lowercase();
        if matches!(
            bl.as_str(),
            "he" | "she" | "it" | "that" | "there" | "what" | "who" | "where" | "how" | "this"
                | "here" | "when" | "why"
        ) {
            return vec![base.to_string(), "is".to_string()];
        }
        return vec![piece.to_string()];
    }
    if low.ends_with("'re") && piece.len() > 3 {
        let base = &piece[..piece.len() - 3];
        return vec![base.to_string(), "are".to_string()];
    }
    if low.ends_with("'m") && piece.len() > 2 {
        let base = &piece[..piece.len() - 2];
        return vec![base.to_string(), "am".to_string()];
    }
    if low.ends_with("'ve") && piece.len() > 3 {
        let base = &piece[..piece.len() - 3];
        return vec![base.to_string(), "have".to_string()];
    }
    if low.ends_with("'ll") && piece.len() > 3 {
        let base = &piece[..piece.len() - 3];
        return vec![base.to_string(), "will".to_string()];
    }
    if low.ends_with("'d") && piece.len() > 2 {
        let base = &piece[..piece.len() - 2];
        return vec![base.to_string(), "would".to_string()];
    }
    vec![piece.to_string()]
}

fn join_toks(toks: &[Tok]) -> String {
    toks.iter()
        .map(|t| t.text.as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

// ---------------------------------------------------------------------------
// 动词识别
// ---------------------------------------------------------------------------

fn extract_verb_group(toks: &[Tok], v_idx: usize) -> usize {
    let mut end = v_idx + 1;
    let first = &toks[v_idx].low;
    if is_aux(first) {
        while end < toks.len() {
            let w = toks[end].low.as_str();
            if w == "not" || w.ends_with("n't") || w == "never" {
                end += 1;
                continue;
            }
            if is_aux(w) {
                end += 1;
                continue;
            }
            if is_verb_form_after_aux(w, toks, end) {
                end += 1;
                break;
            }
            break;
        }
    }
    end
}

fn is_verb_form_after_aux(w: &str, toks: &[Tok], idx: usize) -> bool {
    // 系动词 be + 形容词性的 -ing / -ed：按主系表处理，不并入谓语动词组
    let prev = toks[idx - 1].low.as_str();
    if is_be_form(prev) {
        if ING_ADJS.contains(&w) || ED_ADJS.contains(&w) {
            return false;
        }
    }
    if is_base_verb(w) {
        return true;
    }
    if irregular_base(w).is_some() {
        return true;
    }
    if w.len() > 3 && (w.ends_with("ing") || w.ends_with("ed")) {
        return true;
    }
    false
}

fn scan_verb(toks: &[Tok], use_guard: bool) -> Option<usize> {
    let mut i = 0;
    while i < toks.len() {
        let w = toks[i].low.as_str();
        if is_adverb(w) || is_ambiguous_adverb(w) {
            i += 1;
            continue;
        }
        // 主语中的定语从句：The book that I bought is ... → 跳过关系词后的从句谓语
        if matches!(w, "who" | "which" | "that" | "whom" | "whose")
            && i > 0
            && !is_preposition(&toks[i - 1].low)
            && !is_aux(&toks[i - 1].low)
        {
            let mut j = i + 1;
            while j < toks.len() {
                let cw = toks[j].low.as_str();
                if is_aux(cw) {
                    break;
                }
                if is_finite_candidate(cw) {
                    let prev = toks[j - 1].low.as_str();
                    if !is_determiner_like(prev) && !is_preposition(prev) {
                        break;
                    }
                }
                j += 1;
            }
            if j < toks.len() {
                let rel_end = extract_verb_group(toks, j);
                i = rel_end.max(i + 1);
                continue;
            }
        }
        if i == 0 {
            if is_finite_candidate(w) {
                return Some(0);
            }
            i += 1;
            continue;
        }
        // 句首不定式作主语：To learn English is ...
        if i == 1 && toks[0].low == "to" && is_base_verb(w) && !is_aux(w) {
            i += 1;
            continue;
        }
        if is_finite_candidate(w) {
            if is_aux(w) {
                return Some(i);
            }
            let prev = toks[i - 1].low.as_str();
            if use_guard {
                if is_determiner_like(prev) || is_preposition(prev) || is_adjective_like(prev) {
                    i += 1;
                    continue;
                }
                if prev.ends_with("ing") || prev.ends_with("ed") {
                    i += 1;
                    continue;
                }
                if w.ends_with('s') && !is_base_verb(w) {
                    if let Some(nx) = toks.get(i + 1) {
                        if is_aux(&nx.low) {
                            i += 1;
                            continue;
                        }
                    }
                }
            }
            return Some(i);
        }
        i += 1;
    }
    None
}

fn find_verb_idx(toks: &[Tok]) -> Option<usize> {
    if let Some(i) = scan_verb(toks, true) {
        return Some(i);
    }
    scan_verb(toks, false)
}

// ---------------------------------------------------------------------------
// 名词短语 / 补足语边界
// ---------------------------------------------------------------------------

fn parse_np(toks: &[Tok], start: usize) -> Option<usize> {
    if start >= toks.len() {
        return None;
    }
    let first = toks[start].low.as_str();
    if is_preposition(first) || is_adverb(first) || is_ambiguous_adverb(first) {
        return None;
    }
    if matches!(first, "and" | "but" | "or" | "so" | "yet" | "to") {
        return None;
    }
    if is_object_pronoun(first) {
        return Some(start + 1);
    }
    if is_determiner_like(first) {
        let mut i = start + 1;
        let mut seen_noun = false;
        // 限定词本身是 "one"/"two" 等数词时，后面可能直接跟名词
        while i < toks.len() {
            let w = toks[i].low.as_str();
            if w != "of" && is_preposition(w) {
                break;
            }
            if w != "of" && is_adverb(w) {
                break;
            }
            if is_determiner_like(w) {
                break;
            }
            if is_subject_pronoun(w) && !matches!(w, "that" | "this" | "these" | "those") {
                break;
            }
            // 已经出现过名词后，再遇到形容词多半是宾语补足语（keep the room clean）
            if seen_noun && is_adjective_like(w) {
                break;
            }
            if w == "and" || w == "or" {
                match toks.get(i + 1) {
                    Some(nx)
                        if !is_subject_pronoun(&nx.low)
                            && !is_finite_candidate(&nx.low) =>
                    {
                        // 并列名词，继续
                    }
                    _ => break,
                }
            } else if is_finite_candidate(w) && !is_base_verb_noun(w) {
                // 看起来像动词 → 可能是定语从句开始
                // 但名词复数不是候选（base_from_third 限制），所以这里基本是真实动词/分词
                break;
            }
            let ended = toks[i].end_punct == Some(',');
            if !is_adjective_like(w) && !is_degree_adverb(w) {
                seen_noun = true;
            }
            i += 1;
            if ended {
                break;
            }
        }
        return Some(i.max(start + 1));
    }
    if is_adjective_like(first) {
        let mut i = start;
        while i < toks.len() && is_adjective_like(&toks[i].low) {
            i += 1;
        }
        if i < toks.len()
            && !is_preposition(&toks[i].low)
            && !is_adverb(&toks[i].low)
            && !is_determiner_like(&toks[i].low)
        {
            i += 1;
            while i < toks.len() {
                let w = toks[i].low.as_str();
                if w != "of" && is_preposition(w) {
                    break;
                }
                if is_adverb(w) || is_determiner_like(w) || is_subject_pronoun(w) {
                    break;
                }
                if w == "and" || w == "or" {
                    match toks.get(i + 1) {
                        Some(nx)
                            if !is_subject_pronoun(&nx.low)
                                && !is_finite_candidate(&nx.low) => {}
                        _ => break,
                    }
                } else if is_finite_candidate(w) && !is_base_verb_noun(w) {
                    break;
                }
                let ended = toks[i].end_punct == Some(',');
                i += 1;
                if ended {
                    break;
                }
            }
        }
        return Some(i.max(start + 1));
    }
    // 单个名词 / 专有名词 / 动名词
    let mut i = start + 1;
    if i < toks.len() && (toks[i].low == "and" || toks[i].low == "or") {
        if let Some(nx) = toks.get(i + 1) {
            if !is_subject_pronoun(&nx.low) && !is_finite_candidate(&nx.low) {
                if let Some(e) = parse_np(toks, i + 1) {
                    i = e;
                }
            }
        }
    }
    // 后置 of 短语属于名词短语本身
    if i < toks.len() && toks[i].low == "of" {
        if let Some(e) = parse_np(toks, i + 1) {
            i = e;
        }
    }
    Some(i)
}

/// 某些名词与动词同形，出现在冠词/限定词后时不应误判为从句动词（这里主要用于降低误切分）
fn is_base_verb_noun(_w: &str) -> bool {
    false
}

fn starts_adjective_phrase(toks: &[Tok]) -> bool {
    if toks.is_empty() {
        return false;
    }
    let w = toks[0].low.as_str();
    if is_adjective_like(w) {
        return true;
    }
    if is_degree_adverb(w) {
        if let Some(nx) = toks.get(1) {
            return is_adjective_like(&nx.low);
        }
    }
    false
}

fn trailing_boundary(toks: &[Tok]) -> Option<usize> {
    let mut i = 1;
    while i < toks.len() {
        let w = toks[i].low.as_str();
        let prep = is_preposition(w) && w != "of";
        let adv = is_adverb(w);
        let amb = is_ambiguous_adverb(w)
            && (i + 1 == toks.len()
                || is_preposition(&toks[i + 1].low)
                || is_adverb(&toks[i + 1].low)
                || is_ambiguous_adverb(&toks[i + 1].low));
        if prep || adv || amb {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn split_trailing(toks: &[Tok]) -> (usize, Option<String>) {
    if toks.is_empty() {
        return (0, None);
    }
    if let Some(i) = trailing_boundary(toks) {
        if i > 0 {
            return (i, Some(join_toks(&toks[i..])));
        }
    }
    (toks.len(), None)
}

fn split_subject(raw: &[Tok]) -> (Vec<Tok>, Vec<String>) {
    if raw.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let mut advs: Vec<String> = Vec::new();
    let mut start = 0usize;
    let mut end = raw.len();
    while start < end && is_adverb(&raw[start].low) {
        advs.push(raw[start].text.clone());
        start += 1;
    }
    while end > start && is_adverb(&raw[end - 1].low) {
        advs.push(raw[end - 1].text.clone());
        end -= 1;
    }
    if start >= end {
        return (raw.to_vec(), Vec::new());
    }
    let mut main = raw[start..end].to_vec();
    // 修剪主语开头的引号等无意义片段
    main.retain(|t| !t.text.is_empty());
    (main, advs)
}

/// 宾语从句 / 表语从句：that / whether / if / 疑问词 + 主语 + 谓语
fn looks_like_object_clause(toks: &[Tok]) -> bool {
    if toks.len() < 3 {
        return false;
    }
    let w = toks[0].low.as_str();
    if !matches!(
        w,
        "that" | "whether" | "if" | "who" | "what" | "which" | "when" | "where" | "why" | "how"
    ) {
        return false;
    }
    // 第三个词起出现谓语
    scan_verb(&toks[2..], true).is_some()
}

// ---------------------------------------------------------------------------
// 子句分析
// ---------------------------------------------------------------------------

fn empty_clause() -> ClauseStructure {
    ClauseStructure {
        label: None,
        conj: None,
        pattern: "无法识别".to_string(),
        pattern_code: String::new(),
        parts: Vec::new(),
        note: None,
    }
}

fn fail_clause(toks: &[Tok]) -> ClauseStructure {
    ClauseStructure {
        label: None,
        conj: None,
        pattern: "无法识别".to_string(),
        pattern_code: String::new(),
        parts: vec![("原文".to_string(), join_toks(toks))],
        note: Some("未能识别出谓语动词，可能是不完整片段".to_string()),
    }
}

fn analyze_clause(toks: &[Tok]) -> ClauseStructure {
    if toks.is_empty() {
        return empty_clause();
    }
    // Please 开头的祈使句
    if toks[0].low == "please" && toks.len() > 1 {
        let mut res = analyze_clause(&toks[1..]);
        res.note = Some(match res.note.take() {
            Some(n) => format!("祈使句（Please 开头）；{n}"),
            None => "祈使句（Please 开头）".to_string(),
        });
        return res;
    }

    // There be 句型
    if toks[0].low == "there" && toks.len() >= 3 {
        let mut j = 1usize;
        let mut vi = 1usize;
        let mut has_be = false;
        while j < toks.len() {
            let w = toks[j].low.as_str();
            if w == "not" || w.ends_with("n't") {
                j += 1;
                vi = j;
                continue;
            }
            if is_aux(w) {
                if is_be_form(w) {
                    has_be = true;
                }
                j += 1;
                vi = j;
                continue;
            }
            break;
        }
        if has_be {
            let rest = &toks[vi..];
            let mut parts = vec![
                ("引导词".to_string(), "There".to_string()),
                ("谓语".to_string(), join_toks(&toks[1..vi])),
            ];
            if !rest.is_empty() {
                if let Some(np_end) = parse_np(rest, 0) {
                    let subject = join_toks(&rest[..np_end]);
                    parts.push(("主语".to_string(), subject));
                    if np_end < rest.len() {
                        let (main_end, adv) = split_trailing(rest);
                        let _ = main_end;
                        let tail = adv.unwrap_or_else(|| join_toks(&rest[np_end..]));
                        parts.push(("状语".to_string(), tail));
                    }
                } else {
                    parts.push(("主语".to_string(), join_toks(rest)));
                }
            }
            return ClauseStructure {
                label: None,
                conj: None,
                pattern: "There be 句型".to_string(),
                pattern_code: "There be".to_string(),
                parts,
                note: Some("存在句（特殊句型，不计入五种基本句型）".to_string()),
            };
        }
    }

    // 一般疑问句：Do you ...? / Is he ...?
    if toks.len() >= 3 && is_aux(&toks[0].low) && is_subject_pronoun(&toks[1].low) {
        let mut re: Vec<Tok> = Vec::with_capacity(toks.len());
        re.push(toks[1].clone());
        re.push(toks[0].clone());
        re.extend_from_slice(&toks[2..]);
        let mut res = analyze_clause(&re);
        res.note = Some(match res.note.take() {
            Some(n) => format!("疑问句（已还原为陈述语序）；{n}"),
            None => "疑问句（已还原为陈述语序）".to_string(),
        });
        return res;
    }

    let v_idx = match find_verb_idx(toks) {
        Some(i) => i,
        None => return fail_clause(toks),
    };

    let (subject_toks, pre_advs) = split_subject(&toks[..v_idx]);
    let imperative = subject_toks.is_empty();
    let subject_text = if imperative {
        "you（祈使句省略）".to_string()
    } else {
        join_toks(&subject_toks)
    };

    let mut vend = extract_verb_group(toks, v_idx);
    let last_w = toks[vend - 1].low.as_str();
    let main_lemma = verb_lemma(last_w);

    let mut is_linking = false;
    if is_be_form(last_w) {
        is_linking = true;
    } else if let Some(kind) = linking_kind(&main_lemma) {
        if kind == 1 {
            is_linking = true;
        } else if let Some(nxt) = toks.get(vend) {
            let nl = nxt.low.as_str();
            let adj_next = is_adjective_like(nl)
                || (is_degree_adverb(nl)
                    && toks
                        .get(vend + 1)
                        .map(|t| is_adjective_like(&t.low))
                        .unwrap_or(false));
            if adj_next {
                is_linking = true;
            } else if nl == "like" && matches!(main_lemma.as_str(), "look" | "sound") {
                is_linking = true;
            } else if nl == "to"
                && matches!(main_lemma.as_str(), "seem" | "appear" | "prove" | "remain" | "stay")
            {
                is_linking = true;
            }
        }
    }

    // 短语动词：look at / give up / look forward to ...
    if !is_linking {
        for _ in 0..2 {
            if vend >= toks.len() {
                break;
            }
            let nx = toks[vend].low.as_str();
            let particles = phrasal_particles(&main_lemma);
            if particles.contains(&nx) {
                if main_lemma == "look"
                    && nx == "forward"
                    && toks.get(vend + 1).map(|t| t.low == "to").unwrap_or(false)
                {
                    vend += 2;
                } else {
                    vend += 1;
                }
            } else {
                break;
            }
        }
    }

    let verb_text = join_toks(&toks[v_idx..vend]);
    let rest = &toks[vend..];

    // ---- 主系表 ----
    if is_linking {
        let mut parts: Vec<(String, String)> = Vec::new();
        parts.push(("主语".to_string(), subject_text));
        if !pre_advs.is_empty() {
            parts.push(("状语".to_string(), pre_advs.join(" ")));
        }
        parts.push(("谓语".to_string(), verb_text));
        let (pred_end, pred_adv) = split_trailing(rest);
        let mut pred_text = join_toks(&rest[..pred_end]);
        let mut adv_after = pred_adv;
        if pred_text.is_empty() && !rest.is_empty() {
            pred_text = join_toks(rest);
            adv_after = None;
        }
        if pred_text.is_empty() {
            pred_text = "（无表语）".to_string();
        }
        parts.push(("表语".to_string(), pred_text));
        if let Some(a) = adv_after {
            parts.push(("状语".to_string(), a));
        }
        return ClauseStructure {
            label: None,
            conj: None,
            pattern: "主系表".to_string(),
            pattern_code: "SVP".to_string(),
            parts,
            note: None,
        };
    }

    // ---- 非系动词：先剥离动词后的前置状语 ----
    let mut advs_after: Vec<String> = Vec::new();
    let mut rest_s = rest;
    loop {
        if rest_s.is_empty() {
            break;
        }
        let w = rest_s[0].low.as_str();
        let next_is_bound = rest_s.len() == 1
            || is_preposition(&rest_s[1].low)
            || is_adverb(&rest_s[1].low)
            || is_ambiguous_adverb(&rest_s[1].low)
            || matches!(rest_s[1].low.as_str(), "and" | "but" | "or");
        if is_adverb(w) || (is_ambiguous_adverb(w) && next_is_bound) {
            advs_after.push(rest_s[0].text.clone());
            rest_s = &rest_s[1..];
        } else {
            break;
        }
    }

    let finish_sv = |subject_text: String,
                     pre_advs: &[String],
                     verb_text: String,
                     advs_after: &[String],
                     note: Option<String>| ClauseStructure {
        label: None,
        conj: None,
        pattern: "主谓".to_string(),
        pattern_code: "SV".to_string(),
        parts: {
            let mut parts: Vec<(String, String)> = Vec::new();
            parts.push(("主语".to_string(), subject_text.clone()));
            if !pre_advs.is_empty() {
                parts.push(("状语".to_string(), pre_advs.join(" ")));
            }
            parts.push(("谓语".to_string(), verb_text.clone()));
            if !advs_after.is_empty() {
                parts.push(("状语".to_string(), advs_after.join(" ")));
            }
            parts
        },
        note,
    };

    if rest_s.is_empty() {
        return finish_sv(subject_text, &pre_advs, verb_text, &advs_after, None);
    }

    // 介词短语直接作状语：He goes to school / The sun rises in the east.
    if is_preposition(&rest_s[0].low)
        && !(rest_s[0].low == "to"
            && rest_s.get(1).map(|t| is_base_verb(&t.low)).unwrap_or(false))
    {
        advs_after.push(join_toks(rest_s));
        return finish_sv(subject_text, &pre_advs, verb_text, &advs_after, None);
    }

    // to do：go/come to do 表目的（状语）；其余作宾语（He wants to go.）
    if rest_s[0].low == "to" && rest_s.get(1).map(|t| is_base_verb(&t.low)).unwrap_or(false) {
        if matches!(main_lemma.as_str(), "go" | "come") {
            advs_after.push(join_toks(rest_s));
            return finish_sv(subject_text, &pre_advs, verb_text, &advs_after, None);
        }
        let mut parts: Vec<(String, String)> = Vec::new();
        parts.push(("主语".to_string(), subject_text));
        if !pre_advs.is_empty() {
            parts.push(("状语".to_string(), pre_advs.join(" ")));
        }
        parts.push(("谓语".to_string(), verb_text));
        parts.push(("宾语".to_string(), join_toks(rest_s)));
        if !advs_after.is_empty() {
            parts.push(("状语".to_string(), advs_after.join(" ")));
        }
        return ClauseStructure {
            label: None,
            conj: None,
            pattern: "主谓宾".to_string(),
            pattern_code: "SVO".to_string(),
            parts,
            note: None,
        };
    }

    // 宾语从句：I think that he is right.
    if looks_like_object_clause(rest_s) {
        let mut parts: Vec<(String, String)> = Vec::new();
        parts.push(("主语".to_string(), subject_text));
        if !pre_advs.is_empty() {
            parts.push(("状语".to_string(), pre_advs.join(" ")));
        }
        parts.push(("谓语".to_string(), verb_text));
        parts.push(("宾语".to_string(), join_toks(rest_s)));
        if !advs_after.is_empty() {
            parts.push(("状语".to_string(), advs_after.join(" ")));
        }
        return ClauseStructure {
            label: None,
            conj: None,
            pattern: "主谓宾".to_string(),
            pattern_code: "SVO".to_string(),
            parts,
            note: Some("宾语为从句".to_string()),
        };
    }

    // 动名词短语作宾语：He enjoys reading books.
    if rest_s[0].low.len() > 4
        && rest_s[0].low.ends_with("ing")
        && !is_adjective_like(&rest_s[0].low)
    {
        let mut parts: Vec<(String, String)> = Vec::new();
        parts.push(("主语".to_string(), subject_text));
        if !pre_advs.is_empty() {
            parts.push(("状语".to_string(), pre_advs.join(" ")));
        }
        parts.push(("谓语".to_string(), verb_text));
        parts.push(("宾语".to_string(), join_toks(rest_s)));
        if !advs_after.is_empty() {
            parts.push(("状语".to_string(), advs_after.join(" ")));
        }
        return ClauseStructure {
            label: None,
            conj: None,
            pattern: "主谓宾".to_string(),
            pattern_code: "SVO".to_string(),
            parts,
            note: None,
        };
    }

    // 解析第一个宾语名词短语
    let np_end = match parse_np(rest_s, 0) {
        Some(e) if e > 0 => e,
        _ => {
            let rem_txt = join_toks(rest_s);
            let w0 = rest_s[0].low.as_str();
            if matches!(w0, "and" | "but" | "or") {
                return finish_sv(
                    subject_text,
                    &pre_advs,
                    verb_text,
                    &advs_after,
                    Some(format!("并列成分：{rem_txt}")),
                );
            }
            advs_after.push(rem_txt);
            return finish_sv(subject_text, &pre_advs, verb_text, &advs_after, None);
        }
    };
    let obj1 = join_toks(&rest_s[..np_end]);
    let rem = &rest_s[np_end..];

    let mut pattern = ("主谓宾", "SVO");
    let mut extra_part: Option<(String, String)> = None;
    let mut note: Option<String> = None;
    let mut leftover: &[Tok] = rem;

    // 1) to do 作宾语补足语
    if !rem.is_empty()
        && rem[0].low == "to"
        && rem.get(1).map(|t| is_base_verb(&t.low)).unwrap_or(false)
        && allows_to_inf_comp(&main_lemma)
    {
        extra_part = Some(("宾语补足语".to_string(), join_toks(rem)));
        pattern = ("主谓宾补", "SVOC");
        leftover = &[];
    }
    // 2) 省略 to 的不定式作宾语补足语
    else if !rem.is_empty()
        && is_base_verb(&rem[0].low)
        && !is_aux(&rem[0].low)
        && bare_inf_verbs(&main_lemma)
    {
        extra_part = Some(("宾语补足语".to_string(), join_toks(rem)));
        pattern = ("主谓宾补", "SVOC");
        leftover = &[];
    }
    // 3) 形容词（短语）作宾语补足语：make me happy / keep the room clean
    else if starts_adjective_phrase(rem) {
        let (main_end, adv) = split_trailing(rem);
        let comp = if main_end > 0 {
            join_toks(&rem[..main_end])
        } else {
            join_toks(rem)
        };
        extra_part = Some(("宾语补足语".to_string(), comp));
        pattern = ("主谓宾补", "SVOC");
        if let Some(a) = adv {
            advs_after.push(a);
        }
        leftover = &[];
    }
    // 4) 双宾语：give me a book
    else if !rem.is_empty()
        && allows_double_object(&main_lemma)
        && !is_preposition(&rem[0].low)
        && !is_adverb(&rem[0].low)
        && !is_ambiguous_adverb(&rem[0].low)
    {
        if let Some(np2_end) = parse_np(rem, 0) {
            if np2_end > 0 {
                let np2 = join_toks(&rem[..np2_end]);
                extra_part = Some(("直接宾语".to_string(), np2));
                pattern = ("主谓双宾", "SVOO");
                if np2_end < rem.len() {
                    advs_after.push(join_toks(&rem[np2_end..]));
                }
                leftover = &[];
            }
        }
    }
    // 5) 名词作宾语补足语：We elected him monitor.
    if extra_part.is_none()
        && !rem.is_empty()
        && allows_noun_comp(&main_lemma)
        && !is_preposition(&rem[0].low)
        && !is_adverb(&rem[0].low)
    {
        if let Some(np2_end) = parse_np(rem, 0) {
            if np2_end > 0 {
                extra_part = Some(("宾语补足语".to_string(), join_toks(&rem[..np2_end])));
                pattern = ("主谓宾补", "SVOC");
                if np2_end < rem.len() {
                    advs_after.push(join_toks(&rem[np2_end..]));
                }
                leftover = &[];
            }
        }
    }

    if extra_part.is_none() && !leftover.is_empty() {
        let w0 = leftover[0].low.as_str();
        if matches!(w0, "and" | "but" | "or") {
            note = Some(format!("并列成分：{}", join_toks(leftover)));
        } else {
            advs_after.push(join_toks(leftover));
        }
    }

    let mut parts: Vec<(String, String)> = Vec::new();
    parts.push(("主语".to_string(), subject_text));
    if !pre_advs.is_empty() {
        parts.push(("状语".to_string(), pre_advs.join(" ")));
    }
    parts.push(("谓语".to_string(), verb_text));
    parts.push(("宾语".to_string(), obj1));
    if let Some((role, txt)) = extra_part {
        parts.push((role, txt));
    }
    if !advs_after.is_empty() {
        parts.push(("状语".to_string(), advs_after.join(" ")));
    }
    ClauseStructure {
        label: None,
        conj: None,
        pattern: pattern.0.to_string(),
        pattern_code: pattern.1.to_string(),
        parts,
        note,
    }
}

// ---------------------------------------------------------------------------
// 整句切分
// ---------------------------------------------------------------------------

fn has_verb_index_ge1(toks: &[Tok]) -> bool {
    match scan_verb(toks, true) {
        Some(i) => i >= 1,
        None => false,
    }
}

fn split_coordinate(toks: &[Tok]) -> Vec<(Option<String>, &[Tok])> {
    let mut cuts: Vec<(usize, String)> = Vec::new();
    for i in 1..toks.len().saturating_sub(1) {
        let w = toks[i].low.as_str();
        if !COORDINATORS.contains(&w) {
            continue;
        }
        if w == "so" && toks.get(i + 1).map(|t| t.low == "that").unwrap_or(false) {
            continue;
        }
        let left = &toks[..i];
        let right = &toks[i + 1..];
        if scan_verb(left, true).is_some() && has_verb_index_ge1(right) {
            cuts.push((i, w.to_string()));
        }
    }
    if cuts.is_empty() {
        return vec![(None, toks)];
    }
    let mut out: Vec<(Option<String>, &[Tok])> = Vec::new();
    let mut start = 0usize;
    let mut conj: Option<String> = None;
    for (cut, c) in cuts {
        out.push((conj.clone(), &toks[start..cut]));
        start = cut + 1;
        conj = Some(c);
    }
    out.push((conj, &toks[start..]));
    out
}

pub fn analyze(sentence: &str) -> SentenceStructure {
    let toks_all = tokenize(sentence);
    if toks_all.is_empty() {
        return SentenceStructure {
            clauses: Vec::new(),
            lead_clause: None,
            tail_clause: None,
        };
    }

    let mut toks: &[Tok] = &toks_all;
    let mut lead_clause: Option<String> = None;

    // 1) 句首状语从句：When I got home, ...
    if let Some(first) = toks.first() {
        if SUBORDINATORS.contains(&first.low.as_str()) {
            if let Some(comma_idx) = toks.iter().position(|t| t.end_punct == Some(',')) {
                if comma_idx > 0 && comma_idx + 1 < toks.len() {
                    lead_clause = Some(join_toks(&toks[..=comma_idx]));
                    toks = &toks[comma_idx + 1..];
                }
            }
        }
    }

    // 2) 句尾状语从句：... because / when / if ...
    let mut tail_clause: Option<String> = None;
    for i in 2..toks.len() {
        let w = toks[i].low.as_str();
        if TAIL_SUBORDINATORS.contains(&w) {
            let left = &toks[..i];
            let right = &toks[i + 1..];
            if scan_verb(left, true).is_some() && scan_verb(right, true).is_some() {
                tail_clause = Some(join_toks(&toks[i..]));
                toks = left;
                break;
            }
        }
    }

    // 3) 并列句拆分
    let chunks = split_coordinate(toks);
    let multi = chunks.len() > 1;
    let mut clauses: Vec<ClauseStructure> = Vec::new();
    for (idx, (conj, part)) in chunks.iter().enumerate() {
        if part.is_empty() {
            continue;
        }
        let mut c = analyze_clause(part);
        if multi {
            c.label = Some(format!("分句 {}", idx + 1));
            c.conj = conj.clone();
        }
        clauses.push(c);
    }

    SentenceStructure {
        clauses,
        lead_clause,
        tail_clause,
    }
}

// ---------------------------------------------------------------------------
// 单元测试
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn pat(s: &str) -> String {
        let st = analyze(s);
        st.clauses
            .iter()
            .map(|c| c.pattern.clone())
            .collect::<Vec<_>>()
            .join("+")
    }

    fn parts(s: &str) -> Vec<(String, String)> {
        analyze(s).clauses[0].parts.clone()
    }

    #[test]
    fn five_patterns() {
        assert_eq!(pat("The sun rises in the east."), "主谓");
        assert_eq!(pat("I like apples."), "主谓宾");
        assert_eq!(pat("He gave me a book."), "主谓双宾");
        assert_eq!(pat("She made him happy."), "主谓宾补");
        assert_eq!(pat("She is a teacher."), "主系表");
    }

    #[test]
    fn linking_variants() {
        assert_eq!(pat("She is very happy today."), "主系表");
        assert_eq!(pat("He became a doctor."), "主系表");
        assert_eq!(pat("The leaves turn green."), "主系表");
        assert_eq!(pat("He looks at the picture."), "主谓宾");
        assert_eq!(pat("She looks happy."), "主系表");
        assert_eq!(pat("He was tired."), "主系表");
        assert_eq!(pat("The book is interesting."), "主系表");
    }

    #[test]
    fn complex_components() {
        let p = parts("I asked him to leave.");
        assert!(p.iter().any(|(r, t)| r == "宾语" && t == "him"));
        assert!(p.iter().any(|(r, t)| r == "宾语补足语" && t == "to leave"));

        let p = parts("The teacher made us read the text.");
        assert!(p.iter().any(|(r, t)| r == "宾语补足语" && t == "read the text"));

        let p = parts("My mother bought me a book.");
        assert!(p.iter().any(|(r, t)| r == "直接宾语" && t == "a book"));

        let p = parts("He does not like apples.");
        assert!(p.iter().any(|(r, t)| r == "谓语" && t == "does not like"));
        assert!(p.iter().any(|(r, t)| r == "宾语" && t == "apples"));

        let p = parts("He is looking at the picture.");
        assert!(p.iter().any(|(r, t)| r == "谓语" && t == "is looking at"));
    }

    #[test]
    fn clauses_and_compound() {
        let st = analyze("When I got home, I found a letter.");
        assert_eq!(st.lead_clause.as_deref(), Some("When I got home"));
        assert_eq!(st.clauses[0].pattern, "主谓宾");

        let st = analyze("I like apples because they are sweet.");
        assert_eq!(st.tail_clause.as_deref(), Some("because they are sweet"));
        assert_eq!(st.clauses[0].pattern, "主谓宾");

        let st = analyze("I like apples and he likes bananas.");
        assert_eq!(st.clauses.len(), 2);
        assert_eq!(st.clauses[0].pattern, "主谓宾");
        assert_eq!(st.clauses[1].pattern, "主谓宾");
    }

    #[test]
    fn misc() {
        assert_eq!(pat("He runs fast."), "主谓");
        assert_eq!(pat("Reading books is fun."), "主系表");
        assert_eq!(pat("To learn English is important."), "主系表");
        assert_eq!(pat("Open the door."), "主谓宾");
        assert_eq!(pat("Do you like apples?"), "主谓宾");
        assert_eq!(pat("He gets up early."), "主谓");
        assert_eq!(pat("He looks like his father."), "主系表");
        assert_eq!(pat("I think that he is right."), "主谓宾");
        assert_eq!(pat("There is a book on the desk."), "There be 句型");
        assert_eq!(pat("She kept silent."), "主系表");
        assert_eq!(pat("She kept the room clean."), "主谓宾补");
        assert_eq!(pat("He wants to go."), "主谓宾");
        assert_eq!(pat("He goes to school."), "主谓");
    }

    #[test]
    fn more_sentences() {
        assert_eq!(pat("The book that I bought is interesting."), "主系表");
        assert_eq!(pat("The letter was written by Tom."), "主谓");
        assert_eq!(pat("My father often takes me to the park."), "主谓宾");
        assert_eq!(pat("He asked me a question."), "主谓双宾");
        assert_eq!(pat("I want you to help me."), "主谓宾补");
        assert_eq!(pat("We elected him monitor."), "主谓宾补");
        assert_eq!(pat("He painted the wall white."), "主谓宾补");
        assert_eq!(pat("I saw him cross the street."), "主谓宾补");
        assert_eq!(pat("I don't know whether he will come."), "主谓宾");
        assert_eq!(pat("There will be a meeting tomorrow."), "There be 句型");
        assert_eq!(pat("He didn't like it."), "主谓宾");
        assert_eq!(pat("The children are playing games."), "主谓宾");
        assert_eq!(pat("She has finished her homework."), "主谓宾");
        assert_eq!(pat("He can swim."), "主谓");
        assert_eq!(pat("The old man lives alone."), "主谓");
        assert_eq!(pat("She seems to be happy."), "主系表");
        let p = parts("My father often takes me to the park.");
        assert!(p.iter().any(|(r, t)| r == "状语" && t == "often"));
        let p = parts("There is a book on the desk.");
        assert!(p.iter().any(|(r, t)| r == "主语" && t == "a book"));
        assert!(p.iter().any(|(r, t)| r == "状语" && t == "on the desk"));
    }
}