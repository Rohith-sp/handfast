# handfast

An open-source desktop agent that works with any model and can be controlled from a phone. Read `PROGRESS.md` for status and the next step, and `docs/DECISIONS.md` before changing the design.

- Targets: Linux, Windows and macOS. Fedora KDE on Wayland is first because it is the only machine available for direct testing.
- Rust everywhere except the two browser interfaces.
- `cargo` is in `~/.cargo/bin`, which may not be on `PATH`.
- Never commit secrets. Mark untested things as untested.
- Do not add co-author or "generated with" lines to commits or pull requests.
- Port 8787, the default for `wrangler dev`, is used by another program on the development machine. Pass `--port`.
