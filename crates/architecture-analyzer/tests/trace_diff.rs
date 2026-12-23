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
