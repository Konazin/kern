//! The sound of the opening. The player of the system does the work, so no library of sound comes along.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Child;

/// 32 kHz, two channels, 4 bits for each part (IMA ADPCM, without a header).
const SOUND: &[u8] = include_bytes!("../ui/opening.sound");
const RATE: u32 = 32_000;

/// A sound that plays until its end, or until this is dropped.
pub struct Sound {
    #[cfg_attr(windows, allow(dead_code))]
    player: Option<Child>,
    file: PathBuf,
}

impl Sound {
    /// Without a player there is no sound, and nothing else changes.
    pub fn play(data: &Path) -> Option<Self> {
        let file = data.join("opening.wav");
        fs::write(&file, wave()).ok()?;
        let player = start(&file);
        Some(Self { player, file })
    }
}

impl Drop for Sound {
    fn drop(&mut self) {
        #[cfg(windows)]
        quiet();
        if let Some(player) = &mut self.player {
            let _ = player.kill();
            let _ = player.wait();
        }
        let _ = fs::remove_file(&self.file);
    }
}

#[cfg(not(windows))]
fn start(file: &Path) -> Option<Child> {
    use std::process::{Command, Stdio};
    let run = |player: &&str| {
        let mut command = Command::new(player);
        command.arg(file).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        command.spawn().ok()
    };
    ["pw-play", "paplay", "aplay"].iter().find_map(run)
}

#[cfg(windows)]
#[link(name = "winmm")]
unsafe extern "system" {
    fn PlaySoundW(sound: *const u16, module: *const core::ffi::c_void, flags: u32) -> i32;
}

#[cfg(windows)]
fn start(file: &Path) -> Option<Child> {
    use std::os::windows::ffi::OsStrExt;
    // It is a file, plays while the program goes on, and an error makes no noise.
    const FLAGS: u32 = 0x2_0000 | 0x1 | 0x2;
    let name: Vec<u16> = file.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: the name ends in zero and is only read during the call.
    unsafe { PlaySoundW(name.as_ptr(), std::ptr::null(), FLAGS) };
    None
}

#[cfg(windows)]
fn quiet() {
    // SAFETY: with no name, it only stops what was playing.
    unsafe { PlaySoundW(std::ptr::null(), std::ptr::null(), 0) };
}

/// A WAV file with the whole sound.
fn wave() -> Vec<u8> {
    let size = SOUND.len() as u32 * 4;
    let mut out = Vec::with_capacity(size as usize + 44);
    out.extend(b"RIFF");
    out.extend((size + 36).to_le_bytes());
    out.extend(b"WAVEfmt \x10\0\0\0\x01\0\x02\0");
    out.extend(RATE.to_le_bytes());
    out.extend((RATE * 4).to_le_bytes());
    out.extend(b"\x04\0\x10\0data");
    out.extend(size.to_le_bytes());
    let mut sides = [Side::default(), Side::default()];
    for both in SOUND {
        for (side, code) in sides.iter_mut().zip([both & 15, both >> 4]) {
            out.extend(side.next(code).to_le_bytes());
        }
    }
    out
}

#[derive(Default)]
struct Side {
    value: i32,
    step: i32,
}

impl Side {
    /// Each code says how far the sound goes from where it was, in steps that grow and shrink.
    fn next(&mut self, code: u8) -> i16 {
        let step = step(self.step);
        let mut far = step >> 3;
        for (bit, part) in [(4, step), (2, step >> 1), (1, step >> 2)] {
            if code & bit != 0 {
                far += part;
            }
        }
        let far = if code & 8 != 0 { -far } else { far };
        self.value = (self.value + far).clamp(i16::MIN.into(), i16::MAX.into());
        self.step = (self.step + [-1, -1, -1, -1, 2, 4, 6, 8][usize::from(code & 7)]).clamp(0, 88);
        self.value as i16
    }
}

#[rustfmt::skip]
fn step(at: i32) -> i32 {
    const STEPS: [i32; 89] = [
        7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66, 73, 80, 88, 97, 107,
        118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449, 494, 544, 598, 658, 724, 796, 876, 963,
        1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272, 2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894,
        6484, 7132, 7845, 8630, 9493, 10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794,
        32767,
    ];
    STEPS[at as usize]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sound_is_whole() {
        let wave = wave();
        assert_eq!(wave.len(), 44 + SOUND.len() * 4);
        let loud = |from: f32, to: f32| {
            let at = |seconds: f32| 44 + (seconds * RATE as f32) as usize * 4;
            let samples = wave[at(from)..at(to)].as_chunks::<2>().0;
            samples.iter().map(|sample| i32::from(i16::from_le_bytes(*sample)).abs()).max().unwrap()
        };
        assert!(loud(0.05, 0.3) < 700, "nothing before the first key");
        assert!(loud(3.78, 4.0) > 12_000, "the explosion");
        assert!(loud(6.3, 6.4) < 3000, "it goes away at the end");
    }
}
