# DESIGN.md — the TUI's visual contract

`SPEC.md` and `docs/spec/` say what the TUI must **do**.
This file says what it looks like and why.
Where the two meet, the requirement wins: nothing here overrides a `MUST`, and every visual rule cites the
requirement it serves.

## Purpose

Four decisions were made once, so they are not remade per screen: ten colour tokens that degrade by what the
terminal reports, a dense screen, motion only while the run is working, and information over decoration.
A screen that follows this file is finished before it is drawn; a screen that does not follow it is a design
argument in the review.

## Ownership

Owned by whoever owns the TUI modules (`src/tui.rs`).
A change to a colour role, a glyph, or a motion rule is a change to this file in the same PR.

## Local Contracts

### Colour: ten tokens, each with one job

The TUI draws from ten tokens, and each token carries three values: the exact Afterglow colour, the
256-colour cube value, and the sixteen-colour fallback it degrades to.
The terminal says which one it can show (`COLORTERM`, then `TERM`); a terminal that reports no colour
gets no style at all (`docs/spec/tui.md`, TUI-12).

| Token | Exact | 256 | 16 | Carries |
| --- | --- | --- | --- | --- |
| `Canvas` | `#070E14` | 232 | `Black` | the ground everything sits on |
| `Rule` | `#244050` | 238 | `DarkGray` | a single-cell divider |
| `Body` | `#DFEDF2` | 255 | `White` | values, hostnames |
| `Secondary` | `#93AEBD` | 109 | `Gray` | units, context, an unchecked box |
| `Orange` | `#FF8548` | 209 | `Red` | APT, section numbers, the focused section |
| `Mint` | `#54FFBF` | 86 | `Green` | SCOUT, checked, verified, the key bar |
| `Ice` | `#61DAFA` | 81 | `Cyan` | data bars, the active pocket, a dialog frame |
| `CursorFill` | `#123B38` | 23 | `Blue` | the fill behind the cursor row |
| `Caution` | `#FFD070` | 222 | `Yellow` | unverified, lag, a root context |
| `Error` | `#FF727E` | 210 | `LightRed` | a rejection, a removal, a failure |

A token is never chosen by taste and never reused for a second meaning.
When two tokens could apply, the row says the fact in a word and the colour repeats it: colour is the
second channel, never the first (`docs/spec/tui.md`, TUI-12).

### Glyphs: one alphabet

| Glyph | Means | Where |
| --- | --- | --- |
| `·` | settled, no verdict claimed | a settled progress line that reports work, not a result |
| `█` `░` | filled and empty | a progress bar |
| `—` | not measured | a table cell whose measurement never happened |
| `▸` | the section the keys act on | the two cells before the focused section's title |
| `…` | the text was cut, or facts were not drawn | the end of a clipped fact, and the panel's last line when it left facts out |

There is deliberately no `✓` or `✗` on a settled line: the screen holds the run's
text, not its verdict, and a mark guessed from prose was removed in review of the live screen.
A tick that is sometimes wrong is worse than a neutral dot.

A glyph never replaces a word where the word carries the meaning.
The mark is a second channel, not the first.

### The wordmark and the frame

The screen opens with a five-row wordmark: `APT` in orange, one gap, `SCOUT` in mint.
Each letter is a five-row by five-column mask from a fixed table, and every row of every letter is exactly five
cells, so no row can shift; a letter the table does not carry is five spaces, never a box.

The frame has five regions in a fixed order, and each one answers one question:

| Region | Question it answers |
| --- | --- |
| wordmark | what this program is |
| identity and badge | what this run is, and whether it may write |
| section line | which part of the screen you are in, and how many mirrors each group holds |
| table and panel | the mirrors, and the highlighted one's facts |
| summary and key bar | what is checked, and which keys work |

Below thirty rows or a hundred columns the frame collapses: the wordmark becomes one identity line, and the
caution line is dropped, because the badge already says whether this run can write.
The table never loses rows to the branding.

Below a hundred and twenty columns the inspector sits under the table; from a hundred and twenty up it is a
forty-seven-cell column on the right, so the two never compete for the same cells.
The table picks its column set from its own width, never from the screen's: beside that column a
hundred-column terminal leaves seventy-three for the table, and the bars return at a hundred.
The pocket marker lives in the panel's title, the active pocket in brackets and in `Ice`, and `←`/`→`
switch the pocket: a title costs no content row, and a marker drawn as a fact costs the facts under it
(`docs/spec/tui.md`, TUI-1 and TUI-3).

### Hierarchy: what the eye hits first

One screen, one first thing.
The order of visual weight is fixed:

1. the cursor row (reverse video), because a key acts on it;
2. a failure (red), because it stops work;
3. a warning (yellow), because it changes a decision;
4. the recommendation (green), because it is the default answer;
5. everything else (plain), and absence last (dim).

Two things competing for the same weight is a layout bug, not a style choice.

### Density: the screen is full

Every screen uses its whole height, and a border is drawn only where it separates two things that can be
confused.
No decorative blank line, no title that repeats the neighbouring title.
The detail panel shows the facts TUI-3 names, in its own order, and truncates only when the terminal has no
room above three rows of table: a table that shows nothing is worse than a panel that holds fewer lines
(`docs/spec/tui.md`, TUI-1 and TUI-3).
A cut fact list is counted, not just cut: the panel's last drawn line reads `… N more`, so a short terminal
says how many facts it left out.
A decision dialog is the one place that wraps instead of truncating: its lines are the plan, and a wrapped
plan line still reads whole (`docs/spec/tui.md`, TUI-14).

### Motion: only what the run is doing

The one thing that may move is the spinner, and only while the run is working: it turns because the run
is probing, and it stops the moment the ranking exists.
Nothing else animates — no bar travels, no decoration moves on its own, and no frame is redrawn once
the run has finished (`docs/spec/tui.md`, TUI-13).

## Work Guidance

- Draw a new screen by naming its first thing, then its second, before writing any widget.
- Pick the colour from the role table, never from taste; if no role fits, the state is missing, not the colour.
- Write the word that carries the meaning first, then the colour that repeats it.
- Prefer removing a border to adding a colour.
- When a value is unknown, print `—` in the quiet role: an absence must never look like a failure.

## Verification

- `docs/spec/tui.md` TUI-12 and TUI-13 hold the checkable rules; the tests that pin them are named in
  `src/tui.rs`.
- `cargo test --locked` must keep the 80x24 frame fixture (`tests/fixtures/tui/table-80x24.txt`) passing: a
  layout change is a diff, and a diff is a decision.
- Colour is checked by reading the cell's foreground, and `--no-color` by reading every cell.

## Child DOX Index

None: this file covers the whole TUI surface, and `docs/spec/tui.md` owns its requirements.