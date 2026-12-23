//! 3DO XBUS/CLIO address and packet rules.
//!
//! Device-specific knowledge lives here so the event model and the diff stay
//! generic. Addresses are offsets from the CLIO base (`0x0340_0000`) used by
//! the 3DO ARM memory map.
//!
//! - `0x28`  CSTAT (soft reset / clear-DIPIR request bits)
//! - `0x410` DIPIR1, `0x414` DIPIR2 (CURRENT = `0x8000`, BEFORE_RESET = `0x4000`)
//! - `0x500..0x540` XBUS select
//! - `0x540..0x580` XBUS poll
//! - `0x580..0x5C0` XBUS command FIFO (one command byte per write)
//! - `0x5C0..0x600` XBUS data FIFO

use super::event::{MmioAccess, MmioEvent, Msf, XbusCmdEvent};

/// Base of the 3DO CLIO/XBUS register window.
pub const XBUS_BASE: u32 = 0x0340_0000;
/// End (exclusive) of the CLIO register window used for domain filtering.
pub const XBUS_MMIO_END: u32 = XBUS_BASE + 0x1000;

/// CLIO CSTAT register.
pub const CSTAT_ADDR: u32 = XBUS_BASE + 0x28;
/// DIPIR1 latch.
pub const DIPIR1_ADDR: u32 = XBUS_BASE + 0x410;
/// DIPIR2 latch.
pub const DIPIR2_ADDR: u32 = XBUS_BASE + 0x414;
/// First address of the XBUS command FIFO.
pub const FIFO_CMD_START: u32 = XBUS_BASE + 0x580;
/// End (exclusive) of the XBUS command FIFO.
pub const FIFO_CMD_END: u32 = XBUS_BASE + 0x5C0;
/// First address of the XBUS data FIFO.
pub const FIFO_DATA_START: u32 = XBUS_BASE + 0x5C0;
/// End (exclusive) of the XBUS data FIFO.
pub const FIFO_DATA_END: u32 = XBUS_BASE + 0x600;

/// DIPIR bit: media access is current (the device owns the bus).
pub const DIPIR_CURRENT: u32 = 0x8000;

const CSTAT_SOFT_RESET: u32 = 0x10;
const CSTAT_CLEAR_DIPIR: u32 = 0x20;

/// Which DIPIR latch an MMIO address names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DipirRegister {
    Dipir1,
    Dipir2,
}

/// Classify a DIPIR register address.
pub fn dipir_register(addr: u32) -> Option<DipirRegister> {
    match addr {
        DIPIR1_ADDR => Some(DipirRegister::Dipir1),
        DIPIR2_ADDR => Some(DipirRegister::Dipir2),
        _ => None,
    }
}

/// True when an address belongs to the CLIO/XBUS MMIO window.
pub fn is_xbus_mmio(addr: u32) -> bool {
    (XBUS_BASE..XBUS_MMIO_END).contains(&addr)
}

/// True for a write that feeds one byte into the XBUS command FIFO.
pub fn is_fifo_command_write(event: &MmioEvent) -> bool {
    event.access == MmioAccess::Write && (FIFO_CMD_START..FIFO_CMD_END).contains(&event.addr)
}

/// True when an address belongs to the XBUS command FIFO.
pub fn is_fifo_command(addr: u32) -> bool {
    (FIFO_CMD_START..FIFO_CMD_END).contains(&addr)
}

/// True when an address belongs to the XBUS data FIFO.
pub fn is_fifo_data(addr: u32) -> bool {
    (FIFO_DATA_START..FIFO_DATA_END).contains(&addr)
}

/// True when an address is any XBUS FIFO byte port.
pub fn is_fifo(addr: u32) -> bool {
    is_fifo_command(addr) || is_fifo_data(addr)
}

/// A decoded CLIO/XBUS MMIO location.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MmioRegion {
    /// Device that owns the register (`clio`).
    pub device: &'static str,
    /// Register or FIFO name inside the device.
    pub register: &'static str,
}

/// Decode a CLIO/XBUS MMIO address into a device and register name.
///
/// This is descriptive only: the diff aligns MMIO by address, and the decoded
/// name is rendered for humans. Addresses outside the CLIO window return
/// `None` rather than being guessed.
pub fn decode_mmio(addr: u32) -> Option<MmioRegion> {
    if !is_xbus_mmio(addr) {
        return None;
    }
    let register = match addr {
        CSTAT_ADDR => "cstat",
        DIPIR1_ADDR => "dipir1",
        DIPIR2_ADDR => "dipir2",
        addr if is_fifo_command(addr) => "xbus_cmd_fifo",
        addr if is_fifo_data(addr) => "xbus_data_fifo",
        addr if (XBUS_BASE + 0x500..XBUS_BASE + 0x540).contains(&addr) => "xbus_select",
        addr if (XBUS_BASE + 0x540..XBUS_BASE + 0x580).contains(&addr) => "xbus_poll",
        _ => "reserved",
    };
    Some(MmioRegion {
        device: "clio",
        register,
    })
}

/// The command byte carried by a FIFO write. The FIFO consumes the low byte
/// of the written word (ARM `str` writes a 32-bit register; the hardware
/// latches `value & 0xff`).
pub fn fifo_command_byte(value: u32) -> u8 {
    value as u8
}

/// True when a DIPIR value has the CURRENT bit set.
pub fn dipir_current(value: u32) -> bool {
    value & DIPIR_CURRENT != 0
}

/// Decode a 7-byte XBUS command packet.
///
/// The layout is generic XBUS media-command framing: opcode, MSF, then a
/// 24-bit big-endian sector count in bytes 4..6. Callers that need a
/// different field interpretation can read `bytes` directly.
pub fn decode_command(bytes: [u8; 7], pc: Option<u32>) -> XbusCmdEvent {
    XbusCmdEvent {
        opcode: bytes[0],
        msf: Msf {
            minute: bytes[1],
            second: bytes[2],
            frame: bytes[3],
        },
        sector_count: u32::from_be_bytes([0, bytes[4], bytes[5], bytes[6]]),
        bytes,
        pc,
    }
}

/// Map a CSTAT write to a reset kind when it requests a CLIO reset.
///
/// `0x30` is soft reset plus clear-DIPIR, the sequence the boot ROM uses to
/// release a DIPIR-protected FIFO access.
pub fn reset_kind_from_cstat(value: u32) -> Option<&'static str> {
    let bits = value & (CSTAT_SOFT_RESET | CSTAT_CLEAR_DIPIR);
    if bits == CSTAT_SOFT_RESET | CSTAT_CLEAR_DIPIR {
        Some("clio_soft_reset_clear_dipir")
    } else if bits == CSTAT_CLEAR_DIPIR {
        Some("clio_clear_dipir")
    } else if bits == CSTAT_SOFT_RESET {
        Some("clio_soft_reset")
    } else {
        None
    }
}
