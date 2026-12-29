# handfast

**Tell your computer what to do. Use any model. Keep a hand on it from your phone.**

handfast is an open-source desktop agent written in Rust. You give it a task by text or voice, and it works through your shell, files, browser and apps to get it done. You can watch, approve or stop it from your phone, even when the phone and the PC are on different networks.

> **Status: early development.** There is nothing to install yet. The design is settled and the first technical tests are under way. Everything under "What it will do" is the plan, not a list of working features. See [PROGRESS.md](PROGRESS.md) for where things stand.

## What it will do

- **Work with the model you choose.** OpenAI, Anthropic, Google Gemini, OpenRouter, any OpenAI-compatible server, or local models through Ollama and LM Studio.
- **Pick the most reliable way to act.** Shell and files first, then the browser, then accessibility actions. Screenshots with mouse and keyboard come last.
- **Follow you to your phone.** Scan a QR code to pair. Then send tasks, see the screen, take control and approve actions from a web app.
- **Learn tasks.** Show it something once and keep it as an editable skill. Schedules, watchers and MCP servers are planned too.
- **Set up in a local web page.** No cloud account and no email.

## How it fits together

```mermaid
flowchart LR
    phone["Phone web app"] <-->|encrypted| relay["Relay<br/>forwards bytes, stores nothing"]
    relay <-->|encrypted| pc["handfast on your PC"]
    web["Setup page on localhost"] <--> pc
    pc --> desktop["Screen, input, browser, shell, files"]
    pc --> model["The model you chose"]
```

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
| Linux, KDE Plasma on Wayland | in progress, developed on Fedora 44 |
| Linux, GNOME on Wayland | planned |
| Linux, X11 | planned |
| Windows | planned |
| macOS | planned |

## Roadmap

- [ ] **Phase 0:** test the risky parts. The encrypted relay works locally. Screen capture and input are next.
- [ ] **Phase 1:** desktop control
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
