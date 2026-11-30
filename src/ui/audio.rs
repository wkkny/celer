//! Voice notes and audio files, played inline with AVFoundation's
//! `AVAudioPlayer`.
//!
//! WhatsApp voice notes are Ogg/Opus. `AVAudioPlayer` can read but not play
//! that container, so `playable` converts it once to AAC (`.m4a`, next to
//! the original) with the system's `afconvert`. Where even that fails
//! (older macOS), the caller opens the file in another app instead.

use std::path::{Path, PathBuf};
use std::process::Command;

use objc2::AllocAnyThread;
use objc2::rc::Retained;
use objc2_avf_audio::AVAudioPlayer;
use objc2_foundation::{NSString, NSURL};

/// A file `AudioPlayer` can play: `path` itself, or a cached `.m4a`
/// conversion of an Ogg/Opus voice note. Blocking: run it off the UI thread.
pub fn playable(path: &Path) -> Option<PathBuf> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
    if !matches!(ext.as_str(), "ogg" | "oga" | "opus") {
        return Some(path.to_path_buf());
    }
    let converted = path.with_extension("m4a");
    if converted.exists() {
        return Some(converted);
    }
    // Into a temporary name first, so a half-written file is never reused.
    let partial = path.with_extension("m4a.partial");
    let ok = Command::new("/usr/bin/afconvert")
        .args(["-f", "m4af", "-d", "aac"])
        .arg(path)
        .arg(&partial)
        .status()
        .is_ok_and(|s| s.success());
    if ok && std::fs::rename(&partial, &converted).is_ok() {
        Some(converted)
    } else {
        let _ = std::fs::remove_file(&partial);
        None
    }
}

pub struct AudioPlayer {
    player: Retained<AVAudioPlayer>,
}

impl AudioPlayer {
    /// Loads `path` and starts playing it at `speed` (AVAudioPlayer `rate`).
    /// `enableRate` must be set before `prepareToPlay` for the rate to stick.
    pub fn play(path: &Path, speed: f32) -> Option<Self> {
        unsafe {
            let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
            let player = AVAudioPlayer::initWithContentsOfURL_error(AVAudioPlayer::alloc(), &url).ok()?;
            player.setEnableRate(true);
            player.setRate(speed);
            player.prepareToPlay();
            player.play().then_some(Self { player })
        }
    }

    pub fn is_playing(&self) -> bool {
        unsafe { self.player.isPlaying() }
    }

    pub fn toggle(&self) {
        unsafe {
            if self.player.isPlaying() {
                self.player.pause();
            } else {
                self.player.play();
            }
        }
    }

    /// Seconds in, and total seconds.
    pub fn position(&self) -> (f64, f64) {
        unsafe { (self.player.currentTime(), self.player.duration()) }
    }

    /// 0..=1 through the clip.
    pub fn progress(&self) -> f32 {
        let (at, total) = self.position();
        if total > 0. { (at / total).clamp(0., 1.) as f32 } else { 0. }
    }

    /// Jump to `fraction` (0..=1) of the clip's duration.
    pub fn seek(&self, fraction: f32) {
        unsafe {
            let total = self.player.duration();
            self.player.setCurrentTime(total * f64::from(fraction.clamp(0., 1.)));
        }
    }

    /// Change playback rate (requires `enableRate`, set in [`play`](Self::play)).
    pub fn set_speed(&self, speed: f32) {
        unsafe { self.player.setRate(speed) }
    }

    pub fn stop(&self) {
        unsafe { self.player.stop() }
    }
}

impl Drop for AudioPlayer {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_avplayer_plays_are_used_as_they_are() {
        for name in ["note.m4a", "song.mp3", "clip.aac"] {
            assert_eq!(playable(Path::new(name)), Some(PathBuf::from(name)));
        }
    }

    #[test]
    fn a_converted_voice_note_is_reused() {
        let dir = tempfile::tempdir().unwrap();
        let ogg = dir.path().join("voice.ogg");
        std::fs::write(&ogg, b"not really ogg").unwrap();
        std::fs::write(dir.path().join("voice.m4a"), b"already converted").unwrap();
        assert_eq!(playable(&ogg), Some(dir.path().join("voice.m4a")));
    }
}
