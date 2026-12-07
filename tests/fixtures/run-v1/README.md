# Run file fixtures, schema version 1

Synthetic files that document the saved-run format. They are not device output. `tests/storage.rs` reads them, so a change that breaks reading an existing v1 file fails the tests. Do not edit them to make a test pass; add a new fixture for a new schema version.

`completed.json` has five samples, a closed disconnect gap, an open fault gap at the end, one sample reported in %RH (75.00 %RH, normalized to 0.75 Aw), a sample name with Czech diacritics and an en dash, and a first-equilibrium marker at index 4. The marker is a reference to test validation; this short trace would not qualify under the method, so the program opens the file with a warning (`MarkerCheck::Differs(None)`).

## Fields

| Field | Meaning |
| --- | --- |
| `schema` | Always `water-activity-run`. Identifies the file type. |
| `schema_version` | `1`. A reader rejects a higher version with an explanation. |
| `app_version` | Program version that wrote the file. |
| `sample_name` | Operator's sample name, UTF-8, not blank. |
| `started_at` | Wall-clock start, RFC 3339 with the UTC offset of the writing PC. |
| `elapsed_end_ms` | Elapsed time of the save snapshot, in milliseconds. The trace ends here. |
| `device` | `device_name` and `probe_serial` of the probe that gave every sample, each a string or `null`. A run takes them from its first sample that reports them. After that it does not record readings from another probe or readings without a probe serial. |
| `method` | Equilibrium method version and its criteria: limits per minute, window and hold in milliseconds, the gap rule as a count of expected intervals, the expected interval. |
| `outcome` | `equilibrium_reached` or `equilibrium_not_reached`, from the first-equilibrium marker. The PDF choice is not stored here. |
| `first_equilibrium_index` | Index into `samples`, or `null`. When the program opens a file with `method_version` `linear-drift-trial-1`, it runs the equilibrium detection again over the samples with the stored settings. If the result is "not reached" where the file has an index (or the opposite), or differs from the index by more than 2 samples, the file opens with a warning, and a PDF report prints it. The tolerance covers the rounding of times to whole milliseconds. |
| `samples` | At least one sample, in time order. `elapsed_ms` since the start; `aw` and `temperature_c` as decimal strings at the recorded precision; `humidity_raw` and `humidity_unit` as the probe sent them (`Aw` or `%RH`). |
| `gaps` | In start order, without overlap. `start_ms`, `end_ms` and `cause`: `{"type": "fault" or "disconnected", "message": ...}` or `{"type": "missed_samples"}`. `end_ms` is the `elapsed_ms` of a sample at or after `start_ms`, and no sample lies strictly between `start_ms` and `end_ms`. Times are rounded down to whole milliseconds, so the first sample after a gap can have the same `elapsed_ms` as the gap start. Only the last gap can be open (`end_ms` `null`), and no sample follows its start. |
