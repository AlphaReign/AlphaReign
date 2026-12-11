//! Where ffmpeg and ffprobe are: the folder or file set in `streaming.ffmpeg_path`, else beside
//! the AlphaReign program, else whatever the system finds by name.

use std::path::{Path, PathBuf};

use ar_db::Settings;

const EXE: &str = std::env::consts::EXE_SUFFIX;

/// The ffmpeg program to run.
pub fn ffmpeg(settings: &Settings) -> PathBuf {
    find(&settings.get_text("streaming.ffmpeg_path"), "ffmpeg")
}

/// The ffprobe program to run, from the same place as ffmpeg.
pub fn ffprobe(settings: &Settings) -> PathBuf {
    find(&settings.get_text("streaming.ffmpeg_path"), "ffprobe")
}

/// `setting` is empty, a folder, or the full path of ffmpeg (then ffprobe is beside it).
fn find(setting: &str, tool: &str) -> PathBuf {
    let named = format!("{tool}{EXE}");
    let setting = setting.trim();
    if !setting.is_empty() {
        let given = Path::new(setting);
        if given.is_dir() {
            return given.join(&named);
        }
        if tool == "ffmpeg" {
            return given.to_path_buf();
        }
        return given.parent().map(|folder| folder.join(&named)).unwrap_or_else(|| PathBuf::from(&named));
    }
    if let Some(beside) = std::env::current_exe().ok().and_then(|exe| exe.parent().map(|dir| dir.join(&named)))
        && beside.is_file()
    {
        return beside;
    }
    PathBuf::from(named)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_names_both_tools_and_a_file_names_ffmpeg() {
        let dir = std::env::temp_dir();
        assert_eq!(find(dir.to_str().unwrap(), "ffprobe"), dir.join(format!("ffprobe{EXE}")));
        assert_eq!(find("/opt/ff/bin/ffmpeg-7", "ffmpeg"), PathBuf::from("/opt/ff/bin/ffmpeg-7"));
        assert_eq!(find("/opt/ff/bin/ffmpeg-7", "ffprobe"), PathBuf::from(format!("/opt/ff/bin/ffprobe{EXE}")));
        assert_eq!(find("", "ffprobe").file_name().unwrap().to_str().unwrap(), format!("ffprobe{EXE}"));
    }
}
