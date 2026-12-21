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

The TUI draws from ten tokens, and each token carries three values: the exact colour, the 256-colour
cube value, and the sixteen-colour fallback it degrades to.
The terminal says which one it can show (`COLORTERM`, then `TERM`); a terminal that reports no colour
gets no style at all (`docs/spec/tui.md`, TUI-12).

| Token | Exact | 256 | 16 | Carries |
| --- | --- | --- | --- | --- |
| `Canvas` | `#070E14` | 232 | `Black` | the ground everything sits on |
| `Rule` | `#244050` | 238 | `DarkGray` | a single-cell divider |
| `Body` | `#DFEDF2` | 255 | `White` | values, hostnames, dialog content and unfocused button labels |
| `Secondary` | `#93AEBD` | 109 | `Gray` | labels, units, context, an unchecked box, `unknown` and `—`, dialog key footer |
| `Orange` | `#E95420` | 166 | `Red` | the accent: phase line, focus mark, section numbers, table headers, key bar, focused button |
| `Mint` | `#54FFBF` | 86 | `Green` | the recommended row and the verified signature only |
| `Purple` | `#C88AF0` | 177 | `Magenta` | SCOUT, data bars, active pocket, dialog box, read-only badge, primary URL |
| `CursorFill` | `#77216F` | 89 | `Blue` | the fill behind the cursor row |
| `Caution` | `#FFD070` | 222 | `Yellow` | unverified, lag, a root context, a can-write badge |
| `Error` | `#FF727E` | 210 | `LightRed` | a rejection, a removal, a failure |

A token is never chosen by taste and never reused for a second meaning: `Mint` marks the recommended row
and the verified signature and nothing else, `Orange` is the one accent, and `Purple` is the secondary
structure.
A checked box is the words `[x]` in `Body`, never in `Mint`: checked is not recommended.
When two tokens could apply, the row says the fact in a word and the colour repeats it: colour is the
second channel, never the first (`docs/spec/tui.md`, TUI-12).

### Glyphs: one alphabet

| Glyph | Means | Where |
| --- | --- | --- |
| `·` | settled, no verdict claimed | a settled progress line that reports work, not a result |
| `█` `░` | filled and empty | a progress bar |
| `—` | never measured | a table cell whose measurement never happened, the footer's `— FILE` |
| `▸` | the section or button the keys act on | the two cells before the focused section's title, and before the focused dialog button |
| `…` | the text was cut, or facts were not drawn | the end of a clipped fact, or the panel's last line |
| `␛` | a control character the run replaced | a header field, table cell or panel value from escaped foreign text |
| `✓` | the fact on this line was checked and holds | the signature value, when the probe verified that `InRelease` |

A control character in text the run did not author is escaped at the boundary, and the TUI draws its
escaped spelling as `␛` in place, so the fixture country reads `Lit␛[2Jhuania` and no control byte
reaches the terminal; the plain report keeps its `\x1b` spelling (`docs/spec/output.md`, OUT-12).

A `✓` stands on one row only: the `Signature` row, and only when the probe's signature verification
accepted that `InRelease`. It says that fact was checked, never that the mirror is recommended or fresh.
No `✗` accompanies an unverified signature: the words `unverified (<reason>)` and the caution role
carry it, and a tick that is sometimes wrong is worse than the word alone.

A glyph never replaces a word where the word carries the meaning.
The mark is a second channel, not the first.

### The wordmark and the frame

The screen opens with a five-row wordmark: `APT` in `Orange`, one gap, `SCOUT` in `Purple`.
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

Below thirty rows or a hundred columns the frame collapses: the wordmark, the two identity lines and the
list-source line are dropped, and the badge stays at the right of the top row; the caution line is dropped
too, because the badge already says whether this run can write.

Beside the wordmark the frame carries two identity lines: `<DISTRO> / MIRROR SCOUT` and
`<release> // <codename> // <arch> // <country>`.
The clipped line ends in `…` and keeps one clear cell before the badge column.
At the right edge the badge sits above `<list source> / <N> HOSTS`, and `<N>` is the rows the table holds.
The badge is a one-cell band: `Purple` fill when the run may not write, `Caution` fill when it may, plain
text on a terminal that reports no colour.
Its first word is `DEMO` only in the offline fixture build (`apt_scout_offline_demo`), else `ROOT` or
`NON-ROOT`, and its second word is `CAN WRITE` only when the uid may write, else `READ ONLY`.
A fact the run could not learn prints `unknown` in the quiet role, never a guessed one: a release without
`VERSION_ID`, a country `--any` did not resolve.
The table never loses rows to the branding.

Below a hundred and twenty columns the inspector sits under the table; from a hundred and twenty up it is a
forty-nine-cell column on the right, so the two never compete for the same cells.
The table picks its column set from its own width, never from the screen's: beside that column a
hundred-column terminal leaves seventy-one for the table, and the bars return at a hundred.
The table's `Recommended` badge column has an empty header cell: the badge word is its own label.
The inspector's title is `02 / INSPECTOR`, styled like `01 / MIRROR INDEX`.
Its inner width is a fourteen-cell label column, one space, and a value column: labels in `Secondary`,
values in `Body`, except the verified signature value and the Recommendation value in `Mint`.
The rows run `URL`, `Country`, `IP`, `AS`, then a `Rule` divider, the pocket row, `Date`, `Behind`,
`Signature`, then a second `Rule` divider, `Recommendation` (recommended row only) and `Source`.
A rejected row replaces those rows with `Host`, `Status`, `Reason` and `Selection`.
The pocket row is `[ -updates ]   -security` with the active pocket bracketed and in `Purple`; `←`/`→`
switch the pocket.
When the inspector sits under the table the pocket row folds into the title as
`02 / INSPECTOR  [ -updates ]   -security` and both dividers are dropped, so at 80x24 the panel draws all
nine fact rows and no `… N more`.
At 80x24 the frame spends its 24 rows: 1 badge row, 1 rule, 1 section line, 1 table top border, 1 table
header, 4 mirror rows (the fourth blank when fewer are ranked), 1 table bottom border, 1 inspector top
border carrying the pocket row, 9 inspector fact rows, 1 inspector bottom border, 1 rule, 1 summary line
and 1 key bar: 24 rows.
A fact the run could not learn prints `unknown` in `Secondary`, and a measurement the run never took
prints `—` in `Secondary`.
When the frame is shorter still, the panel cuts at a line boundary and says `… N more` while the table
keeps its three rows (`docs/spec/tui.md`, TUI-1 and TUI-3).
When the frame is narrower than a hundred columns, the key bar drops `Tab focus` and `←→ pocket` so the
remaining keys fit an eighty-column bar whole.

Every dialog is a centred box over the table frame, not a screen of its own: its border and title are
`Purple`, its content wraps inside the box, and its key footer sits inside the border in `Secondary`.
The box is centred horizontally and vertically: seventy percent of the frame's width rounded down,
at least sixty cells and at most the frame width minus two cells, with the frame-minus-two ceiling
winning below sixty-two columns (`docs/spec/tui.md`, TUI-16).
Its content sits two cells inside the border on the left and the right, so every content row, the
button row and the footer share one left column; content wraps to the box width less six cells, and the
button row and footer are drawn within those same edges.
The key map's rows carry a seventeen-cell label column, and a row that wraps continues under its body,
not under its label while the content width can hold that label column plus one body cell; on a narrower
box it wraps flush like prose. Prose and plan rows wrap flush left, and a wrapped plan line keeps its diff mark or
leading indent at the start of the first row so the fit count stays tight.
Inside the border the rows run: the wrapped content in `Body`, with a warning in `Caution` and a
removed plan line in `Error`; one blank spacer row; the button row; and the key footer.
A two-way dialog draws `[ OK ]` and `[ Cancel ]`, and a single-action dialog draws `[ Close ]`.
Each button keeps a two-cell mark slot before its label so moving the focus shifts no label; the
dialog's action button is focused when the dialog opens — `[ OK ]` on a two-way dialog, `[ Close ]` on
a single-action one — carries the `▸` mark and the `Orange` accent, and an unfocused button is plain
`Body`.
A terminal with no colour keeps the `▸` mark and loses the accent, so the mark alone says which
button `Enter` activates.
The frame behind it is drawn once more with `Modifier::DIM` over its existing token styles; the dim adds
no token and no colour, the ground stays `Canvas`, and a terminal with no colour gets no dim
(`docs/spec/tui.md`, TUI-16).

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
The dialog spends one blank row between its content and its button row and keeps its footer on the last
row inside the border: no other blank row and no decoration that separates nothing.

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
- Mark the focused button with `▸` first and let `Orange` repeat it, so a monochrome terminal still shows
  which button `Enter` activates.
- When a fact could not be learned, print `unknown` in the quiet role, the word the panel and the plain
  report share: an absence must never look like a failure.
- When the run does not have a value at all (a measurement a row never took), print `—` in the quiet
  role.

## Verification

- `docs/spec/tui.md` TUI-12 and TUI-13 hold the checkable rules; the tests that pin them are named in
  `src/tui.rs`.
- `cargo test --locked` must keep the 80x24 frame fixture (`tests/fixtures/tui/table-80x24.txt`) passing: a
  layout change is a diff, and a diff is a decision.
- Colour is checked by reading the cell's foreground, and `--no-color` by reading every cell.

## Child DOX Index

None: this file covers the whole TUI surface, and `docs/spec/tui.md` owns its requirements.
