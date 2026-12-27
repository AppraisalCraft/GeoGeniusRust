//! What the command prints, and what it exits with.

use geogenius::Error;
use geogenius::catalog::CandidateError;
use serde::Serialize;
use std::fmt::Display;
use std::io::{ErrorKind, IsTerminal, Write};

/// Why the command does not exit with 0.
#[derive(Debug, PartialEq, Eq)]
pub struct Failure {
    pub code: u8,
    pub message: String,
}

impl Failure {
    const FAILED: u8 = 1;
    const USAGE: u8 = 2;
    const REFUSED: u8 = 3;
    /// What shells report for a program that Ctrl-C ended.
    const CANCELLED: u8 = 130;

    fn new(code: u8, message: impl Display) -> Failure {
        Failure {
            code,
            message: message.to_string(),
        }
    }

    /// The operation failed.
    pub fn failed(message: impl Display) -> Failure {
        Failure::new(Self::FAILED, message)
    }

    pub fn usage(message: impl Display) -> Failure {
        Failure::new(Self::USAGE, message)
    }

    pub fn cancelled(message: impl Display) -> Failure {
        Failure::new(Self::CANCELLED, message)
    }
}

impl From<Error> for Failure {
    fn from(error: Error) -> Failure {
        match error {
            Error::InvalidArgument(message) => Failure::usage(message),
            Error::Candidate(refusal) => refusal.into(),
            Error::Cancelled => Failure::cancelled(error),
            Error::RecoveryRequired => {
                Failure::failed(format!("{error}. `geogenius check` opens it that way"))
            }
            error => Failure::failed(error),
        }
    }
}

impl From<CandidateError> for Failure {
    fn from(refusal: CandidateError) -> Failure {
        let hint = match &refusal {
            CandidateError::Abandoned { run_id }
            | CandidateError::Failed { run_id }
            | CandidateError::ManifestChanged { run_id } => retry_hint(run_id),
            _ => String::new(),
        };
        Failure::new(Failure::REFUSED, format!("{refusal}{hint}"))
    }
}

/// How to try a run again, on a line of its own.
pub fn retry_hint(run_id: &geogenius::ids::RunId) -> String {
    format!("\nto try it again: geogenius retry --run {run_id}")
}

pub struct Output {
    pub json: bool,
}

impl Output {
    /// Print a result in the form that was asked for.
    pub fn show<T: Serialize>(
        &self,
        result: &T,
        text: impl FnOnce(&T) -> String,
    ) -> Result<(), Failure> {
        if self.json {
            json(result)
        } else {
            print(&text(result))
        }
    }
}

pub fn json(result: &impl Serialize) -> Result<(), Failure> {
    print(&serde_json::to_string_pretty(result).map_err(Failure::failed)?)
}

/// `text` without the characters that can control a terminal, which names in a data file may
/// contain. They are written as JSON does, so that a document stays the same document.
fn visible(text: &str) -> String {
    let mut shown = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_control() && c != '\n' {
            shown.push_str(&format!("\\u{:04x}", u32::from(c)));
        } else {
            shown.push(c);
        }
    }
    shown
}

fn print(text: &str) -> Result<(), Failure> {
    write(format!("{}\n", visible(text)).as_bytes())
}

/// Print a file. Only a terminal needs protection from what is in it.
pub fn raw(bytes: &[u8]) -> Result<(), Failure> {
    if std::io::stdout().is_terminal() {
        write(visible(&String::from_utf8_lossy(bytes)).as_bytes())
    } else {
        write(bytes)
    }
}

fn write(bytes: &[u8]) -> Result<(), Failure> {
    let mut stdout = std::io::stdout().lock();
    match stdout.write_all(bytes).and_then(|()| stdout.flush()) {
        // Whoever reads this, `head` for one, has seen enough.
        Err(error) if error.kind() == ErrorKind::BrokenPipe => Ok(()),
        result => result.map_err(Failure::failed),
    }
}

/// Tell the user something that is not the result.
pub fn note(text: &str) {
    // There is nowhere left to say that stderr is closed.
    let _ = writeln!(std::io::stderr(), "{}", visible(text));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_have_the_documented_exit_codes() {
        let code = |error: Error| Failure::from(error).code;
        assert_eq!(code(Error::InvalidArgument("no".into())), 2);
        assert_eq!(code(CandidateError::Protected.into()), 3);
        assert_eq!(code(Error::Cancelled), 130);
        assert_eq!(code(Error::NotFound("no".into())), 1);
    }

    #[test]
    fn control_characters_do_not_reach_the_terminal() {
        let name = "a\u{1b}]0;x\u{7}\u{9b}2J\nb";
        assert_eq!(visible(name), "a\\u001b]0;x\\u0007\\u009b2J\nb");
        let document = visible(&serde_json::to_string_pretty(&[name]).unwrap());
        assert!(!document.contains(|c: char| c.is_control() && c != '\n'));
        assert_eq!(
            serde_json::from_str::<Vec<String>>(&document).unwrap(),
            [name]
        );
    }

    #[test]
    fn recovery_names_a_command_that_does_it() {
        let failure = Failure::from(Error::RecoveryRequired);
        assert!(failure.message.contains("geogenius check"));
    }
}
