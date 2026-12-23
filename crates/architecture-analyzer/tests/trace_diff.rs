//! Trace normalization and semantic diff tests (issue #72).
//!
//! Fixtures are synthetic JSONL under `tests/fixtures/trace/`: no BIOS or
//! game data is involved.

use std::path::{Path, PathBuf};

use architecture_analyzer::trace::{
    diff_events, diff_files, normalize, parse_jsonl, parse_jsonl_file, Domain, TraceEvent,
};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name)
}

fn xbus_commands(events: &[TraceEvent]) -> Vec<&architecture_analyzer::trace::XbusCmdEvent> {
    events
        .iter()
        .filter_map(|event| match event {
            TraceEvent::XbusCmd(cmd) => Some(cmd),
            _ => None,
        })
        .collect()
}

#[test]
fn seven_fifo_writes_group_into_one_decoded_command() {
    let raw = parse_jsonl_file(&fixture("trace/read_count_left.jsonl")).unwrap();
    let normalized = normalize(raw);
    let commands = xbus_commands(&normalized);
    assert_eq!(commands.len(), 1, "seven writes must become one command");
    assert_eq!(commands[0].opcode, 0x10);
    assert_eq!(commands[0].msf.minute, 0);
    assert_eq!(commands[0].msf.second, 2);
    assert_eq!(commands[0].msf.frame, 0);
    assert_eq!(commands[0].sector_count, 65536, "byte 4 is the high byte");
    assert_eq!(commands[0].bytes, [0x10, 0, 2, 0, 1, 0, 0]);
}

#[test]
fn dipir_abort_localizes_to_the_fifo_access() {
    let report = diff_files(
        &fixture("trace/dipir_abort_left.jsonl"),
        &fixture("trace/dipir_abort_right.jsonl"),
        Domain::Xbus,
    )
    .unwrap();
    let divergence = report.divergence.expect("traces must diverge");
    assert_eq!(divergence.event, "xbus_cmd");
    assert_eq!(divergence.left_index, Some(0));
    assert_eq!(divergence.right_index, Some(0));
    let field = divergence.field.expect("a field must differ");
    assert_eq!(field.path, "state.dipir_current");
    assert_eq!(field.left, "true");
    assert_eq!(field.right, "false");
    assert!(
        divergence
            .left
            .as_deref()
            .unwrap_or_default()
            .contains("xbus_cmd"),
        "left event context must name the FIFO access"
    );
}

#[test]
fn read_count_byte_position_localizes_to_sector_count() {
    let report = diff_files(
        &fixture("trace/read_count_left.jsonl"),
        &fixture("trace/read_count_right.jsonl"),
        Domain::Xbus,
    )
    .unwrap();
    let divergence = report.divergence.expect("traces must diverge");
    assert_eq!(divergence.event, "xbus_cmd");
    let field = divergence.field.expect("a field must differ");
    assert_eq!(field.path, "sector_count");
    assert_eq!(field.left, "65536");
    assert_eq!(field.right, "1");
}

#[test]
fn timing_only_fields_are_ignored() {
    let left = parse_jsonl(
        r#"{"type":"mmio","addr":54527360,"value":1,"width":4,"access":"read","pc":100,"cycle":10,"timestamp":"t0"}
{"type":"mmio","addr":54527360,"value":2,"width":4,"access":"read","pc":104,"cycle":20}"#,
    )
    .unwrap();
    let right = parse_jsonl(
        r#"{"type":"mmio","addr":54527360,"value":1,"width":4,"access":"read","pc":100,"cycle":99999,"timestamp":"t9"}
{"type":"mmio","addr":54527360,"value":2,"width":4,"access":"read","pc":104,"cycle":123456}"#,
    )
    .unwrap();
    let report = diff_events(&normalize(left), &normalize(right), Domain::Mmio);
    assert!(report.is_equivalent(), "{report:?}");
}

#[test]
fn repeated_dipir_values_are_state_not_events() {
    let events = parse_jsonl(
        r#"{"type":"dipir","dipir1":32768,"dipir2":0}
{"type":"dipir","dipir1":32768,"dipir2":0}
{"type":"dipir","dipir1":16384,"dipir2":0}"#,
    )
    .unwrap();
    let normalized = normalize(events);
    let dipir: Vec<_> = normalized
        .iter()
        .filter(|event| matches!(event, TraceEvent::Dipir(_)))
        .collect();
    assert_eq!(dipir.len(), 2, "only transitions are kept");
}

#[test]
fn domain_filter_ignores_arm_noise() {
    let xbus = r#"{"type":"xbus_cmd","bytes":[16,0,2,0,0,0,1]}"#;
    let arm = r#"{"type":"arm","pc":1,"lr":2,"cpsr":3,"mode":"svc"}"#;
    let left = parse_jsonl(&format!("{xbus}\n{arm}")).unwrap();
    let right = parse_jsonl(xbus).unwrap();

    let xbus_report = diff_events(
        &normalize(left.clone()),
        &normalize(right.clone()),
        Domain::Xbus,
    );
    assert!(xbus_report.is_equivalent(), "{xbus_report:?}");

    let all_report = diff_events(&normalize(left), &normalize(right), Domain::All);
    assert!(
        !all_report.is_equivalent(),
        "ARM event is a real difference"
    );
}

#[test]
fn reply_is_paired_with_its_command() {
    let report = diff_files(
        &fixture("trace/transaction_left.jsonl"),
        &fixture("trace/transaction_right.jsonl"),
        Domain::Xbus,
    )
    .unwrap();
    let divergence = report.divergence.expect("traces must diverge");
    assert_eq!(divergence.event, "xbus_cmd");
    assert_eq!(divergence.left_index, Some(0));
    assert_eq!(divergence.right_index, Some(0));
    let field = divergence.field.expect("a field must differ");
    assert_eq!(field.path, "reply[0].bytes");
    assert_eq!(field.left, "10 00 00");
    assert_eq!(field.right, "10 00 01");
}

#[test]
fn noise_events_are_ignored_and_do_not_split_fifo_packets() {
    let left = normalize(parse_jsonl_file(&fixture("trace/noise_left.jsonl")).unwrap());
    let right = normalize(parse_jsonl_file(&fixture("trace/noise_right.jsonl")).unwrap());
    assert_eq!(
        xbus_commands(&left).len(),
        1,
        "noise must not flush the FIFO"
    );
    assert_eq!(
        xbus_commands(&right).len(),
        1,
        "noise must not flush the FIFO"
    );
    let report = diff_events(&left, &right, Domain::All);
    assert!(report.is_equivalent(), "{report:?}");
}

#[test]
fn noise_is_excluded_even_from_the_all_domain() {
    let left = parse_jsonl(r#"{"type":"noise","class":"timing"}"#).unwrap();
    let right = parse_jsonl(r#"{"type":"noise","class":"prng"}"#).unwrap();
    assert!(diff_events(&left, &right, Domain::All).is_equivalent());
}

#[test]
fn mmio_read_vs_write_is_a_field_diff_at_the_same_address() {
    let report = diff_files(
        &fixture("trace/mmio_access_left.jsonl"),
        &fixture("trace/mmio_access_right.jsonl"),
        Domain::Mmio,
    )
    .unwrap();
    let divergence = report.divergence.expect("traces must diverge");
    assert_eq!(divergence.event, "mmio");
    let field = divergence.field.expect("a field must differ");
    assert_eq!(field.path, "access");
    assert_eq!(field.left, "read");
    assert_eq!(field.right, "write");
}

#[test]
fn mmio_device_decoding_names_clio_registers() {
    use architecture_analyzer::trace::xbus;

    let command = xbus::decode_mmio(0x0340_0580).expect("command FIFO is in the CLIO window");
    assert_eq!(command.device, "clio");
    assert_eq!(command.register, "xbus_cmd_fifo");
    assert_eq!(
        xbus::decode_mmio(0x0340_0410).map(|region| region.register),
        Some("dipir1")
    );
    assert_eq!(
        xbus::decode_mmio(0x0340_0540).map(|region| region.register),
        Some("xbus_poll")
    );
    assert!(
        xbus::decode_mmio(0x1000).is_none(),
        "addresses outside the window are not guessed"
    );
}

#[test]
fn exception_mode_is_compared() {
    let report = diff_files(
        &fixture("trace/exception_mode_left.jsonl"),
        &fixture("trace/exception_mode_right.jsonl"),
        Domain::Arm,
    )
    .unwrap();
    let divergence = report.divergence.expect("traces must diverge");
    assert_eq!(divergence.event, "exception");
    let field = divergence.field.expect("a field must differ");
    assert_eq!(field.path, "mode");
    assert_eq!(field.left, "irq");
    assert_eq!(field.right, "svc");
}

#[test]
fn exception_return_address_uses_thumb_offset() {
    let left =
        parse_jsonl(r#"{"type":"exception","kind":"irq","fault_pc":4096,"lr":4104,"cpsr":18}"#)
            .unwrap();
    let right =
        parse_jsonl(r#"{"type":"exception","kind":"irq","fault_pc":4096,"lr":4104,"cpsr":50}"#)
            .unwrap();
    let report = diff_events(&left, &right, Domain::Arm);
    let field = report
        .divergence
        .expect("traces must diverge")
        .field
        .expect("a field must differ");
    assert_eq!(field.path, "return_addr");
    assert_eq!(field.left, "0x00001004", "ARM state subtracts 4");
    assert_eq!(field.right, "0x00001006", "Thumb state subtracts 2");
}

#[test]
fn exception_saved_mode_is_compared() {
    let left = parse_jsonl(
        r#"{"type":"exception","kind":"irq","fault_pc":4096,"lr":4104,"cpsr":18,"spsr":19}"#,
    )
    .unwrap();
    let right = parse_jsonl(
        r#"{"type":"exception","kind":"irq","fault_pc":4096,"lr":4104,"cpsr":18,"spsr":18}"#,
    )
    .unwrap();
    let report = diff_events(&left, &right, Domain::Arm);
    let field = report
        .divergence
        .expect("traces must diverge")
        .field
        .expect("a field must differ");
    assert_eq!(field.path, "saved_mode");
    assert_eq!(field.left, "svc");
    assert_eq!(field.right, "irq");
}

#[test]
fn reset_mismatch_is_attached_to_the_next_action() {
    let command = r#"{"type":"xbus_cmd","bytes":[16,0,2,0,0,0,1]}"#;
    let left = parse_jsonl(&format!(
        "{}\n{command}",
        r#"{"type":"reset","kind":"clio_soft_reset"}"#
    ))
    .unwrap();
    let right = parse_jsonl(&format!(
        "{}\n{command}",
        r#"{"type":"reset","kind":"clio_soft_reset_clear_dipir"}"#
    ))
    .unwrap();
    let report = diff_events(&normalize(left), &normalize(right), Domain::Xbus);
    let divergence = report.divergence.expect("traces must diverge");
    assert_eq!(divergence.event, "xbus_cmd");
    let field = divergence.field.expect("a field must differ");
    assert_eq!(field.path, "state.last_reset");
    assert_eq!(field.left, "clio_soft_reset");
    assert_eq!(field.right, "clio_soft_reset_clear_dipir");
}

#[test]
fn fifo_access_while_current_is_reported_as_a_violation() {
    let trace = normalize(parse_jsonl_file(&fixture("trace/dipir_abort_left.jsonl")).unwrap());
    let report = diff_events(&trace, &trace, Domain::Xbus);
    assert!(report.is_equivalent(), "a violation is not a divergence");
    assert_eq!(report.left_violations.len(), 1, "{report:?}");
    assert_eq!(
        report.left_violations[0].rule,
        "fifo_access_while_dipir_current"
    );
    assert_eq!(report.left_violations[0].index, 0);
}

#[test]
fn standalone_reply_is_a_violation() {
    let events = parse_jsonl(r#"{"type":"xbus_reply","bytes":[1,2]}"#).unwrap();
    let report = diff_events(&events, &events, Domain::Xbus);
    assert!(report.is_equivalent());
    assert_eq!(report.left_violations[0].rule, "reply_without_command");
}
