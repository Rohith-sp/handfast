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
- The live test passed twice on 2026-12-29 at scale 1: a click in each screen corner, scrolling, Unicode text, a shortcut, and releasing a held key from another thread. Both runs reused the saved permission without a dialog and opened in under 40 ms.
- Window control on KDE passes its live test: list, focus, move, resize, maximize, restore, minimize, close. Listing takes about 10 ms.
- Closing a session and opening another in the same process works. Both live tests run in one process to cover it.
- CI passes on Linux, Windows and macOS. Windows and macOS have no backend yet, so CI only covers the shared code there.
- Untested: other display scales, several monitors, permission after a reboot, GNOME.
- Not built yet: accessibility, window control outside KDE, lock screen detection, X11, Windows and macOS backends.
- Shortcuts use key positions from a US keyboard. Other layouts need the desktop's keymap.

Next step: accessibility through AT-SPI: read the controls of a window and invoke their actions. Then lock screen detection, then the X11, Windows and macOS backends.
