# handfast

**Tell your computer what to do. Use any model. Keep a hand on it from your phone.**

[![CI](https://github.com/Rohith-sp/handfast/actions/workflows/ci.yml/badge.svg)](https://github.com/Rohith-sp/handfast/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

handfast is an open-source desktop agent written in Rust. You give it a task by text or voice, and it works through your shell, files, browser and apps to get it done. You can watch, approve or stop it from your phone, even when the phone and the PC are on different networks.

> **Status: early development.** There is nothing to install yet. The desktop control layer works on Fedora KDE and passes automated tests on X11, Windows and macOS. The agent, web interfaces and relay are designed but not built. [PROGRESS.md](PROGRESS.md) has the details.

[Features](#planned-features) · [Architecture](#architecture) · [Safety](#safety) · [Platforms](#platforms) · [Development](#development) · [Roadmap](#roadmap)

## Planned features

- **Work with the model you choose.** OpenAI, Anthropic, Google Gemini, OpenRouter, any OpenAI-compatible server, or local models through Ollama and LM Studio.
- **Pick the most reliable way to act.** Shell and files first, then the browser, then accessibility actions. Screenshots with mouse and keyboard come last.
- **Follow you to your phone.** Scan a QR code to pair. Then send tasks, see the screen, take control and approve actions from a web app.
- **Learn tasks.** Show it something once and keep it as an editable skill. Schedules, watchers and MCP servers are planned too.
- **Set up in a local web page.** No cloud account and no email.

## Architecture

handfast is one program on your PC. Every action the agent proposes passes through the policy engine before it reaches a tool. Stop has its own path, so it works even when the model or the relay hangs.

```mermaid
flowchart TB
    subgraph remote["Your phone"]
        phone["Phone web app<br/>tasks, live view, approvals, stop"]
    end

    subgraph cloud["Your Cloudflare account"]
        relay["Relay<br/>forwards encrypted bytes, stores nothing"]
    end

    subgraph pc["Your PC"]
        web["Local web app<br/>setup, tasks, history"]
        subgraph binary["handfast, one Rust program"]
            daemon["Daemon<br/>local server, remote connection, storage"]
            agent["Agent<br/>task loop, tools, skills"]
            policy["Policy engine<br/>modes, approvals, blocklist, audit log"]
            tools["Shell, files, browser, MCP"]
            desktop["Desktop interface<br/>screen, input, windows, controls"]
        end
        systems["Wayland portals · X11 · Windows · macOS"]
    end

    model["Model provider<br/>hosted or local"]

    phone <-->|"end-to-end encrypted"| relay
    relay <-->|"end-to-end encrypted"| daemon
    web <-->|"localhost only"| daemon
    daemon <-->|"tasks and results"| agent
    agent <-->|"prompts and replies"| model
    agent -->|"proposed action"| policy
    policy -->|"allowed"| tools
    policy -->|"allowed"| desktop
    policy <-.->|"approval"| daemon
    daemon -.->|"stop: release all keys"| desktop
    desktop --> systems

    classDef progress fill:#1a7f37,stroke:#116329,color:#ffffff
    classDef planned fill:#eaeef2,stroke:#8c959f,color:#24292f,stroke-dasharray:4 3
    class desktop,systems progress
    class phone,relay,web,daemon,agent,policy,tools planned
    style model fill:#ffffff,stroke:#8c959f,color:#24292f
```

Green parts are being built now. Dashed parts are planned.

| Part | Job | State |
|---|---|---|
| `crates/desktop` | Screen capture, input, window control and accessibility behind one interface | in progress |
| `crates/protocol` | Messages, pairing and encryption, shared by the PC and the phone | planned |
| `crates/policy` | Autonomy modes, approvals, blocklist and audit log | planned |
| `crates/agent` | Task loop, model providers, tools and skills | planned |
| `crates/daemon` | Local server, storage, remote connection and command line | planned |
| `crates/relay` | Cloudflare Worker that connects the phone and the PC | planned |
| `web/desktop`, `web/phone` | The two browser interfaces | planned |

The PC and the phone both connect outward to the relay, so there is no port forwarding or VPN. The relay cannot read what passes through it. You deploy your own on Cloudflare, and the free plan should cover one person.

## Safety

An agent that controls your computer has to be easy to stop and hard to hijack. The rules will be enforced in code, not only in the model's prompt.

- Four modes: Watch, Ask, Auto and Full.
- Some actions need your approval in every mode: payments, sending messages, permanent deletion, entering credentials, changing security settings, installing software, running as root, and running downloaded scripts.
- Text found in web pages, files and emails is treated as data. It can never approve an action.
- Remote access is off until you turn it on, and you can revoke any phone.

## Privacy

There will be no telemetry. Two kinds of data will leave your machine: prompts and screenshots go to the model provider you choose, and encrypted traffic goes through your relay if you turn on remote access. With a local model and remote access off, neither applies.

## Platforms

| System | Status |
|---|---|
| Linux, KDE Plasma on Wayland | works, tested on Fedora 44 with one screen at scale 1 |
| Linux, X11 | written, tested only in a virtual X server |
| Linux, GNOME on Wayland | untested, and window control is missing |
| Windows | works in automated tests on Windows Server, untested on a real PC |
| macOS 14 or later | works in automated tests on a hosted Mac, untested on a personal one |

## Development

The Rust version is pinned in `rust-toolchain.toml`. On Fedora, install the build packages first:

```sh
sudo dnf install pipewire-devel clang-devel
```

Then, from the repository:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

These commands do not touch your screen. The live tests in `crates/desktop/tests` do: they move the pointer and type, so they run only when asked for with `--ignored`.

## Roadmap

- [x] **Phase 0:** test the risky parts: an encrypted relay, screen capture and pointer control
- [ ] **Phase 1:** desktop control. Works on Fedora KDE, and in automated tests on X11, Windows and macOS
- [ ] **Phase 2:** agent, models, approvals and command line
- [ ] **Phase 3:** setup website
- [ ] **Phase 4:** phone app and remote control
- [ ] **Phase 5:** skills, schedules, watchers, undo and voice
- [ ] **Phase 6:** security review, packages and first release

Design choices and test results are in [docs/DECISIONS.md](docs/DECISIONS.md).

## The name

To handfast is to grip by hand. It is also an old word for a pledge between two people.

## License

[MIT](LICENSE)
