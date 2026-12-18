# <img src="vault.png" width="36" align="absmiddle" alt=""> vault

Minimalist two-pane TUI file manager in Rust (`libc`-only), designed to pair with `vex` and `vmacs`.

## Highlights
- **Deep folder modified time (on by default):** Sorts directories by the latest modification time of any nested file inside them, computed asynchronously on background threads and cached in memory.
- **Skips build/cache noise by default:** Ignores `target`, `node_modules`, `.git`, `.venv`, `__pycache__`, `.cache`, `.lake`, `dist`, `build`, etc. when computing deep mtimes (toggleable with `b`).
- **Two-pane workflow + mouse support:** Single-click select, double-click open/enter, Ctrl+click to toggle marks, scroll wheel per pane, clickable path breadcrumbs, clickable sort headers, and clickable bottom action bar.
- **Safe defaults:** `d` moves items to the FreeDesktop Trash (`~/.local/share/Trash`); permanent delete requires `D` + explicit `y`.
- **Theme-aware:** Auto-detects light/dark terminal background via OSC 11.

## Install

```sh
./install.sh
```

Installs `~/.local/bin/vault`, `~/.local/share/applications/vault.desktop`, and `~/.local/share/icons/hicolor/256x256/apps/vault.png` (launches inside `vex` if installed).

## Usage

```sh
vault [--] [LEFT_DIR] [RIGHT_DIR]
```

Use `-h` or `--help` for options and `-v` or `--version` for the version.
In Vex, `Shift+drag` selects terminal text.
Terminals that forward `Shift+click` let Vault mark a range.

## Keybindings (Arrows + Emacs-ish)

| Key | Action |
| --- | --- |
| `Up`/`Down`, `C-p`/`C-n` | Move cursor |
| `Left`/`Right`, `C-b`/`C-f` | Parent directory / Enter dir or open file |
| `PgUp`/`PgDn`, `M-v`/`C-v` | Page up / down |
| `Home`/`End`, `M-<`/`M->` | First / last entry |
| `Tab`, `C-x o` | Switch active pane |
| `=` / `S` | Sync other pane to current dir / Swap panes |
| `~` / `G` (`C-x C-f`) | Jump to `$HOME` / Go to path |
| `Space` (`C-Space`) / `M-a` | Mark item / Mark all |
| `c` (`F5`) / `m` (`F6`) | Copy / Move to other pane |
| `r` (`F2`) / `+` (`F7`) / `n` | Rename / New dir / New file |
| `d` (`Del`, `F8`) / `D` | Move to Trash / Permanent delete |
| `e` / `o` | Edit with `$EDITOR`, otherwise `vmacs` or `vi` / Open with `xdg-open` |
| `w` (`M-w`) / `W` | Copy path / Copy `file://` URI to clipboard |
| `s` / `R` | Cycle sort (`Modified`/`Name`/`Size`) / Reverse |
| `t` / `b` | Toggle deep vs shallow mtime / Toggle skip build/cache |
| `g` / `.` | Toggle folders-first / Toggle hidden files |
| `/` (`C-s`) / `C-g` | Incremental filter / Clear filter or marks |
| `u` (`C-l`) | Refresh & rescan deep mtimes |
| `?` (`F1`) / `q` (`C-x C-c`) | Help / Quit |
