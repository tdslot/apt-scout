# DESIGN.md — the TUI's visual contract

`SPEC.md` and `docs/spec/` say what the TUI must **do**.
This file says what it looks like and why.
Where the two meet, the requirement wins: nothing here overrides a `MUST`, and every visual rule cites the
requirement it serves.

## Purpose

Four decisions were made once, so they are not remade per screen: 16-colour ANSI only, a dense screen, motion
only when the data changed, and information over decoration.
A screen that follows this file is finished before it is drawn; a screen that does not follow it is a design
argument in the review.

## Ownership

Owned by whoever owns the TUI modules (`src/tui.rs`).
A change to a colour role, a glyph, or a motion rule is a change to this file in the same PR.

## Local Contracts

### Colour: sixteen, and each with one job

Only the terminal's sixteen ANSI colours are used, never truecolor: the palette is the user's, and a TUI
that hardcodes RGB fights the terminal theme it was told to fit.
Each colour has exactly one meaning, and that meaning is repeated in a word in the same frame
(`docs/spec/tui.md`, TUI-12).

| Role | Colour | Carries | The word beside it |
| --- | --- | --- | --- |
| accepted | green | a mirror the run recommends or verifies | `Recommended`, `verified` |
| attention | yellow | close to a refusal, or a warning the user must read | `near`, the warning sentence |
| refused | red | a mirror that cannot be used, and a failed write | the refusal kind, the writer's message |
| identity | cyan | titles, headers, the phase the run is in | the title itself |
| quiet | dim | absence and secondary text, never an error | `—`, the footer |

Reverse video is reserved for the cursor row: it is the only way to see where the cursor is, and it is the
one style that survives `--no-color` (`docs/spec/tui.md`, TUI-12).

### Glyphs: one alphabet

| Glyph | Means | Where |
| --- | --- | --- |
| `·` | settled, no verdict claimed | a settled progress line that reports work, not a result |
| `█` `░` | filled and empty | a progress bar |
| `—` | not measured | a table cell whose measurement never happened |
| `…` | the text was cut | the end of a clipped fact |

There is deliberately no `✓` or `✗` on a settled line: the screen holds the run's
text, not its verdict, and a mark guessed from prose was removed in review of the live screen.
A tick that is sometimes wrong is worse than a neutral dot.

A glyph never replaces a word where the word carries the meaning.
The mark is a second channel, not the first.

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
The detail panel shows eight facts before it truncates wherever the terminal has room, and on a shorter one
it keeps what is left above three rows of table: a table that shows nothing is worse than a panel that
holds fewer lines (`docs/spec/tui.md`, TUI-4).

### Motion: only what changed

Nothing moves unless the data moved.
There is no idle animation, no spinner that turns while nothing happens, and no frame redrawn on a timer.
A bar changes when a count changes, a line appears when a mirror settles, and the table is static: it is a
result, not a process (`docs/spec/tui.md`, TUI-13).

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