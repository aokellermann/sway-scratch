# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Overview

sway-scratch is a Rust CLI tool that toggles named scratchpads in swaywm, starting the application if it isn't running yet.

## Commands

```bash
cargo build --release                     # Build release binary
cargo install --path crates/sway-scratch  # Install locally
cargo fmt --check                         # CI check
cargo clippy --workspace                  # CI runs plain `cargo clippy`, which skips crates/docs (not in default-members)
```

There are no tests. Verify behaviour by running the binary inside a live sway session (it connects to `I3SOCK` if set, otherwise `SWAYSOCK`; override both to target a nested or headless sway, or commands hit the live session); `swaymsg -r -t get_tree` shows the tree the code parses:

```bash
cargo run -- show --app-id scratch_py --exec "kitty --class scratch_py -e python -q" --resize "set 90 ppt 90 ppt"
```

Man pages:

```bash
DESTDIR=docs cargo docs  # Alias from .cargo/config.toml; DESTDIR is required and must already exist
./docs.sh                # Man pages plus HTML in docs/ (needs pandoc)
```

## Architecture

- `crates/sway-scratch/src/lib.rs`: only the clap CLI definition. It is a library so that `crates/docs` can generate man pages from it; doc comments there become both `--help` and man page text. `Criteria` requires exactly one of `--app-id` (Wayland) or `--class` (Xwayland).
- `crates/sway-scratch/src/main.rs`: all the logic, in `show()`.
- `crates/docs/`: man page generator (clap_mangen). Its version is kept the same as the main crate's.

`show()` reads the sway tree once, then tries these in order, stopping at the first success:

1. One combined IPC command: hide every other scratch showing on the focused workspace, then `scratchpad show` the target. Only the last result is checked.
2. `move scratchpad` on the target, for a window that is no longer floating.
3. `exec` the `--exec` command.

Non-obvious points:

- Sway has no direct "is showing" flag: a scratch is showing if its id is in the `focus` list of `__i3_scratch` (workspace on output `__i3`) but not in that workspace's `floating_nodes`.
- Scratches showing on other outputs are deliberately left alone.
- `--resize` and centering are added only when the target is about to be shown; they would fail on a scratch being hidden. They are not applied on the initial `exec`.
- The tool never moves a newly started window to the scratchpad. The user's sway config must do that: `for_window [app_id=...] move scratchpad, scratchpad show`.
- In sway commands, `;` separates commands (each with its own criteria) and `,` separates actions sharing one criteria.
