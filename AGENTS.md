# Project Instructions (`vault`)

## Core Principles
- **Minimize both maintained code and dependencies.**
  Start with the standard library and `libc`.
  Use an established, well-maintained crate when it substantially simplifies the code or handles a difficult problem more reliably.
  Weigh that benefit against the crate's dependencies, integration work, and ongoing maintenance.
- **Lean, clean code:** Prefer small, direct, readable implementations over heavy frameworks or feature creep.
- **Fast & responsive:** Never block the UI thread on recursive directory scans; compute deep modified times asynchronously and cache results.
- **Install after changes:** After every code change, run `./install.sh` to rebuild and install `vault`.

## Sibling Repos (`../vex`, `../vmacs`)
`vex` (`../vex`) is the companion Wayland terminal emulator that `vault.desktop` launches `vault` inside by default (`vex -i vault -- vault %F`). Keep terminal sequences compatible with `vex` (`?1049h`, `?1000h`/`?1006h`, `?2004h`, OSC 11).
