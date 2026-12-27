//! Small line-based syntax colouring for the editor: comments, strings,
//! numbers, keywords, config keys and sections. Not a parser; just enough
//! to read code and configs at a glance, and cheap enough to run on every
//! visible line each frame.

use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Lang {
    #[default]
    Plain,
    Rust,
    C,
    Js,
    Python,
    Shell,
    Fish,
    Toml,
    Ini,
    Json,
    Yaml,
    Css,
    Qml,
    Markdown,
    Xml,
    Lua,
    Nix,
    Hypr,
    Diff,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tok {
    Text,
    Keyword,
    Type,
    Str,
    Num,
    Comment,
    Key,
    Section,
    Punct,
    Added,
    Removed,
}

impl Lang {
    pub fn name(self) -> &'static str {
        match self {
            Lang::Plain => "Text",
            Lang::Rust => "Rust",
            Lang::C => "C/C++",
            Lang::Js => "JavaScript",
            Lang::Python => "Python",
            Lang::Shell => "Shell",
            Lang::Fish => "Fish",
            Lang::Toml => "TOML",
            Lang::Ini => "INI",
            Lang::Json => "JSON",
            Lang::Yaml => "YAML",
            Lang::Css => "CSS",
            Lang::Qml => "QML",
            Lang::Markdown => "Markdown",
            Lang::Xml => "XML",
            Lang::Lua => "Lua",
            Lang::Nix => "Nix",
            Lang::Hypr => "Hyprland",
            Lang::Diff => "Diff",
        }
    }

    /// Prose: wrapped, in the UI face.
    pub fn is_prose(self) -> bool {
        matches!(self, Lang::Plain | Lang::Markdown)
    }

    pub fn line_comment(self) -> Option<&'static str> {
        match self {
            Lang::Rust | Lang::C | Lang::Js | Lang::Qml | Lang::Css => Some("//"),
            Lang::Python | Lang::Shell | Lang::Fish | Lang::Toml | Lang::Yaml | Lang::Nix | Lang::Hypr | Lang::Ini => Some("#"),
            Lang::Lua => Some("--"),
            _ => None,
        }
    }

    fn block_comment(self) -> Option<(&'static str, &'static str)> {
        match self {
            Lang::Rust | Lang::C | Lang::Js | Lang::Qml | Lang::Css => Some(("/*", "*/")),
            Lang::Xml | Lang::Markdown => Some(("<!--", "-->")),
            Lang::Nix => Some(("/*", "*/")),
            _ => None,
        }
    }

    fn keywords(self) -> &'static [&'static str] {
        match self {
            Lang::Rust => &[
                "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern", "false", "fn", "for", "if", "impl", "in", "let", "loop",
                "match", "mod", "move", "mut", "pub", "ref", "return", "self", "Self", "static", "struct", "super", "trait", "true", "type", "unsafe", "use", "where", "while",
            ],
            Lang::C => &[
                "auto", "bool", "break", "case", "char", "class", "const", "continue", "default", "define", "delete", "do", "double", "else", "enum", "extern", "false",
                "float", "for", "goto", "if", "include", "inline", "int", "long", "namespace", "new", "nullptr", "private", "protected", "public", "return", "short",
                "signed", "sizeof", "static", "struct", "switch", "template", "this", "true", "typedef", "union", "unsigned", "using", "virtual", "void", "volatile", "while",
            ],
            Lang::Js | Lang::Qml => &[
                "async", "await", "break", "case", "catch", "class", "const", "continue", "default", "delete", "do", "else", "export", "extends", "false", "finally",
                "for", "function", "if", "import", "in", "instanceof", "let", "new", "null", "property", "readonly", "required", "return", "signal", "super", "switch",
                "this", "throw", "true", "try", "typeof", "undefined", "var", "void", "while", "yield", "alias", "component", "pragma",
            ],
            Lang::Python => &[
                "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class", "continue", "def", "del", "elif", "else", "except", "finally", "for",
                "from", "global", "if", "import", "in", "is", "lambda", "nonlocal", "not", "or", "pass", "raise", "return", "self", "try", "while", "with", "yield",
            ],
            Lang::Shell => &[
                "case", "do", "done", "elif", "else", "esac", "export", "fi", "for", "function", "if", "in", "local", "readonly", "return", "select", "then", "until",
                "while", "echo", "exit", "set", "unset", "source",
            ],
            Lang::Fish => &[
                "and", "begin", "break", "case", "continue", "else", "end", "for", "function", "if", "in", "not", "or", "return", "set", "switch", "while", "abbr",
                "alias", "echo", "source", "status",
            ],
            Lang::Lua => &[
                "and", "break", "do", "else", "elseif", "end", "false", "for", "function", "goto", "if", "in", "local", "nil", "not", "or", "repeat", "return", "then",
                "true", "until", "while",
            ],
            Lang::Nix => &["assert", "else", "false", "if", "in", "inherit", "let", "null", "rec", "then", "true", "with", "import"],
            Lang::Json | Lang::Toml | Lang::Yaml | Lang::Ini | Lang::Hypr => &["true", "false", "null", "yes", "no", "on", "off"],
            Lang::Css => &["important", "inherit", "initial", "none", "auto"],
            _ => &[],
        }
    }

    /// `key = value` / `key: value` files: colour the key.
    fn keyed(self) -> bool {
        matches!(self, Lang::Toml | Lang::Ini | Lang::Yaml | Lang::Hypr | Lang::Css)
    }
}

/// Guess from the file name, then a shebang.
pub fn detect(path: &Path, first_line: &str) -> Lang {
    let name = path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let by_ext = match ext.as_str() {
        "rs" => Lang::Rust,
        "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" | "hh" | "glsl" | "frag" | "vert" | "java" | "kt" | "go" | "zig" | "swift" | "cs" | "dart" => Lang::C,
        "js" | "mjs" | "cjs" | "ts" | "tsx" | "jsx" => Lang::Js,
        "qml" => Lang::Qml,
        "py" | "pyw" => Lang::Python,
        "sh" | "bash" | "zsh" | "profile" | "bashrc" | "zshrc" => Lang::Shell,
        "fish" => Lang::Fish,
        "toml" | "lock" => Lang::Toml,
        "ini" | "conf" | "cfg" | "desktop" | "service" | "timer" | "socket" | "mount" | "rules" | "theme" | "properties" | "env" => Lang::Ini,
        "json" | "jsonc" | "json5" => Lang::Json,
        "yaml" | "yml" => Lang::Yaml,
        "css" | "scss" | "less" | "rasi" => Lang::Css,
        "md" | "markdown" => Lang::Markdown,
        "xml" | "html" | "htm" | "svg" | "ui" | "xaml" | "plist" => Lang::Xml,
        "lua" => Lang::Lua,
        "nix" => Lang::Nix,
        "diff" | "patch" => Lang::Diff,
        "txt" | "log" | "text" => Lang::Plain,
        _ => Lang::Plain,
    };
    if by_ext != Lang::Plain || matches!(ext.as_str(), "txt" | "log" | "text") {
        // Hyprland's .conf files read better with their own colours.
        if by_ext == Lang::Ini && (name.starts_with("hypr") || path.to_string_lossy().contains("/hypr/")) {
            return Lang::Hypr;
        }
        return by_ext;
    }
    match name.as_str() {
        ".bashrc" | ".zshrc" | ".profile" | ".bash_profile" | ".zprofile" | ".xinitrc" | ".xprofile" | "pkgbuild" | ".envrc" => return Lang::Shell,
        "makefile" | "dockerfile" | ".gitconfig" | ".editorconfig" | "config" => {
            if name == "makefile" || name == "dockerfile" {
                return Lang::Shell;
            }
            return Lang::Ini;
        }
        _ => {}
    }
    if let Some(rest) = first_line.strip_prefix("#!") {
        if rest.contains("python") {
            return Lang::Python;
        }
        if rest.contains("fish") {
            return Lang::Fish;
        }
        if rest.contains("sh") {
            return Lang::Shell;
        }
        if rest.contains("node") {
            return Lang::Js;
        }
        if rest.contains("lua") {
            return Lang::Lua;
        }
    }
    let t = first_line.trim_start();
    if t.starts_with('[') && t.ends_with(']') {
        return Lang::Ini;
    }
    if t.starts_with("<?xml") || t.starts_with('<') && t.ends_with('>') {
        return Lang::Xml;
    }
    if t.starts_with('{') {
        return Lang::Json;
    }
    Lang::Plain
}

fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Tokens of one line as (start, end, kind) byte ranges. `block` carries an
/// open block comment from line to line.
pub fn tokens(lang: Lang, line: &str, block: &mut bool, out: &mut Vec<(usize, usize, Tok)>) {
    out.clear();
    if lang == Lang::Plain {
        out.push((0, line.len(), Tok::Text));
        return;
    }
    if lang == Lang::Diff {
        let kind = if line.starts_with('+') && !line.starts_with("+++") {
            Tok::Added
        } else if line.starts_with('-') && !line.starts_with("---") {
            Tok::Removed
        } else if line.starts_with("@@") {
            Tok::Section
        } else if line.starts_with("diff ") || line.starts_with("+++") || line.starts_with("---") || line.starts_with("index ") {
            Tok::Keyword
        } else {
            Tok::Text
        };
        out.push((0, line.len(), kind));
        return;
    }
    let b = line.as_bytes();
    let n = line.len();
    let mut i = 0;
    let push = |out: &mut Vec<(usize, usize, Tok)>, a: usize, e: usize, t: Tok| {
        if e > a {
            if let Some(last) = out.last_mut() {
                if last.2 == t && last.1 == a {
                    last.1 = e;
                    return;
                }
            }
            out.push((a, e, t));
        }
    };
    let trimmed = line.trim_start();
    let lead = n - trimmed.len();
    // Whole-line forms first.
    if lang == Lang::Markdown {
        if trimmed.starts_with('#') {
            push(out, 0, n, Tok::Section);
            return;
        }
        if trimmed.starts_with("```") {
            push(out, 0, n, Tok::Keyword);
            return;
        }
        if trimmed.starts_with("- ") || trimmed.starts_with("* ") || trimmed.starts_with("> ") {
            push(out, 0, lead, Tok::Text);
            push(out, lead, lead + 1, Tok::Punct);
            i = lead + 1;
        }
    }
    // Prose: only inline `code` stands out.
    if lang == Lang::Markdown {
        while i < n {
            match line[i..].find('`') {
                Some(p) => {
                    push(out, i, i + p, Tok::Text);
                    let s = i + p;
                    let e = line[s + 1..].find('`').map_or(n, |q| s + 1 + q + 1);
                    push(out, s, e, Tok::Str);
                    i = e;
                }
                None => {
                    push(out, i, n, Tok::Text);
                    i = n;
                }
            }
        }
        return;
    }
    // INI-style files: `;` starts a comment line as well as `#`.
    if lang == Lang::Ini && trimmed.starts_with(';') {
        push(out, 0, n, Tok::Comment);
        return;
    }
    if matches!(lang, Lang::Toml | Lang::Ini) && trimmed.starts_with('[') && !*block {
        let end = trimmed.find(']').map_or(n, |e| lead + e + 1);
        push(out, 0, end, Tok::Section);
        i = end;
    }
    // Where a `key =` / `key:` ends, for keyed formats.
    let key_end = if lang.keyed() && !*block && i == 0 {
        let sep = if lang == Lang::Yaml || lang == Lang::Css { ':' } else { '=' };
        let alt = if lang == Lang::Hypr { Some(':') } else { None };
        let pos = trimmed.find(sep).or_else(|| alt.and_then(|a| trimmed.find(a)));
        pos.filter(|&p| {
            let k = &trimmed[..p];
            !k.trim().is_empty() && !k.contains(['"', '\'', '#', ';', '(', '{']) && !trimmed.starts_with(lang.line_comment().unwrap_or("\u{0}"))
        })
        .map(|p| lead + p)
    } else {
        None
    };
    let lc = lang.line_comment();
    let bc = lang.block_comment();
    while i < n {
        if *block {
            let close = bc.map_or("*/", |c| c.1);
            match line[i..].find(close) {
                Some(p) => {
                    push(out, i, i + p + close.len(), Tok::Comment);
                    i += p + close.len();
                    *block = false;
                }
                None => {
                    push(out, i, n, Tok::Comment);
                    return;
                }
            }
            continue;
        }
        let rest = &line[i..];
        if let Some(c) = lc {
            // `#` in hex colours / URLs is not a comment in CSS-ish files.
            let starts = rest.starts_with(c) && !(c == "#" && i > 0 && matches!(lang, Lang::Hypr) && b[i - 1] != b' ' && b[i - 1] != b'\t');
            if starts {
                push(out, i, n, Tok::Comment);
                return;
            }
        }
        if let Some((open, _)) = bc {
            if rest.starts_with(open) {
                *block = true;
                push(out, i, i + open.len(), Tok::Comment);
                i += open.len();
                continue;
            }
        }
        let ch = rest.chars().next().unwrap_or(' ');
        if ch == '"' || ch == '\'' || ch == '`' {
            // A lone apostrophe in prose-y config values is not a string.
            if ch == '\'' && matches!(lang, Lang::Rust) && rest.len() > 2 && !rest[1..].starts_with('\\') && rest[1..].chars().nth(1) != Some('\'') {
                push(out, i, i + 1, Tok::Punct);
                i += 1;
                continue;
            }
            let mut j = i + 1;
            while j < n {
                let c = b[j];
                if c == b'\\' {
                    j += 2;
                    continue;
                }
                if c == ch as u8 {
                    j += 1;
                    break;
                }
                j += 1;
            }
            let j = j.min(n);
            // JSON keys: a string followed by ':'.
            let is_key = lang == Lang::Json && line[j..].trim_start().starts_with(':');
            push(out, i, j, if is_key { Tok::Key } else { Tok::Str });
            i = j;
            continue;
        }
        if let Some(ke) = key_end {
            if i < ke {
                let start_key = i;
                // Leading spaces stay text; then the key up to the separator.
                let k_start = lead.max(start_key);
                let k_end = k_start + line[k_start..ke].trim_end().len();
                push(out, start_key, k_start, Tok::Text);
                push(out, k_start, k_end, Tok::Key);
                push(out, k_end, ke, Tok::Text);
                push(out, ke, ke + 1, Tok::Punct);
                i = ke + 1;
                continue;
            }
        }
        if ch.is_ascii_digit() || (ch == '#' && matches!(lang, Lang::Css | Lang::Hypr | Lang::Qml) && rest.len() > 3 && rest[1..].chars().take(3).all(|c| c.is_ascii_hexdigit())) {
            let prev_ident = i > 0 && is_ident(line[..i].chars().next_back().unwrap_or(' '));
            if !prev_ident {
                let mut j = i + ch.len_utf8();
                while j < n && (b[j].is_ascii_alphanumeric() || b[j] == b'.' || b[j] == b'_') {
                    j += 1;
                }
                push(out, i, j, Tok::Num);
                i = j;
                continue;
            }
        }
        if is_ident(ch) {
            let mut j = i;
            for (k, c) in rest.char_indices() {
                if !is_ident(c) && !(c == '-' && matches!(lang, Lang::Css | Lang::Shell | Lang::Fish)) {
                    break;
                }
                j = i + k + c.len_utf8();
            }
            let word = &line[i..j];
            let kind = if lang.keywords().contains(&word) {
                Tok::Keyword
            } else if word.chars().next().is_some_and(char::is_uppercase) && matches!(lang, Lang::Rust | Lang::C | Lang::Js | Lang::Qml) {
                Tok::Type
            } else if matches!(lang, Lang::Shell | Lang::Fish) && i > 0 && b[i - 1] == b'$' {
                Tok::Key
            } else {
                Tok::Text
            };
            push(out, i, j, kind);
            i = j;
            continue;
        }
        let kind = if "{}[]()<>=;:,.+-*/&|!?$@%^~".contains(ch) { Tok::Punct } else { Tok::Text };
        push(out, i, i + ch.len_utf8(), kind);
        i += ch.len_utf8();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(lang: Lang, line: &str) -> Vec<(String, Tok)> {
        let mut out = Vec::new();
        let mut block = false;
        tokens(lang, line, &mut block, &mut out);
        out.into_iter().filter(|t| t.2 != Tok::Text).map(|(a, b, t)| (line[a..b].to_string(), t)).collect()
    }

    #[test]
    fn detects_common_files() {
        assert_eq!(detect(Path::new("/x/main.rs"), ""), Lang::Rust);
        assert_eq!(detect(Path::new("/home/u/.config/hypr/hyprland.conf"), ""), Lang::Hypr);
        assert_eq!(detect(Path::new("/etc/pacman.conf"), ""), Lang::Ini);
        assert_eq!(detect(Path::new("/x/run"), "#!/usr/bin/env python3"), Lang::Python);
        assert_eq!(detect(Path::new("/x/.bashrc"), ""), Lang::Shell);
        assert_eq!(detect(Path::new("/x/notes.txt"), "[section]"), Lang::Plain);
    }

    #[test]
    fn colours_keys_strings_comments_and_keywords() {
        let k = kinds(Lang::Toml, "name = \"leafy\" # the name");
        assert!(k.contains(&("name".into(), Tok::Key)));
        assert!(k.contains(&("\"leafy\"".into(), Tok::Str)));
        assert!(k.contains(&("# the name".into(), Tok::Comment)));
        let k = kinds(Lang::Rust, "pub fn main() { let x = 42; }");
        assert!(k.contains(&("pub".into(), Tok::Keyword)));
        assert!(k.contains(&("42".into(), Tok::Num)));
        let k = kinds(Lang::Hypr, "    col.active_border = rgba(33ccffee) #comment");
        assert!(k.contains(&("col.active_border".into(), Tok::Key)));
        let k = kinds(Lang::Ini, "; old style");
        assert_eq!(k, vec![("; old style".to_string(), Tok::Comment)]);
        assert!(k.iter().any(|(_, t)| *t == Tok::Comment));
    }

    #[test]
    fn block_comments_carry_over_lines() {
        let mut block = false;
        let mut out = Vec::new();
        tokens(Lang::C, "int a; /* start", &mut block, &mut out);
        assert!(block);
        tokens(Lang::C, "still */ int b;", &mut block, &mut out);
        assert!(!block);
        assert_eq!(out[0].2, Tok::Comment);
    }

    #[test]
    fn tokens_cover_the_line_without_gaps() {
        for (lang, line) in [(Lang::Json, "{\"a\": [1, 2.5, true], \"b\": \"x\\\"y\"}"), (Lang::Yaml, "key: value # c"), (Lang::Shell, "echo \"$HOME\" && ls -la")] {
            let mut out = Vec::new();
            let mut block = false;
            tokens(lang, line, &mut block, &mut out);
            let mut at = 0;
            for (a, b, _) in &out {
                assert_eq!(*a, at, "{line}");
                at = *b;
            }
            assert_eq!(at, line.len());
        }
    }
}
