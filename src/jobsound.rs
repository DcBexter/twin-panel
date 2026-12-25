//! The sound after a file operation, when the settings name one.
use super::{conf, confpages, fsops, App, PathBuf};
use crate::conf::Win;

/// Settings (outside the pages) that hold the sound file per kind of operation.
pub const SOUNDS: [&str; 6] = ["sound.0", "sound.1", "sound.2", "sound.3", "sound.4", "sound.5"];

pub const SOUND_NAMES: [(&str, &str); 6] = [
    ("Kopieren", "Copying"),
    ("Verschieben", "Moving"),
    ("Löschen", "Deleting"),
    ("Packen", "Packing"),
    ("Entpacken", "Unpacking"),
    ("Fehler", "Errors"),
];

/// The sound for an operation of kind `what` (see `fsops::Job::what`) that took `secs`.
pub fn sound_for(set: &conf::Settings, what: u8, failed: bool, secs: f32) -> Option<PathBuf> {
    if set.on("diverses.nur_bei_langen") && secs < set.num("diverses.klang_sek", 0, 86400) as f32 {
        return None;
    }
    let f = set.free(SOUNDS[if failed { 5 } else { what.min(4) as usize }]);
    (!f.is_empty()).then(|| f.into())
}

/// Plays a sound file without waiting for it.
pub fn play(path: PathBuf) {
    #[cfg(windows)]
    {
        #[link(name = "winmm")]
        extern "system" {
            fn PlaySoundW(name: *const u16, module: *const core::ffi::c_void, flags: u32) -> i32;
        }
        let w = crate::sys::wide(path);
        // SAFETY: `w` ends with 0 and lives through the call; SND_FILENAME | SND_NODEFAULT | SND_ASYNC copies nothing after it returns
        unsafe { PlaySoundW(w.as_ptr(), std::ptr::null(), 0x20000 | 0x2 | 0x1) };
    }
    #[cfg(not(windows))]
    std::thread::spawn(move || {
        let players: &[&str] = if cfg!(target_os = "macos") { &["afplay"] } else { &["paplay", "aplay"] };
        for p in players {
            if std::process::Command::new(p).arg(&path).status().is_ok_and(|s| s.success()) {
                break;
            }
        }
    });
}

impl Win {
    pub fn sound_pick(&mut self, n: usize) {
        let Some(key) = SOUNDS.get(n) else { return };
        if self.set.free(key).is_empty() {
            let here = fsops::home().unwrap_or_default();
            self.front = Some(confpages::Front::file(key, "", &here));
        } else {
            self.set.set_free(key, "");
        }
    }
}

impl App {
    /// A file operation is over: its sound, when the settings name one.
    pub fn job_sound(&self, job: &fsops::Job) {
        let secs = job.t0.map_or(0.0, |t| t.elapsed().as_secs_f32());
        self.end_sound(job.what, !job.errors.is_empty(), secs);
    }

    /// The sound at the end of an operation of kind `what` that took `secs`.
    pub fn end_sound(&self, what: u8, failed: bool, secs: f32) {
        if let Some(f) = sound_for(&self.set, what, failed, secs).filter(|_| self.shot.is_none()) {
            play(f);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sounds_wait_for_long_operations() {
        let mut set = conf::Settings::default();
        set.set_free("sound.0", "copy.wav");
        set.set_free("sound.5", "oops.wav");
        assert_eq!(sound_for(&set, 0, false, 0.1), Some("copy.wav".into()));
        assert_eq!(sound_for(&set, 2, false, 99.0), None);
        assert_eq!(sound_for(&set, 2, true, 0.0), Some("oops.wav".into()));
        set.set("diverses.nur_bei_langen", "1");
        assert_eq!((sound_for(&set, 0, false, 9.0), sound_for(&set, 0, false, 11.0)), (None, Some("copy.wav".into())));
    }
}
