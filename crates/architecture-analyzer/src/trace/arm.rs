//! ARM exception semantics shared by the diff.
//!
//! Only architectural, vendor-neutral facts live here: the mode field of a
//! CPSR/SPSR, and the preferred return address encoded in LR for each
//! exception kind. The offsets follow the ARM Architecture Reference Manual:
//! LR points past the faulting instruction, so the return address is LR minus
//! a kind- and state-dependent offset.

/// ARM mode name for the low five bits of a CPSR/SPSR.
pub fn mode_name(psr: u32) -> &'static str {
    match psr & 0x1f {
        0x10 => "user",
        0x11 => "fiq",
        0x12 => "irq",
        0x13 => "svc",
        0x17 => "abt",
        0x1b => "und",
        0x1f => "sys",
        _ => "unknown",
    }
}

/// True when the CPSR/SPSR records Thumb state (T bit).
pub fn is_thumb(psr: u32) -> bool {
    psr & (1 << 5) != 0
}

/// Classify an exception kind string without forcing a front end to use one
/// spelling: `data_abort`, `Data Abort`, and `dataabort` all match.
fn exception_family(kind: &str) -> ExceptionFamily {
    let normalized = kind.to_ascii_lowercase().replace([' ', '-'], "_");
    if normalized.contains("data_abort") || normalized.contains("dataabort") {
        ExceptionFamily::DataAbort
    } else if normalized.contains("prefetch") {
        ExceptionFamily::PrefetchAbort
    } else if normalized == "irq" || normalized.contains("interrupt") {
        ExceptionFamily::Irq
    } else if normalized == "fiq" {
        ExceptionFamily::Fiq
    } else if normalized.contains("svc")
        || normalized.contains("swi")
        || normalized.contains("supervisor")
    {
        ExceptionFamily::Svc
    } else if normalized.contains("undef") {
        ExceptionFamily::Undefined
    } else {
        ExceptionFamily::Other
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExceptionFamily {
    DataAbort,
    PrefetchAbort,
    Irq,
    Fiq,
    Svc,
    Undefined,
    Other,
}

/// Preferred return address for an exception, or `None` when the kind is not
/// one of the architecturally defined exceptions.
///
/// Data abort always subtracts 8 (both ARM and Thumb). The other exceptions
/// subtract 4 in ARM state and 2 in Thumb state. When `cpsr` is absent the
/// ARM-state offset is assumed.
pub fn exception_return_address(kind: &str, lr: u32, cpsr: Option<u32>) -> Option<u32> {
    let thumb = cpsr.map(is_thumb).unwrap_or(false);
    let offset = match exception_family(kind) {
        ExceptionFamily::DataAbort => 8,
        ExceptionFamily::PrefetchAbort
        | ExceptionFamily::Irq
        | ExceptionFamily::Fiq
        | ExceptionFamily::Svc
        | ExceptionFamily::Undefined => {
            if thumb {
                2
            } else {
                4
            }
        }
        ExceptionFamily::Other => return None,
    };
    Some(lr.wrapping_sub(offset))
}
