# Progress

The full build brief is kept by the owner outside this repository.

## Phase 0: Investigate (done 2026-12-29)

- Development machine: Fedora 44, KDE Plasma 6.8.4 on Wayland, NVIDIA RTX 4050 plus AMD Radeon 760M/780M, one 1920x1080 display at scale 1.
- Name, scope, prior art, relay, encryption and Linux desktop access are settled, see `docs/`.
- Encrypted relay spike: passed on localhost.
- Portal spike: passed. It captured frames, moved the pointer and reused the saved permission.
- Untested: deployed relay, real phone, multiple monitors, fractional scaling, GNOME, X11, Windows, macOS.
- The throwaway spike code is in the owner's `../spikes` folder, outside this repository.

## Phase 1: Desktop crate (not started)

Before building: `sudo dnf install pipewire-devel clang-devel`.

Next step: create the Cargo workspace with `crates/desktop`. Define the desktop interface and the pixel-to-input coordinate mapping with tests, then add the portal backend. Set up CI for Linux, Windows and macOS at the same time.
