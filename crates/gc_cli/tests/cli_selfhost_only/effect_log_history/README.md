# Original version 2 replay fixtures

The GenesisCode CLI built from `5e1f6c4f73cdf478bbf2e047391b0ed665a86a1c`
recorded both files with a single `io/fs::read` of the canonical replay
example's `data.txt` under its unchanged `caps.toml`. The same CLI replayed
both logs. The archived files preserve every byte of those recordings.

| Log | Source | Replay result | Log SHA-256 |
| --- | --- | --- | --- |
| `canonical-read.gclog` | `examples/canonical_language/v0.1/pairs/replay/valid/program.gc` | `22` | `069db42ed5ffa602330a2b3faab1288726c676fcc70e5fa58aa44e0c16b56169` |
| `no-external-capture.gclog` | `no-external-capture.gc` | `b"canonical replay data\n"` | `f5b910286bfbb243eb719badc54665b08d27386ff5d15d4661b896237d485e21` |

## Original version 4 replay fixture

The host-native `genesis_wasi` CLI built from `4e9f6fb8419510fd549bc05a6928ec500dcbea32`
recorded `canonical-read-v4.gclog` from the same canonical replay program and
capabilities. It replayed to `22` after the input file was removed. The original
log SHA-256 is `310e7e54d7f922df47cff13169eaf4e6fabc2b9973f1b7e7fd5bbe794b17f7af`.
