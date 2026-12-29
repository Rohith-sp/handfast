# Progress

The full build brief is kept by the owner outside this repository.

## Phase 0: Investigate (done 2026-12-29)

- Development machine: Fedora 44, KDE Plasma 6.8.4 on Wayland, NVIDIA RTX 4050 plus AMD Radeon 760M/780M, one 1920x1080 display at scale 1.
- Name, scope, prior art, relay, encryption and Linux desktop access are settled, see `docs/`.
- Encrypted relay spike: passed on localhost.
- Portal spike: passed. It captured frames, moved the pointer and reused the saved permission.
- Untested: deployed relay, real phone, multiple monitors, fractional scaling, GNOME, X11, Windows, macOS.
- The throwaway spike code is in the owner's `../spikes` folder, outside this repository.

## Phase 1: Desktop crate (in progress)

Build packages on Fedora: `sudo dnf install pipewire-devel clang-devel`.

- Written: the `Desktop` interface, coordinate mapping, and the Wayland portal backend with capture, pointer, scrolling, keys, text and release of held keys.
- Unit tests pass for coordinate mapping, key codes and held-key tracking.
- Not run yet: the live test, which clicks a target in each corner and types text. It needs the owner to approve the permission dialog: `cargo test -p handfast-desktop --test live -- --ignored --nocapture`.
- Not built yet: windows, accessibility, lock screen detection, X11, Windows and macOS backends.
- Shortcuts use key positions from a US keyboard. Other layouts need the desktop's keymap.

Next step: run the live test twice, the second time to confirm that no dialog appears.
