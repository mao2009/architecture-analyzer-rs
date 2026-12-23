//! Semantic alignment of two normalized traces and first-divergence reporting.
//!
//! Events are aligned by identity (event kind plus a coarse key such as the
//! XBUS opcode or MMIO address), not by instruction count or timestamp.
//! DIPIR and reset events are folded into state that is attached to the next
//! action, so a FIFO access taken while DIPIR CURRENT is set diverges at the
//! access itself rather than at some earlier bookkeeping event.

use serde::Serialize;

use super::event::TraceEvent;
use super::{arm, matches_domain, xbus, Domain};

/// How the first divergence was detected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DivergenceKind {
    /// The same semantic event exists on both sides but a field differs.
    Field,
    /// The left trace has an event the right trace does not.
    LeftOnly,
    /// The right trace has an event the left trace does not.
    RightOnly,
    /// Both sides have an event at this point but they are not the same event.
    EventMismatch,
}

/// One differing field of a semantically aligned event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FieldDiff {
    pub path: String,
    pub left: String,
    pub right: String,
}

impl FieldDiff {
    fn new(path: impl Into<String>, left: impl Into<String>, right: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            left: left.into(),
            right: right.into(),
        }
    }
}

/// A state-machine invariant violated within a single trace.
///
/// Violations are informational findings about one side; they do not change
/// the equivalence verdict, which stays a statement about the two traces
/// relative to each other.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Violation {
    /// Stable rule name (`fifo_access_while_dipir_current`, ...).
    pub rule: &'static str,
    /// Zero-based index into that side's action stream.
    pub index: usize,
    /// Rendered event that triggered the finding.
    pub event: String,
    /// Rule-specific detail (latch values, ...).
    pub detail: String,
}

/// The first meaningful difference between two traces.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Divergence {
    pub kind: DivergenceKind,
    /// Zero-based index into the left action stream (absent for right-only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub left_index: Option<usize>,
    /// Zero-based index into the right action stream (absent for left-only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub right_index: Option<usize>,
    /// Event type, or `left vs right` for an identity mismatch.
    pub event: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field: Option<FieldDiff>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub left: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub right: Option<String>,
    /// Up to three preceding actions on the left, rendered for context.
    pub left_context: Vec<String>,
    /// Up to three preceding actions on the right, rendered for context.
    pub right_context: Vec<String>,
}

/// Result of comparing two traces.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TraceDiffReport {
    pub domain: Domain,
    pub left_events: usize,
    pub right_events: usize,
    /// Invariant findings in the left trace (never determines equivalence).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub left_violations: Vec<Violation>,
    /// Invariant findings in the right trace (never determines equivalence).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub right_violations: Vec<Violation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub divergence: Option<Divergence>,
}

impl TraceDiffReport {
    /// True when the two traces are semantically equivalent in this domain.
    pub fn is_equivalent(&self) -> bool {
        self.divergence.is_none()
    }

    /// Human-readable report. JSON callers should serialize the report itself.
    pub fn render_human(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "trace-diff: domain={} left_events={} right_events={}\n",
            self.domain.as_str(),
            self.left_events,
            self.right_events
        ));
        render_violations(&mut out, "left", &self.left_violations);
        render_violations(&mut out, "right", &self.right_violations);
        match &self.divergence {
            None => out.push_str("no semantic divergence\n"),
            Some(divergence) => {
                out.push_str(&format!(
                    "first divergence ({}): {}\n",
                    divergence.kind.as_str(),
                    divergence.event
                ));
                if let Some(field) = &divergence.field {
                    out.push_str(&format!(
                        "  field: {}\n  left:  {}\n  right: {}\n",
                        field.path, field.left, field.right
                    ));
                }
                if let Some(index) = divergence.left_index {
                    out.push_str(&format!("  left index:  {index}\n"));
                }
                if let Some(index) = divergence.right_index {
                    out.push_str(&format!("  right index: {index}\n"));
                }
                if let Some(left) = &divergence.left {
                    out.push_str(&format!("  left:  {left}\n"));
                }
                if let Some(right) = &divergence.right {
                    out.push_str(&format!("  right: {right}\n"));
                }
                if !divergence.left_context.is_empty() {
                    out.push_str("  left context:\n");
                    for item in &divergence.left_context {
                        out.push_str(&format!("    {item}\n"));
                    }
                }
                if !divergence.right_context.is_empty() {
                    out.push_str("  right context:\n");
                    for item in &divergence.right_context {
                        out.push_str(&format!("    {item}\n"));
                    }
                }
            }
        }
        out
    }
}

fn render_violations(out: &mut String, side: &str, violations: &[Violation]) {
    if violations.is_empty() {
        return;
    }
    out.push_str(&format!("{side} violations:\n"));
    for violation in violations {
        out.push_str(&format!(
            "  [{}] {}: {} ({})\n",
            violation.index, violation.rule, violation.event, violation.detail
        ));
    }
}

impl DivergenceKind {
    fn as_str(self) -> &'static str {
        match self {
            DivergenceKind::Field => "field",
            DivergenceKind::LeftOnly => "left-only",
            DivergenceKind::RightOnly => "right-only",
            DivergenceKind::EventMismatch => "event-mismatch",
        }
    }
}

/// XBUS/CLIO latch state carried from state events to the next action.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct TraceState {
    dipir_current: bool,
    dipir1: u32,
    dipir2: u32,
    last_reset: Option<String>,
}

/// One action unit plus the state in effect when it happened.
///
/// `events` holds the primary event first. XBUS replies that follow a command
/// are attached to that command, so a command and its reply are compared as
/// one transaction instead of two unrelated stream entries.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ActionItem {
    events: Vec<TraceEvent>,
    state: TraceState,
}

impl ActionItem {
    fn primary(&self) -> &TraceEvent {
        &self.events[0]
    }

    fn replies(&self) -> &[TraceEvent] {
        &self.events[1..]
    }
}

/// Coarse identity used for alignment. Payload fields stay out so that a
/// changed sector count or value is reported as a field diff on the same event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Identity {
    Arm,
    Mmio {
        addr: u32,
    },
    XbusCmd {
        opcode: u8,
    },
    XbusReply,
    Exception,
    /// A state event that somehow reached alignment; `actions` excludes these.
    State,
}

fn identity(event: &TraceEvent) -> Identity {
    match event {
        TraceEvent::Arm(_) => Identity::Arm,
        // Direction stays out of the identity so a read replaced by a write
        // at the same register is reported as `access: read != write`.
        TraceEvent::Mmio(mmio) => Identity::Mmio { addr: mmio.addr },
        TraceEvent::XbusCmd(cmd) => Identity::XbusCmd { opcode: cmd.opcode },
        TraceEvent::XbusReply(_) => Identity::XbusReply,
        TraceEvent::Exception(_) => Identity::Exception,
        // State events are folded before alignment and never reach here;
        // noise is dropped before alignment for the same reason.
        TraceEvent::Dipir(_) | TraceEvent::Reset(_) | TraceEvent::Noise(_) => Identity::State,
    }
}

fn apply_state(state: &mut TraceState, event: &TraceEvent) -> bool {
    match event {
        TraceEvent::Dipir(dipir) => {
            state.dipir1 = dipir.dipir1;
            state.dipir2 = dipir.dipir2;
            state.dipir_current =
                xbus::dipir_current(dipir.dipir1) || xbus::dipir_current(dipir.dipir2);
            true
        }
        TraceEvent::Reset(reset) => {
            state.last_reset = Some(reset.kind.clone());
            true
        }
        _ => false,
    }
}

fn actions(events: &[TraceEvent], domain: Domain) -> Vec<ActionItem> {
    let mut state = TraceState::default();
    let mut out: Vec<ActionItem> = Vec::new();
    for event in events {
        if !matches_domain(event, domain) {
            continue;
        }
        if apply_state(&mut state, event) {
            continue;
        }
        // A reply belongs to the command it follows: XBUS is a command/response
        // bus and a reply has no meaning on its own. State and noise events do
        // not break the pairing because they are not bus actions.
        if let TraceEvent::XbusReply(reply) = event {
            if let Some(command) = out.last_mut() {
                if matches!(command.primary(), TraceEvent::XbusCmd(_)) {
                    command.events.push(TraceEvent::XbusReply(reply.clone()));
                    continue;
                }
            }
        }
        out.push(ActionItem {
            events: vec![event.clone()],
            state: state.clone(),
        });
    }
    out
}

/// Longest-common-subsequence alignment over coarse identities.
fn lcs_pairs(left: &[Identity], right: &[Identity]) -> Vec<(usize, usize)> {
    let n = left.len();
    let m = right.len();
    let mut table = vec![vec![0u32; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            table[i][j] = if left[i] == right[j] {
                table[i + 1][j + 1] + 1
            } else {
                table[i + 1][j].max(table[i][j + 1])
            };
        }
    }

    let mut pairs = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        if left[i] == right[j] {
            pairs.push((i, j));
            i += 1;
            j += 1;
        } else if table[i + 1][j] >= table[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    pairs
}

/// Compare two normalized traces in `domain`.
pub fn diff_events(left: &[TraceEvent], right: &[TraceEvent], domain: Domain) -> TraceDiffReport {
    let left_items = actions(left, domain);
    let right_items = actions(right, domain);
    let left_ids: Vec<Identity> = left_items
        .iter()
        .map(|item| identity(item.primary()))
        .collect();
    let right_ids: Vec<Identity> = right_items
        .iter()
        .map(|item| identity(item.primary()))
        .collect();
    let pairs = lcs_pairs(&left_ids, &right_ids);

    let mut prev_left = 0usize;
    let mut prev_right = 0usize;
    for (left_index, right_index) in pairs {
        if let Some(divergence) = gap_divergence(
            &left_items,
            &right_items,
            prev_left,
            left_index,
            prev_right,
            right_index,
        ) {
            return report(domain, &left_items, &right_items, Some(divergence));
        }
        if let Some(field) = compare_item(&left_items[left_index], &right_items[right_index]) {
            let divergence = Divergence {
                kind: DivergenceKind::Field,
                left_index: Some(left_index),
                right_index: Some(right_index),
                event: left_items[left_index].primary().kind().to_string(),
                field: Some(field),
                left: Some(render_item(&left_items[left_index])),
                right: Some(render_item(&right_items[right_index])),
                left_context: context(&left_items, left_index),
                right_context: context(&right_items, right_index),
            };
            return report(domain, &left_items, &right_items, Some(divergence));
        }
        prev_left = left_index + 1;
        prev_right = right_index + 1;
    }

    if let Some(divergence) = gap_divergence(
        &left_items,
        &right_items,
        prev_left,
        left_items.len(),
        prev_right,
        right_items.len(),
    ) {
        return report(domain, &left_items, &right_items, Some(divergence));
    }

    report(domain, &left_items, &right_items, None)
}

fn report(
    domain: Domain,
    left_items: &[ActionItem],
    right_items: &[ActionItem],
    divergence: Option<Divergence>,
) -> TraceDiffReport {
    TraceDiffReport {
        domain,
        left_events: left_items.len(),
        right_events: right_items.len(),
        left_violations: violations(left_items),
        right_violations: violations(right_items),
        divergence,
    }
}

/// Per-trace invariant findings. These describe one side in isolation and do
/// not participate in the equivalence verdict.
fn violations(items: &[ActionItem]) -> Vec<Violation> {
    let mut out = Vec::new();
    for (index, item) in items.iter().enumerate() {
        if item.state.dipir_current && is_fifo_access(item.primary()) {
            out.push(Violation {
                rule: "fifo_access_while_dipir_current",
                index,
                event: render_event(item.primary()),
                detail: format!(
                    "dipir1={:#010x} dipir2={:#010x}",
                    item.state.dipir1, item.state.dipir2
                ),
            });
        }
        if matches!(item.primary(), TraceEvent::XbusReply(_)) {
            out.push(Violation {
                rule: "reply_without_command",
                index,
                event: render_event(item.primary()),
                detail: "XBUS reply is not attached to a preceding command".to_string(),
            });
        }
    }
    out
}

fn is_fifo_access(event: &TraceEvent) -> bool {
    match event {
        TraceEvent::XbusCmd(_) => true,
        TraceEvent::Mmio(mmio) => xbus::is_fifo(mmio.addr),
        _ => false,
    }
}

fn gap_divergence(
    left: &[ActionItem],
    right: &[ActionItem],
    left_start: usize,
    left_end: usize,
    right_start: usize,
    right_end: usize,
) -> Option<Divergence> {
    let left_has = left_start < left_end;
    let right_has = right_start < right_end;

    if left_has && right_has {
        let left_item = &left[left_start];
        let right_item = &right[right_start];
        Some(Divergence {
            kind: DivergenceKind::EventMismatch,
            left_index: Some(left_start),
            right_index: Some(right_start),
            event: format!(
                "{} vs {}",
                left_item.primary().kind(),
                right_item.primary().kind()
            ),
            field: compare_item(left_item, right_item),
            left: Some(render_item(left_item)),
            right: Some(render_item(right_item)),
            left_context: context(left, left_start),
            right_context: context(right, right_start),
        })
    } else if left_has {
        let item = &left[left_start];
        Some(Divergence {
            kind: DivergenceKind::LeftOnly,
            left_index: Some(left_start),
            right_index: None,
            event: item.primary().kind().to_string(),
            field: None,
            left: Some(render_item(item)),
            right: None,
            left_context: context(left, left_start),
            right_context: context(right, right_start),
        })
    } else if right_has {
        let item = &right[right_start];
        Some(Divergence {
            kind: DivergenceKind::RightOnly,
            left_index: None,
            right_index: Some(right_start),
            event: item.primary().kind().to_string(),
            field: None,
            left: None,
            right: Some(render_item(item)),
            left_context: context(left, left_start),
            right_context: context(right, right_start),
        })
    } else {
        None
    }
}

fn context(items: &[ActionItem], end: usize) -> Vec<String> {
    let start = end.saturating_sub(3);
    items[start..end].iter().map(render_item).collect()
}

fn compare_item(left: &ActionItem, right: &ActionItem) -> Option<FieldDiff> {
    compare_event(left.primary(), right.primary())
        .or_else(|| compare_replies(left.replies(), right.replies()))
        .or_else(|| compare_state(&left.state, &right.state))
}

/// Compare the replies attached to an aligned command transaction.
fn compare_replies(left: &[TraceEvent], right: &[TraceEvent]) -> Option<FieldDiff> {
    if left.len() != right.len() {
        return Some(FieldDiff::new(
            "reply.count",
            left.len().to_string(),
            right.len().to_string(),
        ));
    }
    for (index, (left, right)) in left.iter().zip(right).enumerate() {
        let (TraceEvent::XbusReply(left), TraceEvent::XbusReply(right)) = (left, right) else {
            return None;
        };
        if let Some(field) =
            compare_bytes(&format!("reply[{index}].bytes"), &left.bytes, &right.bytes)
                .or_else(|| compare_opt_hex(&format!("reply[{index}].pc"), &left.pc, &right.pc))
        {
            return Some(field);
        }
    }
    None
}

fn compare_event(left: &TraceEvent, right: &TraceEvent) -> Option<FieldDiff> {
    match (left, right) {
        (TraceEvent::Arm(a), TraceEvent::Arm(b)) => compare_hex32("pc", a.pc, b.pc)
            .or_else(|| compare_hex32("lr", a.lr, b.lr))
            .or_else(|| compare_hex32("cpsr", a.cpsr, b.cpsr))
            .or_else(|| compare_display("mode", &a.mode, &b.mode)),
        (TraceEvent::Mmio(a), TraceEvent::Mmio(b)) => compare_hex32("addr", a.addr, b.addr)
            .or_else(|| compare_display("access", &a.access.as_str(), &b.access.as_str()))
            .or_else(|| compare_display("width", &a.width, &b.width))
            .or_else(|| compare_hex32("value", a.value, b.value))
            .or_else(|| compare_hex32("pc", a.pc, b.pc)),
        (TraceEvent::XbusCmd(a), TraceEvent::XbusCmd(b)) => {
            compare_hex8("opcode", a.opcode, b.opcode)
                .or_else(|| compare_display("msf.minute", &a.msf.minute, &b.msf.minute))
                .or_else(|| compare_display("msf.second", &a.msf.second, &b.msf.second))
                .or_else(|| compare_display("msf.frame", &a.msf.frame, &b.msf.frame))
                .or_else(|| compare_display("sector_count", &a.sector_count, &b.sector_count))
                .or_else(|| compare_bytes("bytes", &a.bytes, &b.bytes))
                .or_else(|| compare_opt_hex("pc", &a.pc, &b.pc))
        }
        (TraceEvent::XbusReply(a), TraceEvent::XbusReply(b)) => {
            compare_bytes("bytes", &a.bytes, &b.bytes)
                .or_else(|| compare_opt_hex("pc", &a.pc, &b.pc))
        }
        (TraceEvent::Dipir(a), TraceEvent::Dipir(b)) => compare_hex32("dipir1", a.dipir1, b.dipir1)
            .or_else(|| compare_hex32("dipir2", a.dipir2, b.dipir2)),
        (TraceEvent::Reset(a), TraceEvent::Reset(b)) => compare_display("kind", &a.kind, &b.kind)
            .or_else(|| compare_opt_hex("pc", &a.pc, &b.pc)),
        (TraceEvent::Exception(a), TraceEvent::Exception(b)) => {
            let left_return =
                a.lr.and_then(|lr| arm::exception_return_address(&a.kind, lr, a.cpsr));
            let right_return =
                b.lr.and_then(|lr| arm::exception_return_address(&b.kind, lr, b.cpsr));
            compare_display("kind", &a.kind, &b.kind)
                .or_else(|| compare_hex32("fault_pc", a.fault_pc, b.fault_pc))
                .or_else(|| compare_opt_hex("lr", &a.lr, &b.lr))
                .or_else(|| compare_opt_hex("return_addr", &left_return, &right_return))
                .or_else(|| {
                    compare_opt_str(
                        "mode",
                        a.cpsr.map(arm::mode_name),
                        b.cpsr.map(arm::mode_name),
                    )
                })
                .or_else(|| {
                    compare_opt_str(
                        "saved_mode",
                        a.spsr.map(arm::mode_name),
                        b.spsr.map(arm::mode_name),
                    )
                })
                .or_else(|| compare_opt_hex("cpsr", &a.cpsr, &b.cpsr))
                .or_else(|| compare_opt_hex("spsr", &a.spsr, &b.spsr))
        }
        (TraceEvent::Noise(a), TraceEvent::Noise(b)) => {
            compare_display("class", &a.class, &b.class)
        }
        _ => Some(FieldDiff::new("event.type", left.kind(), right.kind())),
    }
}

fn compare_state(left: &TraceState, right: &TraceState) -> Option<FieldDiff> {
    compare_display(
        "state.dipir_current",
        &left.dipir_current,
        &right.dipir_current,
    )
    .or_else(|| compare_hex32("state.dipir1", left.dipir1, right.dipir1))
    .or_else(|| compare_hex32("state.dipir2", left.dipir2, right.dipir2))
    .or_else(|| compare_option("state.last_reset", &left.last_reset, &right.last_reset))
}

fn compare_display<T: PartialEq + std::fmt::Display>(
    path: &str,
    left: &T,
    right: &T,
) -> Option<FieldDiff> {
    (left != right).then(|| FieldDiff::new(path, left.to_string(), right.to_string()))
}

fn compare_hex8(path: &str, left: u8, right: u8) -> Option<FieldDiff> {
    (left != right).then(|| FieldDiff::new(path, format!("{left:#04x}"), format!("{right:#04x}")))
}

fn compare_hex32(path: &str, left: u32, right: u32) -> Option<FieldDiff> {
    (left != right).then(|| FieldDiff::new(path, format!("{left:#010x}"), format!("{right:#010x}")))
}

fn compare_opt_hex(path: &str, left: &Option<u32>, right: &Option<u32>) -> Option<FieldDiff> {
    (left != right).then(|| FieldDiff::new(path, format_opt_hex(*left), format_opt_hex(*right)))
}

fn compare_option(path: &str, left: &Option<String>, right: &Option<String>) -> Option<FieldDiff> {
    (left != right).then(|| {
        FieldDiff::new(
            path,
            left.as_deref().unwrap_or("<none>"),
            right.as_deref().unwrap_or("<none>"),
        )
    })
}

fn compare_opt_str(path: &str, left: Option<&str>, right: Option<&str>) -> Option<FieldDiff> {
    (left != right)
        .then(|| FieldDiff::new(path, left.unwrap_or("<none>"), right.unwrap_or("<none>")))
}

fn compare_bytes(path: &str, left: &[u8], right: &[u8]) -> Option<FieldDiff> {
    (left != right).then(|| FieldDiff::new(path, format_bytes(left), format_bytes(right)))
}

fn format_bytes(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn format_opt_hex(value: Option<u32>) -> String {
    match value {
        Some(value) => format!("{value:#010x}"),
        None => "<none>".to_string(),
    }
}

fn render_item(item: &ActionItem) -> String {
    let events = item
        .events
        .iter()
        .map(render_event)
        .collect::<Vec<_>>()
        .join("; ");
    format!("{events} [{}]", render_state(&item.state))
}

fn render_event(event: &TraceEvent) -> String {
    match event {
        TraceEvent::Arm(arm) => format!(
            "arm pc={:#010x} lr={:#010x} cpsr={:#010x} mode={}",
            arm.pc, arm.lr, arm.cpsr, arm.mode
        ),
        TraceEvent::Mmio(mmio) => {
            let region = xbus::decode_mmio(mmio.addr)
                .map(|region| format!(" {}.{}", region.device, region.register))
                .unwrap_or_default();
            format!(
                "mmio {} addr={:#010x}{region} value={:#010x} width={} pc={:#010x}",
                mmio.access.as_str(),
                mmio.addr,
                mmio.value,
                mmio.width,
                mmio.pc
            )
        }
        TraceEvent::XbusCmd(cmd) => format!(
            "xbus_cmd opcode={:#04x} msf={:02}:{:02}:{:02} sector_count={} bytes=[{}]",
            cmd.opcode,
            cmd.msf.minute,
            cmd.msf.second,
            cmd.msf.frame,
            cmd.sector_count,
            format_bytes(&cmd.bytes)
        ),
        TraceEvent::XbusReply(reply) => {
            format!("xbus_reply bytes=[{}]", format_bytes(&reply.bytes))
        }
        TraceEvent::Dipir(dipir) => format!(
            "dipir dipir1={:#010x} dipir2={:#010x}",
            dipir.dipir1, dipir.dipir2
        ),
        TraceEvent::Reset(reset) => {
            format!("reset kind={} pc={}", reset.kind, format_opt_hex(reset.pc))
        }
        TraceEvent::Exception(exception) => format!(
            "exception kind={} fault_pc={:#010x} lr={} cpsr={} spsr={}",
            exception.kind,
            exception.fault_pc,
            format_opt_hex(exception.lr),
            format_opt_hex(exception.cpsr),
            format_opt_hex(exception.spsr)
        ),
        TraceEvent::Noise(noise) => format!("noise class={}", noise.class),
    }
}

fn render_state(state: &TraceState) -> String {
    format!(
        "dipir_current={} dipir1={:#010x} dipir2={:#010x} last_reset={}",
        state.dipir_current,
        state.dipir1,
        state.dipir2,
        state.last_reset.as_deref().unwrap_or("<none>")
    )
}
