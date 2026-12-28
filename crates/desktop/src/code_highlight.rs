//! Lightweight, zero-dependency syntax highlighting for Quick Look code previews.
//! Uses Papka's semantic palette so colors stay calm and readable in both themes.
use std::ops::Range;
use std::path::Path;
use gpui::{FontStyle, FontWeight, HighlightStyle, rgb_to_hsla};
use crate::theme::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Lang {
    Rust,
    Python,
    JsTs,
    Json,
    Toml,
    Yaml,
    Markup,
    Css,
    CLike,
    Go,
    Shell,
    Sql,
    Ini,
}

fn detect(path: &Path) -> Option<(Lang, &'static str)> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "rs" => (Lang::Rust, "Rust"),
        "py" | "pyw" => (Lang::Python, "Python"),
        "js" | "mjs" | "cjs" | "jsx" => (Lang::JsTs, "JavaScript"),
        "ts" | "mts" | "tsx" => (Lang::JsTs, "TypeScript"),
        "json" | "jsonc" => (Lang::Json, "JSON"),
        "toml" => (Lang::Toml, "TOML"),
        "yaml" | "yml" => (Lang::Yaml, "YAML"),
        "xml" | "svg" => (Lang::Markup, "XML"),
        "html" | "htm" => (Lang::Markup, "HTML"),
        "css" | "scss" => (Lang::Css, "CSS"),
        "c" | "h" => (Lang::CLike, "C"),
        "cpp" | "cc" | "cxx" | "hpp" => (Lang::CLike, "C++"),
        "cs" => (Lang::CLike, "C#"),
        "java" => (Lang::CLike, "Java"),
        "go" => (Lang::Go, "Go"),
        "sh" | "bash" | "zsh" => (Lang::Shell, "Shell"),
        "ps1" | "psm1" => (Lang::Shell, "PowerShell"),
        "bat" | "cmd" => (Lang::Ini, "Batch"),
        "sql" => (Lang::Sql, "SQL"),
        "ini" | "cfg" | "conf" => (Lang::Ini, "INI"),
        _ => return None,
    })
}

pub(crate) fn language_label(path: &Path) -> Option<&'static str> {
    detect(path).map(|(_, name)| name)
}

fn style(color: u32, weight: Option<FontWeight>, italic: bool) -> HighlightStyle {
    HighlightStyle {
        color: Some(rgb_to_hsla(rgb(color))),
        font_weight: weight,
        font_style: italic.then_some(FontStyle::Italic),
        ..Default::default()
    }
}

fn is_ident_start(b: u8) -> bool { b.is_ascii_alphabetic() || b == b'_' }
fn is_ident_continue(b: u8) -> bool { b.is_ascii_alphanumeric() || b == b'_' }

fn is_keyword(lang: Lang, word: &str) -> bool {
    match lang {
        Lang::Rust => matches!(word,
            "fn" | "let" | "mut" | "pub" | "struct" | "enum" | "impl" | "trait" | "for" | "in"
            | "while" | "loop" | "if" | "else" | "match" | "return" | "use" | "mod" | "crate"
            | "super" | "self" | "Self" | "const" | "static" | "type" | "where" | "async" | "await"
            | "move" | "ref" | "as" | "break" | "continue" | "unsafe" | "extern" | "true" | "false"),
        Lang::Python => matches!(word,
            "def" | "class" | "import" | "from" | "as" | "return" | "if" | "elif" | "else"
            | "for" | "in" | "while" | "try" | "except" | "finally" | "with" | "pass" | "break"
            | "continue" | "yield" | "lambda" | "and" | "or" | "not" | "is" | "None" | "True"
            | "False" | "async" | "await" | "raise" | "global" | "nonlocal"),
        Lang::JsTs => matches!(word,
            "function" | "const" | "let" | "var" | "return" | "if" | "else" | "for" | "while"
            | "switch" | "case" | "default" | "break" | "continue" | "class" | "extends"
            | "implements" | "interface" | "type" | "enum" | "import" | "export" | "from" | "as"
            | "new" | "this" | "super" | "try" | "catch" | "finally" | "throw" | "async" | "await"
            | "typeof" | "instanceof" | "in" | "of" | "true" | "false" | "null" | "undefined"),
        Lang::CLike => matches!(word,
            "if" | "else" | "for" | "while" | "do" | "switch" | "case" | "default" | "break"
            | "continue" | "return" | "class" | "struct" | "enum" | "union" | "namespace" | "using"
            | "public" | "private" | "protected" | "internal" | "static" | "const" | "readonly"
            | "virtual" | "override" | "void" | "auto" | "var" | "new" | "delete" | "this" | "try"
            | "catch" | "finally" | "throw" | "async" | "await" | "template" | "typename" | "sizeof"
            | "typedef" | "extern" | "inline" | "true" | "false" | "null" | "nullptr"),
        Lang::Go => matches!(word,
            "func" | "package" | "import" | "var" | "const" | "type" | "struct" | "interface"
            | "map" | "chan" | "if" | "else" | "for" | "range" | "switch" | "case" | "default"
            | "select" | "return" | "go" | "defer" | "break" | "continue" | "true" | "false" | "nil"),
        Lang::Shell => matches!(word,
            "if" | "then" | "else" | "elif" | "fi" | "for" | "in" | "do" | "done" | "while"
            | "case" | "esac" | "function" | "local" | "export" | "return" | "exit" | "set"
            | "param" | "foreach" | "try" | "catch" | "finally" | "true" | "false"),
        Lang::Sql => {
            let up = word.to_ascii_uppercase();
            matches!(up.as_str(),
                "SELECT" | "FROM" | "WHERE" | "INSERT" | "INTO" | "VALUES" | "UPDATE" | "SET"
                | "DELETE" | "CREATE" | "ALTER" | "DROP" | "TABLE" | "INDEX" | "VIEW" | "JOIN"
                | "LEFT" | "RIGHT" | "INNER" | "OUTER" | "ON" | "AND" | "OR" | "NOT" | "NULL"
                | "AS" | "ORDER" | "BY" | "GROUP" | "HAVING" | "LIMIT" | "DISTINCT" | "UNION"
                | "PRIMARY" | "KEY" | "FOREIGN" | "EXISTS" | "CASE" | "WHEN" | "THEN" | "ELSE" | "END")
        }
        Lang::Json | Lang::Yaml | Lang::Toml => matches!(word, "true" | "false" | "null"),
        Lang::Css | Lang::Markup | Lang::Ini => false,
    }
}

// The worker owns parsing. Each crossfade layer carries its original
// language and spans even after the next file changes the window title.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Token { Comment, String, Number, Keyword, Key, Accent }

pub(crate) struct TextPreview {
    pub text: String,
    pub language: Option<&'static str>,
    pub truncated: bool,
    spans: Vec<(Range<usize>, Token)>,
}

impl TextPreview {
    pub fn new(path: &Path, text: String, truncated: bool) -> Self {
        let spans = highlight(path, &text);
        Self { text, language: language_label(path), truncated, spans }
    }

    // Resolve only the colours at paint time, so changing the Windows
    // theme while reading a document never leaves stale foreground colours.
    pub fn styles(&self) -> Vec<(Range<usize>, HighlightStyle)> {
        if self.spans.is_empty() { return Vec::new(); }
        let comment = style(TEXT_DIM, None, true);
        let string = style(KIND_SHEET, None, false);
        let number = style(KIND_MEDIA, None, false);
        let keyword = style(KIND_IMAGE, Some(FontWeight::MEDIUM), false);
        let key = style(KIND_DOCUMENT, None, false);
        let accent = style(KIND_CODE, None, false);
        self.spans.iter().map(|(range, token)| {
            let face = match token {
                Token::Comment => &comment,
                Token::String => &string,
                Token::Number => &number,
                Token::Keyword => &keyword,
                Token::Key => &key,
                Token::Accent => &accent,
            };
            (range.clone(), (*face).clone())
        }).collect()
    }
}

fn highlight(path: &Path, source: &str) -> Vec<(Range<usize>, Token)> {
    let Some((lang, _)) = detect(path) else { return Vec::new() };
    let bytes = source.as_bytes();
    let len = bytes.len();
    let mut spans = Vec::new();
    let mut i = 0;

    while i < len {
        let b = bytes[i];

        // Skip non-ASCII bytes by whole UTF-8 char so we never split codepoints.
        if !b.is_ascii() {
            let ch_len = source[i..].chars().next().map_or(1, char::len_utf8);
            i += ch_len;
            continue;
        }

        // Line comments: //, #, --, ;
        let is_line_comment = match lang {
            Lang::Rust | Lang::JsTs | Lang::CLike | Lang::Go | Lang::Json | Lang::Css => {
                b == b'/' && i + 1 < len && bytes[i + 1] == b'/'
            }
            Lang::Python | Lang::Toml | Lang::Yaml | Lang::Shell => b == b'#',
            Lang::Sql => b == b'-' && i + 1 < len && bytes[i + 1] == b'-',
            Lang::Ini => b == b';' || b == b'#' || (b == b':' && i + 1 < len && bytes[i + 1] == b':'),
            Lang::Markup => false,
        };
        if is_line_comment {
            let start = i;
            while i < len && bytes[i] != b'\n' { i += 1; }
            spans.push((start..i, Token::Comment));
            continue;
        }

        // Block comments: /* ... */ and <!-- ... -->
        if matches!(lang, Lang::Rust | Lang::JsTs | Lang::CLike | Lang::Go | Lang::Css | Lang::Sql | Lang::Json)
            && b == b'/' && i + 1 < len && bytes[i + 1] == b'*'
        {
            let start = i;
            i += 2;
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') { i += 1; }
            i = (i + 2).min(len);
            spans.push((start..i, Token::Comment));
            continue;
        }
        if lang == Lang::Markup && source[i..].starts_with("<!--") {
            let start = i;
            i = source[start + 4..].find("-->").map_or(len, |off| start + 4 + off + 3);
            spans.push((start..i, Token::Comment));
            continue;
        }

        // HTML / XML tags: <tag or </tag
        if lang == Lang::Markup && b == b'<' {
            let mut j = i + 1;
            if j < len && (bytes[j] == b'/' || bytes[j] == b'?' || bytes[j] == b'!') { j += 1; }
            let name_start = j;
            while j < len && (bytes[j].is_ascii_alphanumeric() || matches!(bytes[j], b'-' | b'_' | b':')) { j += 1; }
            if j > name_start {
                spans.push((i..j, Token::Accent));
                i = j;
                continue;
            }
        }

        // TOML / INI section headers: [section]
        if matches!(lang, Lang::Toml | Lang::Ini) && b == b'[' && (i == 0 || bytes[i - 1] == b'\n') {
            let start = i;
            while i < len && bytes[i] != b'\n' && bytes[i] != b']' { i += 1; }
            if i < len && bytes[i] == b']' {
                i += 1;
                if i < len && bytes[i] == b']' { i += 1; }
                spans.push((start..i, Token::Key));
                continue;
            }
        }

        // Python multiline triple-quoted strings: """...""" and '''...'''
        if lang == Lang::Python && matches!(b, b'"' | b'\'')
            && i + 2 < len && bytes[i + 1] == b && bytes[i + 2] == b
        {
            let quote = b;
            let start = i;
            i += 3;
            while i < len {
                if bytes[i] == b'\\' && i + 1 < len {
                    let next_len = source[i + 1..].chars().next().map_or(1, char::len_utf8);
                    i += 1 + next_len;
                    continue;
                }
                if i + 2 < len && bytes[i] == quote && bytes[i + 1] == quote && bytes[i + 2] == quote {
                    i += 3;
                    break;
                }
                let ch_len = source[i..].chars().next().map_or(1, char::len_utf8);
                i += ch_len;
            }
            spans.push((start..i, Token::String));
            continue;
        }

        // Strings: "...", '...', `...`
        let is_quote = b == b'"'
            || (b == b'\'' && lang != Lang::Rust && lang != Lang::Json)
            || (b == b'`' && matches!(lang, Lang::JsTs | Lang::Go | Lang::Shell));
        if is_quote {
            let quote = b;
            let start = i;
            i += 1;
            while i < len {
                if bytes[i] == b'\\' && i + 1 < len {
                    let next_len = source[i + 1..].chars().next().map_or(1, char::len_utf8);
                    i += 1 + next_len;
                    continue;
                }
                if bytes[i] == quote {
                    i += 1;
                    break;
                }
                if bytes[i] == b'\n' && quote != b'`' { break; }
                let ch_len = source[i..].chars().next().map_or(1, char::len_utf8);
                i += ch_len;
            }
            // In JSON, a quoted string followed by ':' is an object key.
            let mut after = i;
            while after < len && matches!(bytes[after], b' ' | b'\t') { after += 1; }
            let is_json_key = lang == Lang::Json && after < len && bytes[after] == b':';
            spans.push((start..i, if is_json_key { Token::Key } else { Token::String }));
            continue;
        }

        // Rust attributes (#[...]), C preprocessor (#include), Python/TS decorators (@name)
        if (lang == Lang::Rust && b == b'#' && i + 1 < len && (bytes[i + 1] == b'[' || bytes[i + 1] == b'!'))
            || (lang == Lang::CLike && b == b'#' && (i == 0 || bytes[i - 1] == b'\n'))
        {
            let start = i;
            while i < len && bytes[i] != b'\n' { i += 1; }
            spans.push((start..i, Token::Accent));
            continue;
        }
        if matches!(lang, Lang::Python | Lang::JsTs | Lang::Css) && b == b'@' {
            let start = i;
            i += 1;
            for ch in source[i..].chars() {
                if !(ch.is_alphanumeric() || matches!(ch, '_' | '-')) { break; }
                i += ch.len_utf8();
            }
            if i > start + 1 { spans.push((start..i, Token::Accent)); }
            // Even a bare @ was consumed. Reprocess the next codepoint.
            continue;
        }

        // Numbers
        if b.is_ascii_digit() && (i == 0 || !is_ident_continue(bytes[i - 1])) {
            let start = i;
            if b == b'0' && i + 1 < len && matches!(bytes[i + 1], b'x' | b'X' | b'b' | b'B') {
                i += 2;
                while i < len && (bytes[i].is_ascii_hexdigit() || bytes[i] == b'_') { i += 1; }
            } else {
                while i < len && (bytes[i].is_ascii_digit() || matches!(bytes[i], b'.' | b'_')) { i += 1; }
            }
            spans.push((start..i, Token::Number));
            continue;
        }

        // Identifiers, keywords, YAML/TOML/CSS keys, Rust macros
        if is_ident_start(b) {
            let start = i;
            while i < len && (is_ident_continue(bytes[i]) || (matches!(lang, Lang::Css | Lang::Yaml | Lang::Toml) && bytes[i] == b'-')) {
                i += 1;
            }
            let word = &source[start..i];
            let mut after = i;
            while after < len && matches!(bytes[after], b' ' | b'\t') { after += 1; }
            if lang == Lang::Rust && i < len && bytes[i] == b'!' {
                i += 1;
                spans.push((start..i, Token::Accent));
            } else if is_keyword(lang, word) {
                spans.push((start..i, Token::Keyword));
            } else if matches!(lang, Lang::Yaml | Lang::Css) && after < len && bytes[after] == b':'
                || matches!(lang, Lang::Toml | Lang::Ini) && after < len && bytes[after] == b'='
            {
                spans.push((start..i, Token::Key));
            }
            continue;
        }

        i += 1;
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_valid_spans(source: &str, spans: &[(Range<usize>, Token)]) {
        let mut prev_end = 0;
        for (range, _) in spans {
            assert!(range.start < range.end && range.end <= source.len());
            assert!(range.start >= prev_end, "overlapping or unsorted spans");
            assert!(source.is_char_boundary(range.start) && source.is_char_boundary(range.end));
            prev_end = range.end;
        }
    }

    #[test]
    fn decorators_and_bare_at_signs_keep_utf8_boundaries() {
        for name in ["report.py", "ui.ts", "theme.css"] {
            let path = Path::new(name);
            for decorator in ["@проверка", "@属性", "@abcЯ", "@δοκιμή"] {
                let spans = highlight(path, decorator);
                assert_eq!(spans, vec![(0..decorator.len(), Token::Accent)]);
            }
            for text in ["@", "@🧭", "@́", "@@", "@\n", "a@б", "@_имя(42)"] {
                assert_valid_spans(text, &highlight(path,text));
            }
            assert_eq!(highlight(path, "@'abc'"), vec![(1..6, Token::String)]);
        }
    }

    #[test]
    fn highlights_rust_json_and_utf8_cyrillic_safely() {
        let rs = "// Комментарий\npub fn привет() -> u32 {\n    let x = \"текст\";\n    42\n}\n";
        let spans = highlight(Path::new("main.rs"), rs);
        assert_valid_spans(rs, &spans);
        assert!(spans.len() >= 5);
        assert_eq!(language_label(Path::new("main.rs")), Some("Rust"));

        let json = "{\n  \"объект\": \"Мост\",\n  \"count\": 12,\n  \"ok\": true\n}\n";
        let spans = highlight(Path::new("object.json"), json);
        assert_valid_spans(json, &spans);
        assert!(spans.len() >= 5);
        assert_eq!(language_label(Path::new("object.json")), Some("JSON"));

        assert!(highlight(Path::new("notes.txt"), "plain text 123").is_empty());
        assert_eq!(language_label(Path::new("notes.txt")), None);
    }

    #[test]
    fn python_multiline_triple_quoted_strings_keep_utf8_boundaries() {
        let py = "def f():\n    \"\"\"Первая строка\n    Вторая строка \\\"цитата\\\"\"\"\"\n    return 1\n";
        let spans = highlight(Path::new("report.py"), py);
        assert_valid_spans(py, &spans);
        assert!(spans.iter().any(|(r, t)| *t == Token::String && py[r.clone()].contains("Вторая строка")));
        assert!(spans.iter().any(|(r, t)| *t == Token::Keyword && &py[r.clone()] == "return"));

        let unclosed = "'''Незакрытая\nстрока с кириллицей и 🧭";
        let spans = highlight(Path::new("cut.py"), unclosed);
        assert_valid_spans(unclosed, &spans);
        assert_eq!(spans, vec![(0..unclosed.len(), Token::String)]);
    }
}
