# Delivery Roadmap

This file is the execution ledger for `SPEC.md`.
  `SPEC.md` defines behavior; this file defines work order and records delivery evidence.
  Keep entries current after each merged PR.
  Do not duplicate detailed design from the spec here.

The gates, verdicts and logs behind each task live in `docs/history/`, one file per milestone,
linked from the task that earned them.

## Working cycle

For each task, in order:

1. Read `AGENTS.md`, this roadmap, and the referenced `SPEC.md` sections.
   Confirm the target branch is current and the worktree is clean.
2. Before behavior changes, update `SPEC.md` if the required behavior is missing or incorrect.
   Split the task into bounded acceptance criteria and tests here.
3. Implement one coherent task on one feature branch.
   Parallel agents are allowed only for independent work in isolated branches/worktrees; never allow concurrent
   writers to the same files or shared worktree.
4. Run focused tests while changing code, then all required local checks, including `scripts/docker-test.sh` for
   Rust/build changes.
   Open a PR to `develop`.
5. Run an independent reviewer on the exact PR diff, fix or explicitly answer findings, wait for all required CI
   checks, then merge.
   Never push directly to `develop` or `main`.
6. Immediately record merged PR, verification, and next task in this file; start the next unblocked task without
   waiting for another prompt.
7. At each milestone boundary, run an Oracle audit against the original goal, `SPEC.md`, delivered code, tests, and
   known real-system behavior.
   Oracle may propose missing requirements; add accepted requirements to `SPEC.md`, then update this roadmap before
   implementation resumes.

Use task states `DONE`, `READY`, `BLOCKED`, `PENDING`, and the ones the scope rulings and the
  folded items added: `DEFERRED by Dn` when a ruling moves a task out of v1, `CLOSED by Dn, not planned`
  when it is dropped, `IN PROGRESS` once work on a task has started and its first pass is on a branch, and
  `FOLDED INTO Dn` when a task became part of another and its remaining work is that task's.
  A box is `[x]` when no further work is expected —
  landed or closed — and `[ ]` when work remains, a deferral included.
  `DONE` requires merged PR and passing verification.
  Keep task records concise and link them to `SPEC.md` sections.
  A task discovered during implementation becomes a new roadmap entry before it is forgotten.

## Goal

Deliver a safe Ubuntu-family CLI that discovers and ranks mirrors, lets the user inspect the result in a TUI, and
  safely applies/restores apt source changes. v1 prints **English only** (D79); the localization chapters
  stay the post-v1 design.
  The TUI must be runnable on the user's laptop for visual inspection; Ubuntu runtime behavior must be exercised
  locally in Docker emulation.

## Milestone 1 — Read-only discovery and ranking

**Status: IMPLEMENTED; OPEN FINDINGS TRACKED BELOW, NONE OF THEM A WRITE GATE** — what M1 delivered is the read-only
  product: Ubuntu-family/codename/architecture detection, Launchpad and `mirrors.ubuntu.com` discovery, URL and DNS
  hygiene, optional country/AS with Team Cymru ranking, `-updates`/`-security` freshness, the parallel probe and the
  ranker, and the read-only CLI (`--list`, `--any`, `--country`, `--no-geo`, `--top`, `--https-only`, `--verbose`,
  `--no-color` and, since PR #63, `--version`), merged through PRs #13–#16, D6a in PR #18 and D6b in PR #19.
  Its audit produced **D6a–D6c, D6e and D6f** — five task ids, no sixth — and those are closed: D6c's two P1s by
  D6f
  in PR #29, the boundary itself by D6e in PR #28.
  The findings still open under this milestone are ledger items with owners, not a block on any write: D22, D29 and
  D46.
  **The write path does not wait on D6e and has not since PR #43:** D6e is `DONE` with PR #28, the writer merged as
  D9b (PR #36) and reached the CLI as D11a (PR #43), the restore engine followed as D10a/D10b (PR #59) and its flag as
  D11b (PR #62), and the follow-ups the record left open closed with D25 (PR #43) and D49 (PR #64).
  D6f merged as PR #29.

- [x] D1.
  Detect Ubuntu family, release codename, and supported architecture. [SPEC: docs/spec/platform.md,
  docs/spec/pipeline.md 1]
- [x] D2.
  Parse and validate Launchpad mirror candidates, with `mirrors.ubuntu.com` fallback. [SPEC: docs/spec/pipeline.md
  3–4]
- [x] D3. Probe mirrors, measure freshness/speed, rank, and expose read-only CLI. [SPEC: docs/spec/pipeline.md 6–9]
- [x] D4.
  Detect country/AS optionally; support `--no-geo`; add bounded, validated Team Cymru AS lookups and AS tie-break.
  [SPEC: docs/spec/pipeline.md steps 2 and 5]
- [x] D5. Add local Docker runtime coverage and CI checks. [SPEC: docs/spec/testing.md]
- [x] D6.
  Formal Oracle audit completed.
  Accepted requirements recorded in SPEC and tasks D6a–D6c. [SPEC: docs/spec/pipeline.md preflight,
  docs/spec/pipeline.md 9, docs/spec/non-functional.md security note, docs/spec/apply.md testing]
- [x] D6a.
  Reorder preflight so invalid/unknown `--country` and unsupported architecture fail before geo, HTTP, or DNS; Docker
  regression proves both cases are rejected without network attempts.
  Merged PR #18.
- [x] D6b.
  Show mirror AS and same/different/unknown status in CLI output; tests cover status mapping and scheme/port handling.
  Merged PR #19.
- [x] D6c.
  Fail-closed `InRelease` verification with fixed `/usr/bin/gpgv` and the Ubuntu archive keyring;
  `verified`/`invalid`/`unavailable` are shown without blocking read-only ranking, the `.deb` depends on `gpgv` and
  `ubuntu-keyring`, and README, AGENTS, SPEC, and the Docker suite document the boundary.
  Merged PR #25 as `665f1ed` (reviewed head `0207555`); on that head fmt, Clippy `-D warnings`, `cargo test --locked`
  (110 passed), `cargo deny check`, and Docker 19/19 (Ubuntu 20.04–26.04 offline and live, the missing-`gpgv` case,
  and the earlier negative cases) exited 0 and CI `changes`, `pr-title`, `docs-and-conventions`, `check`, `deny`, and
  `musl-build` were SUCCESS.
  The code review returned `CHANGES REQUESTED` and the security audit returned `FAIL` with open P1 findings, and the
  human authorized that merge directly instead of through the loop's merge condition; those P1 findings stay open in
  D6f. [SPEC: docs/spec/non-functional.md security note, docs/spec/apply.md]
- [x] **D6e — DONE.** Oracle threat-model/design audit plus independent security review of the privilege boundary,
  approving the boundary and its acceptance tests before any privileged implementation, and ruling on self-reexec. —
  [evidence](docs/history/m1.md#d6e)
- [x] **D6f — DONE.** Fix the open D6c findings before any privileged write. — [evidence](docs/history/m1.md#d6f)


Merged PRs: #13, #14, #15, #16, D6a PR #18, D6b PR #19, D7 PR #21, D8 PR #23, D6c PR #25 (merge commit `665f1ed`),
  and D6f PR #29 (merge commit `8bbfa72`).
  D6a evidence: 79 unit tests and Docker 17/17; D6b evidence: 80 unit tests, fmt, Clippy `-D warnings`,
  `cargo deny check`, Docker 17/17; D7 evidence: 92 unit tests and Docker 18/18.
  D8 evidence: 97 unit tests, fmt, Clippy `-D warnings`, `cargo deny check`, Docker 18/18; PR #23 required CI and
  final review passed.
  D6c evidence on reviewed head `0207555`: 110 unit tests, fmt, Clippy `-D warnings`, `cargo deny check`, Docker
  19/19, and all six required checks SUCCESS, but the code review returned `CHANGES REQUESTED` and the security audit
  `FAIL` with open P1 findings, so that merge rests on human authorization rather than a clean verdict, and D6f
  carries the findings.
  PR #26 is a delivery-team chore and is not counted here.
  Oracle audit run 2026-11-12; see D6a–D6c, D6e and D6f.

## Milestone 2 — Apt source discovery, apply, backup, restore

**Status: COMPLETE ON THE EVIDENCE, WITH D54-D56 AND D24 OPEN** — the D12 audit found Milestone 2 feature-complete
  with its controls enforced in code (thirteen inventory rows: twelve with a control that refuses and a test that
  would fail if the control were removed, the thirteenth — the write path's isolation — proved by a source scan
  whose
  blind spot is D54), and filed three evidence-quality gaps and one documentation debt rather than closing over them.
  D6a/D6b, D7, and D8 are complete; D6c signature verification merged as PR #25 and its P1 findings were closed by D6f
  in PR #29, so D6e's privilege boundary stands and the security-acceptance gate is what the write tasks must satisfy.
  D9a (pure core), D9b (the writer) and D9c (the harness and the S-matrix subset it owns) are done, so the writer is
  exercised end to end in disposable containers.
  D9d closed the D9 record, D11a merged as PR #43 and made the writer reachable from the CLI, and D25 closed in that
  same PR before the wiring landed.
  What is left of the CLI is D11b's `--restore`; D10a and D10b build the restore it wires and are done (D10 was split
  on 2026-11-13 because the engine alone and the reader alone are each one PR).
  Above that, the surface a person actually touches is delivered and recorded here: D42's progress line and colour (PR
  #51), D44's `-v` threshold (PR #53), D47's `README.md` as the one user document (PR #58) and D48's `.deb` builder
  (PR #56) are `DONE` as of 2026-11-14, alongside D37's single report (PR #47), D38's short aliases (PR #49) and D43's
  `--any` with its one widening (PR #52).
  Two follow-ups the human found by testing the installed `.deb` are `DONE` in PR #63 (`7e36cc2`): D51's `--version`
  and `-V`, which was an unknown option, and D52's `sudo apt update` hint, which a root run printed without the
  privilege the reader no longer has.
  So the open work here is the two `.deb` builders D48 leaves in step by hand — no task owns changing the release
  path, because `.github/**` is closed to every delivery agent — the test rule D53 carries into the next test written
  or reviewed, and the `READY` and `PENDING` items this file already carried.
  D49, the other deferred finding, is `DONE` in PR #64 (`fa2a955`): `Plan::validate` now refuses a removal outside a
  restore plan.
  D50, the one PR #60's security read deferred, closed in the docs pass that wrote this line: the record's evidence
  commands assert their own output and its citations name their definitions.

- [x] D7.
  Read-only apt source inventory and legacy/deb822 parsers; print eligible/skipped URIs and stop before probes if no
  eligible source exists.
  No apt writes.
  Tests cover comments/options, malformed/duplicate/missing fields, disabled/security stanzas, current mirrors,
  Pop!_OS mixed security suites, invalid URI ports/userinfo, root/file/directory symlinks, non-UTF8 files,
  third-party-only sources, and Docker CLI output.
  Merged PR #21.
- [x] D8.
  Pure, byte-preserving rewrite plan for legacy/deb822 URI tokens; returns transformed contents and staged Pop!_OS
  security file without filesystem IO.
  Tests cover CRLF/comments/options, multi-URI/disabled/security stanzas, Pop split, round trips, and invalid selected
  URLs.
  Merged PR #23.
- [x] **D9a — DONE.** Pure core of the writer: `src/digest.rs`, `src/plan.rs`, `src/manifest.rs` — closed target
  enumeration, plan and manifest types, whole-plan validation, and the validating manifest parser.
  Unit tests only; nothing in the runtime calls it yet. — [evidence](docs/history/m2.md#d9a)
- [x] **D9b — DONE.** The writer in `src/apply.rs`: root check, state capture and disk binding, freshness gate,
  ownership gate, target validation, backup phase with manifest, and the atomic write path that preserves mode and
  owner. — [evidence](docs/history/m2.md#d9b)
- [x] **D9c — DONE.** The write harness, compiled out of every default and release build, plus the container matrix
  for S5/S6/S7/S8/S9/S11/S15/S16/S17 in disposable Ubuntu images with a container-local `/etc/apt`. —
  [evidence](docs/history/m2.md#d9c)
- [x] **D26 — DONE (#92), a human `chore:` PR.** Nothing compiled `src/harness.rs` in CI: the module is gated on
  `apt_scout_write_harness`, no workflow passed that cfg, and the only compiler that saw the file was
  `scripts/docker-test.sh`, which never runs in CI.
  The `check` job — already a required status — now runs clippy a second time with
  `RUSTFLAGS=--cfg apt_scout_write_harness`.
  Measured, not assumed: with a deliberate syntax error appended to `src/harness.rs`, plain clippy reports **0**
  errors and the cfg pass reports **3**, and with the file restored both are clean. docs/spec/testing.md states the
  pass, so the reason survives the commit message. [SPEC: docs/spec/testing.md]
- [x] **D27 — DONE.** `scripts/docker-test.sh` piped an unpinned remote script into a shell inside a container with
  the checkout mounted read-write; it now fetches the published `rustup-init`, verifies it against the `.sha256`, and
  runs that; the toolchain version stays whatever `rust-toolchain.toml` names. — [evidence](docs/history/m2.md#d27)
- [x] **D9d — DONE.** The D9 closeout: the writer's glossary terms, the ledger entry that was missing, and the record
  corrected where D9a/D9b/D9c had made it stale. [SPEC: docs/spec/apply.md] — [evidence](docs/history/m2.md#d9d)
- [ ] **D22 — PENDING, not on the critical path.** Split the Docker suite into a deterministic offline part that CI
  runs and a live part that stays local. — [evidence](docs/history/m2.md#d22)
- [x] **D23 — DONE.** Root `AGENTS.md` described `src/` as it was before D9a, which added `digest.rs`, `plan.rs` and
  `manifest.rs` while the root Project list named none of them. — [evidence](docs/history/m2.md#d23)
- [x] **D24 — DONE (#67), a human `chore:` PR; no delivery agent may do it.** The root `AGENTS.md` Project list is
  behind the tree in seven ways, all closed to every delivery agent: it still carries no `src/apply.rs` bullet and
  still says "Apply/source rewriting is not implemented yet", which D9b falsifies (the writer, its backup and the
  manifest path exist); and D9c added `src/harness.rs`, `build.rs` and a `scripts/docker-test.sh` that now does more
  than "container tests", none of which that list describes; and D43 added `-a`/`--any` with the one automatic
  widening, neither of which the `src/main.rs` bullet's flag list names; and `AGENTS.md:120`'s Tracking bullet still
  says "Testing: unit tests on fixtures; integration tests in Docker", which PR #63 falsifies by adding `tests/cli.rs`
  — a cargo integration test target that `cargo test` runs on the developer's machine, reading no fixture and needing
  no container. — [evidence](docs/history/m2.md#d24)
- [x] **D25 — DONE.** The write proof was forgeable from inside the process, so `docs/threat-model.md` 3.10 and
  Appendix A item 4 did not hold and S15's claim that the value cannot be constructed without the verification pass
  was false. — [evidence](docs/history/m2.md#d25)
- [x] **D28 — CLOSED by D81, not planned.** `--refresh` is in the `docs/spec/cli.md`
  flag table and there is no cache behind it, so the flag has nothing to refresh and is not parsed: a run given it
  fails as an unknown option with exit 2 (`rg -n -- '"--refresh"' src/` prints nothing), while docs/spec/pipeline.md
  step 2.3 describes a `~/.cache/apt-scout/mirrors.json` disk cache valid for 24 h, `Errors and self-healing` names
  its missing, empty and corrupt cases, and `Non-functional` lists the geo/mirror cache as planned work that no
  roadmap task owns. — [evidence](docs/history/m2.md#d28)
- [ ] **D29 — PENDING; start after D11b, which adds its restore cases to the same script.** A live-network container
  case lets a third-party mirror gate a merge. — [evidence](docs/history/m2.md#d29)
- [x] **D10a — DONE.** Make the writer able to express a restore's write set, so that `--restore` has a plan to hand
  it and one writer still writes. — [evidence](docs/history/m2.md#d10a)
- [x] **D10b — DONE.** The restore engine, no CLI: `src/restore.rs` builds a `Plan` from the newest backup alone, and
  `apply::apply(&plan, None, now)` is the writer it hands it to, so the writer keeps one entry point and no new one is
  added for restore. — [evidence](docs/history/m2.md#d10b)
- [x] **D11a — DONE.** The CLI write path: a root run builds the plan from the run's own inventory and rewrite output,
  prints it, asks one confirmation unless `--yes`, then calls `apply()` and prints the backup id and the files
  written; a non-root run prints the recommendation and the `sudo apt-scout …` line and exits 3; `--list` prints the
  table and the planned change and never writes; refusals exit 1. — [evidence](docs/history/m2.md#d11a)
- [x] **D11b — DONE.** The other half of the CLI: `--restore` parses and behaves by uid — a non-root run prints only
  `sudo apt-scout --restore`, exits 3 and opens no backup, a root run restores the newest backup after one
  confirmation (`--yes` skips it) — plus the container case that restores into an isolated `/etc/apt` and compares
  bytes, mode and owner (S4, S10, S11's manifest half). — [evidence](docs/history/m2.md#d11b)
- [x] **D35 — DONE.** A mirror a previous run wrote must survive a country change; ruled by the human 2026-11-13,
  found in a container. — [evidence](docs/history/m2.md#d35)
- [ ] **D36 — PENDING; ruled by the human 2026-11-13, not a dependency of D35.** When every mirror list fails but the
  network works, the canonical archive should still be a candidate, so a run does not end with nothing to do because a
  list is down.
  It is not today: `load_candidates` returns exit 1 "no mirror list is available" (`src/main.rs:1645`) before any
  probe, and the `archive.ubuntu.com` fetch in Pipeline 6 is the freshness reference, not a candidate.
  The task: add `http://archive.ubuntu.com/ubuntu/` as a last list source with a warning and a source name in the
  output, ranked and verified like any other candidate; it then either plans an empty change and exits 0 (already on
  the canonical archive) or writes it.
  Needs its own `SPEC.md` delta in Pipeline 3–4 and the exit-code section, plus the container case where both lists
  are blocked but the archive answers. [SPEC: docs/spec/pipeline.md 3–4, docs/spec/cli.md]
- [x] **D37 — DONE; the id was assigned when the merge was recorded, not before it.** A run prints one structured
  report instead of a table plus loose lines: a header, `Sources`, `Ranked — <n> of <m> usable, <k> rejected`,
  `Recommendation`, `Planned change`, and a `Rejected` section whose entries are grouped by the reason they were
  rejected (`src/main.rs:627`, `:873`, `:988`, `:1352`, `:1381`). — [evidence](docs/history/m2.md#d37)
- [x] **D38 — DONE; the id was assigned when the merge was recorded, not before it.** A short form for every flag that
  exists — `-c`, `-l`, `-y`, `-t`, `-n`, `-s`, `-v` and `-h` — with `-a`, `-r` and `-R` reserved for `--any`,
  `--restore` and `--refresh` and rejected until those flags exist; no bundling, so `-lyc NO` stays an unknown option
  (`src/main.rs:2068`); and the line a non-root run prints still spells the long forms, so a copied command is
  unambiguous. — [evidence](docs/history/m2.md#d38)
- [x] **D39 — DONE (#96), docs-only; found by PR #47's review.** The exit-code tables did not cover a case the program
  already has. docs/spec/non-functional.md's list and `--help`'s `EXIT CODES` block (`src/main.rs:237–239`) both
  defined 4 as unsupported distro or architecture, while `src/main.rs:2188–2194` exits 4 for a second, unrelated case:
  when the reference `-updates` `InRelease` answers 404 and the release has moved to `old-releases.ubuntu.com`, the
  run exits 4 with a message naming the codename. — [evidence](docs/history/m2.md#d39)
- [x] **D40 — DONE.** The dot-segment refusal recognises one encoding layer while `%252e` and `...` are ordinary
  segment names; ruled as a ruling, not a defect, and the entry says why keeping the check at one layer is not a hole.
  — [evidence](docs/history/m2.md#d40)
- [x] **D41 — DONE (#94).** The report shape lived in `--help` and in code comments, not in the contract.
  docs/spec/output.md now states the two facts a reader of the table needs and the code already had: the trailing
  `notes` cell carries exactly `redir:<host>`, cut to 16 columns and ending in `~` when it did not fit
  (`REDIR_HOST_MAX`, `CUT_MARKER` in `src/main.rs`), and nothing else — the `-security` lag moved to `Detail`; and a
  column that would be empty is dropped, the AS column when no shown row has AS data and the `notes` column when no
  shown row has a note.
  The old row text named `sec:<n>m` as cell content; that is no longer true of the product —
  `rg -n "sec:" src/main.rs` finds only the comment recording why it left — so the row records what the code does, not
  what it did.
- [x] **D60 — DONE (#TBD).** An independent documentation-versus-product audit and its fixes: a reviewer given
  *documentation must match the product 100%* tried to falsify every claim in `README.md`, the man page, `--help` and
  the user-facing `SPEC.md`. — [evidence](docs/history/m2.md#d60)
- [x] **D61 — DONE (#TBD).** The three product-text defects the D60 audit found, fixed in the product rather than
  documented around, starting with a closing line that printed `changed wrote <path>`. —
  [evidence](docs/history/m2.md#d61)
- [x] **D62 — DONE (#TBD).** The second documentation-versus-product audit: 6 mismatches, 5 documents and 1 product,
  after re-checking all 13 of D60 and finding them held. — [evidence](docs/history/m2.md#d62)
- [x] **D63 — DONE (#TBD).** The `Rejected` block prints a count per class, because three documents and `SPEC.md` said
  it did and the code did not. — [evidence](docs/history/m2.md#d63)


- [x] **D42 — DONE; the human's presentation request of 2026-11-13, from trying the tool.** Three changes, one PR: a
  transient progress line so a root run does not look hung, colour in the report, and three lines deleted.
  docs/spec/output.md is the contract and `docs/threat-model.md` Appendix A item 14 records the environment read; no
  ruling and no S1–S17 assertion moves, so no Gate 1 is owed. — [evidence](docs/history/m2.md#d42)
- [x] **D43 — DONE; ruled by the human 2026-11-13, and it is the last thing he asked for before this entry.** `--any`
  (`-a`) plus the automatic widening a run does when his own country has nothing usable, so a home country whose
  nearest mirror is down or incomplete costs him no fiddling. — [evidence](docs/history/m2.md#d43)
- [x] **D44 — DONE; the human's presentation ruling of 2026-11-13, from trying the tool, and it is one PR.** The
  default report shows only what a person deciding needs; every other fact moves behind `-v`/`--verbose`. —
  [evidence](docs/history/m2.md#d44)
- [x] **D47 — DONE, docs-only; merged after #56 and #57 and superseded their `README.md` hunks.** `README.md` becomes
  the one complete user document — what it is, requirements, install (the `.deb`, the tarball, from source), quick
  start, how a run works, what the output means, options, modes and exit codes, backups with the hand-restore path,
  network and privacy, troubleshooting, a documentation index and the licence — and it points at `SPEC.md` instead of
  restating it. — [evidence](docs/history/m2.md#d47)
- [x] **D48 — DONE; the id was assigned when the merge was recorded, not before it.** `scripts/build-deb.sh` builds
  the installable package from the static binary with no `cargo-deb` on the machine — which matters on macOS, where
  there is no `dpkg-deb` either, so the script falls back to an `ubuntu:24.04` container for the build. —
  [evidence](docs/history/m2.md#d48)
- [x] **D49 — DONE.** (P2 from PR #59's security read, deliberately deferred rather than fixed there.) **Every
  `src/plan.rs` line number in this bullet and the acceptance one is the file at `7e36cc2`, the head the task was
  written against; the fix inserts its own arm above these, so those numbers do not name the branch's file.**
  `Effect::Remove` is not bound to `Authority::Restore`. — [evidence](docs/history/m2.md#d49)
- [x] **D50 — DONE (P3s from PR #59's and PR #60's security reads, deferred from those PRs rather than fixed in
  them).** The record's evidence does not check itself. — [evidence](docs/history/m2.md#d50)
- [x] **D51 — DONE.** `apt-scout --version` was an unknown option: the installed `.deb` answered
  `error: unknown option '--version'; try --help` and exited 2, so a person with the package installed could not say
  which version they had without `dpkg -l`, and the bug report template at `.github/ISSUE_TEMPLATE/bug_report.yml:15`
  already asks them for that output.
  **The human found it while testing the installed package**, in the same demo that produced the `--help` check. —
  [evidence](docs/history/m2.md#d51)
- [x] **D52 — DONE.** The last line a write prints named a command the reader cannot run:
  `Next: run 'apt update' to refresh the package lists.` is printed by a root run started as `sudo apt-scout …`, and
  that process has exited by the time the line is read, so the person is back in their own unprivileged shell where
  `apt update` fails with permission denied. — [evidence](docs/history/m2.md#d52)
- [x] **D53 — DONE.** The rule is `TEST-1`: an assertion compares a value with an expectation that does not
  derive from the same expression, and a changed test is shown to fail. What was missing was enforcement, and
  the reviewer now demands the mutation named — [evidence](docs/history/m2.md#d53)
- [x] **D89 — DONE.** `escape::control_free` rewrites every control character on the four paths B7 names
  (`docs/threat-model.md:418`) and on the sites the audit found beyond them, and covers every Unicode `Cc`
  character, not ASCII alone. Tests pin the helper, the four paths and the sites D91 added; six other call sites are
  escaped and unpinned, which is **D92**. The escaping case proves it end to end: a served list whose URL carries
  `ESC` reaches the rejection note as text, with zero raw control bytes in the output. Merged as #121 (`e55a426`)
  and #125 (`8815f72`). — [evidence](docs/history/backlog.md#d89)
- [x] **D90 — DONE.** The seam is a second `#[cfg(apt_scout_write_harness)]` case, `__write-harness escaped-list`:
  it serves a Launchpad page from a constant compiled into the binary, runs the real `load_candidates` against
  it and prints what the run says. No environment read and no path, which is the harness doctrine already in
  `src/harness.rs` and S16 of the record, so no fourth environment read was needed. Case 17 of
  `scripts/docker-test.sh` runs it in `ubuntu:24.04` offline and fails on a raw control byte or on the
  character being absent; two mutations were run to prove both halves. `TEST-10` states it. Merged as #125 (`8815f72`).
  — [evidence](docs/history/backlog.md#d90)
- [x] **D91 — DONE.** Five tests pin the four sites the reviewer named on #121: the geolocation note, the
  fallback list warning, the `error:` line, and every sources-section row that interpolates a path, a host or a
  reason. The sixth row kind, an empty inventory, interpolates nothing and so carries nothing to pin. Three builders
  were extracted (`geolocation_note`, `fallback_warning`, `error_line`) so each prints through a
  function a test can call. `TEST-9` states the rule that keeps it: the count of `escape::control_free` sites
  is asserted by a test, so a new site fails the suite until it is covered. Nine mutations were run, each failing the
  suite, including the count-preserving one the review used to find the row this fixture had missed. Six sites
  elsewhere in `src/main.rs` are escaped and still unpinned, which is **D92**. Merged as #123 (`1f02289`).
  — [evidence](docs/history/backlog.md#d91)
- [x] **D92 — DONE.** The six sites the review of #123 found are pinned. Three builders came first, because a
  print inside `run` cannot be called from a test: `as_lookup_note`, `reference_warning` and
  `nothing_to_change_line`; and two for the planned diff, `added_line` and `removed_line`, which carry
  the new file bytes and both URIs. Five mutations were run, each failing the test that covers it, and `ESCAPE_SITES`
  moved from 37 to 36 because two call sites became one builder each. `TEST-9` and `OUT-12` are implemented now
  that nothing is escaped and unpinned. Merged as #127 (`e17e7f1`). — [evidence](docs/history/backlog.md#d92)
- [x] **D12 — DONE.** — [evidence](docs/history/m2.md#d12)

- [x] **D57 — DONE.** — [evidence](docs/history/m2.md#d57)

- [x] **D59 — DONE (#78), Ubuntu's carrot orange on the three places the proposal of 2026-11-14 named.** —
  [evidence](docs/history/m2.md#d59)

## Milestone 3 — TUI core and laptop inspection

**Status: READY** — finish the Afterglow work below before asking for visual acceptance.
Resume active PRs before opening a new task.
A merged slice is not a completed user inspection.

- [x] **D13 — DONE.** The TUI is drawn, interactive and writes only through the CLI writer:
  read-only half [#149](https://github.com/tdslot/apt-scout/pull/149), detail panel
  [#152](https://github.com/tdslot/apt-scout/pull/152), selection [#154](https://github.com/tdslot/apt-scout/pull/154),
  confirmation and write [#162](https://github.com/tdslot/apt-scout/pull/162), colour
  [#170](https://github.com/tdslot/apt-scout/pull/170), live progress
  [#171](https://github.com/tdslot/apt-scout/pull/171), density and palette
  [#175](https://github.com/tdslot/apt-scout/pull/175). The container case W34 proves the seam writes through the
  CLI writer with its backup and manifest; `drop(progress)` runs the sink cleanup before the table opens, pinned by
  `finishing_the_progress_leaves_the_sink_with_one_owner`.
- [x] **Afterglow S1–S3 — merged.** [#177](https://github.com/tdslot/apt-scout/pull/177) added tokens and a spinner,
  [#178](https://github.com/tdslot/apt-scout/pull/178) the frame and wordmark, and
  [#179](https://github.com/tdslot/apt-scout/pull/179) the wide and compact table.
  The wide AS column shows a number, not a match; the panel can truncate long values.
- [x] **D16a — DONE as [#180](https://github.com/tdslot/apt-scout/pull/180).** S4 inspector: the panel sits beside
  the table from 120 columns and under it below; the pocket marker is the panel's `Block` title, so it costs no
  content row; `←`/`→` switch the pocket. `the_narrow_panel_hides_no_mandated_fact` pins that the `selected:` line
  is the panel's last line at 80x24, so no earlier fact was clipped, `the_table_keeps_its_three_rows_at_80x24`
  pins the table, and `tests/fixtures/tui/table-80x24.txt` was regenerated to prove the opposite of the bug it
  had accepted: all ten facts and all three rows are in the frame. The TUI-2/3/6 check this item asked for is those
  tests plus the rejected path: a refused row reaches the panel as `status: rejected (<kind>)` with its `reason:`,
  and the recommendation is the first checked mirror in rank order, which the `selected:` line states. Gates on
  the merged head: `fmt`, `clippy`, `cargo test --locked` (387 + 7), `check-docs`, `scripts/docker-test.sh`
  (52 PASS).
  What it does not do: the pocket scopes only the signature line — the `-updates` and `-security` date and lag
  pair is printed for both pockets — so "show the selected pocket's date and lag" above is only partly met, and
  that is the remaining gap. TUI-3 asks for both suites' `Date` and lag, so the panel is not wrong; the pocket
  switch does less than this item asked. The three notes the review and the security pass carried out of the
  merge are D98, D99 and D100; none of them is D97, which is a table column constraint and not the panel.
  [SPEC: docs/spec/tui.md, docs/spec/testing.md]
- [x] **D16b — DONE as [#188](https://github.com/tdslot/apt-scout/pull/188), merged as `3bf9723`.** S5
  interaction and responsive layout, unblocked by D16a merged as
  [#180](https://github.com/tdslot/apt-scout/pull/180). The spec pass landed in
  the same PR, before the code: `docs/spec/tui.md` gained `TUI-14` (the dialog opens only when the terminal
  can draw every plan line wrapped plus its frame and footer, a view below that confirms nothing and says how
  many rows it needs, no key bar names `Enter` there, a plan line wraps instead of ending in an ellipsis, and a
  resize that takes the view below the rule keeps the dialog with an inert `Enter`) and `TUI-15` (a re-probe
  invalidates every plan built before it, a key pressed while it ran acts on nothing, and the checked set
  survives by mirror identity, never by row index), `TUI-6` gained the help dialog
  and the rule that only a dialog's own footer keys act, and `TUI-1` gained the panel's counted cut mark. The why
  is [ADR-0016](docs/decisions/0016-why-a-tui-key-acts-only-on-what-the-screen-shows.md). `D100` was folded into
  this item, so the small-height rule and the mark are one change, and `SPEC.md` moved `TUI-1` and the two new
  rows to `implemented`.
  What shipped, each with the test that holds it: `Tab`/`Shift+Tab` focus with a mark that survives
  `Palette::off` and a footer per focused section (`tab_cycles_focus_and_the_footer_names_the_focused_section`);
  `?` opens the key map and changes nothing
  (`the_help_dialog_shows_the_key_map_and_changes_nothing`,
  `no_dialog_acts_on_a_key_its_footer_does_not_name`); `r` re-probes and rebuilds
  (`the_first_enter_after_a_re_probe_builds_the_new_plan_and_writes_nothing`,
  `the_keys_queued_while_the_run_worked_are_dropped`, `a_result_that_arrives_after_the_run_left_the_table_is_discarded`);
  the checked set survives by identity
  (`a_re_probe_keeps_only_the_checks_the_new_result_still_ranks`, which reorders the rows and proves an
  index-keyed set would fail); the plan does not open on a screen that cannot draw it
  (`a_plan_the_terminal_cannot_draw_does_not_open`, `an_undersized_confirmation_keeps_its_plan_and_refuses_enter`,
  `a_refused_resize_keeps_enter_off_a_plan_the_screen_cannot_draw`); the panel counts what it kept back
  (`a_short_terminal_counts_the_facts_the_panel_left_out`). `tests/fixtures/tui/table-80x24.txt` was regenerated
  by `regenerate_the_frame_fixture`, and its three changed lines are the focus mark, one title space and the key
  bar.
  Gates on the head that merged: `cargo fmt --all -- --check`, `cargo clippy --all-targets --locked -- -D
  warnings`, `cargo test --locked` (409 + 7, 1 ignored), the `--cfg apt_scout_write_harness` build,
  `check-docs` (`124` rows, `0` failures), `check-c-surface.sh` (5 PASS), and `scripts/docker-test.sh`
  **61 PASS / 0 FAIL**. That last number is also a correction: earlier runs on this branch, and the 52 PASS
  recorded for D16a, stopped at the seven-minute command bound rather than at the end of the suite, so they
  reported a subset. The suite now runs detached and is polled, which is how a bound of that kind is reported.
  Review: `PASS WITH NOTES` after three rounds — round 1 ran out of inspection budget and round 2 declared the
  gaps instead of greening them, so round 3 answered C, D, drain, harness, docs and style explicitly. Security:
  `PASS WITH NOTES`. Both verdicts name the head they judged (`dd4a5f4` then `8158d9b`, plus the head this
  ledger edit produced), and both notes were closed in this PR rather than
  carried: the review's P2 was that the key gate measured a size the frame might not be drawn at, and the fix
  made the measured size and the drawn size one number on every path, falling back to the drawn size when a
  resize is refused. Security found no P0/P1 across two rounds and confirmed `src/apply.rs` and `src/plan.rs`
  byte-identical to `develop`.
  What it does not do: `Insert` and `Delete` stay unassigned with D18 and D19; the panel's pocket scopes the
  signature line only (D98) and its residues are D97 and D99; the human's visual inspection of the TUI is D16,
  which comes after D16c and D16d, and that is why this item is DONE and the milestone is not.
  [SPEC: docs/spec/tui.md]
- [x] **D16c — DONE as [#192](https://github.com/tdslot/apt-scout/pull/192), merged as `a051efb`.** The S6 review
  and result pass. The audit ran on `develop` at `9c45710` and found two defects and one ledger gap; settling the
  partial-write case added a third defect, the pass found two stale markers, and implementing the fix found the
  fifth item below. The spec delta landed in the same PR, before the code.
  1. **A held `Enter` authorized a write.** The loop gates on `KeyEventKind::Press`, so autorepeat passes as a
     press; the table's `Enter` opened the plan and the next queued event was read with no drain between the two,
     so one physical press could open the dialog and its repeats could write it. The bar said so:
     `CONFIRM_KEYS = "Enter write  ·  Esc back"`.
     The human ruled: `y` writes, `Enter` does nothing in that dialog.
     What the chapters now say: `TUI-10` owns the rule — only `y` on the confirmation authorizes a write, `Enter`
     there is inert, and the confirming key is never the key that opened the dialog, so no held or repeated key
     can authorize one; `TUI-6` carries `y` in the key map; `TUI-9` names the bar `y write · Esc back` and forbids
     a bar that promises a write a non-root run cannot make; `TUI-14`'s inert key becomes `y`; and
     `GLOSSARY.md`'s zero-effort flow reads `Enter` then `y`.
  2. **The dialog never printed the backup path `TUI-7` requires.** `prepare` composed its lines with
     `planned_change_lines(…, None, …)`, while the default run mints the id before it prints and prints
     `backup: /var/backups/apt-scout/<id>`; the TUI read the clock inside `commit` instead, so the id existed only
     after the key the dialog is there to confirm.
     `TUI-7` now requires the plan to carry the backup directory name from the moment it is built, the dialog to
     print it, the write to create that directory and no other, and a directory that already exists to be a
     refusal rather than a second name minted after the print.
  3. **`APPLY-7` was `(planned)` with no owner.** `docs/spec/apply.md` requires the checked alternatives written as
     `# alternative: <uri>`, and no roadmap item carried it. The human ruled it comes after the visual inspection,
     so `D106` owns it and sits after `D16`.
  4. **`TUI-8` said a failed write always refuses before its first byte.** `write_targets` writes creates, then
     replacements, then removals, and a failure carries what landed through `after_writing`, whose message says
     the earlier changes stand; a run that fails on the second target has changed the first.
     `TUI-8` now requires the failed write to name the state it left.
  5. **The dialog printed every change twice.** Found by the coder: `prepare` composed `plan_changes` and then
     `planned_change_lines`, which starts with it, so every change appeared twice and the fit gate counted the
     duplicates.
  What shipped, with the test that holds it: `y` is the only key that writes and `Enter` in the dialog is inert
  (`confirm_keys`, `a_held_enter_cannot_authorize_a_write`, `y_in_the_confirmation_writes_once`);
  `a_non_root_confirmation_never_calls_the_writer` drives `Char('y')` and asserts the `sudo` line and exit 3;
  `prepare` mints the id with the plan and `commit` reads no clock, so the dialog prints the directory the write
  creates; `W35` is the partial-write case — a two-write plan whose second write fails, asserting the first file
  stays created and the second keeps the substituted bytes, because there is no rollback to assert.
  Gates on `a051efb`: `cargo fmt --all -- --check`, `cargo clippy --all-targets --locked -- -D warnings`,
  `cargo test --locked` (414 + 7), the `--cfg apt_scout_write_harness` build, `check-docs` (`failures 0`),
  `mandoc -Tlint` with no new warning, and `scripts/docker-test.sh` **62 PASS / 0 FAIL / 0 SKIP** (61 before;
  `W35` is new). Review `OK with notes` and security `PASS WITH NOTES`, both judging the code head `a6f643c`, and
  the gates above were run on the merged `a051efb`, whose only later change is a ledger line; the audit proved
  exactly one non-test call to `driver.commit()`, and its three notes are `D107` plus two answers recorded in the
  PR.
  **The reconciliation #192 promised and did not deliver lands in this docs PR.** #192 touched no line of
  `docs/threat-model.md`, so A10's key list and B7 went on naming `Enter` as the confirming key and a backup-id
  clock read inside `commit`. Both are repaired as descriptions of the code — no ruling moves — A10 carrying `y`,
  B7 carrying `y` and `commit` reading no clock, plus a fifth stale sentence the reconciliation found: B7 said
  `State::checked` holds indices, which TUI-15's identity-keyed selection had made false.
  The `SPEC.md` delta is ledgered as `Appendix A` item 22, which is where the missed item now sits.
  What this item does not do: no ruling in sections 7 and 8 moves; alternatives are `D106`'s, so the
  plan-read-equals-plan-written proof covers the plan as built (one mirror), not a wider selection; and a
  `Char('y')` carrying a modifier other than Ctrl still confirms (`D107`), which needs a loop seam or an untested
  guard and is not urgent.
  [SPEC: docs/spec/tui.md, SPEC.md, docs/spec/apply.md, GLOSSARY.md]
- [x] **D16d — DONE as [#195](https://github.com/tdslot/apt-scout/pull/195), merged as `82d5cab`.** The offline
  fixture launch and the seven captures the visual inspection reads.
  `apt_scout_offline_demo` is the second test-only cfg: `build.rs` declares it, `src/demo.rs` answers the whole
  scene through `http::Fetch` from constants and `tests/fixtures/tui/`, and `net()` in `main.rs` is the one seam it
  swaps, so the production `run()` → `tui::run` path draws fixture data with no request leaving the process
  ([ADR-0017](docs/decisions/0017-why-the-fixture-launch-is-a-compiled-in-answer-set.md) records why that shape and
  not a runtime knob, a `__demo` subcommand, a local server or a cfg shared with the write harness; `TEST-11`
  carries the rules it made, and lost `(planned)` in this PR because they hold).
  `scripts/tui-demo.sh --capture-all` writes `wide` 160x50, `medium` 120x40, `compact` 80x24, `monochrome` 100x30
  with `--no-color`, `undersized` 30x8 where TUI-14's line replaces the dialog, `nonroot-confirm` 120x40 where `y`
  prints the `sudo` line and the run exits 3, and `root-write` 120x40 as root in a disposable container whose
  `/etc/apt` is a copy, where `y` writes and the backup directory is shown; each on a pty sized with `stty`, with
  `stty -g` before and after, a manifest naming the revision, the dirty flag, `--version` and every capture's
  uid, exit code and restoration result, and `scripts/tui-capture-text.py` writing the last screen beside each
  capture so a reader without a terminal sees what the check asserted on.
  Evidence: `TUI-DEMO 10 checks, 10 PASS, 0 FAIL, 7 captures` and `SUITE 62 PASS, 0 FAIL, 0 SKIP`, the captures taken
  at `1341c06` with the tree dirty and the matrix on `606430b`, which carry the same `.rs` tree the merge has
  (`git diff 1341c06 82d5cab -- '*.rs'` is empty); `cargo test` 422 + 7, clippy clean under both cfgs, `check-docs`
  `failures 0`.
  What the review and the security audit found, all closed in the PR: the fixture build was indistinguishable
  from a release one and now appends ` offline-demo` to `--version`; the new MUST had no check behind it, and
  proving one found two defects in the harness itself (a `fail` call before `fail` was defined, `--smoke` reusing
  a stale binary and exiting 0 on a failure); and the capture reader's control class was unproven, which its
  `--self-test` now proves by mutation.
  What this item does not do: it fixes nothing it found outside its scope. The offline launch revealed that the
  live screen escapes its own spinner colour into visible text, which also kills the animation TUI-13 promises;
  that is `D109`, found here and fixed nowhere yet. `D97` (a narrow terminal collapses the host cell), `D98` (a
  wide character can lose its ellipsis) and `D106` (checked alternatives do not reach the plan) stay pre-declared
  for the inspection, and `D108` is the human `chore:` this item makes stale in the root `AGENTS.md`.
  Captures are what the user inspects: `D16` is the acceptance and nothing here claims it.
  [SPEC: docs/spec/testing.md, docs/spec/tui.md, GLOSSARY.md]
- [x] **D96 — DONE as [#211](https://github.com/tdslot/apt-scout/pull/211) (`e67de12`).** The last unescaped
  dialog and report lines: the four composition sites that put text the run did not author into a line without
  `escape::control_free` are closed at the boundary that composes them. `planned_target_name` escapes the target
  name once for the three `plan_changes` rows; the `TuiDriver::prepare` `Refused` arm wraps `build_plan`'s error
  text; `refused_write_line` escapes the `why` the `Mode::List` arm prints; `write_result_line` escapes
  `ApplyError`'s text on the `TuiDriver::commit` result line (found by the security pass on #211, and the
  `Mode::List` line by the architect's D96 brief). `ESCAPE_SITES` 47 to 51, four pinning tests registered
  (`the_planned_target_name_escapes_a_control_character`,
  `the_refused_plan_escapes_the_error_build_plan_handed_over`,
  `the_list_refusal_line_escapes_the_why_it_quotes`,
  `the_commit_result_line_escapes_the_error_it_shows`). Gates on `68c4118`: fmt 0, clippy 0 in both cfgs, 446 unit
  + 7 cli tests passed (1 ignored), `check-docs` 0, `--smoke` 4/4; Docker on the same head: `SUITE 36 PASS`
  (`--write-only`) and `SUITE 54 PASS` (26.04 filter). Mutations: each escape reverted turns its own pinning test
  red on a raw control character. Review PASS WITH NOTES (P3 only) and security PASS on `68c4118`; security
  PASS WITH NOTES on `69a3b6e` (P3 `commit()` result line, fixed on `68c4118`), both first-pass verdicts archived in a
  comment on #211. [SPEC: docs/spec/output.md,
  docs/spec/apply.md]
- [ ] **D97 — PENDING.** The table on a narrow terminal. The security pass on #166 found that `Constraint::Fill(1)` on the host column
  takes only what the fixed columns leave, so below roughly 48 columns the host cell collapses to nothing while the
  selection is still a row index: at that width the checked row does not name its mirror. Display only — the confirmation
  dialog prints the full mirror — but the fix is a `Min` on the host column and a second pinned frame at a narrow size, so
  the regression is a diff next time. [SPEC: docs/spec/tui.md, docs/spec/testing.md]
- [ ] **D98 — PENDING.** A fact with wide characters loses its ellipsis. `clip` (`src/tui.rs:1269`) measures
  `text.chars().count()` against a cell budget, so a two-cell character counts as one and a fact that
  overflows by a cell is cut by the rect edge instead of ending in `…`. DESIGN.md promises the mark on
  every clipped fact; no current source is known to supply a wide character, so this is latent, not
  observed. Measure the clip in cells and pin one wide-character fact in a frame. The second-round review
  of #180 found it; it predates that PR. [SPEC: docs/spec/tui.md, docs/spec/testing.md]
- [ ] **D99 — PENDING.** The unchecked row count in `draw_table`. `lines.len() as u16` (`src/tui.rs:1185`) truncates on a
  fact list past `u16::MAX` instead of refusing; unreachable today, because the panel composes a fixed set of ten
  lines at most. Make it a conversion with a stated fallback, so a growing fact list cannot wrap the panel height
  silently. The second-round review of #180 found it; it predates that PR. [SPEC: docs/spec/tui.md]
- [x] **D100 — DONE, folded into D16b as [#188](https://github.com/tdslot/apt-scout/pull/188).** The panel takes the
  rows its facts need and never more than leaves three rows of table (`src/tui.rs:1185`), so a short terminal
  stops listing the last facts and
  nothing says more exist: the screen shows fewer facts, not a cut panel. `TUI-1` now requires the last line the
  panel draws to state how many facts it kept back, as `… N more`, and
  [ADR-0016](docs/decisions/0016-why-a-tui-key-acts-only-on-what-the-screen-shows.md) is why it is a counted mark
  and not a scrolling panel; `DESIGN.md`'s density paragraph and its `…` glyph row state the appearance. D16b's
  layout work moved the same arithmetic, so it was one change, not two: the mark landed with that pull request,
  and this row carried no work of its own. The security pass on #180 found it; it predates that PR.
  [SPEC: docs/spec/tui.md, docs/spec/testing.md]
- [ ] **D107 — PENDING.** The confirmation also accepts a modified `y`. The security audit of #192 found that the
  `Screen::Confirm` arm is `KeyCode::Char('y') if !ctrl` (`src/tui.rs:2020`), so `Char('y')` carrying `ALT` confirms
  and writes, and so would a lone `y` that arrived as a press because `EnableBracketedPaste` failed on a terminal
  that does not honour it. `Ctrl` is the only modifier the loop extracts (`src/tui.rs:2245-2246`), and no key map
  in `docs/spec/tui.md` names an Alt combination, so this is a keystroke the user did not mean as a confirmation
  and not a bypass: the plan written is still the plan printed and validated. Closing it needs either a seam in
  `Terminal::run`'s event match that a unit test can drive or a guard nothing tests, and it prefers failing the
  session closed when `EnableBracketedPaste` errors to continuing without it. Picked up with the TUI review
  leftovers above; it blocks nothing and no ruling moves. [SPEC: docs/spec/tui.md]
- [ ] **D108 — READY, human `chore:` PR; no delivery agent may make it.** The agent-forbidden files `D16d` makes
  stale. `AGENTS.md` needs a Project bullet for `src/demo.rs` and one for `scripts/tui-capture-text.py`, the
  `build.rs` sentence says it declares one cfg and now declares two, and the `scripts/tui-demo.sh` bullet does not say
  the script can capture, build a second configuration, or read a capture back as the screen it drew. The rule that
  keeps every agent out of `AGENTS.md` is what puts this in a human's hands; no code depends on it and no requirement
  waits on it, because `TEST-11`'s build and captures are `scripts/tui-demo.sh`'s own. [SPEC: docs/spec/testing.md]
- [x] **D109 — DONE as [#199](https://github.com/tdslot/apt-scout/pull/199)/`2118e7a`.** The live screen printed its
  own escape sequence as text and the spinner TUI-13 promises never turned. Composition moved and the boundary
  stayed: `Sink` and `Reporter` take a `PhaseLine` carrying an accent `Role`, the Braille frame and plain text,
  never a painted string, so the run's `Painter` paints only in `StderrSink` and the TUI's `Live` and `Working`
  paint the role from their own palette; `escape::control_free` sees text only, the carried frame replaced
  `spin_of` and `is_spinner`, and `split_stage` parses plain text. `TUI-13` gained the role-plus-text rule and
  `TEST-11` the escape-spelling and alternate-screen rules; `SPEC.md` `TEST-11` went from `planned` to
  `implemented`.
  The defect was on the working screen and not on the table: the pre-fix `wide.ansi` before the alternate-screen
  switch spelled `\x1b[38;2;233;84;32m` and `\x1b[0m` as text (six of the seven `1341c06` captures, `monochrome`
  not because `--no-color` emits no SGR), while the bytes between `?1049h` and `?1049l` reconstructed to a banner of
  pure wordmark art. The captures looked worse than the screen because `scripts/tui-capture-text.py` ignored
  `?1049h` and merged the working screen into the table's rows; the reader now clears its grid on the switch.
  Evidence: `TUI-DEMO 10 checks, 10 PASS, 0 FAIL` with the seven captures in
  `/tmp/apt-scout-captures/f5f408f-dirty`, and the check replayed over the pre-fix set names six of seven.
  `cargo test` 422 + 7, clippy 0 warnings under both cfgs, `check-docs failures 0`, `--smoke` 4 PASS.
  Docker matrix: `--write-only` ran green, `SUITE 35 PASS, 0 FAIL, 0 SKIP`, and 27 read-only PASS were observed
  in a log the 7-minute bound cut before its terminator, 62 together; the bound hit twice is what the split states.
  Review first returned BLOCK on `7df5c47` (`TEST-11` claimed more than the check enforced, and no mutation
  evidence) and cleared at PASS WITH NOTES on `0fef585`, which changed docs only; security PASS WITH NOTES on the
  exact head. Four hand-break mutations were shown to fail the named test and restored: `escaped()` without
  `control_free`, `Role::Accent` painted plain, the frame ignored, `phase_line` returning `Role::Plain`.
  [SPEC: docs/spec/tui.md, docs/spec/testing.md]
- [ ] **D110 — PENDING.** `key_legend` keeps the capture keys as prose ("Enter, Enter, y, y, Enter") while
  `$cases` holds them as escapes (`\x1b[B\r\ryy\r`), and nothing compares the two, so a changed sequence
  leaves the manifest and the `--check` checklist describing a run the script no longer takes - the drift #197 fixed
  one representation deeper. Found by the review of #197, which took the sizes out of the copy but left the keys.
  Closing it renders the prose from the escapes through one token map, which changes what a reader of the manifest
  sees and so needs its own change; asserting a token count would only detect the drift. [SPEC: docs/spec/testing.md]
- [ ] **D111 — PENDING.** `PhaseLine.frame` is unvalidated at the screen seam: `escaped()` keeps the frame as handed
  and `live_frame` draws it straight into a cell, after `is_spinner` was removed in D109. No producer today passes
  anything but a Braille glyph (the frame comes from `phase_line`), so it is not exploitable; closing it guards the
  seam for the next caller rather than the ones it has. Raised as P2-1 by the security pass on #199.
  [SPEC: docs/spec/tui.md]
- [ ] **D112 — PENDING.** `banner_problem` allows more than `TEST-11` says: every substring of the banner words and
  any-length run of digits pass, so a stray letter or a bare `208` would not fail it. Understated rather than
  wrong, and fragment matching exists because the border mask can interrupt a word, so closing it needs a rule
  that keeps real captures green. Raised as P2 by the review of #199. [SPEC: docs/spec/testing.md]
- [ ] **D114 — PENDING.** The D113 review P2: the header release line interpolates `info.codename` and
  `info.arch` raw (`src/tui.rs:1651-1652`), so an empty value would print empty where every other unknown
  header field prints `unknown`; the test’s `missing` struct keeps `info()`’s codename and arch
  (`src/tui.rs:3093-3100`), so the empty case is untested. Raised by the review of #202. [SPEC: docs/spec/tui.md]
- [ ] **D115 — PENDING.** Two small defects the D113 review found: the panel draws nothing at all when its
  inner height is zero (`src/tui.rs:1880-1886`), so the `… N more` count TUI-1 requires disappears with
  it, and two test doc comments still describe the old rule (`src/tui.rs:3075` says the dash,
  `:4951` says the 80x24 panel has room for every fact). Raised by the review of #202. [SPEC: docs/spec/tui.md]
- [x] **D116 — DONE as [#205](https://github.com/tdslot/apt-scout/pull/205) (`43b405e`).** The TUI visual pass
  from the user's `D16` inspection, with no write path touched. Dialogs are a centred bordered box over the
  frame (`box_width`, `box_inner`, keys inside the border) with the frame behind dimmed by `Modifier::DIM` over
  the existing tokens and no new colour; `02 / INSPECTOR` carries a fourteen-cell label column
  (`INSPECTOR_LABEL`, `fact_line`, `INSPECTOR_WIDTH` 49) and a value column, one fact per row; at 80x24 the
  pocket folds into the title, both `Rule` dividers are dropped and all nine facts are drawn with no `… N more`
  beside four table rows (1 badge + 1 rule + 1 section + 1 table top + 1 header + 4 rows + 1 table bottom + 1
  inspector top + 9 facts + 1 inspector bottom + 1 rule + 1 summary + 1 key bar = 24); the palette takes
  `Orange` `#E95420` as the accent, `Purple` `#C88AF0` as the secondary (replacing `Ice`) and `CursorFill`
  `#77216F`; `Mint` only on the recommended row and the verified signature; and `visible()` draws a control
  character as `␛` (the escaped `\xNN` spelling and a raw control byte alike) while `escape::control_free` and
  `ESCAPE_SITES` (47) stay untouched. The demo scene's control-character country keeps its bytes and draws
  `␛`; the unit test's `Lit<ESC>[2Jhuania` draws `Lit␛[2Jhuania`. Seven
  tests were added (`a_control_character_is_drawn_as_the_placeholder`,
  `an_unknown_value_is_drawn_in_the_quiet_role`, `a_refused_row_names_its_own_four_rows`,
  `mint_marks_only_the_recommended_row_and_the_verified_signature`, `the_table_keeps_four_ranked_rows_at_80x24`,
  `every_dialog_draws_a_centred_box`, `the_frame_behind_a_dialog_is_dimmed_and_a_monochrome_one_is_not`) and
  `tests/fixtures/tui/table-80x24.txt` was regenerated. Gates on `9178523` (code head): fmt 0, clippy 0 in both
  cfgs, 436 unit + 7 cli tests passed (1 ignored), `--smoke` 4/4, `--capture-all` 10 checks 10 PASS in
  `/tmp/apt-scout-captures/9178523`; `check-docs` 0 on `390b41f` (the DESIGN.md wrap only). Docker on
  `390b41f`: `SUITE 35 PASS` (`--write-only`) and `SUITE 53 PASS` (26.04 filter); a full run on `9178523` was cut
  by the 7-minute bound at 51 PASS and is not counted. Evidence comment on #205. Mutation: dropping the
  `is_control` branch in `visible()` panics `a_control_character_is_drawn_as_the_placeholder` at
  `src/tui.rs:3226`. Review: PASS WITH NOTES on
  `67f122a` and `9178523`, PASS on `390b41f`; security PASS WITH NOTES on `67f122a` (P2 raw control byte, fixed
  on `9178523`), PASS on `9178523` and `390b41f`. [SPEC: docs/spec/tui.md, docs/spec/testing.md]

- [x] **D14 — DONE as [#166](https://github.com/tdslot/apt-scout/pull/166).** The 80x24 frame is pinned to
  `tests/fixtures/tui/table-80x24.txt` and compared whole, so a layout change is a diff; the mutation that edits the
  fixture prints `the frame at 80x24 changed`. Pinning it found two defects no assertion watched: the footer still
  claimed the run changes nothing (false since the confirmation landed) and `Recommended` was clipped to `Recomme` at
  80 columns; both are fixed in the same PR. The `--tui` opt-in coverage D14 names already existed in `tests/cli.rs`.
  Security verdict PASS WITH NOTES; the one P2 (`Fill(1)` collapsing below roughly 48 columns) is recorded as D97.
- [x] **D15 — DONE as [#168](https://github.com/tdslot/apt-scout/pull/168).** `scripts/tui-demo.sh` builds the
  static binary as the host user and runs it in an `ubuntu` container with a fixture `/etc/apt` mounted read-only as
  uid 1000, so the TUI shows fixture data and nothing can be written or owned by root. `--check` prints the command
  and the four-point checklist, `--smoke` runs the two non-TTY cases (`PASS --version: apt-scout 1.1.1`, `PASS --tui
  without a terminal exits 2 and names the terminal`), and the live container run printed the rewrite plan for the
  fixture sources. D16 is the visual inspection; nothing here claims visual acceptance.
- [ ] **D16 — READY.** User visually inspects the finished laptop terminal UI.
  The run to inspect is `bash scripts/tui-demo.sh` on the laptop, and the captures in
  `/tmp/apt-scout-captures/<revision>/` beside it, each `<name>.txt` readable without a terminal.
  What is already known and is not a new defect: the AS cell and the panel's `ip:`/`as:` read `unknown` (the scene
  answers no geolocation), localization is a non-decision (`D79`), `D97` collapses the host cell at a narrow width,
  `D98` can lose a wide character's ellipsis.
  Capture feedback and fix accepted issues.
  Do not claim visual acceptance until user confirms.
- [x] **D113 — DONE as [#202](https://github.com/tdslot/apt-scout/pull/202).** The frame takes the user’s
  TUI mockup: the header identity lines `<DISTRO> / MIRROR SCOUT` and `<release> [LTS] // <codename> //
  <arch> // <country>`, `LAUNCHPAD / N HOSTS` and the fixture-only `DEMO / READ ONLY` badge, the
  `02 / INSPECTOR` panel with its pocket row and field list, the empty `Recommended` header cell, the
  footer `PRIMARY <url> / N ALT / M FILE` and the mockup’s key-bar order; `Enter plan` and `r probe`
  keep their names, no interaction was added, and `DESIGN.md` gains `✓` (one line, a verified
  signature) and states the header, badge and inspector rules. Data: `Distro.version`/`is_lts()`,
  `Inventory::rewritable_files()`, new `DetailFacts` fields and `RunInfo` (every chrome field escaped,
  `ESCAPE_SITES` 42→47 with its pinning test). Gates on `1bb7e72`: fmt 0, clippy 0 in both cfgs, 429
  unit + 7 cli tests passed (1 ignored), `check-docs` 0, `--smoke` 4/4, `--capture-all` 10/10 in
  `/tmp/apt-scout-captures/1bb7e72`; Docker `SUITE 53 PASS` (26.04 filter, all 35 write cases included)
  and `SUITE 35 PASS` (`--write-only`); the live cases for 20.04, 22.04 and 24.04 and the man-page
  cases for 20.04 and 22.04 passed in a run the 7-minute bound cut at 22 PASS, and the man-page case
  for 24.04 passed in a filtered `24.04` run the 7-minute bound cut at 41 PASS (`/tmp/mk-docker4.log`). Six
  hand-break mutations each failed their named test (`REC` header, header `unknown`, `Tab focus`, `is_lts`,
  `rewritable_files`, `run_info` escaping). Review: BLOCK on `ad67ff7` (P1 `—` vs `unknown`, P1 80x24 panel
  MUST, P1 mutation proof), fixed in `1bb7e72`, PASS WITH NOTES on that head; security PASS on both heads.
  Notes filed as D114 and D115. [SPEC: docs/spec/tui.md, docs/spec/testing.md]
- [x] **D106 — DONE as [#207](https://github.com/tdslot/apt-scout/pull/207) (`3c1e2b2`).** The TUI's checked
  alternatives reach the plan and the files. `APPLY-7` and the dialog half of `TUI-5` are normative now: the
  first checked mirror in rank order is the active URI and every other checked mirror is written as a
  commented `# alternative:` line directly above the changed line, in rank order and never in row order.
  `Authority::Mirror` carries `alternatives`, `Plan::validate` refuses a non-http(s) URI, the primary itself, a
  duplicate, more than `MAX_ALTERNATIVES` (32) and any alternative whose comment line is missing from the
  written bytes (`PlanError::AlternativeCount`, `PlanError::AlternativeUnwritten`); `rewrite_source` validates
  every URI and the count before copying anything, gives a legacy line with two replaced tokens the block once,
  and writes the block above each changed URI line in deb822 files; a one-mirror plan stays byte-identical to
  the pre-D106 rewrite and non-interactive runs keep the single recommended mirror. The confirmation dialog
  prints the alternatives above the mirror they accompany, so the plan read is the plan written. Container case
  `W36` and harness case `tui-alternatives` prove the dialog line, the written line, the primary as the active
  URI and that `apt-get indextargets` parses the file; a primary-only write fails the harness. Tests:
  `alternatives_go_above_every_changed_line_in_rank_order`,
  `deb822_alternatives_go_above_each_changed_uri_line`, `a_line_with_two_replaced_tokens_gets_the_block_once`,
  `an_invalid_alternative_is_refused_before_any_planning`, `too_many_alternatives_are_refused_before_any_copy`,
  `validate_checks_the_alternatives_the_plan_carries`, and the dialog assertions in
  `the_tui_seam_shows_the_lines_the_cli_would_print`. Gates on `301498e`: fmt 0, clippy 0 in both cfgs,
  `check-docs` 0, Docker `SUITE 36 PASS` (`--write-only`, W36 included) and `SUITE 54 PASS` (26.04 filter); on
  `510fb5f` (a SPEC row and two tests, no production byte): 442 unit + 7 cli tests passed (1 ignored), `--smoke`
  4/4, CI 6/6. Mutations: reversing the alternatives in `rewrite_source` panics
  `alternatives_go_above_every_changed_line_in_rank_order`; dropping the primary-as-alternative arm in
  `Plan::validate` panics `validate_checks_the_alternatives_the_plan_carries`; disabling the count cap in
  `rewrite_source` panics `too_many_alternatives_are_refused_before_any_copy` (the first two on `c476f21`,
  the third on `510fb5f`).
  Review: BLOCK on `c476f21` (stale SPEC rows, dialog order) and `301498e` (stale `TUI-7` clause, one long test
  line), PASS WITH NOTES on `510fb5f`; security PASS WITH NOTES on `c476f21` (plan bytes not bound) and
  `301498e` (cap untested), PASS on `510fb5f`. [SPEC: docs/spec/apply.md, docs/spec/tui.md]

- [x] **D117 — DONE as [#213](https://github.com/tdslot/apt-scout/pull/213) (`51dcffb`).** The TUI confirms with a
  second `Enter`, and a root TUI run that landed a write refreshes the package lists itself after the user leaves
  the TUI. The human settled both on 2026-12-20; the docs delta landed before any code in the same PR, and
  [ADR-0018](docs/decisions/0018-why-the-tui-confirms-with-enter-and-refreshes-on-exit.md) records why.
  The rulings, as the interview settled them: the TUI screen as built is the approved mockup and only the
  confirmation flow and the post-exit refresh move; the confirmation dialog takes `Enter` and drops `y`, so
  `Enter` on the table builds the plan and opens the dialog and a second `Enter` inside it commits the write,
  which is what `TUI-6`, `TUI-7`, `TUI-9`, `TUI-10` and `TUI-14` now say while `TUI-15`'s identity-keyed
  selection and ADR-0014's no-argument `commit()` stay as they are.
  The refresh runs only when the run is root, a write landed, the Result screen was drawn and exited, and the
  terminal restoration is confirmed; a terminal failure after a landed write reports the skipped refresh and
  keeps the exit code at 0.
  It runs `/usr/bin/apt-get update` by its fixed absolute path with a cleared environment carrying only
  `LC_ALL=C`, `DEBIAN_FRONTEND=noninteractive` and `PATH=/usr/sbin:/usr/bin:/sbin:/bin`, `/` as working
  directory, standard input from `/dev/null`, no shell and no `PATH` lookup, in its own process group under a
  120-second limit that reaches the child and its descendants with a bounded wait on the pipe readers, one
  64 KiB capture budget shared across standard output and standard error, output preserved on timeout and
  failure and printed with every control character replaced (`APPLY-15`); a refresh that fails or cannot start
  is reported and leaves the exit code at 0 (`NFR-4`); there is no `--no-update` flag; the plain root run that
  wrote keeps the `sudo apt update` suggestion, and a non-root run and `--restore` neither suggest nor refresh.
  The refresh receives no apt-scout plan or caller-controlled arguments and runs after the source writer
  returns; it may update APT-managed state, contact every enabled repository and execute helpers or hooks the
  administrator configured, operations outside apt-scout's source writer and its S14 assertion (threat-model
  section 5, Appendix B); apt-scout invokes no shell and performs no `PATH` lookup for it, which does not
  describe what APT's own helpers do.
  The two-`Enter` flow keeps the event that opened the dialog, the input queued before the dialog was drawn and
  any event that arrived while that frame was being drawn from confirming it: the dialog is armed only after its
  own frame has been drawn successfully and the terminal queue has then been drained to empty, the way a re-probe
  drains them (`TUI-10`).
  A queued resize is honoured and redrawn before arming; a drain that reaches its fixed bound or a poll or read
  failure leaves the dialog unarmed and fails closed until a later draw and drain observes an empty queue.
  The human accepted the residual on 2026-12-21 (interview answer, via supervisor; Option A): only queued events
  are discarded, and on a terminal that reports no key release a repeat of a held `Enter` arriving after the
  dialog was drawn and armed counts as the second press; the plan written is still the validated plan the dialog
  printed, the key carries no data, and A10 holds for the bytes. `docs/threat-model.md` Appendix B records the
  accepted risk and the tests that keep it honest (queued and during-draw discards, the unarmed flood and
  drain-error cases, the queued-resize redraw before arming, and the delayed repeat after arming).
  The docs delta: `docs/spec/tui.md` (`TUI-6`, `TUI-7`, `TUI-9`, `TUI-10`, `TUI-11`, `TUI-14`), `docs/spec/apply.md`
  (`APPLY-15`), `docs/spec/output.md` (`OUT-12`), `docs/spec/non-functional.md` (`NFR-4`), `docs/spec/testing.md`
  (`TEST-11` and the `nonroot-confirm`/`root-write` captures), `SPEC.md` (those rows, the privilege-boundary
  bullets on the write and on root, and the out-of-scope line), `GLOSSARY.md`, `README.md`, `man/apt-scout.1`,
  `docs/threat-model.md` (section 0 fact 9, the section 1 asset table, A10, 4.2, 4.5, section 5, B7,
  Appendix A item 23 and Appendix B) and ADR-0018; `DESIGN.md` needs no change because no appearance rule or
  glyph moves, and `AGENTS.md` needs none either, because its `src/apply.rs` bullet stays true and its `--tui`
  bullets claim no more than they did.
  Oracle ruling-change audit on `4e1b36b`: **CHANGES REQUIRED** — “the human-approved two-Enter interaction and
  root-only post-exit refresh are accepted in principle, but implementation is not authorized until held-key
  protection, confirmed terminal restoration, APT trust and bounded subprocess handling are resolved and the
  revised design is audited.” The changed design answers with Option A, the confirmed-restoration gate, the APT
  boundary text, the process-group bound and one shared capture budget, and the reviewed wording of `TUI-7`,
  `TUI-10`, `APPLY-15`, `NFR-4`, `TEST-11`, ADR-0018 and the man page and README.
  Oracle ruling-change re-audit on `bdd2aab`: **CHANGES REQUIRED** — “Oracle D117 ruling-change re-audit —
  CHANGES REQUIRED on bdd2aab8f648cf365aa8f4776366db2ffec4f791 against
  888d449227a5af53c26135a25b2308274014f6f9: the human-approved Option A residual and post-exit APT boundary are
  accepted in principle; implementation remains unauthorized until the plan closes pre-draw and exhausted-queue
  confirmation, independent terminal cleanup, early-exiting process-group leader handling, and failure-output
  preservation.” No human decision is needed: the re-audit accepted the product ruling and found the defects in
  the implementation plan (`plans/d117-plan.md`, untracked), so the third pass closes them in the plan and the
  `TUI-7`/`TUI-10`/`TUI-11` and threat-model wording; the accepted post-draw repeat residual of 2026-12-21 is
  unchanged.
  Oracle D117 ruling-change re-audit (third round) on `2978778`: **CHANGES REQUIRED** — “Oracle D117
  ruling-change re-audit (third round) — CHANGES REQUIRED on 2978778c11a510f9b1897602df3c2e74994876c4 against
  888d449227a5af53c26135a25b2308274014f6f9 (plan SHA-256
  861d04224895023d65ea77b502a16a4d9866d00dfb0c40e44cf8fef361e508c9): the committed spec, threat-model and ADR
  delta closes the re-audit's wording items and leaves the human-approved Option A residual and post-exit APT
  boundary unchanged, so no human decision is needed; implementation remains unauthorized until the plan closes
  a ctrl-modified Enter reaching the commit block while the dialog is unarmed, the inner-while redraw defect in
  the arming loop sketch (and the test helper that copies loop order instead of driving it), and the
  refused-resize arming rule that contradicts TUI-10, and makes the terminal-failure line non-panicking at the
  seam. Plan-only corrections (plus an optional one-line TEST-11 wording fix); re-audit the corrected plan and
  head.” No human decision is needed and the findings are plan-only; the fourth pass closes them in the plan
  and the `TEST-11` wording in `20fea09`.
  Oracle D117 ruling-change re-audit (fourth round) on `20fea09`: **CHANGES REQUIRED** — “Oracle D117
  ruling-change re-audit (fourth round) — CHANGES REQUIRED on 20fea09c018000d9db39547fa6b29171f11247e0 against
  888d449227a5af53c26135a25b2308274014f6f9 (plan SHA-256
  6b63d4c5d62e9326a8be39c2357a76bf8ba62e8050b94297b83479efe3818ac5): the committed docs (2978778, 20fea09)
  are accepted and the plan closes the ctrl-modified Enter, inner-while redraw and seam eprintln findings, but
  implementation remains unauthorized until post_draw_confirm decides the pre-arm redraw from whether the drain
  consumed a Resize event rather than from drained != *area, so a queued resize to the current area also
  redraws before the dialog arms and TUI-10's rule holds literally; no human decision is needed.” No human
  decision is needed and the one finding is plan-only; the fifth pass closes it in the plan.
  Oracle D117 ruling-change re-audit (fifth round) — **APPROVED** on 4f0a3cbae7536e13d25c441969f4511751bf07d3 against
  888d449227a5af53c26135a25b2308274014f6f9 (plan SHA-256
  9b745bceba819b64b6abd815bc39836cbae3f087f76b02b8deac9f26e1f5b199): the committed spec, threat-model, ADR, man-page
  and roadmap delta (4e1b36b, bdd2aab, 2978778, 20fea09, 4f0a3cb) is accepted and the plan closes every prior finding
  — the arming drain reads whether it consumed an `Event::Resize` and redraws before arming on a same-size, accepted
  or refused queued resize, all three terminal cleanup steps are attempted independently and injectable, the
  process-group wait never reaps its leader before cleanup and ends an early leader exit under a pipe-holding
  descendant as a timeout, every post-spawn outcome keeps its bytes and cut flag and reporting cannot panic on a
  failed stream — with the human rulings of 2026-12-20 and 2026-12-21 (including the Option A post-draw-and-armed
  repeat residual) unchanged; implementation per this plan on this head is authorized. No additional human decision
  is needed; the remaining notes are non-blocking (plan header's head reference predates the ROADMAP commit, one
  pre-existing sentence-wrap style instance in `docs/spec/tui.md:88`, and keeping the unarmed redraw ordering on
  Bound/Failed drains). The approval was recorded here before any code started.
  Merged as [#213](https://github.com/tdslot/apt-scout/pull/213) on 2026-12-21T09:15:00Z: the tested head is
  `1579e8b2b7e6b88cb95c9a1a0f90d13488fe3e4a`, the base `888d449`, the squash merge
  `51dcffb17028fbc7005854877ea04779bd8f761d`; the Oracle approval names `4f0a3cb` and the plan SHA-256
  `9b745bce…`, and `1579e8b` is the head every gate, the CI and both verdicts below name.
  Gates on `1579e8b`: fmt 0, clippy 0, `cargo test --locked` 487 passed and 1 ignored, `tests/cli.rs` 7 passed,
  clippy under the write-harness cfg 0, `cargo deny check` 0, `bash -n scripts/docker-test.sh` 0,
  `bash -n scripts/tui-demo.sh` 0, `scripts/tui-demo.sh --check` 0, `scripts/check-c-surface.sh` 0,
  `python3 scripts/check-docs.py origin/develop` 0 (126 rows, 17 files, 0 failures), `git diff --check` 0,
  `scripts/tui-demo.sh --smoke` 0, and `scripts/tui-demo.sh --capture-all` 0 (`TUI-DEMO 10 checks, 10 PASS, 0 FAIL`)
  with the seven captures in `/tmp/apt-scout-captures/1579e8b-dirty` inspected by the lead. Full Docker matrix on the
  same head, detached `bash scripts/docker-test.sh`: `SUITE 63 PASS, 0 FAIL, 0 SKIP` (log
  `/tmp/d117-gates3-docker.log`, SHA-256 `391f35e054b0dfff960e3dd6265e22f9be44eb6b026fafd6fd4c226b6819e6ba`).
  CI on #213: `changes`, `docs-and-conventions`, `check`, `deny`, `musl-build` and `pr-title` all pass.
  Verdicts naming `1579e8b`, model `deepseek/deepseek-flash`: review OK with notes and security PASS WITH NOTES,
  no P0, P1 or P2; the P3 notes are that `Step::WaitFailed`'s call site is not exercised by a unit test and that one
  man-page line is exactly 80 bytes. Findings closed before merge: `man/apt-scout.1:105` mandoc `STYLE`, fixed on
  `1579e8b`, and the `unsafe extern "C"` SAFETY comment with `wait_for_readers`' `need` 0→2, fixed in `1bf7766`;
  the stale present-tense `docs/threat-model.md` sentences that described this code as not built close in the record
  commit that marks this item DONE.
  What it does not do: no visual acceptance (`D16` stays the human's, and the fresh captures serve that inspection),
  and `D97`, `D98`, `D99`, `D107`, `D115` and `D16` are untouched.
  Next: `D16`, the human's visual inspection on the captures of this head, and `D108`, the human `chore:`; no
  delivery task is READY.
  [SPEC: docs/spec/tui.md, docs/spec/apply.md, docs/spec/non-functional.md, docs/spec/output.md,
  docs/spec/testing.md]
- [x] **D118 — DONE as [#215](https://github.com/tdslot/apt-scout/pull/215) (`da242d2`).** Widen and pad the
  TUI dialogs and give them a keyboard button row. The human's
  request of 2026-12-21, from a capture of `1579e8b-dirty`: the dialogs are too narrow and cramped to read.
  The spec delta landed before any code in the branch `feat/tui-dialog-buttons`, and `docs/threat-model.md`
  moves no ruling (Appendix A item 24): the button row adds no authorization a key did not already carry and no
  mouse path.
  Geometry: every dialog is a centred box seventy percent of the frame width rounded down, at least 60 cells
  and at most the frame width minus 2, with 2 cells of inner padding on the left and right, so its content wraps to
  the box width less 6 and its button row and footer are drawn within the same edges; a wrapped key-map row
  continues under its body column while the content width can hold the 17-cell label column plus one body cell,
  and wraps flush on a narrower box; the frame behind stays the dimmed table frame and no colour token is added,
  while content is drawn in `Body`, `Caution` or `Error` and never the terminal's default colour.
  The dialog content is drawn first, then one blank spacer row, then the button row, then the key footer as the
  last row inside the border; the fit rule `plan_rows`/`plan_fits` counts every drawn row (borders, padding,
  content, spacer, button row, footer) so the fit gate and the drawing cannot disagree, and the 80x24 frame still
  shows the demo's dialogs whole.
  Buttons: a two-way dialog draws `[ OK ]` and `[ Cancel ]`, a single-action dialog draws `[ Close ]`; that
  dialog's action button — `[ OK ]` on a two-way dialog, `[ Close ]` on a single-action one — is focused when
  the dialog opens, `←`/`→` and `Tab`/`Shift+Tab` move the focus between two buttons and do
  nothing on one, `Enter` activates the focused button, and `Esc` closes without the dialog's action as today;
  the focused button carries the `▸` mark and the `Orange` accent, so a monochrome terminal still shows it.
  This applies to the confirmation (`Apply changes?`), warnings (`Before you confirm`), quit, help and result
  dialogs with one footer string each in `TUI-9` (root `←→/Tab focus · Enter write · Esc back`, non-root
  `←→/Tab focus · Enter print sudo line · Esc back`, cancel-focused `←→/Tab focus · Enter cancel · Esc back`,
  warnings/quit `Enter continue`/`Enter quit`, help `Enter close · Esc/? close · Ctrl-C quit`, result
  `Enter close · Esc/q quit · Ctrl-C quit`).
  D117 stays exactly as shipped: the confirmation still opens with `[ OK ]` focused so the second `Enter`
  confirms; arming still happens only after the dialog's own frame is drawn and the terminal queue drained to
  empty; queued, pre-draw and during-draw `Enter` are discarded; a queued resize is honoured and redrawn before
  arming; the drain bound or failure leaves the dialog unarmed; the Option A post-draw-and-armed held-`Enter`
  residual stands; arming keys on `Enter` alone, so an unarmed `Enter` is discarded whichever button is focused,
  moving the focus confirms nothing and changes no arming state by itself, and a focus-key redraw arms only
  through the same draw-and-drain rule; `Enter` on `[ Cancel ]` never reaches `driver.commit()`, writes nothing
  and prints no `sudo` line; `Driver::commit()` still takes no arguments (ADR-0014); selection stays
  identity-keyed (TUI-15); the post-exit `/usr/bin/apt-get update` path is
  untouched (APPLY-15); and the TUI enables no mouse capture.
  Too small: on the confirmation, a box too short for the plan keeps the dialog open, draws the button row, makes
  `Enter` on `[ OK ]` inert and lets `[ Cancel ]`/`Esc` close it, with
  `too small: needs N rows, has M · Esc back` as its footer whichever button is focused; the warnings
  dialog follows the same rule, and the
  table's key bar still omits `Enter plan` while the plan cannot open.
  Acceptance: `cargo test --locked` passes the new tests for geometry, button focus and movement (two- and
  one-button dialogs), `Enter` on `[ Cancel ]` (no write, no `sudo` line, no writer call), the too-small dialog,
  the focused-button mark under `--no-color`, and the unchanged D117 arming tests; `scripts/tui-demo.sh
  --capture-all` writes TEST-11's six dialog captures (both confirm roles, Cancel focus, help, monochrome
  and compact Result) and `--smoke` passes; the global
  gate set (fmt, clippy in both cfgs, test, deny, check-docs, check-c-surface, Docker matrix ending `SUITE …`)
  runs on the tested head; `docs/threat-model.md` moves no ruling and no S-test, and its `src/tui.rs` line
  citations are refreshed on the final head; `D16` remains the human's visual acceptance on the fresh
  captures.
  Merged as [#215](https://github.com/tdslot/apt-scout/pull/215) on 2026-12-21T19:04:37Z: the tested head is
  `f647eb0bd93b9f30d1d8e6b337bf17f727ca22eb`, the base `6b0cbc3`, the squash merge
  `da242d2247941013466fb93f4b4836605fa48ca1`, 14 files changed. The branch carries `dcd55d9` (the docs delta:
  `docs/spec/tui.md`, `docs/spec/testing.md`, `DESIGN.md`, `docs/threat-model.md`, `ROADMAP.md`, `GLOSSARY.md`,
  `README.md`, the man page and ADR-0018), `1c9b77b` (`src/tui.rs`, `src/main.rs`'s test module), `255a557`
  (`scripts/tui-demo.sh`, `scripts/tui-capture-text.py`), `4577705` (the threat-model citations and `TUI-14`'s
  status cell), `226eec2` (a script comment), `5144d3a` (the man-page wrap under 80 bytes) and `f647eb0` (two
  capture-checker fixes in `scripts/tui-demo.sh`).
  Gates on `f647eb0`, all exit 0: `cargo fmt --all -- --check` and `cargo clippy --all-targets --locked -- -D
  warnings` (`/tmp/d118-g2-fmt-clippy.log`, SHA-256 `b0435735789c36ae`), the same clippy under
  `RUSTFLAGS='--cfg apt_scout_write_harness'` (`/tmp/d118-g2-harness.log`, `56f8cc4f0d5df29e`), `cargo test
  --locked` — 500 passed, 1 ignored, `tests/cli.rs` 7 passed (`/tmp/d118-g2-test.log`, `4a33c6585b30689f`),
  `cargo deny check` (`/tmp/d118-g2-deny.log`, `b1441c5639e660b0`), `bash scripts/check-c-surface.sh`
  (`/tmp/d118-g2-csurface.log`, `f0416c2228fb2c10`), `python3 scripts/check-docs.py origin/develop` 0 failures,
  `bash -n scripts/tui-demo.sh`, `python3 scripts/tui-capture-text.py --self-test` and `bash scripts/tui-demo.sh
  --check` (`/tmp/d118-g2-misc.log`, `7b961f310b81bca1`), and `timeout 420 bash scripts/tui-demo.sh --capture-all`
  0 — `TUI-DEMO 16 checks, 16 PASS, 0 FAIL, 13 captures` in `/tmp/apt-scout-captures/f647eb0-dirty`, manifest
  revision `f647eb0` (`/tmp/d118-demo-final.log`, `5bc91c5031e55945`).
  Docker matrix, pre-merge gate breach: the full matrix was NOT green on the tested head `f647eb0` before #215
  merged, and the pairing recorded when the task closed did not satisfy the gate. `src/`, the tests, the fixtures
  and `scripts/docker-test.sh` are byte-identical between `5144d3a` and `f647eb0`, so the matrix ran on
  `5144d3a`. `timeout 420 bash scripts/docker-test.sh` on `5144d3a` reached W24 and was cut by the 420-second
  bound at 51 PASS, 0 FAIL (`/tmp/d118-docker4.log`, `60c10abee01ee1c5`): this host (Docker 27.5.1, a 2-vCPU VM
  running the amd64 image emulated) needs about eight minutes for the 63-check suite, and the bound was not
  raised. `timeout 420 bash scripts/docker-test.sh --write-only` on `5144d3a` printed
  `SUITE 36 PASS, 0 FAIL, 0 SKIP`, exit 0 (`/tmp/d118-docker-w.log`, `98528711198afd75`). A `--write-only` run
  is focused evidence only and no substitute for the full matrix (`.pi/agents/apt-scout-lead.md:156-157`: the
  full `timeout 420 bash scripts/docker-test.sh` on the final head before PR; a write-only run is focused
  evidence only), so recording a cut run plus a write-only run as the Docker gate breached that policy. #215
  merged without a green full matrix on its tested head; that gate was skipped, and this paragraph corrects
  the record.
  Docker matrix, post-merge and complete: after #215 and #216 merged, `bash scripts/docker-test.sh` was run to
  completion in the primary checkout at `bf88b9d`, reported as a detached, unbounded job, and its log ends
  with `SUITE 63 PASS, 0 FAIL, 0 SKIP` — every check of the matrix, no FAIL and no SKIP
  (`/tmp/d118-docker-final.log`, 73 lines, 63 PASS lines, SHA-256
  `cc9ad9f6b3e7ea86bdeb7f1f264da9b25b2f6ec82410d27529f5b518fd52561a`). The log carries no revision, no command
  and no start time — itself a deviation from `.pi/agents/apt-scout-lead.md:159`, which requires a gate log
  to name the candidate SHA and the command — so the checkout, the job mode and the tested revision are the
  producing run's report, not proven by the log; what the artefacts themselves show is that content and the
  file times 20:16:42 to 20:25:48 +0100 on 2026-12-21, about 9 min 6 s (`stat -f '%SB %Sm'`), past the
  420-second ceiling. Corroborating the report: the primary checkout's reflog reads `bf88b9d
  HEAD@{2026-12-21 20:16:26 +0100}: pull --ff-only`, 16 seconds before the log was created, with no later
  movement and HEAD still `bf88b9d`; and `bf88b9d`'s tree `24852a3` is the merged `da242d2` plus `ROADMAP.md`
  alone (`git diff --name-only da242d2 bf88b9d` names that one path), so the code, tests, fixtures and script
  bytes the matrix tested would be `da242d2`'s. D118's code is unchanged by this correction; only this ledger
  paragraph changed.
  CI on #215: `changes`, `check`, `deny`, `docs-and-conventions`, `musl-build` and `pr-title` all pass.
  Verdicts naming `f647eb0`, model `deepseek/deepseek-flash` (no `model:` passed; the reviewer override in the
  machine's settings did not take effect in this runtime, as for D117): review OK WITH NOTES on the delta and
  security PASS on the delta. Earlier heads: the docs commit went through a round 1 BLOCK and a round 2 OK
  with notes, and `5144d3a` took review OK WITH NOTES and security PASS WITH NOTES; every blocking finding is
  closed: the two P3 notes from `5144d3a` were closed by the lead's code citations (the Confirm Cancel arm
  calls no driver before it, and `Palette::off()` with `Token::colour(Depth::Mono)` leaves `button_token`'s `▸`
  in place) and by security's delta pass on `f647eb0`; the deferred P2, P3 and observation are recorded below.
  Gate 2 record: the run was authorized unattended and the design is settled by `docs/spec/tui.md` TUI-9,
  TUI-12, TUI-14 and TUI-16, `docs/spec/testing.md` TEST-11, and `docs/threat-model.md` A10, B7 and Appendix A
  item 24 — no ruling moved and no S-test changed; the protected-path diffs (`AGENTS.md`, `.pi/agents/`,
  `.github/` and `deny.toml`, and `rust-toolchain.toml`, `rustfmt.toml`, `.cargo/` and `Cargo.toml`) are empty;
  both final-head verdicts name `f647eb0`; the required CI is green; and the merge carried
  `--match-head-commit f647eb0bd93b9f30d1d8e6b337bf17f727ca22eb`.
  Deferred findings recorded in this ledger: a P2, the pre-existing fail-open in `box_problem` when `$cols`
  were empty — `int(sys.argv[1])` would raise and the check would read as a pass, and `$cols` comes from the
  same table that sets `stty cols`, so it cannot be empty without the capture failing already; a P3,
  `#[allow(clippy::too_many_arguments)]` on `draw_dialog` (`src/tui.rs:1531`); and an observation, the literal
  `5` at `src/main.rs:11292` mirroring `plan_rows`' overhead, which is fail-closed.
  What it does not do: no visual acceptance — `D16` stays the human's on the fresh captures in
  `/tmp/apt-scout-captures/f647eb0-dirty/`, eight of whose thirteen are dialogs (confirm-root, confirm-compact,
  confirm-cancel, help-compact, monochrome-confirm and root-result-compact, beside the pre-existing
  nonroot-confirm and root-write); `D17` stays blocked by `D16`; `D97`, `D98`, `D99`, `D107` and `D115` are
  untouched; and the stale `SPEC.md` `TUI-12` status cell, from D116 and noted by the architect, is left for
  its own task.
  Next: `D16`, the human's visual acceptance on these captures, then `D17`, the Oracle milestone audit; no
  delivery task is READY.
  [SPEC: docs/spec/tui.md, docs/spec/testing.md, DESIGN.md, GLOSSARY.md]
- [ ] **D17 — BLOCKED by D16.** Oracle milestone audit; update SPEC and roadmap.

## Milestone 4 — TUI custom mirror operations

**Status: PENDING** — blocked by D17 and completion of Milestone 3.

- [ ] **D18 — BLOCKED by D17.** Add custom URL (`Insert`) validation and isolated probe flow. [SPEC: docs/spec/tui.md,
  docs/spec/apply.md]
- [ ] **D19 — BLOCKED by D18.** Add current-run candidate removal (`Delete`) and confirmation. [SPEC:
  docs/spec/tui.md]
- [x] **D20 — DONE; pulled forward from after D19 on 2026-11-14, because the page documents only what ships.** The
  human installed the `0.1.0` `.deb` and `man apt-scout` answered "No manual entry": `SPEC.md:193` requires a
  comprehensive Linux man page at `man/apt-scout.1` and the package carried none. — [evidence](docs/history/m4.md#d20)
- [x] **D58 — DONE (#68), the two-builder gap D48 recorded.** — [evidence](docs/history/m4.md#d58)
- [x] **D45 — DONE (#68).** `SPEC.md:196` requires the page to be "include[d] in the release `.tar.gz` with
  installation instructions", and the archive now carries both halves without inventing a file: `release.yml` copies
  `man/apt-scout.1` beside the binary, and `README.md` — already in the archive — is the installation document, with
  the `.deb` path, the tarball path and the two packages a tarball install needs.
  The previous state is recorded in [the m4 history](docs/history/m4.md#d58): nothing copied the page at all until
  this PR.
- [x] **D46 — DONE.** The man page had no automated check; `scripts/docker-test.sh` now renders it in four Ubuntu
  images, runs `mandoc -Tlint`, and compares its `OPTIONS` tags with `--help` — [evidence](docs/history/m4.md#d46)
- [ ] **D21 — BLOCKED by D16, D33 and the last translation group D31j.** Re-run laptop visual inspection and Ubuntu
  Docker tests; Oracle final audit against original goal and all of `SPEC.md`, Localization and every shipped locale
  included.

## Milestone 5 — Localization and localized manuals

**Status: DEFERRED** — D79 ruled v1 English only, so every entry in this section is post-v1 and none of them
  blocks a release. Their dependencies are unchanged and they stay ordered as written, when the question comes back.
  The rules are docs/spec/localization.md and they bind every entry below.
  The mechanism is Fluent: one `locales/<tag>/main.ftl` per locale, compiled into the binary at build time by
  `fluent-templates`' `static_loader!` with English as the fallback language.

Shared acceptance, inherited by every entry here and not restated: docs/spec/localization.md read in full;
  `cargo fmt --all -- --check`, `cargo clippy --all-targets --locked -- -D warnings`, `cargo test --locked` and
  `cargo deny check` each exit 0 with `CARGO_TARGET_DIR=/tmp/apt-scout-target`; the catalog gates of
  docs/spec/localization.md extended to every catalog the entry adds; the entry's tag added to the shipped set the
  tests require in `src/l10n.rs`, so a translation PR changes a `.rs` file too — without that, a `locales/`-only diff
  matches no path in the `changes` job of `.github/workflows/ci.yml` and `check` is skipped, which would let an
  incomplete catalog merge green; a container run of the read-only CLI under `LANG=C` and under the entry's locale(s),
  with the same exit code and byte-identical container-local `/etc/apt`, and the printed text differing exactly as
  that entry's catalogs differ — an entry that ships a translated catalog prints that locale's text, while D30a, which
  ships none, prints English in all three of its cases; and one rendered sample of `--list` in each added locale,
  pasted in the PR inside a fenced block exactly as the program printed it.
  That sample is the only non-English text a PR carries, and it is evidence rather than prose: the PR's own sentences
  stay English (docs/spec/non-functional.md), and D34 records the same exception where the rule lives.
  No translated text in any `.rs`, `.md`, `.toml` or `.yml` file: `docs-and-conventions` fails a file in those globs
  that carries Lithuanian letters, so translated text lives only in `locales/*/main.ftl` and `man/<locale>/`; `.ftl`
  is outside that glob list, which is why a catalog-only diff does not turn the guard red.
  No dependency change after D30a.

- [ ] **D30a — DEFERRED by D79, not v1.** The Fluent mechanism, the dependency, and the English catalog
  for the CLI surface. — [evidence](docs/history/m5.md#d30a)

- [ ] **D30b — BLOCKED by D30a.** the read-only path's messages — [brief](docs/tasks/D30b.md)

- [ ] **D30c — BLOCKED by D30b.** the write path's messages, the harness, the closing whole-tree gate, and the write
  path's locale evidence — [brief](docs/tasks/D30c.md)

- [ ] **D31 — DEFERRED by D79; the translations, in ordered groups.** One group is one PR. —
  [evidence](docs/history/m5.md#d31)

- [ ] **D31a — BLOCKED by D30c.** Lithuanian, the first translated catalog, as group 1 of D31; no group starts before
  D30c.
  Closes: the first non-English catalog and the first plural rule with three categories.
  Acceptance: the shared criteria of this milestone with `LANG=lt_LT.UTF-8`, both catalog gates passing for
  `locales/lt/main.ftl` with `lt` added to the shipped set the tests require, a `--list` sample in Lithuanian pasted
  in the PR, the container pair compared on exit code, container-local `/etc/apt` bytes, backup manifest bytes and
  harness tokens, with the printed text the only thing allowed to differ and the Lithuanian run required to print
  Lithuanian text — the first entry whose pair can discriminate; and the rename proof: renaming one English id makes
  `cargo test` fail naming that id as missing from `locales/lt/main.ftl`, then reverted, which is what makes
  `never derived from English text` falsifiable. [SPEC: docs/spec/localization.md]
- [ ] **D31b — BLOCKED by D30c.** Latvian and Estonian, group 2 of D31; taken after D31a. [SPEC:
  docs/spec/localization.md]
- [ ] **D31c — BLOCKED by D30c.** Swedish, Danish and Finnish, group 3 of D31; the EU official Nordic languages.
  [SPEC: docs/spec/localization.md]
- [ ] **D31d — BLOCKED by D30c.** Norwegian Bokmål and Icelandic, group 4 of D31; Nordic, not EU official languages.
  [SPEC: docs/spec/localization.md]
- [ ] **D31e — BLOCKED by D30c.** German, French and Dutch, group 5 of D31. [SPEC: docs/spec/localization.md]
- [ ] **D31f — BLOCKED by D30c.** Italian, Spanish and Portuguese, group 6 of D31. [SPEC: docs/spec/localization.md]
- [ ] **D31g — BLOCKED by D30c.** Greek and Bulgarian, group 7 of D31; the first non-Latin scripts shipped. [SPEC:
  docs/spec/localization.md]
- [ ] **D31h — BLOCKED by D30c.** Polish, Czech and Slovak, group 8 of D31. [SPEC: docs/spec/localization.md]
- [ ] **D31i — BLOCKED by D30c.** Hungarian, Romanian and Croatian, group 9 of D31. [SPEC: docs/spec/localization.md]
- [ ] **D31j — BLOCKED by D30c.** Slovenian and the closure check, group 10 of D31. [SPEC: docs/spec/localization.md]

- [ ] **D32 — BLOCKED by D30c; taken after D31j.** Simplified Chinese, the one catalog in a double-width script, and
  the script rule from docs/spec/localization.md — [brief](docs/tasks/D32.md)

- [ ] **D33 — BLOCKED by D31a and D32.** the localized manuals, and the answer to who owns `--help` —
  [brief](docs/tasks/D33.md)

- [ ] **D34 — DEFERRED by D79; human `chore:` PR; no delivery agent may make it.** three contracts contradict
  docs/spec/localization.md once D30a lands, and every delivery agent is closed to them — [brief](docs/tasks/D34.md)

## Backlog — opened by the SPEC restructure

**Status: OPEN** — none of these blocks the next milestone; each is a decision or a cleanup the restructure
  deliberately left in place.

- [x] D76a.
  Give every requirement a stable id, a `(planned)` marker where the code does not implement it, and one row per id in
  the `SPEC.md` index.
  Done in this branch: 117 ids across ten chapters, 32 marked planned and 6 marked partial. [SPEC:
  docs/spec/AGENTS.md]
- [x] **D76b — DONE.** The requirements speak normatively: `MUST`/`SHOULD`/`MAY` judged per id across all 117, with
  the index regenerated from those sentences. — [evidence](docs/history/backlog.md#d76b)
- [x] D77. Slim this file: it was 321 KB in 469 lines, 102 of them over 1000 characters. The evidence behind
  the 34 tasks that carried it moved to `docs/history/`, one file per milestone, and the change log to
`docs/history/change-log.md`; the ledger keeps each such task's claim and a link.
  The rest carried no evidence block, and the nine longest of their claims were D84's work.
- [x] D84. Trim the task claims that are still over 1000 characters in `ROADMAP.md`: the rationale of the nine
  finished tasks that carried one — D6e, D9a, D27, D40, D60–D63 and D76b — moved to `docs/history/` and their
  ledger lines keep the claim and a link, which took the file from 19 lines over 1000 characters to 10.
- [x] D85. Rule where an unstarted task's brief lives: seven entries (D53, D46, D30b, D30c, D32, D33, D34)
  were 1.4–3.0 KB inside `ROADMAP.md` and held no evidence, so they were neither archives nor claims.
  Each now has `docs/tasks/<id>.md`, kept verbatim with its status, and the ledger keeps one line: the claim, the
  state and a link. `docs/AGENTS.md` states the rule — forward-looking, deleted when the task lands, because
  `history/` holds what was done. The same pass reflowed the ledger to the style contract: it was 56 126 bytes in
  238 lines, three of them prose paragraphs over 1000 characters; it is 551 lines now, with no line over 120
  characters or over 120 bytes, and the text is word for word unchanged, checked the way D78 checked the record. The
  byte half is not pedantry: an em dash is three bytes, so two lines sat at 116 characters and 122 bytes, which a
  character measure calls short and a byte measure calls long. No byte total is stated, because this sentence sits
  inside the file it would describe.
  [docs/AGENTS.md]
- [x] D78. Apply the style contract in `docs/AGENTS.md` to `docs/threat-model.md`: one sentence per line and every
  prose line under 120 characters, with the rulings and the content untouched. It had 21 lines over 1000
  characters and now has none; 168 lines were rewrapped and the text is word for word the same, checked by
  comparing the whitespace-normalized file before and after, because a wrap that adds or drops a word is the one
  failure this kind of edit has. What is over 120 now is 20 table rows, which the contract exempts, and one line
  whose content is a single `rg` command in a code span, which breaking would corrupt.
  Two references into the file moved with the reflow and were re-pointed: B7 is `:366`, and the
  `sources.list.d` sentence D86 quotes is `:231`, and the record also had one reference to itself:
the terminal row said escaping is D13 (`:152`), which is `:366` now.
  The quotation in D86 was a quotation of the code,
  never of the record, and it now says so.
  [docs/AGENTS.md]
- [x] D79. Rule the localization question: **v1 prints English only**. `docs/spec/localization.md` stays the
  post-v1 design and its 13 `(planned)` rows stay as they are: the index already counts them, so a reader who
  wants to know what ships reads the state column. D30a–D34, D31a–D31j, D32, D33 and D21 are deferred with it and
  keep their state; none is v1. Evidence: every `LOC-*` row is `(planned)` except the English half of `LOC-14`
  (the manual page, which ships), `src/` has no `l10n` symbol, and `Cargo.toml` has one dependency. The Goal now
  says so, which is what turns an omission into a decision.
  [SPEC: docs/spec/localization.md]
- [x] D80. Rule the TUI and `--refresh` scope: **the TUI stays in v1**, which the Goal already says, so D13 keeps
  it and D14–D19 stay queued behind it; D21 is deferred with the
  translations (D79). `--refresh` is not in v1 (D81), and `CLI-3` and `CLI-7` keep it
  failing as an unknown option, which is the normative state today and not a gap.
  The part that could not wait is what this entry came with: B7 deferred terminal escaping to D13, and the
  exposure it names is a plain root CLI run printing a mirror URL or a rejected entry verbatim — today, with no
  TUI involved. It becomes **D89**, unblocked and independent: the four live paths are in `docs/threat-model.md`
  and the record now points the mitigation at D89 rather than at the TUI.
  [SPEC: docs/spec/tui.md, docs/spec/cli.md]
- [x] D81. Rule the mirror-list cache (D28): **out of v1**. D28 closes as not planned, `pipeline.md` keeps its
  `(planned)` row, and `--refresh` stays an unknown option exactly as `CLI-3` and `CLI-7` require.
  Evidence: the cache buys nothing measurable today — one list page and one `InRelease` per run — while it would
  be the first thing the tool writes outside `/etc/apt` and `/var/backups/apt-scout`: a file that outlives the
  run, is read by a later run, and can be poisoned by whoever can write it. A new trust surface for a latency
  nobody complained about is the wrong trade for v1.
  [SPEC: docs/spec/pipeline.md]
- [x] D82. Re-point the stale `path:line` citations in `docs/threat-model.md` that predated the restructure:
16 distinct stale citations, 22 occurrences at 13 places in the record, re-pointed and each verified by the symbol
  on the cited
  line (`main.rs:861–862` is the `NO_COLOR` read, `:2510–2515` the non-root exit 3, `:3446–3448` the harness
  dispatch). Two sentences moved with their citations: the terminal row now names the newline-free `print!`
  prompt path (`main.rs:553`) beside `println!`, and the S16 bullet says that W10 and W11 add
  tmpfs-only mounts (`:123`, `:455`). Every citation in the file now resolves inside its target.
- [x] D86. Audit the `path:line` citations in `docs/threat-model.md` that the triage flags, against the code, not
  just their bounds: `scripts/citation-triage.py` compares the words of five characters or more in the unit that holds
  a citation with those of the cited line and the five either side of it, and prints the citations that share none.
  Every one was read here against the line it names, and all of them are correct: the flags are word mismatches, not
  drift. The record's sentence about `sources.list.d` (`docs/threat-model.md:231`) cites
  `src/sources.rs:653`, where the refusal is the string "not a directory; symlinks are not followed" inside an
  `issue: Some(...)` field, so the words that matter are not the words the triage compares.
  The unit matters. Reading one physical line at a time flagged 22 citations, and D78's reflow raised that to 65
  with no citation changed, because a wrapped fragment shares fewer words with the code than its sentence does.
  Reading whole paragraphs swung the other way to 12, because consecutive bullets have no blank line between them
  and a ten-bullet list became one unit: a coarser unit hides drift instead of inventing it. A unit is now a bullet,
  a numbered item, a table row or a paragraph, with its indented continuation lines, and it prints 22 over 19
  distinct targets on both the reflowed file and `develop`'s copy. All 22 are the citations audited by hand here.
  The printed location is the line that carries the citation, not the line that opens its unit, so a reader lands
  on the sentence rather than on the bullet's first line.
  Two of the four citations D87 had moved were in the first list before this branch fixed them, and two were not, so
  the triage catches some drift, not all of it, and a reader stays the instrument.
  A stricter check was built and abandoned: for each citation attached to a backticked name, require that name within
  five lines of the cited line. It flagged 5 of 32 named citations and all five were false, because an environment
  variable never appears in the code that reads it and a sentence listing two functions pairs the second name with
  the first citation. A check whose flags are mostly wrong teaches the reader to ignore it, so it was deleted rather
  than tuned.
  [docs/AGENTS.md]
- [x] D88. Decide whether `scripts/citation-triage.py` runs in CI, and where. It runs in the weekly
  `source-contract.yml` advisory, beside `check-sources.sh`: the same workflow and the same contract of
  advisory-never-required, with its output in the step summary rather than a second kind of issue.
  It is not a required check because the flag set is a triage: a required step would fail today on a list that is
  mostly correct citations, and a check that fails for the wrong reason gets switched off. What it buys is a weekly
  list written down, so drift is seen before an audit finds it. It catches two of the three places D87 moved and not
  the third, so a reader stays the instrument; D86 records that measurement.
  [.github/workflows/source-contract.yml]
- [x] D87.
  Audit the one process a root run spawns for its environment: `src/main.rs` ran `/usr/bin/dpkg --print-architecture`
  with the inherited environment, so a variable a user could set before `sudo` reached a process running as root,
  and the vector was the dynamic loader (`LD_PRELOAD`, `LD_AUDIT`, `LD_LIBRARY_PATH`): code execution in the root
  process. It was a compliance defect rather than a new rule, because the record already required the run to pass a
constructed environment to any child.
  The child is now built by `cleared_command` (`src/main.rs:2738`), which clears the
  environment and closes stdin the way the verifier does, and `a_cleared_command_starts_with_no_environment` runs
  `/usr/bin/env` through the same builder, asserting the output is exactly the one variable it sets: it fails when
  `.env_clear()` is removed, which was checked by removing it. A failing child, and a child that prints
  nothing, are now reported with their own message, status and a next step instead of arriving as an empty
  architecture that the ports arm would then describe as an unsupported CPU; neither failure path has a test, so
  that branch is held by review too. `docs/spec/platform.md` PLAT-3 states the
  requirement; the record says the children are cleared and that the run's own loader cannot be, since it runs before
  any line of the program. The test covers the builder, not the use site: nothing pins that `architecture()`
  calls `dpkg_command()`, and a second spawn written later would not be caught by it, so that wiring is held by
  review rather than by a gate, and the stdin half of the requirement is untested for the same reason: a builder that
  cleared the environment and inherited stdin would pass.
  [docs/spec/platform.md, docs/threat-model.md]
- [x] **D83 — DONE. All ten chapters are reviewed.** Move the rationale and the measurement
  evidence out of the requirement bodies in `docs/spec/`, because `docs/AGENTS.md` sends `why` to an ADR and evidence
  to `ROADMAP.md`. D76b left both in place deliberately, because three measured claims are what the
  parsers are tested against.
  Done: `pipeline.md` (measurements in [ADR-0005](docs/decisions/0005-mirror-list-and-freshness-measurements.md),
  merged as [#129](https://github.com/tdslot/apt-scout/pull/129) in `7fd0bdf`), `apply.md` with `output.md` (
  [ADR-0006](docs/decisions/0006-what-the-writer-refuses.md) and
  [ADR-0007](docs/decisions/0007-the-reports-two-faces.md)), both merged as
  [#130](https://github.com/tdslot/apt-scout/pull/130) in `5efd20c`, and `errors.md` (
  [ADR-0008](docs/decisions/0008-where-self-healing-stops.md), merged as
  [#132](https://github.com/tdslot/apt-scout/pull/132) in `f1da477`).
  The reasons moved out of those nine chapters are cited back from forty requirements:
  `APPLY-1`, `APPLY-3`, `APPLY-7`, `APPLY-14`, `RESTORE-1`, `OUT-2`, `OUT-5`, `OUT-6`, `OUT-7`, `OUT-8`,
  `ERR-3`, `ERR-4`, `ERR-5`, `PLAT-1`, `PLAT-2`, `NFR-1`, `NFR-4`, `NFR-10`, `PIPE-1`, `PIPE-3`, `PIPE-6`, `PIPE-7`,
  `PIPE-8`, `LOC-3`, `LOC-4`, `LOC-6`, `LOC-7`, `LOC-8`, `LOC-14`, `TEST-1`, `TEST-2`, `TEST-3`, `TEST-11`, `CLI-3`,
  `CLI-7`, `CLI-21`, `CLI-23`, `CLI-25`, `TUI-14` and `TUI-15`.
  One of the forty is not this pass's: `NFR-1` cites
  [ADR-0015](docs/decisions/0015-why-the-tls-provider-is-aws-lc-rs-and-carries-a-c-build-step.md) for the
  TLS provider, recorded by D101, so the count moved from thirty-six by that decision and not by a chapter review;
  `TUI-14` and `TUI-15` arrive with
  [ADR-0016](docs/decisions/0016-why-a-tui-key-acts-only-on-what-the-screen-shows.md) in D16b's spec pass, which
  moved it from thirty-seven; `TEST-11` arrives with
  [ADR-0017](docs/decisions/0017-why-the-fixture-launch-is-a-compiled-in-answer-set.md) in D16d's spec pass, which
  moved it from thirty-nine.
  `platform.md` (the Pop!_OS rewrite in
  [ADR-0001](docs/decisions/0001-pop-os-security-suite-split.md), the codename order in
  [ADR-0008](docs/decisions/0008-where-self-healing-stops.md), merged as
  [#134](https://github.com/tdslot/apt-scout/pull/134) in `6493348`).
  `non-functional.md` (the exit-code vocabulary and the date boundary,
  [ADR-0009](docs/decisions/0009-exit-codes-and-the-date-boundary.md), merged as
  [#136](https://github.com/tdslot/apt-scout/pull/136) in `e5086af`).
  `localization.md` ([ADR-0010](docs/decisions/0010-why-the-locale-layer-is-shaped-this-way.md), merged as
  [#140](https://github.com/tdslot/apt-scout/pull/140) in `0b9c250`).
  `testing.md` ([ADR-0011](docs/decisions/0011-why-the-tests-are-shaped-this-way.md), merged as
  [#145](https://github.com/tdslot/apt-scout/pull/145) in `705d6d1`).
  `cli.md` ([ADR-0012](docs/decisions/0012-why-the-command-line-is-shaped-this-way.md)) and `tui.md`, which carries no reason
  marker at all, so it has nothing to move. Both merged as [#147](https://github.com/tdslot/apt-scout/pull/147) in `bb2d719`.

  Acceptance: every `because`, `so that`, `Verified from`, `Measured` and dated observation inside a
  requirement is either cited as `ADR-####` or moved to a ledger entry, and no requirement is left
  without the fact it needs to be testable. No behavior change. [docs/AGENTS.md, SPEC: docs/spec/AGENTS.md]
- [x] **D93 — DONE as [#159](https://github.com/tdslot/apt-scout/pull/159), found by the security audit of
  [#154](https://github.com/tdslot/apt-scout/pull/154).** The
  `--verbose` rejection listing printed `Reject::label()` without `escape::control_free`, while the TUI's refused
  rows escaped it. Latent, not live: `Reject::Other` is built as `format!("HTTP {code}")`, which is numeric
  today, so the string carried no mirror text yet — but it was the one place where a future label change would put
  an unescaped mirror-controlled string into a listing that root can print. `Reject::label()` is the escaping
  boundary now: it runs `control_free` over `raw_label()`, so the grouped section, the `--verbose` listing and the
  TUI all read one escaped value, and `tui_rejected` stopped escaping the label a second time. `ESCAPE_SITES`
  stays **40** because one call site moved rather than grew, and `the_rejection_label_escapes_what_the_probe_composed`
  pins it — the test fails if the call is removed. [SPEC: docs/spec/output.md, docs/spec/non-functional.md]

- [x] **D94 — DONE as [#158](https://github.com/tdslot/apt-scout/pull/158), from issue
  [#151](https://github.com/tdslot/apt-scout/issues/151).** A Team Cymru TXT answer may
  arrive with DNS zone-file comment lines before the record, and both readers took the first field of the first line,
  so `;;` became the AS number. The answer parser now reads the first line that is not a comment and the check script
  does the same in `awk`; the parser test pins the comment case and fails without it. [SPEC: docs/spec/pipeline.md]

- [ ] **D95 — OPEN, found while running the Docker matrix on 2026-12-05.** `scripts/docker-test.sh` has no
  internal watchdog: `timeout N bash scripts/docker-test.sh` kills the shell but not the `docker run` children it
  started, so a bound hit leaves the script running and the caller gone. Twice today a run outlived its own bound by
  20 minutes. Fix: the script records each step's start and aborts itself past a per-step ceiling, cleaning the
  container it started; then a bound hit is the script's own verdict instead of the caller's guess. [SPEC:
  docs/spec/testing.md]

- [x] **D101 — DONE as [#185](https://github.com/tdslot/apt-scout/pull/185), merged `a8b113f`.** The human ruled the
  TLS provider: `ureq = "3.6"` with its `rustls` feature, which puts the provider on `aws-lc-rs` and accepts the
  `cmake`-driven C build in `aws-lc-sys` in exchange for hybrid post-quantum key exchange
  ([ADR-0015](docs/decisions/0015-why-the-tls-provider-is-aws-lc-rs-and-carries-a-c-build-step.md)). `NFR-1` names
  the provider, refuses a second C or C++ build surface and names `scripts/check-c-surface.sh` as its check;
  `SPEC.md`'s row for `NFR-1` is unchanged, because the requirement's first sentence did not move.
  The ruling reverses the intent of [#184](https://github.com/tdslot/apt-scout/pull/184), a C/C++ ban with `ring`
  as the only exception: it closed unmerged, nothing of it reached `develop`, and what it would have refused is
  what this ruling grants — for one crate and no other.
  Evidence on `aecd843`, whose `Cargo.lock` carries `ureq 3.6.0`, `aws-lc-rs 1.20.0`, `aws-lc-sys 0.48.0`,
  `cmake 0.1.58` and `rustls 0.23.49`: `cargo build --locked` exits 0, `cargo test --locked` 387 + 7 pass, and
  `cargo deny check` passes with the three OpenSSL bans untouched and no `aws-lc` ban. The gate itself:
  `scripts/check-c-surface.sh` exits 0 with five PASS lines, and it also has a recorded red run — with
  `ureq = "3.5.1"` and the lock stepped back to `3.5.2`, checks 1, 2 and 3 fail and check 1 names `ring` as the
  crate outside the allowlist, so the gate is not a green that cannot go red. `python3 scripts/check-docs.py
  origin/develop` exits 0, and `scripts/docker-test.sh` reports 49 PASS and no FAIL or SKIP on `f626444`. The
  result stands for this head because no commit after that one touches a `.rs` file or a build file, the only
  file among them the matrix could run is `scripts/check-c-surface.sh`, and `scripts/docker-test.sh` never names
  it — a claim that stays true without a commit count to keep up to date.
  The threat model carries the ruling the security review asked for: `docs/threat-model.md` B9 accepts the C build
  surface as a build-time anchor of the root binary, with the controls that bound it and the residues they leave,
  on the human's approval of 2026-12-13.
  [SPEC: docs/spec/non-functional.md]

- [ ] **D102 — PENDING, opened by an external change; evidence, not work.** Re-measure the hybrid group against
  the Ubuntu CDN — `openssl s_client -connect archive.ubuntu.com:443 -tls1_3 -groups X25519MLKEM768:X25519` — and
  record whether it is offered. It is not offered today: the server answers `Peer Temp Key: X25519, 253 bits`, so
  `apt-scout`'s post-quantum support is dormant readiness rather than a protection (ADR-0015). When the CDN offers
  the group, confirm that `apt-scout`'s own TLS handshake uses it. The client needs no change for that — the
  provider's default group list already puts `X25519MLKEM768` first — so the item should close with a measurement
  and no diff; if the handshake does not use the group then, that is a defect and its fix is its own task.
  [SPEC: docs/spec/non-functional.md]

- [ ] **D103 — PENDING, opened by the security review of [#185](https://github.com/tdslot/apt-scout/pull/185).**
  `aws-lc-sys` vendors C, so a memory-safety or TLS-verification CVE in AWS-LC can reach a root-run binary through
  a crate version bump, and RustSec may not carry it as a crate advisory at all, which leaves `cargo deny check
  advisories` partial. The response obligation: watch `aws-lc-sys` and AWS-LC's own advisories on every
  `Cargo.lock` change and on a regular cadence, and treat a response as decided before the next release — a bump to
  the fixed version, or a pin away from the crate, never a chore deferred past it. `docs/threat-model.md` B9 and
  Appendix B cite this item from the privilege-boundary record.
  [SPEC: docs/spec/non-functional.md]

- [ ] **D104 — PENDING, opened by the security re-audit of [#185](https://github.com/tdslot/apt-scout/pull/185).**
  B9 states that the container compiling the C is chosen by `cross` itself, that neither workflow names an image
  or a digest, and that `taiki-e/install-action@v2` floats on a major tag, so a new image reaches the shipped
  artifact with no diff in this repository. That risk is stated and owned by nobody: no ledger item decides
  whether to pin the image, and no check observes it. This item is that decision, made before the next release,
  not carried silently by the threat model: pin the container by digest in a `Cross.toml` or in the workflow, and
  pin `taiki-e/install-action@v2` by commit SHA because it is what decides the `cross` version and therefore the
  image — or record why each float stays acceptable.

- [x] **D105 — DONE as [#190](https://github.com/tdslot/apt-scout/pull/190), squash-merged as `e2e8e84`.** The
  threat model's TUI section
  described the TUI of two milestones earlier: section 0 item 4 said it "writes nothing, so terminal input still
  reaches no decision, path, byte or exit code", B7 said "`src/tui.rs` is read only", and B7's selection bullet
  said the checked set held row indices. D16a gave the TUI a writer seam and D16b moved the checked set to mirror
  identities, so all three were false, and the record is what a security review reads instead of the code. The
  three passages were replaced in place, with the citations the code now has (`src/tui.rs:162-168`, `:294`,
  `:370`, `:1917`). The same PR carries the ownership change the user directed: a ruling, the S1–S17 acceptance
  set or the closure of an open design gap may now be approved by an Oracle audit, provided it names the ruling,
  shows the old and the new text side by side, and is recorded here — while five lowering acts stay the user's
  alone (weakening an S-ID, narrowing a section 3 boundary, adding a boundary the record does not hold,
  contradicting a ruling, and lowering any other stated control such as an Appendix B risk or a section 5
  validation). The count went from four to five during review: the four left Appendix B and section 5 with no
  human gate, and "a privileged surface" was narrower than the "any added boundary" rule it replaced. That
  enumeration is the sentence two security rounds demanded, the first having found that an agent chain could
  otherwise write a relaxation, dispatch the audit and quote it. The audit also found further places that called
  the TUI read only, beyond the three this item started from: section 0 item 3, the A10 asset row, the
  `src/tui.rs` module header and two phrases of ADR-0012. The sweep is the whole record, the module and the
  decision records, not the section the item started from. Pinned counts held — nine numbered `7.x`
  rulings, three `G` rulings, nine boundary sections, "Twelve rulings" once — no gap carries the
  `OPEN — needs a human ruling` marker, and `check-docs` is `failures 0`.
  [SPEC: no requirement changed; docs/AGENTS.md ownership and its mirror bullet in the root AGENTS.md,
  docs/threat-model.md section 0 items 3–4, A10 and B7, docs/decisions/0012, and the `src/tui.rs` module doc]

## Change log

Historical log: [docs/history/change-log.md](docs/history/change-log.md).
