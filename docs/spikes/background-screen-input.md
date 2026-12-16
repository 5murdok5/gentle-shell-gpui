# Spike: `gentle-screen` input without the pointer or the front (macOS)

> **Status.** Evidence record. The recommended design below shipped as the default on macOS (the "hybrid" path, `docs/integrations.md` › Agents using desktop apps); the spike's `GENTLE_SCREEN_BACKGROUND` variable, its `post` mode, the posted mouse clicks and wheels, and the stderr report lines were removed. The commands below describe the spike's build.

**Question.** Today every `gentle-screen` input op on macOS brings the launched app to the front (`focus()` → `NSRunningApplication.activate`) and posts Quartz events to the HID tap, so the user's real pointer jumps and the user's frontmost app changes. Can an agent drive an app it launched while that app stays in the background and the pointer stays where the user left it, the way each process could have "its own pointer"?

**Short answer.** Partly. Accessibility (AX) presses controls, focuses text fields, places the caret and scrolls scroll views of a background app with no pointer move and no activation; key events posted to the app's process (`CGEventPostToPid`) type text and send plain keys (Return, Escape, arrows, Shift+arrow) to it. Three things did **not** work in the background in any of the three apps: posted mouse clicks (with or without the window stamps), posted scroll wheels, and ⌘ shortcuts that go through the menu bar (⌘A, ⌘S in TextEdit). Those need the current foreground path, so the final design is "AX / post-to-pid first, foreground fallback", not "never foreground".

## Setup

- macOS 27.2.1 (Darwin 27.2.0), Apple silicon, three displays. The user's tiling window manager (OmniWM) was running and moved or parked windows (at `x = 3839`) during the runs. The CLI reads the window list again for every op, so this didn't break input. It did make some screenshots unreliable; see "Screenshots of background Chromium windows".
- Accessibility and Screen Recording were already granted to the terminal chain that ran the commands (`AXIsProcessTrusted()` → `true`). Nothing was granted or changed.
- Code: an opt-in path in `crates/app/src/features/screen/macos_background.rs`, hooked from `macos.rs`. Set `GENTLE_SCREEN_BACKGROUND=1` to use it. Set `GENTLE_SCREEN_BACKGROUND=post` to skip AX and measure posted events alone. With the variable unset, `focus`/`click`/`type_text`/`key`/`scroll` run exactly the old code. The background path never posts to the HID tap, and each op prints one JSON line on stderr: the path taken, what AX found, and a read-back of the app's focused element.
- Targets were only apps the tool launched: Calculator, TextEdit with a temp file, and VS Code 1.148 (Electron 43) with its own `--user-data-dir`/`--extensions-dir`. The user's frontmost app (Gentle Shell, Discord or Chrome, whichever they were using) stayed in front.

### Commands

```bash
. /tmp/gpui-env.sh && cargo build -p gentle-shell-gpui
S=$(mktemp -d)                                   # spike scratch (data dir, files, probes)
export GENTLE_SHELL_GPUI_DATA_DIR=$S/data        # own launched.json
G=target/debug/gentle-shell-gpui

# Launch in the background (-g); TextEdit and VS Code still came forward,
# so the user's previous frontmost app was activated again afterwards.
$G --screen --json '{"op":"launch","command":["open","-g","-n","-a","Calculator"],"app":"Calculator"}'
$G --screen --json "{\"op\":\"launch\",\"command\":[\"open\",\"-g\",\"-n\",\"-a\",\"TextEdit\",\"$S/spike.txt\"],\"app\":\"TextEdit\"}"
$G --screen --json "{\"op\":\"launch\",\"command\":[\"/Applications/Visual Studio Code.app/Contents/MacOS/Code\",\"--user-data-dir\",\"$S/vsc-data\",\"--extensions-dir\",\"$S/vsc-ext\",\"--disable-workspace-trust\",\"--skip-welcome\",\"--disable-extensions\",\"$S/vsc-file.txt\"],\"app\":\"Code\",\"wait\":40}"

# One measured action: probe, op, probe (act.sh below)
GENTLE_SCREEN_BACKGROUND=1 $G --screen --json '{"op":"click","window":15847,"x":39,"y":213}'
GENTLE_SCREEN_BACKGROUND=post $G --screen --json '{"op":"click","window":15847,"x":89,"y":213}'
$G --screen --json '{"op":"screenshot","window":15847}'
$G --screen --json '{"op":"quit","pid":17592}'
```

The probe (`probe.js`, run with `osascript -l JavaScript`) prints the frontmost app and the pointer in Quartz (top-left) coordinates:

```js
ObjC.import('AppKit'); ObjC.import('CoreGraphics');
function run(){const f=$.NSWorkspace.sharedWorkspace.frontmostApplication;
const p=$.CGEventGetLocation($.CGEventCreate(null));
return JSON.stringify({front:f.processIdentifier,frontName:f.localizedName.js,cursorCG:[p.x,p.y]})}
```

`act.sh '<op json>' [window]` runs `probe.js`, then the op with `GENTLE_SCREEN_BACKGROUND=${BG-1}`, then `probe.js` again. With a window id it also takes a screenshot. `click.js` and `scroll.js` post the same kind of events from JXA (`CGEventCreateMouseEvent`/`CGEventCreateScrollWheelEvent2`, fields 40/51/91/92, `CGEventPostToPid`). They tried variants without a rebuild: a MouseMoved first, an HID-state source instead of NULL, two clicks, mouse event numbers, line units, and the continuous flag.

**Reading "cursor moved" and "front changed."** The user kept working during the spike, so the probe sometimes saw the pointer move or the frontmost app switch between two of their own apps. The tool counts as moving the pointer only if the pointer ends at the action's point. That never happened: with the user idle, `cursorCG` was identical before and after every background op. In the background path, the frontmost app changed to the target only once, for the green title-bar button (see below).

## Results

`AX` = through Accessibility. `post-pid` = `CGEventPostToPid` to the window's process. "found by" means the app's own hit-test (`AXUIElementCopyElementAtPosition`) or the walk down the window's AX tree (used when the hit-test lands outside the window).

| App | Action | Path | Actuated? (evidence) | Pointer moved | Front changed |
| --- | --- | --- | --- | --- | --- |
| Calculator | click button "7" | AX press (hit-test, AXButton) | **yes**: display 0 → 7 (screenshot) | no | no |
| Calculator | click button "4" (hit-test missed: window covered/parked) | AX press (walk, AXButton) | **yes**: after typing `2+3` and Return the display read 42+3 = 45 (the 4 is the click) | no | no |
| Calculator | click button "8" | post-pid (`post`) | **no**: display stayed 7; 4 JXA variants (plain, MouseMoved first, HID source + move, double) also no | no | no |
| Calculator | type `5`, then `2+3` | post-pid | **yes**: 7 → 75; later 4 → 42+3 | no | no |
| Calculator | key `escape`, `enter` | post-pid | **yes**: 75 → 0 (AC); `=` → 45 | no | no |
| Calculator | scroll | — | not applicable (nothing scrolls) | — | — |
| TextEdit | click in the text (end of line 20 / 30 / 40) | AX focus + caret (`AXRangeForPosition` → `AXSelectedTextRange`, collapsed) | **yes**: AX selection moved to the clicked line (e.g. location 1002, line 39) and the next `type` landed there | no | no |
| TextEdit | click in the text | post-pid (AX hit-test answered `AXMenuBar` before the walk existed) | **no**: caret stayed at the start; text typed next went to line 1; 7 JXA variants also no | no | no |
| TextEdit | click title-bar green button | AX press (AXButton) | actuated, **but** it entered full screen: new Space, TextEdit became frontmost, window left the on-screen list. The app had to be quit | no | **yes** |
| TextEdit | type `<T2 typed>`, `abc`, `xyz` | post-pid | **yes**: AX text length +N, caret after the text, visible in screenshot | no | no |
| TextEdit | key `enter`, `right`, `shift+left` | post-pid (HID-state source) | **yes**: length +1 and line +1; caret +1; selection length 1 | no | no |
| TextEdit | key `cmd+a` | post-pid | **no**: AX selection unchanged | no | no |
| TextEdit | key `cmd+s` | post-pid | **no**: file not written within 12 s, title still "Edited" | no | no |
| TextEdit | `cmd+a`/`cmd+s` as AX press on the menu item ("Select All", "Save") | AX (tried, then removed) | **no**: `AXPress` returned success and did nothing; the items report `AXEnabled = false` in an inactive app | no | no |
| TextEdit | scroll `dy=2000` | post-pid (MouseMoved + wheel, stamped) | **no**: first line still "line one"; 3 JXA variants (line units, HID source, continuous) also no | no | no |
| TextEdit | scroll `dy=2000` | AX: scroll area's `AXVerticalScrollBar` `AXValue` 0 → 0.539 | **yes**: view starts at line 155 (≈ 2000 pt / 13 pt lines) | no | no |
| VS Code | click activity bar "Search" (window visible) | AX press (hit-test AXStaticText → AXRadioButton, 3 levels up) | **yes**: Search view opened (screenshot) | no | no |
| VS Code | click activity bar "Explorer" | post-pid (`post`) | **no**: Search view stayed | no | no |
| VS Code | click "Explorer" (window parked offscreen by the WM) | AX press (walk, AXRadioButton) | AX says `AXValue = 1` after the press; screenshot unchanged (stale, see below): **not verified** | no | no |
| VS Code | click into the editor text | AX found only an `AXGroup` → post-pid fallback | **no**: editor didn't take focus; typing went on into the Search field | no | no |
| VS Code | type `<VSC typed>` | post-pid | **yes**: text in the focused Search field (screenshot) | no | no |
| VS Code | key `cmd+a` | post-pid | **yes**: Search field text selected (screenshot); Chromium handles ⌘A itself | no | no |
| VS Code | key `enter` | post-pid | inconclusive (search needs an open folder) | no | no |
| VS Code | scroll editor `dy=1500` | AX found no scroll bar (Monaco draws its own) → post-pid | **no**: still line 1 | no | no |

**Side effect in VS Code.** `AXManualAccessibility = true` is what makes Electron build its AX tree. VS Code took it as a screen reader: the status bar showed "Screen Reader Optimized" and VS Code asked to enable `editor.accessibilitySupport`.

### What failed and why

1. **Posted mouse clicks don't actuate anything in an inactive app** (AppKit, SwiftUI, Chromium). No variant changed that: field 51 (window number), 91/92 (window under the pointer), 40 (target pid), click state, button number, a MouseMoved first, NULL or HID-state source, or mouse event numbers. The events do reach the app: the process exists and nothing errors, but no view acts on them. Most likely an inactive app's window treats the first mouse-down as the click that activates it, and with `PostToPid` the window server neither activates the app nor runs its own hit test (inference, not proven). The research's recipe (window stamps) didn't reproduce here on macOS 27.2. The remaining route is private SkyLight calls: `SLEventPostToPid` plus a "focus without raise" event record (`SLPSPostEventRecordTo`), the way yabai/winctl do it. It was not tried: it's private API and would need its own decision.
2. **Posted scroll wheels are ignored** by NSScrollView and by Chromium in an inactive app, for the same unproven reason. AX works where the app exposes a scroll bar (AppKit). Apps that draw their own (Monaco, many web views) don't expose one.
3. **⌘ shortcuts through the menu bar don't run** in an inactive app. Posted ⌘ key events reach the app (plain keys work) but not its menu key equivalents. Pressing the menu item through AX reports success but does nothing: an inactive app never validates its menus, so the items stay disabled (`AXEnabled = false`). Chromium handles some ⌘ keys inside the page (⌘A worked in VS Code), so it depends on the app.
4. **The app's AX hit-test follows the screen's z-order.** Where another app's window covers the target, `AXUIElementCopyElementAtPosition(app, …)` answers something else (TextEdit: its `AXMenuBar`). The fix is a walk down the target window's own AX tree (the `AXWindows` entry with the window's frame), depth first, topmost child first, stopping at the first control or text input. One branch isn't enough because web content has full-window overlay groups that contain every point.
5. **Web content gives `AXPress` to plain `AXGroup`s.** Pressing one returns success and does nothing a click would (no focus, no caret). Presses are limited to control roles (button, radio, check box, link, menu item, pop-up, disclosure); anything else falls back.
6. **AX actuates everything, including window chrome.** The green button entered full screen, which switched Spaces and brought TextEdit forward: the one case where the frontmost app changed. Title-bar buttons (`AXSubrole` `AXCloseButton`/`AXMinimizeButton`/`AXZoomButton`/`AXFullScreenButton`) need a guard.
7. **Screenshots of background Chromium windows can be stale.** Chromium stops painting a window that is occluded or offscreen (here, parked by the window manager), and `screencapture -l` shows its last frame. AppKit apps (Calculator, TextEdit) did redraw. An AX read-back (focused element's value, selection, a radio's `AXValue`) is the reliable check.
8. **Key events need a source with a keyboard layout.** With a NULL source, the first Return in TextEdit showed no newline in the next screenshot. A newline did appear later, so the result is inconclusive. The keys now use the HID-state source, as the default path does, and Return, arrows and Shift+arrow were verified by AX read-back.

## Recommended final design

Keep one entry point per op. Try the background route; when it can't act (or can't prove it acted), fall back to today's foreground path explicitly and say so in the answer (`"mode": "background" | "foreground"`), so the agent knows the user's pointer and front were touched.

| Op | Background route (no pointer, no activation) | Fallback to foreground |
| --- | --- | --- |
| `click` (left, single) | AX: control at the point (hit-test, else window-tree walk) → `AXPress`; text field/area → `AXFocused` + caret from `AXRangeForPosition`. Refuse title-bar buttons in background. | Anything else: generic groups, canvas, editor surfaces (Monaco), right/middle/double clicks. Posted clicks never worked, so don't ship them. |
| `type` | `CGEventPostToPid` key events with the text (worked in all three apps). | Not needed in these tests; keep it for apps that read raw keycodes only. |
| `key` | Plain keys and Shift/Ctrl/Alt combos: `CGEventPostToPid` with an HID-state source. | ⌘ combos: menu key equivalents need the active app. Use foreground unless the app is known to handle them in-page (Chromium). |
| `scroll` | AX: scroll area at the point → `AXVerticalScrollBar.AXValue` moved by `dy / (content − visible)`. | No scroll bar exposed (custom-drawn scrolling): foreground. Posted wheels never worked. |
| any | — | Foreground = today's `focus()` + HID path. Optional improvement: put the previous frontmost app and the pointer back afterwards (`CGWarpMouseCursorPosition`), which shortens the interruption but doesn't avoid it. |

Also:

- Return a read-back in each answer, such as the focused element's role, text length and selection, or the pressed element's value. A background Chromium window's screenshot can be stale.
- Set `AXManualAccessibility` only when the app's AX tree is empty, and document the side effect (VS Code switches to screen-reader mode).
- Accessibility is already required for input today, so this needs no new permission.

### A visible "own pointer"

In background mode no real pointer exists, so showing where the agent acted needs an overlay: a borderless, transparent, click-through `NSWindow` (`ignoresMouseEvents = true`, clear background, `canJoinAllSpaces | stationary | ignoresCycle`) ordered just above the target window (`order(.above, relativeTo: targetWindowNumber)`). It draws a pointer image at the last action point and follows the target window when it moves. The `--screen` CLI exits after every op, so the overlay has to live in a long-running process (the GPUI app, or a small helper the CLI talks to) and be told about each action point. That is more than trivial, so it wasn't built.

### Not covered

- How Codex (or any other agent) implements this wasn't examined here.
- The private SkyLight route for real background clicks and wheels wasn't tried (see 1).
- Windows and Linux: unchanged. macOS only.
