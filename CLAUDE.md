# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Overview

sway-scratch is a Rust CLI tool that toggles named scratchpads in swaywm, starting the application if it isn't running yet.

## Commands

```bash
cargo build --release --locked            # Build release binary
cargo install --path crates/sway-scratch  # Install locally
cargo fmt --check
cargo clippy --workspace --all-targets --locked -- -D warnings  # --workspace because crates/docs isn't in default-members
cargo test --workspace --locked
cargo test names_match_exactly            # Single test
mkdir -p man && DESTDIR=man cargo docs    # Man pages; alias from .cargo/config.toml, DESTDIR must exist
```

CI runs all of these except the install, with the tests in an Arch container for a current sway.

- Unit tests (in `src/`) cover the decision logic.
- `crates/sway-scratch/tests/sway.rs` runs the real binary against a private headless sway per test. It needs sway, Xwayland, rofi and python with GTK 3. Without sway the tests pass as skipped, unless `REQUIRE_SWAY` is set (CI sets it).

To try something by hand without disturbing the live session, do what `Sway::start()` there does, and point **both** `I3SOCK` and `SWAYSOCK` at the headless socket: `swayipc` prefers `I3SOCK`, `swaymsg` uses `SWAYSOCK`. kitty doesn't open a window there. `swaymsg -r -t get_tree` shows the tree the code parses.

## Architecture

- `crates/sway-scratch/src/lib.rs`: only the clap CLI definition. It is a library so that `crates/docs` (man page generator, not shipped) can use it; doc comments there become both `--help` and man page text.
- `crates/sway-scratch/src/plan.rs`: pure logic. `plan()` turns a tree snapshot into a `Plan` (which scratches to hide, then hide/show/move to scratchpad/launch the target); `to_command()` turns that into one sway command string.
- `crates/sway-scratch/src/launch.rs`: per-target file lock in `$XDG_RUNTIME_DIR/sway-scratch/`, held after `exec` until the window appears (10 s limit), so repeated key presses don't start the app twice.
- `crates/sway-scratch/src/main.rs`: IPC and glue.

Version and package metadata are shared in the root `Cargo.toml` (`workspace.package`).

Non-obvious points:

- A scratch is showing if its id is in the `focus` list of `__i3_scratch` (workspace on output `__i3`) but not in that workspace's `floating_nodes`.
- The focused workspace comes from `get_workspaces`, not from a `focused` node in the tree: there is none while a launcher or other layer surface has the keyboard.
- Windows are matched in Rust and addressed by `con_id`. Sway's own `[app_id=...]` criteria are unanchored regexes and need quoting.
- Scratches showing on other outputs are deliberately left alone.
- `--resize` applies only when showing an existing scratch, not when hiding (it would fail) or on the initial launch.
- The tool never moves a newly started window to the scratchpad. The user's sway config must do that: `for_window [app_id=...] move scratchpad, scratchpad show`.
- Sway splits commands at unquoted `;` and `,`, also inside `exec`. Its parser differs from sh (backslashes escape inside single quotes, and `'\''` breaks it), hence `escape_exec()`.
- Release builds use `panic = "abort"`, so a panic dumps core; return errors instead.
