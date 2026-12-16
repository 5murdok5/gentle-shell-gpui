# Faster screen actions: timings

Issue #1272. Wall time of each `gentle-screen` action on macOS before and after the change, measured the way the `screen` tool runs it: `execFile(<app>, ["--screen", "--json", <op>])`, plus reading and base64-encoding the picture for screenshots. Windows and Linux were not measured (see the end).

## Setup

- Apple M4 Max, macOS 27.2.1, three displays, a tiling window manager (OmniWM) running. Release builds of `main` (before) and of the branch (after).
- Isolated: `GENTLE_SHELL_GPUI_DATA_DIR=$(mktemp -d)`; only apps the tool itself launched were driven: Calculator (its binary, a new process) and TextEdit (`open -n -F -a TextEdit <temp file>`, a new instance with no restored windows). Every app launched was quit at the end.
- A Node script ran each action 5 times in a row; the table shows the median of two runs (run A / run B), in milliseconds.

## Results

| Action | Before | After |
| --- | --- | --- |
| Process start only (invalid op) | 8 / 9 | 8 / 9 |
| `windows` (all) | 52 / 47 | 43 / 40 |
| `screenshot` of Calculator (230×408) | 127 / 138 | 78 / 81 |
| `screenshot` of TextEdit (1268×1547) | 184 / 204 | 84 / 85 |
| `screenshot` of the whole screen | 539 / 555 | 115 / 118 |
| `click` (Calculator) | 469 / 464 | 124 / 125 |
| `key right` (TextEdit) | 321 / 316 | 104 / 85 |
| `key cmd+shift+right` | 376 / 379 | 137 / 97 |
| `type` 20 characters | 860 / 851 | 96 / 78 |
| `type` 100 characters (with `ñ`, an emoji, a newline) | 3064 / 3058 | 130 / 116 |
| `scroll` | 307 / 300 | 80 / 63 |
| `click`, then a separate `screenshot` (two calls) | 607 / 607 | 212 / 200 |
| `click` with `screenshot: true` (one call) | — | 240 / 218 |
| `type` 20 characters with `screenshot: true` | — | 204 / 188 |
| `launch` Calculator (until its window shows) | 547–580 | 419–503 |
| `quit` | 10–13 | 7 |

Base64 the model receives: Calculator 57 KB (PNG) → 17 KB (JPEG); the whole screen 11.9 MB (PNG, Retina pixels) → 0.8 MB (JPEG, one pixel per point); a mostly flat TextEdit window 63 KB → 79 KB (flat areas compress better as PNG; the model is charged by pixels, which didn't change).

Checks in the same runs: the typed text, saved by TextEdit and read back, matched exactly (ignoring the capitals TextEdit adds at sentence starts): 595 characters before, 695 after. Calculator, clicked AC 7 + 1 =, showed 8.

`screenshot: true` saves the agent a whole tool call (a model round trip, seconds), not wall time in the command: one call waits 60 ms for the app to draw, about what starting a second command takes anyway.

## Where the time went, and what changed

The floor of any action is the process start (~8 ms) and the first call to the window server (~35–40 ms: the connection; a later lookup takes 1–5 ms). A `click` after the change: lookup 36 ms, permissions 6 ms, focus 0 ms (already in front), events 52 ms.

- **200 ms after every input** (`cli.rs`): gone. Plain input answers as soon as the events are sent: the agent's next command is a new process and the events are queued in order. Only `--screenshot` waits, 60 ms (Calculator showed the click in the picture with 0, 16, 33 and 50 ms).
- **12 ms after every event**: 4 ms (`GAP`). Not zero: with no time between key events TextEdit typed nothing and lost an Enter; with 1, 2 and 4 ms it typed everything.
- **Click pauses**, 60 ms after the pointer arrives and 40 ms after the press and the release: 25 ms and 15 ms (`ARRIVE`, `HOLD`). Not zero: with 0/0 Calculator lost the clicks (it showed 0); 10/5 worked every time.
- **Typing**: one key event per character, 24 ms each, became one per 20 UTF-16 units (`text_chunks`). `--per-key` keeps the old pacing for apps that read keys.
- **Screenshots**: `screencapture` (a process) to a PNG on disk, decoded, resized with a triangle filter and encoded as PNG again, became `CGWindowListCreateImage` in the process at nominal resolution (the window's points, so no resize on Retina) encoded once as JPEG.
- **Process ancestry**: `ps -o ppid=` per ancestor (a process each; `windows` walked it for every window) became `proc_pidinfo`.
- **`quit`**: spawned `kill`; now the `kill(2)` call.
- **Launch polling**: every 250 ms → every 50 ms. Bringing an app forward: checked every 5 ms instead of 25.
- **Lookup by id**: input and `screenshot --window` ask the window server for that window alone; on macOS this saves little (the first call's connection dominates).

## Windows and Linux (not measured)

They compile only on their own systems; CI checks them. By reading:

- **Windows**: typing was already one `SendInput` call for the whole text and clicks one call with no pauses. The fixed 100 ms after `SetForegroundWindow` became a check every 10 ms (up to a second); captures go from the GDI bitmap to RGB without a PNG round trip; `quit` posts `WM_CLOSE` to the process tree's windows (what `taskkill /T` did) instead of spawning `taskkill`; a window id is checked alone (`IsWindow`, top level, listed).
- **Linux (X11)**: the fixed 100 ms after asking for `_NET_ACTIVE_WINDOW` became a check every 10 ms (up to a second); characters the keymap lacks are mapped onto spare keycodes a run at a time, with one 50 ms wait per run instead of per character; captures skip the PNG round trip; `quit` is `kill(2)`; a window id is read alone (after checking it's in the client list).

## The first click after bringing an app forward (S9)

Reported from a live run on `main`: with TextEdit in front, `click` on Calculator's 7 and then + answered `done`, but the display kept its previous value.

**Cause.** `focus` returned as soon as `NSRunningApplication.isActive` was true, but the window server reorders the windows later. Traced here (Calculator covered by another launched app's window, then activated): `isActive` true at 4–5 ms, the other window still over Calculator until 31–35 ms (with or without CPU load). A click sent in between lands on the window that was over it; that app comes forward again, so the next call has to activate Calculator again and can lose its click the same way. `main` only got away with it through its fixed 72 ms before the press, which a slower reorder (the live run) outlasts.

**Fix.** A click (or a scroll at its point) waits, up to the same second, until the app is active *and* no other app's window above the target covers that point (`gentle_core::screen::in_front`, tested); typing and keys only wait for the app to be active, as before. Windows of apps that aren't regular don't count: OmniWM's focus border sits over the focused window at layer 0 and passes clicks through. The input uses the window's place as read then. Windows and Linux got the same condition (foreground process / `_NET_ACTIVE_WINDOW`, plus the stacking order), by reading: `SetForegroundWindow` and a window manager's activation can both precede the raise; not run there.

**Evidence** (Calculator behind a launched Tk window or TextEdit, AC, the other app brought forward, then 7 + 1 = as separate calls; the display must read 8, or 7 for a single click):

| Build | Lost clicks |
| --- | --- |
| `main` | 0 of 6: its 72 ms outlast the reorder on this machine |
| Faster waits without the fix, press 0–10 ms after `isActive` | 4 of 6 single clicks lost (display 0, Calculator no longer in front) |
| Faster waits without the fix, as shipped (25 ms) | 1 of 6 (the 7 lost: `0+1 = 1`) |
| With the fix, press 10 ms after it | 0 of 4 |
| With the fix, as shipped | 0 of 8 |

When the app is already in front the check costs one window-list read (1–5 ms).

### Clicks still lost after that fix, and why

A later live run on the same machine still lost clicks: with TextEdit in front, which doesn't cover Calculator, a whole round (AC 7 + 1 =) came back `done` with the display at 0, and in another round the 7. Traces in a quiet session (isActive, the app's own `AXFrontmost`, its focused window, every window over the click point at any layer, right before the press and after) showed nothing over the point and the app in front, and 64 rounds there lost one click. What the traces did show:

- macOS drops a synthetic click on a window of an app that isn't in front: with TextEdit in front and no activation, 6 of 6 clicks on Calculator changed nothing and didn't even bring it forward.
- So any app that comes forward between the check and the press (a window manager focusing a window that just opened, a person clicking or typing, the app launched last finishing its launch) makes the click vanish while the command answers `done`. Reproduced by bringing TextEdit forward 300 ms into a click (the press delayed to 800 ms): 3 of 3 answered `done`, and Calculator showed 0 and wasn't in front.

**Fix.** The app's own `AXFrontmost` (answered by its main thread once it has handled the activation; `isActive` can read true earlier) is now part of the wait for every op, and a click checks it again right before the press and after the release, answering `failed` instead of `done` when the app lost the front. The same scenario: 3 of 3 `failed` ("stopped being the front app before the click; nothing was clicked"). The live repro (TextEdit or a Tk window in front, AC 7 + 1 = as separate calls, fresh launches each run): 4 runs of 3 rounds of each, 24 of 24 rounds at 8, every click `done`; typing into TextEdit right after another app was in front saved in every run but one before the `AXFrontmost` wait covered typing, and in every run after.

## The background path (macOS, after #1273)

Input that reaches the app in the background (`macos_background.rs`) posted every key event to the app's process with 12 ms after it, and typed one character per event: 24 ms a character. It now uses the foreground path's `GAP` (4 ms) and the same chunks (`text_chunks`, 20 UTF-16 units; `--per-key` one character each, 12 ms apart). Accessibility clicks and scrolls had no fixed waits.

Measured with a debug build, TextEdit launched by the tool (`open -n -F -a TextEdit <temp file>`, isolated data dir), every answer `mode: background`, wall time of the command:

| `type` (background) | Before | After |
| --- | --- | --- |
| 82 characters (with `ñ`, `é`, an emoji) | 2310 ms | — |
| 128 characters (the same, plus both alphabets), three runs | — | 130–180 ms |
| 600 characters (`[000]`…`[119]`) | — | 360 ms |
| `key enter` | — | 70–90 ms |

Delivery: the screenshot afterwards showed every run's text whole and in order (all 120 numbered markers), the newlines from `key enter`, and a `key` sequence (`enter shift+left shift+left left right x y z enter`) applied as typed; `--per-key` typed its text whole too.

