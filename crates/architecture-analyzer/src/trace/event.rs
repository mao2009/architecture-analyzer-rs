//! Normalized trace event model shared by every emulator front end.
//!
//! One JSON object per line (JSONL). The `type` field is the discriminator;
//! emulator-specific fields (cycle counts, timestamps, log levels, ...) are
//! simply not part of the model and are ignored on input. See
//! `docs/trace-diff.md` for the schema and examples.

use serde::{Deserialize, Serialize};

/// A single normalized trace event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TraceEvent {
    /// ARM execution state at a point of interest.
    Arm(ArmEvent),
    /// One memory-mapped I/O access.
    Mmio(MmioEvent),
    /// One complete 7-byte XBUS command packet.
    XbusCmd(XbusCmdEvent),
    /// One XBUS status or data reply.
    XbusReply(XbusReplyEvent),
    /// CLIO device interrupt pending latches.
    Dipir(DipirEvent),
    /// A reset, warm-reset, or resume transition.
    Reset(ResetEvent),
    /// An ARM exception (data abort, prefetch abort, IRQ, ...).
    Exception(ExceptionEvent),
    /// A non-deterministic event (timing, PRNG, host I/O, ...).
    ///
    /// These carry no emulated-machine meaning, so the diff ignores them.
    /// `class` is an open vocabulary: a front end labels the source
    /// (`timing`, `prng`, `host_io`, ...) and the analyzer never compares it.
    Noise(NoiseEvent),
}

impl TraceEvent {
    /// Stable event type name used in reports.
    pub fn kind(&self) -> &'static str {
        match self {
            TraceEvent::Arm(_) => "arm",
            TraceEvent::Mmio(_) => "mmio",
            TraceEvent::XbusCmd(_) => "xbus_cmd",
            TraceEvent::XbusReply(_) => "xbus_reply",
            TraceEvent::Dipir(_) => "dipir",
            TraceEvent::Reset(_) => "reset",
            TraceEvent::Exception(_) => "exception",
            TraceEvent::Noise(_) => "noise",
        }
    }

    /// True when the event is non-deterministic and must never be compared.
    pub fn is_nondeterministic(&self) -> bool {
        matches!(self, TraceEvent::Noise(_))
    }
}

/// ARM register state. `mode` is the textual or numeric ARM mode recorded by
/// the front end (`svc`, `irq`, `abt`, ...); it is kept as a string so a new
/// mode never makes an existing trace unreadable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArmEvent {
    pub pc: u32,
    pub lr: u32,
    pub cpsr: u32,
    pub mode: String,
}

/// One MMIO access. `width` is the access width in bytes (1, 2, or 4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MmioEvent {
    pub addr: u32,
    pub value: u32,
    pub width: u8,
    pub access: MmioAccess,
    pub pc: u32,
}

/// MMIO direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MmioAccess {
    Read,
    Write,
}

impl MmioAccess {
    pub fn as_str(self) -> &'static str {
        match self {
            MmioAccess::Read => "read",
            MmioAccess::Write => "write",
        }
    }
}

/// Minute/second/frame position carried by XBUS media commands.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Msf {
    pub minute: u8,
    pub second: u8,
    pub frame: u8,
}

/// A complete XBUS command packet.
///
/// `opcode`, `msf`, and `sector_count` are derived from `bytes` during
/// normalization: opcode = byte 0, MSF = bytes 1..3, sector count = bytes
/// 4..6 big-endian. `bytes` remains the source of truth and is kept so a
/// front end can round-trip an unknown command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct XbusCmdEvent {
    #[serde(default)]
    pub opcode: u8,
    #[serde(default)]
    pub msf: Msf,
    #[serde(default)]
    pub sector_count: u32,
    pub bytes: [u8; 7],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pc: Option<u32>,
}

/// An XBUS status or data reply. `bytes` is variable length because status
/// replies and media data blocks have different shapes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct XbusReplyEvent {
    pub bytes: Vec<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pc: Option<u32>,
}

/// DIPIR1/DIPIR2 latch values. These are state, not actions: the diff folds
/// repeated values and attaches the current state to the next action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DipirEvent {
    pub dipir1: u32,
    pub dipir2: u32,
}

/// A reset/resume transition. `kind` is an open string so front ends can use
/// their own vocabulary (`power_on`, `warm`, `resume`, `clio_clear_dipir`, ...).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResetEvent {
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pc: Option<u32>,
}

/// An ARM exception. `fault_pc` is the PC that faulted (for a data abort, the
/// address of the trapping load/store, not the handler entry).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExceptionEvent {
    pub kind: String,
    pub fault_pc: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lr: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpsr: Option<u32>,
    /// Saved program status of the faulting context (the handler's SPSR).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spsr: Option<u32>,
}

/// A non-deterministic source event. The payload is intentionally empty: only
/// the fact that the event is noise matters, and `class` is documentation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoiseEvent {
    #[serde(default = "default_noise_class")]
    pub class: String,
}

fn default_noise_class() -> String {
    "nondeterministic".to_string()
}
