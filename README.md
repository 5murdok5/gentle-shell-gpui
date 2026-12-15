<a id="top"></a>

<div align="center">
  <img src="packaging/icons/icon-512.png" width="160" alt="Gentle Shell's pixel rose">
</div>

<h1 align="center">gentle-shell-gpui</h1>

<p align="center"><strong>The Gentle Shell desktop app: a native workspace for AI coding agents, with your terminals, files, Git and previews in one window.</strong></p>

<p align="center">
  <a href="https://github.com/Gentleman-Programming/gentle-shell-gpui/releases/latest"><img src="https://img.shields.io/github/v/release/Gentleman-Programming/gentle-shell-gpui?style=for-the-badge&labelColor=1A1218&color=F095C8" alt="Latest release"></a>
  <a href="https://github.com/Gentleman-Programming/gentle-shell-gpui/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/Gentleman-Programming/gentle-shell-gpui/ci.yml?branch=main&style=for-the-badge&labelColor=1A1218&label=CI" alt="CI"></a>
  <a href="#get-started"><img src="https://img.shields.io/badge/macOS%20·%20Windows%20·%20Linux-F095C8?style=for-the-badge&labelColor=1A1218" alt="macOS, Windows and Linux"></a>
  <img src="https://img.shields.io/badge/license-MIT-F095C8?style=for-the-badge&labelColor=1A1218" alt="MIT license">
  <a href="https://github.com/Gentleman-Programming/gentle-shell-gpui/stargazers"><img src="https://img.shields.io/github/stars/Gentleman-Programming/gentle-shell-gpui?style=for-the-badge&labelColor=1A1218&color=F095C8" alt="GitHub stars"></a>
  <a href="https://github.com/Gentleman-Programming/gentle-shell-gpui"><img src="https://img.shields.io/github/last-commit/Gentleman-Programming/gentle-shell-gpui?style=for-the-badge&labelColor=1A1218&color=D7A0B8" alt="Last commit"></a>
</p>

<p align="center">
  <strong>
    <a href="https://github.com/Gentleman-Programming/gentle-shell-gpui/releases/latest">Download</a>
    &nbsp;·&nbsp;
    <a href="#get-started">Quickstart</a>
    &nbsp;·&nbsp;
    <a href="docs/features.md">Features</a>
    &nbsp;·&nbsp;
    <a href="#remote-and-phone">Phone</a>
    &nbsp;·&nbsp;
    <a href="#documentation">Docs</a>
    &nbsp;·&nbsp;
    <a href="https://github.com/Gentleman-Programming/gentle-shell">Gentle Shell</a>
  </strong>
</p>

<br>

<p align="center">Your agents shouldn't live in a scrollback.<br><strong>gentle-shell-gpui gives <a href="https://github.com/Gentleman-Programming/gentle-shell">Gentle Shell</a> a native desktop home, built in Rust with <a href="https://gpui.rs">GPUI</a>.</strong></p>

<div align="center">
  <h3>See it in action</h3>
  <p>Your agents, terminals, files and previews in one native window.</p>
</div>


https://github.com/user-attachments/assets/d13d60f2-48e3-414a-8bb4-4af1ef76e45e


<p align="center"><sub>The launch video: 84 seconds through every part of the app.</sub></p>

<br>

<a href="https://github.com/Gentleman-Programming/gentle-shell-gpui/releases/latest"><img width="100%" src="docs/images/gentle-shell-app.jpg" alt="The Gentle Shell desktop app on a new agent tab"></a>

<p align="center"><sub>A new agent tab, ready for your first message.</sub></p>

<p align="center"><sub>A new agent tab, ready for your first message.</sub></p>

<p align="center"><sub><strong>If the app made your agents easier to lead, a star helps other people find it.</strong></sub></p>

<p align="center"><strong>BUILT ON GENTLE SHELL</strong> &nbsp;·&nbsp; Native Rust + GPUI &nbsp;·&nbsp; AI coding agents &nbsp;·&nbsp; Workspaces and panes &nbsp;·&nbsp; Generative UI &nbsp;·&nbsp; macOS, Windows, Linux</p>

<p align="center">
  <img src="docs/assets/brand/terminal-divider.svg" width="480" alt="">
</p>

## Support the project

<div align="center">

<a href="https://github.com/sponsors/Gentleman-Programming"><img width="100%" src="docs/assets/brand/sponsor-banner.svg" alt="Free forever, independent by choice. No investors, no paywalls: Gentle AI, Engram and Gentle Shell are funded by the people who use them. Sponsor on GitHub, monthly or one-time."></a>

<p>
No investors and no paywalls: the Gentleman Programming tools are funded by the people who use them.<br/>
Donations through <a href="https://github.com/sponsors/Gentleman-Programming"><strong>GitHub Sponsors</strong></a> go straight into maintenance and new features.
</p>

<p>Can't donate? A ⭐, a bug report or a pull request helps too.</p>

</div>

<a id="how-it-works"></a>

## How it works

### One Gentle Shell per tab — The app hosts, Shell does the work

The app does not reimplement [Gentle Shell](https://github.com/Gentleman-Programming/gentle-shell). Each agent tab starts `gentle-shell --mode rpc` and talks to it over Pi's [RPC protocol](https://pi.dev/docs/latest/rpc), so el Gentleman, ODD, Gentle Agents, permissions, Engram memory, review, skills and every extension run unchanged. The screens Gentle Shell draws in the terminal are rebuilt natively from the same files and events.

- **Native, not a webview**: built in Rust with [GPUI](https://gpui.rs) and [GPUI Kit](https://github.com/longbridge/gpui-kit), for macOS, Windows and Linux.
- **Tern's layout**: translucent glass chrome, tabs in the title bar, a centered composer and tool calls as cards.
- **Same authority as the terminal**: the app asks your questions with `ask_user_question` dialogs and shows each helper's live activity.

<details>
<summary><kbd>More</kbd> <strong>Limits of an RPC host</strong> — what a window can't do that the terminal can</summary>

<br>

- With a Gentle Shell older than 4.8 (no Desktop channel): no model, tokens or cost for live helpers, no Claude subscription windows, and helpers and background jobs can only be stopped by the agent.
- Auto permission mode may refuse actions: Gentle Shell does not count RPC input as a live human decision.

</details>

**[Docs →](docs/features.md#how-it-works)**

<p align="right"><a href="#top">Back to top ↑</a></p>

<p align="center">
  <img src="docs/assets/brand/terminal-divider.svg" width="480" alt="">
</p>

<a id="your-workspace"></a>

## Your workspace

### Workspaces and panes — Every project in its place

One workspace per project, each with its own folder and tabs, saved and restored. Agents in other workspaces keep running while you switch, and a dot on the workspace chip tells you when one is working or needs you.

- **Tiling panes**: agent, terminal and file panes split like Hyprland's dwindle (`⌘D`), resize like tmux, and move by dragging; every close can be undone (`⌥⌘T`).
- **Horizontal or vertical tabs**: tabs in the title bar, or a project navigator on the left with pinning, multi-select and an icon rail.
- **`gsd` from your terminal**: `gsd <folder>` opens a folder as a workspace in the running app; `⌘O` opens an [oil.nvim](https://github.com/stevearc/oil.nvim)-style folder explorer.
- **A leader key**: `⌃Space` then one key splits, focuses, opens tabs or switches workspaces; every shortcut is yours to change in `keymap.json`.

**[Docs →](docs/features.md#your-workspace)**

---

### Files, Git and terminals — The repository beside the agent

The Files sidebar (`⌘B`) keeps the project next to the conversation, and the terminal is your login shell in a real PTY.

- **Files, Changes and Branches**: a `.gitignore`-aware tree, a syntax-highlighted editor, rendered Markdown with native Mermaid diagrams, and diffs against HEAD.
- **Stage, commit and review**: staged, unstaged and untracked groups, a commit box with a generated Conventional Commits message, and a full-window review (`/gentle:changes`).
- **Git as a graph**: branches in colored lanes, fetch, pull, push, stash, cherry-pick, revert and reset, with a year of activity below.
- **Branches and worktrees**: check out, stash, and open an agent tab in any worktree.

**[Docs →](docs/features.md#your-workspace)**

---

### Command palette (`⌘K`) — Every command, one keystroke away

Commands, workspaces, tabs, files and branches in one search, including every Gentle Shell slash command and skill. Gentle Shell commands whose screen only exists in the terminal open the app's own: Usage, Agents, Profiles, Review and Configuration.

- **Sessions (`⌘⇧O`)**: resume any conversation, from this project or another.
- **Instances**: pages, the design canvas and devices that agents open wait in a title-bar tray instead of popping up over your work.
- **Notifications (🔔)**: extension notices in one inbox; a click jumps to the session that raised it.

**[Docs →](docs/features.md#your-workspace)**

<p align="right"><a href="#top">Back to top ↑</a></p>

<p align="center">
  <img src="docs/assets/brand/terminal-divider.svg" width="480" alt="">
</p>

<a id="the-conversation"></a>

## The conversation

### Chat and composer — Streaming answers and live tool cards

<img width="100%" src="docs/images/gentle-shell-app-session.jpg" alt="The Gentle Shell desktop app running a real session: the chat in the centre with tool calls as collapsed cards, the agent's summary and a code block, the composer below with the model, effort and cost, and the project's files with its changes and branch on the right">

<p align="center"><sub>A real session: the agent fixes <code>src/timer.js</code>, runs the tests and reports, while the sidebar tracks the files and changes.</sub></p>

Streaming Markdown, collapsible thinking, and tool cards (`Edit path +12 −3`, `Bash …`) with live output. Helper answers, background jobs and Gentle Shell's review reminders get cards of their own.

- **A composer that steers**: Enter sends, or steers the agent while it runs; Esc twice or `⌘.` stops it; `!cmd` runs a shell command; `@` finds files; `/` lists commands and skills.
- **Attachments**: files and images by 📎, paste or drag and drop; long pastes fold into a chip.
- **What the session tracks**: helpers, jobs, the context ring, cost and the files this session changed sit in chips above the composer; the task list floats as a Dynamic-Island-style pill (or six other looks). Turn on **Task notices** to get a notification when a task finishes. Blocked tasks stay on the list without a notification.
- **Effort with a show**: each thinking level plays its own surge over the window, up to Gentle Shell's rose bursting out at max.

**[Docs →](docs/features.md#the-conversation)**

<p align="right"><a href="#top">Back to top ↑</a></p>

<p align="center">
  <img src="docs/assets/brand/terminal-divider.svg" width="480" alt="">
</p>

<a id="generative-ui"></a>

## Generative UI

### Panels when text isn't enough — The agent draws, you edit

When a diagram, a table or a form beats a text answer, the agent shows one right in the conversation (its `gentle_ui` tool, from a Pi extension the app ships). You edit it, and your changes go back to the agent.

- **Diagrams** on a live canvas: services, databases and queues in colored groups, laid out automatically; plus sequence diagrams, data models, state machines and timelines.
- **Tables, forms, checklists, boards and charts**: native panels you sort, fill in, check off and drag.
- **Panels that drive the agent**: run a checklist step by step, or drag a card into a board's start column to dispatch a subagent with live status.
- **Change review**: accept, reject or comment each hunk before the agent writes it.
- **HTML pages**: custom visuals and prototypes in a sandboxed web view; items that are code link back to `file.rs:42`.

**[Docs →](docs/features.md#generative-ui)**

<p align="right"><a href="#top">Back to top ↑</a></p>

<p align="center">
  <img src="docs/assets/brand/terminal-divider.svg" width="480" alt="">
</p>

<a id="agents-and-control"></a>

## Agents and control

### Agents, profiles and permissions — You stay in charge

Everything Gentle Shell lets you decide in the terminal, on native screens.

- **Agents (`⌘⇧A`)**: every helper live, with its model, tokens, cost and thread, and a Stop button; background jobs in their own tab.
- **Profiles**: model, effort and Fast tier per agent, saved through Gentle Shell itself.
- **Permissions**: Normal, Auto, YOLO or Super YOLO, applied to the live session; review mode (receipt-driven development) one click away.
- **Providers (🔑)**: sign in with a subscription or an API key from the app, as `/login` does.
- **Usage & stats**: subscription windows and local token and cost stats.
- **Where agents run**: keep the app native and run agents, terminals and git on WSL2, a Linux VM or a container.

**[Docs →](docs/features.md#agents-and-control)**

<p align="right"><a href="#top">Back to top ↑</a></p>

<p align="center">
  <img src="docs/assets/brand/terminal-divider.svg" width="480" alt="">
</p>

<a id="build-test-and-preview"></a>

## Build, test and preview

### Browser, devices and design — Check the work without leaving the app

What agents build, they can open, drive and check in the app.

- **Gentle Design**: the design canvas in a floating card that follows the design live.
- **Web apps**: dev servers open in the in-app browser (`gentle-open`); agents drive pages with `gentle-browser` and desktop apps with `gentle-screen`.
- **Devices**: iOS simulators and Android emulators inside the app, live and touchable.
- **UI testing**: Maestro installed and connected to the agent for you.
- **Architecture docs**: ADRs, C4 diagrams and runbooks in `docs/`, written and kept current by the agent.

**[Docs →](docs/features.md#build-test-and-preview)**

<p align="right"><a href="#top">Back to top ↑</a></p>

<p align="center">
  <img src="docs/assets/brand/terminal-divider.svg" width="480" alt="">
</p>

<a id="remote-and-phone"></a>

## Remote and phone

### Agents that outlive the app — On any machine, in your pocket

Agents run in `gentle-shell-server`, not in the window: close the app, sleep the laptop, and they keep working. Reach them from another computer or from your phone.

- **Machines**: this computer, a Linux box, a cloud VM or another Mac, over SSH or Tailscale, in one list in Configuration → Remote access.
- **Host**: one machine keeps the list and serves the phone; any of them can be it (**Make host**).
- **Phone**: an installable web app on your tailnet: every session by state (*Needs you*, *Error*, *Working*, *Open*), the live conversation with the desktop's composer bar (model, effort, context, profiles, subagents, background jobs, changes), diagrams and panels, images, and a **Stats** page with what's left of your subscriptions.
- **Notifications**: Web Push when a session needs you, fails or finishes, title and state only; **Approve** and **Deny** right from the lock screen.
- **Private by design**: only you, through your own tailnet; the page lives under a secret path, and nothing of the conversation goes through a push service.

```mermaid
flowchart LR
  Phone["📱 Phone<br/>(web app)"] -->|HTTPS · tailnet| Host
  subgraph Host["Host · gentle-shell-server"]
    Hub["hub + phone access"]
  end
  Hub -->|relay| Mac["💻 Mac<br/>gentle-shell-server"]
  Hub -->|relay| Box["🐧 Linux box<br/>gentle-shell-server"]
  Mac --> A1["agents"]
  Box --> A2["agents"]
  Host -.->|Web Push<br/>title + state| Phone
```

<table>
  <tr>
    <td align="center"><img src="docs/images/phone-inbox.jpg" width="200" alt="Phone inbox: sessions by state across machines"><br><sub>Inbox by state</sub></td>
    <td align="center"><img src="docs/images/phone-conversation.jpg" width="200" alt="A conversation on the phone with a diagram, the plan and the composer bar"><br><sub>Conversation</sub></td>
    <td align="center"><img src="docs/images/phone-stats.jpg" width="200" alt="Stats: subscription usage per machine and the week's tokens"><br><sub>Stats</sub></td>
    <td align="center"><img src="docs/images/phone-settings.jpg" width="200" alt="Settings: machines and notifications"><br><sub>Notifications</sub></td>
  </tr>
</table>

**Set it up in five minutes, or let an agent do it:** [quick start and a ready-to-paste prompt →](docs/remote.md#quick-start-your-phone-in-five-minutes)

**[Docs →](docs/remote.md)**

<p align="right"><a href="#top">Back to top ↑</a></p>

<p align="center">
  <img src="docs/assets/brand/terminal-divider.svg" width="480" alt="">
</p>

<a id="make-it-yours"></a>

## Make it yours

### Configuration and themes — Your setup, in one place

Your existing Gentle Shell setup (home, models, profiles, sign-ins, permission mode, persona, MCP and packages) in one Configuration screen, plus the app's own look.

- **Themes and glass**: Gentle Shell's themes, your Pi themes and popular terminal schemes, with transparency, opacity and interface size.
- **Animated backgrounds**: live scenes behind the glass (13 ship, from koi ponds to neon rain), or ask an agent to write one.
- **Music (♪)**: endless music composed live by gentle-stream, from lo-fi to chiptune.
- **Water reminder**: every so often, pixel drops fill a glass to remind you to drink some water.

**[Docs →](docs/features.md#make-it-yours)**

<p align="right"><a href="#top">Back to top ↑</a></p>

<p align="center">
  <img src="docs/assets/brand/terminal-divider.svg" width="480" alt="">
</p>

<a id="get-started"></a>

## Get started

### Download — Easiest, no build needed

**[Download the latest release →](https://github.com/Gentleman-Programming/gentle-shell-gpui/releases/latest)**

| Your computer | Download | Then |
| --- | --- | --- |
| **macOS** | `gentle-shell-gpui-<version>-macos-aarch64.dmg` (Apple silicon) or `…-macos-x86_64.dmg` (Intel) | Open it and drag **Gentle Shell** onto **Applications**. The app is not notarized, so the first launch is blocked: right-click the app → **Open** → **Open**. |
| **Windows** | `gentle-shell-gpui-<version>-windows-x86_64-setup.exe` | Run it; it installs for your user only, without admin rights. If SmartScreen warns: **More info** → **Run anyway**. |
| **Linux** | `gentle-shell-gpui-<version>-linux-x86_64.tar.gz` | Extract it and run `gentle-shell-gpui-<version>/gentle-shell-gpui`. It needs WebKitGTK 4.1 (`libwebkit2gtk-4.1-0` on Debian or Ubuntu). |

To check a download, compare its SHA-256 with `SHA256SUMS` in the same release. Later versions install from inside the app.

---

### First run — Setup checks what's missing

On first launch a setup screen checks what the app needs: Node.js, Gentle Shell (`gentle-pi`) and its one-time setup, a signed-in provider, Git, and optionally Engram. What can be installed without your password is installed in place with a live log; what needs `sudo` opens in a terminal tab with the command typed. Nothing touches your system Node or shell profile.

---

### From source

Needs Gentle Shell, Node.js and Rust 1.100 or newer ([requirements](docs/install.md#requirements)).

```bash
git clone https://github.com/Gentleman-Programming/gentle-shell-gpui.git
cd gentle-shell-gpui
cargo run --release -- .
```

`.` opens the current folder as a workspace; `--prompt "first message"` starts a new agent tab with that message.
`--version` (`-V`) prints the app's version and `--help` (`-h`) lists the options; both exit without opening a window. An option the app doesn't know is reported and ignored, never opened as the folder.

**[Install guide →](docs/install.md)** — requirements, options, updating, and packages.

<p align="right"><a href="#top">Back to top ↑</a></p>

<p align="center">
  <img src="docs/assets/brand/terminal-divider.svg" width="480" alt="">
</p>

<a id="documentation"></a>

## Documentation

| Destination | Purpose |
| --- | --- |
| [Features](docs/features.md) | Everything the app does, screen by screen, and its known gaps. |
| [Remote and phone](docs/remote.md) | Agents on other machines, the host, the phone app and notifications, with a setup prompt for an agent. |
| [Install](docs/install.md) | Requirements, first run, building from source, options, updating and packages. |
| [Documentation index](docs/README.md) | What to read for what you're doing. |
| [Architecture](docs/architecture.md) | Boundaries, dependency rules, testing, and where each thing goes. |
| [Design system](docs/design-system.md) | Colors, typography, components, animations and screen patterns. |
| [Integrations](docs/integrations.md) | How the app talks to Gentle Shell and other services. |
| [Development](docs/development.md) | Building, isolated testing, CI and releases. |
| [Decisions (ADRs)](docs/adr/) | Why things are the way they are. |
| [AGENTS.md](AGENTS.md) | The short entry point for new developers and AI agents. |

<p align="right"><a href="#top">Back to top ↑</a></p>

<p align="center">
  <img src="docs/assets/brand/terminal-divider.svg" width="480" alt="">
</p>

<a id="community"></a>

## Community

Built in public. Bring a real workflow, a bug report, or a small improvement that makes the next person's work clearer. Before you take an issue or open a pull request, read [CONTRIBUTING.md](CONTRIBUTING.md): how to claim an issue, when a PR is ready for review, and what each state means.

<p align="center">
  <a href="https://github.com/Gentleman-Programming/gentle-shell-gpui/issues"><img src="https://img.shields.io/badge/Issues-join%20the%20conversation-F095C8?style=for-the-badge&labelColor=1A1218" alt="GitHub issues"></a>
  <a href="https://github.com/Gentleman-Programming/gentle-shell-gpui/graphs/contributors"><img src="https://img.shields.io/badge/Contributors-thank%20you-D7A0B8?style=for-the-badge&labelColor=1A1218" alt="Contributors"></a>
  <a href="https://discord.com/invite/gentleman-programming-769863833996754944"><img src="https://img.shields.io/badge/Discord-Gentleman%20Programming-F095C8?style=for-the-badge&labelColor=1A1218" alt="Gentleman Programming Discord"></a>
</p>

<p align="center">
  <a href="https://github.com/Gentleman-Programming/gentle-shell-gpui/graphs/contributors"><img src="https://contrib.rocks/image?repo=Gentleman-Programming/gentle-shell-gpui" alt="gentle-shell-gpui contributors"></a>
</p>

<p align="center">
  <a href="https://github.com/Gentleman-Programming/gentle-shell-gpui/stargazers"><strong>★ Star gentle-shell-gpui on GitHub</strong></a>
</p>

Everyone who has committed to this repository is credited in [CREDITS.md](CREDITS.md), generated from the git history by `scripts/credits.sh`; the app shows it in Configuration › About.

- Open an [issue](https://github.com/Gentleman-Programming/gentle-shell-gpui/issues) with what's needed to reproduce or understand the idea.
- Before a pull request, read [`docs/development.md`](docs/development.md) and [`AGENTS.md`](AGENTS.md).
- Follow [Gentleman Programming](https://github.com/Gentleman-Programming) for the wider ecosystem: [Gentle Shell](https://github.com/Gentleman-Programming/gentle-shell), Gentle AI and Engram.

<p align="right"><a href="#top">Back to top ↑</a></p>

<p align="center">
  <img src="docs/assets/brand/terminal-divider.svg" width="480" alt="">
</p>

## About the author

`gentle-shell-gpui` is part of [Gentleman Programming](https://github.com/Gentleman-Programming), the ecosystem built by [Alan Buscaglia](https://github.com/Gentleman-Programming) around one practical belief: capable agents are more useful when the human's intent, review load and delivery judgment stay visible all the way through the work.

<p align="center">
  <a href="https://gentlemanprogramming.com/"><img src="https://img.shields.io/badge/Website-Gentleman%20Programming-F095C8?style=for-the-badge&labelColor=1A1218" alt="Gentleman Programming website"></a>
  <a href="https://www.youtube.com/c/GentlemanProgramming"><img src="https://img.shields.io/badge/YouTube-Gentleman%20Programming-D7A0B8?style=for-the-badge&labelColor=1A1218" alt="Gentleman Programming YouTube"></a>
  <a href="https://github.com/Gentleman-Programming"><img src="https://img.shields.io/badge/GitHub-Gentleman--Programming-F095C8?style=for-the-badge&labelColor=1A1218" alt="Gentleman Programming GitHub"></a>
</p>

<p align="right"><a href="#top">Back to top ↑</a></p>

<p align="center">
  <img src="docs/assets/brand/terminal-divider.svg" width="480" alt="">
</p>

<p align="center"><strong>A native home for the agents you lead.</strong></p>

<a id="license"></a>

<p align="center">
  <img src="https://img.shields.io/badge/License-MIT-F095C8?style=for-the-badge&labelColor=1A1218" alt="MIT License">
</p>

> **Trademark notice:** The gentle-shell™ and gentle-pi™ names and associated logos are trademarks of Alan Buscaglia. The MIT License applies to the code; it does not permit implying endorsement or official affiliation. See Gentle Shell's [TRADEMARKS.md](https://github.com/Gentleman-Programming/gentle-shell/blob/main/TRADEMARKS.md).
