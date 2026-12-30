//! The [`Ask`] port at a terminal: questions on stderr, answers on stdin.

use std::io::{IsTerminal, Write};

use crate::adapters::procs_unix::Signals;
use crate::ports::Ask;
use crate::util::strip_controls;

/// The person at this process's terminal.
#[derive(Default)]
pub struct Terminal {
    /// A caught signal ends a question: Ctrl-C would otherwise only set a
    /// flag while git-paw goes on waiting for the answer.
    pub signals: Signals,
}

impl Terminal {
    /// The line typed, or `None` at the end of input or a signal.
    fn answer(&self) -> Option<String> {
        let _ = std::io::stderr().flush();
        loop {
            if self.signals.arrived().is_some() {
                eprintln!();
                return None;
            }
            let mut fd = libc::pollfd {
                fd: libc::STDIN_FILENO,
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: poll(2) reads and writes only the one pollfd we pass.
            if unsafe { libc::poll(&raw mut fd, 1, 200) } > 0 {
                break;
            }
        }
        let mut line = String::new();
        std::io::stdin().read_line(&mut line).ok()?;
        Some(line.trim().to_string())
    }
}

impl Ask for Terminal {
    fn can_ask(&self) -> bool {
        std::io::stdin().is_terminal() && std::io::stderr().is_terminal()
    }

    fn yes_no(&self, question: &str) -> bool {
        eprint!("{}", shown(question));
        self.answer().is_some_and(|a| is_yes(&a))
    }

    fn choice(&self, question: &str, options: &[&str]) -> Option<usize> {
        eprintln!("{}", strip_controls(question));
        for (i, o) in options.iter().enumerate() {
            eprintln!("  {}. {}", i + 1, strip_controls(o));
        }
        eprint!("Choose 1-{}: ", options.len());
        let n: usize = self.answer()?.parse().ok()?;
        (1..=options.len()).contains(&n).then(|| n - 1)
    }
}

/// A yes-or-no question as the person sees it: a branch's name can hold codes
/// that move the cursor or hide text.
fn shown(question: &str) -> String {
    format!("{} [y/N] ", strip_controls(question))
}

/// Whether an answer is a yes: nothing else is, such as a bare Enter.
fn is_yes(answer: &str) -> bool {
    matches!(answer.trim().to_lowercase().as_str(), "y" | "yes")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_plain_yes_is_a_yes() {
        for yes in ["y", "Y", "yes", " Yes \n"] {
            assert!(is_yes(yes), "{yes:?}");
        }
        for no in ["", "\n", "n", "no", "yep", "yes please", "1"] {
            assert!(!is_yes(no), "{no:?}");
        }
    }

    #[test]
    fn a_question_shows_no_control_codes_of_a_name() {
        let asked = shown("feat/\u{1b}[2K\u{1b}[1Gx takes the commits of\rstaging to main too?");
        assert!(!asked.contains(char::is_control), "{asked:?}");
        assert!(asked.ends_with("staging to main too? [y/N] "), "{asked:?}");
    }
}
