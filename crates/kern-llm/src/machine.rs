//! What this computer can hold, and how to open a model on it.

use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::LazyLock;
use std::thread;
use std::time::{Duration, Instant};

use regex::Regex;

use crate::ModelFile;

const GIB: u64 = 1 << 30;
const MIB: u64 = 1 << 20;
/// Working memory of llama.cpp, besides the weights and the context.
const OVERHEAD: u64 = 400 * MIB;
/// Copies of earlier states that `llama-server` keeps in system memory, even when the model is on a card.
const COPIES: u64 = 400 * MIB;
/// Saving less than this does not hold one long conversation.
const LEAST_SAVED: u64 = GIB;
const MOST_SAVED: u64 = 2 * GIB;
/// A context where most work fits without shortening.
const ENOUGH: usize = 16384;
/// Tokens read at a time when part of the model is in system memory. The default is 512, and each batch pays again for
/// taking that part to the card.
const SHARED_BATCH: &str = "1024";
/// Drivers sometimes take long to wake up a second card.
const PATIENCE: Duration = Duration::from_secs(5);

/// A graphics card with memory of its own.
#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    /// How llama.cpp calls it, such as `Vulkan0`.
    pub id: String,
    pub name: String,
    pub memory: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Machine {
    /// 0 when unknown.
    pub ram: u64,
    pub card: Option<Card>,
    /// Whether `llama-server` was found.
    pub server: bool,
}

/// Where a model goes, from the best to the worst.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Place {
    Card,
    /// Part on the card, the rest in system memory.
    Split,
    Memory,
    /// It opens, but leaves little for everything else.
    Tight,
    TooBig,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub place: Place,
    pub context: usize,
    pub args: Vec<String>,
    /// Keeps the context at 8 bits instead of 16: half the memory, for almost the same answers.
    pub compact: bool,
    /// Megabytes of system memory to keep other conversations ready; 0 when there is no room.
    pub saved: u64,
}

impl Machine {
    /// Asks the system and `llama-server`, without opening any model.
    pub fn measure(binary: &Path) -> Self {
        let devices = devices(binary);
        let card = devices.as_deref().and_then(best_card);
        Self { ram: installed_memory().unwrap_or(0), card, server: devices.is_some() }
    }

    /// Memory that a model needs with this much context.
    pub fn needed(size: u64, cache: u64, context: usize) -> u64 {
        size + cache * context as u64 + OVERHEAD
    }

    /// System memory for the model: the system, a browser and an editor stay open next to Kern.
    fn spare(&self) -> u64 {
        self.ram.saturating_sub((self.ram / 4).max(3 * GIB) + COPIES)
    }

    pub fn place(&self, needed: u64) -> Place {
        let spare = self.spare();
        // The screen and other programs also live on the card, and running out there stops the model.
        let card = self.card.as_ref().map_or(0, |card| card.memory / 100 * 85);
        match needed {
            _ if card > 0 && needed <= card => Place::Card,
            _ if card > 0 && needed <= card + spare => Place::Split,
            _ if needed <= spare => Place::Memory,
            // A system that does not tell its memory gets the benefit of the doubt.
            _ if self.ram == 0 || needed <= card + self.ram.saturating_sub(3 * GIB / 2 + COPIES) => Place::Tight,
            _ => Place::TooBig,
        }
    }

    /// The longest context that does not push the model to a worse place.
    pub fn plan(&self, model: &ModelFile) -> Plan {
        // Without a card, reading a long context takes minutes.
        let sizes: &[usize] =
            if self.card.is_some() { &[4096, 8192, 12288, 16384, 24576, 32768] } else { &[4096, 8192] };
        let place = |context, compact| self.place(Self::memory(model, context, compact));
        let longest = |compact, place_wanted: Place| {
            sizes.iter().copied().rfind(|size| place(*size, compact) == place_wanted && place_wanted < Place::Tight)
        };
        let context = match (longest(false, Place::Card), longest(true, Place::Card)) {
            // Up to here a longer context is worth more than its last bits.
            (plain, Some(compact)) if plain.unwrap_or(0) < ENOUGH => compact.min(ENOUGH),
            (Some(plain), _) => plain,
            _ => longest(false, place(sizes[0], false)).unwrap_or(sizes[0]).min(ENOUGH),
        };
        self.plan_for(model, context)
    }

    /// How to open the model with a context that the person chose.
    pub fn plan_for(&self, model: &ModelFile, context: usize) -> Plan {
        let context = context.min(model.context);
        let plain = self.place(Self::memory(model, context, false));
        let compact = self.card.is_some() && plain != Place::Card;
        let place = self.place(Self::memory(model, context, compact));
        let mut args = Vec::new();
        if let Some(card) = &self.card {
            // Otherwise llama.cpp shares the model with the slow graphics inside the processor.
            args.extend(["--device".into(), card.id.clone()]);
            if place == Place::Card {
                args.extend(["-ngl".into(), "99".into()]);
            } else if place == Place::Split {
                args.extend(["--ubatch-size".into(), SHARED_BATCH.into()]);
            }
        }
        let in_memory = if place == Place::Card { 0 } else { Self::memory(model, context, compact) };
        let saved = match self.spare().saturating_sub(in_memory) / 2 {
            room if room < LEAST_SAVED => 0,
            room => room.min(MOST_SAVED) / MIB,
        };
        Plan { place, context, args, compact, saved }
    }

    fn memory(model: &ModelFile, context: usize, compact: bool) -> u64 {
        // 8 bits and the scale of each block, against 16 bits.
        let cache = if compact { model.cache * 17 / 32 } else { model.cache };
        Self::needed(model.size, cache, context)
    }
}

/// `None` when the program does not exist or does not answer.
fn devices(binary: &Path) -> Option<String> {
    let mut child = Command::new(binary)
        .arg("--list-devices")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let started = Instant::now();
    while child.try_wait().ok()?.is_none() {
        if started.elapsed() > PATIENCE {
            let _ = child.kill();
            let _ = child.wait();
            return Some(String::new()); // it exists, but the cards stay unknown
        }
        thread::sleep(Duration::from_millis(20));
    }
    let output = child.wait_with_output().ok()?;
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// The card with the most memory, leaving out graphics that borrow the system's.
fn best_card(devices: &str) -> Option<Card> {
    static DEVICE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?m)^\s*(\w+): (.+) \((\d+) MiB, \d+ MiB free\)\s*$").unwrap());
    static BORROWS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)radeon.*graphics|intel|apple|llvmpipe|adreno|mali").unwrap());
    static INTEL_CARD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)arc\W.*\b[ab]\d{2,3}\b").unwrap());
    DEVICE
        .captures_iter(devices)
        .filter(|found| !BORROWS.is_match(&found[2]) || INTEL_CARD.is_match(&found[2]))
        .filter_map(|found| {
            // Drivers add their own name in parentheses.
            let name = found[2].split(" (RADV").next().unwrap_or(&found[2]).to_string();
            Some(Card { id: found[1].into(), name, memory: found[3].parse::<u64>().ok()? * MIB })
        })
        .max_by_key(|card| card.memory)
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn installed_memory() -> Option<u64> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    let line = text.lines().find_map(|line| line.strip_prefix("MemTotal:"))?;
    Some(line.trim().strip_suffix("kB")?.trim().parse::<u64>().ok()? * 1024)
}

#[cfg(windows)]
fn installed_memory() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut status = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    // SAFETY: the structure is ours and says its own size, as the function requires.
    (unsafe { GlobalMemoryStatusEx(&mut status) } != 0).then_some(status.ullTotalPhys)
}

#[cfg(target_os = "macos")]
fn installed_memory() -> Option<u64> {
    let output = Command::new("/usr/sbin/sysctl").args(["-n", "hw.memsize"]).stdin(Stdio::null()).output().ok()?;
    String::from_utf8_lossy(&output.stdout).trim().parse().ok()
}

#[cfg(not(any(target_os = "linux", target_os = "android", target_os = "macos", windows)))]
fn installed_memory() -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn machine(ram: u64, card: u64) -> Machine {
        let card = (card > 0).then(|| Card { id: "Vulkan0".into(), name: "x".into(), memory: card * GIB });
        Machine { ram: ram * GIB, card, server: true }
    }

    fn model(megabytes: u64) -> ModelFile {
        ModelFile { path: "m.gguf".into(), size: megabytes * MIB, names: String::new(), context: 32768, cache: 32768 }
    }

    #[test]
    fn the_graphics_inside_the_processor_is_not_a_card() {
        let list = "Available devices:\n  Vulkan0: AMD Radeon Graphics (RADV RENOIR) (8191 MiB, 8103 MiB free)\n  \
                    Vulkan1: AMD Radeon RX 5700 (RADV NAVI10) (8176 MiB, 7220 MiB free)\n";
        let card = best_card(list).unwrap();
        assert_eq!((card.id.as_str(), card.name.as_str()), ("Vulkan1", "AMD Radeon RX 5700"));
        for name in
            ["Intel(R) UHD Graphics 620 (KBL GT2)", "AMD Radeon 780M Graphics", "Intel(R) Arc(tm) Graphics (MTL)"]
        {
            assert_eq!(best_card(&format!("  Vulkan0: {name} (7000 MiB, 6000 MiB free)")), None, "{name}");
        }
        assert!(best_card("  CUDA0: NVIDIA GeForce GTX 1650 (4096 MiB, 3900 MiB free)").is_some());
        assert!(best_card("  Vulkan0: Intel(R) Arc(tm) A770 Graphics (DG2) (16000 MiB, 15000 MiB free)").is_some());
    }

    #[test]
    fn each_computer_gets_a_plan_it_can_hold() {
        let plan = |machine: Machine, megabytes| {
            let plan = machine.plan(&model(megabytes));
            (plan.place, plan.context)
        };
        assert_eq!(plan(machine(8, 0), 2600), (Place::Memory, 8192));
        assert_eq!(plan(machine(8, 0), 5000), (Place::Tight, 4096));
        assert_eq!(plan(machine(8, 0), 9000), (Place::TooBig, 4096));
        assert_eq!(plan(machine(16, 8), 2600), (Place::Card, 32768));
        assert_eq!(plan(machine(16, 8), 6400), (Place::Card, 8192));
        assert_eq!(plan(machine(16, 4), 5900), (Place::Split, 16384));
        assert_eq!(plan(machine(0, 0), 2600), (Place::Tight, 4096));
    }

    #[test]
    fn only_a_model_that_fits_is_forced_onto_the_card() {
        assert_eq!(machine(16, 8).plan(&model(2600)).args, ["--device", "Vulkan0", "-ngl", "99"]);
        assert_eq!(machine(16, 4).plan(&model(5900)).args, ["--device", "Vulkan0", "--ubatch-size", "1024"]);
        assert!(machine(16, 0).plan(&model(2600)).args.is_empty());
    }

    #[test]
    fn other_conversations_stay_ready_only_where_there_is_room() {
        assert_eq!(machine(8, 0).plan(&model(2900)).saved, 0);
        assert_eq!(machine(0, 0).plan(&model(2900)).saved, 0);
        assert_eq!(machine(16, 0).plan(&model(2900)).saved, 2048);
        assert_eq!(machine(16, 8).plan(&model(2900)).saved, 2048);
    }

    #[test]
    fn an_8b_on_an_8_gb_card_gets_a_useful_context() {
        // Qwen3 8B: 36 layers, 147 KB of context for each token.
        let model = ModelFile { size: 4910 * MIB, cache: 147_456, context: 262_144, ..model(0) };
        let card = machine(16, 8);
        let plan = card.plan(&model);
        assert_eq!((plan.place, plan.context, plan.compact), (Place::Card, 16384, true));
        let asked = card.plan_for(&model, 32768);
        assert_eq!((asked.place, asked.context), (Place::Split, 32768));
        assert!(!asked.args.contains(&"-ngl".into()));
        assert!(!card.plan_for(&model, 4096).compact);
        assert!(!machine(16, 0).plan(&model).compact);
    }

    #[test]
    fn a_missing_llama_server_is_noticed() {
        assert!(!Machine::measure(Path::new("kern-no-such-program")).server);
    }

    #[test]
    #[cfg(any(target_os = "linux", windows))]
    fn the_system_tells_its_memory() {
        assert!(installed_memory().unwrap() > 256 * MIB);
    }
}
