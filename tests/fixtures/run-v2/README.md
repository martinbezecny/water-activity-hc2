# Run file fixture, schema version 2

`suspended.json` is synthetic. It is not device output. Version 2 adds the gap cause `suspended` to version 1; the other fields are the same. The computer was suspended for one hour between the second and the third sample. The program writes version 2 only for a run with such a gap. The fields are described in `docs/FILE-FORMAT.md`.
