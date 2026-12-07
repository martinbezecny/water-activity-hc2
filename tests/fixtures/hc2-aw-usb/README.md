# HC2-AW-USB raw captures

## Provenance

- Source: physical Rotronic HC2-AW-USB probe, captured on 2026-12-07 between 12:11:45 and 12:11:50 (UTC+01:00).
- Host: Arch Linux x86-64, kernel 7.3.6-arch1-2. Port `/dev/ttyUSB0`, by-id name `usb-Rotronic_Rotronic_USB_Interface_ROASKBYC-if00-port0`.
- USB interface (`udevadm info -q property -n /dev/ttyUSB0`): vendor 0403, product 6001 (FTDI FT232), driver `ftdi_sio`, USB serial `ROASKBYC`. `ROASKBYC` is the adapter ID from the USB descriptor. It does not appear in the probe reply.
- Port settings: 19200 baud, 8 data bits, no parity, 1 stop bit, no flow control, raw mode.
- Tool: a small Python capture script (not part of this repository) that sent only the two read requests below: two addressed exchanges, then two broadcast exchanges, 1 s apart.
- Comparison: a separate Python reader printed `26.08 °C  0.2437 Aw` at 12:11:45, immediately before the capture, and `26.08 °C  0.243 Aw` at 12:11:51, immediately after. The first reply has the same values as the reading before. That reader formats with `%g`, so it drops trailing zeros (a raw `0.2430` prints as `0.243`).
- These are real device bytes, not synthetic data.

## Files

| File | Content |
| --- | --- |
| `capture-2026-12-07.jsonl` | One JSON object per `write`, `read` chunk or `end` of an exchange, with wall-clock time, monotonic time, hex bytes and a Latin-1 rendering. The `read` records keep the chunk boundaries that the OS delivered. |
| `request-addressed.bin` | `{F00RDD}` + CR, 9 bytes. |
| `request-broadcast.bin` | `{ 99RDD}` + CR, 9 bytes. The space is significant. |
| `reply-addressed-1.bin`, `reply-addressed-2.bin` | Complete replies to the addressed request, 105 bytes each, ending with CR. |
| `reply-broadcast-1.bin`, `reply-broadcast-2.bin` | Complete replies to the broadcast request, 105 bytes each, ending with CR. |

## Observed reply

`reply-addressed-1.bin` in Latin-1, with CR shown as `\r`:

```
{F00rdd 001;0.2437;Aw ;000;-; 26.08;°C;000;=;nc;---.- ;°C;000; ;006;V3.2-1;0061823244;HC2-AW-USB  ;000;(\r
```

- No request echo was received. Both requests produced a reply with the header `{F00rdd `, so the probe answers the broadcast request with its own address `F00`.
- The degree sign is the single Latin-1 byte `0xB0`. It is not UTF-8.
- The reply arrived in 3 to 7 read chunks. One chunk boundary split the header (`{F0` + `0rdd `), and others split numbers (`26.0` + `8`). The decoder must therefore buffer across reads.
- Checksum: the byte before CR equals (sum of all bytes from `{` through the last `;`) mod 64 + 32. This holds for all four replies: `(` = 40, `&` = 38, `&` = 38, `$` = 36.

## Field layout

Fields are separated by `;` after the header. Index 0 is the field after `{F00rdd `. "Confirmed" means the value matched the Python reading or is plain from the capture. Every other meaning is an inference from these four replies and needs confirmation.

| Index | Example | Meaning | Status |
| --- | --- | --- | --- |
| 0 | `001` | Field matched by the header pattern `rdd\s+[0-9]+;` of the Python reader (there called the probe type) | Meaning unconfirmed |
| 1 | `0.2437` | Humidity value | Confirmed against Python |
| 2 | `Aw ` | Humidity unit. The probe reports native Aw, so no %RH conversion applies. Trailing space. | Confirmed |
| 3 | `000` | Humidity status or alarm. The decoder rejects a reply whose field 3 is not all zeros. | Inferred |
| 4 | `-` | Humidity trend. `-` while Aw fell from 0.2437 to 0.2432. | Inferred |
| 5 | ` 26.08` | Temperature value, leading space | Confirmed against Python |
| 6 | `°C` | Temperature unit (`0xB0 43`) | Confirmed |
| 7 | `000` | Temperature status or alarm. The decoder rejects a reply whose field 7, when present, is not all zeros. | Inferred |
| 8 | `=` | Temperature trend. `=` while temperature stayed at 26.08 to 26.09. | Inferred |
| 9 | `nc` | Calculated parameter type, `nc` = none | Inferred |
| 10 | `---.- ` | Calculated parameter value, absent | Inferred |
| 11 | `°C` | Calculated parameter unit | Inferred |
| 12 | `000` | Calculated parameter status | Inferred |
| 13 | ` ` | Calculated parameter trend, blank | Inferred |
| 14 | `006` | Device type code | Inferred |
| 15 | `V3.2-1` | Firmware version | Inferred |
| 16 | `0061823244` | Probe serial number, zero-padded to 10 digits. The probe label reads `SNO: 61823244`. The USB adapter ID `ROASKBYC` comes from the FTDI descriptor. | Confirmed against the label (2026-12-07) |
| 17 | `HC2-AW-USB  ` | Device name, trailing spaces | Inferred |
| 18 | `000` | Device status | Inferred |
| 19 | `(` | Checksum character, then CR | Checksum rule confirmed |

Keep unknown fields as raw strings in the decoded reading for investigation.

The index numbering of the Python reader ("fields 0/1" and "fields 4/5") starts after the probe-type field. It is the same layout as indices 1/2 and 5/6 above.
