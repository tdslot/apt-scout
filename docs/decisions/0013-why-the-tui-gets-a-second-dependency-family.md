# Why the TUI gets a second dependency family

`docs/spec/tui.md` has named `ratatui` and `crossterm` since before D13, and `NFR-1` names them in
the release's own composition. This record is the decision that adds them, in the shape `ADR-0010`
used for the localization family: what enters, with which features, and what it costs.

## What enters, and why the features are cut

```toml
crossterm = { version = "0.29.0", default-features = false, features = ["events", "bracketed-paste"] }
ratatui = { version = "0.30.2", default-features = false, features = ["crossterm", "layout-cache"] }
```

`events` is keyboard input and `bracketed-paste` is what keeps a pasted URL from arriving as key
presses — TUI-6's `Insert` dialog accepts a URL, so without it a paste could trigger `r` (re-probe)
or `?` (help). `crossterm` selects ratatui's backend and `layout-cache` keeps a frame's layout cost
from being paid again on every redraw.

The defaults are cut for named reasons rather than size alone: `all-widgets` adds only the calendar
widget, which no requirement uses; `macros` adds `line!`/`text!`, which are a writing style rather
than a capability; `underline-color` selects a colour nothing in `output.md` sets; `windows` is a
platform `PLAT-1` excludes; `derive-more` is an internal convenience of `crossterm`'s own code.

## What it costs, measured

Measured on 2026-11-29 in a scratch crate with these two lines and no other dependency:

- this crate's `Cargo.lock` goes from 37 package entries to 122, so 85 entries enter and 83 of those
  names are new (`syn` and `windows-sys` appear twice);
- in a scratch crate holding only the two dependencies, the lock holds 90 packages with the features cut
  here and 179 with the crates' defaults, which is what the cut is measured against; that pair is a
  comparison of feature sets, not a count of this crate's lock;
- `cargo deny check` reports `advisories ok, bans ok, licenses ok, sources ok` against `deny.toml`
  as it stands: no licence has to be added to the allow-list, and `deny.toml` does not change;
- a release build of the scratch crate with the two dependencies and nothing else is 303 KB.

The licences are MIT, Apache-2.0, the MIT-or-Apache disjunction, `Apache-2.0 WITH LLVM-exception`,
`Zlib` and `(MIT OR Apache-2.0) AND Unicode-3.0` for `unicode-ident`, which reaches the build graph
through `ratatui` -> `instability` -> `darling` -> `proc-macro2` (`cargo tree -i unicode-ident`).
`deny.toml` already carried `Unicode-3.0` before this change, so the allow-list is unchanged rather than
extended: that is what `cargo deny check` reporting `licenses ok` here measures.

## What does not change

The binary stays one static musl build with no async runtime (`NFR-1`), the TUI is opt-in behind
`--tui`, and nothing in this family reaches the writer: the TUI draws what ranking produced and
writes nothing until TUI-10 hands a confirmed plan to the same writer the default run uses.

**Spec**: `docs/spec/tui.md` (TUI-1 to TUI-11), `docs/spec/non-functional.md` `NFR-1` (the release
  composition) and `docs/spec/cli.md` `CLI-7`. **Aliases**: none.