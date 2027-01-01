//! How a helper program ended: by itself, or not. Only what a program says itself tells something about the file it read.

use std::process::ExitStatus;

/// It did not end by itself. Each with the words for the log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ended {
    /// Ended from outside: by a person, a service manager that stops the whole group, or a system without memory.
    Outside(String),
    /// It crashed. That may come from the file, or not.
    Crashed(String),
}

impl Ended {
    pub fn why(&self) -> &str {
        match self {
            Ended::Outside(why) | Ended::Crashed(why) => why,
        }
    }

    pub fn is_crash(&self) -> bool {
        matches!(self, Ended::Crashed(_))
    }
}

/// None when the program ended by itself, whatever it said.
#[cfg(unix)]
pub fn not_by_itself(status: &ExitStatus) -> Option<Ended> {
    let signal = std::os::unix::process::ExitStatusExt::signal(status)?;
    Some(match signal {
        libc::SIGSEGV | libc::SIGABRT | libc::SIGBUS | libc::SIGILL | libc::SIGFPE | libc::SIGTRAP | libc::SIGSYS => {
            Ended::Crashed(format!("it crashed with signal {signal}"))
        }
        _ => Ended::Outside(format!("it was ended by signal {signal}")),
    })
}

/// Windows has no signals. A crash, Ctrl+C and the end of the session have codes of their own; a program that was ended in
/// the task manager cannot be told from one that failed.
#[cfg(not(unix))]
pub fn not_by_itself(status: &ExitStatus) -> Option<Ended> {
    let code = status.code()? as u32;
    match code {
        // Ctrl+C, the session ends (also while the program starts).
        0xC000_013A | 0x4001_0004 | 0xC000_0142 => Some(Ended::Outside(format!("it was ended with code {code:#x}"))),
        // Memory it may not use, a command it does not know, a division by zero, no stack, a broken heap or stack.
        0xC000_0005 | 0xC000_001D | 0xC000_0094 | 0xC000_00FD | 0xC000_0374 | 0xC000_0409 => {
            Some(Ended::Crashed(format!("it crashed with code {code:#x}")))
        }
        _ => None,
    }
}

/// The same for ffmpeg, unrar and 7-Zip, which end with 255 when they are told to stop.
pub fn not_by_itself_or_told(status: &ExitStatus) -> Option<Ended> {
    let told = status.code() == Some(255);
    not_by_itself(status).or_else(|| told.then(|| Ended::Outside("it was told to stop".into())))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_signal_from_outside_is_no_crash_and_no_answer() {
        let ended = |how: &str| std::process::Command::new("/bin/sh").args(["-c", how]).status().unwrap();
        for signal in ["KILL", "TERM", "INT", "HUP"] {
            let status = ended(&format!("kill -{signal} $$"));
            assert!(matches!(not_by_itself(&status), Some(Ended::Outside(_))), "{signal}: {status:?}");
        }
        for signal in ["SEGV", "ABRT", "BUS", "ILL", "FPE"] {
            let status = ended(&format!("kill -{signal} $$"));
            assert!(not_by_itself(&status).is_some_and(|e| e.is_crash()), "{signal}: {status:?}");
        }
        for code in [0, 1, 183] {
            assert_eq!(not_by_itself_or_told(&ended(&format!("exit {code}"))), None);
        }
        assert!(not_by_itself(&ended("exit 255")).is_none() && not_by_itself_or_told(&ended("exit 255")).is_some());
    }
}
