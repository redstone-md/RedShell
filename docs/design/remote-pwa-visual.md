# RedShell Remote: visual contract

Status: accepted for 0.0.3. Companion to [remote-server.md](remote-server.md), which owns the product and the protocol. This document owns how the PWA looks, moves and reads. Where it gives a value, use that value.

## Direction

RedShell Remote is the desktop app's quiet sibling on a phone. It keeps the same warm near-black, the same hairlines instead of shadows and the same red. The terminal is the content and runs edge to edge; the chrome around it is small, flat and out of the way until an agent needs something. Red is reserved for that moment. When a session waits for your decision or your words, it turns red, rises to the top of the inbox and opens a sheet under your thumb. Everything else stays neutral, so a glance at the inbox answers one question first: is anything waiting for me? Paths, commands, diffs and hostnames are set in mono because they are data; everything a person reads as language is set in the system UI font, so the app feels native on iOS and Android.

**Avoid:**
- decorative gradients;
- glows and coloured shadows;
- glass or blur panels;
- purple or blue brand accents;
- emoji;
- illustrations in empty states;
- generic SaaS cards with icons in coloured circles;
- uppercase tracked labels;
- numbered section chrome;
- badges that only decorate;
- shimmer skeletons;
- pulsing anything other than the working cursor;
- third-party agent logos;
- a tab bar.

The app has one home, the inbox, and everything else is one step from it.

## 1. Tokens

### 1.1 Source of truth

- The PWA imports `crates/redshell-theme/themes/redshell.css` unchanged, through Vite with `server.fs.allow` set to the repo root. That file is the shadcn token set the desktop uses: `--background`, `--card`, `--primary`, `--border` and the rest.
- `web/src/styles/tokens.css` adds only the PWA tokens below, built on those variables.
- The theme is the `.dark` class on `<html>`, as in `redshell.css`. Appearance follows the system by default, and Settings can pin it to Dark or Light.
- `index.html` ships `<html class="dark">`, so a dark-first app never flashes light. A small external script in `<head>`, loaded before the stylesheet and allowed by the CSP as `'self'`, removes the class when the system or the stored choice is light.

### 1.2 Colour

**Surfaces and text** (hex values are the resolved oklch from `redshell.css`):

| Token | Dark | Light | Use |
|---|---|---|---|
| `--background` | `#0f0b0b` | `#fefcfc` | Page, terminal, headers. |
| `--card` | `#181212` | `#ffffff` | List groups. |
| `--popover` | `#1b1414` | `#ffffff` | Sheets, menus, dialogs, toasts. |
| `--sunken` = `var(--sidebar)` | `#0b0707` | `#faf7f7` | Command and diff previews, the wide-layout sidebar. |
| `--secondary` | `#261e1e` | `#f6f1f1` | Secondary buttons, key caps, segmented track. |
| `--muted` | `#231c1c` | `#f6f1f1` | Input fill, skeleton blocks. |
| `--accent` | `#342120` | `#faeaea` | Pressed row, selected row. |
| `--foreground` | `#f4efef` | `#170f10` | Primary text (17.1:1 / 18.4:1). |
| `--muted-foreground` | `#a19595` | `#736565` | Secondary text, timestamps, placeholders (6.8:1 / 5.4:1). |
| `--border` | white 8% | `#e8e1e1` | Hairlines, group outlines. |
| `--input` | white 12% | `#e8e1e1` | Desktop token, not used by the PWA. |
| `--field-border` (new) | white 36% `#666363` | oklch(0.64 0.012 17) `#938989` | Outline of inputs, the composer field and unchecked controls. 3.3:1 against the page, which meets the 3:1 non-text minimum. |

There is no fainter text tier. Anything quieter than `--muted-foreground` fails contrast, so it is not used for text.

**The red:**

| Token | Dark | Light | Use |
|---|---|---|---|
| `--primary` | `#f5414e` | `#dc233a` | Red text and marks: cursor, focus ring, selected-row edge, the dot of the attention badge. 5.3:1 on dark, 4.7:1 on light. |
| `--primary-solid` (new) | `#dc233a` | `#dc233a` | Fill of primary buttons in both themes. `--primary-foreground` `#fff8f8` on it is 4.6:1. Dark `--primary` under white text would be 3.5:1, so it is never a button fill. |
| `--primary-solid-pressed` | `#c51b32` | `#c51b32` | Pressed fill. |
| `--destructive` | `#f94144` | oklch(0.53 0.22 27) `#cd0011` | Failed exits, destructive text actions, form errors. 4.5:1 on dark `--secondary`, and 5.2:1 on light `--secondary`. The light value overrides `redshell.css` (`#e7000b`), whose 4.3:1 on `--secondary` fails. |

**Red means you.** Red appears in only these places:

- a session waiting for a decision (approval) or for words (input);
- the single primary action on a screen, including the composer's send button;
- the terminal cursor;
- the focus ring;
- the 2px edge of the selected row (a session, or the current footer row) in the wide layout, as on the desktop.

Everything else that marks "on" or "selected" (switches, checkmarks, the latched Ctrl key, the selected segment) uses `--foreground`.

Deny is neutral. A failed exit uses `--destructive` with an `×` glyph and the word "Failed", never a dot or a pill, so it never reads as "waiting for you". Every state carries its own glyph and word, so colour is never the only signal.

**State colours:**

| State | Token | Dark | Light | Glyph and label |
|---|---|---|---|---|
| Working | `--state-working` = `--foreground` | | | Block cursor, pulsing; "Working". |
| Needs approval | `--state-attention` = `--primary` | text `#ff6367` on `#331819` | text `#c2152f` on `#fcebed` | Filled 8px dot; "Approval". Tinted pill. |
| Needs input | `--state-attention` | same | same | 8px ring, 2px stroke; "Your turn". Tinted pill. |
| Finished | `--state-done`, oklch(0.72 0.15 160) / oklch(0.52 0.13 160) | `#2fc183` | `#007f4e` | Lucide `check`; "Done". |
| Idle | `--muted-foreground` | | | 8px ring, 1.5px stroke; "Idle". |
| Ended, exit 0 | `--muted-foreground` | | | Lucide `square`, 12px; "Ended". |
| Failed, exit ≠ 0 | `--destructive` | | | Lucide `x`; "Failed · 1" (the exit code). |
| Warning (timeouts, reconnecting) | `--state-warn`, oklch(0.8 0.15 80) / oklch(0.55 0.13 75) | `#f0b135` | `#9d6400` | Lucide `clock` or `wifi-off`. |

- **Hues.** Done and warning reuse the hues of `--chart-2` (160) and `--chart-4` (80) from the theme; their lightness is adjusted for text contrast.
- **Attention pill.** `--attention-fg` is oklch(0.7 0.19 22) `#ff6367` on dark and oklch(0.52 0.2 22) `#c2152f` on light. `--attention-bg` is `color-mix(in oklch, var(--primary) 12%, var(--card))` on dark (≈ `#331819`) and 9% on light (≈ `#fcebed`). All pill and state texts measure at least 5:1.
- **Shell and SSH sessions** have no agent state, so they show no badge while running. They show only Ended or Failed.

**Diff:**

| Token | Dark | Light |
|---|---|---|
| `--diff-add-bg` (green 12% over `--sunken`) | `#0f1d16` | `#d7ece4` |
| `--diff-del-bg` (red 14% / 10% over `--sunken`) | `#2c0f11` | `#f7e1e4` |
| `--diff-add-fg` (sign column, `+N`) | `#68d7a1` | `#00683d` |
| `--diff-del-fg` (sign column, `−N`) | `#fb9795` | `#af2934` |

Code text on both tints stays `--foreground` (15:1).

**Terminal:**

- **Dark.** The xterm theme comes from `redshell.css`: `--terminal-background`, `--terminal-ansi-0…15`, cursor `--primary`, cursor text `--primary-foreground`, selection `--primary` at 28%.
- **Light.** `redshell.css` has no light ANSI block, so light does what the desktop does in `crates/redshell-theme/src/theme.rs`: the ANSI colours come from `TerminalPalette::default_for(Light)`, and the rest from the UI tokens:
  - background `--background`;
  - foreground `--foreground`;
  - ANSI `#18181b #dc2626 #16a34a #a16207 #2563eb #9333ea #0891b2 #71717a #52525b #ef4444 #22c55e #ca8a04 #3b82f6 #a855f7 #06b6d4 #27272a`;
  - cursor `--primary`;
  - selection `--primary` at 28%.

**Scrims:**
- **Under sheets:** black 55% (dark) and `rgb(23 15 16 / 30%)` (light, the warm near-black of `--foreground`). The terminal behind stays legible as context.
- **Under centred dialogs:** black 72% (dark, the desktop's value) and `rgb(23 15 16 / 45%)` (light).

### 1.3 Type

**Fonts:**
- `--font-sans`: `system-ui, -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, "Helvetica Neue", Arial, sans-serif`.
- `--font-mono`: `"JetBrains Mono", ui-monospace, "SF Mono", Menlo, "Cascadia Mono", "Roboto Mono", monospace`.

**JetBrains Mono** (OFL, the desktop's first fallback) is self-hosted, since the strict CSP rules out a CDN:
- Regular 400 and Bold 700, as woff2 in `web/public/fonts/`, about 90 KB each with the Latin, Latin-1, box-drawing, block-element and arrow ranges kept;
- `font-display: block`;
- the terminal opens only after `document.fonts.load("13px 'JetBrains Mono'")` resolves, so xterm measures the right cell;
- glyphs it lacks (`⏺`, `✻` and the like in agent TUIs) fall back to the system mono, which is acceptable.

**Dynamic Type:**
- `html { font: -apple-system-body; font-family: var(--font-sans); }` inside `@supports (font: -apple-system-body)`, so `1rem` follows the iOS text size setting (17px by default).
- Everywhere else, `1rem` is 16px and follows the browser's font-size setting.
- All UI sizes are in rem. The terminal is the exception: it is set in px and changed only by pinch or the font-size setting.

| Token | Size | ≈ px (16 / iOS 17) | Line height | Weight | Use |
|---|---|---|---|---|---|
| `--text-title` | 1.75rem | 28 / 30 | 1.15 | 600, -0.015em | Large screen titles. |
| `--text-heading` | 1.0625rem | 17 / 18 | 1.3 | 600 | Header titles, sheet titles. |
| `--text-body` | 1rem | 16 / 17 | 1.4 | 400; 500 for row titles and buttons | Body, rows, inputs, buttons. |
| `--text-footnote` | 0.8125rem | 13 / 14 | 1.35 | 400; 500 for section headers | Second lines, section headers, helper text. |
| `--text-caption` | 0.75rem | 12 / 13 | 1.3 | 500 | Badges, counters. |
| `--mono-body` | 0.8125rem | 13 / 14 | 1.5 | 400 | Command and diff previews, paths, hosts. |
| `--mono-caption` | 0.75rem | 12 / 13 | 1.3 | 400 | The cwd under a session header title. |
| `--mono-code` | 1.25rem | 20 / 21 | 1.2 | 500, 0.08em | The pairing code input. |
| Terminal | 13px fixed | 13 | 1.2 | 400 / 700 | xterm, 10–20px by pinch. |

- Section headers are sentence case in `--text-footnote` 500 `--muted-foreground`, never uppercase.
- Numbers that update, such as counters and timers, use `font-variant-numeric: tabular-nums`.
- Inputs never go below 16px computed (`--text-body`), so iOS never zooms on focus.

### 1.4 Spacing, sizes, radii

- **Spacing:** a 4px base, matching `redshell_ui::theme::space`: 2, 4, 6, 8, 10, 12, 16, 20, 24, 32, 40.
- **Gutters and gaps:** the screen gutter is 16px. Groups are 24px apart, and a section header sits 8px above its group.
- **Fixed heights:**
  - header 52;
  - single-line row 48;
  - session row 68;
  - key bar 44;
  - composer row 56 (40px field);
  - default button 44;
  - large button 52;
  - input 48.
- **Touch targets:** at least 44×44px everywhere. Smaller visuals, such as a 32px key cap or a 36px send button, get their hit area from padding.
- **Radii:** `--radius` stays at the theme's 10px.

| Token | Value | Use |
|---|---|---|
| `--radius-sm` | 6px | Key caps, chips. |
| `--radius-md` | 8px | Preview blocks, agent tiles, tooltips. |
| `--radius-lg` | 10px | Buttons, inputs, segmented control, toasts. |
| `--radius-xl` | 14px | List groups, dialogs. |
| `--radius-sheet` | 16px | Top corners of bottom sheets. |
| `--radius-full` | 9999px | Badges, the send button. |

### 1.5 Elevation

Elevation is hairlines first, shadow only where something floats over the terminal.

| Level | What | Dark | Light |
|---|---|---|---|
| 0 | Page, terminal, header | `--background`, no shadow | same |
| 1 | List groups | `--card` + 1px `--border` | same |
| 2 | Sheets, dialogs | `--popover` + 1px `--border` + scrim, no shadow | adds `0 -8px 32px rgb(23 15 16 / 10%)` for sheets and `0 8px 24px rgb(23 15 16 / 12%)` for dialogs |
| 3 | Toasts, banners, menus | `--popover` + 1px `--border` + `0 8px 24px rgb(0 0 0 / 50%)` | `0 4px 16px rgb(23 15 16 / 12%)` |

Menus float over the page without a scrim, so they take the level-3 shadow to separate from the rows beneath them in the dark theme.

The header gets its bottom hairline only once content has scrolled under it.

### 1.6 Motion

| Token | Value | Use |
|---|---|---|
| `--dur-press` | 100ms | Press feedback, colour changes. |
| `--dur-fast` | 160ms | Fades, badge swaps, the small title in the header, toast exit. |
| `--dur-base` | 240ms | Toast and banner entry, inbox reorder, sheet close. |
| `--dur-sheet` | 340ms | Sheet open. |
| `--ease-out` | `cubic-bezier(0.23, 1, 0.32, 1)` | Everything that enters or reacts. |
| `--ease-sheet` | `cubic-bezier(0.32, 0.72, 0, 1)` | Sheets, the iOS sheet curve. |
| `--ease-in` | `cubic-bezier(0.4, 0, 1, 1)` | Exits. |

**What moves:**
- **Sheets** slide up from the bottom edge, 340ms open and 240ms close. Drag follows the finger 1:1. Releasing past 30% of the height or faster than 500px/s dismisses; otherwise the sheet springs back.
- **Buttons** scale to 0.97 while pressed. Rows tint to `--accent` while pressed, with no scale.
- **Inbox reorder:** a session moving into Needs you uses a FLIP translate, 240ms.
- **Badges** cross-fade on state change, 160ms.
- **Toasts and banners** enter with 8px of translate plus a fade.
- **Mobile navigation into a session:** a 200ms fade with 16px of translate from the right, through the View Transitions API where the browser has it and instantly where it doesn't. Back reverses it. There is no custom edge-swipe gesture.
- **The working cursor** is a 6×11px block in `--state-working` that pulses opacity 1 → 0.3 over 1.2s, ease-in-out, alternating. Every cursor on screen shares one phase: set `animation-delay` to `-(performance.now() % 2400)ms` at mount so the rows never shimmer out of step. It echoes the cursor block in the app icon.

**What never moves:**
- terminal output and scrolling;
- theme switches;
- numbers and timers (they change in place);
- route changes in the wide layout;
- the key bar and composer when the keyboard opens (they are pinned, not animated).

**Reduced motion** (`prefers-reduced-motion: reduce`):
- transforms are replaced by 160ms opacity fades;
- the reorder and the navigation are instant;
- the working cursor stays solid;
- sheet drag still tracks the finger, because it is direct manipulation.

## 2. Platform rules

### 2.1 Safe areas and the keyboard

- **Safe-area insets.** The viewport is `width=device-width, initial-scale=1, viewport-fit=cover, interactive-widget=resizes-content`, and `env(safe-area-inset-*)` is the contract:
  - the header pads `top`;
  - the bottom-most chrome (key bar, sheet action rows, sticky buttons) pads `bottom`;
  - the wide layout and landscape pad `left` and `right`.
- **Reference frame.** Sketches use the iPhone frame of 390×844, with a 47px top inset and a 34px bottom inset.
- **Keyboard.** The session view pins its bottom chrome to `visualViewport`:
  - the key bar sits directly on the keyboard, with the composer above it;
  - the bottom inset collapses to 0 while the keyboard is up;
  - Android Chrome resizes the layout itself through `interactive-widget`, and iOS needs the `visualViewport` resize and scroll listeners. That subscription is the one allowed effect.
- **The keyboard never resizes the PTY.** The terminal keeps its rows inside a clipped container, so agent TUIs don't reflow every time the keyboard toggles. Only rotation and pinch-zoom change the grid, debounced by 150ms.
- **The clip follows the cursor.** With the keyboard up, about 19 of 39 rows fit. The visible window is the block of rows that ends at the cursor row, clamped to the grid: offset = clamp(cursorRow + 1 − visibleRows, 0, rows − visibleRows). An agent's input box at the bottom and a shell prompt on row 1 after `clear` both stay in view. The offset updates on cursor moves at most once per animation frame, with no animation.

### 2.2 Haptics

- **Android.** Haptics use `navigator.vibrate`, and only to confirm an action that already has a visual result:
  - 10ms on Allow, Deny and Always allow;
  - 8ms when the Ctrl key latches;
  - 15ms when a sheet passes its dismiss threshold.
- **iOS.** Safari has no Vibration API. The only haptics on iOS come from native `<input type="checkbox" switch>` toggles in Settings, on versions that support them. There are no workarounds.
- Haptics never carry meaning on their own.

### 2.3 Accessibility

**Contrast.** Every text pair in §1.2 is at least 4.5:1. Focus rings, the selected-row edge and red marks are at least 3:1 against their surface.

**Focus.**
- `:focus-visible` gets the desktop ring: `box-shadow: 0 0 0 3px color-mix(in oklch, var(--ring) 35%, transparent)`, plus a 1px `--ring` border on inputs.
- Focus never lands on Allow by default.
- When a sheet opens, focus moves to its title (`tabindex="-1"`). Esc and the dismiss drag close it without answering.

**Screen readers.**
- State badges are real text.
- The working cursor and agent tiles are `aria-hidden`; the agent name is in the row's accessible name, for example "aurora, Claude Code, Working, 2 minutes ago".
- A single polite live region announces arrivals, for example "Claude in aurora needs approval".
- Sheets are `role="dialog"` with `aria-modal="true"` and `aria-labelledby` set to their title.
- Key bar keys have labels: "Escape", "Tab", "Control, latched", "Arrow up" and so on. Tab also exposes a "Shift Tab" custom action, so screen-reader users don't need the long-press.
- xterm's `screenReaderMode` is a switch in Settings → Appearance.

**Text size.**
- Layouts reflow at 200% text: rows grow in height, titles wrap to two lines before truncating, and the key bar scrolls horizontally rather than shrinking keys.
- Nothing fixes a height that holds text except the 44px key bar (its labels are 13px mono and capped at 1.25× scaling) and the header row.

**Touch.** Targets are at least 44px, and adjacent targets have at least 8px between their visuals.

**Language.** Copy is sentence case, plain and short. Errors say what happened and what to do next.

## 3. Components

### 3.1 Buttons

| Variant | Fill | Text | Use |
|---|---|---|---|
| Primary | `--primary-solid`, pressed `--primary-solid-pressed` | `--primary-foreground` | One per screen or sheet: Allow, Start, Sign in with passkey, Continue. |
| Secondary | `--secondary` + 1px `--border` | `--foreground` | Deny, Always allow, Cancel, Retry. |
| Ghost | none; `--accent` when pressed | `--foreground` | Answer in terminal, header icon buttons, Show all. |
| Destructive | `--secondary` | `--destructive` | End session, Revoke, Sign out. Always followed by a confirm. |

- **Sizes:** large 52px (sheet action rows, auth, sticky Start), default 44px, icon 44×44 with a 20px Lucide icon. All have `--radius-lg`, `--text-body` 500 and 16px horizontal padding.
- **Disabled:** 40% opacity. A pending action shows a 16px spinner in place of the label and keeps the width.
- **Icons:** Lucide via `lucide-react`, the same set the desktop vendors in `crates/redshell-ui/icons`, at a 1.75px stroke and in `currentColor`.

### 3.2 Inputs

- **Shape:** 48px tall, `--muted` fill, 1px `--field-border` outline, `--radius-lg`, 12px horizontal padding, `--text-body`.
- **Label:** above the field in `--text-footnote` 500.
- **Helper or error:** below the field in `--text-footnote`. Errors are `--destructive` with a 14px `circle-alert` icon, and `aria-describedby` links them to the field.
- **Inline errors everywhere** (under a field, above a sheet's actions, in a dialog) use that same form: the 14px `circle-alert`, `--text-footnote` `--destructive`, and a sentence that ends with a period ("Username or password is incorrect.").
- **Focus:** a 1px `--ring` border plus the ring. Mono values (host, path) use `--mono-body` at 16px.
- **Passwords:** a 44px eye toggle sits inside the field on the right.
- **Gutters:** forms of stacked fields keep everything on the 16px screen gutter: body text, labels, inputs and errors. Only section headers and footnotes of inset groups sit at 20px.

**Field row.** Forms with many short values (an SSH host, a port forward) use inline rows inside a group instead of stacked fields: a 48px row with the label on the left in `--text-body` and the value as a right-aligned input, as a read-only row shows it, with a placeholder that shows the kind of value expected ("prod-api", "10.0.4.12", "22"). The row tints `--accent` while its field has focus. Helpers and errors go under the group as a footnote, linked with `aria-describedby`.

**Switch.** The native `<input type="checkbox" switch>` where supported, otherwise a styled checkbox:
- 51×31px, with a 27px thumb;
- when on, the track is `--foreground` and the thumb is `--background`;
- when off, the track is `--secondary` with a 1px `--field-border`; the thumb is `--muted-foreground` on dark, and on light it is white with a 1px `--field-border` and `0 1px 2px rgb(23 15 16 / 20%)`, so it reads on the pale track;
- the whole row is the target.

### 3.3 Segmented control

- 44px tall, `--secondary` track, `--radius-lg`, 2px inner padding.
- The selected segment is `color-mix(in oklch, var(--foreground) 12%, var(--secondary))` with 1px `--border` (dark: lighter than the track, so it reads as raised, not pressed in) or `#fff` with `0 1px 2px rgb(23 15 16 / 10%)` (light). Its label is `--foreground` 500; the others are `--muted-foreground`.
- The selection slides 200ms `--ease-out`, or switches instantly under reduced motion.
- It is a `radiogroup`, and arrow keys move the selection.

### 3.4 List row and group

- **Group:** `--card`, 1px `--border`, `--radius-xl`, inset 16px from the screen edges. Rows inside are separated by `--border` hairlines that are inset to the text start.
- **Single-line row:** 48px, the label in `--text-body`, and a trailing value in `--muted-foreground` and/or a `chevron-right` 16px. Detail rows end in a chevron; action rows don't.
- **Leading marks:** rows of things (sessions, agents and shells in New session, SSH hosts) lead with the 32px tile of §3.5, and their hairlines are inset to the text after it. Action rows ("Add port forward") lead with a 20px glyph in `--muted-foreground`.
- **Two-line row:** 60px, with the title in `--text-body` 500 and the subtitle in `--text-footnote` `--muted-foreground` (mono for hosts and paths).
- **Section header:** `--text-footnote` 500 `--muted-foreground`, 16px from the screen edge plus 4, with an optional count after one space in the same style.
- **Footnote under a group:** `--text-footnote` `--muted-foreground`, 8px below it. This is where explanations live, not in the rows.

### 3.5 Session row (the inbox card)

A two-line row inside a group, 68px tall, and the whole row is one target.

```
╭────────────────────────────────────────╮
│ ┌──┐ aurora                         2m │  line 1: title, time
│ │CC│ ● Approval  npm run test -- --w…  │  line 2: badge, detail
│ └──┘                                   │
╰────────────────────────────────────────╯
  12 │32│12│ text column              │12
```

**Agent tile:** 32×32, `--radius-md`, `--secondary` fill, centred.
- Agents show a two-letter mono monogram in `--text-caption` 700 `--foreground`: CC for Claude Code, CX for Codex, OC for OpenCode, and the profile name's first two letters for any other agent.
- Shells show Lucide `terminal` and SSH sessions show Lucide `server`, both 16px.
- The tile is never red.

**Line 1:**
- The title is the session title, or the folder's basename (the host name for SSH), in `--text-body` 500, on one line with an end ellipsis.
- The time since the last state change is in `--text-footnote` `--muted-foreground` with tabular numbers: "now", "2m", "1h", "Tue".

**Line 2:**
- The state badge (§3.6), then 6px, then the detail on one line with an ellipsis.
- After a bare badge ("Ended", "Done", "Working") a ` · ` in `--muted-foreground` sits between them, 6px either side, so the label and the detail never run together. A tinted pill is its own separator.
- In Needs you rows the detail is `--foreground` mono: the command, the file being edited ("edit src/lib/feed.ts") or the question.
- In other rows it is `--muted-foreground` mono: the last line of output, with ANSI stripped. A line that is only prompt characters (`>`, `$`, `❯`, `›`, `#`, `%`) says nothing and is left out.
- While a row's menu is open, the row stays tinted `--accent`.

**Interaction:**
- Pressing tints the row `--accent`.
- Long-press, or right-click on desktop, opens a menu with Rename, Copy path and End session (destructive, confirmed).
- There are no swipe actions.

### 3.6 State badge

- Inline-flex, at least 20px tall, `--text-caption` 500, and a 6px gap between glyph and label.
- The two attention states have a pill with 8px horizontal padding and `--radius-full`, filled as in §1.2. All other states are a bare glyph and label with no fill.
- Glyphs and labels are in the §1.2 table.
- The badge is text in the accessibility tree, and the glyph is `aria-hidden`.

### 3.7 Key bar

44px tall, flush to the keyboard (or to the bottom inset), with a `--background` fill and a top hairline.

```
┌──────────────────────────────────────────┐
│ esc  tab  ctrl │ <-  up  dn  -> │ paste  │
└──────────────────────────────────────────┘
  5 + 44 + 45 + 47 + 9 + 4×44 + 9 + 44 + 5 = 384
```

The bar holds eight keys at 390px, with 6px to spare: three modifiers, four arrows and Paste (the modifiers as wide as their labels need, the rest 44px), with two 9px dividers (a 1px rule and 4px either side) and 5px end padding. On a narrower phone the bar scrolls sideways.

**Key caps:**
- 32px tall visuals, at least 36px wide (4px side padding around the label), each in a target 8px wider and at least 44×44, so every pair of caps is 8px apart; `--secondary` fill, `--radius-sm`;
- labels are `--mono-body` lowercase, with arrows as Lucide `arrow-left`, `arrow-up`, `arrow-down`, `arrow-right` and Paste as `clipboard-paste`;
- the dividers are a 1px hairline, 20px tall and centred;
- on screens narrower than 390px, or at large text sizes, the row scrolls horizontally with Paste last. Keys never shrink.

**Keys:**
- **Esc** sends `\x1b`.
- **Tab** sends `\t`.
- **Long-press Tab (350ms)** sends Shift+Tab (`\x1b[Z`), which cycles Claude Code's permission modes. The cap shows a 9px `⇧` inside it, 3px from its top and 4px from its right, in `--muted-foreground` as the hint (the cap takes 10px of right padding for it), and the Android haptic fires when the long-press registers.
- **Ctrl** is a sticky modifier:
  - one tap latches it for the next key, filling the cap with `--foreground` and turning its label `--background`;
  - a double tap locks it, adding a 2px `--background` underline to the label until the next tap;
  - the next key, from the bar or the keyboard, is sent as a control character.
- **Arrows** use the session's application-cursor mode from the snapshot. Long-press repeats after 400ms, every 60ms. Up and down are also the shell's and the agent's history keys (the "↑↓ history" of `remote-server.md`); there is no separate history control.
- **Paste** reads the clipboard after a tap, which iOS requires, and sends it bracketed when the session has bracketed paste on.

**Wide layout.** With `pointer: fine` and a hardware keyboard, the key bar is hidden and a 44px `keyboard` icon button in the session header toggles it.

### 3.8 Composer

A 56px row above the key bar: a 40px field with 8px vertical padding, 12px side insets and a 36px circular send button.

```
┌──────────────────────────────────────────┐
│ ╭──────────────────────────────────╮ (^) │
│ │ Message Claude                   │     │
│ ╰──────────────────────────────────╯     │
└──────────────────────────────────────────┘
```

**Field:**
- `--muted` fill, 1px `--field-border`, `--radius-lg`, `--text-body` (16px minimum) and `--font-sans`; shell and SSH sessions, whose input is a command, use `--font-mono` at 16px;
- it grows to 5 lines (about 140px) and then scrolls;
- placeholders: "Message Claude" (or Codex, or OpenCode), "Command" for shells, "Command on prod-api" for SSH;
- a tap focuses it with the 1px `--ring` border alone; the focus halo of §2.3 is for keyboard focus with a fine pointer.

**Send:** a 36px circle inside a 44px target, always present, 12px from the right edge (as the field is from the left). It sits on the field's bottom edge, 2px inside it, so on a multi-line field it stays next to the last line.
- **With text:** `--primary-solid` with a white Lucide `arrow-up`. It sends the text followed by `\r`, bracketed when the text has newlines and the session has bracketed paste on.
- **Empty:** `--secondary` with a `--foreground` Lucide `corner-down-left`, labelled "Return". It sends `\r` alone, which confirms an option the agent's TUI has highlighted.
- The two faces cross-fade over 160ms.
- Return on the phone keyboard also sends (`enterkeyhint="send"`). On desktop, Enter sends and Shift+Enter adds a newline.

**Wide layout:** the field and the send button are capped at 720px together, starting from the terminal's left edge; the row's hairline and fill still span the pane. Compose stays the default with a fine pointer too, so the composer never moves between layouts.

**Modes:**
- **Compose** is the default for every session.
- **Direct.** Tapping the terminal focuses xterm. Keys then go straight to the PTY, the composer row collapses (the terminal grows by 56px) and the key bar stays where it is. When xterm loses focus, which happens when the keyboard is dismissed, the composer comes back. There is no mode button: the composer is visible exactly when xterm doesn't have focus.

### 3.9 Approval sheet

The most important surface in the app. It is a bottom sheet with a grabber (36×5px, `--muted-foreground` at 40%, 8px from the top), `--popover`, `--radius-sheet` top corners, 16px side padding, and a maximum height of 88% of the visual viewport. The preview scrolls inside it; the header and the action rows never scroll.

**Command variant (Bash):**

```
╭──────────────────────────────────────────╮
│                  ────                    │  8 + 5 + 11
│ ┌──┐ Claude wants to run         1 of 2  │  24  heading
│ │CC│ aurora · waiting 2m                 │  20  footnote, muted, mono for path
│ └──┘                                     │  12
│ Reinstall dependencies from scratch      │  22  tool description, body
│ ╭──────────────────────────────────────╮ │  8
│ │ $ rm -rf node_modules && npm ci      │ │  preview, mono 13/1.5,
│ │                                      │ │  8 lines max, then "Show all"
│ ╰──────────────────────────────────────╯ │  16
│ ╭──────────────────────────────────────╮ │
│ │ Always allow  npm ci:*               │ │  44  secondary
│ ╰──────────────────────────────────────╯ │  8
│ ╭─────────────╮ ╭──────────────────────╮ │
│ │    Deny     │ │        Allow         │ │  52  secondary 1fr | primary 2fr
│ ╰─────────────╯ ╰──────────────────────╯ │  4
│            Answer in terminal            │  44  ghost
│                                          │  34  bottom inset
╰──────────────────────────────────────────╯
```

**Header:**
- The agent tile, then the verb line in `--text-heading`: "Claude wants to run", "wants to edit", "wants to create", "wants to fetch" or "wants to use <Tool>".
- Under it, the session title, then "waiting 2m".
- When less than 60s of `approval_timeout_secs` remain, "waiting 2m" becomes "expires in 0:45" in `--state-warn` with tabular numbers.
- "1 of N" in `--muted-foreground` at the right when several requests are queued in this session.

**Preview:**
- The tool's `description` field, when present, goes above the block as body text.
- The block is `--sunken`, `--radius-md`, 12px padding, `--mono-body` without ligatures (it shows the characters that will run), and wraps with a 2-character hanging indent. It never scrolls horizontally.
- A `$ ` prompt in `--muted-foreground` starts each command.
- The description and block scroll together in the sheet's middle, which never shrinks below 120px (about five lines). When it clips, a 24px fade into `--popover` at its bottom says there is more, and a compact ghost "Show all" under it raises the sheet to full height (the page-sheet height of §4.6). The action rows below never move.

**Landscape** (viewport height under 500px): the sheet uses two columns. The header and the preview fill the left; the actions sit in a 280px column on the right, aligned to the bottom, with any error above them.

**Actions, in thumb order (the highest-value action is lowest and to the right):**
- **Allow** (primary, 2fr) and **Deny** (secondary, 1fr), large.
- **Always allow** (secondary, full width, 44) sits above them. It shows the rule it will add, in mono: `npm ci:*`, `Edit(src/**)`. When the request carries no suggestion, the button is absent.
- **Answer in terminal** (ghost) sits below. It returns no decision and closes the sheet, the terminal shows Claude's own dialog, and the app switches to direct mode.

**Accidental-tap guard:** the action rows ignore input for 500ms after the sheet appears. The sheet may rise while the user is typing in the terminal.

**Diff variant (Edit, MultiEdit, Write):**

```
│ ┌──┐ Claude wants to edit        1 of 1  │
│ │CC│ aurora · waiting 12s                │
│ └──┘                                     │
│ ╭──────────────────────────────────────╮ │
│ │ src/lib/feed.ts            +12  −3   │ │  file header 36, hairline below
│ ├──────────────────────────────────────┤ │
│ │   const releases = await getRel…     │ │  context line
│ │ − return releases                    │ │  --diff-del-bg
│ │ + const range = parseRange(params)   │ │  --diff-add-bg
│ │ + return getReleases({ range })      │ │
│ │                  ⋯                   │ │  hunk separator, 24
│ ╰──────────────────────────────────────╯ │
```

- **File header:** the path in mono `--foreground`, ellipsized from the start so the file name is kept ("…/lib/feed.ts"), and the counts at the right in `--diff-add-fg` / `--diff-del-fg`, `+12 −3` with a real minus (U+2212). The header stays at the top of the scrolling preview.
- **Lines:**
  - a 2ch sign column in the sign colours, and no line numbers on phones (line numbers appear at 900px and wider, in `--muted-foreground`);
  - lines wrap with the background tint spanning the full row, and a wrapped line hangs 2ch further in than its start (`padding-left: 2ch; text-indent: -2ch`);
  - three lines of context around each hunk.
- **Opening position:** when the diff doesn't fit, the preview opens scrolled to its first change with one line of context above it, under the file header, so a short sheet shows the − and + lines rather than the context.
- **Write** to a new file shows the header label "New file" and all lines as additions, truncated at 40 lines with "Show all 212 lines".
- **MultiEdit** shows each edit as a hunk, separated by `⋯`.

**Other tools** (WebFetch, MCP tools and the rest) show a key-value list inside the sunken block:
- keys in `--text-footnote` `--muted-foreground`, written for people: `url` is "URL", `file_path` "File path", `max_results` "Max results";
- values in mono `--foreground`, which may break after each `/` (a `<wbr>`), so URLs and paths wrap between segments rather than inside a name;
- values that are prose (a prompt or question of three or more words, without code punctuation) in sans `--text-body`;
- long values clamped to 4 lines with "Show all".

**Lifecycle:**
- **Arrival while you are in that session:** the sheet opens by itself.
- **Arrival from another session:** a banner (§3.11) appears instead.
- **Dismissal** (drag, Esc or scrim tap) doesn't answer. The sheet collapses into a 48px peek bar above the composer reading "● Claude wants to run npm ci", with a "Review" ghost button. Tapping it reopens the sheet.
- **Answered on another device:** the action rows are replaced by a single line, "Allowed on MacBook" or "Denied on MacBook", with a `check` or `x` glyph. The sheet closes after 1.2s, and the next queued request slides in.
- **Timed out:** the action rows are replaced by "Timed out. Claude will ask in the terminal." and an "Open terminal" secondary button.
- **Send failed:** an inline error (§3.2) between the preview and Always allow reads "Couldn't send your answer. Check the connection and try again." The sheet grows upwards to fit it, so the action rows never move under the thumb that just tapped them; in the wide layout the dialog keeps its bottom edge where it opened for the same reason. The buttons stay live, and the sheet stays open.
- **Success:** no toast. The sheet closing and the badge change are the feedback.

### 3.10 Toast

- **Placement:** bottom centre, 12px above the bottom chrome: in a session its bottom is the composer's top (or the peek bar's, or the ended bar's) minus 12px, and it follows the composer as it grows and the keyboard as it opens; elsewhere it sits 12px above the home indicator.
- **Shape:** full width minus 32px, at most 420px wide, 48px minimum height, level-3 surface, `--radius-lg`.
- **Content:** a 16px leading glyph (none, `check` in `--state-done`, or `circle-alert` in `--destructive`), the text in `--text-footnote` `--foreground`, and an optional trailing ghost action such as "Undo" or "Retry".
- **Behaviour:** one toast at a time, shown for 4s, or 6s with an action. Swiping down dismisses it, and it has `role="status"`.
- **Used for:** copy confirmations, a revoked device, a saved host, a failed request with Retry. It is never used to confirm an approval.

### 3.11 Banner (attention from elsewhere)

- **Placement:** at the top, under the status bar, inset 8px, level-3 surface, `--radius-xl`, 64px tall.
- **Content:** the agent tile, then an 8px `--primary` dot and "Codex needs approval" in body 500 on one line with an end ellipsis, the session title in footnote under it, and a compact 36px "Review" ghost button.
- **Behaviour:** shown for 6s, and an upward swipe dismisses it. Tapping it opens that session with its sheet. Only one banner shows at a time, the newest replacing the old one.
- **Where:** only where the arrival isn't already on screen. Never on the inbox, where the row rises into Needs you; never in the wide layout, whose sidebar is the inbox and always visible; and never in the session that asks, where the sheet opens instead. Every arrival is still announced in the live region.

### 3.13 Empty and error screens

One template for every screen with nothing to show or that failed: a 40px Lucide glyph in `--muted-foreground`, a `--text-heading` title, a `--text-body` muted body, and 16px below it the action (or a command block). It sits 18vh down a screen that has a header, or centred on a page that has none.

| Screen | Glyph | Title / body | Action |
|---|---|---|---|
| No sessions | `terminal` | "No sessions yet" / "Start an agent, a shell or an SSH session on pi." | primary New session |
| Sessions failed | `circle-alert` | "Couldn't load sessions" / "The server didn't send the list. Try again in a moment." | Retry |
| Unreachable | `wifi-off` | "Can't reach pi.tail9c2.ts.net" / "Check that you're on your tailnet or network." | Retry |
| Session gone | `square-dashed` | "This session no longer exists" / "It ended and was removed from the server." | Back to sessions (the header keeps its back chevron) |
| Setup link expired | `timer-off` | "This setup link has expired" / how to get a new one | `redshell-server user add` in a `--sunken` mono block, 12px padding, `--radius-md`, never wrapping mid-command |
| No SSH hosts | `server` | "No SSH hosts yet" / where hosts come from | primary Add host |
| Wide, no session open | `terminal` | "No session open" / "Pick a session, or start a new one." | primary New session |

### 3.12 Passkey button

- The large primary button, full width, labelled "Sign in with passkey" with the FIDO Alliance passkey icon (person with key, the standard mark, 20px, in `currentColor`) on the left.
- While the platform ceremony runs, the label stays and a spinner replaces the icon.
- Cancelling the system sheet is silent; there is no error for a user's own cancel.

## 4. Screens

All sketches are 390×844 and use the 47px top and 34px bottom insets. Heights on the right are in px.

### 4.1 Sign-in

```
┌──────────────────────────────────────────┐
│ 9:41                                     │  47  inset
│                                          │
│                                          │  flexible, centres the block
│                ┌──────┐                  │
│                │ >_ ▬ │                  │  64  app icon
│                └──────┘                  │  16
│             Sign in to pi                │  34  title, 28/600, the short host
│          pi.tail9c2.ts.net               │  20  full host, mono footnote, muted
│                                          │  32
│ ╭──────────────────────────────────────╮ │
│ │ (key)  Sign in with passkey          │ │  52  primary
│ ╰──────────────────────────────────────╯ │  24
│ ─────────────────  or  ───────────────── │  20  footnote muted, hairlines
│                                          │  24
│ Username                                 │  20
│ ╭──────────────────────────────────────╮ │  48  autocomplete="username webauthn"
│ ╰──────────────────────────────────────╯ │  12
│ Password                                 │  20
│ ╭──────────────────────────────────────╮ │  48
│ ╰──────────────────────────────────────╯ │  16
│ ╭──────────────────────────────────────╮ │
│ │           Sign in                    │ │  52  secondary
│ ╰──────────────────────────────────────╯ │
│                                          │  flexible
│                                          │  34  inset
└──────────────────────────────────────────┘
```

- **Title:** "Sign in to pi", with the same short host as "Sign out of pi?" (the first label of the host), and the full host under it.
- **Passkey first.** The passkey button is the only primary, and password sign-in is a secondary button below it. The username field also offers passkey autofill (conditional mediation), so a user who taps the field gets the passkey suggestion from the system.
- **Errors:** one generic message under the password field, "Username or password is incorrect.", for an unknown user and a wrong password alike.
- **Rate limit:** the message becomes "Too many attempts. Try again in 0:42.", counting down with tabular numbers, and the Sign in button stays disabled until it reaches zero.
- **Passkey-only accounts:** the right password gets "This account signs in with a passkey." under the password field; a wrong one gets the same generic error as any other, so strangers learn nothing.
- **Without passkeys:** a server without an https `public_url` offers none (`ServerInfo.passkeys`). The passkey button, the "or" divider and the autofill go, and Sign in becomes the primary.
- **Offline:** the unreachable screen of §3.13, "Can't reach pi.tail9c2.ts.net" over "Check that you're on your tailnet or network." with a Retry secondary button, replacing the form.
- **Wide layout:** a 400px column centred on `--background`. There is no card around it.

### 4.2 First-run setup

Reached through the one-time `/setup?code=…` link. There are three steps plus a closing screen (two on a server without passkeys, which skips adding one). The header shows "Step 1 of 3" in footnote muted, and steps advance with the 200ms fade and translate.

```
┌──────────────────────────────────────────┐
│ 9:41                                     │  47
│ Step 1 of 3                              │  44  footnote muted, left
│ Create your account                      │  34  title
│ This is the first account on             │  40  body, muted, two lines
│ pi.tail9c2.ts.net.                       │
│                                          │  24
│ Username                                 │
│ ╭──────────────────────────────────────╮ │  48
│ ╰──────────────────────────────────────╯ │  12
│ Password                                 │
│ ╭──────────────────────────────────────╮ │  48
│ ╰──────────────────────────────────────╯ │
│ The server's minimum length, if any.     │  footnote muted
│ Confirm password                         │
│ ╭──────────────────────────────────────╮ │  48
│ ╰──────────────────────────────────────╯ │
│                                          │  flexible
│ ╭──────────────────────────────────────╮ │
│ │            Continue                  │ │  52  primary, sticky above inset
│ ╰──────────────────────────────────────╯ │
│                                          │  34
└──────────────────────────────────────────┘
```

**Steps:**
1. **Account:** as sketched.
2. **Passkey:**
   - title "Add a passkey", with the body "Sign in with Face ID, Touch ID, Windows Hello or a security key instead of a password.";
   - the primary button is "Add a passkey", and a ghost "Skip for now" sits below it;
   - the passkey is named after the device automatically, and can be renamed in Settings.
3. **Notifications:**
   - title "Get notified when an agent needs you", with a primary "Turn on notifications" (the permission prompt fires from this tap) and a ghost "Not now";
   - on iOS outside the installed app, this step instead shows the install instructions from the closing screen and says notifications work once RedShell is on the Home Screen.

**Steps without a form** (passkey, notifications and the closing screen) put a 48px glyph in `--muted-foreground` above the title (the passkey mark; Lucide `bell`; `circle-check` in `--state-done` for "You're set") and centre the glyph, title and body in the space between the step line and the actions. The 44px step line keeps its height on the closing screen, empty, so titles never jump.

**Closing screen ("You're set"):** a two-line summary, and on iOS Safari a compact instruction row: Lucide `share`, "Share → Add to Home Screen". Then a primary "Open sessions".

**Expired or used link:** the whole screen is the §3.13 template: "This setup link has expired", the body "Setup links work for 30 minutes. Restart redshell-server to get a new link, or create the account on the server with:", and `redshell-server user add` in a sunken mono block that never wraps mid-command. No form is shown.

### 4.3 Pair a device (`/pair`)

- It reuses sign-in: an unauthenticated visitor signs in first.
- **Code entry:** the title "Pair a device", then the body "Enter the code shown in RedShell on your computer.", then a single 48px input in `--mono-code`, uppercase, `autocomplete="one-time-code"` and `inputmode="text"`. The code is formatted as `KX7-4MP` while typing.
- The input takes only the letters codes are made of (no 0, 1, I, L or O).
- **Approval card:** once a valid code is entered, it shows the device name, then "Named by the device · macOS" (anyone can call a device anything) and "Requested 2 minutes ago from 100.64.0.2" with the address in mono, with a primary "Approve" and a secondary "Reject". Either answer replaces the page with "MacBook Pro is paired" or "MacBook Pro was turned away" and a Done button.
- **Warning:** above the actions, after a hairline, "Approving signs this device in as andy, with access to every session on this server." in `--text-body` `--foreground`. When the request came from another address than this browser's (`same_address` is false), a line above it in `--text-footnote` 500 `--state-warn` with a 14px `triangle-alert` says "This request came from a different network than this browser. If someone sent you this code, reject it." It is a warning, not an error, so it is not red.
- **Approving** needs a recent re-authentication: "Confirm it's you" opens over the page when the server asks for one (§4.8), and the approval goes through once confirmed.
- **Expired or unknown code:** the inline error "That code has expired or doesn't exist. Start pairing again on your computer."
- **Too many wrong codes:** "Too many wrong codes. Try again in 0:42."
- The code is never pre-filled from the URL, and the field has no placeholder: an example that looks like a real code invites typing it.
- The body, the field and errors share the 16px gutter.

### 4.4 Inbox (home)

```
┌──────────────────────────────────────────┐
│ 9:41                                     │  47  inset
│                            [set]  [+]    │  44  sticky nav row, icon buttons
│ Sessions                                 │  36  title, scrolls under nav row
│ pi.tail9c2.ts.net                        │  20  mono footnote muted
│                                          │  16
│ Needs you 2                              │  28  section header
│ ╭──────────────────────────────────────╮ │
│ │ CC aurora                         2m │ │  68
│ │    ● Approval npm run test -- --wa…  │ │
│ ├──────────────────────────────────────┤ │
│ │ CX api-gateway                   14m │ │  68
│ │    ○ Your turn Which port should t…  │ │
│ ╰──────────────────────────────────────╯ │  24
│ Working 1                                │  28
│ ╭──────────────────────────────────────╮ │
│ │ OC aurora-web                    now │ │  68
│ │    ▮ Working Reading src/routes/+p…  │ │
│ ╰──────────────────────────────────────╯ │  24
│ Recent                                   │  28
│ ╭──────────────────────────────────────╮ │
│ │ CC docs                           1h │ │  68
│ │    ✓ Done Updated REMOTE.md and t…   │ │
│ ├──────────────────────────────────────┤ │
│ │ >_ ~/src/aurora                   3h │ │  68
│ │    andy@pi:~/src/aurora$             │ │
│ ├──────────────────────────────────────┤ │
│ │ ▤  prod-api                     Tue  │ │  68
│ │    × Failed · 255 Connection clos…   │ │
│ ╰──────────────────────────────────────╯ │
│                                          │  34 + 16  bottom padding
└──────────────────────────────────────────┘
```

**Header:**
- The nav row holds settings (`settings`) and new session (`plus`) as 44px ghost icon buttons on the right.
- When "Sessions" scrolls under the nav row, a 17px/600 "Sessions" fades into the nav row's centre over 160ms and the hairline appears.

**Groups and order:**
- **Needs you:** approval, then input, oldest first, because the oldest has waited longest.
- **Working:** most recent activity first.
- **Recent:** everything else, most recent first: done, idle, running shells and SSH, ended, failed.
- Empty groups are not rendered. Recent shows 20 rows, then a "Show all sessions" row.

**App badge:** `navigator.setAppBadge(n)` with the Needs you count, cleared at zero, where supported.

**Pull to refresh:** none. The list is live over the WebSocket.

**States:**
- **Loading** (first load only):
  - the header renders immediately;
  - after 300ms, if the list hasn't arrived, three static 68px skeleton rows appear in a group, with `--muted` blocks for the tile, a 40% title bar and a 70% detail bar;
  - no shimmer.
- **Empty:** centred in the remaining space:
  - a 40px Lucide `terminal` in `--muted-foreground`;
  - "No sessions yet" in heading;
  - "Start an agent, a shell or an SSH session on pi." in body muted;
  - a 16px gap, then a primary "New session" button at its natural width.
- **Reconnecting:** a 32px strip under the nav row on `--muted` reads "Reconnecting…" with a 14px `wifi-off` in `--state-warn`, with 12px of space between it and the large title.
  - It appears only after 1s disconnected, so blips never flash it.
  - It doesn't appear while the list itself failed to load: that error says enough, and a second message would contradict it.
  - Rows keep their last known state at 60% opacity, and their times freeze.
  - When the connection returns, the strip collapses over 160ms and the rows return to full opacity.
- **Offline** (`navigator.onLine === false`): the same strip reads "Offline. Showing the last known state."
- **Session ended elsewhere:** the row moves to Recent with the FLIP reorder.
- **Error loading** (non-network): the §3.13 template, "Couldn't load sessions" with a Retry secondary. It shows after the first failed request and at most one retry a second later, so the skeleton never lingers for seconds before it.

### 4.5 Session view

```
┌──────────────────────────────────────────┐
│ 9:41                                     │  47  inset
│ (‹)  aurora                ▮ Working (⋯) │  52  header
│      ~/src/aurora                        │      title body/600, path mono-caption
├──────────────────────────────────────────┤
│ ✻ Running tests…                         │
│   ⎿ npm run test -- --watch=false        │
│                                          │
│   PASS src/lib/feed.test.ts (14 tests)   │
│   PASS src/routes/api.test.ts (9 tests)  │  611  terminal, full bleed,
│                                          │       8px side padding,
│ ╭──────────────────────────────────────╮ │       13px mono → 47 cols × 39 rows
│ │ >                                    │ │
│ ╰──────────────────────────────────────╯ │
│   ⏵⏵ accept edits on (shift+tab to cyc…  │
│                                          │
├──────────────────────────────────────────┤
│ ╭──────────────────────────────────╮ (^) │  56  composer
│ │ Message Claude                   │     │
│ ╰──────────────────────────────────╯     │
│ esc  tab  ctrl │ <-  up  dn  -> │ paste  │  44  key bar
│                                          │  34  inset
└──────────────────────────────────────────┘
   47 + 52 + 611 + 56 + 44 + 34 = 844
```

**Header:**
- A back button (`chevron-left`, 44px).
- A two-line title: the session title in `--text-body` 600, and the cwd in `--mono-caption` `--muted-foreground` ellipsized from the start, or `user@host` for SSH.
- The state badge.
- An overflow menu (`ellipsis`) with Rename, Copy path, Font size, Select text, Scroll to bottom and End session. It opens 4px below the header's bottom edge, right-aligned with the button, and a hairline sets End session apart.

**Terminal:**
- **Grid:** 13px gives 47 columns and 39 rows at 390px wide; landscape at 844px gives about 105 columns.
- **Pinch:** pinching changes the font size between 10 and 20px. The new size is shown in a centred caption toast ("11px · 57 columns") and remembered per device.
- **Selection:**
  - xterm selection is off by default on touch, so a tap focuses the terminal and a vertical drag scrolls;
  - Select text in the overflow menu enables selection mode, with a 44px bar above the composer holding Copy and Done;
  - on desktop, the mouse selects as usual.
- **Scrolling:** scrolling up through scrollback shows a 36px circular "Scroll to bottom" button (`arrow-down`, level-3 surface) 12px above the composer, at the right.

**The keyboard opening** pins the composer and key bar to the keyboard top; see §2.1.

**States:**
- **Connecting** (before the snapshot): the terminal area stays `--background`. After 300ms a centred footnote "Connecting…" appears. When the snapshot lands, it draws in one frame without a fade.
- **Reconnecting:**
  - a 28px pill centred 8px below the header reads "Reconnecting…" with `wifi-off` in `--state-warn`, level-3 surface, after 1s;
  - the terminal stays visible at 60% opacity;
  - composer send and the keys are disabled, and typed composer text is kept;
  - on reconnect, the fresh snapshot replaces the screen.
- **Approval pending:** the sheet (§3.9), or the 48px peek bar above the composer.
- **Needs input:** the badge changes, the composer placeholder becomes "Claude is waiting for you", and the composer is focused if the app is in the foreground and the keyboard was already open. The keyboard is never forced open.
- **Ended:** the composer and key bar are replaced by a 56px bar reading "Ended · 14:02" (exit 0, muted) or "Failed · exit 255 · Mon 14:02" (destructive, the time muted), and a secondary "Start again" that starts the same kind in the same folder. The time is the time of day today, the weekday and time within the week, and the date and time before that, on a 24-hour clock. The terminal keeps its final screen.
- **Session not found** (ended and pruned): the §3.13 template under a header that keeps its back chevron: "This session no longer exists", "It ended and was removed from the server." and a secondary "Back to sessions".

### 4.6 New session

A page sheet: it slides up over the inbox and the sheet scrim to the full height minus the 47px inset.

```
┌──────────────────────────────────────────┐
│ 9:41                                     │  47
│╭────────────────────────────────────────╮│
││ Cancel        New session              ││  52  ghost Cancel, heading centred
││ ╭──────────┬──────────┬──────────╮     ││
││ │  Agent   │  Shell   │   SSH    │     ││  44  segmented
││ ╰──────────┴──────────┴──────────╯     ││  24
││ Agent                                  ││  28
││ ╭────────────────────────────────────╮ ││
││ │ CC  Claude Code                  ✓ │ ││  48 each
││ │ CX  Codex                          │ ││
││ │ OC  OpenCode                       │ ││
││ ╰────────────────────────────────────╯ ││  24
││ Folder                                 ││  28
││ ╭────────────────────────────────────╮ ││
││ │ ~/src/aurora                     ✓ │ ││  48 each, mono
││ │ ~/src/aurora-web                   │ ││
││ │ ~/src/docs                         │ ││
││ │ ~                                  │ ││
││ │ Other folder…                    › │ ││
││ ╰────────────────────────────────────╯ ││
││                                        ││  flexible, scrolls
││ ╭────────────────────────────────────╮ ││
││ │              Start                 │ ││  52  primary, sticky
││ ╰────────────────────────────────────╯ ││
││                                        ││  34
│╰────────────────────────────────────────╯│
└──────────────────────────────────────────┘
```

- **Tabs:**
  - **Agent:** the server's agent profiles (single choice) and a folder.
  - **Shell:** the server's shell profiles and a folder.
  - **SSH:** a search field (48px, `search` icon) and hosts grouped by `group`, as in §4.7, single choice. There is no folder section.
- **Rows:** agents, shells and hosts lead with the 32px tile (§3.4).
- **Not installed:** an agent the server can't find stays in the list at 40% opacity with "Not installed" at its end, can't be chosen and is never the default. A footnote under the group says what to do: "Install `opencode` on pi to use it." (the program in mono; several are listed as "`gemini`, `copilot` or `opencode`").
- **Folder list:** the last 5 recent folders on the server, then "Other folder…", which pushes a path input with server-side completion. A back chevron inside the field, at its left, returns to the list. Paths may start with `~`: the server reads it as its user's home and lists the folder in the same terms, so `~/src/a` completes to `~/src/aurora`. Completions appear as 44px mono rows under the field.
- **Selection:** a `check` in `--foreground` at the row's end, and nothing else (no row fill).
- **Defaults:** the agent and folder used last, if that agent is still installed, else the first installed one.
- **Start:** pressing it shows a spinner in the button, then navigates straight into the new session. On failure the sheet stays, with an inline error above the button such as "Couldn't start Claude Code: `claude` was not found on the server."
- **Wide layout:** a 520px dialog, `--radius-xl`, max 80vh.

### 4.7 SSH hosts

Reached from Settings → SSH hosts.

```
┌──────────────────────────────────────────┐
│ 9:41                                     │  47
│ (‹)          SSH hosts              (+)  │  52
│ ╭──────────────────────────────────────╮ │
│ │ [s] Search hosts                     │ │  48
│ ╰──────────────────────────────────────╯ │  24
│ Production                               │  28  group header
│ ╭──────────────────────────────────────╮ │
│ │ ▤  prod-api                        › │ │  60  two-line row, 32px server tile
│ │    deploy@10.0.4.12                  │ │      mono subtitle
│ ├──────────────────────────────────────┤ │
│ │ ▤  staging                         › │ │  60
│ │    andy@staging.internal             │ │
│ ╰──────────────────────────────────────╯ │  24
│ From ~/.ssh/config                       │  28
│ ╭──────────────────────────────────────╮ │
│ │ ▤  gpu-box                         › │ │  60
│ │    andy@192.168.1.40                 │ │
│ ╰──────────────────────────────────────╯ │
│ Edit these in ~/.ssh/config on pi.       │  footnote
└──────────────────────────────────────────┘
```

- **Groups:** named groups first, alphabetically, then "Other", then the hosts imported from `~/.ssh/config`, which are read-only.
- **Host detail:**
  - the title is the host name, with a primary "Connect" at the top;
  - then the fields as field rows (§3.2), in two groups: Name ("prod-api") and Host ("10.0.4.12", mono), with the footnote "Leave Host empty to use the name as a ~/.ssh/config alias."; then User ("deploy"), Port ("22"), Identity file ("~/.ssh/id_ed25519"), Jump host ("bastion"), all mono, and Group ("Production"). A bad port shows its error under that group;
  - then "On connect": a "Forward SSH agent" switch row and a mono "Startup command" field row in one group;
  - then "Port forwards": one two-line row per forward (its label, then `5432 → db.internal:5432` in mono; unlabelled ones show the mono line as the label) and an "Add port forward" row with a plus. The footnote reads "RedShell on your computer runs these as tunnels while it is connected to this host. The server only keeps them.";
  - then "Remove host" (destructive, confirmed) at the bottom;
  - imported hosts show the same rows as read-only values and no remove.
- **Port forward:** a page sheet like New session (§4.6), with ghost Cancel, the title ("Port forward" or "New port forward") and a ghost Done in its header, Done enabled once the ports and destination are valid. Under a segmented Local / Remote / SOCKS, field rows: the port it listens on ("Local port", or "Port on the host" for a remote forward), then Destination and Port (not for SOCKS), with a footnote saying where connections go; then Bind address (placeholder `localhost`), Label and a "Start on connect" switch row. For an existing forward, "Remove forward" is a destructive row in its own group, 24px below the last one. In the wide layout it is the 520px dialog of a page sheet.
- **Add (+):** the same form with "Save" in the header right as a ghost button, enabled when Name is filled and Port, if any, is a port.
- **Empty:** the §3.13 template: "No SSH hosts yet" with "Add one here, or add Host entries to ~/.ssh/config on pi." and a primary "Add host".

### 4.8 Settings

```
┌──────────────────────────────────────────┐
│ 9:41                                     │  47
│ (‹)           Settings                   │  52
│ Account                                  │
│ ╭──────────────────────────────────────╮ │
│ │ Username                        andy │ │  48
│ │ Passkeys                       2   › │ │  48
│ │ Password                           › │ │  48
│ │ Passkey-only sign-in          ( ○ )  │ │  48  switch
│ ╰──────────────────────────────────────╯ │
│ Turn this on to sign in only with        │  footnote (state: off,
│ passkeys.                                │  passkeys exist)
│ This server                              │
│ ╭──────────────────────────────────────╮ │
│ │ Devices                        3   › │ │
│ │ Notifications                  On  › │ │
│ │ SSH hosts                      5   › │ │
│ ╰──────────────────────────────────────╯ │
│ Appearance                               │
│ ╭──────────────────────────────────────╮ │
│ │ [ System | Dark | Light ]            │ │  44 segmented inside a row
│ │ Terminal font size        (−) 13 (+) │ │  48 stepper
│ │ Screen reader mode            ( ○ )  │ │
│ ╰──────────────────────────────────────╯ │
│ ╭──────────────────────────────────────╮ │
│ │ Sign out                             │ │  destructive text row
│ ╰──────────────────────────────────────╯ │
│ RedShell Server 0.0.3 · pi.tail9c2.ts.net│  footnote, centred, mono host
└──────────────────────────────────────────┘
```

**Terminal font size:** the stepper's − and + are 32px `--secondary` caps with `--radius-sm`, as in the key bar, in 44px targets, and each is disabled (40%) at its limit, 10 or 20.

**Passkey-only:**
- The switch is disabled while the account has no passkey. Its footnote then reads "Add a passkey to turn this on."
- When off with passkeys present, the footnote reads "Turn this on to sign in only with passkeys."
- When on, the footnote reads "Password sign-in is turned off for this account."
- Turning it on asks for confirmation in a centred alert: "Turn off password sign-in?" with "You'll sign in only with your passkeys, and other browsers and devices that signed in with your password are signed out. Keep at least two passkeys in case you lose a device.", plus Cancel and Turn off (primary). Once it is on, the device and browser lists are fetched again, since the server ended those sign-ins.

**Passkeys:**
- Two-line rows: the name, then "Added 3 Mar · last used today".
- On a server without passkeys the Passkeys row reads "Off", the passkey-only footnote reads "Passkeys need this server at an https address.", and the Passkeys screen shows "Add a passkey" as a disabled row, with the group footnote "Passkeys need this server at an https address. Set `public_url` in its config to turn them on." under it.
- Tapping a row opens Rename and Remove. Remove is destructive and confirmed, and is blocked with an explanation when it would remove the last passkey while passkey-only is on; should the server refuse it anyway (409), the confirmation shows the same explanation.
- The primary "Add a passkey" sits at the bottom of the list.

**Password:** current, new and confirm fields, with Save. In passkey-only mode the row shows "Off" and opens an explanation instead.

**Devices:**
- Two-line rows: the device name ("MacBook Pro · RedShell desktop", or the server's name for a browser such as "Safari on iPhone"), then "Last seen 5m ago".
- This device is marked "This device" in `--muted-foreground`.
- Revoke is a destructive row in the detail view, confirmed.
- The list's footnote reads "To sign in to RedShell on a computer, choose Pair with browser there, then tap Pair a device here.", and a "Pair a device" row under it opens `/pair`.

**Notifications:**
- **State row:**
  - "On" when the server has this browser's subscription (it drops it when the browser signs out);
  - "Off" with a primary "Turn on notifications" when permission is default;
  - "Blocked" with the footnote "Allow notifications for this site in your browser settings." when permission is denied;
  - "Install first" on iOS Safari outside standalone, with the footnote "On iPhone, notifications work once RedShell is on your Home Screen. Tap Share, then Add to Home Screen."
- **Event switches**, shown while on and kept on the server's subscription for this browser (all on when it subscribes): Approvals, Waiting for input, Finished, Failed, Program notifications.
- A secondary "Send a test notification" and a ghost "Turn off on this device", while on.
- **Other browsers:** the account's other subscriptions, named after their push service ("Chrome", "Safari"), with "Since 25 Nov · 3 of 5 kinds". Tapping one asks "Stop notifications to Chrome?" and removes it.

**Sign out:** confirmed with "Sign out of pi?" and the actions Cancel and Sign out (destructive).

**Confirm it's you:** adding or removing a passkey, passkey-only on or off, revoking another device or browser, approving a pairing and a passkey-only account's password change need a re-authentication from the last five minutes (a sign-in counts). Without one, the server answers `reauth_required` and a centred dialog opens over whatever asked, the confirmation alert included, so the change goes through on its own once confirmed:
- Title "Confirm it's you", then a muted body that names what works: "Use a passkey or your password to make this change.", or only one of them.
- With a passkey on a server that offers them, the large primary "Use a passkey" with the passkey mark comes first, then the "or" divider of §4.1.
- Unless the account is passkey-only, a Password field, then Cancel and Continue (Continue is the primary when there is no passkey button).
- Errors are inline: "The password is incorrect." under the field, "That passkey wasn't accepted. Try another one." under the button, and "Too many attempts. Try again in 0:42." counting down with both actions disabled. Cancelling the dialog or the system passkey sheet is silent, and the change that asked shows no error.
- Adding a passkey asks first when the last re-authentication has lapsed, before the registration starts.

### 4.9 Notifications (push payloads)

- **Title:** "Claude needs approval", "Codex is waiting for you", "Claude finished" or "aurora failed (exit 1)".
- **Body:** the detail and the session title: "npm ci · aurora" or "Edit src/lib/feed.ts · aurora".
- **Grouping:** the server's `tag` is the same for every message about a session, so a newer event replaces the older one, and `renotify` is true for approvals and questions. A tap opens `/s/<session>`, or the inbox for a test message.
- **Action buttons:** none. Approving needs the preview, so tapping opens that session with its sheet.
- **Icon** is the app icon, and the **badge** is the monochrome glyph (§5).
- **Text style:** notification text carries no emoji or decoration.

### 4.10 Wide layout (900px and up)

One breakpoint. Below 900px everything is the phone layout, centred at a maximum width of 640px on tablets in portrait.

```
┌───────────────────────┬──────────────────────────────────────────────┐
│ Sessions          [+] │ aurora  ~/src/aurora     ▮ Working [kbd] [⋯] │ 52
│ pi.tail9c2.ts.net     ├──────────────────────────────────────────────┤
│                       │                                              │
│ Needs you 2           │                                              │
│ ▍CC aurora        2m  │            terminal, full bleed              │
│    ● Approval npm…    │                                              │
│  CX api-gateway  14m  │                                              │
│    ○ Your turn Wh…    │                                              │
│ Working 1             │                                              │
│  OC aurora-web   now  │                                              │
│ Recent                ├──────────────────────────────────────────────┤
│  …                    │ ╭────────────────────────────────────╮  (^)  │ 56 composer
│                       │ ╰────────────────────────────────────╯       │
└───────────────────────┴──────────────────────────────────────────────┘
   320px, --sidebar        flexible
```

- **Sidebar:**
  - 320px on `--sidebar` with a right hairline, as on the desktop app;
  - session rows are flat rather than grouped cards, 56px with a 28px tile;
  - the selected row has an `--accent` fill and a 2px `--primary` left edge, exactly as on the desktop;
  - SSH hosts and Settings live in the sidebar footer as two 40px rows, so the sidebar header holds only New session; the footer row of the screen in the main pane has the selected row's `--accent` fill and 2px `--primary` edge.
- **Main pane:** the session, or Settings and Hosts as a centred 640px column. With no session open it shows the §3.13 template: "No session open", "Pick a session, or start a new one." and a primary New session.
- **Key bar:** hidden with `pointer: fine`; the header `keyboard` button toggles it.
- **Dialogs:** sheets become centred dialogs, `--radius-xl`, with the dialog scrim. The approval dialog is 560px wide, centred over the terminal pane and not the whole window.
- **Keyboard shortcuts:** only inside a pending approval dialog, where Enter does nothing, `A` Allows, `D` Denies, `T` answers in terminal and Esc dismisses. The letter keys share the buttons' 500ms guard. There are no global shortcuts, because every key belongs to the terminal.
- **Hover:** rows and ghost buttons tint `--accent` on hover, at `--dur-press`.

## 5. PWA

**Manifest** (`/manifest.webmanifest`):
- `name` "RedShell Remote", `short_name` "RedShell";
- `id` "/", `start_url` "/", `scope` "/";
- `display` "standalone";
- `orientation` "any";
- `background_color` "#0f0b0b", `theme_color` "#0f0b0b";
- `categories` ["developer", "utilities"];
- `icons` as below.

**Theme colour:** two meta tags follow the appearance, `<meta name="theme-color" content="#0f0b0b" media="(prefers-color-scheme: dark)">` and `content="#fefcfc"` for light. When the user pins a theme in Settings, script rewrites a single tag.

**iOS:**
- `<meta name="apple-mobile-web-app-capable" content="yes">`;
- `apple-mobile-web-app-status-bar-style` "black-translucent", so content draws under the status bar and the header pads `safe-area-inset-top`;
- `apple-mobile-web-app-title` "RedShell".

**Icons.** `@vite-pwa/assets-generator` renders, pads and fills images; it cannot reshape artwork. So there are three source SVGs. Two of them are new files, drawn by hand next to the existing ones:

| Source | What it is |
|---|---|
| `assets/icon/redshell.svg` (existing) | The macOS-grid tile, with its shadow on transparent. |
| `assets/icon/redshell-maskable.svg` (new) | The tile's gradient (`#2a2022` → `#110c0d`) full-bleed on the 1024 square, without the rounded rect, the rim or the shadow. The chevron and cursor are copied with their exact geometry and position; their farthest point is about 280px from the centre, inside the 410px safe radius. |
| `assets/icon/redshell-badge.svg` (new) | The chevron and cursor alone in white on transparent, with the chevron stroke at 1.5× (138) so it survives 24dp. |

The generator config (two image entries, padding 0 for the maskable and apple sets) renders these:

| File | From |
|---|---|
| `favicon.svg` | `redshell-small.svg`, copied as is. |
| `favicon.ico` (48) | `redshell-small.svg`. |
| `pwa-64.png`, `pwa-192.png`, `pwa-512.png` (`purpose: any`) | `redshell.svg`, padding 0. |
| `maskable-512.png` (`purpose: maskable`) | `redshell-maskable.svg`, padding 0. |
| `apple-touch-icon-180.png` | `redshell-maskable.svg`, padding 0: opaque and square, since iOS rounds it. |
| `badge-96.png` | `redshell-badge.svg`, padding 0. |

**Splash:**
- Android builds its splash from the manifest (`background_color` plus the 512 icon).
- iOS gets `apple-touch-startup-image` links from the generator's `createAppleSplashScreens` for the iPhone portrait sizes. The source is `redshell.svg` at padding 0.6, on `resizeOptions.background` `#fefcfc` (light) and `darkResizeOptions.background` `#0f0b0b` (dark). The generator emits both variants with their media queries.
- The splash has no text.

**Service worker:**
- caches the app shell, the fonts and the icons, and handles push and `notificationclick`;
- never caches `/api/*`.

**Updates:** a new service worker waits. A toast "A new version is ready" with a "Reload" action appears on the inbox only, never in a session.

## 6. Server support these screens rely on

All of these are part of the server API (`remote-server.md`, `docs/REMOTE.md`):

- **Session rename:** the Rename item in the row menu and the session overflow menu.
- **Folder completion:** "Other folder…" in New session completes paths through an authenticated endpoint that lists the subfolders of a folder on the server.
- **"Start again":** the session listing carries the profile (agent, shell or host) and the cwd that started it.
- **Password policy:** at least 10 characters; longer passphrases are encouraged, and nothing else is enforced. The screens show the limit the server reports.
- **Device "last seen":** every device token and browser session has a last-used time.
- **Answered elsewhere:** the event that resolves an approval names the device that answered ("Allowed on MacBook"), or "in the terminal".
- **Approval payload:** the hook's permission suggestions (for the Always allow label), the tool's `description`, and the deadline (for the "expires in" countdown).

## 7. References

These shaped the direction and were studied, not copied. Links are to the original posts.

- **Panegrip, an iOS app for coding agents** (Behance, [gallery/257763161](https://www.behance.net/gallery/257763161/Panegrip-iOS-app-for-coding-agents); modules "What needs you, then everything else", "Eleven states, one card", "Orange means you").
  - The closest functional reference.
  - Taken: the principle that the single accent appears only when an agent waits for you; ordering the home by what needs you first; data in mono; flat surfaces with hairlines; Deny and Allow under the thumb with the exact command above.
  - Not taken: its orange, its type and its chat transcript. RedShell keeps the terminal as the content.
- **Mobile AI Agent Approval UX for Human-in-the-Loop Actions** (Dribbble, [shots/27835528](https://dribbble.com/shots/27835528-Mobile-AI-Agent-Approval-UX-for-Human-in-the-Loop-Actions)). Taken: one dominant action with the rejection as a quieter secondary, and a paused-state block that says what changed and what to do. Not taken: the blue, the shadows and the card stacking.
- **Harbor, AI Agent Control Mobile App UI** (Dribbble, [shots/27793171](https://dribbble.com/shots/27793171-Harbor-AI-Agent-Control-Mobile-App-UI)). Taken: the lock-screen notification that names the agent, the action and the object in one line, then lands directly on the review; the "waiting 2 min" row; the bottom action bar with Deny next to a heavier Approve.
- **AI Agent Task Inbox, Mobile App UI/UX Design** (Dribbble, [shots/27944270](https://dribbble.com/shots/27944270-AI-Agent-Task-Inbox-Mobile-App-UI-UX-Design)). Taken: the "Needs your OK" section with a count, placed below a quiet summary. Not taken: the progress ring and the pastel palette.
- **Guildhall, Review What Your AI Agent Changed** (Dribbble, [shots/27790184](https://dribbble.com/shots/27790184-Guildhall-Review-What-Your-AI-Agent-Changed)). Taken for the diff preview: full-row add and delete tints on a near-black surface, a sign column, the file path as the header with `+N −M` counts at the right.
- **AI Coding Agent Panel / Dark Mode** (Dribbble, [shots/27936755](https://dribbble.com/shots/27936755-AI-Coding-Agent-Panel-Dark-Mode)). Taken: a compact in-flow diff block with a file header row, and the circular send button at the end of the composer. Not taken: the purple and the tool-call card stack.
- **1Code, "A calm, visual client for parallel work"** (Are.na, [block/44658161](https://www.are.na/block/44658161)). Taken: the confirmation that a monochrome, almost colourless dark UI reads as calm for parallel agents, with mono used for headings of data only.
- **Opal technical specifications** (Cosmos, image by barth?, [cdn.cosmos.so/5135c4c2…](https://cdn.cosmos.so/5135c4c2-f834-4366-af5b-5c86ae7ce467?format=jpeg&w=1600)). Taken: the layout rhythm of hairline-separated rows on near-black, with generous vertical spacing and one high-contrast pill action.
- **Patterns taken from products in daily use** (from hands-on familiarity rather than the references above):
  - **Claude app Remote Control:** one session per screen; permission prompts as sheets with the tool and input verbatim.
  - **Linear mobile:** an inbox ordered by what needs you; sentence-case section headers; long-press menus instead of swipe actions.
  - **Blink Shell and Termius:** a key row docked to the keyboard; a sticky Ctrl; long-press arrow repeat.
  - **iOS:** grouped inset lists; page sheets; large titles that hand off to a small title.
  - **Vercel Geist:** restraint in colour, and mono for data.
- **RedShell desktop** (`docs/screenshots/main.png`, `light.png`, `palette.png`). The source of the palette, radii, hairlines, the red-edged selected row, Lucide icons and the focus ring.
