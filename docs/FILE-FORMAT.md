# Measurement file format

Water Activity saves each measurement as one JSON file (UTF-8). This page describes versions 1 and 2 of the format, so that other programs can read the files. Version 2 adds the gap cause `suspended`; everything else is the same. Water Activity 1.1.0 and newer write version 2 only for a measurement with such a gap, so Water Activity 1.0.0 can open all other files. The example [`tests/fixtures/run-v1/completed.json`](../tests/fixtures/run-v1/completed.json) is a complete file. Its equilibrium marker is synthetic: 9 seconds of samples cannot qualify, so the program opens it with the warning that `first_equilibrium_index` describes.

Decimal values are stored as strings at the precision the probe reported, so `0.750` and `0.7500` keep their digits. Times are whole milliseconds since the start of the measurement. A reader must reject a file with a higher `schema_version` than it knows.

| Field | Meaning |
| --- | --- |
| `schema` | Always `water-activity-run`. Identifies the file type. |
| `schema_version` | `1` or `2`. A reader rejects a higher version with an explanation. |
| `app_version` | Program version that wrote the file. |
| `sample_name` | Operator's sample name, UTF-8, not blank. |
| `started_at` | Wall-clock start, RFC 3339 with the UTC offset of the writing PC. |
| `elapsed_end_ms` | Elapsed time of the save snapshot, in milliseconds. The trace ends here. It is at most 10 years. Since 1.1.0, all times include the time that the computer was suspended. |
| `device` | `device_name` and `probe_serial` of the probe that gave every sample, each a string or `null`. A run takes them from its first sample that reports them. After that it does not record readings from another probe or readings without a probe serial. Since 1.1.0, a run that starts with readings without a serial has `null` and does not record readings with a serial. |
| `method` | Equilibrium method version and its criteria: limits per minute, window and hold in milliseconds, the gap rule as a count of expected intervals (at most 1000), the expected interval. Each time is at most 24 hours. |
| `outcome` | `equilibrium_reached` or `equilibrium_not_reached`, from the first-equilibrium marker. The PDF choice is not stored here. |
| `first_equilibrium_index` | Index into `samples`, or `null`. When the program opens a file with `method_version` `linear-drift-trial-1`, it runs the equilibrium detection again over the samples with the stored settings. If the result is "not reached" where the file has an index (or the opposite), or differs from the index by more than 2 samples, the file opens with a warning, and a PDF report prints it. The tolerance covers the rounding of times to whole milliseconds. The check treats two samples that are further apart than the gap rule permits as separated by a gap, also without an entry in `gaps`. With another `method_version`, the program does not check the index, and says so on the screen and in a PDF report. |
| `samples` | At least one sample, in time order. `elapsed_ms` since the start; `aw` and `temperature_c` as decimal strings at the recorded precision; `humidity_raw` and `humidity_unit` as the probe sent them (`Aw` or `%RH`). |
| `gaps` | In start order, without overlap. `start_ms`, `end_ms` and `cause`: `{"type": "fault" or "disconnected", "message": ...}` or `{"type": "missed_samples"}`, and in version 2 also `{"type": "suspended"}`: the computer was asleep. `end_ms` is the `elapsed_ms` of a sample at or after `start_ms`, and no sample lies strictly between `start_ms` and `end_ms`. Times are rounded down to whole milliseconds, so the first sample after a gap can have the same `elapsed_ms` as the gap start. Only the last gap can be open (`end_ms` `null`), and no sample follows its start. |
