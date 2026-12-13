# Why a TUI key acts only on what the screen shows

`docs/spec/tui.md` TUI-7 has said since before D13 that the plan is built before the confirmation, that the
dialog shows that plan rather than a description of one, and that a keystroke confirms a plan that already
exists and is already on screen.
`docs/threat-model.md` A10 says why: a keystroke is authorization only and carries no data.
Both are true of a screen that is fully drawn and whose facts are the facts the key was pressed against.

Two ways to break that without giving any key a payload were left open, and this record decides them.
Both are about the same thing: what is on screen is the whole of what a keystroke authorizes.

## The forces

- A terminal can be smaller than the plan. The dialog draws a bordered box and a key footer, and the plan's own
  lines — the files, the old and the new URI, the backup path — take whatever rows are left.
  Today the last rows are never drawn (`src/tui.rs:953`) and `Enter` writes anyway (`src/tui.rs:1520`).
- A plan line can be wider than the dialog. The chapter's answer for a reading screen is an ellipsis; applied to
  a plan line it hides the URI a person would be agreeing to, in the one frame where the value decides.
- `r` rebuilds what the table shows. The checked set is held by row index for good reasons that predate this
  record (a refused row joining the table must not move a checkbox onto another mirror), and a rebuilt model has
  no such stability: index 3 before a re-probe is a different mirror after it.
- A re-probe takes time. Keys pressed while it runs sit in the terminal's queue and arrive afterwards, aimed at
  a screen that no longer exists.

## What was decided

- **A decision screen refuses rather than truncates.** The confirmation opens only where every plan line can be
  drawn, wrapped, with the dialog's frame and key footer; below that the TUI stays on the table and says the two
  numbers. A plan line wraps instead of ending in `…`.
- **A shrink keeps the dialog and refuses `Enter`.** A terminal that becomes too small while the confirmation is
  open keeps the dialog, states it in the footer and makes `Enter` inert; growing the terminal back restores the
  same plan. Closing the dialog would throw away a plan the user can still confirm with a keystroke later.
- **A re-probe replaces the model, and the check survives by identity.** The checked set is re-derived by mirror
  URI — the host and the archive path — across the rebuild, a mirror the new result refuses or drops loses its
  check, and no other row inherits it.
- **A key pressed while the run works is dropped.** After a re-probe the first `Enter` reviews the new plan and
  writes nothing, so no queued keystroke can confirm a plan the user never saw.

## What this rules out

- Opening the confirmation on a view that cannot draw the whole plan, on the argument that the user can scroll or
  that the panel has most of it: the decision is the dialog, and half a dialog is a different decision.
- An ellipsis inside a plan line. `DESIGN.md`'s `…` means a clipped fact, and a clipped plan line is the one
  place where the clip is what the user is being asked to authorize.
- A bare minimum size (`80x24`, or the frame's own collapse at thirty rows and a hundred columns).
  `DESIGN.md`'s geometry describes when the frame's regions change shape, not how many rows a plan needs, and a
  plan of four lines fits in a terminal that would fail such a floor.
- Dismissing the dialog when a resize makes it too small, or silently truncating it and leaving `Enter` armed.
- Carrying the checked set across a re-probe by row index, however convenient: an index is not a mirror.
- Reading the terminal's queue as if the user had seen the rebuilt table.

## What it costs

The confirmation gains a measure it must compute before it opens, the dialog wraps text it used to cut, the
checked set gains an identity key, and the panel gains a counted mark for the lines it could not draw
(`docs/spec/tui.md` TUI-1, TUI-14 and TUI-15 carry the rules).
The alternative — leaving all four to the implementation — was rejected because each one fails in the direction
that writes bytes: a short terminal, a long URI, a rebuilt table and a stale keystroke all end in a confirmation
of something the user did not read.
