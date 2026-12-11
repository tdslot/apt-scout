# TUI

Library: `ratatui` + `crossterm` (no async).
Opens only with `--tui`, after probing finishes (a progress view is shown while probing).

- `TUI-1` The TUI MUST show a ranked mirror table (left/top), a detail panel for the
  highlighted mirror, and a footer with the active keys.
  The panel shows one fact per line and ellipsizes a fact that does not fit, so a narrow terminal hides nothing.
- `TUI-2` The table MUST carry these columns: checkbox, rank, host, country, scheme, latency,
  throughput, lag (updates), AS match, signature, `Recommended` badge.
  Seven of these columns ship; the scheme, AS match and signature columns do not, and the panel carries
  scheme and AS match instead.
- `TUI-3`
  The detail panel MUST show the full URL, country, AS number and name, resolved IP,
  scheme, time to first byte, throughput, `Date` and lag for `-updates` (decides) and `-security`
  (informational), AS match,
  signature status of the `-updates` `InRelease`, mirror list source, status or rejection reason.
  The panel and the table call the time to first byte `latency`, one word for one value.
- `TUI-4` The best-ranked mirror MUST be pre-checked and MUST carry the `Recommended` badge.
  Rejected mirrors MUST be shown dimmed, with the reason, and MUST NOT be checkable.
  They follow the ranked rows with no rank and `—` for the measurements they never took, their short kind in
  the last column, and the full reason in the panel when one is highlighted; `Space` on such a row changes
  nothing.
- `TUI-5` (partial: selection and the primary/alternatives order ship; the plan's `alternative` lines arrive with
  TUI-10) The user MUST be able to check several mirrors.
  The panel states the selection as `primary: <host> · N alternatives`, in rank order; the bytes that turn it
  into a plan stay the writer's, never the TUI's.
  The first checked mirror in rank order MUST be the primary (active URI); other checked mirrors MUST
  be written as commented `alternative` lines (see Apply).
- `TUI-6` (partial: move, toggle, `Enter` and quit ship; `Tab` focus, `Insert`, `Delete`, `r` and `?` do not)
  The TUI MUST implement these keys (arrows are primary; `j/k` MAY be omitted).
  - `Up`/`Down`: move in the focused section. `Left`/`Right`: switch tab/page within a section
    (e.g. the `-updates` and `-security` detail tabs) or collapse/expand details.
  - `Tab`/`Shift+Tab`: cycle focus between sections (mirror table, detail panel, buttons).
  - `Space`: toggle checkbox on the highlighted mirror.
  - `Enter`: confirm the current step or dialog (accept, yes).
  - `Esc`: cancel the current action or close a dialog; on the main screen, quit without changes
    (asks to confirm if the selection was changed).
  - `Insert` (implemented in the last milestone): add an entry: opens an input dialog for a
    custom mirror URL (validated, then probed like any candidate and added to the table).
  - `Delete`/`Del` (last milestone): remove the highlighted entry from the list (asks to
    confirm; only affects the current run, never apt files).
  - `r`: re-probe. `?`: help.
- `TUI-7` Zero-effort flow: defaults MUST be right, so pressing `Enter` through the flow MUST
  save the best fresh mirror among the existing candidates.
  The TUI SHOULD keep the step count minimal, but MUST never hide information the user needs.
  The plan is built **before** the confirmation dialog and the dialog shows that plan, not a description of one:
  the files, the old URI and the new one, and the backup path the write will create. A keystroke confirms a plan
  that already exists and is already on screen, which is what keeps the privilege rule intact — the key carries no
  data, because the data was read and validated before the key was pressed (docs/threat-model.md, A10).
  Base path (3 steps):
  1. Mirror table with the `Recommended` mirror pre-checked and a one-line summary of what will
     change; `Enter` continues.
  2. Confirmation dialog `Apply changes? [Yes]`: lists the files to change, old URI -> new URI,
     alternatives, and the backup path; `Yes` focused. As root, `Enter` validates the plan and
     writes it, so the dialog is the confirmation and `--yes` is not needed. As a non-root uid,
     `Enter` prints the one line `sudo apt-scout --tui` and exits 3; the TUI writes nothing.
  3. Result screen: as root, `applied <mirror> to <files>`, the backup path the write created, how
     to undo (`--restore`), and the suggested `sudo apt update`; as a non-root uid,
     `nothing written, run sudo apt-scout --tui`, the files the write would change and the backup
     path it would create. `Enter` exits.
- `TUI-8` (partial: the warnings step and the failed-write screen ship; the custom-mirror and
  no-fresh-mirror cases arrive with the flows that can reach them) Extra steps MUST appear only when the user
  must be informed or decide: selection has warnings, a custom mirror failed its probe, no fresh mirror
  found, the write failed (show the reason and the state of the backup, which is untouched).
  Three warnings exist, and each names the mirror it is about: an `http` mirror, a lag within a fifth of
  `MAX_LAG_SECS`, and a mirror in a country other than the run`s. The step appears only when one applies,
  and it sits between the table and the confirmation, so a warning is read before the plan is confirmed.
  A failed write says that nothing was written, because the writer refuses before its first byte.
- `TUI-9` Every dialog MUST show its available keys in a footer bar.
- `TUI-10` Applying from the TUI MUST use the same writer as the default run: as root, `Enter` on the
  confirmation validates the plan and writes it; as a non-root uid the TUI writes nothing and prints
  the `sudo apt-scout --tui` line.
  Every other Apply rule below holds unchanged.
- `TUI-11` The TUI MUST restore the terminal state on exit, panic or Ctrl-C.
- `TUI-12` The TUI MUST colour what it draws, and colour MUST never be the only signal: a recommended
  row is green, a row within a fifth of `MAX_LAG_SECS` is yellow, a refused row is red and dim, a
  checked row's mark is green, a warning dialog's lines are yellow, and a plan's added and removed
  lines are green and red.
  Each tinted row also carries the same fact in a word in the same frame, so a terminal without
  colour loses nothing.
  `--no-color`, or `NO_COLOR` in the environment, MUST make every style the terminal default and
  MUST NOT move a cell; the one exception is the cursor's own highlight, which is how the user sees
  where the cursor is and is not decoration.
- `TUI-13` A `--tui` run MUST draw the work it is doing before it draws the ranking: the phase the run is
  in, the count of mirrors probed against the number found when the phase has one, a bar, and the lines
  that have already settled, each with a mark that matches its colour.
  The screen MUST report the same phase text the plain run writes to
  standard error, so the two faces cannot report different phases or different counts.
  Nothing on this screen MAY animate: no spinner turns, no bar travels and no frame is redrawn on a
  timer, so the screen changes when a phase or a count changes and never while the run is idle
  (DESIGN.md, motion rule).
  Nothing on this screen may claim a write: the ranking
  and the confirmation come after it.
