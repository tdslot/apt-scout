# apt-scout

Find a fresh, fast Ubuntu archive mirror and point apt at it. `apt-scout` does what `nala fetch` does without installing nala: it loads the Launchpad mirror list, probes candidates for freshness, speed and signature status, ranks them, and either recommends one mirror or rewrites the apt sources to use it. One static binary, no Python and no runtime to install.

## What it is

A mirror run reads `/etc/apt/sources.list` and the regular `*.list` and `*.sources` files under `/etc/apt/sources.list.d/`, and changes only the URI token of a line whose host and path the mirror list names. It asks once, copies every file it will replace into a backup, and then replaces each file atomically, one at a time, keeping its mode and owner. The plain run never runs `apt update`, and a root `--tui` run runs it itself only after a write has landed, the Result screen was drawn and left, and the terminal is restored; a non-root run and `--restore` neither suggest nor run it. It never touches `security.ubuntu.com`, a PPA, a third-party repository, `ports.ubuntu.com` or a `mirror://` line, and it does not work on Debian.

## Requirements

- Ubuntu 20.04, 22.04, 24.04 or 26.04, or a derivative such as Pop!_OS or Linux Mint: `ID` or `ID_LIKE` in `/etc/os-release` must name ubuntu. The container matrix runs those four releases, and a Debian image as the case that must be refused with exit status 4.
- `amd64` or `i386`. Every other architecture installs from `ports.ubuntu.com`, which has no mirror to choose from, so the run stops with exit status 4 and changes nothing.
- `gpgv` and `ubuntu-keyring` for the `-updates` `InRelease` signature check. The `.deb` depends on both. Without them a run still ranks mirrors, every `verified` cell reads `?`, and no write is allowed.
- Root, for a write. A mirror run under any other uid gets the same discovery and ranking, a recommendation, and the one `sudo` line to copy; `--restore` needs root for the read of the backup as well as for the write.

## Install

The `.deb` is the short path:

```sh
sudo apt install ./apt-scout_<version>_amd64.deb
```

It installs `/usr/bin/apt-scout` and the manual page at `/usr/share/man/man1/apt-scout.1`, so `man apt-scout` resolves, and it pulls in `gpgv` and `ubuntu-keyring`.

One `.deb` serves every supported release. The binary is linked against musl, so it has no `libc6` dependency and no glibc ABI to match, and `gpgv` and `ubuntu-keyring` keep the same names and paths from 20.04 to 26.04. The split is by architecture (`amd64` today, `arm64` later), never by release: the Docker matrix over `ubuntu:20.04` through `ubuntu:26.04` is the compatibility evidence — two builds, two digests, the same pair green in each image.

The release tarball holds the binary, the two licences, this file and the manual page:

```sh
tar -xzf apt-scout-v<version>-x86_64-unknown-linux-musl.tar.gz
sudo install -m 0755 apt-scout-v<version>-x86_64-unknown-linux-musl/apt-scout /usr/local/bin/
sudo install -m 0644 apt-scout-v<version>-x86_64-unknown-linux-musl/apt-scout.1 /usr/share/man/man1/
sudo apt install gpgv ubuntu-keyring
```

Install the two packages yourself with the tarball: nothing declares them for you, and without them no write is allowed.

From source, with a stable Rust toolchain (edition 2024) plus `cmake` and a C toolchain: the TLS
provider is `aws-lc-rs`, and `aws-lc-sys` builds its C through `cmake` (ADR-0015). Without `cmake` the
build stops in `aws-lc-sys`, so `apt install cmake build-essential` or their equivalents first.

```sh
cargo build --release --locked            # target/release/apt-scout, linked against the host
scripts/docker-test.sh --build-only       # target/docker/apt-scout-plain, static amd64
scripts/build-deb.sh                      # dist/apt-scout_<version>_amd64.deb
```

`scripts/build-deb.sh` stages that static binary, this README and, when `man/apt-scout.1` exists, the manual page, then builds the archive with `dpkg-deb` — on the host, or in an `ubuntu:24.04` container when the host has no `dpkg-deb`. It reads the version, the maintainer, the synopsis and the dependencies from `Cargo.toml` unless you pass a version as its argument, carries the MIT licence text in `usr/share/doc/apt-scout/copyright`, generates a `changelog.gz` from that version, needs Docker for the container path a Mac has to use, and takes `--binary <path>` to package a binary from anywhere else, so CI can produce the release package with this script.
The published release runs this same script: `.github/workflows/release.yml` builds the static binary with `cross` and calls `scripts/build-deb.sh --binary target/x86_64-unknown-linux-musl/release/apt-scout`, so the package on the release page is the package the repository tests, carrying the same five contents and the same assertions. One builder, not two.

## Quick start

```sh
apt-scout                                  # non-root: the ranked table and a recommendation, nothing written
apt-scout --list --verbose                 # the same, plus the proof behind every row
sudo apt-scout                            # back up, ask once, then rewrite the sources
sudo apt-scout --yes                      # unattended: no prompt
sudo apt-scout --country DE               # choose the country instead of detecting it
sudo apt-scout --any                      # rank every country's mirrors together
sudo apt-scout --restore                  # put the newest backup back
```

A non-root mirror run never writes. It prints the recommendation and one line, `sudo apt-scout` with the flags of that run, and exits 3, so the preview and the write are the same command with `sudo` in front. A non-root `--restore` prints only `sudo apt-scout --restore` and exits 3 before it opens the backup, and `--list` is the exception that writes nothing for any uid and exits 0.

## How a run works

1. Read `/etc/os-release` for the Ubuntu family and the codename, and `/usr/bin/dpkg --print-architecture` for the architecture.
2. Detect the server's country and AS from optional third-party sources, unless `--no-geo`. If no country can be found, the run asks for `--country`, or for `--any`, which needs no country at all.
3. Load the mirror list: Launchpad first, then `mirrors.ubuntu.com/<CC>.txt` for the country. The first valid answer wins and the report names the source it used.
4. Pick candidates: the run's own country, or every country when `--any` is given; drop duplicates and, with `--https-only`, the `http` entries; cap the set at 30 — the first 30 the list names for a country run, the 30 with the fastest declared link speed for `--any`. If every candidate in the run's own country is unusable, widen once to every other country's mirrors from the list already loaded and say so in one `note:` line; a list that names only one country cannot widen.
5. Read the reference: the `Date` and the signature status of `<codename>-updates/InRelease` on `archive.ubuntu.com`. That is the freshness baseline a mirror is measured against.
6. Probe each candidate in parallel: its `-updates` `InRelease` in full for the date and the signature, a cheap read of its `-security` `InRelease` for information, and a 1 MiB sample of `Packages.xz` for throughput; time to first byte is the latency.
7. Reject what cannot be used: unreachable hosts, non-200 answers, a missing or unparsable `Date`, a sample that is not an xz file, and a mirror more than 24 hours behind the baseline.
8. Rank: smallest lag first, then throughput, then latency, with a same-AS mirror within 20% of its group's fastest taken first.
9. Write or recommend. A root run builds the plan, confirms once, backs up and writes; any other uid gets the recommendation and the `sudo` line.

## What the output means

The report is one block, printed once when the probing and the ranking are done:

- the identity line — `apt-scout <version> · Ubuntu <release> (<codename>) · country: <name> (<source>)`;
- `Sources`, the directory scanned, then one line per file and per URI it holds, with `rewrite` or `skip`, the line number, the host and, when skipped, the reason, `no active entries` for a file it read and found nothing to act on in, and `no apt source files found` when `/etc/apt` holds none;
- the context line, `mirrors:` naming the list source and `reference:` naming the freshness baseline;
- `Ranked`, with the legend and the table, and `Detail` in a `--verbose` run only: the facts behind each row;
- `Recommendation`, the chosen mirror with its reason, then `Planned change` in the runs that plan one, `--list` and a root run: the diff a write would make, or the note that the sources already point at the chosen mirror;
- `Rejected`, only when something was rejected: each class of reason with its count and the hosts.

A non-root mirror run prints no `Planned change`, because it plans no write: its report ends after `Recommendation` — or after `Rejected`, when something was rejected — and the `sudo apt-scout …` line follows the report instead. `apt-scout --list` is the run that shows the diff and writes nothing.

The table's columns are named for what they measure:

| Column | Meaning |
| --- | --- |
| `behind` | How far the mirror's `<codename>-updates` package lists trail the freshest date the run knows, in minutes; `0m` means up to date. It is freshness, never network latency, and the 24-hour limit is applied to this number. |
| `speed` | Throughput measured on a 1 MiB range request, in MB/s. |
| `latency` | Round trip to the first byte of the mirror's `-updates` request; it is never freshness. |
| `verified` | The `-updates` `InRelease` signature: `yes` when `/usr/bin/gpgv` accepted it with the Ubuntu archive keyring, `no` when the file was readable but unsigned, altered or signed by an unknown key, `?` when the check could not run at all. Only `yes` may authorize a write. |
| `notes` | `redir:<host>` when the mirror answers with a redirect to another host; a host that does not fit is cut and ends in `~`. The column is left out when no shown row has a note. |

A `--restore` run prints none of this: its own block is described under Backups.

The default report is the decision and `--verbose` is the proof: `-v` adds each row's AS number and its `same`/`diff`/`unknown` match with the server, the server's AS on the context line, each row's country and resolved address, both pocket dates in full with the `-security` lag, the exact signature status, the redirect host uncut, and the full text of every rejection reason — and it changes no decision, no ordering and no byte written.

While it works, a run shows one line on stderr, rewritten in place and only when stderr is a terminal: `loading the mirror list`, `verifying the reference`, `probing <n> mirrors… <done>/<total>`, `ranking`, then a summary such as `done — 4 usable, 0 rejected in 3.1 s`. The report itself is never split by it.

Colour is display-only and terminal-only: it appears when stdout is a terminal and neither `NO_COLOR` (any value, the empty one included) nor `--no-color` is set, so the report a capture holds is the same words without the colour escapes. Colour governs the report only: the progress line's erase sequence is not colour, so a run with colour off still redraws that one stderr line on a terminal. The accent is Ubuntu orange, `#E95420`: the identity line and every section heading carry it bold, `1;38;2;233;84;32` or `1;38;5;166`, while the spinner's Braille frame carries it at plain weight. The weight separates structure from failure — the 256-colour orange sits close to the red of a rejection and a terminal draws bold as the bright variant — and the spinner keeps the plain form the accent was asked for. The colour part of the accent's escape is `38;2;233;84;32` when `COLORTERM` reads `truecolor` or `24bit` and the 256-colour cube's `38;5;166` otherwise, because a terminal without truecolor ignores or misdraws `38;2` instead of refusing it. The tables, the diff lines and the progress text keep their own inks: green `yes` and `+`, yellow `no` and `?`, red rejections and `-`, dim `behind`/`speed`/`latency`, and bold otherwise only on the recommended mirror and the confirmation prompt. A write ends with its own short block: `backup:` the directory it created, `wrote` each file it replaced, then two closing lines — `changed <paths>: every eligible official archive URI in those files now points at <mirror>.`, which names the files and the URI, and `Next: run 'sudo apt update' to refresh the package lists.`, which names the step after it. The run that wrote was started under `sudo` and has exited, so the hint carries its own `sudo`. In the TUI the confirmation dialog names the refresh before you confirm, and the result screen names how to undo the write (`sudo apt-scout --restore`) and the refresh that runs when you leave it, instead of printing that hint.

## Options

| Short | Long | Meaning |
| --- | --- | --- |
| `-c` | `--country <CC>` | Two-letter country code; always wins over detection. |
| `-a` | `--any` | Ignore the country: rank the mirrors the list names for every country together. Needs no country, so it also satisfies `--no-geo`. |
| `-n` | `--no-geo` | No geolocation and no AS lookups; requires `--country` or `--any`. |
| `-s` | `--https-only` | Consider only `https` mirrors. |
| `-t` | `--top <N>` | Rows to show; default 5, and the value must be positive. |
| `-l` | `--list` | The table and the change a write would make, and never a write. |
| `-y` | `--yes` | Skip the one confirmation before a write. |
| `-r` | `--restore` | Put the newest backup back instead of applying a mirror. Root is needed for the read and the write, and a mirror flag with it is a usage error. |
| `-v` | `--verbose` | The proof behind every row, and the full text of every rejection reason. |
| | `--no-color` | No colour, whatever the terminal is. One of the two flags without a short form; `--tui` is the other. |
| | `--tui` | Draw the ranked table, the refused rows and the highlighted mirror's detail on the terminal; check mirrors with `Space`; `Enter` builds the plan, and a second `Enter` activates the dialog's default-focused `[ OK ]` button and confirms it. Dialogs also offer `[ Cancel ]` (or `[ Close ]` when they have one way to leave); `←`/`→` and `Tab`/`Shift+Tab` move the button focus, `Enter` activates the focused button, and `Esc` cancels. A non-root run writes nothing and prints the `sudo` line, exiting 3; needs a terminal on stdout. |
| `-h` | `--help` | The built-in summary of the flags, the table and the exit codes. |
| `-V` | `--version` | The version of this build, as the one line `apt-scout <version>`, and nothing else. |

`--version` and `--help` answer while the arguments are read: before the distribution is detected, before any file is opened and before any request is made, whatever the uid. Whichever of the two a command line meets first answers it, and a usage error before them still exits 2.

Short flags are never bundled: `-lyc NO` is an unknown option. `-r` is `--restore`'s short form. `-R` stays reserved for `--refresh`, and `--refresh` is not implemented: a run given it is rejected as an unknown option, which is exit 2,
while `--tui` draws the ranked table, the refused rows and the plan a root run would write; a root `--tui` run writes it after the confirmation, and a non-root one prints the `sudo` line and exits 3. Leaving the TUI after a root write runs `/usr/bin/apt-get update` and prints its report, and a refresh that fails or is skipped because the terminal failed leaves the exit code at 0.

## Modes and exit codes

The uid decides whether a run writes; no flag makes it write and no answer to the prompt can make it write.

| Command | uid | Writes apt sources | Exit |
| --- | --- | --- | --- |
| `apt-scout` | non-root | No: the table, the recommendation and the `sudo apt-scout …` line. | 3 |
| `sudo apt-scout` | root | Yes: the same run, one confirmation (`--yes` skips it), then the write. | 0 |
| `apt-scout --list` | any | No, whatever the uid: the table and the planned change. | 0 |
| `apt-scout --restore` | non-root | No: the one line `sudo apt-scout --restore`. | 3 |
| `sudo apt-scout --restore` | root | Yes: the newest backup, after one confirmation (`--yes` skips it). | 0 |
| `apt-scout --version` | any | No: the one line `apt-scout <version>`. | 0 |

| Status | Meaning |
| --- | --- |
| 0 | Success, including `--list`, a restore the confirmation cancelled (nothing was written), a root run that found the sources already pointing at the best mirror, and a root TUI run whose write landed even when the package list refresh after it fails or is skipped because the terminal failed. |
| 1 | Refusal or failure: no mirror passed the freshness and reachability checks, no source URI can be rewritten, a backup or a write failed. Nothing was written. |
| 2 | Usage error: an unknown option, a country code that is not two letters or that Launchpad does not list, `--no-geo` without `--country` or `--any`, a `--top` that is not positive, `--restore` combined with a mirror flag, a run that could not tell which country it is in and was given neither `--country` nor `--any`. Nothing was probed and no backup was opened. |
| 3 | This run would write and this uid may not. The `sudo` line is on stdout. |
| 4 | Unsupported distribution or architecture, or a release that has left `archive.ubuntu.com`. Nothing was written. |

## Backups

Every file a write replaces is copied first into `/var/backups/apt-scout/<id>/`, where `<id>` is the UTC timestamp of the run as `YYYYMMDDTHHMMSSZ`. The directory is created mode 0700 and verified to be a real directory, owned by root and not a symlink; each copied file keeps its own mode, its owner and its path relative to `/etc/apt/`, so `/etc/apt/sources.list` is at `<id>/sources.list` and `/etc/apt/sources.list.d/ubuntu.sources` is at `<id>/sources.list.d/ubuntu.sources`. If any copy fails, nothing is written.

`MANIFEST` in the same directory records what the run did. It is created exclusively, mode 0600 and owned by root, so a run neither appends to an older manifest nor overwrites one:

```
apt-scout-backup 1
id 20261112T203045Z
files 1
file sources.list replace <64 hex digits> 420 0 0
end 1
```

One line per file: its path under `/etc/apt/`, `replace` or `create`, the SHA-256 of the bytes, the mode in decimal (`420` is 0644), the uid and the gid. Both the uid and the gid are 0: a backup is only ever written by root, for files root owns.

`sudo apt-scout --restore` puts the newest backup back. It reads the manifest, checks every copy and every target against the record, asks once (the prompt names the backup it reads, the files it writes and the backup it creates; `--yes` skips it), and writes through the same validated path an apply uses. A finished restore prints its own block under a `Restore` heading rather than the mirror report: the backup it put back, each file it wrote, each file it removed, and the backup it created for what it replaced. A non-root run prints only `sudo apt-scout --restore` and exits 3, before it opens the backup. It names no mirror and takes no discovery flag, so `--country`, `--any`, `--top`, `--https-only`, `--list` and `--no-geo` with it are usage errors. The file a write created is removed by the restore, and a second restore is then refused rather than guessed, because the newest backup names a file that is no longer there. That refusal is the create case: a write that created nothing — every layout but the Pop!_OS `-security` split, which includes Ubuntu 24.04 and later, where `sources.list` and `ubuntu.sources` both already exist — leaves nothing missing, so the first restore's own backup becomes the newest one and a second restore puts back what the first one replaced, the mirror pointers, and exits 0.

To restore by hand, copy the file back from the backup directory, as root, so the owner and the mode survive:

```sh
sudo cp -p /var/backups/apt-scout/<id>/sources.list /etc/apt/sources.list
sudo apt update
```

Repeat for each file the manifest lists. That copy path is still the fallback for a backup `--restore` refuses — a copy or a target that changed since the backup was written — and for a file the manifest records as created, which can only be deleted.

## Network and privacy

Country detection contacts Canonical geoip, `ifconfig.co`, `ipinfo.io` and the Cloudflare trace in that order until the country, the public IP and the AS are found. Team Cymru DNS provides the AS lookups, for the server and for candidate mirror hosts. Those services, and the configured DNS resolver, can observe the server's public IP, and the DNS queries carry mirror IP addresses during AS ranking. The mirror list comes from Launchpad over `https` or from `mirrors.ubuntu.com` over `http`; the reference release and any `http` candidate are fetched without TLS, which is what the signature check is for. Proxies are ignored, so the environment cannot route a request through one. The signature check runs `/usr/bin/gpgv` with a cleared environment and a private, empty homedir, so no user GnuPG configuration can influence the answer.

`--no-geo --country CC`, or `--no-geo --any`, skips this run's geolocation and AS lookups, so no geolocation or AS provider learns the server's address; the mirror list itself still needs the network. Nothing else is uploaded and no telemetry is collected. The local reads are the apt sources, `/etc/os-release` and `/usr/lib/os-release` (the second when the first is absent), `/etc/resolv.conf`, the Ubuntu archive keyring, and the three programs invoked at fixed paths, `/usr/bin/dpkg`, `/usr/bin/gpgv` and — in the TUI path, after a root write — `/usr/bin/apt-get`.

## Troubleshooting

| What you see | What it means | What to do |
| --- | --- | --- |
| `no mirror passed the freshness and reachability checks` (exit 1) | Every candidate was stale, unreachable, answered non-200, or carried no usable `InRelease` date. | Run with `-v` for each rejection in full, and try `--any`, which ranks every country's mirrors from the start. |
| `No official Ubuntu apt source URI can be changed` (exit 1, or 3 for a non-root run) | No file holds a URI whose host and path the mirror list names: the sources are a PPA, a third-party repository, `mirror://`, or a host the list does not name. | `--list` prints every file with the reason it was skipped. Point the URIs back at `archive.ubuntu.com` and run again. Changing `--country` is safe: eligibility follows every country's Launchpad entries, so a mirror this tool wrote stays replaceable. |
| Every `verified` cell reads `?` | `gpgv` or the Ubuntu archive keyring is missing or unusable, so the check cannot run. | `sudo apt install gpgv ubuntu-keyring`. Ranking works meanwhile, but a write is refused while no `yes` exists. |
| `man apt-scout` prints "This system has been minimized…" | A minimized image ships a 320-byte stub at `/usr/bin/man` and keeps the real reader at `/usr/bin/man.REAL`; a normal install has no stub. | Run `/usr/bin/man.REAL apt-scout`. On a container image, `unminimize` then `apt-get install man-db` is the other order that works. |
| `answered 404: <codename> is no longer on archive.ubuntu.com` (exit 4) | The release has moved to `old-releases.ubuntu.com`, which has no mirrors to choose from. | Nothing to fix on this host: no mirror can serve that release, so the run stops before probing. |

## Documentation

| What | Where |
| --- | --- |
| Every option and mode, the report, the files it touches and the rules a write follows | `man apt-scout` (`man/apt-scout.1`), installed by the `.deb` at `/usr/share/man/man1/apt-scout.1` |
| Implemented behaviour, exit codes and the pipeline | [SPEC.md](SPEC.md) |
| The security record and the rulings a write answers to | [docs/threat-model.md](docs/threat-model.md) |
| Project vocabulary | [GLOSSARY.md](GLOSSARY.md) |
| Task states, what is next, and where the evidence is | [ROADMAP.md](ROADMAP.md) |
| Contribution rules and the checks a change must pass | [AGENTS.md](AGENTS.md) |
| Release history | [CHANGELOG.md](CHANGELOG.md) |

## License

MIT OR Apache-2.0

