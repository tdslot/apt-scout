# Why the TUI reaches its writer through a no-argument `commit`

`docs/spec/tui.md` TUI-7 and TUI-10 have said since before D13 what the flow does: a confirmation dialog that
lists the files, the old URI and the new one, and the backup path, and an `Enter` that writes. `docs/spec/apply.md`
has said since D8 what the writer refuses. Neither says where the TUI stops and the writer begins, and that seam is
what this record decides — `ADR-0013` chose the dependency family, not the boundary.

## The rule it has to keep

`docs/threat-model.md` A10: a TUI keystroke is authorization only, and carries no data. That is easy to state and
easy to break, because the obvious implementation passes something: the chosen mirror's URI, or a set of indices, or
a plan the TUI assembled itself. Every one of those makes a key a data path, and then the rule survives only as long
as every future caller remembers it.

## What was decided

`src/tui.rs` defines the seam and `src/main.rs` implements it:

```rust
pub trait Driver {
    fn prepare(&mut self, chosen: &[usize]) -> Prepared;
    fn commit(&mut self) -> Committed;
    fn root(&self) -> bool;
    fn sudo_line(&self) -> String;
}
```

Three properties, each of which is the cheapest version of the rule it keeps:

- **`commit()` takes no arguments.** A key cannot supply bytes because there is no parameter to supply them
  through. The plan waits in the driver's own field, written once by `prepare` and read once by `commit`.
  The confirmation screen never calls `commit` as a non-root uid at all (`route` checks `root()` first), so the
  root check inside `commit` is belt-and-braces rather than the mechanism that keeps a key from writing.
- **`src/tui.rs` never names `apply`.** The module that handles keys cannot reach the writer even by mistake; the
  compiler would need `src/main.rs` to give it a path first.
- **The plan is built, validated and shown before the confirmation.** The dialog prints the plan's own lines, so
  what the user consents to is what exists on screen, not a promise about what will be built afterwards.

## What this rules out

- A `commit(&self, uri: &str)` or `commit(&self, chosen: &[usize])` signature, however convenient: it reopens the
  data path the trait exists to close.
- A TUI-side plan builder, even a thin one: two builders are two behaviours, and the second one is the one that
  will be wrong.
- Resolving a row from its display text. `escape::control_free` is not injective, so a lookup by string can tick
  one row and prepare another; `State::checked` holds indices and is the only thing the write path reads.
- Rebuilding the plan when something changes under the dialog. The dialog accepts no toggle, so nothing can
  change; what protects a stale plan elsewhere is the writer's own re-check, not a second build.

## What it costs

One trait, one implementation of just over a hundred lines, and a `route` function that had to be separated from
the event loop to be testable. In exchange the privileged surface of the whole TUI is one file that a reviewer can
  read in a sitting, and the rule is enforced by a signature rather than by review.