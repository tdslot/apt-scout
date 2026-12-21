# Testing

- `TEST-1` An assertion MUST compare a value with an expectation that does not derive from the same expression
  as the value.
  A test whose expected side cannot differ from the produced one proves nothing (ADR-0011).
  A test written or changed is therefore shown to fail when the code it covers is broken — mutate
  that code, watch the test report the failure, restore it — or the PR states why no such mutation
  can exist.
- `TEST-2` Unit tests (`#[cfg(test)]`) MUST cover pure logic on fixtures: `os-release`, Launchpad HTML,
  `mirrors.txt`, `InRelease` dates, freshness, ranking, read-only apt source inventory/parsers, and
  D8 source rewrite output/round trips.
  Saved fixtures come from real responses; the Launchpad page's shape and size are measured in
  ADR-0005, and a trimmed copy keeps at least two countries and every status value seen.
- `TEST-3` Docker integration tests MUST run inside disposable real Ubuntu images, and MUST include
  offline cases and live-network smoke cases.
  The live cases MUST be manual and MUST never be part of CI; they need internet.
  The matrix MUST cover 20.04, 22.04, 24.04 and 26.04, whose source formats ADR-0011 records
  with the date they were measured.
  Fixtures for verification live in `tests/fixtures/signed/`: the real `noble-updates` `InRelease`,
a tampered copy of it, and the Ubuntu archive keyring.
A forged body is built in the test from the signed fixture by prefixing a `Date:` line, so the
regression proves all three facts at once: the prefix verifies under `gpgv`, the signed-region parse
yields no date for it, and read-only ranking still uses the displayed date.
Unit tests that need a real `gpgv` and keyring skip when `/usr/bin/gpgv` or the archive keyring is
absent (developer hosts), and the Docker cases are the end-to-end proof of the positive path.
Releases whose reference `InRelease` returns 404 are handled by the exit-4 rule in `pipeline.md` step 8.
`focal-updates` was still receiving updates on 2026-11-11 (`Date` 2026-11-11), so freshness stays
meaningful for 20.04; keep a focal fixture. `i386` is in scope but covered by fixtures only (no i386
image).
The `amd64` images are used (`--platform linux/amd64`); on Apple Silicon they run under emulation,
slower but equivalent.
Current Docker tests cover distro detection, read-only inventory/early stop, live mirror ranking,
the missing-`gpgv` case (every signature reads `unavailable (<reason>)` while ranking and the exit
code stay usable), one live case that requires a real `verified` reference and at least one
`verified` mirror row after installing the two `.deb` dependencies, because a base image is not a
package install, and the restore cases W27–W33, which reach the flag the user types against a backup
a real write made, including the interactive confirmation answered both ways.
Later source-write milestones MUST test rewrite, backup, atomic write, `--restore` and error
messages inside disposable containers with isolated `/etc/apt`; the restore cases are W27–W33 in
`scripts/docker-test.sh` (a positive restore after a real write, a second restore refused, a
non-root run that opens no backup, a tampered copy, a target replaced behind the backup's back, and
the confirmation answered `y` and `n` on standard input). W34 runs the TUI's own write path through
the seam its confirmation uses, so the one privileged surface the TUI has is exercised in a container
and not only by unit tests.
Network answers in automated tests are otherwise injected from fixtures.
- `TEST-4` (planned) Localization MUST be tested in two layers, and a catalog MUST ship only when both
  pass.
  In-process, over the files the binary carries: every `locales/*/main.ftl` parses (a failure names
  the file and position), the compiled catalogs load, the shipped set the binary reports equals the
  set of locale directories, every English message id exists in every shipped locale with the
  missing ids listed on failure, placeholder parity per message, a `#` comment on every message,
  every plural category the language's CLDR rule can return, the mapping table (`lt_LT.UTF-8` to
  `lt`, `de_AT.UTF-8` to `de`, `zh_CN.UTF-8` to `zh-Hans`, `zh_TW.UTF-8` to English, `zh_Hans_*` and
  `zh_Hant_*` by script, `C`, `POSIX`, empty and unset to English, an unshipped language to
  English), the width function against its fixture table, and the literal gate that refuses a
  printed sentence outside `src/l10n.rs`.
  The completeness gate's discriminating power over English-tied ids is shown in the same layer:
  from the first translated catalog on, renaming one English id MUST fail the completeness gate for
  every shipped locale other than English, naming the id as missing.
  In a container: the read-only CLI and a root write run each executed twice against the same
  fixture image, once under `LANG=C` and once under a shipped locale, compared on exactly four
  things — the exit code, the bytes of the container-local `/etc/apt` tree, the backup manifest's
  bytes for the write pair, and the harness tokens — with the printed display text the only thing
  allowed to differ.
  The root pair is the write path's evidence; the read-only pair says nothing about it.
  A pair whose two runs print the same text is two copies of one run — with English as the only
  shipped catalog it passes whatever the write path reads — so the pair discriminates only from the
  first translated catalog on, whose own entry carries the same four comparisons and requires the
  translated run to print that locale's text.
  Neither pair is claimed to cover a path its fixture does not reach.
- `TEST-5` One script (`scripts/docker-test.sh`) MUST run the container tests on the developer's machine
  only, and CI MUST NOT run Docker tests (CI builds and runs static checks).
  The write cases run against the container's own `/etc/apt`, with no path override of any kind:
  there is no runtime override, because the writer reads no environment variable, and, once those
  cases land, the write entry point they use MUST exist only in a build compiled with the test-only
  `apt_scout_write_harness` cfg, which `scripts/docker-test.sh` MUST set with a build flag passed to
  that crate's own compilation when it builds that binary, and a release build MUST NOT set it.
  The toolchain inside its build container comes from the published `rustup-init` binary checked
  against the `.sha256` served from the same origin, never from a script piped into a shell: the
  container has the checkout mounted read-write, so the content it executes MUST be verifiable.
  CI compiles that cfg build as well, so the file cannot rot unseen: the `check` job runs clippy a
  second time with `RUSTFLAGS=--cfg apt_scout_write_harness`, and a deliberate syntax error in
  `src/harness.rs` is reported by that pass and by no other.
  Run it before opening a PR that changes `.rs` files or build configuration, and state the result
  in the PR.
  TUI milestone additionally requires a laptop launch against the fixture data `TEST-11` defines, for user visual
  inspection, followed by runtime checks in local Ubuntu Docker emulation; visual acceptance requires explicit user
  confirmation.
- `TEST-6` Pop!_OS MUST be tested in an Ubuntu 22.04 container with the real `pop-default-settings` package
  downloaded from `apt.pop-os.org` (pinned by file checksum in the test fixtures, downloaded once
  and cached; the download is a test setup step, not a test of the live service): its `os-release`
  and the deb822 `system.sources` template from its `postinst` are the fixture.
  Linux Mint MUST be covered by its documented `os-release` (`ID=linuxmint`, `VERSION_CODENAME=wilma`,
  `UBUNTU_CODENAME=noble`) in a container.
  Neither is a full installation, only the files this tool reads and writes.
- `TEST-7` Live-network smoke tests (real Launchpad, geo sources) MUST be manual and MUST never be part
  of CI, because they are rate limited and flaky.
- `TEST-8` (planned) Man-page verification MUST check `man/apt-scout.1` formatting (for example with
  `mandoc -Tlint`) and MUST confirm `man apt-scout` renders in a disposable Ubuntu container.
  Every example MUST match `--help` and the implemented CLI; a planned flag MUST NOT be documented as
  available.
- `TEST-9` Every call site that rewrites a control character MUST be pinned by a test, and the count of
  those sites MUST be asserted by a test rather than stated in prose, so a new site fails the suite until it is
  either covered or recorded as carrying no text the run did not author.
- `TEST-10` A container case MUST prove that a control character in a mirror URL reaches the terminal as
  visible text: a `--cfg apt_scout_write_harness` build MUST serve a list whose URL carries one, print what the run
  says about it, and the case MUST fail on a raw control byte in that output. `mirrors::validate_url` rejects such
  a URL before it is probed, so the case proves the escaping at the print site and not the rejection.
- `TEST-11` A fixture launch MUST render its scene through the production renderer, and one command MUST
  reproduce every capture of it.
  The launch MUST be built with the test-only `apt_scout_offline_demo` cfg, which `scripts/tui-demo.sh` MUST set with
  a build flag passed to that crate's own compilation, and a release build MUST NOT set it; `build.rs` MUST declare
  the name, for the reason it declares `apt_scout_write_harness` (ADR-0017).
  That build MUST say what it is: its `--version` line MUST name the fixture launch and MUST NOT read as a release
  line, because the artifact answers every request from compiled-in constants instead of the network.
  That build MUST carry its answers in the binary or under `tests/fixtures/tui/`: the mirror list page, the reference
  `InRelease`, every candidate's `InRelease` and sample, and the geolocation sources, whose answer MUST be a failure
  and never an address, because an address sends the run to Team Cymru over plain DNS and no `Fetch` can answer it.
  It MUST read no environment variable and no path for those answers, MUST answer a URL its scene does not carry
  with an error, and MUST still read the `/etc/apt` it is given, so no build gains a path override (ADR-0017).
  A plain build MUST carry neither the fixture nor the cfg, and a unit test MUST assert the cfg is off in one.
  The scene MUST hold a host long enough to be clipped, a country name carrying a wide character, a country name
  carrying a control character, accepted rows and at least one refused row with its reason, and it MUST be authored
  rather than a saved response, because one screen has to carry all of those at once.
  The manifest MUST name what the scene does not reach — no geolocation answer, no AS lookup and no locale — so a
  gap the run already carries is not read as a defect the inspection found.
  `scripts/tui-demo.sh --capture-all` MUST write every capture in one run, under
  `/tmp/apt-scout-captures/<revision>/`: `wide` at 160x50, `medium` at 120x40, `compact` at 80x24, `monochrome` at
  100x30 with `--no-color`, `undersized` at 30x8, which MUST show the line TUI-14 requires instead of the dialog,
  `nonroot-confirm` at 120x40, where `Enter` on the confirmation prints the `sudo` line and the run exits 3, and
  `root-write` at 120x40, where `Enter` writes, the capture shows the backup directory the write created, and the
  refresh report block — the command, its status and its output — appears after the alternate screen has exited,
  with the run still exiting 0 (Apply).
  The `nonroot-confirm` capture MUST carry no refresh report, because a non-root run never refreshes.
  The same run MUST capture the dialog button rows: `confirm-root` at 120x40, which leaves the root
  confirmation open with `[ OK ]` focused; `confirm-compact` at 80x24, which leaves the non-root
  confirmation open at the compact size; `confirm-cancel` at 120x40, which shows `[ Cancel ]` focused;
  `help-compact` at 80x24, which leaves the help dialog with `[ Close ]`; `monochrome-confirm` at 100x30
  with `--no-color`, which shows the focused button's `▸` mark without colour; and `root-result-compact`
  at 80x24, which leaves the Result dialog with `[ Close ]` and the refresh report after the write.
  Each dialog capture MUST show the two-cell inner padding, the button row above the footer and the `▸`
  mark on the focused button, and a confirmation capture MUST show the button row only where the plan
  fits the frame.
  The `root-write` capture MUST NOT assume that `apt-get` exits non-zero under `--network none`, because APT can
  report fetch warnings and exit 0; it asserts the report block's shape and its position after the alternate
  screen exits.
  The failure policy of a failed refresh MUST be proven by unit tests with a synthetic outcome and a harmless
  failing fixed-path program, never by a live `apt-get`.
  The confirm captures MUST be taken on a terminal tall enough for the whole plan, because a plan the frame cannot
  hold is exactly what makes `Enter` inert (TUI-14); the size of that frame is a property of the scene, so the check
  MUST fail rather than pass when the plan stops fitting it.
  Keys MUST be pressed only once the table exists: a run drops the input queued before it started working
  (TUI-10), so a capture that writes its keys at launch proves only that the run ignores them.
  The confirming `Enter` MUST arrive after the confirmation dialog is on screen: drawing that dialog drains the
  events already queued and drops an `Enter` that arrives while the frame is drawn, because the dialog arms only
  on an empty queue (TUI-10), so a capture that writes both presses in one burst proves only that the second one
  was dropped.
  Each capture MUST be taken on a pseudo-terminal whose size was set with `stty` and recorded beside it, and `stty -g`
  MUST be recorded before the launch and after it exits, so the two equal strings are what prove the terminal was
  restored (TUI-11).
  A capture MUST be checked against the picture and not the byte stream: it is a cell diff, so one phrase can be
  split between two cursor moves and a reader looking for a contiguous string in the raw bytes misses text that is
  on the screen. Beside each capture the run MUST write its last screen as text, reconstructed by position, so a
  reader without a terminal can see the same picture the check asserted on.
  The reconstruction MUST honour the alternate-screen switch: the grid is cleared on `?1049h`, because an
  alternate screen starts blank, and the cells left on `?1049l` are the ones the capture's keys acted on rather
  than the earlier screen resurrected. Without that rule the working screen the run drew before the table is merged
  into the table's rows and the text beside a capture shows cells the person never saw together.
  The reconstructed glyphs of the whole capture, working screen included, MUST NOT spell the app's own SGR as text:
  a literal `\x1b[` followed by digits and semicolons and `m` anywhere among them MUST fail the check, so a phase
  line that reached the screen already escaped is caught.
  The reconstructed glyphs MUST NOT spell a backslash-hex escape for a control character: the fixture's
  control-character country name MUST be drawn with the placeholder `␛`, and a literal `\x` followed by two
  hex digits in the glyphs MUST fail the check.
  On the table's reconstructed screen the check MUST also read the rows above the first section line, the banner
  the frame opens with, and fail on text left there that the frame did not write: only the wordmark mask, the
  border glyphs and the clip mark, the words the frame draws on those rows (`APT SCOUT`, the identity line, the
  badge, the host count) and a short run of digits and marks are allowed, so a fragment of an escape sequence -
  a `;`, a `[`, a `\` or a run of colour numbers - fails the check.
  The dialog captures draw the table frame behind the dialog box, so they are judged on their banner rows as the
  table captures are; a capture that draws no section line has no banner rows to judge and is judged by the
  escape-spelling rule alone.
  A dialog capture MUST show the box centred: its top and bottom border, its title on the top border, its key
  row inside the border, and at least one frame cell outside the box on each side, and it MUST fail when the
  dialog fills the frame.
  The check MUST NOT add a container image or a release-gate step.
  The directory MUST hold a manifest naming the revision the binary was built from (`git rev-parse HEAD`), the branch,
  whether the tree was dirty, the binary's `--version` line, the commands, and each capture's size, uid, keys, exit
  code and restoration result; the captures MUST live under `/tmp` and MUST NOT enter the repository.
  The launch MUST run with no network and no write outside its container: a non-root uid against a read-only fixture
  directory, and the one root case as root inside a disposable `--rm` container whose `/etc/apt` was copied from that
  read-only mount, so no host directory is ever a write target and no container is left behind.
  A capture is not visual acceptance.
