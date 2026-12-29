//! Lightweight, dependency-free syntax highlighting for the built-in editors.
//!
//! Produces an egui [`LayoutJob`] for YAML, Markdown, JSON and shell commands. Colors come
//! from the active [`Palette`] so highlighting follows every accent / background choice.
use crate::theme::{Palette, FONT_DISPLAY};
use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{Color32, FontFamily, FontId};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SyntaxLang {
    Yaml,
    Markdown,
    Json,
    Shell,
    Rust,
    Python,
    Go,
    JavaScript,
    CLike,
    Html,
    Diff,
    Plain,
}

pub fn from_filename(name: &str) -> SyntaxLang {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".yml") || lower.ends_with(".yaml") {
        SyntaxLang::Yaml
    } else if lower.ends_with(".md") || lower.ends_with(".markdown") {
        SyntaxLang::Markdown
    } else if lower.ends_with(".json") {
        SyntaxLang::Json
    } else if lower.ends_with(".sh") || lower.ends_with(".bash") || lower.ends_with(".zsh") {
        SyntaxLang::Shell
    } else {
        SyntaxLang::Plain
    }
}

/// Map a Markdown fenced-code info string (e.g. `bash`, `json`, `yaml`) to a highlighter.
pub fn from_code_fence(info: &str) -> SyntaxLang {
    let tag = info
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .trim_matches(|c| matches!(c, '{' | '}' | '.'))
        .to_ascii_lowercase();
    match tag.as_str() {
        "yaml" | "yml" => SyntaxLang::Yaml,
        "markdown" | "md" => SyntaxLang::Markdown,
        "json" | "jsonc" | "json5" => SyntaxLang::Json,
        "bash" | "sh" | "shell" | "zsh" | "console" | "shellscript" | "powershell" | "pwsh" | "ps1" => {
            SyntaxLang::Shell
        }
        "rust" | "rs" | "no_run" | "ignore" | "compile_fail" | "should_panic" => SyntaxLang::Rust,
        "python" | "py" | "python3" => SyntaxLang::Python,
        "go" | "golang" => SyntaxLang::Go,
        "javascript" | "js" | "jsx" | "typescript" | "ts" | "tsx" | "mjs" | "cjs" => SyntaxLang::JavaScript,
        "c" | "h" | "cpp" | "cxx" | "cc" | "hpp" | "java" | "kotlin" | "kt" | "swift" | "cs" | "csharp" => {
            SyntaxLang::CLike
        }
        "html" | "htm" | "xml" | "svg" | "vue" | "svelte" => SyntaxLang::Html,
        "diff" | "patch" => SyntaxLang::Diff,
        _ => SyntaxLang::Plain,
    }
}

fn fmt(font: FontId, color: Color32, line_height: f32) -> TextFormat {
    TextFormat {
        font_id: font,
        color,
        line_height: Some(line_height),
        ..Default::default()
    }
}

fn push(job: &mut LayoutJob, text: &str, format: TextFormat) {
    if text.is_empty() {
        return;
    }
    job.append(text, 0.0, format.clone());
}

pub fn highlight(
    text: &str,
    lang: SyntaxLang,
    font: FontId,
    line_height: f32,
    pal: &Palette,
) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap.max_width = f32::INFINITY;
    match lang {
        SyntaxLang::Yaml => yaml(text, &mut job, &font, line_height, pal),
        SyntaxLang::Markdown => markdown(text, &mut job, &font, line_height, pal),
        SyntaxLang::Json => json(text, &mut job, &font, line_height, pal),
        SyntaxLang::Shell => shell(text, &mut job, &font, line_height, pal),
        SyntaxLang::Rust => code(text, &mut job, &font, line_height, pal, RUST_STYLE),
        SyntaxLang::Python => code(text, &mut job, &font, line_height, pal, PYTHON_STYLE),
        SyntaxLang::Go => code(text, &mut job, &font, line_height, pal, GO_STYLE),
        SyntaxLang::JavaScript => code(text, &mut job, &font, line_height, pal, JAVASCRIPT_STYLE),
        SyntaxLang::CLike => code(text, &mut job, &font, line_height, pal, C_STYLE),
        SyntaxLang::Html => html(text, &mut job, &font, line_height, pal),
        SyntaxLang::Diff => diff(text, &mut job, &font, line_height, pal),
        SyntaxLang::Plain => {
            push(&mut job, text, fmt(font, pal.text2, line_height));
        }
    }
    job
}

// ---------------------------------------------------------------------------
// Shell
// ---------------------------------------------------------------------------

fn shell(text: &str, job: &mut LayoutJob, font: &FontId, lh: f32, pal: &Palette) {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let base = fmt(font.clone(), pal.text2, lh);
    let cmd = fmt(font.clone(), pal.accent2, lh);
    let string = fmt(font.clone(), pal.green, lh);
    let var = fmt(font.clone(), pal.accent3, lh);
    let op = fmt(font.clone(), pal.amber, lh);
    let flag = fmt(font.clone(), pal.blue, lh);
    let comment = fmt(font.clone(), pal.dim, lh);

    let is_op = |b: u8| matches!(b, b';' | b'|' | b'&' | b'>' | b'<' | b'(' | b')');
    let mut i = 0usize;
    let mut prev_delim = b'\n';
    let mut token_start = true;
    let mut expect_command = true;
    while i < len {
        let b = bytes[i];
        if b == b'\n' {
            push(job, "\n", base.clone());
            i += 1;
            prev_delim = b'\n';
            token_start = true;
            expect_command = true;
            continue;
        }
        if b.is_ascii_whitespace() {
            let start = i;
            while i < len && bytes[i].is_ascii_whitespace() && bytes[i] != b'\n' {
                i += 1;
            }
            push(job, &text[start..i], base.clone());
            prev_delim = b' ';
            token_start = true;
            continue;
        }
        if b == b'#' && matches!(prev_delim, b'\n' | b' ' | b'\t' | b';' | b'&' | b'|' | b'(') {
            let start = i;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            push(job, &text[start..i], comment.clone());
            prev_delim = b'\n';
            token_start = true;
            expect_command = true;
            continue;
        }
        if b == b'\\' && i + 1 < len {
            if bytes[i + 1] == b'\n' {
                push(job, "\\\n", op.clone());
                i += 2;
                prev_delim = b' ';
                token_start = false;
                expect_command = false;
            } else {
                let mut end = i + 2;
                while end < len && !text.is_char_boundary(end) {
                    end += 1;
                }
                push(job, &text[i..end], base.clone());
                i = end;
                prev_delim = b'x';
                token_start = false;
                expect_command = false;
            }
            continue;
        }
        if b == b'\'' || b == b'"' {
            let quote = b;
            let start = i;
            i += 1;
            while i < len {
                if quote == b'"' && bytes[i] == b'\\' && i + 1 < len {
                    i += 2;
                    continue;
                }
                if bytes[i] == quote {
                    i += 1;
                    break;
                }
                i += 1;
            }
            push(job, &text[start..i], string.clone());
            prev_delim = quote;
            token_start = false;
            expect_command = false;
            continue;
        }
        if b == b'$' {
            let start = i;
            i += 1;
            if i < len && bytes[i] == b'{' {
                while i < len && bytes[i] != b'}' {
                    i += 1;
                }
                if i < len {
                    i += 1;
                }
            } else {
                while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
            }
            push(job, &text[start..i], var.clone());
            prev_delim = b'$';
            token_start = false;
            expect_command = false;
            continue;
        }
        if is_op(b) {
            let start = i;
            while i < len && (is_op(bytes[i]) || (bytes[i] == b'\\' && i + 1 < len)) {
                if bytes[i] == b'\\' && i + 1 < len {
                    i += 2;
                } else if matches!(bytes[i], b'|' | b'&' | b'>' | b'<') {
                    i += 1;
                } else {
                    break;
                }
            }
            if i == start {
                i += 1;
            }
            let last = bytes[i - 1];
            push(job, &text[start..i], op.clone());
            prev_delim = last;
            token_start = true;
            expect_command = matches!(last, b';' | b'|' | b'&' | b'(');
            continue;
        }
        if b == b'-' && token_start {
            let start = i;
            while i < len && !bytes[i].is_ascii_whitespace() && !is_op(bytes[i]) && bytes[i] != b'\'' && bytes[i] != b'"' {
                i += 1;
            }
            push(job, &text[start..i], flag.clone());
            prev_delim = b'x';
            token_start = false;
            expect_command = false;
            continue;
        }
        let start = i;
        while i < len
            && !bytes[i].is_ascii_whitespace()
            && !is_op(bytes[i])
            && !matches!(bytes[i], b'\'' | b'"' | b'$' | b'\\')
        {
            i += 1;
        }
        if i == start {
            i += 1;
        }
        let word = &text[start..i];
        let is_keyword = matches!(
            word,
            "for" | "in" | "do" | "done" | "if" | "then" | "else" | "elif" | "fi" | "while"
                | "case" | "esac" | "function" | "export" | "local"
        );
        let f = if is_keyword || expect_command { cmd.clone() } else { base.clone() };
        push(job, word, f);
        prev_delim = b'x';
        token_start = false;
        expect_command = false;
    }
}

// ---------------------------------------------------------------------------
// Common code languages
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct CodeStyle {
    keywords: &'static [&'static str],
    hash_comments: bool,
    slash_comments: bool,
    block_comments: bool,
    backtick_strings: bool,
    rust_literals: bool,
    preprocessor: bool,
}

const RUST_STYLE: CodeStyle = CodeStyle {
    keywords: &[
        "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern", "false",
        "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub", "ref", "return",
        "self", "Self", "static", "struct", "super", "trait", "true", "type", "unsafe", "use", "where", "while",
        "yield", "i8", "i16", "i32", "i64", "i128", "isize", "u8", "u16", "u32", "u64", "u128", "usize", "f32",
        "f64", "bool", "char", "str", "Option", "Result", "Vec", "Box", "String",
    ],
    hash_comments: false,
    slash_comments: true,
    block_comments: true,
    backtick_strings: false,
    rust_literals: true,
    preprocessor: false,
};

const PYTHON_STYLE: CodeStyle = CodeStyle {
    keywords: &[
        "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class", "continue", "def",
        "del", "elif", "else", "except", "finally", "for", "from", "global", "if", "import", "in", "is", "lambda",
        "nonlocal", "not", "or", "pass", "raise", "return", "try", "while", "with", "yield", "print", "len",
        "range", "self", "cls",
    ],
    hash_comments: true,
    slash_comments: false,
    block_comments: false,
    backtick_strings: false,
    rust_literals: false,
    preprocessor: false,
};

const GO_STYLE: CodeStyle = CodeStyle {
    keywords: &[
        "break", "default", "func", "interface", "select", "case", "defer", "go", "map", "struct", "chan", "else",
        "goto", "package", "switch", "const", "fallthrough", "if", "range", "type", "continue", "for", "import",
        "return", "var", "nil", "true", "false", "string", "int", "int64", "uint", "byte", "rune", "bool",
        "error", "float64", "make", "append", "len", "cap",
    ],
    hash_comments: false,
    slash_comments: true,
    block_comments: true,
    backtick_strings: true,
    rust_literals: false,
    preprocessor: false,
};

const JAVASCRIPT_STYLE: CodeStyle = CodeStyle {
    keywords: &[
        "async", "await", "break", "case", "catch", "class", "const", "continue", "debugger", "default", "delete",
        "do", "else", "export", "extends", "finally", "for", "from", "function", "get", "if", "import", "in",
        "instanceof", "interface", "let", "namespace", "new", "null", "of", "private", "protected", "public",
        "readonly", "return", "set", "static", "super", "switch", "this", "throw", "true", "try", "type",
        "typeof", "undefined", "var", "void", "while", "with", "yield", "false", "enum", "implements",
    ],
    hash_comments: false,
    slash_comments: true,
    block_comments: true,
    backtick_strings: true,
    rust_literals: false,
    preprocessor: false,
};

const C_STYLE: CodeStyle = CodeStyle {
    keywords: &[
        "auto", "bool", "break", "case", "catch", "char", "class", "const", "continue", "default", "delete", "do",
        "double", "else", "enum", "extern", "false", "float", "for", "goto", "if", "inline", "int", "long",
        "namespace", "new", "nullptr", "operator", "override", "private", "protected", "public", "register",
        "return", "short", "signed", "sizeof", "static", "struct", "switch", "template", "this", "throw", "true",
        "try", "typedef", "typename", "union", "unsigned", "using", "virtual", "void", "volatile", "while",
        "String", "Object", "Integer", "Boolean",
    ],
    hash_comments: false,
    slash_comments: true,
    block_comments: true,
    backtick_strings: false,
    rust_literals: false,
    preprocessor: true,
};

fn is_rust_char_literal(text: &str, i: usize) -> bool {
    let Some(rest) = text.get(i + 1..) else { return false };
    let mut chars = rest.chars();
    let Some(first) = chars.next() else { return false };
    if first == '\n' || first == '\'' {
        return false;
    }
    if first == '\\' {
        let Some(_) = chars.next() else { return false };
        return chars.next() == Some('\'');
    }
    chars.next() == Some('\'')
}

fn code(
    text: &str,
    job: &mut LayoutJob,
    font: &FontId,
    lh: f32,
    pal: &Palette,
    style: CodeStyle,
) {
    let base = fmt(font.clone(), pal.text2, lh);
    let keyword = fmt(font.clone(), pal.accent2, lh);
    let string = fmt(font.clone(), pal.green, lh);
    let number = fmt(font.clone(), pal.blue, lh);
    let comment = fmt(font.clone(), pal.dim, lh);
    let punct = fmt(font.clone(), pal.muted, lh);
    let macro_fmt = fmt(font.clone(), pal.amber, lh);
    let len = text.len();
    let mut i = 0usize;
    while i < len {
        let c = text[i..].chars().next().unwrap_or('\0');
        let next = text[i + c.len_utf8()..].chars().next();
        if c == '\n' {
            push(job, "\n", base.clone());
            i += 1;
            continue;
        }
        if c.is_whitespace() {
            let start = i;
            while i < len {
                let ch = text[i..].chars().next().unwrap_or('\0');
                if ch == '\n' || !ch.is_whitespace() {
                    break;
                }
                i += ch.len_utf8();
            }
            push(job, &text[start..i], base.clone());
            continue;
        }
        if style.hash_comments && c == '#' {
            let start = i;
            while i < len && text.as_bytes()[i] != b'\n' {
                i += 1;
            }
            push(job, &text[start..i], comment.clone());
            continue;
        }
        if style.preprocessor && c == '#' {
            let start = i;
            while i < len && text.as_bytes()[i] != b'\n' {
                i += 1;
            }
            push(job, &text[start..i], macro_fmt.clone());
            continue;
        }
        if style.slash_comments && c == '/' && next == Some('/') {
            let start = i;
            while i < len && text.as_bytes()[i] != b'\n' {
                i += 1;
            }
            push(job, &text[start..i], comment.clone());
            continue;
        }
        if style.block_comments && c == '/' && next == Some('*') {
            let start = i;
            i += 2;
            while i < len {
                if text[i..].starts_with("*/") {
                    i += 2;
                    break;
                }
                i += text[i..].chars().next().map(char::len_utf8).unwrap_or(1);
            }
            push(job, &text[start..i], comment.clone());
            continue;
        }
        let is_quote = c == '"'
            || (c == '`' && style.backtick_strings)
            || (c == '\'' && (!style.rust_literals || is_rust_char_literal(text, i)));
        if is_quote {
            let start = i;
            let quote = c;
            i += quote.len_utf8();
            while i < len {
                let ch = text[i..].chars().next().unwrap_or('\0');
                if quote != '`' && ch == '\n' {
                    break;
                }
                if quote != '`' && ch == '\\' {
                    i += 1;
                    if i < len {
                        i += text[i..].chars().next().map(char::len_utf8).unwrap_or(1);
                    }
                    continue;
                }
                i += ch.len_utf8();
                if ch == quote {
                    break;
                }
            }
            push(job, &text[start..i], string.clone());
            continue;
        }
        if c.is_ascii_digit() {
            let start = i;
            i += 1;
            while i < len {
                let ch = text[i..].chars().next().unwrap_or('\0');
                if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.') {
                    i += ch.len_utf8();
                } else {
                    break;
                }
            }
            push(job, &text[start..i], number.clone());
            continue;
        }
        if c.is_alphabetic() || c == '_' {
            let start = i;
            i += c.len_utf8();
            while i < len {
                let ch = text[i..].chars().next().unwrap_or('\0');
                if ch.is_alphanumeric() || ch == '_' {
                    i += ch.len_utf8();
                } else {
                    break;
                }
            }
            let word = &text[start..i];
            let is_macro = style.rust_literals && text[i..].starts_with('!');
            let format = if style.keywords.contains(&word) {
                keyword.clone()
            } else if is_macro {
                macro_fmt.clone()
            } else {
                base.clone()
            };
            push(job, word, format);
            continue;
        }
        let format = if c.is_ascii_punctuation() { punct.clone() } else { base.clone() };
        push(job, &text[i..i + c.len_utf8()], format);
        i += c.len_utf8();
    }
}

fn html(text: &str, job: &mut LayoutJob, font: &FontId, lh: f32, pal: &Palette) {
    let base = fmt(font.clone(), pal.text2, lh);
    let tag = fmt(font.clone(), pal.accent2, lh);
    let attr = fmt(font.clone(), pal.blue, lh);
    let string = fmt(font.clone(), pal.green, lh);
    let comment = fmt(font.clone(), pal.dim, lh);
    let punct = fmt(font.clone(), pal.muted, lh);
    let len = text.len();
    let mut i = 0usize;
    let mut plain_start = 0usize;
    while i < len {
        if text[i..].starts_with("<!--") {
            push(job, &text[plain_start..i], base.clone());
            let start = i;
            i += 4;
            if let Some(rel) = text[i..].find("-->") {
                i += rel + 3;
            } else {
                i = len;
            }
            push(job, &text[start..i], comment.clone());
            plain_start = i;
            continue;
        }
        if text[i..].starts_with('<') {
            push(job, &text[plain_start..i], base.clone());
            push(job, "<", tag.clone());
            i += 1;
            if text[i..].starts_with('/') {
                push(job, "/", tag.clone());
                i += 1;
            }
            let mut expect_name = true;
            while i < len {
                let c = text[i..].chars().next().unwrap_or('\0');
                if c == '>' {
                    push(job, ">", tag.clone());
                    i += 1;
                    break;
                }
                if c.is_whitespace() {
                    let start = i;
                    while i < len {
                        let ch = text[i..].chars().next().unwrap_or('\0');
                        if !ch.is_whitespace() {
                            break;
                        }
                        i += ch.len_utf8();
                    }
                    push(job, &text[start..i], base.clone());
                    expect_name = false;
                    continue;
                }
                if c == '"' || c == '\'' {
                    let quote = c;
                    let start = i;
                    i += quote.len_utf8();
                    while i < len {
                        let ch = text[i..].chars().next().unwrap_or('\0');
                        if ch == '\\' {
                            i += 1;
                            if i < len {
                                i += text[i..].chars().next().map(char::len_utf8).unwrap_or(1);
                            }
                            continue;
                        }
                        i += ch.len_utf8();
                        if ch == quote {
                            break;
                        }
                    }
                    push(job, &text[start..i], string.clone());
                    expect_name = false;
                    continue;
                }
                if c.is_alphanumeric() || matches!(c, '-' | ':' | '_' | '.') {
                    let start = i;
                    i += c.len_utf8();
                    while i < len {
                        let ch = text[i..].chars().next().unwrap_or('\0');
                        if ch.is_alphanumeric() || matches!(ch, '-' | ':' | '_' | '.') {
                            i += ch.len_utf8();
                        } else {
                            break;
                        }
                    }
                    let word = &text[start..i];
                    let format = if expect_name {
                        tag.clone()
                    } else {
                        let mut j = i;
                        while j < len {
                            let ch = text[j..].chars().next().unwrap_or('\0');
                            if ch.is_whitespace() {
                                j += ch.len_utf8();
                            } else {
                                break;
                            }
                        }
                        if text[j..].starts_with('=') { attr.clone() } else { base.clone() }
                    };
                    push(job, word, format);
                    expect_name = false;
                    continue;
                }
                push(job, &text[i..i + c.len_utf8()], punct.clone());
                i += c.len_utf8();
                expect_name = false;
            }
            plain_start = i;
            continue;
        }
        i += text[i..].chars().next().map(char::len_utf8).unwrap_or(1);
    }
    push(job, &text[plain_start..], base);
}

fn diff(text: &str, job: &mut LayoutJob, font: &FontId, lh: f32, pal: &Palette) {
    let base = fmt(font.clone(), pal.text2, lh);
    let add = fmt(font.clone(), pal.green, lh);
    let remove = fmt(font.clone(), pal.red, lh);
    let hunk = fmt(font.clone(), pal.accent2, lh);
    let meta = fmt(font.clone(), pal.dim, lh);
    for raw in text.split_inclusive('\n') {
        let (line, nl) = match raw.strip_suffix('\n') {
            Some(line) => (line, true),
            None => (raw, false),
        };
        let format = if line.starts_with("+++") || line.starts_with("---") || line.starts_with("diff ") || line.starts_with("index ") {
            meta.clone()
        } else if line.starts_with('+') {
            add.clone()
        } else if line.starts_with('-') {
            remove.clone()
        } else if line.starts_with("@@") {
            hunk.clone()
        } else {
            base.clone()
        };
        push(job, line, format);
        if nl {
            push(job, "\n", base.clone());
        }
    }
}

// ---------------------------------------------------------------------------
// YAML
// ---------------------------------------------------------------------------

fn yaml(text: &str, job: &mut LayoutJob, font: &FontId, lh: f32, pal: &Palette) {
    for raw in text.split_inclusive('\n') {
        let (line, nl) = match raw.strip_suffix('\n') {
            Some(l) => (l, true),
            None => (raw, false),
        };
        yaml_line(line, job, font, lh, pal);
        if nl {
            push(job, "\n", fmt(font.clone(), pal.text2, lh));
        }
    }
}

fn comment_split(line: &str) -> (&str, &str) {
    let bytes = line.as_bytes();
    let mut quote: Option<u8> = None;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(q) => {
                if b == q {
                    if q == b'"' && i > 0 && bytes[i - 1] == b'\\' {
                        // escaped quote
                    } else {
                        quote = None;
                    }
                }
            }
            None => {
                if b == b'"' || b == b'\'' {
                    quote = Some(b);
                } else if b == b'#' && (i == 0 || bytes[i - 1].is_ascii_whitespace()) {
                    return (&line[..i], &line[i..]);
                }
            }
        }
        i += 1;
    }
    (line, "")
}

fn yaml_line(line: &str, job: &mut LayoutJob, font: &FontId, lh: f32, pal: &Palette) {
    let (code, comment) = comment_split(line);
    let base = fmt(font.clone(), pal.text2, lh);
    let key_fmt = fmt(font.clone(), pal.accent2, lh);
    let str_fmt = fmt(font.clone(), pal.green, lh);
    let num_fmt = fmt(font.clone(), pal.blue, lh);
    let lit_fmt = fmt(font.clone(), pal.amber, lh);
    let punct_fmt = fmt(font.clone(), pal.accent3, lh);
    let dim_fmt = fmt(font.clone(), pal.dim, lh);

    let indent_len = code.len() - code.trim_start_matches(' ').len();
    if indent_len == 0 {
        let t = code.trim_end();
        if t == "---" || t == "..." {
            push(job, code, dim_fmt.clone());
            push(job, comment, dim_fmt);
            return;
        }
    }
    push(job, &code[..indent_len], base.clone());
    let mut rest = &code[indent_len..];

    // Sequence marker(s).
    while let Some(after) = rest.strip_prefix('-') {
        let next_ok = after.is_empty() || after.starts_with(' ') || after.starts_with('\t');
        if !next_ok {
            break;
        }
        push(job, "-", punct_fmt.clone());
        let ws = after.len() - after.trim_start_matches(' ').len();
        push(job, &after[..ws], base.clone());
        rest = &after[ws..];
    }

    if rest.is_empty() {
        push(job, comment, dim_fmt);
        return;
    }

    // Mapping key?
    if let Some(colon) = mapping_colon(rest) {
        let key = &rest[..colon];
        let after = &rest[colon + 1..];
        if !key.trim().is_empty() {
            push(job, key, key_fmt);
        } else {
            push(job, key, base.clone());
        }
        push(job, ":", punct_fmt.clone());
        let ws = after.len() - after.trim_start_matches(' ').len();
        push(job, &after[..ws], base.clone());
        yaml_value(&after[ws..], job, font, lh, pal, &base, &str_fmt, &num_fmt, &lit_fmt, &punct_fmt);
    } else {
        yaml_value(rest, job, font, lh, pal, &base, &str_fmt, &num_fmt, &lit_fmt, &punct_fmt);
    }
    push(job, comment, dim_fmt);
}

fn mapping_colon(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut quote: Option<u8> = None;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(q) => {
                if b == q && !(q == b'"' && i > 0 && bytes[i - 1] == b'\\') {
                    quote = None;
                }
            }
            None => {
                if b == b'"' || b == b'\'' {
                    quote = Some(b);
                } else if b == b':' {
                    let next = bytes.get(i + 1).copied();
                    if next.is_none() || next == Some(b' ') || next == Some(b'\t') {
                        return Some(i);
                    }
                }
            }
        }
        i += 1;
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn yaml_value(
    value: &str,
    job: &mut LayoutJob,
    _font: &FontId,
    _lh: f32,
    _pal: &Palette,
    base: &TextFormat,
    str_fmt: &TextFormat,
    num_fmt: &TextFormat,
    lit_fmt: &TextFormat,
    punct_fmt: &TextFormat,
) {
    let bytes = value.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' || b == b'\'' {
            let start = i;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b
                    && !(b == b'"' && i > start + 1 && bytes[i - 1] == b'\\')
                {
                    i += 1;
                    break;
                }
                i += 1;
            }
            push(job, &value[start..i], str_fmt.clone());
        } else if b == b' ' || b == b'\t' {
            let start = i;
            while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
                i += 1;
            }
            push(job, &value[start..i], base.clone());
        } else {
            let start = i;
            while i < bytes.len() && bytes[i] != b' ' && bytes[i] != b'\t' {
                i += 1;
            }
            let token = &value[start..i];
            let lower = token.to_ascii_lowercase();
            let format = if matches!(lower.as_str(), "true" | "false" | "null" | "~" | "yes" | "no" | "on" | "off") {
                lit_fmt.clone()
            } else if lower.parse::<f64>().is_ok() {
                num_fmt.clone()
            } else if token.starts_with('&') || token.starts_with('*') || token.starts_with('!') || matches!(lower.as_str(), "|" | ">" | "|-" | "|+" | ">-" | ">+") {
                punct_fmt.clone()
            } else {
                base.clone()
            };
            push(job, token, format);
        }
    }
}

// ---------------------------------------------------------------------------
// Markdown
// ---------------------------------------------------------------------------

fn markdown(text: &str, job: &mut LayoutJob, font: &FontId, lh: f32, pal: &Palette) {
    let base = fmt(font.clone(), pal.text2, lh);
    let mono = fmt(FontId::new(font.size * 0.94, FontFamily::Monospace), pal.green, lh);
    let fence_fmt = fmt(FontId::new(font.size * 0.94, FontFamily::Monospace), pal.dim, lh);
    let code_fmt = fmt(FontId::new(font.size * 0.94, FontFamily::Monospace), pal.text2, lh);
    let heading_fmt = fmt(FontId::new(font.size * 1.05, FontFamily::Name(FONT_DISPLAY.into())), pal.accent2, lh);
    let quote_fmt = fmt(font.clone(), pal.muted, lh);
    let marker_fmt = fmt(font.clone(), pal.accent, lh);
    let link_fmt = fmt(font.clone(), pal.accent3, lh);
    let rule_fmt = fmt(font.clone(), pal.dim, lh);

    let mut in_fence = false;
    for raw in text.split_inclusive('\n') {
        let (line, nl) = match raw.strip_suffix('\n') {
            Some(l) => (l, true),
            None => (raw, false),
        };
        let trimmed = line.trim_start();
        let fence = trimmed.starts_with("```") || trimmed.starts_with("~~~");
        if fence {
            push(job, line, fence_fmt.clone());
            in_fence = !in_fence;
        } else if in_fence {
            push(job, line, code_fmt.clone());
        } else if is_heading(trimmed) {
            push(job, line, heading_fmt.clone());
        } else if trimmed.starts_with('>') {
            push(job, line, quote_fmt.clone());
        } else if trimmed == "---" || trimmed == "***" || trimmed == "___" {
            push(job, line, rule_fmt.clone());
        } else {
            let indent = line.len() - trimmed.len();
            push(job, &line[..indent], base.clone());
            let mut rest = trimmed;
            // list / task markers
            if let Some(after) = rest.strip_prefix("- ").or_else(|| rest.strip_prefix("* ")).or_else(|| rest.strip_prefix("+ ")) {
                push(job, &rest[..2], marker_fmt.clone());
                rest = after;
            } else if let Some((marker_len, after)) = ordered_marker(rest) {
                push(job, &rest[..marker_len], marker_fmt.clone());
                rest = after;
            }
            push_inline_md(job, rest, &base, &mono, &link_fmt);
        }
        if nl {
            push(job, "\n", base.clone());
        }
    }
}

fn is_heading(trimmed: &str) -> bool {
    let hashes = trimmed.bytes().take_while(|b| *b == b'#').count();
    hashes > 0 && hashes <= 6 && trimmed.as_bytes().get(hashes).map(|b| *b == b' ').unwrap_or(false)
}

fn ordered_marker(s: &str) -> Option<(usize, &str)> {
    let digits = s.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits == 0 {
        return None;
    }
    let after = s.get(digits..)?;
    if let Some(rest) = after.strip_prefix(". ").or_else(|| after.strip_prefix(") ")) {
        Some((digits + 2, rest))
    } else {
        None
    }
}

fn push_inline_md(
    job: &mut LayoutJob,
    text: &str,
    base: &TextFormat,
    mono: &TextFormat,
    link: &TextFormat,
) {
    let bytes = text.as_bytes();
    let mut i = 0;
    let mut plain_start = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'`' => {
                if let Some(end_rel) = text[i + 1..].find('`') {
                    let end = i + 1 + end_rel + 1;
                    push(job, &text[plain_start..i], base.clone());
                    push(job, &text[i..end], mono.clone());
                    i = end;
                    plain_start = i;
                    continue;
                }
            }
            b'[' => {
                if let Some(close) = text[i + 1..].find(']') {
                    let close_pos = i + 1 + close;
                    if bytes.get(close_pos + 1) == Some(&b'(') {
                        if let Some(paren) = text[close_pos + 2..].find(')') {
                            let end = close_pos + 2 + paren + 1;
                            push(job, &text[plain_start..close_pos + 1], base.clone());
                            push(job, &text[close_pos + 1..end], link.clone());
                            i = end;
                            plain_start = i;
                            continue;
                        }
                    }
                }
            }
            b'*' | b'_'
                if bytes.get(i + 1) == Some(&bytes[i]) => {
                    if let Some(end_rel) = text[i + 2..].find(&text[i..i + 2]) {
                        let end = i + 2 + end_rel + 2;
                        push(job, &text[plain_start..i], base.clone());
                        // Bold span: keep the body readable with the accent-adjacent text color.
                        let mut bold = base.clone();
                        bold.color = Color32::from_rgb(240, 236, 252);
                        push(job, &text[i..end], bold);
                        i = end;
                        plain_start = i;
                        continue;
                    }
                }
            _ => {}
        }
        i += 1;
    }
    push(job, &text[plain_start..], base.clone());
}

// ---------------------------------------------------------------------------
// JSON
// ---------------------------------------------------------------------------

fn json(text: &str, job: &mut LayoutJob, font: &FontId, lh: f32, pal: &Palette) {
    let base = fmt(font.clone(), pal.text2, lh);
    let key = fmt(font.clone(), pal.accent2, lh);
    let string = fmt(font.clone(), pal.green, lh);
    let number = fmt(font.clone(), pal.blue, lh);
    let literal = fmt(font.clone(), pal.amber, lh);
    let punct = fmt(font.clone(), pal.accent3, lh);
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        match b {
            b' ' | b'\t' | b'\r' | b'\n' => {
                let start = i;
                while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | b'\r' | b'\n') {
                    i += 1;
                }
                push(job, &text[start..i], base.clone());
            }
            b'"' => {
                let start = i;
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == b'\\' {
                        i += 2;
                        continue;
                    }
                    if bytes[i] == b'"' {
                        i += 1;
                        break;
                    }
                    i += 1;
                }
                let end = i.min(text.len());
                let mut j = end;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if bytes.get(j) == Some(&b':') {
                    push(job, &text[start..end], key.clone());
                } else {
                    push(job, &text[start..end], string.clone());
                }
            }
            b'-' | b'0'..=b'9' => {
                let start = i;
                i += 1;
                while i < bytes.len()
                    && matches!(bytes[i], b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-')
                {
                    i += 1;
                }
                push(job, &text[start..i], number.clone());
            }
            b'{' | b'}' | b'[' | b']' | b',' | b':' => {
                push(job, &text[i..i + 1], punct.clone());
                i += 1;
            }
            b't' | b'f' | b'n' => {
                let start = i;
                while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                    i += 1;
                }
                let word = &text[start..i];
                let format = if matches!(word, "true" | "false" | "null") {
                    literal.clone()
                } else {
                    base.clone()
                };
                push(job, word, format);
            }
            _ => {
                let start = i;
                i += 1;
                while i < bytes.len()
                    && !matches!(
                        bytes[i],
                        b' ' | b'\t' | b'\r' | b'\n' | b'"' | b'{' | b'}' | b'[' | b']' | b',' | b':'
                    )
                {
                    i += 1;
                }
                push(job, &text[start..i], base.clone());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_markdown_code_fence_languages() {
        assert_eq!(from_code_fence("bash"), SyntaxLang::Shell);
        assert_eq!(from_code_fence("sh"), SyntaxLang::Shell);
        assert_eq!(from_code_fence("json"), SyntaxLang::Json);
        assert_eq!(from_code_fence("yaml"), SyntaxLang::Yaml);
        assert_eq!(from_code_fence("rust"), SyntaxLang::Rust);
        assert_eq!(from_code_fence("python"), SyntaxLang::Python);
        assert_eq!(from_code_fence("ts"), SyntaxLang::JavaScript);
        assert_eq!(from_code_fence("html"), SyntaxLang::Html);
        assert_eq!(from_code_fence("{.bash}"), SyntaxLang::Shell);
        assert_eq!(from_code_fence("unknown"), SyntaxLang::Plain);
    }

    #[test]
    fn highlights_common_code_fences() {
        let pal = Palette::new("violet", "plain");
        let font = pal.mono(12.0);
        let cases = [
            ("rust", "fn main() { let x = \"hi\"; }", pal.accent2),
            ("python", "def f(x): return None", pal.accent2),
            ("go", "func main() { return }", pal.accent2),
            ("ts", "const x: string = \"hi\";", pal.accent2),
            ("html", "<div class=\"x\">hello</div>", pal.accent2),
            ("diff", "+ added\n- removed", pal.green),
        ];
        for (tag, code, expected) in cases {
            let job = highlight(code, from_code_fence(tag), font.clone(), 20.0, &pal);
            assert!(
                job.sections.iter().any(|s| s.format.color == expected),
                "expected {tag} to color tokens with {expected:?}"
            );
        }
    }

    #[test]
    fn rust_lifetimes_do_not_swallow_following_code_as_string() {
        let pal = Palette::new("violet", "plain");
        let job = highlight(
            "fn f<'a>(x: &'a str) {}",
            SyntaxLang::Rust,
            pal.mono(12.0),
            20.0,
            &pal,
        );
        assert!(!job.sections.iter().any(|s| s.format.color == pal.green));
        assert!(job.sections.iter().any(|s| s.format.color == pal.accent2));
    }

    #[test]
    fn shell_line_continuation_does_not_start_a_new_command() {
        let pal = Palette::new("violet", "plain");
        let code = "rm -rf /a \\\n  /b\nnext";
        let job = highlight(code, SyntaxLang::Shell, pal.mono(12.0), 20.0, &pal);
        let color_at = |needle: &str| {
            let pos = code.find(needle).unwrap();
            job.sections
                .iter()
                .find(|s| s.byte_range.start.0 <= pos && pos < s.byte_range.end.0)
                .map(|s| s.format.color)
                .unwrap()
        };
        assert_eq!(color_at("/b"), pal.text2);
        assert_eq!(color_at("next"), pal.accent2);
    }
}
