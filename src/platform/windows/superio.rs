//! Fan speeds from the board's Super I/O chip through PawnIO's LpcIO module (not in the original; added at the
//! user's request). Supported chip: Nuvoton NCT6776F/D, with every register fact taken from Nuvoton's datasheet
//! ("NCT6776F / NCT6776D", version 1.2, July 2011): sections 7.1 (configuration mode), 9 (hardware monitor ports and
//! banks), 8.7.1-8.7.2 (fan counts) and the global control registers (chip ID).
//!
//! Reads only. The only writes are the ones the datasheet prescribes for reading: entering and leaving the
//! configuration mode, selecting the hardware monitor's logical device, and the monitor's index and bank registers
//! (the bank is set back to its power-on value afterwards). Every access happens while holding the shared ISA bus
//! lock, so HWiNFO and other monitors never see half of one of our sequences.

use super::isa_lock::IsaBusLock;
use super::pawnio::{Session, err, module_blob};
use crate::error::Result;
use std::ffi::CStr;
use std::path::PathBuf;
use std::time::Duration;

/// Configuration mode: two writes of 0x87 to the index port enter it, 0xAA leaves it (datasheet 7.1).
const ENTER: u8 = 0x87;
const EXIT: u8 = 0xAA;
/// Configuration registers: logical device number, chip ID (high, low), activation, base address (high, low).
const CR_LDN: u8 = 0x07;
const CR_CHIP_ID: u8 = 0x20;
const CR_ACTIVE: u8 = 0x30;
const CR_BASE: u8 = 0x60;
/// Logical device B: hardware monitor.
const LDN_HWM: u8 = 0x0B;
/// The monitor's index and data ports sit at base + 5 and base + 6 (datasheet 9).
const INDEX_OFFSET: u16 = 5;
const DATA_OFFSET: u16 = 6;
/// Bank select register (any bank): power-on value 0x80 = bank 0 with high-byte access set (datasheet 9.27).
const BANK_SELECT: u8 = 0x4E;
const BANK_DEFAULT: u8 = 0x80;
const FAN_BANK: u8 = 6;
/// The two places a Super I/O chip answers, as LpcIO numbers them: slot 0 = port 0x2E, slot 1 = port 0x4E.
const SLOTS: [(u64, u16); 2] = [(0, 0x2E), (1, 0x4E)];
/// Fan inputs in bank 6: datasheet name and the index of the count's high byte (bits 12:5); the low byte (bits 4:0)
/// follows (datasheet 8.7.1).
const FAN_INPUTS: [(&str, u8); 5] = [
    ("SYSFANIN", 0x30),
    ("CPUFANIN", 0x32),
    ("AUXFANIN0", 0x34),
    ("AUXFANIN1", 0x36),
    ("AUXFANIN2", 0x38),
];
/// A count this high means no pulses: the fan stands still or is not connected.
const COUNT_STOPPED: u16 = 0x1FFF;
/// RPM = 1.35e6 / count (datasheet 8.7.2).
const RPM_PER_COUNT: f32 = 1_350_000.0;
/// Faster than this is a misread, not a fan.
const MAX_RPM: f32 = 30_000.0;
/// How long a reading waits for another monitor to finish with the bus.
const LOCK_WAIT: Duration = Duration::from_millis(100);

/// The NCT6776F family: chip ID 0xC3 0x3X, where X is the silicon version.
fn is_nct6776(id_high: u8, id_low: u8) -> bool {
    id_high == 0xC3 && id_low & 0xF0 == 0x30
}

/// A hardware monitor base LpcIO can open as an 8-port window.
fn valid_base(base: u16) -> bool {
    base >= 0x100 && base & 7 == 0 && base <= 0xFFF0
}

/// The 13-bit count from its two registers.
fn count(high: u8, low: u8) -> u16 {
    (u16::from(high) << 5) | u16::from(low & 0x1F)
}

/// RPM from a count: 0 for a stopped fan, `None` for a reading no fan can produce.
fn rpm(count: u16) -> Option<f32> {
    match count {
        0 => None,
        c if c >= COUNT_STOPPED => Some(0.0),
        c => Some(RPM_PER_COUNT / f32::from(c)).filter(|&r| r <= MAX_RPM),
    }
}

/// What each input is called. CPUFANIN is the CPU fan header on every board; boards known to wire more CPU fans
/// get their own names. Labels containing "CPU" are the ones the HUD shows.
fn labels(board: &str) -> [&'static str; 5] {
    BOARDS
        .iter()
        .find(|(name, _)| *name == board.trim())
        .map_or(DEFAULT_LABELS, |&(_, labels)| labels)
}

/// Input names on a board nobody has mapped yet.
const DEFAULT_LABELS: [&str; 5] = ["SYSFANIN", "CPU", "AUXFANIN0", "AUXFANIN1", "AUXFANIN2"];

/// Boards whose headers have been matched to the inputs by comparing live readings with HWiNFO's on that board.
/// ASUS SABERTOOTH X79 (2026-11-11): SYSFANIN 1137 / HWiNFO "Chassis1" 1131, CPUFANIN 2948 / "CPU" 2928, AUXFANIN0
/// 2195 / "CPU OPT" 2191, AUXFANIN1 4963 / "Assistant" 4963 rpm (the TUF assistant fan header). AUXFANIN2 is unconnected.
const BOARDS: [(&str, [&str; 5]); 1] = [(
    "SABERTOOTH X79",
    ["Chassis1", "CPU", "CPU OPT", "Assistant", "AUXFANIN2"],
)];

/// The motherboard's product name as the firmware reports it, e.g. "SABERTOOTH X79".
fn board_name() -> String {
    super::pawnio::hklm_string(
        windows::core::w!(r"HARDWARE\DESCRIPTION\System\BIOS"),
        windows::core::w!("BaseBoardProduct"),
    )
    .map(|name| name.to_string_lossy().into_owned())
    .unwrap_or_default()
}

/// LpcIO's calls. Every one must run while the ISA bus lock is held.
#[derive(Debug)]
struct LpcIo {
    session: Session,
    index_port: u16,
}

impl LpcIo {
    fn call(&self, name: &CStr, input: &[u64]) -> Result<()> {
        self.session.execute(name, input, &mut []).map(|_| ())
    }

    fn call_byte(&self, name: &CStr, input: u64) -> Result<u8> {
        let mut out = [0u64; 1];
        match self.session.execute(name, &[input], &mut out)? {
            0 => Err(err(format!("{}: no value returned", name.to_string_lossy()))),
            _ => Ok((out[0] & 0xFF) as u8),
        }
    }

    fn select_slot(&mut self, slot: u64, port: u16) -> Result<()> {
        self.call(c"ioctl_select_slot", &[slot])?;
        self.index_port = port;
        Ok(())
    }

    fn outb(&self, port: u16, value: u8) -> Result<()> {
        self.call(c"ioctl_pio_outb", &[u64::from(port), u64::from(value)])
    }

    fn inb(&self, port: u16) -> Result<u8> {
        self.call_byte(c"ioctl_pio_inb", u64::from(port))
    }

    fn config_read(&self, reg: u8) -> Result<u8> {
        self.call_byte(c"ioctl_superio_inb", u64::from(reg))
    }

    fn config_write(&self, reg: u8, value: u8) -> Result<()> {
        self.call(c"ioctl_superio_outb", &[u64::from(reg), u64::from(value)])
    }

    /// Runs `f` in configuration mode and always leaves it again.
    fn in_config<T>(&self, f: impl FnOnce(&Self) -> Result<T>) -> Result<T> {
        self.outb(self.index_port, ENTER)?;
        self.outb(self.index_port, ENTER)?;
        let result = f(self);
        let exit = self.outb(self.index_port, EXIT);
        let value = result?;
        exit?;
        Ok(value)
    }
}

/// The NCT6776F's fan inputs, read through PawnIO.
#[derive(Debug)]
pub struct Nct6776Fans {
    io: LpcIo,
    lock: IsaBusLock,
    index_port: u16,
    data_port: u16,
    labels: [&'static str; 5],
    /// The last good reading, shown again when the bus is busy for a moment.
    last: Vec<(&'static str, f32)>,
}

impl Nct6776Fans {
    /// Finds an NCT6776F and its hardware monitor. `Ok(None)` when there is none (no point asking again); `Err`
    /// for anything that may change (PawnIO, the module file, a busy bus).
    pub fn open(roots: &[PathBuf]) -> Result<Option<Self>> {
        let lock = IsaBusLock::open()?;
        let session = Session::open(&module_blob(roots, "LpcIO.bin")?)?;
        let mut io = LpcIo {
            session,
            index_port: 0,
        };
        for (slot, port) in SLOTS {
            io.select_slot(slot, port)?;
            let guard = lock.lock(LOCK_WAIT).ok_or_else(|| err("ISA bus busy"))?;
            let found = io.in_config(|io| {
                if !is_nct6776(io.config_read(CR_CHIP_ID)?, io.config_read(CR_CHIP_ID + 1)?) {
                    return Ok(None);
                }
                io.config_write(CR_LDN, LDN_HWM)?;
                let active = io.config_read(CR_ACTIVE)? & 1 == 1;
                let base =
                    (u16::from(io.config_read(CR_BASE)?) << 8) | u16::from(io.config_read(CR_BASE + 1)?);
                // LpcIO opens the ports of every base it finds; it must run in configuration mode.
                io.call(c"ioctl_find_bars", &[])?;
                Ok(Some((active, base)))
            })?;
            drop(guard);
            match found {
                None => continue,
                Some((true, base)) if valid_base(base) => {
                    return Ok(Some(Self {
                        io,
                        lock,
                        index_port: base + INDEX_OFFSET,
                        data_port: base + DATA_OFFSET,
                        labels: labels(&board_name()),
                        last: Vec::new(),
                    }));
                }
                // The chip is there but its monitor is off or misplaced: nothing to read on this machine.
                Some(_) => return Ok(None),
            }
        }
        Ok(None)
    }

    /// One reading per connected input, as (label, RPM); stopped fans are 0. When another monitor holds the bus
    /// longer than a moment, the previous reading is returned.
    pub fn read(&mut self) -> Result<Vec<(&'static str, f32)>> {
        let Some(_guard) = self.lock.lock(LOCK_WAIT) else {
            return Ok(self.last.clone());
        };
        let io = &self.io;
        let (index, data) = (self.index_port, self.data_port);
        let reg = |at: u8| -> Result<u8> {
            io.outb(index, at)?;
            io.inb(data)
        };
        io.outb(index, BANK_SELECT)?;
        io.outb(data, BANK_DEFAULT | FAN_BANK)?;
        // High byte first, as the datasheet asks (8.7.2).
        let counts: Result<Vec<u16>> = FAN_INPUTS
            .iter()
            .map(|&(_, high)| Ok(count(reg(high)?, reg(high + 1)?)))
            .collect();
        // Back to the power-on bank whatever happened, so firmware that assumes bank 0 is not surprised.
        let restored = io
            .outb(index, BANK_SELECT)
            .and_then(|()| io.outb(data, BANK_DEFAULT));
        let counts = counts?;
        restored?;
        self.last = self
            .labels
            .iter()
            .zip(counts)
            .filter_map(|(&label, c)| rpm(c).map(|r| (label, r)))
            .collect();
        Ok(self.last.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_nct6776_family_is_recognised() {
        assert!(is_nct6776(0xC3, 0x33));
        assert!(is_nct6776(0xC3, 0x31));
        assert!(!is_nct6776(0xC5, 0x62), "NCT6779D");
        assert!(!is_nct6776(0xB4, 0x70), "NCT6775F");
        assert!(!is_nct6776(0xFF, 0xFF), "nothing at the port");
        assert!(!is_nct6776(0x00, 0x00));
    }

    #[test]
    fn bases_must_be_aligned_windows_above_the_legacy_ports() {
        assert!(valid_base(0x290));
        assert!(valid_base(0xA00));
        assert!(!valid_base(0));
        assert!(!valid_base(0x0F8), "below 0x100");
        assert!(!valid_base(0x295), "not 8-aligned");
        assert!(!valid_base(0xFFF8), "base + 6 would leave the port space");
        assert!(!valid_base(0xFFFF));
    }

    #[test]
    fn counts_join_bits_12_to_5_and_4_to_0() {
        assert_eq!(count(0, 0), 0);
        assert_eq!(count(0xFF, 0x1F), 0x1FFF);
        assert_eq!(count(0x0E, 0x0D), 0x1CD);
        assert_eq!(count(0x01, 0xE0), 0x20, "bits 7:5 of the low byte are ignored");
    }

    #[test]
    fn rpm_follows_the_datasheet_formula() {
        assert_eq!(rpm(461).map(f32::round), Some(2928.0));
        assert_eq!(rpm(675), Some(2000.0));
        assert_eq!(rpm(COUNT_STOPPED), Some(0.0), "stopped or unplugged");
        assert_eq!(rpm(0), None);
        assert_eq!(rpm(10), None, "135 000 RPM is a misread");
    }

    #[test]
    fn cpufanin_is_the_cpu_fan_on_any_board() {
        assert_eq!(labels("UNKNOWN BOARD")[1], "CPU");
        assert_eq!(labels("")[1], "CPU");
    }

    #[test]
    fn the_sabertooth_x79_names_its_cpu_opt_header() {
        let names = labels(" SABERTOOTH X79 ");
        assert_eq!(names[1], "CPU");
        assert_eq!(names[2], "CPU OPT");
        assert_eq!(names[0], "Chassis1");
        assert_eq!(names[3], "Assistant");
        assert_eq!(
            labels("SABERTOOTH X79 R2.0")[2],
            "AUXFANIN0",
            "only the exact board"
        );
    }

    #[test]
    #[ignore = r"needs PawnIO, an elevated test process, data\pawnio\LpcIO.bin and an NCT6776F; touches the chip"]
    fn reads_the_fans() {
        println!("board {:?}", board_name());
        let mut fans = Nct6776Fans::open(&crate::theme::frames::data_roots())
            .unwrap()
            .unwrap();
        println!(
            "index port {:#x}, data port {:#x}",
            fans.index_port, fans.data_port
        );
        for (label, r) in fans.read().unwrap() {
            println!("{label}: {r:.0} rpm");
        }
    }
}
