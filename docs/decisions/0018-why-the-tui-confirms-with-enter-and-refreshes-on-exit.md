# Why the TUI confirms with a second Enter, and refreshes the package lists on exit

`docs/spec/tui.md` TUI-10 has required since D16c that the key which opens the confirmation dialog is never the
key which confirms it, because a held or autorepeated `Enter` would otherwise open the plan and write it from one
physical press.
The rule that satisfied it was `y` writes and `Enter` there does nothing.
That cost the zero-effort flow a key nobody expects: the frame's own key bar offers `Enter plan`, and the dialog
then asked for a different letter.

On 2026-12-20 the user ruled two changes together: the dialog confirms on `Enter`, and a root TUI run that landed a
write refreshes the package lists itself once the user has left the TUI.
This record says why both, what they rule out, and what they cost.

## The forces

- Two `Enter` presses are the flow a person already expects from every confirmation on a terminal, and the key bar
  already names `Enter plan`. A confirmation that answers to another letter needs a second name in the frame.
- The D16c hazard is real and does not go away by renaming the key. The loop gates on a key press, autorepeat
  arrives as one press after another, and the table's `Enter` and the dialog's `Enter` are the same physical key.
- The plain run leaves the refresh to the user with the line `Next: run 'sudo apt update' to refresh the package
  lists.`, and that line is right for it: the run that wrote was started under `sudo` and has exited, so the reader
  is in their own unprivileged shell and a bare `apt update` would fail there.
  In the TUI the run is still root when the screen closes, so asking for `sudo` would ask for a privilege
  transition the user has already made.
- `docs/threat-model.md` section 5 and B7 rule on what a root run spawns, and a spawn is a privilege boundary before
  it is a convenience.
- The write has already landed by the moment the refresh could run, so nothing the refresh does can be allowed to
  change what the run reports about the write.

## What was decided

- **Two `Enter` presses, and no `y` in the confirmation dialog.** `Enter` on the table builds the plan and opens the
  dialog; `Enter` in that dialog confirms the plan it shows and writes it, in a root run, and prints the
  run's single `sudo` line, repeating its flags, and exits 3 in a non-root one. `y` is dropped from the key
  map, the help screen and the dialog's footer, which reads `←→/Tab focus · Enter write · Esc back` as root and
  `←→/Tab focus · Enter print sudo line · Esc back` otherwise, with the dialog's `[ OK ]` button focused when it
  opens (`docs/spec/tui.md` TUI-9).
- **The press that opens the dialog never confirms it, because the dialog arms only after its frame is drawn
  and the queue is drained.** The loop draws the confirmation frame, then drains the terminal events already
  queued, the way a re-probe drains them before it rebuilds the table (`docs/spec/tui.md` TUI-15), under the same
  fixed bound, and arms the dialog only when that drain observed an empty queue.
  An `Enter` that arrived during the draw, or was in the drained queue, is discarded; a queued resize adopts the
  area and redraws before the dialog arms; a drain that hits its bound or fails leaves the dialog unarmed until a
  later draw and drain observes an empty queue.
  What the drain leaves is the queued input only: it cannot tell a terminal autorepeat that arrives after the
  dialog was drawn and armed from a new physical press, because crossterm 0.29 as configured here reports no key
  release, and the keyboard enhancement that reports one is not enabled on this path.
  TUI-10 states the rule and that boundary, `docs/threat-model.md` B7 states what the drain buys, and Appendix B
  records the residual the human accepted on 2026-12-21.
- **A root TUI run that landed a write runs `/usr/bin/apt-get update` itself, once the user has left the TUI.**
  Not inside `Driver::commit`: that runs while the alternate screen and raw mode are still live, so a child's output
  would land on a screen the TUI is about to redraw over, and the child would compete with the frame for the
  terminal.
  The seam is where `tui::run` returns and the terminal is restored, gated on the uid being root, on a write
  having landed, on the Result screen having been drawn and exited, and on the restoration having been confirmed.
  A terminal failure after a landed write reports the skipped refresh and keeps the exit code at 0.
- **The invocation is the one the boundary already uses for `gpgv` and `dpkg`.** The fixed absolute path
  `/usr/bin/apt-get` with the single argument `update`, a cleared environment carrying only `LC_ALL=C`,
  `DEBIAN_FRONTEND=noninteractive` and `PATH=/usr/sbin:/usr/bin:/sbin:/bin`, `/` as the working directory, standard
  input from `/dev/null`, no shell, no lookup through `PATH`, a 120-second limit over the child's process group so
  the limit reaches its descendants, one 64 KiB capture budget shared across both pipes, and output preserved on
  timeout and failure, with an unterminated final fragment printed rather than dropped and a report that cannot
  abort the run when the output stream fails.
  A fixed minimal `PATH` stays because the command is invoked by absolute path: `apt-get` itself spawns its own
  helpers (`dpkg`, `gpgv`), and an empty `PATH` would fail the refresh for a reason that has nothing to do with the
  boundary.
- **The bound ends the child's own process group and nothing wider.** The 120-second limit signals the group the
  child leads, and the leader is not reaped before that cleanup is decided, so a group ID is never signalled after
  its leader was reaped and the ID could name a reused process; a leader that exits while a descendant still
  holds a pipe still ends as a timeout after the bounded cleanup.
  A descendant that deliberately leaves that group is outside what the bound can end, and APT's own helpers remain
  the administrator's trust assumption Appendix B records.
- **The refresh is apt's own operation, not apt-scout's.** The refresh receives no apt-scout plan or
  caller-controlled arguments.
  It runs after the source writer returns and may update APT-managed state, contact every enabled repository
  and execute helpers or hooks configured by the administrator.
  Those operations are outside apt-scout's source writer and its S14 assertion (`docs/threat-model.md` section
  5, Appendix B).
  apt-scout invokes no shell and performs no `PATH` lookup for it; that says nothing about what APT's own
  helpers run.
- **Its output is foreign text on a root terminal.** The report names the command, its exit status and its output
  with every control character replaced, because `apt-get` quotes mirror hosts and an archive URI is written by
  whoever answered the mirror list.
- **A failed refresh leaves the exit code alone.** The write landed, so the run exits 0 and prints why the refresh
  failed; a non-zero code there would tell a wrapper that nothing was written, and re-running a landed write is the
  one wrong answer (`docs/threat-model.md` B7, `docs/spec/non-functional.md` NFR-4).
- **The plain root run that wrote keeps the suggestion only; a non-root run and `--restore` neither suggest nor
  refresh.** No flag turns the refresh on elsewhere.

## What this rules out

- A third key for the confirmation, or a chord: the frame's own bar names `Enter plan`, and a second name for the
  same step is what this change removes.
- Confirming on a `Repeat` key event instead of on a drained press: the loop already gates on a press, and the
  distinction does not exist on every terminal.
- Arming the dialog with the `Enter` that opened it and disabling it for a fixed time: a fixed delay is not proof
  of release, so it is a race in one direction and an annoyance in the other; the queue drain that arms the dialog
  is what the ruling takes, and the late repeat is the residual it leaves.
- Arming the dialog before its frame is drawn, or on a drain that reached its bound or failed: an `Enter` that
  arrived during the draw or sits in flood residue would otherwise confirm the plan.
- Waiting for a key-release event before rearming the dialog: crossterm 0.29 as configured here reports no key
  release, and the keyboard enhancement that would is not enabled on this path, so release evidence is not
  available here.
- Running the refresh inside `Driver::commit`, before the TUI has left the alternate screen.
- Resolving `apt-get` through `PATH`, invoking a shell, inheriting the environment, or reading the user's own
  `http_proxy` and `APT_CONFIG` settings: a root child takes the fixed set above and nothing the calling shell set.
- Letting a failed or timed-out refresh change the exit code, re-run the write or hide its own output.
- A `--no-update` flag: the ruling names one path for the refresh and nothing else, and a flag nobody asked for is
  one more thing the boundary has to reason about.

## What it costs

- **A repeat of a held `Enter` that arrives after the dialog was drawn and armed confirms the plan.** That is the
  residual the human accepted on 2026-12-21: a terminal that reports no key release gives the run no way to tell
  the repeat from a new press, the plan written is the plan the dialog printed and the writer validated, the
  bytes come from the plan builder, and the key carries no data (A10).
  `docs/threat-model.md` Appendix B records it.

TUI-6, TUI-7, TUI-9, TUI-10 and TUI-14 say `Enter` where they said `y`, and `GLOSSARY.md`'s zero-effort flow reads
`Enter` then `Enter`.
`docs/spec/apply.md` APPLY-15 gains the one exception to a rule that had none, and with it a spawn a root run now
performs after a write: the boundary record carries the invocation, the bound, the escaping and the exit code, and
the S14 assertion keeps measuring the write path alone because the refresh runs after the writer has returned.
`ROADMAP.md` D117 carries the delivery, and its code does not start until the Oracle ruling-change audit that task
records has returned.
