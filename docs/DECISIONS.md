# Decisions

## 1. Linux, Windows and macOS are all release targets (2026-12-29)

The brief said to keep other systems behind an interface and not build them yet. The owner changed that on 2026-12-29: the product must work on every desktop OS.

- `crates/desktop` holds one interface with a backend per system: Wayland portals, X11, Windows and macOS. All other crates stay free of OS-specific code where a cross-platform library exists.
- Order: Fedora KDE on Wayland first, because it is the only machine available for direct testing. The other backends follow the same interface.
- CI must build and test on Linux, Windows and macOS from the first crate, so portability breaks show up early.
- Backends that have only passed CI are marked untested on real hardware in the README until someone runs them.
- Linux-only choices in the brief need cross-platform equivalents: the keyring, start at login, root prompts, trash, and packaging.

## 2. Prior art is reference only (2026-12-29)

`saadkamal/opensky`, `walidboulanouar/freefall`, `ramitbuilds/OpenSkydive` and `morluto/rea` are all MIT according to GitHub. No code has been reused so far. REA is a reverse-engineering tool. The brief forbids decompiling Skydive, so REA is not used on it.

Findings:

- OpenSkydive on Linux shells out to `grim`, `ydotool`, `wtype` and `xdotool`. Holding buttons and pressing shortcuts need X11.
- opensky disables its Linux accessibility adapter when it sees Wayland.
- freefall compares a 256x160 brightness grid to skip unchanged frames. An older 32x20 grid missed small changes such as typed characters.

License files read on 2026-12-29: all four are MIT.

## 3. Relay: Rust Cloudflare Worker with Durable Objects (2026-12-29)

The spike passed, so the `axum` fallback is not needed. Setup: `worker` 0.10.0, `wrangler` 4.177.0 running locally, headless Chromium loading WebAssembly, and a native Rust client. Each side connects outward to the relay.

| Check | Result |
|---|---|
| Noise handshake, browser to Rust | passed |
| Encrypted message and encrypted reply | passed, 2.6 ms round trip on localhost |
| Message after 15 s idle | passed, 5.0 ms. The room object was rebuilt, which shows hibernation and wake-up work |
| Wrong pairing secret | rejected during the handshake |
| Tampered message | rejected |
| Replayed message | rejected |
| 200 messages of 60 KiB, PC to browser | 12.3 MB in 2.55 s, with an unoptimized client |

Not tested: a deployed relay, a real phone, a mobile network.

Rules that follow from the spike:

- Every Durable Object must implement `websocket_close` and `websocket_error`. The default `websocket_close` panics, and that panic ended the whole local relay process and dropped every room.
- A Noise message is at most 65,535 bytes, so frames larger than that must be split.
- The relay crate contains no cryptography. It forwards bytes between the `pc` and `phone` sockets of a room.

## 4. Encryption: `Noise_XKpsk3_25519_ChaChaPoly_BLAKE2s` through `snow` 0.10.3 (2026-12-29)

The phone learns the PC's public key and a one-time secret from the QR code. XK sends the phone's own key encrypted, and psk3 mixes the one-time secret into the last handshake message. The same Rust code runs natively and as WebAssembly (142 KB before compression). Reconnection after pairing needs its own pattern, to be settled in Phase 4.

## 5. Free-tier limits for the relay (2026-12-29)

From Cloudflare's Durable Objects pricing and limits pages:

- 100,000 requests a day. Incoming WebSocket messages count 20 to 1, and outgoing messages are free. That allows about 2 million incoming messages a day.
- 13,000 GB-s of active time a day. Hibernating rooms are not charged.
- 32 MiB maximum received message. Free plans must use SQLite-backed objects.

Estimates: at 15 messages a second, the message limit allows about 37 hours a day. If a room is billed at 128 MB, the time limit allows about 28 hours a day of continuous streaming, shared across all rooms. One person streaming fits. A shared public relay for many users would not, so each user should deploy their own.

## 6. Linux screen and input: portals with PipeWire and libei (2026-12-29)

The spike passed on KDE Plasma 6.8.4 with `ashpd` 0.14.3, `reis` 0.7.1 and `pipewire` 0.10.1. One RemoteDesktop session carries both input and screen capture.

| Check | Result |
|---|---|
| Capture a frame | passed. 1920x1080 BGRx in shared memory |
| Move the pointer to 25% and 75% of the screen | passed. Captured frames show the cursor at 480,270 and 1440,810 |
| Permission survives a new process | passed. The second run used the saved token, showed no dialog and started in 10 ms |

Not tested: GPU buffers, fractional scaling, more than one monitor, GNOME, permission after a reboot, keyboard input, clicks.

Rules that follow from the spike and the portal documentation:

- Ask for persistence on the RemoteDesktop part of the session, never on ScreenCast.
- A restore token works once. Save the new one after every start, readable only by the user.
- The portal's `Notify*` methods cannot be mixed with libei in one session.
- Match the libei region to the video stream by `mapping_id`, then map coordinates through that region.

## 7. When each desktop backend is built (2026-12-29)

- Phase 1: Wayland portals, tested on KDE.
- After the Phase 1 exit test passes: X11, Windows and macOS behind the same interface.
- Shared crates must not depend on Linux-only libraries. The keyring needs a cross-platform choice in place of `oo7`.

## 8. Typing waits 120 ms after a key press or click (2026-12-29)

KWin sends typed text and key presses to apps through separate channels. Text sent straight after a shortcut arrived first in 12 of 12 trials. With a gap of 2 ms or more, the order was right in all 60 trials. The backend first waited 30 ms.

That was too short right after a window gets the focus. KWin delivered the first key press 63 to 66 ms late in 4 of 4 trials, while text took no longer than usual, so the text came first. In 6 more trials with a 120 ms wait the order was always right, with a key delay of up to 85 ms. This was measured with one Qt window, so the agent must still check the result of what it types.

## 9. Window control on KDE runs short KWin scripts (2026-12-29)

Wayland does not let an app manage other apps' windows, and portals do not cover it. KWin's scripting interface does. Each request loads a small script, KWin answers over D-Bus, and the script is removed.

- Answers count only when they come from KWin's own bus name and carry the current request's name.
- Values from outside, such as window ids, are quoted as JSON before they go into a script.
- Other desktops report that window control is missing.

## 10. Each portal session has its own D-Bus connection (2026-12-29)

`RemoteDesktop::new` in `ashpd` 0.14.3 keeps one connection for the whole process, tied to the async runtime that created it. A second session in the same process then hung forever. The backend passes its own connection instead.

## 11. Accessibility on Linux uses AT-SPI over plain D-Bus calls (2026-12-29)

`atspi` 0.30.0 needs zbus 5 and this project uses zbus 6, so it would add a second D-Bus library. The backend needs only a few calls and makes them directly.

- Qt answers requests for one property at a time, not for all of them, and its control cache was empty. The backend walks the tree instead.
- Qt calls a password box `text`. Only the role number tells it apart. Password contents are never returned, not even as dots, because those show the length.
- Positions are left out. On Wayland, Qt reports them relative to its own window.
- A window is matched by process, then by title. If two windows of an app cannot be told apart, the request fails instead of guessing.
- An action is never repeated automatically, because an app can act without answering in time.

## 12. Accessibility is switched on only while handfast uses it (2026-12-29)

Apps share their controls only while the desktop's `IsEnabled` setting is on. The owner agreed that handfast turns it on at the first read and restores it when the session closes. It stays on if a screen reader has started in the meantime.

- The desktop saves this setting (`toolkit-accessibility` in GSettings). If handfast is killed, it stays on, even after a reboot, and the next session sees it as already on and leaves it that way. To turn it off by hand: `gsettings set org.gnome.desktop.interface toolkit-accessibility false`.
- Chromium and Electron apps may look at the separate screen reader setting. handfast does not change that one, because it could start a screen reader.

## 13. A locked screen stops everything except images and releasing keys (2026-12-29)

The lock state comes from `LockedHint` in systemd's login service. KDE and GNOME are both meant to set it, so one check should cover both. Signals keep it current, so input does not wait for a query.

- While locked, input is refused, so typed text cannot land in the password box. Held keys are released when the lock starts.
- Reading windows and controls is refused too. Otherwise someone could read what the lock screen is hiding.
- The lock state arrives a moment after the lock itself, so input sent in that moment is not stopped.
- On Linux systems without this service, `locked()` fails and nothing is held back.

## 14. X11 backend: `x11rb`, XTEST and window manager requests (2026-12-29)

It is used when `WAYLAND_DISPLAY` is not set and `DISPLAY` is. Tested only in a virtual server (Xvfb 21.1.26) with Openbox 3.6.1, at 1920x1080 on one screen.

- Characters that the active layout has are typed with their own keys. Others are put on unused key codes, because X11 can only press keys. Doing this for every character lost text in a Qt window, since each change makes apps read the whole keyboard again.
- Those key codes are made unused again when the session closes. If handfast is killed they keep their meaning until the layout is set again.
- Openbox places a window wrongly when asked for the position of its outer corner, so the backend gives the position of the inside.
- Changes on screen are found by comparing images every 30 ms. One frame takes about 15 ms in a release build. The DAMAGE extension would be cheaper if this turns out to matter.
- Desktops that do not report their lock state to the login service, which may include plain window managers with their own screen lockers, are not covered by decision 13.

## 15. Text on Wayland is sent in pieces of at most 254 bytes (2026-12-29)

This is the input protocol's limit. A 340-byte text was dropped without an error in 4 of 4 runs.

## 16. The whole system can be used by voice (2026-12-29)

The owner asked for this on 2026-12-29. The brief already had push-to-talk on the desktop and phone, with local Whisper by default. This widens it: everything handfast can do from its interface should also be possible by voice, including starting a task, answering its questions and stopping it.

The owner agreed to these limits on 2026-12-29:

- Push-to-talk works everywhere. A wake word is optional, only on the PC, and off by default, because it keeps the microphone on. A phone web app cannot reliably listen in the background.
- "Stop" always works by voice. Risky actions, such as deleting, paying or sending, need a tap or key press, because another person or a playing video could approve them by voice.

## 17. Windows backend: plain Win32 calls through the `windows` crate (2026-12-29)

Tested only on GitHub's `windows-latest` machine on 2026-12-29, with one 1024x768 screen: the live tests for clicks, text, windows and controls passed. It needs Windows 10 version 1703 or later.

- `unsafe` stays forbidden in the workspace. `crates/desktop` has its own lint settings, because every Win32 call is unsafe. Only `src/windows` and `src/macos` allow it, and Clippy requires a comment on each block.
- Images come from GDI, compared every 30 ms like on X11. Desktop Duplication would be faster, but needs a graphics device and handling for its loss.
- Each call switches its thread to real pixels, because the setting belongs to a thread and any thread may call the backend.
- Keys are sent as scan codes, so `Key::Character` means a place on a US keyboard, as on Linux. Text is sent as Unicode and does not depend on the layout.
- The session service (WTS) reports the lock state. It is read before each input. While keys are held, a thread also checks every 50 ms and releases them when the lock starts.
- Windows keeps apps away from the lock screen. `frame` fails there, unlike on Linux, and never returns an older image. A release can be ignored as well, so everything that was held is released again after the unlock, before any new input.
- Windows lets a program take the focus only after input, so focusing a window first sends an empty mouse event.
- Suspended store apps and windows on other virtual desktops are not listed.
- UI Automation runs on its own thread, because an app that hangs can block it. The names of actions are fixed, such as `Press` and `Toggle`. The kind of a control is in the user's language.
- Whether a control is a password box is checked before its value is requested. The text of a document is left out if there is a password box in it. This relies on apps marking those boxes.

- Windows maps 65536 pointer steps onto the width of all screens. With that, the pointer landed on the exact pixel in every column and row, by comparing with `GetCursorPos`.

Not tested yet:

- A real lock: whether it is noticed, and whether keys held during it are up after the unlock.
- Several screens, and screens that are not at 100%.
- A real Windows desktop with a person's apps.
- Browsers do not show password contents, not even as dots.

Known limits: Windows blocks input to programs that run as administrator, without always reporting it. It also blocks access to its own permission prompts. Store apps can appear under the name `ApplicationFrameHost`.

## 18. macOS backend: ScreenCaptureKit, Quartz events and the accessibility interface (2026-12-29)

Tested only on GitHub's `macos-latest` machine on 2026-12-29, with one 1024x768 screen: the four live tests and the pointer test passed. It needs macOS 14 or later.

- Images come from ScreenCaptureKit, because Apple deprecated the older calls. They are compared every 30 ms like on X11 and Windows.
- The user must allow screen recording and accessibility in the system settings. macOS keeps these permissions, so `state_dir` is not used.
- Two parts are not in Apple's documentation. `_AXUIElementGetWindow` gives the number of a window, because nothing public tells apart two windows with the same title. `CGSSessionScreenIsLocked` gives the lock state. A macOS update could break either.
- `Key::Meta` is Command and `Key::Alt` is Option. Shortcuts are not translated, so the agent must use Command on macOS.
- Each event names the held modifier keys, and clicks carry their count, because apps read both from the event.
- macOS has no maximized state. The backend fills the screen below the menu bar and remembers the area from before. It covers the Dock.
- Qt does not mark password boxes, it only describes them as "secure text field". The backend checks for that and for values made of dots. If macOS runs in another language and an app returns the password itself, it would be read.
- Controls that are scrolled out of view are listed too, because macOS does not say which ones are visible.

Not tested yet: a real lock, a Retina screen, several screens, the permission dialogs, double clicks, and a real Mac with a person's apps.

## 19. Backends share the code for held keys, images and app requests (2026-12-29)

`holding.rs` releases held keys at a lock and again after the unlock, on Windows and macOS. Its tests use a pretend system, so they run everywhere. `polling.rs` finds changed images on X11, Windows and macOS. `worker.rs` runs requests to apps on their own thread with a time limit, on Windows and macOS. The Wayland backend gets events instead and does not use them.

## 20. The policy crate gives out permits (2026-12-29)

- Tools take a `Permit`, and only `crates/policy` can create one. A permit is for one action and is used up by it. Approvals run out after five minutes, and everything is checked again when the user says yes.
- Risks that the model reports can only make a decision stricter.
- A list of bad shell commands can never be complete. Only commands that the parser fully understands, and that are known to read or to make a small change, run by themselves in Auto mode. Substitutions, variables, interpreters, `cd`, patterns such as `*.txt` and anything else unclear ask in every mode, also in Full. `git status` asks in Auto, because the settings of a repository can name programs that it runs.
- Programs that press keys or change windows, such as `xdotool`, `wmctrl` and `ydotool`, are refused in every mode, because they would get around the rules for windows. The refusal names `list_windows`. This is a list of names, so a renamed copy or a script that the owner approves can still do it.
- In Full mode, unknown programs with plain arguments run without asking, as the brief wants. Such a program can still do harm, for example a build script, so Full is not a sandbox.
- Every Windows shell command asks for now, because the parser only knows `sh`.
- Keys, password stores, browser profiles and handfast's own files are off limits, and approval does not change that for the file tools. For shell commands it only covers paths that the command names.
- Everything in hidden folders below the user's folder, and in `Library` and `AppData`, counts as private: reading there asks because of keys, and writing asks because programs start from there. No list could name every such file.
- Moving, trashing and deleting a link means the link, not its target.
- Every decision is in the audit log before anything happens. If the log cannot be written, nothing is done. Known secrets and common key formats are hidden in it, but no pattern finds every secret.

## 21. The task loop (2026-12-29)

- A task ends as done only if something was changed. If the model answers and nothing was changed, the result is an answer, whatever it claims.
- When the user says no, the same action is not asked again in this task.
- Models are reached through `genai` 0.7, which covers every provider in the brief and other services that speak the OpenAI protocol. `rig` was the other candidate, but it brings an agent framework of its own.
- An answer without a tool call ends the task. If the last change was not followed by a result that shows the current state, handfast asks the model to check twice, and then reports the task as unchecked. This only proves that the model looked, not that it judged correctly.
- After two failures in a row the model is told to try another way. An action that failed twice is not done a third time in the same form until something else was changed, and eight failures in a row end the task.
- A task asks the user to go on after a number of steps, and when its estimated cost reaches the limit. If the provider does not report how much was used, it asks after every answer.
- Dropping the work stops it. A command runs in its own process group, or job object on Windows, and everything in it ends with the command. A program that starts its own session gets away on Linux and macOS.
- Commands do not get environment variables with names like KEY, TOKEN or PASSWORD.
- `genai` uses rustls on Linux, and the TLS of the system on Windows and macOS. This way both can be checked from Linux.
- Not built yet: background commands, and shortening of long conversations.

## 22. The command line (2026-12-29)

- `handfast run` does one task. The model is chosen with options or `HANDFAST_` variables. The key comes from an environment variable, because other programs can see arguments. Saving keys comes with the setup page.
- Only a key press in a real terminal can approve. Keys pressed before the question, or in its first half second, are ignored.
- Commands run in a session of their own without the terminal, so they cannot answer or fake a question. Text from the model, files and commands is marked on every line, and control characters are shown as text.
- A command that starts in the home folder itself asks in every mode if handfast does not know that it only reads, because there are keys below that folder. Work in a project folder.
- In Full mode, a program could still read the key from the memory of handfast, which belongs to the same user.

## 23. Desktop tools (2026-12-29)

Tested with a pretend `Desktop` and in a virtual X server, not on a real screen or with a real model.

- Every input names a window that the model has seen. Approvals happen in a terminal, which is then in front. So handfast brings the window to the front itself, waits until it is there, and sends nothing if the window has another title, app or process by then.
- Terminals and launchers get no input, not even with approval, because that would get around the rules for commands. On Linux this includes every window whose process started handfast. Apps with a terminal inside, such as code editors, ask in every mode.
- Password managers and permission dialogs cannot be read. No image is taken while one is open and not minimized. If the desktop cannot list its windows, as on GNOME with Wayland, there are no images and no input.
- These rules go by the names of apps, so an unknown password manager or terminal is not recognized. Words on a control, such as "Delete", add a risk, but only in English.
- A click always asks, because nothing tells what is at that place. Right before it, the screen around the place is compared with the image that the model saw. An open menu usually closes while the user answers, so clicks do not work in menus. Use controls or keys there. Enter, Space and pasting ask as well. Shortcuts that can belong to the system are refused.
- handfast does not type into a password box that the app marks as one. If it does not know which box has the focus, it asks in every mode, and the user sees the text. The audit log has only the length of the text.
- The session opens when the model first looks at the desktop. If the user says no to the permission dialog, it is not shown again in this task.
- A stop releases all keys at once and again when the current action returns. Text is sent in pieces of 50 characters, with a check for a stop and for the active window before each.
- At the end the session is closed before the program exits, with a limit of 6 seconds, so that accessibility is turned off again.
- Images are shrunk to at most 1568 pixels on the longer side and 1568 squares of 28 pixels, the limits of Claude's standard resolution on 2026-12-29, and sent as PNG. A provider that shrinks them further would make clicks miss. This was not checked for others. Only the newest one stays in the conversation. They go to the model's provider with everything else that is on the screen.
- `--no-images` is for models that cannot see. They get no images and cannot click.
- After an input, the model gets the name of what was used and the new values of controls that it has seen in this window, at most five. This makes mistakes visible, but it does not count as checked. The list of windows follows only if it changed.
- After an input that failed, the other inputs in the same answer are not done.
- On Linux an app can be started with `setsid -f` in a command. It then keeps running after the command and after a stop.
- Not built: dragging, the clipboard, and starting apps on Windows and macOS.

## 24. Browser tools (2026-12-29)

Tested in Chromium 159 on Fedora, without a window and with one in a virtual X server, on local pages and a few public ones. Not tested with a real model or on the real screen.

- handfast starts an installed browser of the Chromium family with a profile of its own, in `browser` below its data folder. The file tools cannot reach it. `chromiumoxide` only connects: handfast starts the process itself, so that a stop ends the whole process tree and the browser gets no keys. It never downloads a browser. Firefox does not work.
- The window is visible, so that the user can watch. Logins stay for later tasks. A task cannot wait for a login: the user runs `handfast browser` before, which opens the same profile without any control by handfast.
- On Linux the browser would encrypt cookies with a key from the wallet, and loads no page until the wallet answers. That took 3 to 12 seconds here, or longer if it is locked. So handfast uses `--password-store=basic`. The price: whoever can read the user's files can read these logins. The folder is only open to the user.
- The page is read by a script in an isolated world, which the page's own scripts cannot see. It gives each link, button and field a number that is never used again. Right before an input, handfast checks that the element still has the same page, name, type and target, and that nothing lies over it.
- Links inside the same website are shown to the model without the name of the site, because full addresses took much of the space. Approvals still show the whole address.
- Every page tool returns the page as it is after the action, from near the element that was used. This counts as looking at the result only if that element is in it, or the whole page. Opening a page and going back do not count as a change, so a task that only did this ends as an answer.
- Only `http` and `https` can be opened. Addresses on this computer and the local network ask in every mode. If a page leads there by itself, handfast leaves it and shows nothing, but the request has been made by then. A public name that points to a local address is not recognized.
- Opening a page counts as a small change, so Auto mode does it without asking. An address can carry data out, so addresses above 300 characters ask. Shorter ones can still carry something. `curl` stays stricter, because a page tool can do the same job with fewer powers.
- Links follow the rules for their address, and ask if their words tell of a risk. In long names only the first word counts, because most are headlines. Buttons and fields follow those for desktop controls: they ask in Auto, and in every mode if their words tell of a risk. A script on a page can make a harmless name do anything, so this is no protection from a hostile page. Enter always asks.
- handfast does not fill in passwords and one-time codes, and does not show them to the model. Card fields count as payment.
- Messages of a page are answered with no, except when leaving a page. Downloads are denied. Pages with bad certificates are not opened.
- The browser is controlled through a port on this computer with a random number. Other programs of the user, and other users of the computer who find it, could connect to it while a task runs. handfast's own browser may not open it, but a command could.
- If handfast is killed with SIGKILL, the browser stays open, and has to be closed before the next task can use it.
- Some sites refuse automated browsers or ask for proof of being human, such as DuckDuckGo in a test. handfast does not try to get around that.
- Not built: downloads, uploads, frames, images of a page, dragging, and keys other than Enter.

## 25. Speed: measure first, then cache (2026-12-30)

Measuring, caching, skipping equal images, shortening and looking before repeating are built and tested with a scripted model that speaks the protocols of OpenAI and Anthropic. No real provider has been used yet, so no gain is measured. The rest of the list is planned.

- The audit log has the milliseconds of every model answer and every action, without the time spent waiting for approval, and the tokens of every answer: read, from the cache, put into the cache, and written. The terminal shows them too.
- The log also has a start entry with the model for each task, and an end entry with the outcome, the whole time and all tokens. That time includes waiting for approvals.
- handfast marks up to four places for the cache, as many as providers allow: the system prompt, the message before the current image, the newest tool results, and the last marked place that has not changed since the request before. The last one is needed because Anthropic looks back at most 20 places from each mark. Without marks, `genai` 0.7.7 turns caching off for GPT-5.6 and later. Gemini and older OpenAI models cache by themselves and ignore the marks.
- When a new image arrives, handfast replaces the old one with a line of text. This loses the cache from that place on. The rule stays for now, because old images confuse the model. Anthropic's documentation says that a changed image affects the cache of the messages, so the real effect must be measured. If it is poor, images are removed several at a time instead.
- Claude models from version 5.5 on check that a thought still follows the same messages, and can refuse a request with error 400 otherwise. So when an image is replaced, the thoughts after it are removed, for every model with `claude` in its name. Anthropic describes this for some thinking settings, and its own way needs a beta setting. Whether it works with the default setting is not tested. Other models keep their thoughts, because Gemini can need them.
- The budget counts writing to the cache at 1.25 times the input price, as at Anthropic and OpenAI. Reading counts at 0.1 times for Claude models and at the full price for others, unless `--cached-price` is given. So an unknown price is never counted too low. In `genai`, the input tokens include the cached ones for Anthropic, OpenAI, Gemini and Ollama. This was read in its source.
- Fewer answers from the model save more than faster tools. The loop already does several calls of one answer in order, so the instructions should ask for safe groups of actions with one look at the end. Reading in parallel saves little and is not planned.
- The fixed waits of 300 ms after browser and desktop actions stay until they are measured. Without them, handfast could read the page from before the action, or miss that the screen changed. They may become a wait for a seen change. Only pure reads may skip them.
- An image with exactly the same pixels as the last one is not sent again. The model gets a line saying so. A changed clock or blinking cursor is enough for a new image.
- The tools for pages and windows are only offered after the first use of `open_page`, `list_windows` or `look_at_screen`, because such work begins with one of these anyway. This made the first request of a model without images 5819 bytes instead of 12441. When the tools change, the cache starts again, at most twice in a task. Whether Claude accepts older thoughts after that is not tested.
- When a conversation has more than about 100000 tokens, or the number in `context`, handfast asks the same model for a summary: what the task needs, what the results have shown and where, the current state and what is left. The task itself stays word for word, and so does the current image. handfast adds its own record of the newest 40 changes and how they ended, so the model cannot get that part wrong. What the user said no to and whether the last change was checked are kept in the code, not in the summary.
- If a request is refused because it is too long, handfast cuts all results before the newest to 300 characters and asks again. If that is not enough, it cuts the newest to 4000. After that the task ends with the error. The model is told what was left out. This also covers plans that allow fewer tokens a minute than the model can read.
- The full text goes into the audit log, without images and with known kinds of secrets hidden. Only the user can read that file. It can hold private text from files and pages, and nothing removes old entries yet.
- The number must be well below what the model can read, because handfast does not ask the provider for its limit. A small local model needs a lower one. The summary costs one request and counts as a step. How good real summaries are is not tested.
- If it is unclear whether an action happened, for example after a timeout, exactly the same call is refused until something has shown the state. The code checks this for commands that took too long, for deleting, and for failed browser and desktop actions. Any successful look counts, also at something else, and a call that is only slightly different is not recognized.

## 26. One settings file (2026-12-30)

Built on 2026-12-30 for what exists so far: the model, limits, modes and the browser program. The rest is added with its feature. The owner wants handfast to be fully customizable. An example:

```toml
[model]
provider = "openai"
name = "the-model"
key_variable = "MY_KEY"   # the name of the variable, never the key itself
input_price = 1.0         # for a million tokens
output_price = 4.0
context = 100000            # shortens longer conversations, in tokens

[checker]                 # optional, looks at the work at the end
provider = "anthropic"
name = "another-model"
key_variable = "OTHER_KEY"
input_price = 1.0
output_price = 4.0

[limits]
steps = 40
spend = 0.5

[modes]                   # watch, ask, auto or full
shell = "ask"
browser = "auto"
```

- `settings.toml` in handfast's configuration folder. Options on the command line come first, then environment variables, then the file, then the defaults. An unknown setting is an error that names it. The website edits the same file.
- It holds: models, spending and step limits, a mode for each group of tools, MCP servers, skill folders, the user's own instructions, shortcuts, and the look. The look covers accent color, motion, quality and sound. A setting is added together with the feature it belongs to, never before.
- Tool groups are shell, files, browser, desktop and MCP. Each can have one of the four existing modes. `--mode`, or a mode chosen for a task, applies to all groups in that task.
- No setting can turn off the always-ask list, the blocklist, permits or the audit log.
- Settings are read only from the user's own folder, never from a project, a skill or a web page. The agent cannot read or change the file. Keys do not belong in it, they go into the keyring.
- What is under `[model]` belongs together. If an option names another service or address, nothing else from there is used, so that no key goes to the wrong service. If it names another model of the same service, the prices are not used, and a spending limit without prices is an error.
- The groups do not limit each other. With `files = "watch"`, a command in the shell can still change files, unless `shell` is limited too.
- If the file is a link, the agent cannot read or change the file it leads to either.
- A task keeps the settings it started with. Changing to a stricter mode and stopping work at once.

## 27. One model by default, with an optional checker (2026-12-30)

Built on 2026-12-30 and tested with scripted models only. How well a real model checks is not known. This replaces the planner, eyes and quick roles of the brief.

- One model does the task. A second one can be set as checker, with `[checker]` in the settings file. It has no tools and runs each time the model says it is done, also if nothing was changed, because that can be a false "done" too.
- It gets the task, handfast's own record of the newest changes, the conversation with the results, the last answer, and the current image if it can see images. Of a long conversation it gets the last 60000 characters. After shortening, the older part is the model's own summary, which is weaker evidence.
- The checker can be another service, so this data goes there too. Known kinds of secrets are hidden first, but private text from files and pages is not, and an image cannot be cleaned.
- Only the exact word `CONFIRMED` confirms. Any other answer counts as a gap. If the checker cannot be reached, the task is reported as unchecked, because the work itself is done.
- The checker never gets the main model's key unless provider and address are the same. With a spending limit, its prices must be set as well.
- If the checker finds a gap, the task goes on, at most twice. After that it is reported as unchecked. The model is told that the checker can be wrong and cannot give it new tasks. The checker can never approve an action, and its cost counts toward the limit.
- Reason: a cache belongs to one model, so changing models at each step can cost more than it saves. NVIDIA's NOCA uses a planner, executors and an assessor, but publishes no numbers in the documents we read that show what the split gains. More roles come only if measurements on our tasks support them.

## 28. MCP tools are found by searching (2026-12-30)

Planned for Phase 5. Adding tools during a task changes the tool list, which loses the whole cache. So the model always has the same two tools: one searches the MCP tools and returns their descriptions, the other calls one. Each call goes through the policy, with the real server, tool and arguments in the approval. A server's claim that a tool only reads is not trusted.

## 29. The website draws with WebGL 2 first (2026-12-30)

Not built yet. WebGPU on Linux was still in progress in Chrome and Firefox in the sources we found, and those are a year old. Fedora is the first target, so the signature object must look complete in WebGL 2. WebGPU may be added if it is measurably better.

- Target: 60 images a second on the Radeon 760M/780M of the development machine, with at most 8 ms of graphics time for each. If it takes longer, quality goes down in steps: lower resolution of the object, then a simpler shader, then a still image. Text and controls are never scaled down.
- The interface works before the 3D part has loaded, and without it.
- The object shows only real states, see `PROGRESS.md`. Model answers are streamed from Phase 3 on, because the interface then reacts at once. This hardly makes tasks faster.

## 30. Phone video is decided by a test (2026-12-30)

Phase 4 starts with a trial of H.264 through WebCodecs against JPEG or WebP images, both over the relay. Support is tested on the phone itself, not guessed from its version. Open questions: which H.264 encoder can be used and shipped on Fedora, and the delay on a real mobile network. The delay of WebRTC was not researched. The limits in decision 5 still apply.

## 31. The mascot is a drop of black ink with two hands (2026-12-30)

A test version is in `web/site`, on a page that also introduces the project. It is not connected to the agent. The owner asked for a modern, unique and interactive mascot. It is the signature object of the brief, not a second figure next to it, because two would compete for attention and graphics time.

The first version was a ribbon without a face that tied a knot when a task was done. The owner saw it and rejected both the ribbon and its logo as too strange and too weak, but liked that it changes with the state. So the character is new and the changing stayed.

- It is glossy black ink with bright eyes and two free hands, in front of one strong color. It turns into what handfast is doing: a terminal, a stack of papers, a globe or a pointer. The table in `PROGRESS.md` has every state.
- The logo is its face on a colored disc, drawn flat. The app icon, the tray icon and the loading sign are to be made from it.
- There are three heads: ink drop, cat and robot. The owner has not chosen the standard one yet; the ink drop is used until then. The page also offers five colors and a setting for how lively it is. In the product, the settings file does this and can also turn it off.
- The page around it belongs to it: panels are the same glossy black, and the whole screen takes the color of the state. A new color spills out from the mascot like ink. It leaps from one part of the page to the next. Reduced motion leaves all of this out.
- Setup, not built yet: it starts asleep. A connected model opens its eyes, and permissions give it its hands. A paired phone brings a second, small drop.
- Interaction: it looks at the pointer, can be poked and stretched, and springs back. All of this is play: it never starts, approves or changes a task. While an approval is open or a task was stopped, it does not react to play, so that nobody takes a touch for an answer. Approval stays a separate, labeled button.
- It never covers text, asks for attention, or talks. It does not pretend to have feelings about the user. Everything it shows is also there in words.
- Reduced motion shows one still pose for each state. Without WebGL 2 it is a flat face, which can also serve the phone.
- It is drawn by one shader without a library, and lowers its own resolution when images take too long. It must keep to the limits of decision 29. That has not been measured on a real graphics card or a phone, only looked at with software drawing.
