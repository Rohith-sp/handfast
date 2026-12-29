# handfast

An open-source desktop agent that works with any model and can be controlled from a phone. Read `PROGRESS.md` for status and the next step, and `docs/DECISIONS.md` before changing the design.

- Targets: Linux, Windows and macOS. Fedora KDE on Wayland is first because it is the only machine available for direct testing.
- Rust everywhere except the two browser interfaces.
- `cargo` is in `~/.cargo/bin`, which may not be on `PATH`.
- Never commit secrets. Mark untested things as untested.
- Do not add co-author or "generated with" lines to commits or pull requests.
- Port 8787, the default for `wrangler dev`, is used by another program on the development machine. Pass `--port`.

## Commands

- `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace` must pass before each commit.
- `cargo clippy --workspace --all-targets --target x86_64-pc-windows-msvc -- -D warnings` checks the Windows backend from Linux. It needs `rustup target add x86_64-pc-windows-msvc` and cannot run tests. Use `aarch64-apple-darwin` for macOS.
- `cargo test -p handfast-desktop --test live -- --ignored --nocapture` takes over the real screen for about 10 seconds. Ask the owner first and wait for a yes. Never repeat it in a loop.
- To run those tests without touching the screen, use a virtual X server: start `Xvfb :97 -screen 0 1920x1080x24 -extension GLX` without `DISPLAY` in its environment, because the NVIDIA driver would connect to the server from inside and hang it. Then start `openbox` in it, set `DISPLAY=:97` and `QT_QPA_PLATFORM=xcb`, and unset `WAYLAND_DISPLAY`. Keep the normal session bus, a private one cannot start accessibility. This covers the X11 backend only. Leave out `stops_at_the_lock_screen`, which changes a flag of the real session.
- `cargo test -p handfast-agent --test screen -- --ignored` runs the agent's desktop tools in that virtual X server. It refuses to run on displays `:0` and `:1` and on Wayland.
- `cargo test -p handfast-agent --test browser -- --ignored` runs the browser tools in a browser without a window. With `HANDFAST_TEST_BROWSER_WINDOW=1` and `HANDFAST_TEST_BROWSER_ARGUMENTS=--ozone-platform=x11` it opens windows, so do that only in the virtual X server.

## Layout

- `crates/desktop`: the `Desktop` interface, and one backend per system. `src/linux` has the Wayland portal backend and the X11 backend. `src/windows` and `src/macos` have the other backends, the only places where `unsafe` is allowed. `holding.rs`, `polling.rs` and `worker.rs` are shared by several backends.
- `crates/policy`: decides what the agent may do, and keeps the audit log. Tools take a `Permit` that only this crate can create.
- `crates/agent`: the task loop, the model connection and the tools. `tests/task.rs` runs whole tasks against a scripted model server.
- `crates/daemon`: the `handfast` program. For now it has `handfast run`, which does one task in the terminal.
