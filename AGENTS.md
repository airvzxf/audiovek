# Agent notes — AudioVek (Rust port)

Notes for AI agents (and humans) working on this repository.
Conventions, validation gauntlet, and the migration-from-C
provenance for the protocol module.

## Validation gauntlet

Run all of these locally before opening a PR. Mirrors `ci.yml`.

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --all-targets
cargo doc --no-deps --workspace
cargo build --workspace --release --locked
```

Locally these also cover the graphical user interface (GUI) crate,
which needs the development files of the widget toolkit (GTK) 4.14 and
libadwaita 1.5, and Rust 1.92, or newer: "Build the window" in
`CONTRIBUTING.md` has the packages. CI runs them on `ubuntu-latest`
with `--exclude audiovek-gui` (the runner has no GTK development
files) and checks the GUI separately in two containers: the `gui` job
with the newest versions (Arch Linux), and the `gui-min` job with the
oldest ones it supports (Ubuntu 24.04), where it also draws the window.

The non-blocking `windows-macos` job runs clippy and the tests of
the library and the CLI on `windows-latest` and `macos-latest`.
Windows has an experimental RFCOMM transport over Winsock and macOS
has none yet, but the runners have no Bluetooth: the tests there run
over the in-memory transport, and those of the Windows backend over a
loopback TCP socket. Building on Windows with the GNU
toolchain (`x86_64-pc-windows-gnu`) needs a `dlltool` on `PATH`,
because `windows-sys` links its imports with `raw-dylib`; the
MSVC toolchain, which CI uses, needs nothing more.

The CI uses `actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1`
(v7.0.1) and `dtolnay/rust-toolchain@d915a31d3cb64096b97269d1c7dd6373c82e7d31`
(master) pinned to SHAs; do not bump without a green CI run on
the new versions.

## Fuzzing

`fuzz/` holds cargo-fuzz targets for the parsers of user input,
`util::parse_hex_packet` and `address::parse_bdaddr`, and for the
device's replies: `device_reply` gives any bytes as the reply to each
function of `protocol.rs` that reads from the device. Add a new one to
its `READERS` table, with a reply it decodes. The targets need
nightly, so the crate has its own workspace and stays out of the
gauntlet; the non-blocking `fuzz` CI job runs each for 60 s.

```bash
cargo +nightly fuzz run parse_hex_packet -- -max_total_time=60
cargo +nightly fuzz run parse_bdaddr -- -max_total_time=60
cargo +nightly fuzz run device_reply -- -max_total_time=60 -timeout=10
```

## Coverage

The non-blocking `coverage` CI job measures the library's tests with
cargo-llvm-cov and writes the per-file table (`protocol.rs` included)
to the job summary, plus `lcov.info` as an artifact. Locally:

```bash
cargo llvm-cov -p audiovek --all-targets            # table
cargo llvm-cov -p audiovek --all-targets --open     # HTML report
```

## Repository layout

See `README.md` for the layout diagram. The short version:

* `crates/audiovek` — library crate. **Public Rust API** lives
  in `lib.rs` (the `BoseDevice` driver). The Bose protocol
  commands live in `protocol.rs` and are generic over the
  [`BoseIo`](crates/audiovek/src/io.rs) trait so the integration
  tests can drive them over the in-memory `MemoryStream` pair of
  [`test_util`](crates/audiovek/src/test_util.rs) (feature
  `test-util`, which the crate's dev-dependency on itself turns on)
  instead of needing a real headset, on any platform. The foreign
  function interface (FFI) layer, which exports the C application
  binary interface (ABI), lives in `ffi.rs` (gated behind
  `cfg(feature = "ffi")`, default-on).
* `crates/audiovek-cli` — `audiovek` binary,
  clap-based CLI. Per-invocation connection lifecycle, just like
  the original `main.c`.
* `.github/workflows/` — see README.

## On-wire protocol provenance

The byte sequences in `protocol.rs` are translated line-for-line
from the C source files in the `main` branch's git history:

| Rust module                                   | C source                               |
| --------------------------------------------- | -------------------------------------- |
| `crates/audiovek/src/protocol.rs`             | `src/library/based.c`                  |
| `crates/audiovek/src/connection.rs`           | `src/library/based.c::init_connection` |
| `crates/audiovek/src/connection/sys/linux.rs` | `src/main.c::get_socket`               |
| `crates/audiovek/src/address.rs`              | `src/library/bluetooth.c`              |
| `crates/audiovek/src/util.rs`                 | `src/library/util.c`                   |

The replies are the exception: `protocol.rs` parses every reply
from its `block, function, operator, length` header instead of a
fixed-size acknowledgement (ACK), because the QuietComfort (QC)
Ultra Headphones (device id `0x4066`) send longer payloads for the
same functions. The
audio-mode functions (block `0x1f`), the RFCOMM channel fallback
(8, then 2, then 1) and the connection retry have no C counterpart; their
byte sequences were captured from a real QC Ultra Headphones on
firmware 1.6.7 and are recorded in `docs/protocol.md` and in the
`qc_ultra_*` tests of `tests/protocol_roundtrip.rs`.

`git show <commit>:src/library/based.c` (the last commit that
touched the C source on `main`) is the source of truth. If a
packet byte disagrees between the two implementations, the C
version wins — the integration tests in
`crates/audiovek/tests/protocol_roundtrip.rs` are there to
catch accidental drift, but they can only encode what *we
already documented*. When in doubt, run the binary against a
real Bose headphone and capture the on-wire bytes (the
`--send-packet` flag passes raw hex packets through for
ad-hoc fuzzing).

### Commands without a C counterpart

`set_volume`, `get_volume`, `send_media_key`, `get_active_source` and
`get_device_bd_addr` do **not** exist in `based.c`, so the rule
above cannot apply to them. "Capture" below means a live capture
against a Bose SoundLink Color, second generation (II), referred to
as SoundLink Color II from here on; rows marked "(NC 700)" were
captured by a contributor on the Bose Noise Cancelling Headphones
700 (NC 700), firmware 1.8.2 (#109). Their sources are:

| Command                          | Request                          | Source                               |
| -------------------------------- | -------------------------------- | ------------------------------------ |
| `set_volume`                     | `05 05 02 01 xx`                 | `docs/protocol.md`, capture          |
| `get_volume`                     | `05 05 01 00`                    | `docs/protocol.md`, capture          |
| `send_media_key`                 | `05 03 05 01 xx`                 | `docs/protocol.md`, capture          |
| `get_active_source`              | `05 01 01 00`                    | `docs/protocol.md`, capture          |
| `get_music_status`               | `05 02 05 00`                    | `docs/protocol.md`, capture          |
| `join_party`                     | `04 01 05 0d 90 <peer> <source>` | `docs/protocol.md`, capture          |
| `get_party_mode`                 | `04 0b 01 00`                    | `docs/protocol.md`, capture          |
| `set_party_mode`                 | `04 0b 02 01 xx`                 | `docs/protocol.md`, capture          |
| `set_noise_cancelling_level`     | `01 05 02 02 <raw> 01`           | `docs/protocol.md`, capture (NC 700) |
| `set_noise_cancelling_favorites` | `01 0f 02 <n+1> <sel> <raw>…`    | `docs/protocol.md`, capture (NC 700) |
| `set_remember_noise_cancelling`  | `01 0e 02 01 xx`                 | `docs/protocol.md`, capture (NC 700) |
| `set_motion_auto_off`            | `01 14 02 01 xx`                 | `docs/protocol.md`, capture (NC 700) |
| `enable_notifications`           | `09 02 02 <len> 01 <bits>`       | `docs/protocol.md`, capture (NC 700) |
| `get_self_voice`                 | `01 0b 01 00`                    | `docs/protocol.md`, capture          |
| `get_pairing`                    | `04 08 01 00`                    | `docs/protocol.md`, capture          |
| `get_device_bd_addr`             | `00 06 01 00`                    | capture only                         |

For these, a real-hardware capture is the source of truth. Note in
the doc comment which device and firmware a response layout was
observed on; do not describe them as translated from C.

When testing against a SoundLink Color II, remember it switches
itself off at its 10th RFCOMM connection to channel 8, or at its 9th
while its PBAP and AVRCP channels are open: every opening and every
closing uses one of 19 places, the phone's Bose Connect app
connections too, and each of those open channels, and music playing
with AVRCP open, takes one of them while it lasts. When it dies on an
opening, the connection opens but no request gets a reply. Its power
button does not reset the count (see "SoundLink Color II" in
`docs/protocol.md`). Batch requests in one connection and count
connections, or an unrelated packet will look like the one that
crashed it.

## Bluetooth address byte order

The `BdAddr` type stores bytes in **canonical most significant
byte first (MSB-first)** order
(`b[0]` is the most-significant byte as printed in
"AA:BB:CC:DD:EE:FF"). The Bose device emits addresses in this
same order over the wire, so no byte swapping is needed. The
historical C names `reverse_ba2str` / `reverse_str2ba` are
misleading: both functions operate on the canonical MSB-first
representation; the `reverse_` prefix refers to them being
inverses of each other, not to any byte reversal.

## Toolchain split

* `fmt-check`, `clippy` → `dtolnay/rust-toolchain@stable` with
  `rustfmt` / `clippy` components. Determinism of formatter +
  lint output is the entire point.
* `test`, `doc`, `build` → `stable`. Build/test must keep passing
  against whatever stable is current at release time, otherwise
  the minimum supported Rust version (MSRV) gate is a fiction.
* `gui-min` → exactly 1.92, the minimum of the GUI.
* `release.yml` → `stable`. Reproducible release artefacts are a
  deliberate goal.

## Required CI checks

The ruleset `protect-main` (when enabled) requires:

* `fmt-check`
* `clippy`
* `test`
* `doc`
* `build`

`codeql` and `cargo-audit` are not blocking; they post to the
Security / code-scanning tabs only.

## Release flow

1. Land PR against `main`.
2. Tag the **merge commit** on `main` (not the branch tip):
   `git tag -s v0.1.0 $(git rev-parse origin/main)`
3. `git push origin v0.1.0`. This triggers `release.yml`.
4. The release workflow validates the tag shape, verifies
   reachability from `main`, builds the binary + C FFI library,
   publishes `audiovek` to crates.io, creates the GitHub
   Release with the binary + header attached, and replaces the
   signed Flatpak repository on GitHub Pages.
5. Its last job calls `packages.yml`, which pushes the two AUR recipes
   (checksum pinned, built and tested first) and starts the COPR
   build, then waits for it. Its secrets, in the `release`
   environment: `AUR_SSH_PRIVATE_KEY` (an SSH key of the AUR
   account kept for this workflow; it also signs the AUR commits)
   and `COPR_WEBHOOK_URL` (the COPR project's custom webhook for
   the `audiovek` package). See `packaging/README.md`.

The Flatpak repository is signed with the key whose public half is
`packaging/flatpak/audiovek-flatpak.asc`; its private half is the
`FLATPAK_GPG_PRIVATE_KEY` secret of the `release` environment. Do not
change the key: every user would have to add the repository again.
See "The Flatpak repository" in `packaging/README.md`.

Publishing to crates.io uses trusted publishing: the `publish` job
runs in the `release` environment (deployment rules: `v*` tags and
`main`) and exchanges its OpenID Connect (OIDC) token for a 30-minute
crates.io token with `rust-lang/crates-io-auth-action`. The crate's
trusted publisher on crates.io is bound to
`airvzxf/audiovek`, `release.yml` and the `release`
environment; renaming the workflow file or the environment breaks it.
If that exchange fails, the job falls back to a `CARGO_REGISTRY_TOKEN`
repository secret when one is configured.
