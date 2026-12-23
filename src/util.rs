//! Small helpers that replace whole dependencies: a stable hash, globs,
//! durations, slugs and terminal-safe text.

use std::time::Duration;

/// 64-bit FNV-1a: a hash that never changes between Rust releases, for names
/// that must stay the same across git-paw versions.
pub fn fnv64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// Removes terminal escape sequences and control characters (other than
/// newline and tab) from text another program wrote, before it is printed.
pub fn strip_controls(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => {
                // CSI (`ESC [` ... final byte) or OSC (`ESC ]` ... BEL or ST).
                match chars.peek() {
                    Some('[') => {
                        chars.next();
                        for n in chars.by_ref() {
                            if ('@'..='~').contains(&n) {
                                break;
                            }
                        }
                    }
                    Some(']') => {
                        chars.next();
                        while let Some(n) = chars.next() {
                            if n == '\u{7}' {
                                break;
                            }
                            if n == '\u{1b}' && chars.peek() == Some(&'\\') {
                                chars.next();
                                break;
                            }
                        }
                    }
                    _ => {
                        chars.next();
                    }
                }
            }
            '\n' | '\t' => out.push(c),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// Parses a duration such as `90s`, `30m`, `1h` or `1h30m`.
pub fn parse_duration(text: &str) -> Option<Duration> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let mut total = 0u64;
    let mut num = String::new();
    for c in text.chars() {
        if c.is_ascii_digit() {
            num.push(c);
            continue;
        }
        let n: u64 = num.parse().ok()?;
        num.clear();
        total += n * match c {
            's' => 1,
            'm' => 60,
            'h' => 3600,
            'd' => 86_400,
            _ => return None,
        };
    }
    if !num.is_empty() {
        return None;
    }
    Some(Duration::from_secs(total))
}

/// Formats a duration as `1h2m`, `5m3s` or `40s`.
pub fn format_duration(d: Duration) -> String {
    let s = d.as_secs();
    match (s / 3600, (s % 3600) / 60, s % 60) {
        (0, 0, sec) => format!("{sec}s"),
        (0, m, sec) => format!("{m}m{sec}s"),
        (h, m, _) => format!("{h}h{m}m"),
    }
}

/// A worktree id from a branch name: letters, digits, `.`, `_` and `-` only.
pub fn slug(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '-'
            }
        })
        .collect();
    let s = s.trim_matches('-').to_string();
    if s.is_empty() || s.starts_with('.') {
        format!("wt{s}")
    } else {
        s
    }
}

/// Whether `path` matches a glob: `*` and `?` stay within one path part,
/// `**` matches any number of parts, and a pattern with no `/` matches the
/// file name at any depth.
pub fn glob_match(pattern: &str, path: &str) -> bool {
    if !pattern.contains('/') {
        let name = path.rsplit('/').next().unwrap_or(path);
        return part_match(pattern.as_bytes(), name.as_bytes());
    }
    let pat: Vec<&str> = pattern.split('/').collect();
    let parts: Vec<&str> = path.split('/').collect();
    parts_match(&pat, &parts)
}

fn parts_match(pat: &[&str], parts: &[&str]) -> bool {
    match pat.split_first() {
        None => parts.is_empty(),
        Some((&"**", rest)) => (0..=parts.len()).any(|i| parts_match(rest, &parts[i..])),
        Some((p, rest)) => parts.split_first().is_some_and(|(first, others)| {
            part_match(p.as_bytes(), first.as_bytes()) && parts_match(rest, others)
        }),
    }
}

fn part_match(p: &[u8], s: &[u8]) -> bool {
    match (p.first(), s.first()) {
        (None, None) => true,
        (Some(b'*'), _) => part_match(&p[1..], s) || (!s.is_empty() && part_match(p, &s[1..])),
        (Some(b'?'), Some(_)) => part_match(&p[1..], &s[1..]),
        (Some(a), Some(b)) if a == b => part_match(&p[1..], &s[1..]),
        _ => false,
    }
}

/// Whether colour and escape sequences may be printed on stdout: a terminal,
/// and `NO_COLOR` unset.
pub fn color_allowed() -> bool {
    std::env::var_os("NO_COLOR").is_none() && stdout_is_terminal()
}

/// Whether stdout is a terminal.
pub fn stdout_is_terminal() -> bool {
    use std::io::IsTerminal;
    std::io::stdout().is_terminal()
}

/// Whether someone can answer a question: stdin and stderr are terminals.
pub fn can_ask() -> bool {
    use std::io::IsTerminal;
    std::io::stdin().is_terminal() && std::io::stderr().is_terminal()
}

/// Asks a yes-or-no question on stderr, default no.
pub fn ask_yes_no(question: &str) -> bool {
    eprint!("{question} [y/N] ");
    let mut line = String::new();
    if std::io::stdin().read_line(&mut line).is_err() {
        return false;
    }
    matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

/// Asks the person to pick one of `options` by number; `None` on no answer.
pub fn ask_choice(question: &str, options: &[&str]) -> Option<usize> {
    eprintln!("{question}");
    for (i, o) in options.iter().enumerate() {
        eprintln!("  {}. {o}", i + 1);
    }
    eprint!("Choose 1-{}: ", options.len());
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).ok()?;
    let n: usize = line.trim().parse().ok()?;
    (1..=options.len()).contains(&n).then(|| n - 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fnv_is_stable() {
        assert_eq!(fnv64(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv64(b"a"), 0xaf63_dc4c_8601_ec8c);
    }

    #[test]
    fn strips_escapes_and_controls() {
        assert_eq!(strip_controls("\u{1b}[31mred\u{1b}[0m ok\n"), "red ok\n");
        assert_eq!(strip_controls("a\u{1b}]0;title\u{7}b\u{8}c"), "abc");
        assert_eq!(strip_controls("a\u{1b}]8;;x\u{1b}\\b"), "ab");
        assert_eq!(strip_controls("tab\there\r"), "tab\there");
    }

    #[test]
    fn parses_durations() {
        assert_eq!(parse_duration("30m"), Some(Duration::from_mins(30)));
        assert_eq!(parse_duration("1h30m"), Some(Duration::from_mins(90)));
        assert_eq!(parse_duration("90s"), Some(Duration::from_secs(90)));
        assert_eq!(parse_duration("30"), None);
        assert_eq!(parse_duration("3x"), None);
        assert_eq!(format_duration(Duration::from_secs(3723)), "1h2m");
        assert_eq!(format_duration(Duration::from_secs(303)), "5m3s");
    }

    #[test]
    fn slugs_keep_safe_characters_only() {
        assert_eq!(slug("feat/add-login"), "feat-add-login");
        assert_eq!(slug("fix/a b?c"), "fix-a-b-c");
        assert_eq!(slug("..x"), "wt..x");
    }

    #[test]
    fn globs_match_like_gitignore_basics() {
        assert!(glob_match("tasks.md", "openspec/changes/a/tasks.md"));
        assert!(glob_match(
            "openspec/changes/*/tasks.md",
            "openspec/changes/a/tasks.md"
        ));
        assert!(!glob_match(
            "openspec/changes/*/tasks.md",
            "openspec/changes/a/b/tasks.md"
        ));
        assert!(glob_match("docs/**/*.md", "docs/a/b/c.md"));
        assert!(glob_match("docs/**/*.md", "docs/c.md"));
        assert!(!glob_match("*.md", "notes.txt"));
    }
}
