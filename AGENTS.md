# Project Instructions (`vault`)

## Core Principles
- **Standard library first:** Keep dependencies minimal (`libc` only in `Cargo.toml`). Never add external crates unless explicitly requested.
- **Lean, clean code:** Prefer small, direct, readable implementations over heavy frameworks or feature creep.
- **Fast & responsive:** Never block the UI thread on recursive directory scans; compute deep modified times asynchronously and cache results.
- **Install after changes:** After every code change, run `./install.sh` to rebuild and install `vault`.

## Sibling Repos (`../vex`, `../vmacs`)
`vex` (`../vex`) is the companion Wayland terminal emulator that `vault.desktop` launches `vault` inside by default (`vex -i vault -- vault %F`). Keep terminal sequences compatible with `vex` (`?1049h`, `?1000h`/`?1006h`, `?2004h`, OSC 11).
