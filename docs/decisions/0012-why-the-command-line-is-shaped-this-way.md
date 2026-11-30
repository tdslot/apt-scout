# Why the command line is shaped this way

`docs/spec/cli.md` is mostly rules: which flag wins, what a run prints and what each exit code
means. Five of its decisions are reasons, and they are recorded here so the chapter can state the
rules alone.

## A flag is an override, never a step

There is one command and no subcommands. Every flag narrows or widens what that command does, and
none of them advances a workflow, because a tool whose job is "find the best mirror and use it"
should not ask the user to assemble the run out of stages. A copied command therefore means the
same run everywhere, and the line a non-root run prints spells the long forms so that copy is
unambiguous.

## A planned flag is rejected until it exists

`--refresh` is a usage error (exit 2) while it is unimplemented, rather than being accepted and
ignored. Accepting it would let a run report success for something it did not do, and a script that
passes it would keep working right up to the day the flag changed meaning. `--tui` was in the same
position until D13 gave it a meaning; it now runs the read-only TUI (`docs/spec/cli.md` `CLI-7`).

## The uid decides, not a flag

There is no `--write`, no `--dry-run` and no privilege switch: whether a run writes follows from
the uid it runs under. A flag would let the two disagree — `--write` as a user, or a write under
`sudo` with the flag forgotten — and the one thing this tool must never do is write somewhere the
user did not expect. That is why a non-root run prints the `sudo` line and exits 3 instead of
offering to continue.

## The confirmation is a safety rail, not a security control

The single prompt before a write exists so that a person sees the files, the old URI, the new one
and the backup path before anything changes. The guarantee that keeps a wrong write from happening
is the validated plan (apply.md) and the closed target enumeration, not the prompt: no answer to
the prompt can bypass the validation, and `--yes` removes the rail without removing the check.

## The plan never crosses a process boundary

Building the plan, validating it against the closed target enumeration and the current on-disk
digests, verifying the mirror's `InRelease`, and writing are one code path inside one process. The
plan is never a file and never an argument, so no step exists that a user types: there is nothing
to hand between stages, nothing to edit in between, and no way to ask the writer to execute a plan
it did not build.

**Spec**: `docs/spec/cli.md`, `CLI-3` (a planned flag is rejected), `CLI-7` (the read-only TUI that
  flag became), `CLI-21` (the confirmation) and `CLI-25` (one code path). **Aliases**: none.
