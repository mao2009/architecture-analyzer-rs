# Trace diff: normalized ARM/MMIO/XBUS traces

`trace-diff` compares two emulator traces by **semantic events**, not by
instruction count, cycle count, or timestamp. It was added for the
5DO-vs-Opera comparison described in issue #72: the first meaningful
divergence is a FIFO command access taken while CLIO DIPIR `CURRENT` is set,
or a media READ whose sector count is in the wrong command byte.

The command is intentionally generic. 3DO-specific address and packet rules
live in one module (`architecture_analyzer::trace::xbus`); the event model and
the alignment algorithm know nothing about a particular device.

## Usage

```sh
cargo architecture trace-diff --left a.jsonl --right b.jsonl --domain xbus
cargo architecture trace-diff --left a.jsonl --right b.jsonl --domain xbus --format json
```

| Exit | Meaning |
|---|---|
| 0 | No semantic divergence in the selected domain. |
| 1 | A divergence was reported. |
| 2 | Unreadable file or malformed JSONL. |

`--domain` selects the events compared:

| Domain | Events |
|---|---|
| `all` | Everything. |
| `xbus` (default) | `xbus_cmd`, `xbus_reply`, `dipir`, `reset`, `exception`, and `mmio` inside the CLIO/XBUS window. |
| `arm` | `arm` and `exception`. |
| `mmio` | `mmio`, `xbus_cmd`, `xbus_reply`, and `dipir`. |

## Normalized JSONL schema

One JSON object per line. The `type` field is the discriminator. Unknown
fields are ignored, which is how timing-only fields (`cycle`, `t`,
`timestamp`, ...) disappear without a special case.

```jsonl
{"type":"arm","pc":50350876,"lr":50350884,"cpsr":1610612947,"mode":"abt"}
{"type":"mmio","addr":54527360,"value":16,"width":4,"access":"write","pc":50350876}
{"type":"xbus_cmd","bytes":[16,0,2,0,0,0,1],"opcode":16,"msf":{"minute":0,"second":2,"frame":0},"sector_count":1}
{"type":"xbus_reply","bytes":[16,0,0]}
{"type":"dipir","dipir1":32768,"dipir2":0}
{"type":"reset","kind":"clio_soft_reset_clear_dipir"}
{"type":"exception","kind":"data_abort","fault_pc":50350876,"lr":50350884,"cpsr":1610612947,"spsr":19}
{"type":"noise","class":"timing"}
```

| Type | Fields | Notes |
|---|---|---|
| `arm` | `pc`, `lr`, `cpsr`, `mode` | `mode` is a string (`svc`, `irq`, `abt`, ...) or a numeric spelling. |
| `mmio` | `addr`, `value`, `width`, `access`, `pc` | `width` is bytes (1/2/4); `access` is `read` or `write`. |
| `xbus_cmd` | `bytes[7]`, `opcode`, `msf`, `sector_count`, optional `pc` | Decoded fields are recomputed from `bytes` during normalization. |
| `xbus_reply` | `bytes`, optional `pc` | Variable-length status/data reply. |
| `dipir` | `dipir1`, `dipir2` | State, not an action. |
| `reset` | `kind`, optional `pc` | State, not an action. Open vocabulary. |
| `exception` | `kind`, `fault_pc`, optional `lr`, `cpsr`, `spsr` | `fault_pc` is the trapping PC, not the handler entry. `spsr` is the saved status of the faulting context. |
| `noise` | optional `class` | Non-deterministic event (timing, PRNG, host I/O, ...). Never compared. |

`xbus_cmd` decoding is generic XBUS framing:

- byte 0: opcode
- bytes 1..3: MSF (minute, second, frame)
- bytes 4..6: 24-bit big-endian sector count

For a READ (`0x10`), putting a count of 1 in byte 4 decodes as 65536, while
putting it in byte 6 decodes as 1. That difference is reported on the
`sector_count` field of the same command.

## Normalization

`normalize` runs before any comparison:

1. **FIFO grouping.** Seven consecutive command-FIFO writes (`0x0340_0580` ..
   `0x0340_05c0`, low byte of each written word) become one `xbus_cmd`. An
   incomplete run is left as its original `mmio` events, so nothing is
   silently dropped.
2. **Packet decode.** `opcode`, `msf`, and `sector_count` are derived from
   the seven bytes.
3. **DIPIR transitions.** DIPIR register accesses and explicit `dipir` events
   update the latch pair; only a changed pair is emitted. `CURRENT` is bit
   `0x8000` on either latch.
4. **Reset/resume state.** A CSTAT (`0x0340_0028`) write with the CLIO reset
   bits becomes a `reset` event (`clio_soft_reset`, `clio_clear_dipir`, or
   `clio_soft_reset_clear_dipir`). Other reset kinds pass through.
5. **Noise passthrough.** `noise` events are kept but never take part in a
   comparison, and they do not break an in-flight FIFO command packet.

## Alignment and divergence

The diff uses a longest-common-subsequence alignment over a coarse identity:

- `xbus_cmd`: opcode
- `mmio`: address (direction is compared as a field, so a read replaced by a
  write at the same register reports `access: read != write`)
- `xbus_reply`, `exception`, `arm`: event kind

Payload fields are deliberately excluded from the identity, so a changed
sector count stays attached to the same command instead of being reported as
an unrelated insertion.

`xbus_reply` events are paired with the command they follow: a command and its
replies form one transaction, aligned and compared as a unit (`reply[0].bytes`,
`reply.count`, ...). A reply with no preceding command stays a standalone
action and is reported as a `reply_without_command` violation.

`noise` events are dropped before alignment, so timing, PRNG, and host-I/O
jitter never produces a divergence.

`dipir` and `reset` events are folded into state attached to the next action:
`dipir_current`, `dipir1`, `dipir2`, and `last_reset`. A FIFO access taken
while `CURRENT` is set therefore diverges at the access with
`state.dipir_current: true != false`, not at the earlier reset bookkeeping.

The report contains the first divergence only, with:

- event type and zero-based indices on each side,
- the differing field path and both values,
- rendered events and up to three preceding actions per side.

MMIO events are rendered with their decoded CLIO register name
(`clio.xbus_cmd_fifo`, `clio.dipir1`, ...). Exception comparison covers kind,
fault PC, LR, the preferred return address derived from LR and the Thumb bit,
the CPSR mode, the SPSR (saved) mode, and the raw CPSR/SPSR values.

Each side is also checked for state-machine invariants, reported separately
from the divergence:

| Rule | Meaning |
|---|---|
| `fifo_access_while_dipir_current` | A command FIFO/data FIFO access while DIPIR `CURRENT` says the device owns the bus. |
| `reply_without_command` | An XBUS reply that is not attached to a preceding command. |

Violations are findings about one trace. They do not change the equivalence
verdict or the exit code, which remain a statement about the two traces
relative to each other.

## Limitations

- Only the first divergence is reported.
- The alignment table is `O(n*m)` in the number of actions; very large traces
  should be windowed by the caller.
- Reset/DIPIR changes that are never followed by an action are not reported.
- A reset does not synthesize DIPIR latch values: the trace must carry the
  resulting `dipir` event (or DIPIR register read) for state to change.
- Unknown event `type`s are rejected (exit 2). Timing fields on known events
  are ignored; a distinct timing/PRNG/host-I/O event type must be emitted as
  `noise` (with a `class`) by the front end to be excluded.
- Only the invariants listed above are checked. Reset/resume consistency and
  sector-count consistency are surfaced as divergences between traces, not as
  single-trace rules.
- Exception return addresses assume the standard ARM preferred-return offsets
  (data abort 8; other exceptions 4 in ARM state, 2 in Thumb state).
- FIFO grouping requires consecutive command writes. Interleaved ARM or state
  events flush the partial packet back to individual MMIO events.
- MMIO classification is address-range based (CLIO window `0x0340_0000` ..
  `0x0340_1000`); a device outside that window is not decoded.

## Fixtures

Synthetic JSONL fixtures live in `tests/fixtures/trace/`:

- `dipir_abort_left.jsonl` / `dipir_abort_right.jsonl` — FIFO command while
  DIPIR `CURRENT` is set (left) versus after a CLIO clear-DIPIR reset (right).
- `read_count_left.jsonl` / `read_count_right.jsonl` — READ count in byte 4
  versus byte 6.
- `transaction_left.jsonl` / `transaction_right.jsonl` — same command with a
  different reply payload.
- `noise_left.jsonl` / `noise_right.jsonl` — identical FIFO packet interleaved
  with different timing/PRNG/host-I/O noise.
- `mmio_access_left.jsonl` / `mmio_access_right.jsonl` — read versus write at
  the same CLIO register.
- `exception_mode_left.jsonl` / `exception_mode_right.jsonl` — same IRQ with a
  different CPSR mode.

No BIOS or game data is required.
