# Security policy

## Supported versions

The project is pre-1.0. Only the current `main` branch receives fixes.

## Reporting a vulnerability

Please do not open a public issue for a security problem.

- Preferred: GitHub's private vulnerability reporting for this repository (the **Security** tab, *Report a
  vulnerability*).
- Include what goes wrong, the commit (`git rev-parse HEAD`), how to reproduce it, and the newest log.

## Scope

- **In scope:** the layer's own code — loader, shader translation, GPU host, HLE modules, tools (`victory`,
  `xtask`), the launcher.
- **Out of scope:** faults in a game's own code, in NVIDIA/AMD/Microsoft software, or in title profiles (which
  are not part of this repository and are not distributed from here).

## Ground rules for reports

- Never include game files, shader dumps, extracted data, keys or anything proprietary — describe the problem
  technically. The same rule as for issues applies (docs/asset-policy.md).
- Do not test against online services or other people's machines.

## Response

This is a volunteer project with no support agreement: reports are read and handled best effort, in the order
they arrive. Confirmed problems in the layer's own code are fixed here; anything that widens exposure is fixed
before the next release.