//! Optional local audio playback. The child process is killed on stop or drop.

use std::ffi::OsStr;
use std::path::Path;
use std::process::Child;

use super::sniff::MediaKind;
use super::tools::{find_bin, spawn_player};

pub struct Playback {
    child: Child,
    pub backend: String,
}

impl Playback {
    pub fn start(path: &Path, kind: MediaKind) -> Result<Self, String> {
        if let Some(bin) = find_bin("ffplay") {
            let args = [
                OsStr::new("-nodisp"),
                OsStr::new("-autoexit"),
                OsStr::new("-loglevel"),
                OsStr::new("quiet"),
                path.as_os_str(),
            ];
            let child = spawn_player(&bin, &args)?;
            return Ok(Self {
                child,
                backend: "ffplay".into(),
            });
        }
        if let Some(bin) = find_bin("mpv") {
            let args = [
                OsStr::new("--no-video"),
                OsStr::new("--really-quiet"),
                OsStr::new("--no-terminal"),
                path.as_os_str(),
            ];
            let child = spawn_player(&bin, &args)?;
            return Ok(Self {
                child,
                backend: "mpv".into(),
            });
        }
        if kind == MediaKind::AudioMp3
            && let Some(bin) = find_bin("mpg123")
        {
            let args = [OsStr::new("-q"), path.as_os_str()];
            let child = spawn_player(&bin, &args)?;
            return Ok(Self {
                child,
                backend: "mpg123".into(),
            });
        }
        Err(
            "Нет локального плеера. Установите ffplay (ffmpeg), mpv или mpg123. Сеть не используется."
                .to_string(),
        )
    }

    pub fn is_running(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    pub fn stop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Playback {
    fn drop(&mut self) {
        self.stop();
    }
}
