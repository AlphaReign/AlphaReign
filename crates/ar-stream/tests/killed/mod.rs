//! The real ffmpeg and ffprobe, but one of them is ended by a signal in runs that look like something.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use ar_db::Settings;

/// From now on `tool` ends itself with this signal when its words hold `with`.
pub fn kill(settings: &Settings, data: &Path, tool: &str, with: &str, signal: &str) {
    let dir = data.join("killed");
    std::fs::create_dir_all(&dir).unwrap();
    for name in ["ffmpeg", "ffprobe"] {
        let ends =
            if name == tool { format!("case \"$*\" in *{with}*) kill -{signal} $$;; esac\n") } else { String::new() };
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{ends}exec {name} \"$@\"\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    settings.set("streaming.ffmpeg_path", serde_json::json!(dir.to_string_lossy())).unwrap();
}

/// The real ones again.
pub fn stop(settings: &Settings) {
    settings.set("streaming.ffmpeg_path", serde_json::json!("")).unwrap();
}
