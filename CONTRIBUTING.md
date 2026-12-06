# Contributing

Thanks for your interest. This is a small clean-room project; a few rules keep it that way.

## Ground rules (please read)

1. **Nothing from a game ever enters the repository, an issue, a pull request or a commit**: no files, code,
   shader dumps, textures, audio, screenshots, footage, keys, decrypted data, or links to any of it. Describe
   problems technically. The automated policy check (`cargo xtask policy`, run by the pre-commit hook and in CI)
   refuses violations, and so does review.
2. **Clean-room work only**: no decompiled or disassembled game code, and no code from anywhere that is not
   licensed for reuse here. The layer is written from observed behaviour and from the projects credited in the
   README; taken code names its source.
3. **Title profiles stay outside the repository** (docs/asset-policy.md). A profile is never committed, and none
   is distributed from here.
4. Contributions are under **GPL-3.0-or-later**, the project licence.

## Setting up

- Windows with the MSVC toolchain (Visual Studio 2022 Build Tools); Rust is pinned in `rust-toolchain.toml` and
  rustup fetches it.
- `cargo build --workspace --locked` builds; `cargo test --workspace --locked` runs the tests. The test suite
  needs no game file — tests that would need one skip themselves.
- `cargo clippy --workspace --all-targets --locked -- -D warnings` must pass; CI runs it on every push and pull
  request. Keep `cargo fmt` clean in the files you touch.
- `cargo xtask install-hooks` installs the pre-commit asset-policy hook (`.githooks/`).

## Pull requests

- One topic per pull request; keep diffs focused. No drive-by refactors.
- CI (build, clippy, tests, policy) must be green.
- New `unsafe` blocks need a `// SAFETY:` comment saying why they are sound.
- **Performance claims need a measurement**: hardware, what was run, the numbers, and the commit. The layer
  carries its own unattended in-game benchmark (`VICTORY_BENCH`, see docs/status.md for the method); publish the
  runs you keep, not only the best.
- Open as a draft while work is in progress; mark it ready when CI is green and the description is complete.

## Releases

There are no prebuilt binaries yet. When releases start, they will be tagged versions with a CHANGELOG entry and
SHA-256 checksums for every file; nothing distributed elsewhere is an official download.

## Code of conduct

This project follows the code of conduct in [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md).