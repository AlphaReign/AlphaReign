//! The file of the log. A log can hold a key that nobody thought of, so each day's file is made by AlphaReign itself,
//! readable for its own account only, before the log library writes the first byte into it. Left to that library, it
//! would be open as other files are, and on some disks as open as the folder it is in.

use std::io::{Result, Write};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use tracing_appender::rolling::{Builder, RollingFileAppender, Rotation};

pub struct ClosedLog {
    folder: PathBuf,
    /// The day, in UTC and counted from 1970, whose file was looked after.
    day: u64,
    file: RollingFileAppender,
}

impl ClosedLog {
    pub fn open(folder: PathBuf) -> anyhow::Result<Self> {
        let day = today();
        ar_db::closed::ready_file(&folder.join(name_of(day)));
        let file = Builder::new()
            .rotation(Rotation::DAILY)
            .filename_prefix("alphareign")
            .filename_suffix("log")
            .max_log_files(14)
            .build(&folder)?;
        Ok(Self { folder, day, file })
    }

    fn look(&mut self, today: u64) {
        if self.day != today {
            self.day = today;
            ar_db::closed::ready_file(&self.folder.join(name_of(today)));
        }
    }
}

impl Write for ClosedLog {
    fn write(&mut self, bytes: &[u8]) -> Result<usize> {
        self.look(today());
        self.file.write(bytes)
    }

    fn flush(&mut self) -> Result<()> {
        self.file.flush()
    }
}

fn today() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs() / 86_400)
}

/// The name the log library gives to the file of a day.
fn name_of(day: u64) -> String {
    // The calendar in which a year begins in March, so that the 29th of February is its last day.
    let day = day + 719_468;
    let (era, of_era) = (day / 146_097, day % 146_097);
    let year = (of_era - of_era / 1_460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year + year / 4 - year / 100);
    let from_march = (5 * of_year + 2) / 153;
    let of_month = of_year - (153 * from_march + 2) / 5 + 1;
    let month = if from_march < 10 { from_march + 3 } else { from_march - 9 };
    let year = year + era * 400 + u64::from(month <= 2);
    format!("alphareign.{year}-{month:02}-{of_month:02}.log")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_day_has_the_name_the_log_library_gives_it() {
        for (day, name) in [
            (0, "alphareign.1970-01-01.log"),
            (11_016, "alphareign.2000-02-29.log"),
            (11_017, "alphareign.2000-03-01.log"),
            (20_818, "alphareign.2026-12-31.log"),
            (20_819, "alphareign.2027-01-01.log"),
        ] {
            assert_eq!(name_of(day), name);
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_file_of_each_day_is_closed_before_the_first_line() {
        use std::os::unix::fs::PermissionsExt;
        let dir = ar_db::TempFolder::new();
        let mut log = ClosedLog::open(dir.path().to_path_buf()).unwrap();
        log.write_all(b"made up\n").unwrap();
        let files: Vec<_> = std::fs::read_dir(dir.path()).unwrap().map(|entry| entry.unwrap().path()).collect();
        assert_eq!(files.len(), 1, "the library writes into the file that was made for it: {files:?}");
        assert_eq!(std::fs::read_to_string(&files[0]).unwrap(), "made up\n");
        let rights = |file: &std::path::Path| std::fs::metadata(file).unwrap().permissions().mode() & 0o777;
        assert_eq!(rights(&files[0]), 0o600);
        // The next day's file is there, closed and empty, before the library opens it.
        let next = log.day + 1;
        log.look(next);
        let next = dir.path().join(name_of(next));
        assert_eq!((rights(&next), std::fs::metadata(&next).unwrap().len()), (0o600, 0));
    }
}
