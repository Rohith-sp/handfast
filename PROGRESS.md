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
- Accessibility passes its live test with a Qt window: reading controls, pressing a button, checking a box, focusing a text box and typing into it. Passwords, hidden and disabled controls are handled. The accessibility setting is off again afterwards. Reading KCalc and KWrite also worked, in 80 to 150 ms.
- Text typed right after a shortcut in a newly focused window could arrive first. Fixed by a longer wait, see decision 8.
- Lock screen detection passes its live test, which sets the login service's locked flag without locking the screen. A real lock and unlock on KDE also worked on 2026-12-29: handfast saw both within about 20 ms of KDE reporting them, refused to list windows while locked, images showed the lock screen and not the desktop, and the same session went on afterwards. Not tested: sending input after a real unlock, GNOME.
- The X11 backend passes all five live tests in a virtual X server with Openbox. Four of them passed again on 2026-12-29 after key codes moved to a shared module, without the lock screen test. The Wayland live tests have not been repeated since that move. Untested: a real X11 desktop, several monitors, other window managers, a second keyboard layout.
- Wayland dropped text longer than 254 bytes. Fixed, and all five live tests passed on Wayland on 2026-12-29 after the fix.
- `stops_at_the_lock_screen` failed twice in the last Wayland runs: once before the test waited for its window to be drawn, and once when the owner was typing. It passed the three runs after that.
- Run live tests on the real screen only after the owner says yes, and not while they are using the computer. Their typing goes into the test window.
- The saved permission survives a reboot. On 2026-12-29, after a restart, `clicks_corners_and_types` opened a session in 28 ms with no dialog and passed. This completes the Phase 1 exit test on Fedora KDE.
- Closing a session and opening another in the same process works. All live tests run in one process to cover it.
- CI passes on Linux, Windows and macOS, last checked with accessibility and before lock screen detection. It passed again on 2026-12-29 with the Windows and macOS backends.
- Untested: other display scales, several monitors, GNOME. For accessibility also Firefox, Chromium, Electron, GTK and Flatpak apps, and telling apart two real windows of one app.
- The Windows backend is written: screens, images, input, windows, controls and lock detection, see decision 17. On 2026-12-29 its four live tests and the pointer precision test passed on GitHub's Windows machine, which has a usable 1024x768 desktop. Untested: a real lock, several screens, other scales, and a real PC.
- The macOS backend is written, see decision 18. On 2026-12-29 its four live tests and the pointer test passed on GitHub's Mac. Untested: a real lock, a Retina screen, several screens, the permission dialogs, and a real Mac.
- Open problem on X11, found on 2026-12-29: in the virtual X server, Openbox sometimes takes every window out of its own list for up to about a second and then puts them back. The live tests `reads_and_invokes_controls`, `clicks_corners_and_types` and `controls_windows` then fail, in about a third of the runs. Skipping `types_many_different_characters` stopped the failures of `clicks_corners_and_types` in 18 runs. The cause is not known. Ruled out by tests: reused window numbers, a few changed key codes and single simulated key presses. The agent sends nothing while its window is missing. `tests/screen.rs` passed 20 of 20 runs.
- After held-key, image and worker code became shared, the live tests passed again on Windows and X11, without the lock screen test.
- Not built yet: window control outside KDE on Wayland.
- The future daemon must close the session when it receives SIGTERM. Otherwise accessibility stays on, see decision 12.
- Shortcuts use key positions from a US keyboard. Other layouts need the desktop's keymap.

Later phases: the owner wants the whole system to work by voice, see decision 16.

The Windows live tests run through the `Windows live tests` workflow, on pushes to the `windows-live` branch or by hand.

The macOS live tests run the same way, through `macOS live tests` and the `macos` branch.

Still open from Phase 1: window control on GNOME, the untested items above, and repeating the Wayland live tests.

## Phase 2: Agent core (exit test passed on 2026-12-31, on the `agent` branch)

Slices 1 to 5 are written: `handfast run "task"` works with a scripted model, including approvals in a pseudo-terminal and stopping by signal. The desktop tools of slice 4 pass their tests with a pretend desktop, see decision 23. On 2026-12-29 they also worked on real windows in a virtual X server: finding, moving and focusing windows, using controls, typing, clicking, images, and refusing a password box. This is `tests/screen.rs`, which CI does not run. Untested: a real model, and the desktop tools on Wayland, Windows, macOS and a real screen. The browser tools of slice 5 pass 9 tests in a real browser, without a window and in a virtual screen, see decision 24. CI runs them without a window. Slice 6 is written too, except for its checks with a real model. They come first in the exit test.

One commit for each slice, in this order:

1. `crates/policy`: actions, modes, the always-ask list, the blocklist, approvals and the audit log. Tools accept only a permit, which only this crate can create.
2. `crates/agent`: the task loop with shell and file tools. Test it against a scripted local server that speaks the OpenAI protocol, so the real provider crate and a hung model are covered. Enforce in code: evidence before "done", another route after two failures, limits on steps and spending.
3. `crates/daemon`: the `handfast` command with approvals, Ctrl-C and SIGTERM. The local server comes in Phase 3.
4. Desktop tools, tested with a pretend `Desktop`. Open the session only when one is used, so a shell task never shows the permission dialog.
5. Browser tools with a profile of their own.
6. Measuring and caching, see decision 25. Written on 2026-12-30 and tested with the scripted model. Still open, because it needs a real model:
   - Cache reads are above zero from the third step on.
   - A task with several images gives no error 400 with a Claude model.

The browser tools also pass their tests on Windows since commit "Give Chrome on Windows a plain profile path" (2026-12-30). Before, two tests failed there, `logins_stay_for_the_next_task` and `pages_cannot_trick_it`. Both had the same cause: handfast gave Chrome its profile as a `\\?\C:\…` path. With such a path, Chrome 159 saved no cookies and sent no message about a refused download. A small script in CI showed the same difference without handfast. Downloads were refused all along.

`zbus` was updated to 6.11.1 on 2026-12-30 because of RUSTSEC-2026-0740. The virtual X server test passed with it. The Wayland portal and window control on KDE use it too and were not tested again, because that needs the real screen. `cargo deny` runs only in CI.

Rules for the later slices. Slice 4 follows them:

- Typing into a terminal window gets around the shell rules, so refuse it or treat it as a command. Send no input while an approval is waiting, and never to the terminal that runs handfast.
- Check the active window again right before acting. A click on something unknown has to ask.
- Remove API keys from the environment of commands.
- Stop within 500 ms: call `release_all` at once and again when the current action returns, send text in small pieces, do not wait for `controls` or `invoke`, and end the whole process tree of a command.

The exit test is also the baseline for speed: write down the time, steps, tokens and cost of all five tasks.

Baseline so far, with `qwen/qwen3.8-27b` at Groq on the free plan. Most of the time is waiting for its limit of 7000 input tokens a minute, so these times say little about handfast. The whole time also has the waiting for approvals. Groq took nothing from its cache.

| Task | Date | Result | Whole time | Answers | Tokens in / out | Cost at the paid price |
|---|---|---|---|---|---|---|
| File: create a list, change it, check it | 2026-12-30 | done and checked | 80.6 s | 4 | 16105 / 157 | $0.0135 |
| Shell: make a folder, copy a file, prove both are the same | 2026-12-30 | done and checked | 68.7 s | 3 | 12277 / 238 | $0.0108 |
| Browser: search at Wikipedia by clicking and typing, open the article, find a year | 2026-12-30 | done and checked | 450.3 s | 11 | 58103 / 359 | $0.0479 |
| GUI: 12 × 34 in KCalc on the real KDE desktop, without images | 2026-12-31 | **wrong**: said 420, not 408 | 378.8 s | 11 | 50893 / 832 | $0.0440 |
| GUI again, with `nvidia/nvidia/nemotron-3.5-super-vl-120b-a12b` at NVIDIA through OmniRoute, `--mode full` | 2026-12-31 | done and checked: 408 | about 24 s | 11 | 47874 / 993 | free |
| Mixed, same model and mode as the row above: count lines in a file, find a year at Wikipedia, multiply in KCalc, save the result and check the file | 2026-12-31 | done and checked: 7556 | 33.7 s | 11 | 77747 / 1272 | free |

With this, all five tasks of the exit test have passed. The numbers of the mixed task are from the audit log. 39024 of its tokens came from the cache. Stopping within 500 ms was measured with a scripted model only.

The GUI task failed although every action worked. The model pressed "Five" in place of "Four", which are next to each other in the list, and then reported the result without noticing. The approval had shown "Five" too. The list itself was right, checked with KCalc on a virtual screen. handfast only answered "Sent" and repeated the list of windows. It now names what was used and shows which values changed, so a wrong button is visible at once, and repeats the windows only if they changed. The task has to be run again.

A second GUI run with `--mode full` failed on 2026-12-31 before it touched the calculator, so it has no row in the table. The model never called `list_windows`. It tried `wmctrl` and `xdotool` in the shell, wrongly decided that KCalc was not installed, and asked to install it with `sudo`, which failed, so nothing was installed. Then Groq's free limit of 200,000 tokens a day was used up. The instructions probably contributed: they named window tools that are hidden until `list_windows` is used, and never named `list_windows`. They now say where to begin, and to install nothing unless the task asks for it. Commands such as `xdotool` are now refused. The third run, with Nemotron 3.5 Super VL in place of Qwen, began with `list_windows`, pressed the right buttons and passed. The model changed at the same time as the instructions, so this does not show which of the two helped. Its time is the sum of the shown times, 20.9 s for the model and 3.3 s for the tools, and it had no approvals, so it cannot be compared with the rows above. From the fourth press on, 4336 tokens of each request came from the cache.

Stopping, measured on 2026-12-30 on Linux with the real program in a terminal and a scripted model: after Ctrl-C during `sleep`, handfast said "Stopped." and had ended within 5 ms in five of five runs, and the command was gone. Closing the terminal during a question used to leave handfast running with a busy processor core. It now ends within 5 ms too. Stopping during browser and desktop tasks with a real model is still open.

Seen with the real model: a command that works without any output, such as `sleep`, counts as unchecked, so the model spent two more answers and ran a pointless command to prove it. Since then, `sleep` counts as reading, and the result of a silent command says at once that a change should be looked at. The two tasks above were measured before that and before the smaller requests.

The smaller requests were confirmed at Groq on 2026-12-30: the first one had 1829 tokens instead of about 3900. Opening and reading example.com took 5.6 s with 4802 tokens in and 109 out. A search at Wikipedia found and opened the right article, and then failed, because the next request had 7159 tokens and the free plan allows 7000 a minute. handfast now cuts older results in such a case and asks again. With that, the same task passed at Groq.

In that run, the model answered twice more without looking, because the reminder did not say what to do. The reminder now names the tools. Links inside the same website are now shown without its name, which leaves more room for text. Both changes came after the numbers in the table.

After the exit test, before Phase 3, in this order:

1. Fix what the baseline shows to be slow. Candidates: safe groups of actions in one answer, and the fixed 300 ms waits. Done when the same five tasks still pass and the numbers before and after are written here.
2. Settings file and a mode for each tool group, decision 26. Written on 2026-12-30, before the exit test, because it needs no model key. Tests cover all three points. It was done when tests show that an unknown setting is refused, a project cannot supply settings, and no setting turns off the always-ask list.
3. Shortening long conversations, and looking before repeating an unclear action, decision 25. Written on 2026-12-30 with a scripted model, not tried with a real one. It was done when a scripted task longer than the model's limit finishes, and a command that timed out is not blindly repeated.
4. Optional checker, decision 27. Written on 2026-12-30 with scripted models, not tried with real ones. It was done when a scripted false "done" is caught, and two corrections are the most.

The exit test needs a model key from the owner, a spending limit, and a yes to use the real screen. CI also runs on the `agent` branch.

## Phase 3: Local website (planned)

Start with `docs/DESIGN.md`. It settles the shape, palette, type and motion of the mascot, a drop of black ink with two hands, see decision 31. A test page with every state except listening is in `web/site`. The owner rejected the first version, a ribbon, and has not judged this one yet. Its state always comes from this table:

| State | Comes from | What the mascot does |
|---|---|---|
| Idle | no task | Is itself, breathes and looks at the pointer. Fewer images a second when nothing happens |
| Thinking | request sent, no answer yet | Looks up, a hand at its chin, while drops of ink circle its head |
| Acting | `Doing` until `Finished` | Becomes a terminal and types, a stack of papers, a globe with its hands in orbit, or the pointer |
| Waiting for approval | an open approval | Turns amber, opens its eyes wide, holds up one hand and stays still, next to the exact action and target |
| Done | `Done` | Jumps once, smiles with its eyes and gives a thumbs up, and the evidence appears beside it |
| Unchecked | `Unchecked` | One eye narrow, a hand at its chin |
| Failed | `GaveUp` or an error | Turns red and melts into a puddle with crossed-out eyes |
| Stopped | `Stopped` | Turns grey and shuts its eyes at once, without an ending animation |
| Listening | the microphone is on | Moves with the real sound level. Only once voice is built, not on the test page |

An answer without changes returns to idle with the text in front. Every state is also shown in words.

Two more ideas for this phase:

- The live task view has a time line drawn from the numbers of slice 6: model time, tool time and cost for each step. The replay of Phase 5 uses the same line.
- The object does not restart between setup, main screen and a task. It is one continuous scene that can be interrupted at any point.

Done when, besides the exit test in the brief:

- The object holds the limits of decision 29 on the development machine, measured over a whole task.
- The owner has seen the mascot in every state and agreed to it.
- Touching the mascot never starts, approves or changes anything in a task, shown by a test.
- A click or key press shows a reaction within 100 ms, also while the model is working.
- Stop reacts in the interface at once and takes effect within 500 ms.
- Reduced motion, no WebGL, keyboard only and small windows were each checked with screenshots.

## Phases 4 and 5 (changes to the brief)

- Phase 4 starts with the video trial of decision 30.
- Phase 5 uses the MCP design of decision 28. Skills are folders with a readable text file, and are listed in the settings file.
