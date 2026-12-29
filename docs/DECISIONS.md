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
