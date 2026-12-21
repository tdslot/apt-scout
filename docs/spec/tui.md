# TUI

Library: `ratatui` + `crossterm` (no async).
Opens only with `--tui`, after probing finishes (a progress view is shown while probing).

- `TUI-1` The TUI MUST show a ranked mirror table (left/top), a detail panel for the
  highlighted mirror, and a footer with the active keys.
  A fact that does not fit on its line is marked with an ellipsis.
  The panel draws its lines in their own order, and when it cannot draw them all above three rows of
  table it MUST cut at a line boundary and MUST state on the last line it draws how many it kept back,
  as `… N more`.
  A fact too long for its line MUST be ellipsized in place, and a line that is not drawn at all MUST be
  counted: the two marks never replace one another.
  At 80x24 the panel MUST draw every fact it has with no `… N more`, and the table MUST show at least
  four ranked rows.
  When the inspector sits under the table, the pocket row MUST fold into the panel title and the panel
  dividers MUST be omitted, so the compact panel and the table fit together.
  The main screen's key bar MUST name its keys in this order: `↑↓ move`, `Space check`, `Tab focus`,
  `←→ pocket`, `Enter plan`, `r probe`, `? help`, `q/Esc quit`.
  When the frame is narrower than a hundred columns it MUST drop `Tab focus` and `←→ pocket`, so the
  remaining items fit an eighty-column bar whole.
  While the plan cannot open, the bar MUST omit `Enter plan` (TUI-14).
- `TUI-2` The table MUST carry these columns: checkbox, rank, host, country, scheme, latency,
  throughput, lag (updates), AS match, signature, `Recommended` badge.
  The AS match compares the mirror's AS with the server's AS; a number alone is not a match.
  The `Recommended` badge column MUST carry an empty header cell: the badge word is its own label.
- `TUI-3`
  The detail panel MUST show, in this order, the mirror's URL, its country and resolved IP, its AS
  number and name, the pocket row, the pocket's `Date` and `Behind` lag, the `InRelease` subject and
  signature, the recommendation on the recommended row, and the mirror list source with the suite.
  TUI-1's `… N more` rule decides how many of these lines a panel without room draws.
  The panel MUST draw one fact per row in two columns: a label column of fourteen cells followed by one
  space, labels in the `Secondary` role and values in the `Body` role.
  The labels MUST be exactly `URL`, `Country`, `IP`, `AS`, `Date`, `Behind`, `Signature`,
  `Recommendation` and `Source`.
  The `Recommendation` value and the verified `Signature` value MUST be in the `Mint` role.
  The title MUST read `02 / INSPECTOR`.
  When the inspector sits under the table the title MUST carry the pocket row as
  `02 / INSPECTOR  [ -updates ]   -security`; otherwise the pocket row MUST sit on its own row under the
  identity facts with the active pocket bracketed and in the `Purple` role.
  The pocket row names the `InRelease` subject: the active pocket is the `InRelease` that the `Date`,
  `Behind` and `Signature` rows describe.
  A `Rule` divider MUST separate `URL`, `Country`, `IP` and `AS` from the pocket row and the pocket
  facts, and a second `Rule` divider MUST separate them from `Recommendation` and `Source`; both
  dividers MUST be omitted when the pocket row is in the title.
  The `URL` value is the mirror's URL.
  The `Country` value is the country or `unknown`.
  The `IP` value is the resolved address or `unknown`.
  The `AS` value is `AS<number> / <name>`, `AS<number> / unknown` when the name is unknown, or `unknown`
  when the number is unknown.
  The `Date` value is the pocket's `InRelease` date or `no InRelease`, and a pocket with no `InRelease`
  MUST draw no `Behind` row.
  The `Behind` value is the lag in minutes as `<N>m`, followed by ` / ranking input` in the `-updates`
  pocket only.
  The `Signature` value MUST be `✓ verified` when the probe verified that `InRelease`, MUST be
  `unverified (<reason>)` for any other measured signature, and MUST be `not measured for -security`
  in the `-security` pocket with no tick.
  The `Recommendation` value MUST be `freshest, fastest in tie` on the row that carries the
  `Recommended` badge, and the row MUST be absent on every other row.
  The `Source` value MUST be `<list source> / <codename>-<pocket>`.
  A fact the run could not learn MUST read `unknown` in the `Secondary` role; a measurement the run
  never took MUST read `—` in the `Secondary` role.
  A rejected row shows the labels `Host`, `Status`, `Reason` and `Selection` in place of these facts,
  with the values `<host>`, `rejected (<kind>)`, its reason, and
  `not checkable: the probe refused this mirror`.
  The table calls the time to first byte `latency`, one word for one value.
- `TUI-4` The best-ranked mirror MUST be pre-checked and MUST carry the `Recommended` badge.
  Rejected mirrors MUST be shown dimmed, with the reason, and MUST NOT be checkable.
  Rejected rows follow the ranked rows with no rank and `—` for measurements they never took.
  The panel shows the rejection reason when the row is highlighted; `Space` on that row changes nothing.
- `TUI-5` The user MUST be able to check several mirrors.
  The footer MUST state the selection as `PRIMARY <url> / N ALT / M FILE` in rank order, where `<url>` is
  the primary mirror's full URL and `M` is the number of apt source files whose entries carry a rewritable
  URI.
  When the run cannot know `M`, the footer MUST print `— FILE`.
  When nothing is checked the line MUST read `PRIMARY none checked: Space marks a mirror`.
  The bytes that turn it into a plan stay the writer's, never the TUI's.
  The first checked mirror in rank order MUST be the primary (active URI); other checked mirrors MUST
  be written as commented `alternative` lines (see Apply).
  The confirmation dialog MUST list the alternatives the plan carries, in rank order, and the selection
  MUST NOT be wider than what the writer is given: every checked mirror beyond the first reaches the
  plan as an alternative.
- `TUI-6` The TUI MUST implement these keys (arrows are primary; `j/k` MAY be omitted).
  - `Up`/`Down`: move in the focused section.
    `Left`/`Right`: switch tab/page within a section (e.g. the `-updates` and `-security` detail tabs),
    and in a dialog with two buttons move the focus between them.
  - `Tab`/`Shift+Tab`: cycle focus between sections (mirror table, detail panel, buttons), and in a
    dialog cycle focus between its buttons.
  - `Space`: toggle checkbox on the highlighted mirror.
  - `Enter`: activate the focused button of a dialog, or confirm the current step.
    On the mirror table it builds the plan and opens the confirmation dialog; in that dialog the
    focused `[ OK ]` button, which is the default focus, confirms the plan it shows and writes it, and
    in a non-root run `Enter` on `[ OK ]` prints the run's single `sudo` line and writes nothing.
    `Enter` on `[ Cancel ]` closes the dialog without doing its action and without writing or printing.
  - `Esc`: cancel the current action or close a dialog without doing its action; on the main screen it
    quits without changes (asks to confirm if the selection was changed), and on the Result screen it
    exits.
  - `Insert`: add an entry: opens an input dialog for a
    custom mirror URL (validated, then probed like any candidate and added to the table).
  - `Delete`/`Del`: remove the highlighted entry from the list (asks to
    confirm; only affects the current run, never apt files).
  - `r`: re-probe, with the effect the re-probe rule below defines.
  - `?`: open the help dialog, which shows this key map and nothing the map does not name, carries its
    own key footer as every dialog does, closes on `Esc`, `?` or its `[ Close ]` button, and changes
    nothing: no cursor, no check, no plan.
  While a dialog is open only the keys its footer names and its button row's keys act: `r`, `Space` and
  `y` MUST do nothing there, `?` closes only the help dialog, and Ctrl-C MUST still restore the
  terminal and leave.
  The TUI MUST NOT enable mouse capture, and no dialog button MUST be reachable with a pointer.
- `TUI-7` Zero-effort flow: defaults MUST be right, so `Enter` on the table and one `Enter` on the
  confirmation MUST save the best fresh mirror among the existing candidates.
  The TUI SHOULD keep the step count minimal, but MUST never hide information the user needs.
  The plan is built **before** the confirmation dialog and the dialog shows that plan, not a description of one:
  the files, the old URI and the new one, and the backup path the write will create.
  The backup path is part of the plan from the moment the plan is built: the run fixes the backup directory
  name there, the dialog prints it as `backup: /var/backups/apt-scout/<id>`, and the write creates that
  directory and no other, so the path the user read is the path the write makes.
  A directory that already exists at the write MUST be a refusal that writes nothing, never a second name
  chosen after the dialog printed one.
  A keystroke confirms a plan that already exists and is already on screen, which is what keeps the
  privilege rule intact — the key carries no data, because the data was read and validated before the
  key was pressed (docs/threat-model.md, A10).
  Base path (3 steps):
  1. Mirror table with the `Recommended` mirror pre-checked and a one-line summary of what will
     change; `Enter` continues.
  2. Confirmation dialog titled `Apply changes?`, drawn as TUI-16's box: its plan lines are the files
     to change, old URI -> new URI, the alternatives, the backup path, and — as root only — the line
     naming the refresh the run performs after the write lands; its button row carries `[ OK ]`,
     focused when the dialog opens, and `[ Cancel ]`, and its footer names only the keys TUI-9 gives it.
     `[ OK ]` is the confirmation: as root, `Enter` on it validates the plan and writes it, so the
     dialog is the confirmation and `--yes` is not needed.
     The plan, the button row and the footer are measured together by the fit rule below, so a terminal
     too small for the whole box can confirm nothing.
     `Enter` on `[ Cancel ]` and `Esc` close the dialog and return to the table with nothing written.
     As a non-root uid, `Enter` on `[ OK ]` prints the run's single `sudo` line — the command that
     repeats this run's own flags, of which `sudo apt-scout --tui` is the unflagged form — and exits 3;
     the TUI writes nothing.
  3. Result screen: as root, the files the write changed and the mirror they now point at, the
     backup path the write created, how to undo (`sudo apt-scout --restore`), and a note that leaving
     the screen runs `/usr/bin/apt-get update` to refresh the package lists (Apply); the root Result
     MUST NOT name `sudo apt update`; as a non-root uid the run's single `sudo` line and nothing
     else, exit 3.
     `Enter` on `[ Close ]`, `Esc` and `q` exit.
  The refresh runs only when the run is root, a write landed, the Result screen was drawn and
  exited, and the terminal restoration was confirmed (TUI-11); a terminal failure after a landed
  write MUST report the skipped refresh with its reason and keep the exit status of the landed write
  (Apply).
- `TUI-8` (partial: the warnings step and the failed-write screen ship; the custom-mirror and
  no-fresh-mirror cases arrive with the flows that can reach them) Extra steps MUST appear only when the user
  must be informed or decide: selection has warnings, a custom mirror failed its probe, no fresh mirror
  found, the write failed (show the reason and the state of the backup, which is untouched).
  Three warnings exist, and each names the mirror it is about: an `http` mirror, a lag within a fifth of
  `MAX_LAG_SECS`, and a mirror in a country other than the run`s. The step appears only when one applies,
  and it sits between the table and the confirmation, so a warning is read before the plan is confirmed.
  A failed write names the state it left: a refusal before the first byte says that nothing was written, and a
  failure after some targets were written names the files it had already changed and says those changes stand.
- `TUI-9` Every dialog MUST show its available keys in a footer bar, naming only the keys that act on
  it and what each one does in this run.
  A dialog with an action to confirm or decline MUST draw a button row of `[ OK ]` and `[ Cancel ]`;
  a dialog with one way to leave MUST draw `[ Close ]`.
  A dialog MUST focus its action button when it opens, `[ OK ]` on a two-button dialog and `[ Close ]` on a
  single-button one, and `Enter` MUST activate the focused button.
  `←`/`→` and `Tab`/`Shift+Tab` MUST move the focus between two buttons, and MUST do nothing on a
  single-button dialog.
  The footer MUST name the focused button's action: the confirmation dialog's bar reads
  `←→/Tab focus · Enter write · Esc back` with `[ OK ]` focused as root and
  `←→/Tab focus · Enter print sudo line · Esc back` as a non-root uid, and a two-button dialog with
  `[ Cancel ]` focused reads `←→/Tab focus · Enter cancel · Esc back`.
  The warnings dialog's bar reads `←→/Tab focus · Enter continue · Esc back` with `[ OK ]` focused and
  the quit dialog's `←→/Tab focus · Enter quit · Esc back`; the help dialog's bar reads
  `Enter close · Esc/? close · Ctrl-C quit` and the result's `Enter close · Esc/q quit · Ctrl-C quit`.
  These strings are what a dialog that fits the frame draws: a dialog whose plan the frame cannot hold
  MUST draw the too-small footer TUI-14 names instead of its bar, on the confirmation or the warnings
  dialog whichever button is focused.
  The confirmation's bar MUST NOT name a write a non-root run cannot make, and a key the bar does not
  name MUST do nothing there except Ctrl-C, which MUST still restore the terminal and leave (TUI-6).
  `Esc` MUST close any dialog without doing its action.
  The button row is keyboard only: no mouse capture and no pointer may reach a button.
- `TUI-10` Applying from the TUI MUST use the same writer as the default run: as root, `Enter` on the
  confirmation validates the plan and writes it; as a non-root uid the TUI writes nothing and prints
  the run's single `sudo` line, including its repeated flags.
  The write MUST be authorized by `Enter` on the confirmation's focused `[ OK ]` button and by nothing
  else.
  `Enter` on `[ Cancel ]` MUST close the dialog and MUST NOT call the writer or print the `sudo` line.
  The confirmation MUST open with `[ OK ]` focused, so `Enter` on the table followed by one `Enter`
  confirms the plan (TUI-7).
  The confirmation MUST be armed before an `Enter` can confirm it, and the dialog MUST be armed only
  after its own frame has been drawn successfully and the terminal queue has then been drained to
  empty.
  The arming rules key on `Enter` alone: the confirming key is `Enter`, an unarmed `Enter` MUST be
  discarded whichever button is focused, and moving the button focus confirms nothing and MUST NOT
  itself change the arming state; the redraw a focus key causes follows the same draw-and-drain arming
  rule above, so it may arm the dialog only through that rule.
  An `Enter` that arrived while that frame was being drawn, or that the drain read, MUST be discarded
  and MUST NOT confirm the dialog.
  A resize among the drained events MUST be honoured: the area is adopted and the dialog redrawn
  before the dialog can be armed.
  When the drain reaches its fixed bound or a poll or read fails, the dialog MUST stay unarmed and
  fail closed: `Enter` MUST NOT confirm it until a later draw followed by a drain observes an empty
  queue.
  A queue drain alone cannot distinguish subsequent terminal autorepeats from a new physical
  press.
  Only queued events are discarded: on a terminal that reports no key release, a repeat of a held
  `Enter` that arrives after the dialog was drawn and armed counts as the second press.
  The plan written MUST still be the plan the dialog printed and the writer validated, and the key
  carries no data (`docs/threat-model.md`, A10).
  Every other Apply rule below holds unchanged.
- `TUI-11` The TUI MUST restore the terminal state on exit, panic or Ctrl-C.
  Restoration MUST attempt every cleanup step whatever an earlier step returned: disabling raw mode,
  leaving the alternate screen with bracketed paste disabled, and showing the cursor.
  Any step that fails MUST leave the restoration unconfirmed, and an unconfirmed restoration MUST
  suppress the post-exit refresh while the landed write keeps its exit status (`APPLY-15`, `TUI-7`).
- `TUI-12` The TUI MUST colour what it draws from a fixed token set, and colour MUST never be the
  only signal: every tinted row also carries the same fact in a word in the same frame, so a
  terminal without colour loses nothing.
  The tokens are `Canvas`, `Rule`, `Body`, `Secondary`, `Orange`, `Mint`, `Purple`, `CursorFill`,
  `Caution` and `Error`, each with one meaning and never a second (`DESIGN.md` records the table).
  `Mint` MUST mark only the recommended row and the verified signature; `Orange` MUST be the one accent.
  Each token MUST carry an exact colour, a 256-colour value and a sixteen-colour fallback, chosen
  from what the terminal reports, and a terminal with no colour MUST be given no style at all.
  `--no-color` or an empty-or-set `NO_COLOR` MUST select that last path and MUST NOT move a cell;
  the one exception is the cursor highlight, which is how the user sees where the cursor is.
  The focused dialog button MUST carry the `▸` focus mark, and its `Orange` accent MUST only repeat
  that mark, so a terminal without colour still shows which button `Enter` activates.
- `TUI-13` A `--tui` run MUST draw the work it is doing before it draws the ranking: the phase the run is
  in, the count of mirrors probed against the number found when the phase has one, a bar, and the lines
  that have already settled, each with a mark that matches its colour.
  The screen MUST report the same phase text the plain run writes to
  standard error, so the two faces cannot report different phases or different counts.
  The phase line MUST reach the screen as a role plus its text, never as bytes the run has already
  painted, so no boundary the line crosses turns the app's own escape sequence into visible text.
  The screen MUST paint that role from its own palette, on the spinner's cell alone, with the phase
  text beside it plain, so a reader of the frame's cells sees the accent as that cell's style and the
  Braille frame turn while the run's animation advances (`DESIGN.md`, colour roles and motion).
  A spinner MAY turn while the run is working, driven by the run's own animation, and it MUST
  stop the moment the run stops: no other motion is allowed, so no bar travels, no decoration moves
  on its own and nothing is redrawn once the ranking exists (`DESIGN.md`, motion rule).
  Nothing on this screen may claim a write: the ranking
  and the confirmation come after it.
- `TUI-14` A view too small to show the whole plan MUST NOT be able to confirm it.
  The dialog box shows the plan's own lines — the files, the old and the new URI, the backup path — and
  a plan line wider than the box's content width wraps onto the next row rather than being cut, so the
  ellipsis that marks a clipped fact never marks a decision screen.
  The confirmation opens only when the frame can draw the whole box: its top and bottom border, every
  plan line wrapped to the box's content width, the blank spacer row, its button row and its key
  footer; below that the TUI MUST stay on the table, MUST NOT open the dialog, and MUST say why in one
  line: `the plan needs N rows and the terminal has M`.
  The rows counted MUST be the rows drawn: the fit rule and the dialog drawing MUST count every
  border, padding and button row the same way.
  While the plan does not fit, no key bar MAY name `Enter`, and the warnings dialog's footer MUST be
  `too small: needs N rows, has M · Esc back`.
  A resize MUST re-lay-out what is on screen from the state already held and MUST change nothing else:
  the cursor, the pocket, the checked set and the plan stay what they were.
  A resize that takes the view below that rule while the dialog is open MUST keep the dialog open, MUST
  replace its key footer with `too small: needs N rows, has M · Esc back`, and MUST make `Enter` on
  `[ OK ]` do nothing; `Enter` on `[ Cancel ]` and `Esc` MUST still close the dialog.
  Growing the terminal back MUST restore `Enter` on the same plan, with no second build and no second
  confirmation (ADR-0016).
- `TUI-15` A re-probe MUST invalidate every plan built before it.
  `r` probes the run's own candidate set again with the same probe, and the table, the ranking, the
  recommendation and the panel MUST be rebuilt from the new result before any key acts on them.
  No write MAY use a proof measured before a re-probe: the plan a confirmation shows is the one the
  new result built, and a plan from before it is neither on screen nor confirmable.
  A key pressed while the run was probing MUST NOT act on the rebuilt screen: the first `Enter` after a
  re-probe shows the new plan and writes nothing, and a result that arrives after the run has left the
  table MUST be discarded rather than merged.
  The checked set MUST survive a re-probe by mirror identity, never by row index: a checked mirror the
  new result still ranks stays checked, a checked mirror the new result refuses or drops loses its
  check, and no other row MAY inherit it (ADR-0016).
  The primary and the alternatives MUST then be recomputed as the selection rule above states.
  While a re-probe runs the screen MUST report the work as the progress screen reports the first probe,
  with the same phase text and the same counts for the same work.
- `TUI-16` Every dialog MUST draw as a centred box over the frame, with a border, a title, its content
  and its key footer inside the box.
  The box MUST be centred horizontally and vertically in the frame and MUST be seventy percent of the
  frame's width rounded down, at least sixty cells wide, and at most the frame width minus two cells,
  where the frame width minus two is the ceiling that wins on a frame narrower than sixty-two columns.
  The box MUST leave two cells of inner padding on its left and its right, so the content wraps to
  the box width less six cells, the button row is drawn within those cells, and the key footer shares
  the same left and right edges.
  A key-map row that wraps MUST continue at its body's own column so the label column stays
  readable, and prose or plan rows MUST wrap flush to the content's left edge.
  The hanging continuation holds while the content width can hold the seventeen-cell label column plus
  at least one body cell; on a narrower box the key-map row MUST wrap flush like prose.
  Inside the border a dialog MUST draw its content rows first, then one blank spacer row, then its
  button row, then its key footer as the last row.
  Its box height MUST be the rows that layout needs — the wrapped content rows, the spacer row, the
  button row, the key footer and the two border rows — capped at the frame height.
  When the frame is shorter than that height the box MUST drop rows in this order: content rows
  first, then the blank spacer row, then the button row once fewer than two rows inside the border
  remain, and MUST NOT drop the key footer while any row inside the border is left.
  The buttons MUST read `[ OK ]`, `[ Cancel ]` and `[ Close ]` as TUI-9 states; the focused button MUST
  carry the `▸` focus mark in the `Orange` role and an unfocused button MUST draw its label in the
  `Body` role, with the same two-cell mark slot before every button so focusing moves no label.
  A dialog's content MUST be drawn in the `Body`, `Caution` or `Error` role by the line's meaning and
  never in the terminal's own default colour, and its key footer MUST draw in `Secondary`.
  The frame behind the box MUST be the table frame drawn with a dim style over its existing token
  styles, so the dim adds no token and no colour and the ground stays `Canvas`.
  On a terminal with no colour the dim MUST NOT be applied; the box's border, title and key footer
  carry the dialog alone.
  Every dialog uses this box: the confirmation, warnings, the result, help and the quit question.
  The box's border and title MUST use the `Purple` role and its key footer the `Secondary` role.
  A dialog box never extends past the frame, so its bottom border is never clipped, and content rows
  without room are clipped with the top rows shown; the confirmation's fit rule in TUI-14 keeps it from
  opening below its full height.
