# Why the tree carries no new C or C++ dependency

The human ruled on 2026-12-13 that the implementation stays Rust: a dependency that brings a C or a C++
library, or a `cmake`/`cc` build step, does not enter the tree.
`docs/spec/non-functional.md` `NFR-1` carries the rule; this record is what it refuses, the one crate it
exempts, and what the exemption costs.

## What it refuses, and the evidence

[#181](https://github.com/tdslot/apt-scout/pull/181) proposed `ureq` 3.5.2 -> 3.6.0 and was closed on
2026-12-13.
Its lock diff added `aws-lc-rs` 1.20.0 and `aws-lc-sys` 0.48.0, and with them `cmake` 0.1.58,
`jobserver`, `pkg-config`, `dunce` and `getrandom` 0.4.

The mechanism is one feature line, read from the crates index on 2026-12-13: `ureq` 3.5.2 maps its
`rustls` feature to `rustls?/ring`, and 3.6.0 maps the same feature to `rustls?/aws-lc-rs`.
`rustls` 0.23.46's `aws-lc-rs` feature enables `aws_lc_rs`, which turns on `dep:aws-lc-rs` and
`aws-lc-rs/aws-lc-sys`; `aws-lc-sys` 0.48.0's build-dependencies are `cc`, `cmake`, `dunce` and
`pkg-config`, plus an optional `bindgen`, so it compiles AWS-LC's C sources for every target it is built
for.
`rustls`'s own `default` feature list names `aws_lc_rs`, so the C library arrives by default for any crate
that takes `rustls` with its defaults rather than naming `ring`.

Two things make that more than a size question.
The release is one static musl binary built through `cross` (`NFR-1`), so a C toolchain becomes a
property of the release path rather than of a developer's machine.
And `ring` 0.17.14 stays in the lock either way, so the tree would carry two crypto implementations and
two C build surfaces where it carries one.

## The exception the tree already carries

`ring` 0.17.14 is `rustls`'s provider today, and `Cargo.lock` records its build-dependency: `cc` 1.11.1,
with `getrandom` 0.2.17 beside it.
"Nothing but Rust" is therefore not true of this tree, and a rule that claimed it would have been wrong
on the day it was written.

The rule is the narrower one `NFR-1` states: no *new* C or C++ build surface, with `ring` as the single
named exception.
The exception is conditional on nothing better existing: it is removed when a pure-Rust `rustls`
provider replaces it and passes the verification the current one passes — the container cases `TEST-3`
requires, one of which fetches from the real Launchpad, which is where a TLS provider is exercised for
real.

## What it costs

Staying on the 3.5 line gives up what the provider switch in 3.6 was for: hybrid post-quantum key
exchange with Launchpad, which `rustls` 0.23 offers only through `aws-lc-rs`.
Connections stay classical until a pure-Rust provider ships.

The pin also keeps 3.6's own fixes out of the tree: a `ureq` advisory that only the 3.6 line answers
would have to be settled by revisiting this record or by patching, not by bumping a version.
That is the trade, and a revisit is a decision, not a dependency bump.

## The enforcement

Two things, and together they are the enforcement rather than a review habit:

- `deny.toml` `[bans] deny` names the C-backed crates, so `cargo deny check` fails a pull request that
  adds one.
  It already denies `openssl`, `openssl-sys` and `native-tls` for the same reason.
- The `ureq` requirement in `Cargo.toml` is pinned to the 3.5 line, so dependabot cannot propose 3.6.x:
  the version is outside the requirement before any reviewer sees the pull request.

The limit of that pair is worth stating, because a gate that looks total and is not is worse than a
narrow one: `cargo-deny` bans names, not "requires a C compiler", so a C-backed crate nobody has named
yet passes.
The list grows when a crate is discovered, and the pin is what keeps the one dependency that already
reached for `aws-lc-sys` from reaching it again.

**Spec**: `docs/spec/non-functional.md` `NFR-1`. **Aliases**: none.
