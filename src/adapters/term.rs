//! The [`Ask`] port at a terminal: questions on stderr, answers on stdin.

use std::io::{IsTerminal, Write};

use crate::adapters::procs_unix::Signals;
use crate::ports::Ask;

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
        eprint!("{question} [y/N] ");
        self.answer()
            .is_some_and(|a| matches!(a.to_lowercase().as_str(), "y" | "yes"))
    }

    fn choice(&self, question: &str, options: &[&str]) -> Option<usize> {
        eprintln!("{question}");
        for (i, o) in options.iter().enumerate() {
            eprintln!("  {}. {o}", i + 1);
        }
        eprint!("Choose 1-{}: ", options.len());
        let n: usize = self.answer()?.parse().ok()?;
        (1..=options.len()).contains(&n).then(|| n - 1)
    }
}
