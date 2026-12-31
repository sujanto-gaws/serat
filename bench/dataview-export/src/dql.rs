//! A small lexer for DQL that finds every place vault text can stand, and hands
//! each piece to a callback that may replace it. The same walk, with the reverse
//! map as the callback, rebuilds the original: that is the backwards proof.
//!
//! Strings, links, tags and comments are replaced. Words and numbers outside
//! those are the query's shape; they stay in clear unless the callback replaces
//! them, and every one is reported so the owner sees it.

/// What a piece of text handed to the callback is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A part of a string or link: a name, path segment, heading, alias or text.
    Text,
    /// One segment of a tag.
    Tag,
    /// The body of a comment line.
    Comment,
    /// A word outside strings that is not part of DQL: usually a field name.
    Word,
    /// A number or date outside strings.
    Number,
    /// A string left in clear by rule (a date, duration, format or type name).
    Literal,
}

const KEYWORDS: &str = "table list task calendar without id from where sort group by flatten limit \
    as asc desc ascending descending and or not true false null this file outgoing csv";
const FUNCTIONS: &str = "object list array date dur number string link embed elink typeof round \
    trunc floor ceil min max sum product reduce average minby maxby contains icontains econtains \
    containsword extract sort reverse length nonnull firstvalue all any none join filter unique \
    map flat slice regextest regexmatch regexreplace replace lower upper split startswith \
    endswith padleft padright substring truncate default choice display hash striptime localtime \
    dateformat durationformat currencyformat meta";
const FILE_ATTRIBUTES: &str = "name folder path ext link size ctime cday mtime mday tags etags \
    inlinks outlinks aliases tasks lists frontmatter day starred";
/// Words that `date(...)` and `dur(...)` read as values.
const TIME_WORDS: &str = "today now tomorrow yesterday sow eow som eom soy eoy s sec secs second \
    seconds m min mins minute minutes h hr hrs hour hours d day days w wk wks week weeks mo month \
    months yr yrs year years";
const TYPE_NAMES: &str =
    "number string date duration boolean link array object function null widget html unknown";
const EXTENSIONS: &str = "md pdf png jpg jpeg gif svg webp csv canvas docx xlsx pptx epub eml";

fn has(list: &str, word: &str) -> bool {
    list.split_whitespace()
        .any(|w| w.eq_ignore_ascii_case(word))
}

/// Whether `word` is one of DQL's own keywords, which can never be replaced.
pub fn is_keyword(word: &str) -> bool {
    has(KEYWORDS, word)
}

/// Whether `word` is one of DQL's own keywords, functions or attributes.
pub fn is_own(word: &str) -> bool {
    [KEYWORDS, FUNCTIONS, FILE_ATTRIBUTES, TIME_WORDS, TYPE_NAMES]
        .iter()
        .any(|list| has(list, word))
}

/// The quoted source strings of a query's `FROM` clause, as written.
pub fn sources(query: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut in_from = false;
    let mut chars = query.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if c == '"' {
            let end = string_end(query, i + 1, '"');
            if in_from {
                found.push(query[i + 1..end].to_owned());
            }
            while chars.peek().is_some_and(|&(j, _)| j <= end) {
                chars.next();
            }
        } else if c.is_alphabetic() {
            let mut word = String::from(c);
            while let Some(&(_, n)) = chars.peek().filter(|&&(_, n)| word_char(n)) {
                word.push(n);
                chars.next();
            }
            match word.to_ascii_lowercase().as_str() {
                "from" => in_from = true,
                "where" | "sort" | "group" | "flatten" | "limit" => in_from = false,
                _ => {}
            }
        }
    }
    found
}

/// Whether the result can depend on how replaced names sort, which placeholders
/// do not keep.
pub fn depends_on_order(query: &str) -> bool {
    let words = query
        .split(|c: char| !word_char(c))
        .any(|w| has("sort min max minby maxby", w));
    let squeezed: String = query
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '=')
        .collect();
    words
        || [">\"", "<\"", "\">", "\"<", ">[[", "<[[", "]]>", "]]<"]
            .iter()
            .any(|p| squeezed.contains(p))
}

/// Whether the query reads the note it stands in.
pub fn reads_this(query: &str) -> bool {
    query.contains("[[]]")
        || query.contains("[[#")
        || query
            .split(|c: char| !word_char(c))
            .any(|w| w.eq_ignore_ascii_case("this"))
}

fn word_char(c: char) -> bool {
    c == '_'
        || c == '-'
        || c.is_alphanumeric()
        || (!c.is_ascii() && !c.is_whitespace() && !"“”‘’«»".contains(c))
}

/// The byte offset of the closing quote, or the end of the text: an unterminated
/// string is all string, so nothing after it stays in clear.
fn string_end(s: &str, from: usize, close: char) -> usize {
    let mut escaped = false;
    for (i, c) in s[from..].char_indices() {
        if escaped {
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == close {
            return from + i;
        }
    }
    s.len()
}

/// The callback: the replacement for a piece, or `None` to leave it. The flag says
/// that the piece stands in the text argument of a function that matches part of a
/// text.
pub type Replace<'a> = dyn FnMut(Kind, &str, bool) -> Option<String> + 'a;

/// Whether argument `n` of `call` is the text that is searched for.
fn text_argument(call: &str, n: usize) -> bool {
    match call {
        "regexmatch" | "regextest" => n == 0,
        "contains" | "icontains" | "econtains" | "containsword" | "startswith" | "endswith"
        | "regexreplace" | "replace" | "split" => n >= 1,
        _ => false,
    }
}

/// Rewrites `query`, passing every piece that may hold vault text to `f`.
pub fn rewrite(query: &str, f: &mut Replace<'_>) -> String {
    let mut out = String::new();
    rewrite_code(query, &mut out, f);
    out
}

/// Whether `c` could be part of a name: not ASCII punctuation or white space.
fn name_char(c: char) -> bool {
    !(c.is_ascii_punctuation() || c.is_whitespace())
}

fn put(kind: Kind, piece: &str, arg: bool, out: &mut String, f: &mut Replace<'_>) {
    match f(kind, piece, arg) {
        Some(new) => out.push_str(&new),
        None => out.push_str(piece),
    }
}

fn rewrite_code(s: &str, out: &mut String, f: &mut Replace<'_>) {
    // The functions whose parentheses are open, each with the argument reached.
    let mut calls: Vec<(String, usize)> = Vec::new();
    let mut last_word = String::new();
    let mut after_file_dot = false;
    let mut i = 0;
    while let Some(c) = s[i..].chars().next() {
        let rest = &s[i..];
        // Outside a string, `//` starts a comment wherever it stands.
        if rest.starts_with("//") {
            let len = rest.find('\n').unwrap_or(rest.len());
            let body = &rest[2..len];
            let text = body.trim();
            let start = body.len() - body.trim_start().len();
            out.push_str("//");
            if text.is_empty() {
                out.push_str(body);
            } else {
                out.push_str(&body[..start]);
                put(Kind::Comment, text, false, out, f);
                out.push_str(&body[start + text.len()..]);
            }
            i += len;
            continue;
        }
        let close = match c {
            '"' | '\'' => Some(c),
            '“' => Some('”'),
            '‘' => Some('’'),
            '«' => Some('»'),
            _ => None,
        };
        if let Some(close) = close {
            let start = i + c.len_utf8();
            let end = string_end(s, start, close);
            out.push(c);
            let (call, n) = calls
                .last()
                .map_or(("", 0), |(call, n)| (call.as_str(), *n));
            let arg = calls.iter().any(|(call, n)| text_argument(call, *n));
            let text = &s[start..end];
            let regex = matches!(call, "regexmatch" | "regextest" if n == 0)
                || (call == "regexreplace" && n >= 1);
            if regex {
                pattern(text, out, f);
            } else if dataview_constant(s, i, text) {
                put(Kind::Literal, text, arg, out, f);
            } else {
                string(text, call, arg, out, f);
            }
            i = end;
            if end < s.len() {
                out.push(close);
                i += close.len_utf8();
            }
        } else if rest.starts_with("[[") {
            let end = rest.find("]]").map_or(s.len(), |e| i + e);
            out.push_str("[[");
            link(&s[i + 2..end], out, f);
            i = end;
            if end < s.len() {
                out.push_str("]]");
                i += 2;
            }
        } else if c == '#' && rest[1..].chars().next().is_some_and(word_char) {
            let len = rest[1..]
                .find(|n: char| !(word_char(n) || n == '/'))
                .unwrap_or(rest.len() - 1);
            out.push('#');
            tag(&rest[1..=len], out, f);
            i += 1 + len;
        } else if c.is_ascii_digit() {
            let len = rest
                .find(|n: char| !(n.is_ascii_alphanumeric() || "-:._+".contains(n)))
                .unwrap_or(rest.len());
            let number = rest[..len].trim_end_matches(['.', '-', ':', '+']);
            put(Kind::Number, number, false, out, f);
            i += number.len();
        } else if word_char(c) && c != '-' {
            let len = rest.find(|n: char| !word_char(n)).unwrap_or(rest.len());
            let word = &rest[..len];
            let call = rest[len..].trim_start().starts_with('(');
            let in_time =
                matches!(calls.last(), Some((call, _)) if call == "date" || call == "dur");
            let own = is_keyword(word)
                || (call && has(FUNCTIONS, word))
                || (after_file_dot && has(FILE_ATTRIBUTES, word))
                || (in_time && has(TIME_WORDS, word));
            if own {
                out.push_str(word);
            } else {
                put(Kind::Word, word, false, out, f);
            }
            after_file_dot = word.eq_ignore_ascii_case("file") && rest[len..].starts_with('.');
            last_word = word.to_ascii_lowercase();
            i += len;
        } else {
            if c == ','
                && let Some((_, n)) = calls.last_mut()
            {
                *n += 1;
            }
            // A list or object keeps its commas to itself.
            if c == '(' {
                calls.push((std::mem::take(&mut last_word), 0));
            } else if c == '[' || c == '{' {
                calls.push((String::new(), 0));
            } else if matches!(c, ')' | ']' | '}') {
                calls.pop();
            }
            if !c.is_whitespace() {
                last_word.clear();
            }
            out.push(c);
            i += c.len_utf8();
        }
    }
}

/// A value Dataview itself gives: a file extension, or the type of a link.
fn dataview_constant(s: &str, at: usize, text: &str) -> bool {
    let before = s[..at]
        .trim_end()
        .trim_end_matches(['=', '!', ','])
        .trim_end()
        .to_ascii_lowercase();
    (before.ends_with("file.ext") && has(EXTENSIONS, text))
        || (before.ends_with(".type") && s.contains("meta(") && has("header block file", text))
}

/// The length of a backslash escape. A letter after it is kept only if it is one
/// of the usual classes; any other could be the start of a name.
fn escape(rest: &str) -> usize {
    let slashes = rest.len() - rest.trim_start_matches('\\').len();
    slashes
        + match rest[slashes..].chars().next() {
            Some(c) if c.is_ascii_punctuation() => 1,
            Some(c) if slashes <= 2 && "dDwWsSbBntr".contains(c) => 1,
            _ => 0,
        }
}

/// The length of a `[...]` made of ranges, classes and punctuation only, else 1.
fn class(rest: &str) -> usize {
    let Some(end) = rest.find(']') else {
        return 1;
    };
    let mut body = rest[1..end].to_owned();
    for own in ["a-z", "A-Z", "0-9", "\\d", "\\w", "\\s"] {
        body = body.replace(own, "");
    }
    if body.chars().any(name_char) {
        1
    } else {
        end + 1
    }
}

/// The length of a `{2,5}`, else 1.
fn count(rest: &str) -> usize {
    match rest.find('}') {
        Some(end) if rest[1..end].chars().all(|c| c.is_ascii_digit() || c == ',') => end + 1,
        _ => 1,
    }
}

/// A regular expression: its escapes, operators, counts and ranges stay, and each
/// run of letters and digits between them is replaced.
fn pattern(text: &str, out: &mut String, f: &mut Replace<'_>) {
    let mut i = 0;
    while let Some(c) = text[i..].chars().next() {
        let rest = &text[i..];
        let kept = if c == '\\' {
            escape(rest)
        } else if c == '[' {
            class(rest)
        } else if c == '{' {
            count(rest)
        } else if c == '$' {
            1 + rest[1..].len()
                - rest[1..]
                    .trim_start_matches(|d: char| d.is_ascii_digit())
                    .len()
        } else if rest.starts_with("(?i)") {
            4
        } else if name_char(c) {
            0
        } else {
            c.len_utf8()
        };
        if kept > 0 {
            out.push_str(&rest[..kept]);
            i += kept;
        } else {
            let len = rest.find(|n: char| !name_char(n)).unwrap_or(rest.len());
            put(Kind::Text, &rest[..len], true, out, f);
            i += len;
        }
    }
}

/// `2026-03`, `2026-03-01` and `2026-03-01T09:00`.
fn is_date(s: &str) -> bool {
    let shape: String = s
        .chars()
        .map(|c| if c.is_ascii_digit() { '0' } else { c })
        .collect();
    shape == "0000-00"
        || shape == "0000-00-00"
        || shape
            .strip_prefix("0000-00-00T")
            .is_some_and(|time| time.chars().all(|c| "0:.+-Z".contains(c)))
}

fn is_duration(s: &str) -> bool {
    s.split(',').all(|part| {
        let part = part.trim();
        let unit = part.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.');
        unit.len() < part.len() && has(TIME_WORDS, unit.trim())
    })
}

/// Whether a string is left in clear by rule.
fn clear_literal(text: &str, call: &str) -> bool {
    // Symbols alone: replaced if they are a vault name, else shown in the review.
    !text.chars().any(char::is_alphanumeric)
        || is_date(text)
        || is_duration(text)
        || has(TYPE_NAMES, text)
        || (matches!(call, "dateformat" | "durationformat")
            && text
                .chars()
                .all(|c| !c.is_alphabetic() || "yMLdHhmsSEcaqkWoZzDtfX".contains(c)))
}

fn string(text: &str, call: &str, arg: bool, out: &mut String, f: &mut Replace<'_>) {
    if clear_literal(text, call) {
        // A date can be a note's name, so the callback still sees it.
        put(Kind::Literal, text, arg, out, f);
        return;
    }
    let mut rest = text;
    while let Some(open) = rest.find("[[") {
        let Some(len) = rest[open + 2..].find("]]") else {
            break;
        };
        path(&rest[..open], arg, out, f);
        out.push_str("[[");
        link(&rest[open + 2..open + 2 + len], out, f);
        out.push_str("]]");
        rest = &rest[open + len + 4..];
    }
    match rest
        .strip_prefix('#')
        .filter(|n| !n.is_empty() && n.chars().all(|c| word_char(c) || c == '/'))
    {
        Some(name) => {
            out.push('#');
            tag(name, out, f);
        }
        None => path(rest, arg, out, f),
    }
}

fn link(inner: &str, out: &mut String, f: &mut Replace<'_>) {
    let (target, alias) = match inner.split_once('|') {
        Some((t, a)) => (t, Some(a)),
        None => (inner, None),
    };
    for (n, part) in target.split('#').enumerate() {
        if n > 0 {
            out.push('#');
        }
        let part = match part.strip_prefix('^') {
            Some(block) => {
                out.push('^');
                block
            }
            None => part,
        };
        path(part, false, out, f);
    }
    if let Some(alias) = alias {
        out.push('|');
        path(alias, false, out, f);
    }
}

fn tag(name: &str, out: &mut String, f: &mut Replace<'_>) {
    for (n, part) in name.split('/').enumerate() {
        if n > 0 {
            out.push('/');
        }
        if !part.is_empty() {
            put(Kind::Tag, part, false, out, f);
        }
    }
}

/// Text that may be a path: each segment is replaced by itself, so the number of
/// segments, a known extension and surrounding spaces stay.
fn path(text: &str, arg: bool, out: &mut String, f: &mut Replace<'_>) {
    for (n, segment) in text.split('/').enumerate() {
        if n > 0 {
            out.push('/');
        }
        let core = segment.trim();
        let start = segment.len() - segment.trim_start().len();
        out.push_str(&segment[..start]);
        let stem = match core.rsplit_once('.') {
            Some((stem, ext)) if !stem.is_empty() && has(EXTENSIONS, ext) => stem,
            _ => core,
        };
        if stem.chars().any(char::is_alphanumeric) {
            put(Kind::Text, stem, arg, out, f);
        } else if !stem.is_empty() {
            // Symbols alone can still be a folder's name.
            put(Kind::Literal, stem, arg, out, f);
        }
        out.push_str(&segment[start + stem.len()..]);
    }
}
