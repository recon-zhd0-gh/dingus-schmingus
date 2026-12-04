# Changelog

All notable changes to this project will be documented in this file. The format is based on
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

This changelog starts at version 0.8.3. Earlier development is in the commit history and in
[docs/status.md](docs/status.md) ("Recent changes").

## [Unreleased]

### Added

- `SECURITY.md`, `CONTRIBUTING.md`, `CODE_OF_CONDUCT.md` and this changelog.
- Issue templates (bug report, feature request) and a pull request template.
- A project logo (`docs/logo.svg`); the asset policy allows SVG for it (text-only, same size and encoded-run
  rules as every other file).
- An explicit `cargo build` step in CI.

### Changed

- The README was rewritten around the project's own identity: what the layer is, what is different here
  (clean-room policy, measured benchmarks, automated tests), the measured-performance table with its method,
  build and usage from source, known issues, roadmap.
- The switch reference moved to `docs/switches.md`.
- Dead links to the upstream project's releases and issues were removed or rephrased; all attribution is
  unchanged (README *Credits*, THIRD_PARTY_NOTICES.md).

### Fixed

- Four `clippy::needless_borrow` errors in `victory-gpu` (`card_steps.rs`) that had CI red on `main`.