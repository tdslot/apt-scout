# Why the TLS provider is `aws-lc-rs` and carries a C build step

`NFR-1` asks for one static musl binary and no OpenSSL. It did not name the provider that supplies the
cryptography, because no change had ever forced the choice: until `ureq` 3.6 this tree carried no `aws-lc-rs` at
all, so `rustls` used its `ring` provider, and `ring` builds from Rust alone. `ureq` 3.6 selects `aws-lc-rs`
instead, and that provider builds C through `cmake`. This record makes the trade explicit: one C build step
enters the tree, deliberately and bounded, in exchange for a key exchange the project otherwise cannot offer.

## What was decided

`Cargo.toml` requires `ureq = "3.6"` with its `rustls` feature, which selects `rustls`'s `aws-lc-rs` provider
and, through it, `aws-lc-sys` and its `cmake`-driven build. `aws-lc-sys` is the one crate in the tree allowed a
C build step, `NFR-1` refuses a second one, and `deny.toml` does not change: the three bans it carries stand.

## The forces

- `rustls` ships two providers, `ring` and `aws-lc-rs`, and only the second reaches ML-KEM: `ring` 0.17.14
  carries no ML-KEM code at all. There is no third shipped option, and a hand-written provider is not one.
- The `aws-lc-rs` provider's default key exchange list is `X25519MLKEM768`, `SECP384R1`, `X25519`, `SECP256R1`
  (`rustls` 0.23.49, `src/crypto/aws_lc_rs/mod.rs`): the hybrid group is first, with a classical group behind it.
- No feature has to be turned on for that. `prefer-post-quantum` is obsolete in 0.23 and changes nothing, and
  `ureq` enables only `aws-lc-rs`, `logging`, `std` and `tls12` on `rustls`.
- So every run offers the hybrid group first, without a line of our code, and a server that does not know it can
  still answer with `X25519`. That is the whole buy.

## What it buys today: nothing measurable against the Ubuntu CDN

The infrastructure `apt-scout` actually talks to does not offer the group today. Measured on 2026-12-13 with
`openssl s_client`, which is not our client but offers the group names ours does:

- `cloudflare.com:443 -tls1_3 -groups X25519MLKEM768` answers `Negotiated TLS1.3 group: X25519MLKEM768`.
- `archive.ubuntu.com:443 -tls1_3 -groups X25519MLKEM768:X25519` answers `Peer Temp Key: X25519, 253 bits`:
  the server takes the classical group while the client offers both.
- `archive.ubuntu.com:443 -tls1_3 -groups X25519MLKEM768` alone answers `tls alert handshake failure`, alert 40:
  with nothing else offered, the group is refused rather than ignored.
- `launchpad.net:443` and `security.ubuntu.com:443` refuse the group the same way.

Read plainly: a run against Ubuntu gets the same `X25519` handshake it got before this change, so post-quantum
key exchange protects nothing here and now. What it is, is readiness — on the day the CDN enables the group the
client uses it with no change of ours — and it is dormant until that day. Reading `NFR-1` as a present-day
protection is the misreading this section exists to stop.

The second half of the buy is unattested: no test in this repository observes which group *our* handshake
negotiates. The measurements above are `openssl`'s. `D102` is that gap as a ledger item.

## The cost, stated as a cost

- `cmake` and a C toolchain on every developer machine and in the release path. `cross`'s musl container already
  carries `cmake`, so `musl-build` and the release workflow did not have to change: a green `musl-build` job on a
  head that already carried `aws-lc-sys` is the evidence, not a reading of the image.
  What that sentence leaves unsaid is what the container is now: its `cmake` and C toolchain compile a component of
  the release artefact, so the image is part of what produces the shipped binary. Neither workflow names that
  image at all: `taiki-e/install-action@v2` installs `cross` from a floating major tag and `cross` selects its own
  container, so neither the image nor a digest of it is pinned in this repository. Read it that way: a container
  change is now a build-input change, in the same class as a `Cargo.lock` edit, and it appears in no diff here.
- Eight package entries enter `Cargo.lock`, 122 to 130: `aws-lc-rs`, `aws-lc-sys`, `cmake`, `dunce`,
  `jobserver`, `pkg-config`, `r-efi`, and a second `getrandom` (`0.4.4` beside `0.2.17`). `rustls` itself moves
  0.23.46 to 0.23.49 in the same `cargo update`, a patch bump inside the minor `ureq 3.6` requires.
- `ring` 0.17.14 stays in `Cargo.lock` as `rustls-webpki`'s alternative provider, so the lock carries two
  cryptography crates and `cargo deny check` still vets both. The build graph resolves only `aws-lc-rs`
  (`cargo tree -i ring --locked` prints no tree, only cargo's "nothing to print" warning), so one of them is
  in the binary.
- A larger static binary. No number is claimed here, because none was measured.
- AWS-LC is a fork of BoringSSL, which is itself a fork of OpenSSL, and `aws-lc-sys` declares a long licence
  expression. `deny.toml` needed no new entry: every disjunction in that expression is satisfied by
  `Apache-2.0` or `ISC`, and both are already allowed. Its OpenSSL-derived files carry `Apache-2.0` with the
  OpenSSL and SSLeay copyright lines, not the OpenSSL licence.

## What stays refused

`openssl`, `openssl-sys` and `native-tls` — the three names `deny.toml` bans. AWS-LC being OpenSSL-derived does
not weaken that: the ban is on the OpenSSL library and its bindings, and neither enters the tree, so `NFR-1`'s
`MUST NOT link OpenSSL` still means exactly what it said.

## What bounds the C surface

The C step is the provider's and nobody else's. `NFR-1` refuses a new C or C++ build surface, and
`scripts/check-c-surface.sh` is the check: exit 0 means `aws-lc-sys` is the only crate carrying a C build step
and `cmake` is reachable only through it. The residue that check cannot see is a `build.rs` shelling out to `$CC`
or needing `bindgen`; review refuses it, and a fresh C dependency also changes `Cargo.lock`, which is the gate
that does catch it.

A CVE in that C may not appear in RustSec as a crate advisory at all, so watching `aws-lc-sys` and AWS-LC's own
advisories on every `Cargo.lock` change and on a regular cadence, and deciding a bump — or a pin away from the
crate — before the next release, is a standing obligation recorded as `ROADMAP.md` D103.

The threat model carries the ruling this trade needs: `docs/threat-model.md` B9 accepts this surface as a
build-time anchor of the root binary, names the controls that bound it and the residues they leave.

## What would reopen this

- A pure-Rust provider implementing ML-KEM: `ring` gaining it, or a third provider entering `rustls`. The C step
  would then buy nothing and should leave.
- The Ubuntu CDN enabling the group and our client failing to use it. The client needs no change for that, so the
  outcome would be a defect against this record, not a task; measure first, then reopen.
- A `cmake`-free `aws-lc-sys` build — prebuilt artefacts, or one driven by `cc` — that keeps the same provider.
  The provider decision stands and only the toolchain cost falls.
