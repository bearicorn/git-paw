//! The struct-literal scanner behind `tests/struct_literal_audit.rs`
//! (`code-architecture` *Widely built structs are built from a default
//! outside their module*).
//!
//! Included by path, like `source_scan.rs`, so the audit does not compile the
//! whole `helpers` module.
#![allow(dead_code)]

/// One struct literal found in a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Literal {
    /// The struct's name.
    pub name: String,
    /// The 1-based line the literal starts on.
    pub line: usize,
    /// Whether it lists its fields with no `..base` at the end.
    pub exhaustive: bool,
    /// The `..base` expression it ends with, whitespace removed, if any.
    pub base: Option<String>,
    /// Whether it sits in test code: a `#[cfg(test)]` item.
    pub in_test_item: bool,
}

/// Every literal of `name` in `source`: `Name {` or `path::Name {` where
/// `Name` is a struct built with fields, not an `impl`/`struct` header, an
/// enum variant (`Enum::Name {`), or a destructuring pattern (`Name { .. } =`,
/// `=>`, `:` or `|` after the closing brace).
#[must_use]
pub fn literals_of(source: &str, name: &str) -> Vec<Literal> {
    let code = crate::source_scan::uncommented(source);
    let test_lines = test_lines(&code);
    let bytes = code.as_bytes();
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(offset) = code[from..].find(name) {
        let start = from + offset;
        from = start + name.len();
        if !is_literal_head(&code, start, name) {
            continue;
        }
        let Some(open) = code[from..].find('{').map(|o| from + o) else {
            continue;
        };
        let Some(close) = matching_brace(bytes, open) else {
            continue;
        };
        if is_pattern_tail(&code[close + 1..]) {
            continue;
        }
        let body = &code[open + 1..close];
        if !has_field(body) {
            continue;
        }
        let line = code[..start].matches('\n').count() + 1;
        found.push(Literal {
            name: name.to_string(),
            line,
            exhaustive: base_of(body).is_none(),
            base: base_of(body),
            in_test_item: test_lines.get(line - 1).copied().unwrap_or(false),
        });
    }
    found
}

/// Whether `name` at `start` begins a struct literal head: a whole word,
/// followed only by whitespace and `{`, not after `struct`, `impl`, `for`,
/// `enum` or `fn`, and not qualified by an upper-case segment (an enum
/// variant or `Self::`).
fn is_literal_head(code: &str, start: usize, name: &str) -> bool {
    let after = &code[start + name.len()..];
    if !after.trim_start_matches([' ', '\t']).starts_with('{') {
        return false;
    }
    let before = &code[..start];
    if before
        .chars()
        .next_back()
        .is_some_and(|c| c.is_alphanumeric() || c == '_')
    {
        return false;
    }
    if let Some(path) = before.strip_suffix("::") {
        let segment: String = path
            .chars()
            .rev()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        if segment.starts_with(|c: char| c.is_uppercase()) {
            return false;
        }
    }
    let line_start = before.rfind('\n').map_or(0, |i| i + 1);
    let line_head = &before[line_start..];
    let trimmed = line_head.trim_end();
    let last_word = trimmed
        .rsplit(|c: char| !(c.is_alphanumeric() || c == '_' || c == '>'))
        .next()
        .unwrap_or("");
    !(matches!(last_word, "struct" | "enum" | "fn" | "for" | "trait")
        || trimmed.ends_with("->")
        || line_head.trim_start().starts_with("impl")
        || trimmed.ends_with('>') && line_head.contains("impl"))
}

/// The index of the brace closing the one at `open`, skipping string and
/// char literals.
fn matching_brace(bytes: &[u8], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = open;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' {
                    if bytes[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
            }
            b'\'' if i + 2 < bytes.len() && (bytes[i + 2] == b'\'' || bytes[i + 1] == b'\\') => {
                i += if bytes[i + 1] == b'\\' { 3 } else { 2 };
            }
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Whether the text after a closing brace makes the braces a pattern.
fn is_pattern_tail(rest: &str) -> bool {
    let rest = rest.trim_start();
    (rest.starts_with('=') && !rest.starts_with("=="))
        || rest.starts_with(':') && !rest.starts_with("::")
        || rest.starts_with('|') && !rest.starts_with("||")
        || rest.starts_with(" if ")
}

/// Whether `body` names at least one field (`field: value` or a shorthand
/// `field,`), rather than being a block.
fn has_field(body: &str) -> bool {
    let body = body.trim();
    if body.is_empty() {
        return false;
    }
    if body.starts_with("..") {
        return true;
    }
    let first: String = body
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_')
        .collect();
    if first.is_empty() || first.starts_with(|c: char| c.is_uppercase() || c.is_numeric()) {
        return false;
    }
    let rest = body[first.len()..].trim_start();
    (rest.starts_with(':') && !rest.starts_with("::")) || rest.starts_with(',') || rest.is_empty()
}

/// The literal's final `..base` update, whitespace removed, if it has one.
fn base_of(body: &str) -> Option<String> {
    let mut depth = 0i32;
    let mut last_top = 0;
    let bytes = body.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' {
                    if bytes[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
            }
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b',' if depth == 0 && !body[i + 1..].trim().is_empty() => last_top = i + 1,
            _ => {}
        }
        i += 1;
    }
    let last = body[last_top..].trim_start().strip_prefix("..")?;
    Some(
        last.split_whitespace()
            .collect::<String>()
            .trim_end_matches(',')
            .to_string(),
    )
}

/// For each line of `code`, whether it belongs to a `#[cfg(test)]` item.
fn test_lines(code: &str) -> Vec<bool> {
    let production = crate::source_scan::production_code(code);
    code.lines()
        .zip(production.lines())
        .map(|(line, kept)| !line.trim().is_empty() && kept.trim().is_empty())
        .collect()
}
