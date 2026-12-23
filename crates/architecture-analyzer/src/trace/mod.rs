//! Normalized ARM/MMIO/XBUS trace ingestion and semantic cross-trace diff.
//!
//! The pipeline is:
//!
//! 1. Parse JSONL into [`TraceEvent`]s (`parse_jsonl` / `parse_jsonl_file`).
//! 2. Normalize (`normalize`): group seven XBUS FIFO command writes into one
//!    `xbus_cmd`, decode opcode/MSF/sector count, fold repeated DIPIR values,
//!    and turn CLIO CSTAT reset writes into `reset` events.
//! 3. Diff (`diff_events` / `diff_files`): align events by semantic identity,
//!    fold DIPIR/reset into state attached to the next action, and report the
//!    first meaningful divergence.
//!
//! Timing-only fields (`cycle`, `t`, `timestamp`, ...) are not in the event
//! model, so they are ignored on input. See `docs/trace-diff.md`.

pub mod arm;
pub mod diff;
pub mod event;
pub mod xbus;

pub use diff::{diff_events, Divergence, DivergenceKind, FieldDiff, TraceDiffReport, Violation};
pub use event::{
    ArmEvent, DipirEvent, ExceptionEvent, MmioAccess, MmioEvent, Msf, NoiseEvent, ResetEvent,
    TraceEvent, XbusCmdEvent, XbusReplyEvent,
};

use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;

use thiserror::Error;

/// Which slice of a trace a diff should compare.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Domain {
    /// Every event type.
    All,
    /// XBUS/CLIO events plus ARM exceptions and XBUS MMIO.
    #[default]
    Xbus,
    /// ARM state and exceptions.
    Arm,
    /// MMIO and the XBUS events derived from it.
    Mmio,
}

impl Domain {
    pub fn as_str(self) -> &'static str {
        match self {
            Domain::All => "all",
            Domain::Xbus => "xbus",
            Domain::Arm => "arm",
            Domain::Mmio => "mmio",
        }
    }
}

/// Errors reading or parsing a trace.
#[derive(Debug, Error)]
pub enum TraceError {
    #[error("cannot read trace {path}: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("invalid trace JSONL at {path}:{line}: {source}")]
    Json {
        path: String,
        line: usize,
        #[source]
        source: serde_json::Error,
    },
}

fn io_error(path: &Path, source: std::io::Error) -> TraceError {
    TraceError::Io {
        path: path.display().to_string(),
        source,
    }
}

/// Parse JSONL from a string. Blank lines are ignored.
pub fn parse_jsonl(input: &str) -> Result<Vec<TraceEvent>, TraceError> {
    parse_jsonl_named(input, "<input>")
}

/// Parse a JSONL trace file.
pub fn parse_jsonl_file(path: &Path) -> Result<Vec<TraceEvent>, TraceError> {
    let file = File::open(path).map_err(|source| io_error(path, source))?;
    let reader = BufReader::new(file);
    let name = path.display().to_string();
    let mut events = Vec::new();
    for (index, line) in reader.lines().enumerate() {
        let line = line.map_err(|source| io_error(path, source))?;
        if line.trim().is_empty() {
            continue;
        }
        let event = serde_json::from_str(&line).map_err(|source| TraceError::Json {
            path: name.clone(),
            line: index + 1,
            source,
        })?;
        events.push(event);
    }
    Ok(events)
}

fn parse_jsonl_named(input: &str, name: &str) -> Result<Vec<TraceEvent>, TraceError> {
    let mut events = Vec::new();
    for (index, line) in input.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let event = serde_json::from_str(line).map_err(|source| TraceError::Json {
            path: name.to_string(),
            line: index + 1,
            source,
        })?;
        events.push(event);
    }
    Ok(events)
}

/// Load and normalize a trace file.
pub fn load_normalized(path: &Path) -> Result<Vec<TraceEvent>, TraceError> {
    Ok(normalize(parse_jsonl_file(path)?))
}

/// Apply XBUS-aware normalization to a raw event stream.
///
/// - Seven consecutive command-FIFO writes become one [`TraceEvent::XbusCmd`]
///   with decoded fields. An incomplete run is left as its original MMIO
///   events (nothing is silently dropped).
/// - DIPIR register accesses and explicit `dipir` events update the latch
///   values; only a changed pair is emitted.
/// - CSTAT writes carrying a CLIO reset request become [`TraceEvent::Reset`].
/// - Existing `xbus_cmd` events are re-decoded from their bytes.
pub fn normalize(events: Vec<TraceEvent>) -> Vec<TraceEvent> {
    let mut out = Vec::new();
    let mut pending: Vec<MmioEvent> = Vec::new();
    let mut dipir1 = 0u32;
    let mut dipir2 = 0u32;
    let mut last_dipir: Option<(u32, u32)> = None;

    for event in events {
        match event {
            TraceEvent::Mmio(mmio) if xbus::is_fifo_command_write(&mmio) => {
                pending.push(mmio);
                if pending.len() == 7 {
                    let bytes: [u8; 7] = pending
                        .iter()
                        .map(|write| xbus::fifo_command_byte(write.value))
                        .collect::<Vec<u8>>()
                        .try_into()
                        .expect("exactly seven FIFO bytes are pending");
                    let pc = pending.first().map(|write| write.pc);
                    out.push(TraceEvent::XbusCmd(xbus::decode_command(bytes, pc)));
                    pending.clear();
                }
            }
            TraceEvent::Mmio(mmio) if xbus::dipir_register(mmio.addr).is_some() => {
                flush_pending(&mut out, &mut pending);
                match xbus::dipir_register(mmio.addr) {
                    Some(xbus::DipirRegister::Dipir1) => dipir1 = mmio.value,
                    Some(xbus::DipirRegister::Dipir2) => dipir2 = mmio.value,
                    None => {}
                }
                emit_dipir_if_changed(&mut out, &mut last_dipir, dipir1, dipir2);
            }
            TraceEvent::Mmio(mmio)
                if mmio.access == MmioAccess::Write && mmio.addr == xbus::CSTAT_ADDR =>
            {
                flush_pending(&mut out, &mut pending);
                match xbus::reset_kind_from_cstat(mmio.value) {
                    Some(kind) => out.push(TraceEvent::Reset(ResetEvent {
                        kind: kind.to_string(),
                        pc: Some(mmio.pc),
                    })),
                    None => out.push(TraceEvent::Mmio(mmio)),
                }
            }
            TraceEvent::Dipir(dipir) => {
                flush_pending(&mut out, &mut pending);
                dipir1 = dipir.dipir1;
                dipir2 = dipir.dipir2;
                emit_dipir_if_changed(&mut out, &mut last_dipir, dipir1, dipir2);
            }
            // Non-deterministic events carry no machine state, so they must
            // not break an in-flight FIFO command packet.
            TraceEvent::Noise(_) => {}
            TraceEvent::XbusCmd(cmd) => {
                flush_pending(&mut out, &mut pending);
                out.push(TraceEvent::XbusCmd(xbus::decode_command(cmd.bytes, cmd.pc)));
            }
            other => {
                flush_pending(&mut out, &mut pending);
                out.push(other);
            }
        }
    }

    flush_pending(&mut out, &mut pending);
    out
}

fn flush_pending(out: &mut Vec<TraceEvent>, pending: &mut Vec<MmioEvent>) {
    for write in pending.drain(..) {
        out.push(TraceEvent::Mmio(write));
    }
}

fn emit_dipir_if_changed(
    out: &mut Vec<TraceEvent>,
    last: &mut Option<(u32, u32)>,
    dipir1: u32,
    dipir2: u32,
) {
    if *last == Some((dipir1, dipir2)) {
        return;
    }
    out.push(TraceEvent::Dipir(DipirEvent { dipir1, dipir2 }));
    *last = Some((dipir1, dipir2));
}

/// True when an event belongs to the requested comparison domain.
pub fn matches_domain(event: &TraceEvent, domain: Domain) -> bool {
    match domain {
        Domain::All => !event.is_nondeterministic(),
        Domain::Xbus => match event {
            TraceEvent::XbusCmd(_)
            | TraceEvent::XbusReply(_)
            | TraceEvent::Dipir(_)
            | TraceEvent::Reset(_)
            | TraceEvent::Exception(_) => true,
            TraceEvent::Mmio(mmio) => xbus::is_xbus_mmio(mmio.addr),
            TraceEvent::Arm(_) | TraceEvent::Noise(_) => false,
        },
        Domain::Arm => matches!(event, TraceEvent::Arm(_) | TraceEvent::Exception(_)),
        Domain::Mmio => matches!(
            event,
            TraceEvent::Mmio(_)
                | TraceEvent::XbusCmd(_)
                | TraceEvent::XbusReply(_)
                | TraceEvent::Dipir(_)
        ),
    }
}

/// Convenience wrapper used by the CLI: load, normalize, and diff two files.
pub fn diff_files(
    left: &Path,
    right: &Path,
    domain: Domain,
) -> Result<TraceDiffReport, TraceError> {
    let left = load_normalized(left)?;
    let right = load_normalized(right)?;
    Ok(diff_events(&left, &right, domain))
}
