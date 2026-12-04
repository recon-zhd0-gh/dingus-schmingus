<!--
Thanks for the pull request. One topic per pull request; keep the diff focused.
The checklist below is what CI and review check.
-->

## What this change does

<!-- One or two sentences; link the issue if there is one. -->

## Checklist

- [ ] Clean-room: nothing from a game (files, code, shader dumps, extracted data, screenshots) is included,
      quoted or linked, and no decompiled or disassembled code is used.
- [ ] `cargo build --workspace --locked` succeeds.
- [ ] `cargo test --workspace --locked` passes (no game file needed; tests that need one skip themselves).
- [ ] `cargo clippy --workspace --all-targets --locked -- -D warnings` passes.
- [ ] `cargo xtask policy` passes.
- [ ] New `unsafe` blocks carry a `// SAFETY:` comment saying why they are sound.
- [ ] Performance claims carry a measurement: hardware, what was run, the numbers, and the commit.
- [ ] Documentation updated where behaviour, switches or file layouts changed.
- [ ] Opened as a draft while work is in progress.