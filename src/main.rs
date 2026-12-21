mod apply;
mod countries;
mod cymru;
#[cfg(any(test, apt_scout_offline_demo))]
mod demo;
mod digest;
mod distro;
mod escape;
mod fresh;
mod geo;
#[cfg(apt_scout_write_harness)]
mod harness;
// The fixture launch replaces the network implementation itself, so in that one build `http::Net` and
// the redirect helpers beside it have no caller at all. The dead-code lint is about a shipped build,
// where they always do; this keeps the demo configuration's own `clippy -D warnings` pass honest
// rather than reaching into `http` for item-level annotations (ADR-0017).
#[cfg_attr(apt_scout_offline_demo, allow(dead_code))]
mod http;
mod manifest;
mod mirrors;
mod plan;
mod probe;
mod restore;
pub mod sources;
mod tui;
mod verify;

use std::io::{self, BufRead, IsTerminal, Write};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::process::ExitCode;
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use http::Fetch;

/// The Launchpad archive-mirrors page the run reads; the escaping case serves its own body from here.
pub(crate) const LAUNCHPAD: &str = "https://launchpad.net/ubuntu/+archivemirrors";
const REFERENCE: &str = "http://archive.ubuntu.com/ubuntu";
const TEXT_LIST: &str = "http://mirrors.ubuntu.com";
/// Candidates probed per run (`docs/spec/pipeline.md` step 4).
const MAX_CANDIDATES: usize = 30;
/// The `--top` default (docs/spec/cli.md: `--top <N>` shows N best mirrors, default 5).
const DEFAULT_TOP: usize = 5;

/// The one source of bytes a run reads. A fixture-launch build swaps this function's body and
/// nothing else, so `run()` and the probe threads still hand `&dyn Fetch` to everything downstream
/// and no type in the pipeline knows which implementation it was given (ADR-0017).
#[cfg(not(apt_scout_offline_demo))]
fn net() -> http::Net {
    http::Net::new()
}

/// The fixture launch's answer set (`docs/spec/testing.md` TEST-11): built only by
/// `scripts/tui-demo.sh`, which is the one place a screen is inspected against fixed data.
#[cfg(apt_scout_offline_demo)]
fn net() -> demo::Offline {
    demo::Offline
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Args {
    country: Option<String>,
    top: usize,
    https_only: bool,
    no_geo: bool,
    /// `--any`: the country stops constraining the candidate set and becomes display-only.
    any: bool,
    list: bool,
    yes: bool,
    /// `--verbose`: per-mirror detail and each rejection's full reason.
    verbose: bool,
    /// `--no-color`: no escapes in the report, whatever the terminal is (docs/spec/output.md).
    no_color: bool,
    /// `--restore`: put the newest backup back instead of applying a mirror.
    restore: bool,
    /// `--tui`: show the ranked table on the terminal instead of printing it, read only.
    tui: bool,
}

fn parse_args() -> Result<Args, String> {
    parse_args_from(std::env::args().skip(1))
}

fn parse_args_from(args: impl IntoIterator<Item = String>) -> Result<Args, String> {
    let mut a = Args {
        country: None,
        top: DEFAULT_TOP,
        https_only: false,
        no_geo: false,
        any: false,
        list: false,
        yes: false,
        verbose: false,
        no_color: false,
        restore: false,
        tui: false,
    };
    // The first flag of the mirror pipeline this run was given, spelled as the user typed it. A
    // restore sets none of them, so the two can never be in one run (docs/spec/cli.md).
    let mut pipeline: Option<String> = None;
    let mut it = args.into_iter();
    while let Some(arg) = it.next() {
        // Each short alias is the same arm as its long form, and the value-taking ones name the
        // spelling the user typed in their error, so a message never points at a flag they did not
        // write. Only these aliases exist; `-R` stays reserved for a flag that is not implemented
        // yet, and bundling (`-lyc NO`) stays an unknown option.
        match arg.as_str() {
            "--list" | "-l" => {
                a.list = true;
                note_pipeline(&mut pipeline, &arg);
            }
            "--restore" | "-r" => a.restore = true,
            "--yes" | "-y" => a.yes = true,
            "--https-only" | "-s" => {
                a.https_only = true;
                note_pipeline(&mut pipeline, &arg);
            }
            "--no-geo" | "-n" => {
                a.no_geo = true;
                note_pipeline(&mut pipeline, &arg);
            }
            "--any" | "-a" => {
                a.any = true;
                note_pipeline(&mut pipeline, &arg);
            }
            "--verbose" | "-v" => a.verbose = true,
            // The one implemented flag without a short form, so `-N` stays an unknown option.
            "--no-color" => a.no_color = true,
            // The TUI is a view of the same run, so it is a pipeline flag: a restore refuses it.
            "--tui" => {
                a.tui = true;
                note_pipeline(&mut pipeline, &arg);
            }
            "--country" | "-c" => {
                note_pipeline(&mut pipeline, &arg);
                let cc = it.next().ok_or(format!(
                    "{arg} needs a two-letter country code, for example {arg} LT"
                ))?;
                let cc = cc.to_ascii_uppercase();
                if cc.len() != 2 || !cc.chars().all(|c| c.is_ascii_uppercase()) {
                    return Err(format!(
                        "{arg} '{cc}' is not a two-letter country code, for example LT"
                    ));
                }
                a.country = Some(cc);
            }
            "--top" | "-t" => {
                note_pipeline(&mut pipeline, &arg);
                let n = it
                    .next()
                    .ok_or(format!("{arg} needs a number, for example {arg} 5"))?;
                a.top = n
                    .parse()
                    .ok()
                    .filter(|n| *n > 0)
                    .ok_or(format!("{arg} '{n}' is not a positive number"))?;
            }
            arg if version_requested(arg) => {
                println!("{VERSION_LINE}");
                std::process::exit(0);
            }
            arg if help_requested(arg) => {
                println!("{HELP}");
                std::process::exit(0);
            }
            other => return Err(format!("unknown option '{other}'; try --help")),
        }
    }
    // A restore and a mirror flag are one usage error, checked once here so the answer does not
    // depend on which of the two the user typed first.
    if a.restore
        && let Some(flag) = pipeline
    {
        return Err(restore_conflict(&flag));
    }
    Ok(a)
}

/// Remember the first pipeline flag a run was given, spelled the way it was typed: the one a
/// restore's usage error names.
fn note_pipeline(slot: &mut Option<String>, flag: &str) {
    if slot.is_none() {
        *slot = Some(flag.to_string());
    }
}

/// The usage error a restore and a flag of the mirror pipeline make together. A restore replaces
/// the source of the rewrite, so there is no mirror to look up, rank or plan with (docs/spec/cli.md).
fn restore_conflict(flag: &str) -> String {
    format!(
        "{flag} cannot be combined with --restore: a restore reads the newest backup and never \
         probes, ranks or rewrites. Run 'sudo apt-scout --restore', adding --yes to skip the \
         confirmation."
    )
}

/// `-h` and `--help` are one request, kept out of the flag match so both spellings print the same
/// text and exit 0 before any run starts.
fn help_requested(arg: &str) -> bool {
    matches!(arg, "-h" | "--help")
}

/// `-V` and `--version` are one request, answered the way `--help` is: the argument that answers it
/// exits the process where the loop meets it, so the first of the two a run was given wins and a
/// usage error before it still wins over both. `-V` is capital because `-v` is `--verbose`.
fn version_requested(arg: &str) -> bool {
    matches!(arg, "-V" | "--version")
}

/// The one line `--version` prints. The version is the crate's own, so it cannot drift from
/// `Cargo.toml` and needs no second place to be bumped (docs/spec/cli.md). A constant, like `HELP`: the
/// line is built at compile time, so there is nothing to allocate at the one place that prints it.
#[cfg(not(apt_scout_offline_demo))]
const VERSION_LINE: &str = concat!("apt-scout ", env!("CARGO_PKG_VERSION"));

/// The same line for a fixture-launch build, which appends what that build is. It answers every
/// request from compiled-in constants instead of the network, so an unchanged version line would let
/// a person take it for a release binary that had lost its network (security audit of #195, P2-1;
/// `docs/spec/testing.md` TEST-11).
#[cfg(apt_scout_offline_demo)]
const VERSION_LINE: &str = concat!("apt-scout ", env!("CARGO_PKG_VERSION"), " offline-demo");

/// `--help`, once: the flags (long form first, the short alias beside it), what a run does with
/// them, the exit codes and one example each. The rule that used to repeat under every table lives
/// here instead. Examples and the `sudo` line stay long-form, so a copied command is unambiguous.
const HELP: &str = "\
apt-scout — pick the fastest Ubuntu mirror and use it

USAGE
  apt-scout [OPTIONS]

  -h, --help          this text, then exit 0
  -V, --version       the version of this build, then exit 0

DISCOVERY
  -c, --country <CC>  two-letter country; overrides detection
  -a, --any           ignore the country; rank every country together
  -n, --no-geo        no geolocation; requires --country or --any
  -s, --https-only    only https mirrors
  -t, --top <N>       rows to show (default 5)
  -v, --verbose       per-mirror detail and full rejection reasons

MODE
  (no flag)           non-root: recommend and print the sudo line, exit 3
                      root:      back up, confirm, rewrite the apt sources
  -l, --list          ranked table and planned change only; never writes
  -y, --yes           skip the one confirmation

RESTORE
  -r, --restore       put the newest backup back; root only
                      non-root: prints sudo apt-scout --restore and exits 3
                      not with the discovery flags or --list

TABLE
  behind    how far this mirror's -updates package lists trail the freshest date the run
            knows, in minutes; 0m means up to date, and it is freshness, never latency.
  latency   the network round trip to the mirror's -updates request, never freshness.
  verified  the -updates InRelease signature: yes = gpgv accepted it with the Ubuntu archive
            keyring; no = readable but unsigned, altered or signed by an unknown key;
            ? = verification could not run (no gpgv or keyring, oversized body, timeout).
            Only yes may authorize a write; no and ? never do.
  notes     redir:<host> for a redirect to another host; a host that does not fit is cut
            and ends in ~.
  --verbose adds the proof behind these words: each row's AS number and its same/diff/unknown
  match with the server (and the chosen mirror's in the recommendation), the server's AS on the
  context line, each row's country and resolved address, both pocket dates in full, the
  -security lag, the exact signature status, a redirect host uncut, and the full text of every
  rejection reason.

DISPLAY
  --no-color          no colour in the report, even on a terminal
  --tui               draw the ranked table on the terminal, read only;
                      needs a terminal on standard output
  colour and the progress line are terminal-only: colour paints stdout when it is a
  terminal and NO_COLOR is unset, and progress rewrites one line on stderr when that
  is a terminal. A pipe gets neither, so a captured run prints the plain words.

EXIT CODES
  0 success    1 refusal or failure    2 usage    3 not root
  4 unsupported distribution or architecture, or the release moved to old-releases.ubuntu.com

EXAMPLES
  apt-scout --list --country LT       preview only
  sudo apt-scout                      detect country, write the best mirror
  sudo apt-scout --country DE --yes   no prompt";

/// What this run does about writing, from its flags and its uid (docs/spec/cli.md: the uid decides
/// whether the run writes). Every flag is an override, never a step in the workflow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// `--list`: the table and the change a write would make, nothing written, exit 0.
    List,
    /// A non-root run that would write: the `sudo` line, exit 3.
    Recommend,
    /// A root run that writes; `confirm` is false when `--yes` was given.
    Write { confirm: bool },
    /// `--restore`: the plan built from the newest backup instead of one built from a mirror, and
    /// written by the one writer; `confirm` is false in a non-root run and when `--yes` was given.
    Restore { confirm: bool },
}

fn decide(restore: bool, list: bool, root: bool, yes: bool) -> Mode {
    if restore {
        // A restore never reaches the mirror pipeline, so `--list` cannot narrow it and the uid is
        // the only thing that decides whether it writes (docs/spec/cli.md).
        Mode::Restore {
            confirm: root && !yes,
        }
    } else if list {
        Mode::List
    } else if !root {
        Mode::Recommend
    } else {
        Mode::Write { confirm: !yes }
    }
}

/// The line a non-root run prints: the same command under `sudo`, rebuilt from the parsed flags so
/// no argument of the run reaches it as an opaque string.
fn sudo_command(args: &Args) -> String {
    // A restore's line is exactly this whatever else the run was given: the backup and the write
    // are the whole command, and a copied line that carried a shortened or widened run would be a
    // different command than the one it repeats (docs/spec/cli.md).
    if args.restore {
        return "sudo apt-scout --restore".to_string();
    }
    let mut line = String::from("sudo apt-scout");
    if let Some(country) = &args.country {
        line.push_str(&format!(" --country {country}"));
    }
    if args.no_geo {
        line.push_str(" --no-geo");
    }
    // A `sudo` line that dropped this one would run a different candidate set, so the flag that
    // decided the set has to travel with it (docs/spec/cli.md: the line repeats the flags of the run).
    if args.any {
        line.push_str(" --any");
    }
    if args.top != DEFAULT_TOP {
        line.push_str(&format!(" --top {}", args.top));
    }
    if args.https_only {
        line.push_str(" --https-only");
    }
    if args.yes {
        line.push_str(" --yes");
    }
    if args.verbose {
        line.push_str(" --verbose");
    }
    // The mode is part of the run the line repeats: a non-root `--tui` run that dropped it would
    // print a command that runs the plain pipeline and can rank a different set
    // (docs/spec/tui.md, TUI-10).
    if args.tui {
        line.push_str(" --tui");
    }
    // The report's display is part of the run the line reproduces: a copy-pasted command must not
    // colour what the user asked it not to colour.
    if args.no_color {
        line.push_str(" --no-color");
    }
    line
}

/// True when `file` already carries the selected mirror as an eligible URI: `rewrite_source` then
/// replaces that URI with itself, so the file yields no write and the run has nothing to do.
fn already_at_mirror(file: &sources::FileReport, selected_uri: &str) -> bool {
    file.entries.iter().any(|entry| {
        entry
            .uris
            .iter()
            .zip(&entry.rewritable)
            .any(|(uri, rewritable)| *rewritable && uri == selected_uri)
    })
}

/// Build the plan a write needs, from the source inventory and the selected mirror.
///
/// This is where the CLI reads the apt files it may later replace, and it writes nothing: each
/// inspected file is rewritten purely, the bytes on disk are captured as the `FileState` the
/// writer re-checks before its first byte, and the whole set goes through `Plan::for_apply`, which
/// refuses a mirror without a verified `-updates` proof. A file that would not change produces no
/// write: when every eligible URI already points at the selected mirror the answer is `None` and that
/// is reported as success, and when nothing eligible exists at all the plan is refused.
///
/// The skips it collects are read here and nowhere else: they name the refusal in the error, and
/// `Sources` has already listed them per entry before probing (docs/spec/apply.md), so the report repeats
/// none of them.
fn build_plan(
    root: &Path,
    inventory: &sources::Inventory,
    roots: &[sources::MirrorRoot],
    selected: &fresh::Probed,
    alternatives: &[String],
    platform: plan::Platform,
) -> Result<Option<plan::Plan>, (u8, String)> {
    let nothing_written = "Nothing was written.";
    let mut writes = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    for file in &inventory.files {
        // A file the inventory could not read is never inspected silently: docs/spec/apply.md requires
        // every skipped file to be reported with its reason.
        if let Some(issue) = &file.issue {
            skipped.push(format!("{}: {issue}", file.path.display()));
            continue;
        }
        if !file.path.starts_with(root) {
            skipped.push(format!("{}: outside the apt root", file.path.display()));
            continue;
        }
        let bytes = std::fs::read(&file.path).map_err(|e| {
            (
                1,
                format!(
                    "cannot read {} while building the plan: {e}. {nothing_written}",
                    file.path.display()
                ),
            )
        })?;
        let text = match std::str::from_utf8(&bytes) {
            Ok(text) => text,
            Err(e) => {
                skipped.push(format!("{}: not UTF-8: {e}", file.path.display()));
                continue;
            }
        };
        let rewrite = sources::rewrite_source(
            text,
            &file.path,
            selected.url.as_str(),
            alternatives,
            roots,
            platform == plan::Platform::PopOs,
        )
        .map_err(|e| {
            (
                1,
                format!("cannot plan the rewrite: {e}. {nothing_written}"),
            )
        })?;
        skipped.extend(rewrite.skipped);
        for planned in rewrite.files {
            debug_assert_eq!(planned.path.parent(), file.path.parent());
            let Ok(relative) = planned.path.strip_prefix(root) else {
                skipped.push(format!("{}: outside the apt root", planned.path.display()));
                continue;
            };
            let Ok(target) = plan::Target::parse(&relative.to_string_lossy()) else {
                skipped.push(format!(
                    "{}: not a writable apt target",
                    planned.path.display()
                ));
                continue;
            };
            let new_bytes = planned.content.into_bytes();
            let original = if planned.create_new {
                None
            } else {
                Some(file_state(&planned.path)?)
            };
            // The rewrite is computed from one read and the plan is bound by another: if the file
            // changed between them, the bytes the rewrite describes are no longer on disk.
            if let Some(original) = &original
                && original.bytes != bytes
            {
                return Err((
                    1,
                    format!(
                        "{} changed while the plan was built, so the planned bytes no longer match the disk. Nothing was written; re-run.",
                        planned.path.display()
                    ),
                ));
            }
            if original
                .as_ref()
                .is_some_and(|original| original.bytes == new_bytes)
            {
                continue;
            }
            writes.push(plan::PlannedWrite {
                target,
                digest: digest::sha256(&new_bytes),
                new_bytes,
                original,
                effect: if planned.create_new {
                    plan::Effect::Create
                } else {
                    plan::Effect::Replace
                },
            });
        }
    }
    if writes.is_empty() {
        // Already at the selected mirror: nothing to change, and that is success. Every eligible URI
        // was replaced by itself, so a second run of the same command must not report a failure.
        if inventory
            .files
            .iter()
            .any(|file| already_at_mirror(file, selected.url.as_str()))
        {
            return Ok(None);
        }
        let why = if skipped.is_empty() {
            "no eligible official archive URI was found".to_string()
        } else {
            skipped.join("; ")
        };
        return Err((
            1,
            format!("no apt source file would change: {why}. {nothing_written}"),
        ));
    }
    let plan = plan::Plan::for_apply(selected, platform, alternatives.to_vec(), writes).map_err(|e| match e {
        plan::PlanError::NoProof => (
            1,
            format!(
                "cannot write {}: its -updates InRelease signature is {}, so the mirror is not proven fresh. {nothing_written}",
                selected.url, selected.signature
            ),
        ),
        other => (
            1,
            format!("cannot write {}: {other}. {nothing_written}", selected.url),
        ),
    })?;
    Ok(Some(plan))
}

/// `st_mode` also carries the file-type bits, and the writer records and compares
/// `st_mode & 0o7777`. A plan that recorded the raw value would disagree with the writer about
/// every file, so the mask is applied here to the same value the writer recomputes.
const MODE_MASK: u32 = 0o7777;

/// The bytes and metadata of a file the plan replaces, read the way the writer re-reads them. A
/// symlink is refused here too: a plan names a target, never a path a link could redirect.
fn file_state(path: &Path) -> Result<plan::FileState, (u8, String)> {
    let meta = std::fs::symlink_metadata(path).map_err(|e| {
        (
            1,
            format!(
                "cannot inspect {} while building the plan: {e}. Nothing was written.",
                path.display()
            ),
        )
    })?;
    if !meta.file_type().is_file() {
        return Err((
            1,
            format!(
                "{} is not a regular file (a symlink or a special file); apt-scout never writes through one. Nothing was written.",
                path.display()
            ),
        ));
    }
    let on_disk = std::fs::read(path).map_err(|e| {
        (
            1,
            format!(
                "cannot read {} while building the plan: {e}. Nothing was written.",
                path.display()
            ),
        )
    })?;
    Ok(plan::FileState {
        dev: meta.dev(),
        ino: meta.ino(),
        mode: meta.mode() & MODE_MASK,
        uid: meta.uid(),
        gid: meta.gid(),
        bytes: reread(path, on_disk),
    })
}

/// The bytes the writer will re-check, which is the second read of a planned file. Identical to the
/// disk in the shipped binary: `#[cfg(test)]` `reread` only lets a test seal in different bytes for
/// one path, which is the only way to reproduce "the file changed while the plan was built" without
/// racing the disk.
#[cfg(test)]
fn reread(path: &Path, on_disk: Vec<u8>) -> Vec<u8> {
    tests::reread_override(path).unwrap_or(on_disk)
}

#[cfg(not(test))]
fn reread(_path: &Path, on_disk: Vec<u8>) -> Vec<u8> {
    on_disk
}

/// What the user answered at the one confirmation.
///
/// `No` is a decision, not a failure: the mode that asked decides what it means, and the mirror
/// write treats it as a refusal while a restore treats it as a successful no-op. A question that
/// could not be asked or answered is the `Err`, which no answer can turn into a `Yes`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Answer {
    Yes,
    No,
}

/// The one confirmation. The prompt is a safety rail, not a security control: the guarantee is the
/// plan's validation, and no answer here can bypass it.
fn confirm(input: &mut impl BufRead, prompt: &str) -> Result<Answer, (u8, String)> {
    print!("{prompt}");
    io::stdout().flush().map_err(|e| {
        (
            1,
            format!(
                "cannot write the confirmation prompt to standard output: {e}. Nothing was written."
            ),
        )
    })?;
    let mut answer = String::new();
    input.read_line(&mut answer).map_err(|e| {
        (
            1,
            format!("cannot read the confirmation from standard input: {e}. Nothing was written."),
        )
    })?;
    match answer.trim().to_ascii_lowercase().as_str() {
        "y" | "yes" => Ok(Answer::Yes),
        "" => Err((
            1,
            "no answer on standard input, so nothing was written. Re-run with --yes to skip the confirmation."
                .to_string(),
        )),
        _ => Ok(Answer::No),
    }
}

/// The confirmation a write asks: the only answer it accepts is a yes.
fn confirm_write(input: &mut impl BufRead, prompt: &str) -> Result<(), (u8, String)> {
    match confirm(input, prompt)? {
        Answer::Yes => Ok(()),
        Answer::No => Err((
            1,
            "cancelled at the confirmation, so nothing was written.".to_string(),
        )),
    }
}

/// The wall clock, in seconds, that names this run's backup directory.
fn now_secs() -> Result<u64, (u8, String)> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| since.as_secs())
        .map_err(|e| {
            (
                1,
                format!("cannot read the system clock: {e}. Nothing was written."),
            )
        })
}

fn validate_geo_args(args: &Args) -> Result<(), String> {
    if args.no_geo && args.country.is_none() && !args.any {
        return Err("--no-geo needs --country <CC> or --any, because nothing else can tell which country you are in. Example: --no-geo --country LT".to_string());
    }
    if let Some(country) = args.country.as_deref()
        && countries::launchpad_name(country).is_none()
    {
        return Err(format!(
            "unknown country code '{country}'; Launchpad lists mirrors in 82 countries, for example LT, NO, DE, GB, US"
        ));
    }
    Ok(())
}

fn validate_preflight(args: &Args, arch: &str) -> Result<(), (u8, String)> {
    validate_geo_args(args).map_err(|e| (2, e))?;
    if !matches!(arch, "amd64" | "i386") {
        return Err((
            4,
            format!(
                "architecture '{arch}' uses ports.ubuntu.com, which has no mirrors to choose from; apt-scout supports amd64 and i386 only."
            ),
        ));
    }
    Ok(())
}

/// What the operator can do when no apt source URI is eligible. A host the loaded mirror list does
/// not name is the usual cause, and the fix is either to put the URIs back by hand or to put the
/// newest backup back with `--restore`; the report and the write error carry the same sentence
/// instead of drifting apart.
fn no_eligible_hint(list_source: &str) -> String {
    format!(
        "The sources here point at a host the mirror list from {list_source} does not name, so nothing here can be replaced: set those URIs back to archive.ubuntu.com, or put the newest backup back with 'sudo apt-scout --restore', and run again."
    )
}

/// The last line a write prints, and the only command it names. That write was made by a root run
/// started as `sudo apt-scout …`, which has exited by the time this line is read, so the reader is
/// back in their own unprivileged shell: the command must carry its own `sudo`, or the one thing
/// the run tells them to do next fails with permission denied (docs/spec/output.md).
fn next_step_hint() -> &'static str {
    "Next: run 'sudo apt update' to refresh the package lists."
}

/// What the TUI's root Result screen says the run leaves next: the refresh the TUI runs itself
/// after the write landed, never the plain run's `sudo apt update` suggestion (docs/spec/tui.md,
/// TUI-7 step 3; docs/spec/apply.md, APPLY-15).
const TUI_NEXT_STEP: &str =
    "next: leaving runs /usr/bin/apt-get update to refresh the package lists.";
const TUI_UNDO_LINE: &str = "undo: sudo apt-scout --restore";
/// The line the root confirmation dialog carries so the refresh is named before consent
/// (docs/spec/tui.md, TUI-7 step 2).
const REFRESH_DIALOG_LINE: &str =
    "after a write, leaving the Result screen runs /usr/bin/apt-get update";

/// The path one touched target names, under `/etc/apt`. The one spelling the closing sentence is
/// given: a sentence names files, and the verb belongs to the per-file line above it.
fn touched_path(touched: &apply::Touched) -> String {
    format!("{}/{}", apply::APT_DIR, touched.target.relative().display())
}

/// The per-file line a write prints for one touched target: `wrote <path>` for a creation or a
/// replacement, `removed <path>` for a removal. Built from the same [`touched_path`] the closing
/// sentence gets, so the two cannot disagree about a path — and the sentence never receives this
/// line's verb as part of it.
fn touched_line(touched: &apply::Touched) -> String {
    let path = touched_path(touched);
    match touched.effect {
        plan::Effect::Remove => format!("removed {path}"),
        plan::Effect::Create | plan::Effect::Replace => format!("wrote {path}"),
    }
}

/// The `changed …` sentence a finished mirror write prints, built from the touched list itself and
/// not from the per-file lines: a sentence handed `wrote <path>` is not a mistake a caller can
/// make, and the verb stays on the per-file line above it. Separated from [`write_closing_block`]
/// so the TUI Result can place its own undo and next-step lines without a second sentence.
fn changed_line(touched: &[apply::Touched], uri: &str) -> String {
    let paths: Vec<String> = touched.iter().map(touched_path).collect();
    format!(
        "changed {}: every eligible official archive URI in those files now points at {}.",
        paths.join(", "),
        escape::control_free(uri)
    )
}

/// The closing block a finished mirror write prints: the `changed …` sentence and the next step, as
/// the one string the write path hands to `println!`. Separated from that `println!` so a unit test
/// can hold the line a write ends with as a whole and not the hint on its own: a test of the
/// sentence alone cannot tell whether that line still carries it (docs/spec/output.md).
///
/// It takes the touched list itself and not the per-file lines, so a sentence handed `wrote <path>`
/// is not a mistake a caller can make: the write path and its test hand it the same list, and a
/// regression has to happen here, where the test looks. Handed the lines it printed `changed wrote
/// <path>`, naming each path with a verb the sentence has no room for.
fn write_closing_block(touched: &[apply::Touched], uri: &str, next: &str) -> String {
    format!("\n{}\n{next}", changed_line(touched, uri))
}

/// Whether the report prints the no-eligible hint itself, so that no run prints it twice. A run
/// that stops without an error — `--list`, or a non-root run that prints the `sudo` line — has no
/// message to carry the hint, so the report does. A root write stops with a refusal, and a refusal
/// must say how to fix what it reports (`docs/spec/errors.md`), so that message carries it and the report
/// leaves it out. One hint per run, whichever run it is.
fn hint_in_report(mode: Mode) -> bool {
    !matches!(mode, Mode::Write { .. } | Mode::Restore { .. })
}

/// The lines a run that found no rewritable URI adds to its report before it stops: the fact, and the
/// hint when nothing else is going to print one. Returning them instead of printing them keeps the
/// hint in one place the caller cannot reach around: [`no_eligible_uri`] carries it for a root write,
/// so a run cannot print it from both, and a test can hold the two halves against each other.
fn no_eligible_report(mode: Mode, list_source: &str) -> Vec<String> {
    let mut lines = vec![
        "No official Ubuntu apt source URI can be changed; stopping before mirror probes."
            .to_string(),
    ];
    if hint_in_report(mode) {
        lines.push(no_eligible_hint(list_source));
    }
    lines
}

/// No apt source file holds an official Ubuntu archive URI, so the run stops before probing.
/// (`docs/spec/apply.md`) `--list` exits 0, a non-root run prints the `sudo` line and
/// exits 3, and a root run that was going to write exits 1.
fn no_eligible_uri(mode: Mode, args: &Args, list_source: &str) -> Result<u8, (u8, String)> {
    match mode {
        // `--list` is read-only whatever the uid and exits 0 (docs/spec/apply.md).
        Mode::List => Ok(0),
        Mode::Recommend => {
            println!(
                "\nNothing was written: this run is not root and apt sources need root to change.\nRun:\n  {}",
                sudo_command(args)
            );
            Ok(3)
        }
        Mode::Write { .. } | Mode::Restore { .. } => Err((
            1,
            // The hint ends in its own full stop and the sentence after it starts a new one: this
            // message once re-punctuated it and printed `run again..`.
            format!(
                "no official Ubuntu apt source URI can be changed, so the write has nothing to do. Nothing was written. {} Run with --list to see every file that was inspected.",
                no_eligible_hint(list_source)
            ),
        )),
    }
}

/// Nothing survived the freshness and reachability checks (`docs/spec/pipeline.md` step 9): there is no mirror to
/// recommend, and a run that cannot recommend writes nothing.
fn no_fresh_mirror() -> (u8, String) {
    (
        1,
        "no mirror passed the freshness and reachability checks; see the rejected list above"
            .to_string(),
    )
}

/// The lines a run prints, assembled in section order as the facts arrive and printed once, so a
/// slow probe phase cannot interleave with the report (docs/spec/cli.md: the ranked table, the
/// recommendation with its reason, and every rejected mirror with its reason).
#[derive(Default)]
struct Report(Vec<String>);

impl Report {
    /// A line at the top of the report, before any section.
    fn line(&mut self, line: String) {
        self.0.push(line);
    }

    /// A blank line, then a section: sections never run together, and an empty section prints
    /// nothing at all rather than a heading with no content under it.
    fn block(&mut self, lines: Vec<String>) {
        debug_assert!(
            !self.0.is_empty(),
            "a section needs the report's first line"
        );
        if self.0.is_empty() || lines.is_empty() {
            return;
        }
        self.0.push(String::new());
        self.0.extend(lines);
    }

    fn print(&self) {
        for line in &self.0 {
            println!("{line}");
        }
    }
}

/// The two forms the accent takes (docs/spec/output.md). `#E95420` is Ubuntu's orange, and it is a 24-bit
/// colour, so it has to be named in one of two ways: `TrueColor` when the terminal says it can render
/// it, and `EightBit` otherwise. Naming the fallback rather than letting a terminal drop the sequence
/// is what keeps the degrade honest — `38;2` is silently ignored or misdrawn by a term that does not
/// support it, so a single unconditional truecolor escape would leave the accent invisible on exactly
/// the terms this fallback serves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Accent {
    /// `38;2;233;84;32`: `#E95420` itself.
    TrueColor,
    /// `38;5;166`: the xterm-256 cube's orange, `#D75F00`, which is the nearest a terminal without
    /// truecolor renders.
    EightBit,
}

impl Accent {
    /// The SGR parameters that turn the accent on, whichever form it takes.
    fn code(self) -> &'static str {
        match self {
            Accent::TrueColor => "38;2;233;84;32",
            Accent::EightBit => "38;5;166",
        }
    }

    /// The same colour with `SGR 1` in front of it, so the lifted accent is **one** sequence and not
    /// two escapes: a terminal that maps bold to the bright variant pulls it away from the dark red
    /// end `38;5;166` sits at, which is what keeps a heading from reading as a rejection
    /// (`docs/spec/output.md`).
    /// Written out rather than composed at runtime because `paint` owns the one format.
    fn bold_code(self) -> &'static str {
        match self {
            Accent::TrueColor => "1;38;2;233;84;32",
            Accent::EightBit => "1;38;5;166",
        }
    }
}

/// The inks the report uses: the whole vocabulary of docs/spec/output.md, so no render site can invent
/// another one. Display only — a decision, a comparison, an ordering, a path, a written byte and an
/// exit code never read it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Style {
    Bold,
    Green,
    Yellow,
    Red,
    Dim,
    /// The one brand ink, at its plain weight: the spinner's Braille frame. It carries its form,
    /// because the accent is the only ink whose exact bytes depend on the terminal.
    Accent(Accent),
    /// The same brand ink, bold: the identity line and every section heading. The weight is part of the
    /// structure ink and not decoration (docs/spec/output.md): in the 256-colour form the accent's `166`
    /// sits close to the semantic red, and bold is most terminals' bright variant, so the two stop
    /// looking alike next to each other. The spinner keeps plain weight, where no red sits beside it.
    AccentBold(Accent),
}

impl Style {
    /// The SGR parameter that turns this ink on; `paint` always closes it with a reset.
    fn code(self) -> &'static str {
        match self {
            Style::Bold => "1",
            Style::Green => "32",
            Style::Yellow => "33",
            Style::Red => "31",
            Style::Dim => "2",
            Style::Accent(accent) => accent.code(),
            Style::AccentBold(accent) => accent.bold_code(),
        }
    }
}

/// docs/spec/output.md: colour appears only when all three inputs agree — stdout is a terminal, `--no-color`
/// was not given, and `NO_COLOR` is unset. Pure, so a test proves every combination without owning a
/// terminal.
fn colour_enabled(stdout_is_terminal: bool, no_color_flag: bool, no_color_set: bool) -> bool {
    stdout_is_terminal && !no_color_flag && !no_color_set
}

/// The one environment read colour makes. `var_os`, because docs/spec/output.md counts `NO_COLOR` as set
/// whatever its value is, the empty one included, and a non-UTF-8 value is still a value. It reaches
/// no decision, no path, no written byte and no exit code. `accent_from_env` below is the second and
/// last display-only read colour makes, and the same sentence constrains it.
fn no_color_from_env() -> bool {
    std::env::var_os("NO_COLOR").is_some()
}

/// The second, and last, environment read colour makes (docs/spec/output.md): which form the accent takes.
/// It is a capability report and not an input — it reaches no decision, no path, no written byte and
/// no exit code, so two runs that differ only in `COLORTERM` print the same words, write the same
/// bytes and exit with the same code, and only the accent's escape differs. A non-UTF-8 value names
/// no capability this crate knows, so it takes the fallback rather than failing.
fn accent_from_env() -> Accent {
    accent_for(
        std::env::var_os("COLORTERM")
            .as_deref()
            .and_then(std::ffi::OsStr::to_str),
    )
}

/// The rule, pure so a test proves both branches without a terminal (docs/spec/output.md): `COLORTERM`
/// reading `truecolor` or `24bit`, in any case, means the exact colour, and everything else — a bare
/// `COLORTERM`, a `256`, a value from another program, and unset itself — means the 256-colour cube.
fn accent_for(colourterm: Option<&str>) -> Accent {
    match colourterm {
        Some(value) if value.eq_ignore_ascii_case("truecolor") => Accent::TrueColor,
        Some(value) if value.eq_ignore_ascii_case("24bit") => Accent::TrueColor,
        _ => Accent::EightBit,
    }
}

/// `text` in `style`, or `text` unchanged when colour is off. The only place an escape sequence is
/// made, so a plain run prints exactly the bytes a colour run prints minus the escapes (docs/spec/output.md). Pure.
fn paint(style: Style, text: &str, enabled: bool) -> String {
    if !enabled {
        return text.to_string();
    }
    format!("\x1b[{}m{text}\x1b[0m", style.code())
}

/// The style set one run paints its report with, threaded into every render site. The plain one
/// returns its input, so a render function needs no branch of its own and the plain text cannot
/// drift from the coloured one. A styled cell is always painted **after** it is padded: `{:<44.44}`
/// counts bytes, so painting first would break every column. `accent` is decided once with `colour`
/// and never read again, so an escape cannot be one form on one line and the other on the next.
#[derive(Clone, Copy)]
struct Painter {
    colour: bool,
    accent: Accent,
}

impl Painter {
    fn new(colour: bool, accent: Accent) -> Self {
        Painter { colour, accent }
    }

    /// What a piped run, the TUI's dialogs and every test use: no escapes, ever.
    fn plain() -> Self {
        Painter {
            colour: false,
            accent: Accent::EightBit,
        }
    }

    /// The accent ink at plain weight: the spinner's frame, and nothing else (docs/spec/output.md).
    fn accent(&self, text: &str) -> String {
        paint(Style::Accent(self.accent), text, self.colour)
    }

    /// The accent ink bold: the identity line and every section heading, and nothing else
    /// (`docs/spec/output.md`).
    /// The two are the same colour and differ by weight, so the structure ink cannot be
    /// mistaken for the red a rejection reason or a `-` diff line carries.
    fn accent_bold(&self, text: &str) -> String {
        paint(Style::AccentBold(self.accent), text, self.colour)
    }

    fn bold(&self, text: &str) -> String {
        paint(Style::Bold, text, self.colour)
    }

    fn green(&self, text: &str) -> String {
        paint(Style::Green, text, self.colour)
    }

    fn yellow(&self, text: &str) -> String {
        paint(Style::Yellow, text, self.colour)
    }

    fn red(&self, text: &str) -> String {
        paint(Style::Red, text, self.colour)
    }

    fn dim(&self, text: &str) -> String {
        paint(Style::Dim, text, self.colour)
    }
}

/// Which colour vocabulary a phase line's frame cell is painted from.
///
/// The run hands a face a role and plain text, never bytes it painted itself: the terminal face
/// paints the accent from the run's painter, a drawn screen paints it from its own palette, and
/// neither can turn the other's colour into visible text (docs/spec/tui.md, TUI-13).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Accent,
    Plain,
}

/// One phase line as it crosses the seam between the run and the face that draws it: the role its
/// frame cell is painted from, the frame when the line is a phase in motion, and plain phase text.
///
/// Nothing here is painted and nothing is escaped: the face that draws the line decides both, so a
/// surface that draws cells never receives a sequence the run already spelled (TUI-13).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhaseLine {
    pub role: Role,
    pub frame: Option<char>,
    pub text: String,
}

impl PhaseLine {
    /// A settled line: no frame and no paint of its own, so it reads as the report's plain text.
    fn settled(text: String) -> Self {
        PhaseLine {
            role: Role::Plain,
            frame: None,
            text,
        }
    }

    /// A phase named in words only, for a face that draws no animation of its own: the line an
    /// inline progress puts up before any frame exists (docs/spec/tui.md, TUI-13).
    fn named(text: &str) -> Self {
        PhaseLine {
            role: Role::Accent,
            frame: None,
            text: text.to_string(),
        }
    }

    /// The bytes the plain face writes for this line: the frame cell painted from the run's own
    /// vocabulary for the line's role, and the phase text beside it exactly as it was handed
    /// (docs/spec/output.md). Pure, so the terminal's bytes are asserted without a terminal.
    fn painted(&self, ink: Painter) -> String {
        match self.frame {
            Some(frame) => {
                let cell = match self.role {
                    Role::Accent => ink.accent(&frame.to_string()),
                    Role::Plain => frame.to_string(),
                };
                format!("{cell} {}", self.text)
            }
            None => self.text.clone(),
        }
    }
}

/// Where a transient progress line goes. The shipped sink writes to standard error; a test records,
/// so the phase sequence is asserted without a terminal anywhere and the no-terminal case is proven to
/// be silent rather than merely unobserved.
trait Sink {
    /// Rewrite the one live line in place.
    fn rewrite(&mut self, line: &PhaseLine);

    /// Erase the live line, leaving the cursor where it was: a warning that follows keeps its own line
    /// (docs/spec/output.md).
    fn clear(&mut self);

    /// Write the line that ends the progress and stays: it stops being transient.
    fn settle(&mut self, line: &PhaseLine);
}

/// A boxed sink is a sink: the run holds one box whichever face the progress has, so the pipeline
/// is the same code for a terminal line and for a drawn screen (docs/spec/tui.md, TUI-13).
impl Sink for Box<dyn Sink + Send> {
    fn rewrite(&mut self, line: &PhaseLine) {
        (**self).rewrite(line);
    }

    fn clear(&mut self) {
        (**self).clear();
    }

    fn settle(&mut self, line: &PhaseLine) {
        (**self).settle(line);
    }
}

/// The one real sink. `\r` returns to the start of the line and `\x1b[K` erases what was there, so a
/// shorter line never leaves the tail of a longer one behind. A failed write is dropped rather than
/// turned into an error: progress is a convenience, never a result.
struct StderrSink<W: Write> {
    err: W,
    /// The run's one painter, so the frame is coloured by the same decision as the report and the
    /// sink carries no colour gate of its own.
    ink: Painter,
}

impl StderrSink<io::Stderr> {
    /// The only constructor a run has, so the progress line cannot be pointed at standard output,
    /// where it would land in the report a pipe or a log captures (docs/spec/output.md).
    fn new(ink: Painter) -> Self {
        StderrSink {
            err: io::stderr(),
            ink,
        }
    }
}

#[cfg(test)]
impl<W: Write> StderrSink<W> {
    /// A test's own buffer, so the sink's exact bytes are asserted without a terminal anywhere.
    fn with_writer(ink: Painter, err: W) -> Self {
        StderrSink { err, ink }
    }
}

impl<W: Write> Sink for StderrSink<W> {
    fn rewrite(&mut self, line: &PhaseLine) {
        let _ = write!(self.err, "\r{}\x1b[K", line.painted(self.ink));
        let _ = self.err.flush();
    }

    fn clear(&mut self) {
        let _ = write!(self.err, "\r\x1b[K");
        let _ = self.err.flush();
    }

    fn settle(&mut self, line: &PhaseLine) {
        let _ = write!(self.err, "\r{}\x1b[K\n", line.painted(self.ink));
        let _ = self.err.flush();
    }
}

/// The line that ends the progress and stays: the counts the ranked title carries, and the time from
/// the loading phase to the end of ranking, with one decimal place (docs/spec/output.md). Pure.
fn done_line(usable: usize, rejected: usize, elapsed: Duration) -> String {
    format!(
        "done — {usable} usable, {rejected} rejected in {:.1} s",
        elapsed.as_secs_f64()
    )
}

/// One Braille cell of the animation, advanced one frame about every `SPIN_INTERVAL` for as long as a
/// phase is active (docs/spec/output.md). Ten cells, so the loop takes about a second to turn over.
const SPIN: [char; 10] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];

/// About ten frames a second: fast enough to read as motion, cheap enough that a frame costs nothing
/// beside the probes it is drawn over.
const SPIN_INTERVAL: Duration = Duration::from_millis(100);

/// The frame the animation shows once a phase has been active for `elapsed`. A pure function of the
/// time, so the animation can be asserted without a clock, a thread or a terminal (docs/spec/output.md).
fn spinner_frame(elapsed: Duration) -> char {
    let frame = (elapsed.as_millis() / SPIN_INTERVAL.as_millis()) as usize;
    SPIN[frame % SPIN.len()]
}

/// The one line the animation draws, as a value: the frame for the time this phase has been active,
/// the role that frame is painted from, and the phase's own text, so the probing count rides inside
/// the same line instead of becoming a second line (docs/spec/output.md). The frame is the accent and
/// the text beside it is not: the Braille cell is the one thing on the line that is the tool's own
/// mark, and a coloured phase would be a second vocabulary for the words. No escape byte is built
/// here — each face paints the role from its own vocabulary (docs/spec/tui.md, TUI-13). Pure.
fn phase_line(elapsed: Duration, text: &str) -> PhaseLine {
    PhaseLine {
        role: Role::Accent,
        frame: Some(spinner_frame(elapsed)),
        text: text.to_string(),
    }
}

/// What the run tells the animation. Both drawing messages carry an acknowledgement, so the caller
/// learns that the line it asked for is on the screen — a phase is visible the moment the run names
/// it, not on the next frame — and that a line is gone before a warning takes one of its own.
/// `Phase` is the run naming a phase and `Text` is the same phase's line changing under it: the frame
/// is a pure function of the time **this** phase has been active (docs/spec/output.md), so a phase starts
/// the clock and a count does not.
enum Tick {
    Phase(String, mpsc::SyncSender<()>),
    Text(String, mpsc::SyncSender<()>),
    Hide(mpsc::SyncSender<()>),
    Stop,
}

/// What one wait on the animation's channel produced. Its own type so the loop below can be driven by
/// a scripted wait in a test: no thread, no sleep and no terminal (docs/spec/output.md).
enum Wake {
    Message(Tick),
    Closed,
    Timeout,
}

/// The animation's whole loop, and the only place a frame is drawn: draw the line the phase handed it,
/// then wait up to `SPIN_INTERVAL`. A `Phase` replaces the line, starts the frame's clock over and is
/// drawn at once; a `Text` replaces the line without touching that clock, because a count changed and
/// the phase did not; a `Hide` erases the line and acknowledges, `Stop` or a closed channel ends the
/// loop, and a timeout is what advances the frame. So the frame moves with time and not with a change
/// of count — the whole point of the ticker: a phase that runs for five seconds visibly moves — and a
/// long run still opens every phase on the first cell (docs/spec/output.md). A frame does nothing but
/// draw, so no probe's timeout, measurement, rejection or join order changes because one was drawn.
fn run_ticker<S: Sink>(sink: &mut S, mut wait: impl FnMut(Duration) -> Wake) {
    let mut text: Option<String> = None;
    // The draw a message asked for, whose sender is released once the line is on the screen.
    let mut ack: Option<mpsc::SyncSender<()>> = None;
    let mut elapsed = Duration::ZERO;
    loop {
        if let Some(text) = text.as_deref() {
            sink.rewrite(&phase_line(elapsed, text));
        }
        if let Some(ack) = ack.take() {
            let _ = ack.send(());
        }
        match wait(SPIN_INTERVAL) {
            Wake::Message(Tick::Phase(next, drawn)) => {
                text = Some(next);
                elapsed = Duration::ZERO;
                ack = Some(drawn);
            }
            Wake::Message(Tick::Text(next, drawn)) => {
                text = Some(next);
                ack = Some(drawn);
            }
            Wake::Message(Tick::Hide(hidden)) => {
                sink.clear();
                text = None;
                let _ = hidden.send(());
            }
            Wake::Message(Tick::Stop) | Wake::Closed => return,
            Wake::Timeout => elapsed += SPIN_INTERVAL,
        }
    }
}

/// The sink the animation thread draws through: the run's own sink, behind the mutex both of them
/// write through, so a phase line and a frame can never split one line between them.
struct Locked<S> {
    sink: Arc<Mutex<S>>,
}

impl<S: Sink> Sink for Locked<S> {
    fn rewrite(&mut self, line: &PhaseLine) {
        lock(&self.sink).rewrite(line);
    }

    fn clear(&mut self) {
        lock(&self.sink).clear();
    }

    fn settle(&mut self, line: &PhaseLine) {
        lock(&self.sink).settle(line);
    }
}

/// The one mutex, with poisoning read as "take the data anyway": progress is decoration, so a panic
/// somewhere else must not turn a dropped line into a second panic. Never `unwrap`, as everywhere else
/// outside a test.
fn lock<S>(sink: &Mutex<S>) -> std::sync::MutexGuard<'_, S> {
    match sink.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

/// The animation thread and the channel to it. `hide` blocks until the line is off the screen, `stop`
/// joins, and `Drop` stops it, so an early `return Err` in `run()` cannot leave a thread drawing a
/// frame into the report that follows.
struct Ticker {
    tx: mpsc::Sender<Tick>,
    handle: Option<thread::JoinHandle<()>>,
}

impl Ticker {
    /// Start the animation over the run's sink. Standard library only: a thread, a channel, the
    /// mutex and the clock, so no terminal or progress crate is added for one cell of Braille.
    fn start<S: Sink + Send + 'static>(sink: Arc<Mutex<S>>) -> Self {
        let (tx, rx) = mpsc::channel();
        let handle = thread::spawn(move || {
            let mut locked = Locked { sink };
            run_ticker(&mut locked, |interval| match rx.recv_timeout(interval) {
                Ok(message) => Wake::Message(message),
                Err(mpsc::RecvTimeoutError::Timeout) => Wake::Timeout,
                Err(mpsc::RecvTimeoutError::Disconnected) => Wake::Closed,
            });
        });
        Ticker {
            tx,
            handle: Some(handle),
        }
    }

    /// Hand the animation a new line and wait for it to be drawn, so the phase is on screen before the
    /// work it names starts. One writer draws the line, so a phase and a frame can never split it.
    fn draw(&self, tick: fn(String, mpsc::SyncSender<()>) -> Tick, line: String) {
        let (ack, drawn) = mpsc::sync_channel(0);
        if self.tx.send(tick(line, ack)).is_err() {
            // The animation is already gone; there is no line to put up and nothing to wait for.
            return;
        }
        let _ = drawn.recv();
    }

    /// A phase starts: the line goes up and the frame's clock starts over.
    fn phase(&self, line: String) {
        self.draw(Tick::Phase, line);
    }

    /// The phase's line changes without the phase changing, so the clock keeps running.
    fn text(&self, line: String) {
        self.draw(Tick::Text, line);
    }

    /// Erase the line and wait until it is gone, so a warning that follows starts on a line of its own
    /// and nothing the animation drew can overwrite it (docs/spec/output.md).
    fn hide(&self) {
        let (ack, acked) = mpsc::sync_channel(0);
        if self.tx.send(Tick::Hide(ack)).is_err() {
            // The animation is already gone, so it has nothing left on the screen to erase.
            return;
        }
        let _ = acked.recv();
    }

    /// Stop and join: after this call no frame can be drawn, so the summary and the report that follow
    /// are the last things on that line.
    fn stop(&mut self) {
        let Some(handle) = self.handle.take() else {
            return;
        };
        let _ = self.tx.send(Tick::Stop);
        let _ = handle.join();
    }
}

impl Drop for Ticker {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The probing line: `probing 3 mirrors… 1/3`. `done` is how many probes the whole run has finished
/// and `total` how many it has to probe, which `await_probes` reads from the probes themselves rather
/// than from the joins. Both grow when the one widening adds candidates, so the line never runs
/// backwards (docs/spec/output.md). Pure, so the count can be asserted without a terminal.
fn probing_line(done: usize, total: usize) -> String {
    let noun = if total == 1 { "mirror" } else { "mirrors" };
    format!("probing {total} {noun}… {done}/{total}")
}

/// The status line a run shows while it works: one line, on standard error, rewritten in place, and
/// only when standard error is a terminal (docs/spec/output.md). With no terminal there is no `Ticker` at
/// all — nothing is started to draw a line — so a piped run takes the same code path and writes
/// nothing: no line, no frame and no "still working" notice.
struct Progress<S: Sink> {
    /// The run's sink, shared with the animation thread, so the summary the run writes and a frame the
    /// animation draws can never split one line between them.
    sink: Arc<Mutex<S>>,
    /// The animation, when there is one. `None` is a piped run, or a progress drawn on the calling
    /// thread.
    ticker: Option<Ticker>,
    /// Whether this progress draws through its sink on the calling thread instead of handing a thread
    /// the lines: a screen that owns the terminal draws its own frames, and nothing else may draw on
    /// that terminal (docs/spec/tui.md, TUI-15).
    inline: bool,
    started: Instant,
    /// How many probes this run has finished. Pass 1 and the one widening of `docs/spec/pipeline.md` step 4 both count
    /// into it, because both probe the run's one candidate set: a count that restarted would show a
    /// viewer `30/30` and then `0/30` for the same set.
    probed: usize,
    /// Whether probing has named itself yet. The first probing line of a run starts that phase, so the
    /// frame's clock starts with it; the count updates after it are the same phase and are not.
    probing: bool,
}

impl<S: Sink + Send + 'static> Progress<S> {
    /// The clock starts here, so the summary spans the run's work and not only its last phase.
    /// `enabled` is whether standard error is a terminal: false starts no thread at all. The sink
    /// itself carries whatever decides how its bytes are painted.
    fn new(sink: S, enabled: bool) -> Self {
        let sink = Arc::new(Mutex::new(sink));
        let ticker = enabled.then(|| Ticker::start(Arc::clone(&sink)));
        Progress {
            sink,
            ticker,
            inline: false,
            started: Instant::now(),
            probed: 0,
            probing: false,
        }
    }
}

impl<S: Sink> Progress<S> {
    /// A progress that draws through its sink on the calling thread: no animation thread, and every
    /// phase, count and settled line handed straight to a screen that is already drawing. A TUI
    /// re-probe uses this, because the terminal belongs to that screen's input loop
    /// (docs/spec/tui.md, TUI-15).
    fn inline(sink: S) -> Self {
        Progress {
            sink: Arc::new(Mutex::new(sink)),
            ticker: None,
            inline: true,
            started: Instant::now(),
            probed: 0,
            probing: false,
        }
    }

    fn enabled(&self) -> bool {
        self.ticker.is_some()
    }

    /// Hand one line to whoever draws this progress: the animation thread when there is one, the sink
    /// itself when the screen draws, and nobody when the run has no terminal.
    fn draw(&self, line: &str, start_phase: bool) {
        match &self.ticker {
            Some(ticker) => {
                if start_phase {
                    ticker.phase(line.to_string());
                } else {
                    ticker.text(line.to_string());
                }
            }
            None if self.inline => {
                // A screen that draws its own frame has no clock to reset: a phase, a count and a
                // settled line are all the one line it puts up (`docs/spec/tui.md`, TUI-13). No
                // frame is carried, because no animation thread is turning one.
                lock(&self.sink).rewrite(&PhaseLine::named(line));
            }
            None => {}
        }
    }

    /// Name the phase now — a person sees it the moment it starts, not on the next frame — and let the
    /// animation redraw it with each frame from then on. The frame's clock starts here, because it is
    /// a function of how long this phase has been active and of nothing earlier in the run.
    fn phase(&mut self, line: String) {
        self.draw(&line, true);
    }

    /// The phase's line changes and the phase does not, so the frame keeps the age it has.
    fn show(&mut self, line: String) {
        self.draw(&line, false);
    }

    /// The four phases docs/spec/output.md names, in the order a run reaches them.
    fn load(&mut self) {
        self.phase("loading the mirror list".to_string());
    }

    fn reference(&mut self) {
        self.phase("verifying the reference".to_string());
    }

    /// The candidates probed **so far** (docs/spec/output.md). The first line of the run starts the probing
    /// phase; every later one is the same phase counting higher.
    fn probe(&mut self, done: usize, total: usize) {
        let line = probing_line(done, total);
        if self.probing {
            self.show(line);
        } else {
            self.probing = true;
            self.phase(line);
        }
    }

    fn ranked(&mut self) {
        self.phase("ranking".to_string());
    }

    /// Erase the live line before something that needs a line of its own, such as a warning. It waits
    /// for the erase, so the warning cannot land on a line the animation redraws.
    fn clear(&mut self) {
        if let Some(ticker) = &self.ticker {
            ticker.hide();
        }
    }

    /// End the progress where no summary belongs: the line is erased and the animation stopped and
    /// joined, so the report that prints next cannot have a frame written over it (docs/spec/output.md). A
    /// run that stops before ranking prints no `done` line, because there is no count to give.
    fn stop(&mut self) {
        self.clear();
        self.halt();
    }

    /// Stop and join the animation and leave the line as it is, for a caller that replaces it itself —
    /// the summary does — or has erased it already.
    fn halt(&mut self) {
        if let Some(ticker) = &mut self.ticker {
            ticker.stop();
        }
    }

    /// End the progress at the end of ranking: the animation is stopped first, so no frame may follow
    /// the summary or the report's first line, and the line becomes the one summary that stays
    /// (docs/spec/output.md).
    fn finish(&mut self, usable: usize, rejected: usize) {
        if !self.enabled() && !self.inline {
            return;
        }
        self.halt();
        let line = PhaseLine::settled(done_line(usable, rejected, self.started.elapsed()));
        lock(&self.sink).settle(&line);
    }
}

/// How often the run asks the probes whether they have finished: short enough that the count it hands
/// the animation keeps up with the mirrors landing, long enough that asking costs nothing. The frames
/// between two counts come from the animation's own clock, not from this poll.
const PROBE_POLL: Duration = Duration::from_millis(50);

/// Wait for every probe with the line counting the probes that have **finished**, and hand back the
/// joins in candidate order. `handle.join()` blocks in candidate order, so a loop that joins first
/// would count the joins: a slow first mirror would freeze the line while the other twenty-eight are
/// already done, which is not "the candidates probed so far" (docs/spec/output.md). Polling the probes
/// gives the animation a new count as each one lands, and the results still come back in candidate
/// order, so nothing downstream depends on which probe answered first.
fn await_probes<T, S: Sink>(
    handles: Vec<thread::JoinHandle<T>>,
    progress: &mut Progress<S>,
) -> Vec<thread::Result<T>> {
    // `n/m` counts the candidates probed so far in the run, not in this batch: the one widening adds
    // to the same candidate set, so the second pass continues at `30/60` instead of restarting at
    // `0/30` after the viewer already saw `30/30` (docs/spec/output.md).
    let batch = handles.len();
    let done_before = progress.probed;
    let total = done_before + batch;
    // The line goes up before the first wait, so the probing phase is visible from its first
    // millisecond instead of after the first probe comes back. An empty candidate set has nothing
    // to count and shows no line at all.
    if total > 0 {
        progress.probe(done_before, total);
    }
    let mut shown = 0;
    loop {
        let done = handles.iter().filter(|h| h.is_finished()).count();
        if done != shown {
            progress.probe(done_before + done, total);
            shown = done;
        }
        if done == batch {
            break;
        }
        thread::sleep(PROBE_POLL);
    }
    progress.probed = total;
    handles.into_iter().map(|h| h.join()).collect()
}

/// Probe one batch of candidates, each on its own thread with its own `Net`, and hand the answers back
/// in candidate order. Both passes use this, so the one widening probes exactly as pass 1 does. A
/// probe thread that crashed is reported as a rejection instead of becoming a silent gap: `probe`
/// has no panic path of its own, so a crash is a bug and the run says so.
fn probe_candidates<S: Sink>(
    candidates: &[mirrors::Mirror],
    codename: &str,
    arch: &str,
    progress: &mut Progress<S>,
    rejected: &mut Vec<Rejected>,
) -> ProbeBatch {
    let handles: Vec<_> = candidates
        .iter()
        .cloned()
        .map(|m| {
            let (codename, arch) = (codename.to_string(), arch.to_string());
            thread::spawn(move || {
                let net = net();
                let r = probe::probe(&net, &m.url, &codename, &arch);
                (m, r)
            })
        })
        .collect();
    let mut batch = Vec::new();
    for (m, joined) in candidates.iter().zip(await_probes(handles, progress)) {
        match joined {
            Ok(done) => batch.push(done),
            Err(_) => rejected.push(Rejected {
                host: m.url.trim_end_matches('/').to_string(),
                kind: Reject::Crashed,
                why: "the probe crashed unexpectedly".to_string(),
            }),
        }
    }
    batch
}

/// One probe pass's answers, turned into everything the run reads from them: the ranking, each
/// mirror's detail facts, the refusals, and the write baseline. The first pass and a TUI re-probe both
/// come through here, so `r` cannot rank, refuse or baseline a mirror differently from the pass that
/// filled the table (docs/spec/tui.md, TUI-15).
struct Assembled {
    ranked: Vec<fresh::Probed>,
    details: std::collections::HashMap<String, Detail>,
    rejected: Vec<Rejected>,
    /// The freshness baseline a write may trust, built from **this** pass's verified dates: nothing
    /// measured before a re-probe may authorize one (SPEC: Freshness trust boundary).
    trusted_baseline: Option<verify::VerifiedDate>,
}

fn assemble(
    results: ProbeBatch,
    mut rejected: Vec<Rejected>,
    reference: Option<&probe::Reference>,
    mirror_asn: &std::collections::HashMap<String, ResolvedAs>,
    server_asn: Option<&str>,
) -> Assembled {
    // The read-only ranking baseline (`docs/spec/pipeline.md` step 8): the canonical archive; when it was
    // unreachable, the newest candidate date, verified or not, because ranking must work without
    // `gpgv`. Read over the union, so a widened mirror is not called stale against pass 1's date.
    let baseline = ranking_baseline(reference, &results);
    // Write baseline (SPEC: Freshness trust boundary, ruling 5): verified values only, so a write
    // fails closed when nothing verified. The writer holds the selected mirror's proof against it.
    let trusted_baseline = write_baseline(
        reference,
        results
            .iter()
            .filter_map(|(_, answer)| answer.as_ref().ok())
            .filter_map(|outcome| outcome.verified_updates)
            .collect(),
    );
    let reference_security = reference.and_then(|r| r.security);
    let mut probed: Vec<fresh::Probed> = Vec::new();
    let mut details: std::collections::HashMap<String, Detail> = std::collections::HashMap::new();
    for (m, r) in results {
        match r {
            Ok(o) => {
                let lag = fresh::lag(baseline, o.updates_date);
                details.insert(o.url.clone(), detail_of(reference_security, &m.country, &o));
                if fresh::is_stale(lag) {
                    rejected.push(Rejected {
                        host: m.url.trim_end_matches('/').to_string(),
                        kind: Reject::Stale(lag),
                        why: format!(
                            "stale: {} h behind the freshest date; the limit is {} h",
                            lag / 3600,
                            fresh::MAX_LAG_SECS / 3600
                        ),
                    });
                } else {
                    probed.push(fresh::Probed {
                        url: o.url,
                        updates_date: o.updates_date,
                        verified_updates: o.verified_updates,
                        lag_secs: lag,
                        throughput_bps: o.throughput_bps,
                        latency_ms: o.latency_ms,
                        same_as: server_asn.is_some()
                            && mirror_asn.get(as_key(&m.url)).map(|a| a.asn.as_str()) == server_asn,
                        signature: o.updates_signature,
                    });
                }
            }
            Err(e) => rejected.push(Rejected {
                host: m.url.trim_end_matches('/').to_string(),
                kind: rejection(&e),
                why: e.to_string(),
            }),
        }
    }
    rejected.sort_by(|a, b| a.host.cmp(&b.host));
    Assembled {
        ranked: fresh::rank(probed),
        details,
        rejected,
        trusted_baseline,
    }
}

/// Where the country in the header came from, and whether it constrains anything. Under `--any` the
/// country is display-only, so the header says `not a constraint` instead of reading like a filter
/// that decided the candidate set (`docs/spec/pipeline.md` step 4); with no country at all it reads `any (--any)`.
fn origin_label(any: bool, country_known: bool, given: bool) -> &'static str {
    if any {
        match (country_known, given) {
            (false, _) => "--any",
            (true, true) => "--country, not a constraint",
            (true, false) => "detected, not a constraint",
        }
    } else if given {
        "--country"
    } else {
        "detected"
    }
}

/// The country a recommendation names: the selected mirror's own, which `detail_of` recorded from the
/// list. It is the mirror's and not the run's, because the two differ once a run is not narrowed to
/// its own country (docs/spec/cli.md); `unknown` covers a mirror whose probe recorded none.
fn recommendation_country<'a>(
    details: &'a std::collections::HashMap<String, Detail>,
    url: &str,
) -> &'a str {
    details.get(url).map_or("unknown", |d| d.country.as_str())
}

/// The run's identity: version, release and the country the run used, with the source of the
/// country, because `--country` is an override and the line says which one won (docs/spec/cli.md). It is
/// the accent, so the first line a run prints is the one that says whose tool this is.
fn header_identity(
    version: &str,
    distro: &str,
    country: &str,
    origin: &str,
    ink: Painter,
) -> String {
    ink.accent_bold(&format!(
        "apt-scout {version} · {distro} · country: {country} ({origin})"
    ))
}

/// The facts about where the answer came from: the server's AS, the mirror list source and the
/// freshness reference. The server's AS is proof that the AS comparison happened at all and not a
/// fact a person choosing a mirror acts on, so the default line keeps `mirrors:` and `reference:` and
/// the AS is `--verbose`'s (docs/spec/output.md).
fn header_context(
    server_as: Option<&str>,
    list_source: &str,
    reference: Option<&probe::Reference>,
    verbose: bool,
) -> String {
    let reference = match reference {
        Some(r) => format!(
            "reference: archive.ubuntu.com ({})",
            signature_words(&r.updates_signature)
        ),
        None => "reference: newest mirror date (archive.ubuntu.com unreachable)".to_string(),
    };
    if verbose {
        return format!(
            "server {} · mirrors: {list_source} · {reference}",
            server_as.unwrap_or("AS unknown")
        );
    }
    format!("mirrors: {list_source} · {reference}")
}

/// A section title with an annotation on the right, so a heading can state the rule it follows
/// without a sentence underneath the table. The heading is the bold accent — the one ink every
/// `titled()` heading shares — and is painted after its padding so the annotation stays in its
/// column.
fn titled(left: &str, right: &str, ink: Painter) -> String {
    if right.is_empty() {
        ink.accent_bold(left)
    } else {
        format!("{}  {right}", ink.accent_bold(&format!("{left:<45}")))
    }
}

/// The one line under the table when no row has AS data: the run's own reason for it, because a
/// column of `unknown` would read as an answer (`docs/spec/pipeline.md` step 9). Only `--verbose` has that column, so
/// only a `--verbose` run has the gap to explain: the default table never shows an AS, and a note
/// apologising for a column it does not print would be a fact with nothing behind it.
fn as_note(rows: &[Row], reason: Option<&str>, verbose: bool) -> Option<String> {
    if !verbose || rows.is_empty() || rows.iter().any(|row| row.as_cell.is_some()) {
        return None;
    }
    Some(format!(
        "note: AS data unavailable ({})",
        escape::control_free(reason.unwrap_or("no AS lookup answered"))
    ))
}

/// `Ranked — 5 of 12 usable, 7 rejected`, with one clause per column that needs one underneath the
/// title (docs/spec/output.md): the column words are the only place a reader learns that `behind` is
/// freshness and `latency` is the network. `verified`'s clause says what the three cell values mean
/// without repeating the `yes`/`no`/`?` rule, which `--help` spells out.
fn ranked_title(shown: usize, usable: usize, rejected: usize, ink: Painter) -> String {
    titled(
        &format!("Ranked — {shown} of {usable} usable, {rejected} rejected"),
        "behind = -updates age vs freshest · latency = round trip · verified = InRelease signature",
        ink,
    )
}

/// One ranked row, as presentation needs it: nothing here decides anything.
struct Row<'a> {
    url: &'a str,
    updates_date: i64,
    lag_secs: i64,
    throughput_bps: u64,
    latency_ms: u64,
    signature: &'a verify::SignatureStatus,
    /// `12929 same` when the run has the mirror's AS; the column exists when any row has one. The
    /// default report never fills it in, because the AS number and its match are proof that the
    /// tie-break was auditable and not a fact a reader acts on (docs/spec/output.md).
    as_cell: Option<String>,
    /// The host this mirror redirected to, when it is not its own host (`docs/spec/pipeline.md` step 7).
    redirect_host: Option<&'a str>,
}

/// The narrowest the `as` column may be: a table with AS data still says `unknown` for a mirror the
/// lookup could not name, and that word must fit the column it shares with the ASNs.
const AS_MIN_WIDTH: usize = 7;

/// The width of the `verified` column: the heading word itself, so the three short cells (`yes`, `no`,
/// `?`) all fit and a note that follows a cell starts under the `notes` heading instead of five
/// columns left of it.
const VERIFIED_WIDTH: usize = 8;

/// The most columns a redirect host may take in the `notes` cell. A host longer than this is cut,
/// so one long name cannot wrap the table; `--verbose` prints it in full.
const REDIR_HOST_MAX: usize = 16;

/// What a cut host ends in. `~` cannot appear in a hostname, so a real host is never read as a cut
/// one, and it costs one column, so `REDIR_HOST_MAX` bounds the cell whether or not it was cut.
const CUT_MARKER: char = '~';

/// The ranked table (`docs/spec/pipeline.md` step 9): rank, mirror, behind, speed, latency, AS, verified, notes. The AS
/// column is left out entirely when no row has AS data, so it can never read as "every mirror is
/// unknown"; the notes column is left out when no shown row has a note, so a plain table gains no
/// empty column.
fn ranked_rows(rows: &[Row], ink: Painter) -> Vec<String> {
    // Both facts `docs/spec/pipeline.md` step 9 asks for, in one cell: the ASN the lookup answered and whether it is
    // the server's. A fixed printed width would either cut a 6-digit ASN or waste columns on a
    // 4-digit one, so the column is as wide as the widest cell it holds.
    let as_width = rows
        .iter()
        .filter_map(|row| row.as_cell.as_deref())
        .map(str::len)
        .max()
        .map(|widest| widest.max(AS_MIN_WIDTH));
    let notes: Vec<Option<String>> = rows.iter().map(note_cell).collect();
    let with_notes = notes.iter().any(Option::is_some);
    let mut out = Vec::new();
    // Each heading word is padded first and dimmed second: the width format counts bytes, so a
    // dimmed word would lose its padding and shift every column under it.
    //
    // `behind` is six columns where `lag` was three, so the numeric field grew to six in the same
    // edit: a heading wider than its field overflows it and pushes every column after it one column
    // to the right of the rows below, which is exactly the drift this table cannot afford.
    let mut head = format!("  {:>2}  {:<44} ", "#", "mirror");
    head.push_str(&ink.dim(&format!("{:>6}", "behind")));
    head.push(' ');
    head.push_str(&ink.dim(&format!("{:>10}", "speed")));
    head.push(' ');
    head.push_str(&ink.dim(&format!("{:>9}", "latency")));
    if let Some(width) = as_width {
        head.push_str(&format!(" {:>width$}", "as"));
    }
    head.push_str(&format!("  {:<VERIFIED_WIDTH$}", "verified"));
    if with_notes {
        head.push_str("  notes");
    }
    out.push(head);
    for (i, row) in rows.iter().enumerate() {
        let mut line = format!(
            "  {:>2}  {:<44.44} {:>6} {:>10} {:>9}",
            i + 1,
            escape::control_free(row.url),
            format!("{}m", row.lag_secs / 60),
            format!("{:.1} MB/s", row.throughput_bps as f64 / 1e6),
            format!("{} ms", row.latency_ms)
        );
        if let Some(width) = as_width {
            let cell = row.as_cell.as_deref().unwrap_or("unknown");
            line.push_str(&format!(" {cell:>width$}"));
        }
        if let Some(note) = &notes[i] {
            // The cell is painted first and padded second, and only a row with a note pads: the
            // escape sequence would spend the padding on itself, and a row that ends at its cell
            // must not carry trailing blanks a captured line would still show. The two columns of
            // separation the heading has before `notes` are part of the width, so a note starts
            // under `notes` and not two columns left of it.
            let pad = VERIFIED_WIDTH + 2 - signature_cell(row.signature).chars().count();
            line.push_str("  ");
            line.push_str(&signature_cell_painted(row.signature, ink));
            line.push_str(&" ".repeat(pad));
            line.push_str(note);
        } else {
            line.push_str("  ");
            line.push_str(&signature_cell_painted(row.signature, ink));
        }
        out.push(line);
    }
    out
}

/// The trailing `notes` cell, last so the facts it carries never push a row's other columns around:
/// `redir:<host>` for a redirect to another host, cut so one long name cannot wrap the table. The
/// `-security` lag this cell used to carry is proof about a pocket that decides nothing, and
/// `Detail` prints that pocket's date and lag in full, so the default report spends no column on it
/// (docs/spec/output.md). `None` when the row has no note, so the column can be omitted.
fn note_cell(row: &Row) -> Option<String> {
    row.redirect_host.map(|host| {
        format!(
            "redir:{}",
            escape::control_free(&host_prefix(host, REDIR_HOST_MAX))
        )
    })
}

/// At most `room` columns of a host, ending in `CUT_MARKER` when the host did not fit: a cell that
/// silently stopped at `redir:a-very-long-mir` cannot be told from a host of that name. A host of
/// exactly `room` columns is not cut and carries no marker, so the marker means one thing only.
fn host_prefix(host: &str, room: usize) -> String {
    if host.chars().count() <= room {
        return host.to_string();
    }
    // The marker takes the last column, so the whole cell stays inside `room`.
    let mut cut: String = host.chars().take(room.saturating_sub(1)).collect();
    cut.push(CUT_MARKER);
    cut
}

/// What `--verbose` prints about one mirror: the country, the resolved address, the AS and its
/// holder, both pocket dates with their lag and the redirect the probe saw. The default report shows
/// only the redirect, cut, so this is where the rest of the proof lives (docs/spec/output.md). The
/// `-security` lag is computed once, here, so no two places can disagree about it.
fn detail_of(reference_security: Option<i64>, country: &str, outcome: &probe::Outcome) -> Detail {
    let security_lag = match (reference_security, outcome.security_date) {
        (Some(reference), Some(security)) => Some(fresh::lag(reference, security)),
        _ => None,
    };
    Detail {
        country: country.to_string(),
        security_date: outcome.security_date,
        security_lag,
        redirected_to: outcome.redirected_to.clone(),
    }
}

/// The rows the table prints, in rank order and capped at `top`, each carrying the AS cell (a
/// `--verbose` fact) and the redirect the `notes` column shows. The note fact and the facts `Detail`
/// prints are read from the run's own probe results (`details`) instead of being recomputed here, so
/// the table and `--verbose` describe the same run (`docs/spec/pipeline.md` steps 7 and 8).
/// No decision reads `verbose`:
/// it decides only whether the AS cell is filled in at all.
fn table_rows<'a>(
    ranked: &'a [fresh::Probed],
    details: &'a std::collections::HashMap<String, Detail>,
    mirror_asn: &std::collections::HashMap<String, ResolvedAs>,
    server_asn: Option<&str>,
    top: usize,
    verbose: bool,
) -> Vec<Row<'a>> {
    ranked
        .iter()
        .take(top)
        .map(|r| {
            let detail = details.get(&r.url);
            Row {
                url: &r.url,
                updates_date: r.updates_date,
                lag_secs: r.lag_secs,
                throughput_bps: r.throughput_bps,
                latency_ms: r.latency_ms,
                signature: &r.signature,
                as_cell: if verbose {
                    as_cell(mirror_asn, server_asn, &r.url)
                } else {
                    None
                },
                // A redirect is a fact about how the request was answered, not a decision, so the
                // row carries it and the table prints it cut; `--verbose` prints it whole.
                redirect_host: detail.and_then(|d| d.redirected_to.as_deref()),
            }
        })
        .collect()
}

/// The refused mirrors as the TUI shows them: escaped where the strings come from the probe, so
/// the renderer cannot forget (docs/threat-model.md, A10).
fn tui_rejected(rejected: &[Rejected]) -> Vec<tui::RejectedRow> {
    rejected
        .iter()
        .map(|rejected| tui::RejectedRow {
            host: escape::control_free(&rejected.host),
            // `label()` already escaped the value where it was composed (D93).
            kind: rejected.kind.label(),
            why: escape::control_free(&rejected.why),
        })
        .collect()
}

/// One TUI row, built from what ranking produced. The host is mirror-controlled too, but
/// `mirrors::validate_url` has already rejected a host with a control character, while the country
/// comes from the list and is escaped here.
fn tui_entry(index: usize, row: &Row, detail: Option<&Detail>) -> tui::Entry {
    tui::Entry {
        // The row's own URL, unescaped: a check names the mirror itself, so it survives a re-probe
        // and can never be handed to the writer as another mirror's index (TUI-15, ADR-0016).
        url: row.url.to_string(),
        host: host_of(row.url),
        country: detail.map_or_else(
            || String::from("unknown"),
            |d| escape::control_free(&d.country),
        ),
        latency_ms: row.latency_ms,
        throughput_bps: row.throughput_bps,
        lag_secs: row.lag_secs,
        verified: matches!(row.signature, verify::SignatureStatus::Verified(_)),
        recommended: index == 0,
    }
}

/// The seam between the TUI and the run. It builds the plan a keystroke would confirm, and it is the
/// only code in the TUI path that can write: `src/tui.rs` never names the writer, so the boundary is
/// structural rather than a rule (docs/threat-model.md, A10).
struct TuiDriver<'a> {
    root: bool,
    sudo: String,
    /// The ranked set the screen shows, owned because a re-probe replaces it, and the set the chosen
    /// rows are resolved from: an index from the screen always names a mirror of the ranking the screen
    /// is showing (docs/spec/tui.md, TUI-15).
    ranked: Vec<fresh::Probed>,
    /// The apt root this run was handed, so the seam builds against the same tree the CLI would.
    apt_dir: &'a Path,
    inventory: &'a sources::Inventory,
    roots: &'a [sources::MirrorRoot],
    platform: plan::Platform,
    /// The country the mirror list gave each candidate, and the country this run is for: what the
    /// warnings are about, read here because the TUI shows facts and decides nothing (TUI-8). Owned
    /// with `ranked`, for the same reason.
    countries: std::collections::HashMap<String, Detail>,
    /// The refusals the rebuilt table shows after the ranked rows (TUI-4), owned with `ranked`.
    rejected: Vec<Rejected>,
    run_country: Option<&'a str>,
    /// The write baseline, rebuilt by a re-probe so no write uses a proof measured before it.
    baseline: Option<verify::VerifiedDate>,
    /// The plan `prepare` built and the clock instant it was built with. `commit` writes this and
    /// takes no arguments, so a key cannot supply bytes. The instant is the backup directory's name:
    /// it is fixed with the plan, so the path the dialog printed is the directory the write creates
    /// (docs/spec/tui.md, TUI-7).
    pending: Option<(plan::Plan, u64)>,
    /// What `r` probes again, and the reference it ranks against: the run's own candidate set, the
    /// same probe and the same canonical archive (docs/spec/tui.md, TUI-15).
    reference: Option<&'a probe::Reference>,
    candidates: Vec<mirrors::Mirror>,
    codename: String,
    arch: String,
    /// The AS answer the run already has: a lookup is not a probe measurement and nothing a re-probe
    /// decides reads it, so `r` does not ask Team Cymru again.
    mirror_asn: std::collections::HashMap<String, ResolvedAs>,
    server_asn: Option<String>,
    /// The row limit and the verbose flag the table was built with, so a rebuilt table is the same
    /// table (docs/spec/cli.md, `--top`).
    top: usize,
    verbose: bool,
}

impl TuiDriver<'_> {
    /// The screen's model for the ranking this driver holds now: the one thing a re-probe and the
    /// first pass both build, so a rebuilt table cannot be laid out differently from the first one.
    fn screen(&self) -> tui::Reprobed {
        let rows = table_rows(
            &self.ranked,
            &self.countries,
            &self.mirror_asn,
            self.server_asn.as_deref(),
            self.top,
            self.verbose,
        );
        let entries: Vec<tui::Entry> = rows
            .iter()
            .enumerate()
            .map(|(index, row)| tui_entry(index, row, self.countries.get(row.url)))
            .collect();
        let facts: Vec<DetailFacts> = rows
            .iter()
            .map(|row| {
                detail_facts(
                    row,
                    self.countries.get(row.url),
                    self.mirror_asn.get(as_key(row.url)),
                )
            })
            .collect();
        let rejected = tui_rejected(&self.rejected);
        tui::Reprobed {
            entries,
            facts,
            rejected,
        }
    }
}

impl tui::Driver for TuiDriver<'_> {
    fn prepare(&mut self, chosen: &[usize]) -> tui::Prepared {
        let Some(&index) = chosen.first() else {
            return tui::Prepared::Refused {
                lines: vec![String::from(
                    "nothing is checked: Space checks the mirror under the cursor",
                )],
                exit: 2,
            };
        };
        // The mirror is reached by index, never by its escaped display key: that key is not
        // injective, so a lookup by string could write a mirror the screen never showed.
        let Some(probed) = self.ranked.get(index) else {
            return tui::Prepared::Refused {
                lines: vec![String::from(
                    "that mirror is no longer in this run's ranking",
                )],
                exit: 1,
            };
        };
        // Every other checked mirror reaches the plan as an alternative, in the order given: rank
        // order, which is the order the screen checked them in (docs/spec/tui.md, TUI-5). Each one
        // resolves against the same ranking as the primary, so a row that left the ranking refuses
        // the whole plan instead of silently dropping a mirror the user checked.
        let mut alternatives: Vec<String> = Vec::new();
        for &other in chosen.iter().skip(1) {
            let Some(alternative) = self.ranked.get(other) else {
                return tui::Prepared::Refused {
                    lines: vec![String::from(
                        "that mirror is no longer in this run's ranking",
                    )],
                    exit: 1,
                };
            };
            alternatives.push(alternative.url.clone());
        }
        let apt = self.apt_dir;
        match build_plan(
            apt,
            self.inventory,
            self.roots,
            probed,
            &alternatives,
            self.platform,
        ) {
            Ok(Some(plan)) => {
                // The backup directory is named here, with the plan, and not when the key is pressed:
                // the dialog prints this path and the write creates this directory and no other, so a
                // name minted at the write could name a directory nobody ever read (TUI-7).
                let now = match now_secs() {
                    Ok(now) => now,
                    Err((code, message)) => {
                        return tui::Prepared::Refused {
                            lines: vec![message],
                            exit: code,
                        };
                    }
                };
                let id = match manifest::BackupId::from_secs(now) {
                    Ok(id) => id,
                    Err(e) => {
                        return tui::Prepared::Refused {
                            lines: vec![format!(
                                "cannot name the backup directory for {now}: {e}. Nothing was written."
                            )],
                            exit: 1,
                        };
                    }
                };
                // The dialog shows the plan the CLI prints, and nothing twice: `planned_change_lines`
                // is the whole block, changes first and the backup path last (docs/spec/tui.md, TUI-7).
                let mut lines =
                    planned_change_lines(apt, self.inventory, &plan, Some(&id), Painter::plain());
                // A root confirmation names the refresh it will run before consent, inside the same
                // lines the fit gate measures (TUI-7 step 2, TUI-14).
                if self.root {
                    lines.push(String::from(REFRESH_DIALOG_LINE));
                }
                // Keyed exactly as the detail map is: a candidate URL carries its trailing slash, and a
                // trimmed needle misses every key, which is how this warning was once unreachable.
                let mirror_country = self
                    .countries
                    .get(probed.url.as_str())
                    .map(|detail| detail.country.as_str());
                let warnings = tui_warnings(probed, mirror_country, self.run_country);
                self.pending = Some((plan, now));
                tui::Prepared::Plan { lines, warnings }
            }
            Ok(None) => tui::Prepared::Refused {
                lines: vec![String::from(
                    "every eligible file already points at this mirror, so there is nothing to write",
                )],
                exit: 0,
            },
            Err((code, message)) => tui::Prepared::Refused {
                lines: vec![escape::control_free(&message)],
                exit: code,
            },
        }
    }

    fn commit(&mut self) -> tui::Committed {
        if !self.root {
            return tui::Committed::NotRoot {
                line: self.sudo.clone(),
            };
        }
        let Some((plan, now)) = self.pending.as_ref() else {
            return tui::Committed::Refused {
                lines: vec![String::from("there is no plan to write")],
                exit: 1,
            };
        };
        // The instant the plan was built with, not a fresh read of the clock: the directory this write
        // creates is the one the dialog printed, and an existing directory at that name is the writer's
        // own refusal, never a second name chosen after the fact (docs/spec/tui.md, TUI-7).
        match apply::apply(plan, self.baseline.as_ref(), *now) {
            Ok(outcome) => {
                let uri = match plan.authority() {
                    plan::Authority::Mirror { uri, .. } => Some(uri.as_str()),
                    plan::Authority::Restore { .. } => None,
                };
                let lines = written_result_lines(&outcome.backup_id, &outcome.touched, uri);
                tui::Committed::Written { lines }
            }
            Err(error) => tui::Committed::Refused {
                lines: vec![write_result_line(&error.to_string())],
                exit: error.exit_code(),
            },
        }
    }

    fn root(&self) -> bool {
        self.root
    }

    fn sudo_line(&self) -> String {
        self.sudo.clone()
    }

    /// `r`: the same probe over the run's own candidate set, and then the same assembly the first pass
    /// ran, so the table, the ranking, the recommendation and the panel are rebuilt from the new
    /// result before any key acts on them. Every plan built before it is dropped, and the write
    /// baseline is this pass's (docs/spec/tui.md, TUI-15).
    fn reprobe(&mut self, work: &mut dyn tui::Reporter) -> Option<tui::Reprobed> {
        if self.candidates.is_empty() {
            return None;
        }
        let mut rejected: Vec<Rejected> = Vec::new();
        let answer = {
            // The screen draws the work on the calling thread, so nothing else touches its terminal,
            // and the phases and counts are the run's own (TUI-13).
            let mut progress = Progress::inline(TuiWork { work });
            let results = probe_candidates(
                &self.candidates,
                &self.codename,
                &self.arch,
                &mut progress,
                &mut rejected,
            );
            progress.ranked();
            let assembled = assemble(
                results,
                rejected,
                self.reference,
                &self.mirror_asn,
                self.server_asn.as_deref(),
            );
            progress.finish(assembled.ranked.len(), assembled.rejected.len());
            assembled
        };
        self.ranked = answer.ranked;
        self.countries = answer.details;
        self.rejected = answer.rejected;
        self.baseline = answer.trusted_baseline;
        // No plan may survive a re-probe: the screen has not shown the new one, and nothing measured
        // before this pass may authorize a write (docs/spec/tui.md, TUI-15).
        self.pending = None;
        Some(self.screen())
    }
}

/// The re-probe's progress, drawn by the TUI's own screen instead of a thread's line: the same sink
/// interface the first probe writes through, so both report the same phases and the same counts
/// (docs/spec/tui.md, TUI-13 and TUI-15).
struct TuiWork<'a> {
    work: &'a mut dyn tui::Reporter,
}

impl Sink for TuiWork<'_> {
    fn rewrite(&mut self, line: &PhaseLine) {
        self.work.rewrite(line);
    }

    fn clear(&mut self) {
        self.work.clear();
    }

    fn settle(&mut self, line: &PhaseLine) {
        self.work.settle(line);
    }
}
/// The process exit for a TUI session.
///
/// A write that landed keeps its exit code even when the terminal broke afterwards: a wrapper reads a
/// non-zero code as "nothing happened, try again", and re-running a write that already landed is the
/// one wrong answer (security audit of PR #162). A terminal failure before anything landed is a failed
/// run, because nothing else reports it.
fn tui_exit(ended: &tui::Ended) -> Result<u8, (u8, String)> {
    if ended.error.is_some() && !ended.landed {
        return Err((
            1,
            String::from("the terminal failed before anything was written"),
        ));
    }
    Ok(ended.exit)
}

/// The warnings a confirmation must show first (docs/spec/tui.md, TUI-8). Each names the mirror it
/// is about; an empty list is the normal case, and an empty list means no extra step.
fn tui_warnings(
    probed: &fresh::Probed,
    mirror_country: Option<&str>,
    run_country: Option<&str>,
) -> Vec<String> {
    let mut out = Vec::new();
    let host = host_of(&probed.url);
    if probed.url.starts_with("http://") {
        out.push(format!(
            "{host} is served over http: a mirror or a network on the path can change what apt downloads"
        ));
    }
    // A fifth of the limit is the margin this warning names: close enough that the next slow week
    // refuses the mirror, far enough that an ordinary lag stays quiet.
    let margin = fresh::MAX_LAG_SECS - fresh::MAX_LAG_SECS / 5;
    if probed.lag_secs > margin {
        out.push(format!(
            "{host} is {}h behind, within {}h of the {}h limit",
            probed.lag_secs / 3600,
            (fresh::MAX_LAG_SECS - margin) / 3600,
            fresh::MAX_LAG_SECS / 3600
        ));
    }
    if let (Some(mirror), Some(run)) = (mirror_country, run_country)
        && !mirror.is_empty()
        && !run.is_empty()
        && !mirror.eq_ignore_ascii_case(run)
    {
        out.push(format!("{host} is in {mirror}, and this run is for {run}"));
    }
    // The escaping boundary: these lines are composed here from a mirror host and a country name, and
    // the dialog only clips. A host that carried a control character would otherwise reach the terminal
    // (decision 0008: every composed line goes through the same function).
    out.into_iter()
        .map(|line| escape::control_free(&line))
        .collect()
}

/// The host a TUI row shows: the URL without its scheme, its path or its trailing slash.
fn host_of(url: &str) -> String {
    url.trim_end_matches('/')
        .split_once("://")
        .map_or(url, |(_, rest)| rest)
        .split('/')
        .next()
        .unwrap_or(url)
        .to_string()
}

/// The recommendation and the facts behind it: host, country, speed, `behind`, `latency` and the
/// signature status (docs/spec/cli.md), in one line so nothing repeats the table, and in the table's own
/// words for the two numbers. The chosen mirror's AS and its match are proof that the tie-break was
/// auditable, not facts a reader acts on when choosing a mirror, so only a `--verbose` run names them
/// (docs/spec/output.md). The signature is the same split: the default line names the column and its cell
/// — `verified yes`, `verified no`, `verified ?` — and the reason a check that did not pass did not
/// pass is `--verbose`'s, added after that cell, because it is the proof and not the decision
/// (docs/spec/output.md).
fn recommendation(
    best: &fresh::Probed,
    country: &str,
    as_cell: Option<&str>,
    verbose: bool,
    ink: Painter,
) -> String {
    let as_fact = if verbose {
        format!(
            ", AS {}",
            escape::control_free(as_cell.unwrap_or("unknown"))
        )
    } else {
        String::new()
    };
    let freshness = if best.lag_secs == 0 {
        "freshest"
    } else {
        "closest"
    };
    // The cell is the default line's whole signature fact and it stays in the verbose line too:
    // `--verbose` adds to the default report instead of replacing any part of it (docs/spec/output.md),
    // so what it adds is the reason a check that did not pass did not pass, after the cell that says
    // it did not. The verbatim replacement `freshest verified` was a defect: it dropped the cell's
    // value and the punctuation that separates the facts.
    let signature = match (verbose, signature_reason(&best.signature)) {
        (true, Some(reason)) => format!(
            "{freshness}, verified {} ({reason})",
            signature_cell(&best.signature)
        ),
        _ => format!("{freshness}, verified {}", signature_cell(&best.signature)),
    };
    format!(
        "  {} — {signature}, {}{as_fact}, {}m behind, {:.1} MB/s, {} ms latency",
        ink.bold(&escape::control_free(&best.url)),
        escape::control_free(country),
        best.lag_secs / 60,
        best.throughput_bps as f64 / 1e6,
        best.latency_ms
    )
}

/// Why a candidate is not in the ranked table (`docs/spec/pipeline.md` step 8), normalized so the section groups
/// mirrors instead of repeating one sentence per host. `--verbose` prints the full reason.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Reject {
    NotFound,
    NoDate,
    NoInRelease,
    TooLarge,
    Unreachable,
    NoSample,
    Crashed,
    Other(String),
    Stale(i64),
}

impl Reject {
    /// The line a reason is grouped under.
    ///
    /// The label is escaped at the boundary that owns it: `Reject::Other` carries a string the
    /// probe composed (`HTTP {code}` today), so this is a mirror-influenced value that reaches the
    /// terminal in both the grouped section and the `--verbose` listing (D93).
    fn label(&self) -> String {
        escape::control_free(&self.raw_label())
    }

    /// The label before escaping, for the one caller that must not escape twice.
    fn raw_label(&self) -> String {
        match self {
            Reject::NotFound => "404".to_string(),
            Reject::NoDate => "no Date header".to_string(),
            Reject::NoInRelease => "no usable InRelease".to_string(),
            Reject::TooLarge => "oversized InRelease".to_string(),
            Reject::Unreachable => "unreachable".to_string(),
            Reject::NoSample => "no speed sample".to_string(),
            Reject::Crashed => "probe crashed".to_string(),
            Reject::Other(why) => why.clone(),
            Reject::Stale(_) => "stale".to_string(),
        }
    }
}

/// One mirror that did not make the table, with its full reason kept for `--verbose`.
struct Rejected {
    host: String,
    kind: Reject,
    why: String,
}

/// The short reason a probe failure is grouped under. The strings are the ones `probe` and `fresh`
/// produce, so a wording change there is a test failure here rather than a silent new group.
fn rejection(error: &probe::ProbeError) -> Reject {
    match error {
        probe::ProbeError::Unreachable(http::HttpError::Status(404, _)) => Reject::NotFound,
        probe::ProbeError::Unreachable(http::HttpError::Status(code, _)) => {
            Reject::Other(format!("HTTP {code}"))
        }
        probe::ProbeError::Unreachable(http::HttpError::TooLarge(..)) => Reject::TooLarge,
        probe::ProbeError::Unreachable(_) => Reject::Unreachable,
        probe::ProbeError::BadSample(_) => Reject::NoSample,
        probe::ProbeError::BadUpdates(why) if why.contains("no 'Date:' header") => Reject::NoDate,
        probe::ProbeError::BadUpdates(_) => Reject::NoInRelease,
    }
}

/// `Rejected — 7` and one line per class of reason, with the count of mirrors that failed that way
/// and the hosts themselves (docs/spec/output.md: the `Rejected` counts grouped by class; step 8: every
/// rejected mirror with the reason it was rejected). The count is the class's own, and it sits
/// between the class and the hosts it counts, so "how many mirrors failed this way" is read instead
/// of counted off a list. Sorted by reason, so two runs that saw the same answers print the same
/// section.
fn rejected_section(rejected: &[Rejected], ink: Painter) -> Vec<String> {
    let mut groups: std::collections::BTreeMap<String, Vec<String>> =
        std::collections::BTreeMap::new();
    for r in rejected {
        let item = match r.kind {
            Reject::Stale(secs) => format!("{} ({} h)", escape::control_free(&r.host), secs / 3600),
            _ => escape::control_free(&r.host),
        };
        groups.entry(r.kind.label()).or_default().push(item);
    }
    let mut out = vec![ink.accent_bold(&format!("Rejected — {}", rejected.len()))];
    for (label, items) in groups {
        out.push(ink.red(&format!(
            "  {label:<17}{count:>3}  {hosts}",
            count = items.len(),
            hosts = items.join(", ")
        )));
    }
    out
}

/// `--verbose` says why for each mirror on its own line, instead of grouping.
fn rejected_detail(rejected: &[Rejected], ink: Painter) -> Vec<String> {
    let mut out = vec![ink.accent_bold(&format!("Rejected — {}", rejected.len()))];
    for r in rejected {
        out.push(ink.red(&format!(
            "  {:<40} {:<17} {}",
            escape::control_free(&r.host),
            r.kind.label(),
            escape::control_free(&r.why)
        )));
    }
    out
}

/// The `Rejected` section, or nothing at all: a run that rejected nobody prints no heading and no
/// `0` count (docs/spec/output.md). `Report::block` skips an empty section, so the caller needs no case.
fn rejected_lines(rejected: &[Rejected], verbose: bool, ink: Painter) -> Vec<String> {
    if rejected.is_empty() {
        return Vec::new();
    }
    if verbose {
        rejected_detail(rejected, ink)
    } else {
        rejected_section(rejected, ink)
    }
}

/// What `--verbose` prints about one mirror beyond the table: country, address, AS holder, both
/// pocket dates and the signature status (docs/spec/cli.md: per-mirror detail).
struct Detail {
    country: String,
    security_date: Option<i64>,
    security_lag: Option<i64>,
    redirected_to: Option<String>,
}

/// One mirror's detail facts, escaped and free of layout: the plain report's `Detail` section and
/// the TUI's detail panel both lay these out, so one value never acquires two shapes in one product
/// (docs/spec/tui.md, TUI-3). The escaping lives here because this is the boundary that owns the
/// string, and the layout lives in the two renderers.
struct DetailFacts {
    /// The mirror's URL, escaped.
    url: String,
    /// The country the mirror list gave it, escaped, or `unknown` when the list named none.
    place: String,
    /// The address the mirror's host resolved to, or `unknown` when no lookup answered.
    ip: String,
    /// `12929 (Telia)`, `12929`, or `unknown`: the AS number and, when it is known, its name.
    as_label: String,
    /// The AS number alone (digits, no `AS` prefix), or `unknown`, escaped.
    as_number: String,
    /// The AS holder name, or `unknown` when the lookup got none, escaped.
    as_name: String,
    /// `<date>, <N>m lag` of the deciding `-updates` `InRelease`.
    updates_text: String,
    /// The `-updates` `InRelease` date, `YYYY-MM-DD HH:MM UTC`.
    updates_date: String,
    /// The `-updates` lag in minutes as `<N>m`.
    updates_behind: String,
    /// `<date>, <N>m lag` of `-security`, informational, or `no InRelease`.
    security_text: String,
    /// The `-security` `InRelease` date, or `None` when the pocket has none.
    security_date: Option<String>,
    /// The `-security` lag as `<N>m`, or `None` when the pocket has none.
    security_behind: Option<String>,
    /// `verified` or `unverified (<reason>)`.
    signature_text: String,
    /// The host this mirror redirected to, escaped, when it is not its own host.
    redirect: Option<String>,
}

fn detail_facts(row: &Row, detail: Option<&Detail>, found: Option<&ResolvedAs>) -> DetailFacts {
    let place = escape::control_free(detail.map_or("unknown", |d| d.country.as_str()));
    let ip = found.map_or_else(|| "unknown".to_string(), |f| f.ip.to_string());
    let asn = match found {
        Some(f) => match &f.name {
            Some(name) => format!("{} ({})", f.asn, escape::control_free(name)),
            None => f.asn.clone(),
        },
        None => "unknown".to_string(),
    };
    let (as_number, as_name) = match found {
        Some(f) => (
            escape::control_free(f.asn.strip_prefix("AS").unwrap_or(&f.asn)),
            f.name
                .as_deref()
                .map_or_else(|| String::from("unknown"), escape::control_free),
        ),
        None => (String::from("unknown"), String::from("unknown")),
    };
    let security_text = match (
        detail.and_then(|d| d.security_date),
        detail.and_then(|d| d.security_lag),
    ) {
        (Some(date), Some(lag)) => format!("{}, {}m lag", utc_stamp(date), lag / 60),
        _ => String::from("no InRelease"),
    };
    let (security_date, security_behind) = match (
        detail.and_then(|d| d.security_date),
        detail.and_then(|d| d.security_lag),
    ) {
        (Some(date), Some(lag)) => (Some(utc_stamp(date)), Some(format!("{}m", lag / 60))),
        _ => (None, None),
    };
    DetailFacts {
        url: escape::control_free(row.url),
        place,
        ip,
        as_label: escape::control_free(&asn),
        as_number,
        as_name,
        updates_text: format!(
            "{}, {}m lag",
            utc_stamp(row.updates_date),
            row.lag_secs / 60
        ),
        updates_date: utc_stamp(row.updates_date),
        updates_behind: format!("{}m", row.lag_secs / 60),
        security_text,
        security_date,
        security_behind,
        signature_text: escape::control_free(&signature_words(row.signature)),
        redirect: detail
            .and_then(|d| d.redirected_to.as_ref())
            .map(|host| escape::control_free(host)),
    }
}

/// The frame's chrome for this run: every header field and the file count, escaped at the one
/// boundary that owns those strings so the renderer only draws them (docs/threat-model.md, A10;
/// docs/spec/tui.md, TUI-3).
fn run_info(
    distro: &distro::Distro,
    lts: bool,
    codename: &str,
    arch: &str,
    country: Option<&str>,
    list_source: &str,
    files: usize,
) -> tui::RunInfo {
    tui::RunInfo {
        list_source: escape::control_free(list_source),
        distro: escape::control_free(&distro.id).to_ascii_uppercase(),
        release: distro
            .version_id
            .as_deref()
            .map_or_else(String::new, escape::control_free),
        lts,
        codename: escape::control_free(codename),
        arch: escape::control_free(arch),
        country: country.map(escape::control_free),
        files: (files > 0).then_some(files),
    }
}

fn detail_section(
    rows: &[Row],
    details: &std::collections::HashMap<String, Detail>,
    resolved: &std::collections::HashMap<String, ResolvedAs>,
    ink: Painter,
) -> Vec<String> {
    let mut out = vec![ink.accent_bold("Detail")];
    for (i, row) in rows.iter().enumerate() {
        let facts = detail_facts(row, details.get(row.url), resolved.get(row.url));
        out.push(format!("  {}  {}", i + 1, facts.url));
        out.push(format!(
            "     country: {} · ip: {} · as: {}",
            facts.place, facts.ip, facts.as_label
        ));
        out.push(format!(
            "     -updates: {} · -security: {}",
            facts.updates_text, facts.security_text
        ));
        out.push(format!("     signature: {}", facts.signature_text));
        if let Some(host) = &facts.redirect {
            out.push(format!("     redirects to {host}"));
        }
    }
    out
}

/// Unix seconds as `2026-11-12 08:29 UTC`: ASCII digits and one shape in every locale
/// (`docs/spec/localization.md`), so a copied date stays a date.
fn utc_stamp(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Howard Hinnant's civil_from_days, the inverse of the parser's days_from_civil.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02} UTC",
        rem / 3600,
        (rem % 3600) / 60
    )
}

/// The `Sources` section: every inspected file, and every stanza and URI a write would rewrite or
/// skip, with the reason (docs/spec/apply.md: report each inspected file and each skipped entry). One
/// line per file and per URI, so the section is a list, not a paragraph. Paths are relative to the
/// apt root named in the title, which keeps the list narrow and unambiguous.
/// The note a failed Team Cymru lookup prints: the resolver answer, escaped.
fn as_lookup_note(text: &str) -> String {
    format!(
        "note: server AS lookup via Team Cymru DNS failed: {}",
        escape::control_free(text)
    )
}

/// The warning a run prints when the reference release cannot be read, escaped at the boundary.
fn reference_warning(text: &str) -> String {
    format!(
        "warning: cannot read the reference release from {REFERENCE}: {}. Using the newest mirror date as the baseline instead, so lag is relative to the best candidate.",
        escape::control_free(text)
    )
}

/// The line a run prints when the apt sources already point at the best mirror, escaped.
fn nothing_to_change_line(url: &str) -> String {
    format!(
        "  nothing to change: the apt sources already point at {}",
        escape::control_free(url)
    )
}

/// The refusal line a `--list` run prints instead of a plan: the refusal names paths on disk, so it
/// is escaped where the line is composed (docs/spec/output.md, OUT-12).
fn refused_write_line(why: &str) -> String {
    format!("  a write would be refused: {}", escape::control_free(why))
}

/// The single line a failed write hands to the result dialog: `ApplyError` quotes a URI and a path
/// the run did not author, so the line is escaped where it is composed (docs/spec/output.md, OUT-12).
fn write_result_line(message: &str) -> String {
    escape::control_free(message)
}

/// The geolocation note, with the source's answer escaped at the boundary that owns the string.
fn geolocation_note(text: &str) -> String {
    format!("note: geolocation: {}", escape::control_free(text))
}

/// The fallback warning: the failures that sent the run to `mirrors.ubuntu.com`, and the list URL.
fn fallback_warning(failures: &[String], url: &str) -> String {
    format!(
        "warning: {}. Using {} instead (its URLs come over plain HTTP, so they are unverified).",
        escape::control_free(&failures.join("; ")),
        escape::control_free(url)
    )
}

/// The last line a failed run prints, escaped so an error that quotes a mirror cannot carry a control byte.
fn error_line(msg: &str) -> String {
    format!("error: {}", escape::control_free(msg))
}

fn sources_section(root: &Path, inventory: &sources::Inventory, ink: Painter) -> Vec<String> {
    let mut out = vec![titled("Sources", &root.display().to_string(), ink)];
    if inventory.files.is_empty() {
        out.push("  no apt source files found".to_string());
    }
    for file in &inventory.files {
        let path = file
            .path
            .strip_prefix(root)
            .map(|p| p.display().to_string())
            .unwrap_or_else(|_| file.path.display().to_string());
        if let Some(issue) = &file.issue {
            out.push(format!(
                "  {:<40}  {:<7}  {}",
                escape::control_free(&path),
                "skip",
                escape::control_free(issue)
            ));
            continue;
        }
        if file.entries.is_empty() {
            out.push(format!(
                "  {:<40}  no active entries",
                escape::control_free(&path)
            ));
            continue;
        }
        for entry in &file.entries {
            if entry.uris.is_empty() {
                out.push(format!(
                    "  {:<40}  {:<7}  line {}  {}",
                    escape::control_free(&path),
                    "skip",
                    entry.line,
                    escape::control_free(entry.issue.as_deref().unwrap_or("no URI"))
                ));
                continue;
            }
            for (i, uri) in entry.uris.iter().enumerate() {
                let host = mirror_host_port(uri).map_or_else(|| uri.clone(), |(host, _)| host);
                if entry.rewritable.get(i).copied().unwrap_or(false) {
                    out.push(format!(
                        "  {:<40}  {:<7}  line {}  {}",
                        escape::control_free(&path),
                        "rewrite",
                        entry.line,
                        escape::control_free(&host)
                    ));
                } else {
                    out.push(format!(
                        "  {:<40}  {:<7}  line {}  {} — {}",
                        escape::control_free(&path),
                        "skip",
                        entry.line,
                        escape::control_free(&host),
                        escape::control_free(&skip_reason(entry))
                    ));
                }
            }
        }
    }
    out
}

/// Why the write leaves an entry alone, in the shortest true form. A `-security` stanza says so in
/// its own words, because the inventory's third-party wording would call an official Ubuntu host a
/// stranger (docs/spec/apply.md: a security suite is never rewritten).
fn skip_reason(entry: &sources::Entry) -> String {
    let security = entry.suites.iter().any(|s| s.ends_with("-security"));
    let other = entry.suites.iter().any(|s| !s.ends_with("-security"));
    if security && !other {
        return "security suite is never rewritten".to_string();
    }
    entry
        .issue
        .clone()
        .unwrap_or_else(|| "not an official Ubuntu archive mirror host".to_string())
}

/// One line of the planned diff, escaped where it is built: the bytes of a new file and the URIs of a
/// rewrite both carry text this run did not author.
fn added_line(text: &str, ink: Painter) -> String {
    ink.green(&format!("    + {}", escape::control_free(text)))
}

fn removed_line(text: &str, ink: Painter) -> String {
    ink.red(&format!("    - {}", escape::control_free(text)))
}

/// The target name on a planned-change row, escaped where the row is composed so every row that
/// names a target reads the same escaped name (docs/spec/output.md, OUT-12).
fn planned_target_name(relative: &str) -> String {
    escape::control_free(relative)
}

/// The change a write would make, per target: the old URI and the new one. URI pairs rather than
/// file lines, because the one thing that changes is the URI, and a long `sources.list` diff buries
/// it (docs/spec/apply.md: the old URI and the new one, the files it will change).
fn plan_changes(
    root: &Path,
    inventory: &sources::Inventory,
    plan: &plan::Plan,
    ink: Painter,
) -> Vec<String> {
    let mut out = Vec::new();
    for write in plan.writes() {
        let relative = planned_target_name(&write.target.relative().display().to_string());
        if write.effect == plan::Effect::Create {
            out.push(format!("  {relative}  (new file, mode 0600)"));
            for line in String::from_utf8_lossy(&write.new_bytes).lines() {
                out.push(added_line(line, ink));
            }
            continue;
        }
        let path = root.join(write.target.relative());
        let mut shown = false;
        if let Some(file) = inventory.files.iter().find(|file| file.path == path) {
            for entry in &file.entries {
                for (uri, rewritable) in entry.uris.iter().zip(&entry.rewritable) {
                    if *rewritable {
                        out.push(format!("  {relative}:{}", entry.line));
                        out.push(removed_line(uri, ink));
                        match plan.authority() {
                            plan::Authority::Mirror {
                                uri, alternatives, ..
                            } => {
                                // The comments the write puts above this changed line, in the order
                                // the plan carries them, so the printed plan reads like the file
                                // (docs/spec/apply.md, APPLY-7).
                                for alternative in alternatives {
                                    out.push(added_line(
                                        &format!("# alternative: {alternative}"),
                                        ink,
                                    ));
                                }
                                out.push(added_line(uri, ink));
                            }
                            // A restore plan carries bytes and no mirror URI: `run_restore` prints
                            // its own block, and a restore never reaches this diff.
                            plan::Authority::Restore { .. } => {}
                        }
                        shown = true;
                    }
                }
            }
        }
        // A planned write always comes from a rewritable URI; this keeps the section honest about
        // the file even if a later change ever plans a different kind of write.
        if !shown {
            out.push(format!("  {relative}  rewritten"));
        }
    }
    out
}

/// The body of the `Planned change` section for a plan that will be written: the URI pairs and the
/// backup directory the write creates. `backup` is `None` for a `--list` run, which creates no backup
/// directory. What the write leaves alone is not here: `Sources` already reported every skip, and the
/// confirmation repeats none of them (docs/spec/cli.md). Alternatives print when the plan carries
/// any, which only a TUI confirmation does: a non-interactive run plans with none (ADR-0006).
fn planned_change_lines(
    root: &Path,
    inventory: &sources::Inventory,
    plan: &plan::Plan,
    backup: Option<&manifest::BackupId>,
    ink: Painter,
) -> Vec<String> {
    let mut out = plan_changes(root, inventory, plan, ink);
    if let Some(id) = backup {
        out.push(format!(
            "  backup: {}/{} (every replaced file is copied there, mode 0700, before the first write)",
            apply::BACKUP_ROOT,
            id.as_str()
        ));
    }
    out
}

fn run() -> Result<u8, (u8, String)> {
    let args = parse_args().map_err(|e| (2, e))?;
    // docs/spec/output.md: colour is decided once, at startup, from the three inputs that all have to
    // agree. Nothing below re-reads a terminal or an environment variable, so a report cannot be
    // half painted.
    let ink = Painter::new(
        colour_enabled(
            io::stdout().is_terminal(),
            args.no_color,
            no_color_from_env(),
        ),
        accent_from_env(),
    );
    // The uid decides whether this run may write (docs/spec/cli.md). `require_root` is the writer's own
    // check, so the decision and the writer can never disagree about what root is.
    // `--list` prints the table and the planned change and never writes (CLI-8); the TUI draws the
    // ranked table instead, so asking for both would silently drop one.
    if args.tui && args.list {
        return Err((
            2,
            String::from(
                "--tui and --list cannot be combined: --list prints the planned change and the TUI",
            ) + " draws the ranked table instead",
        ));
    }
    // A run that pre-answered the TUI's own question is refused before the terminal opens. `--restore` is
    // refused earlier and with its own sentence (CLI-24), so this covers `--yes` alone (CLI-23).
    if args.tui && args.yes {
        return Err((
            2,
            String::from(
                "--tui and --yes cannot be combined: the TUI asks for its own confirmation",
            ),
        ));
    }
    // `--tui` draws on standard output, so it needs one that is a terminal: a piped or CI run keeps
    // the plain report and its exit codes instead of a blank screen (docs/spec/cli.md CLI-7).
    if args.tui && !io::stdout().is_terminal() {
        return Err((
            2,
            String::from(
                "--tui needs a terminal on standard output; run it without --tui to print the report",
            ),
        ));
    }
    let root = apply::require_root().is_ok();
    let mode = decide(args.restore, args.list, root, args.yes);
    // `--restore` replaces the source of the rewrite: the newest backup instead of the mirror
    // pipeline. It reaches no distribution, no geolocation and no network, so it branches here,
    // before anything the mirror run would do (docs/spec/cli.md).
    if let Mode::Restore { confirm } = mode {
        return run_restore(&args, ink, root, confirm);
    }
    let (d, source) = distro::detect().map_err(|e| (1, e))?;
    if !d.is_ubuntu_family() {
        return Err((
            4,
            format!(
                "unsupported distribution (ID='{}', ID_LIKE='{}' in {source}). apt-scout supports Ubuntu and derivatives: ID or ID_LIKE must contain 'ubuntu'.",
                d.id,
                d.id_like.join(" ")
            ),
        ));
    }
    let codename = d.codename.clone().ok_or_else(|| {
        (1, format!("{source} contains neither UBUNTU_CODENAME nor VERSION_CODENAME, so the Ubuntu release cannot be determined. Check that the distribution's os-release file is intact; report this error with its ID and codename fields at https://github.com/tdslot/apt-scout/issues."))
    })?;
    let arch = architecture()?;
    validate_preflight(&args, &arch)?;
    let net = net();
    // Geolocation is optional (SPEC.md, Resilience): failures are reported and the run continues.
    let mut geo = geo::Geo::default();
    if !args.no_geo {
        let (found, notes) = geo::detect(&net);
        for n in &notes {
            eprintln!("{}", geolocation_note(n));
        }
        geo = found;
        if let (None, Some(ip)) = (&geo.asn, geo.ip.as_deref().and_then(|i| i.parse().ok())) {
            match cymru::lookup(ip) {
                Ok(asn) => geo.asn = Some(asn),
                Err(e) => eprintln!("{}", as_lookup_note(&e.to_string())),
            }
        }
    }
    // `--any` needs no country at all: the country is display-only there, so a failed detection is
    // not a reason to stop (`docs/spec/pipeline.md` step 2 and step 4).
    let country = match (args.country.clone().or(geo.country.clone()), args.any) {
        (Some(found), _) => Some(found),
        (None, true) => None,
        (None, false) => {
            return Err((
                2,
                "cannot tell which country you are in (every geolocation source failed or was skipped). Pass it with --country <CC>, for example --country LT.".to_string(),
            ));
        }
    };
    // Where the country in the header came from, and whether it constrains anything. `--any` says so
    // in the header itself, because a run that ignores the country must not look narrowed to it.
    let country_origin = origin_label(args.any, country.is_some(), args.country.is_some());

    let country_name = match &country {
        Some(cc) => Some(countries::launchpad_name(cc).ok_or_else(|| {
            (
                2,
                format!("unknown country code '{cc}'; Launchpad lists mirrors in 82 countries, for example LT, NO, DE, GB, US"),
            )
        })?),
        None => None,
    };
    // What the header prints, and the name a widened run's note repeats.
    let country_label = country_name.unwrap_or("any");

    // docs/spec/output.md: progress is for a person watching the run work, so the sink is inert unless
    // standard error is a terminal. The clock starts here, before the list loads, so the summary
    // spans the four phases it names.
    // A --tui run draws the work instead of rewriting one line: the same animation drives both,
    // so the sink is the only thing that changes (docs/spec/tui.md, TUI-13).
    let palette = tui::Palette::new(tui::Depth::for_term(
        std::env::var_os("COLORTERM")
            .as_deref()
            .and_then(std::ffi::OsStr::to_str),
        std::env::var_os("TERM")
            .as_deref()
            .and_then(std::ffi::OsStr::to_str),
        !args.no_color && !no_color_from_env(),
    ));
    let sink: Box<dyn Sink + Send> = if args.tui {
        match tui::Live::start(palette) {
            Ok(live) => Box::new(live),
            Err(error) => return Err((1, format!("cannot draw the run: {error}"))),
        }
    } else {
        Box::new(StderrSink::new(ink))
    };
    // A drawn screen gets its changes as they happen: no timer, so nothing moves while nothing
    // changes (DESIGN.md, motion rule; docs/spec/tui.md, TUI-13).
    // The animation thread runs for a drawn screen too: it is what turns the spinner while the run
    // works, and `finish` joins it so the frame stops the moment the ranking exists (TUI-13).
    let mut progress = Progress::new(sink, args.tui || io::stderr().is_terminal());
    let LoadedCandidates {
        found,
        source: list_source,
        roots: list_roots,
        rest,
    } = load_with_progress(
        &net,
        country.as_deref().map(|cc| Country {
            cc,
            name: country_name.unwrap_or(""),
        }),
        !args.any,
        args.https_only,
        &mut progress,
    )?;
    // Different list sources can name the same mirror twice (with and without a trailing slash).
    let mut seen = std::collections::HashSet::new();
    let mut kept = found;
    kept.retain(|m| seen.insert(candidate_key(&m.url)));
    // A narrowed set keeps list order and takes the first 30; a set that is not narrowed to one
    // country is capped by Launchpad's declared link speed, then URL, because the page names about
    // 560 mirrors and probing them all is not a burst any run makes (`docs/spec/pipeline.md` step 4).
    let cands = if args.any {
        global_selection(&kept, MAX_CANDIDATES)
    } else {
        kept.truncate(MAX_CANDIDATES);
        kept
    };
    // What this pass probes, so the one widening can never probe a mirror twice.
    let probed_keys: std::collections::HashSet<String> =
        cands.iter().map(|m| candidate_key(&m.url)).collect();

    // The places the loaded list says an Ubuntu archive lives. Eligibility is host **and** path from
    // every country's Launchpad entry, so a mirror this tool wrote survives `--country`; `--https-only`
    // never narrows it, and every entry passed `validate_url` before it entered (SPEC: Apply).
    let mut roots = vec![sources::MirrorRoot {
        host: "archive.ubuntu.com".to_string(),
        path: "/".to_string(),
    }];
    if d.id == "pop" {
        roots.push(sources::MirrorRoot {
            host: "apt.pop-os.org".to_string(),
            path: "/".to_string(),
        });
    }
    roots.extend(list_roots);
    roots.sort_unstable_by(|a, b| a.host.cmp(&b.host).then_with(|| a.path.cmp(&b.path)));
    roots.dedup_by(|a, b| a.host.eq_ignore_ascii_case(&b.host) && a.path == b.path);
    let apt_sources =
        sources::inventory(std::path::Path::new(apply::APT_DIR), &roots, d.id == "pop");
    let distro_label = match d.version_id.as_deref() {
        Some(v) => format!("Ubuntu {v} ({codename})"),
        None => format!("Ubuntu ({codename})"),
    };
    let mut report = Report::default();
    report.line(header_identity(
        env!("CARGO_PKG_VERSION"),
        &distro_label,
        country_label,
        country_origin,
        ink,
    ));
    report.block(sources_section(
        Path::new(apply::APT_DIR),
        &apt_sources,
        ink,
    ));
    if !apt_sources.has_rewritable_uri() {
        for line in no_eligible_report(mode, list_source) {
            report.line(line);
        }
        // No phase after the list load ran, so there is no summary to print: the line is erased and the
        // animation joined, so the report that follows starts on its own line and nothing can draw
        // over it (docs/spec/output.md).
        progress.stop();
        report.print();
        return no_eligible_uri(mode, &args, list_source);
    }

    progress.reference();
    let reference = match probe::fetch_reference(&net, REFERENCE, &codename) {
        Ok(r) => Some(r),
        Err(probe::ReferenceError::NotFound(url)) => {
            progress.clear();
            return Err((
                4,
                format!(
                    "{url} answered 404: {codename} is no longer on archive.ubuntu.com (older releases move to old-releases.ubuntu.com, which has no mirrors to choose from). Nothing to do for this release."
                ),
            ));
        }
        Err(e) => {
            // A warning keeps its own line: the live progress line is erased first, so the two never
            // share one (docs/spec/output.md).
            progress.clear();
            eprintln!("{}", reference_warning(&e.to_string()));
            None
        }
    };
    let mut rejected: Vec<Rejected> = Vec::new();
    let mut results = probe_candidates(&cands, &codename, &arch, &mut progress, &mut rejected);

    // `docs/spec/pipeline.md` step 4: one extra pass, and only from an empty set. `--any` already made the set every
    // country, so an empty one means nothing usable anywhere. Everything below ranks one union and
    // never learns that a widening happened, except the `note:` line the header block carries.
    let widening = if args.any {
        Widening::NotAsked
    } else {
        widen_if_empty(
            &mut results,
            rest.as_deref(),
            &probed_keys,
            country_label,
            reference.as_ref(),
            MAX_CANDIDATES,
            &mut |batch| probe_candidates(batch, &codename, &arch, &mut progress, &mut rejected),
        )
    };

    // Read-only ranking baseline (`docs/spec/pipeline.md` step 8): the canonical archive; when it was unreachable, the
    // newest candidate date, verified or not, because ranking must work without `gpgv`. Read over the
    // union, so a widened mirror is not called stale against pass 1's newest date.
    // AS of each candidate (`docs/spec/pipeline.md` step 5): informational, never a reason to
    // fail; skipped with --no-geo.
    // A failed lookup is kept as the reason the table has no AS column, instead of a silent `unknown`.
    let server_asn = geo.asn.clone();
    let (mirror_asn, as_error): (
        std::collections::HashMap<String, ResolvedAs>,
        Option<String>,
    ) = if args.no_geo {
        (
            Default::default(),
            Some("--no-geo skips every AS lookup".to_string()),
        )
    } else if server_asn.is_none() {
        (
            Default::default(),
            Some("the server's AS is unknown, so no mirror can match it".to_string()),
        )
    } else {
        // The AS lookup is not one of the four phases docs/spec/output.md names, and it may print a note of
        // its own; the live line goes first so a note keeps its own line.
        progress.clear();
        resolve_mirror_asns(
            &results
                .iter()
                .map(|(m, _)| m.url.clone())
                .collect::<Vec<_>>(),
            args.verbose,
        )
    };
    // What a TUI run's `r` probes again: this run's own candidate set, in the order it probed them,
    // with whatever the one widening added, and nothing else (docs/spec/tui.md, TUI-15).
    let reprobe_set: Vec<mirrors::Mirror> = if args.tui {
        results.iter().map(|(mirror, _)| mirror.clone()).collect()
    } else {
        Vec::new()
    };
    progress.ranked();
    let Assembled {
        ranked,
        details,
        rejected,
        trusted_baseline,
    } = assemble(
        results,
        rejected,
        reference.as_ref(),
        &mirror_asn,
        server_asn.as_deref(),
    );
    let rows = table_rows(
        &ranked,
        &details,
        &mirror_asn,
        server_asn.as_deref(),
        args.top,
        args.verbose,
    );
    // `--tui`: the same ranked rows, drawn instead of printed. The entries are a copy of
    // what ranking produced, so nothing in the TUI decides anything, and the run writes nothing
    // (docs/spec/tui.md, TUI-1 and TUI-2 land first; the confirmation is TUI-10).
    // A ranking with no row is not a screen: the plain run fails with `no fresh mirror` (exit 1),
    // so the TUI does not open on an empty table and claim success.
    // One platform source for both paths: the writer's create rules depend on it, so the TUI must
    // not detect it again (docs/threat-model.md, A10).
    let platform = if d.id == "pop" {
        plan::Platform::PopOs
    } else {
        plan::Platform::Ubuntu
    };
    if args.tui && !rows.is_empty() {
        let entries: Vec<tui::Entry> = rows
            .iter()
            .enumerate()
            .map(|(index, row)| tui_entry(index, row, details.get(row.url)))
            .collect();
        // The panel reads the same facts the plain report's `Detail` section prints, built from
        // the same probe results.
        let facts: Vec<DetailFacts> = rows
            .iter()
            .map(|row| detail_facts(row, details.get(row.url), mirror_asn.get(as_key(row.url))))
            .collect();
        // The refused mirrors join the table after the ranked ones: TUI-4 shows them dimmed
        // with the reason, and they are not checkable.
        let refused = tui_rejected(&rejected);
        progress.finish(ranked.len(), rejected.len());
        // Finish joins the animation thread (Ticker::stop), so the only reference left to the sink is
        // this one: dropping it here runs the sink's own cleanup before the table opens its session,
        // which is what keeps the two from stacking (docs/spec/tui.md, TUI-13).
        drop(progress);
        let model = tui::Model {
            entries: &entries,
            facts: &facts,
            rejected: &refused,
            root,
        };
        let info = run_info(
            &d,
            d.is_lts(),
            &codename,
            &arch,
            country.as_deref(),
            list_source,
            apt_sources.rewritable_files(),
        );
        // The driver owns what a re-probe replaces — the ranking, the facts, the refusals and the
        // write baseline — and remembers the candidate set it probes again (TUI-15).
        let mut driver = TuiDriver {
            root,
            sudo: sudo_command(&args),
            ranked,
            apt_dir: Path::new(apply::APT_DIR),
            inventory: &apt_sources,
            roots: &roots,
            platform,
            countries: details,
            rejected,
            run_country: Some(country_label),
            baseline: trusted_baseline,
            pending: None,
            reference: reference.as_ref(),
            candidates: reprobe_set,
            codename: codename.clone(),
            arch: arch.clone(),
            mirror_asn,
            server_asn,
            top: args.top,
            verbose: args.verbose,
        };
        // The TUI returns the exit code its last screen carried: 0 after a write or a plain result,
        // 3 for a non-root confirmation, the plain run's own code for a refused plan.
        // The same switch the plain report obeys: the flag or the environment (docs/spec/tui.md,
        // TUI-12), so a terminal setup that asked for no colour gets none from either face.
        let palette = tui::Palette::new(tui::Depth::for_term(
            std::env::var_os("COLORTERM")
                .as_deref()
                .and_then(std::ffi::OsStr::to_str),
            std::env::var_os("TERM")
                .as_deref()
                .and_then(std::ffi::OsStr::to_str),
            !args.no_color && !no_color_from_env(),
        ));
        let ended = tui::run(&model, &info, &mut driver, palette);
        if let Some(error) = &ended.error {
            write_terminal_failure(error, &mut io::stderr().lock());
        }
        let code = tui_exit(&ended);
        let root = tui::Driver::root(&driver);
        if should_refresh(
            root,
            ended.landed,
            ended.result_shown,
            ended.result_exited,
            ended.restored,
        ) {
            report_refresh(&run_refresh());
        } else if let Some(line) = refresh_skipped_line(
            root,
            ended.landed,
            ended.result_shown,
            ended.result_exited,
            ended.restored,
            ended.error.as_ref().map(|e| e.to_string()).as_deref(),
        ) {
            report_refresh(&Refresh::Skipped(line));
        }
        return code;
    }
    report.block({
        let mut header = vec![header_context(
            server_asn.as_deref(),
            list_source,
            reference.as_ref(),
            args.verbose,
        )];
        // docs/spec/output.md: the reason a run widened is one line directly under the header and before
        // the table. It belongs to this block, not the ranked one, so the no-fresh-mirror return
        // prints it too.
        header.extend(set_note(
            &widening,
            args.any,
            rest.is_none(),
            country_label,
            country.as_deref().unwrap_or("unknown"),
            list_source,
        ));
        header
    });
    let mut ranked_lines = vec![ranked_title(rows.len(), ranked.len(), rejected.len(), ink)];
    ranked_lines.extend(ranked_rows(&rows, ink));
    // A `--verbose` run with no AS data says why under the table, once, instead of printing a column
    // of `unknown` that implies the lookup happened (`docs/spec/pipeline.md` step 9). The default table has no such
    // column, so it has no gap to explain.
    ranked_lines.extend(as_note(&rows, as_error.as_deref(), args.verbose));
    report.block(ranked_lines);
    // docs/spec/output.md: the status line ends with the ranking it was counting, and becomes the one line
    // that stays. Everything below only assembles what the report will say, so a failure there cannot
    // glue its message onto a live line.
    progress.finish(ranked.len(), rejected.len());
    if args.verbose && !rows.is_empty() {
        report.block(detail_section(&rows, &details, &mirror_asn, ink));
    }
    let Some(best) = ranked.first() else {
        report.block(rejected_lines(&rejected, args.verbose, ink));
        report.print();
        return Err(no_fresh_mirror());
    };
    // The AS cell is only asked for in a `--verbose` run: the default recommendation names no AS, so
    // the map lookup that would fill it in is not even made (docs/spec/output.md).
    let best_cell = args
        .verbose
        .then(|| as_cell(&mirror_asn, server_asn.as_deref(), &best.url))
        .flatten();
    // The mirror's own country, not the run's: only the mirror's is a fact about the mirror
    // (`docs/spec/cli.md`), and the two differ once a run is not narrowed to one country.
    let best_country = recommendation_country(&details, &best.url);
    report.block(vec![
        ink.accent_bold("Recommendation"),
        recommendation(best, best_country, best_cell.as_deref(), args.verbose, ink),
    ]);

    // The backup id is fixed before the plan is printed so the report can name the directory the
    // write will create; the writer is then handed the same instant.
    let write_timing = match mode {
        Mode::Write { .. } => {
            let now = now_secs()?;
            let id = manifest::BackupId::from_secs(now).map_err(|e| {
                (
                    1,
                    format!(
                        "cannot name the backup directory for {now}: {e}. Nothing was written."
                    ),
                )
            })?;
            Some((now, id))
        }
        _ => None,
    };
    let mut pending: Option<plan::Plan> = None;
    if mode != Mode::Recommend {
        let mut planned = vec![titled(
            "Planned change",
            if mode == Mode::List {
                "nothing is written with --list"
            } else {
                "written only after the confirmation"
            },
            ink,
        )];
        match build_plan(
            Path::new(apply::APT_DIR),
            &apt_sources,
            &roots,
            best,
            &[],
            platform,
        ) {
            Ok(wanted) => match wanted {
                Some(plan) => {
                    planned.extend(planned_change_lines(
                        Path::new(apply::APT_DIR),
                        &apt_sources,
                        &plan,
                        write_timing.as_ref().map(|(_, id)| id),
                        ink,
                    ));
                    pending = Some(plan);
                }
                None => planned.push(nothing_to_change_line(&best.url)),
            },
            // A refused plan names the entries it refused, so there is nothing left to list; a
            // `--list` run reports it and still exits 0 (docs/spec/cli.md table).
            Err((code, why)) => match mode {
                Mode::List => planned.push(refused_write_line(&why)),
                _ => return Err((code, why)),
            },
        }
        report.block(planned);
    }
    report.block(rejected_lines(&rejected, args.verbose, ink));
    report.print();

    match mode {
        // `--list` prints the change a write would make and never writes, whatever the uid.
        Mode::List => Ok(0),
        // A run that may not write prints the one line that repeats it under `sudo`, and exits 3.
        Mode::Recommend => {
            println!(
                "\nNot root: nothing was written. Run:\n  {}",
                sudo_command(&args)
            );
            Ok(3)
        }
        Mode::Write { confirm } => {
            let Some(plan) = pending else {
                // Re-running a run whose write already happened is success, not a failure.
                return Ok(0);
            };
            let Some((now, _)) = write_timing else {
                return Err((
                    1,
                    "the write has no backup directory name, so nothing was written. This is a bug in apt-scout; re-run it."
                        .to_string(),
                ));
            };
            if confirm {
                confirm_write(
                    &mut io::stdin().lock(),
                    &format!("\n{} ", ink.bold("Apply this change? [y/N]")),
                )?;
            }
            let outcome = apply::apply(&plan, trusted_baseline.as_ref(), now)
                .map_err(|e| (e.exit_code(), e.to_string()))?;
            println!(
                "\nbackup: {}/{}",
                apply::BACKUP_ROOT,
                outcome.backup_id.as_str()
            );
            for line in outcome.touched.iter().map(touched_line) {
                println!("{line}");
            }
            match plan.authority() {
                plan::Authority::Mirror { uri, .. } => {
                    println!(
                        "{}",
                        write_closing_block(&outcome.touched, uri, next_step_hint())
                    )
                }
                // A restore plan has no mirror URI: `run_restore` prints its own block and never
                // reaches this match with a restore plan.
                plan::Authority::Restore { .. } => {}
            }
            Ok(0)
        }
        // `--restore` returned before the mirror pipeline started; it can never reach this match.
        Mode::Restore { .. } => Err((
            1,
            "a restore does not build a mirror report, so this is a bug in apt-scout; nothing was written."
                .to_string(),
        )),
    }
}

/// The restore mode, from the parsed flags and the uid: the one line for a non-root run, then — as
/// root — re-derive the newest backup, confirm once unless `--yes`, write exactly that plan and
/// report.
///
/// One derivation, one plan value: `restore::build` is called here and nowhere else on this path, so
/// the plan the confirmation prints is the plan `restore::run` writes, and the block afterwards names
/// the backup that was actually put back even if the backup root changed while the person was
/// deciding. The prompt is a safety rail, not a control: the guarantee is the re-derivation this plan
/// carries and the writer's own validation of it.
fn run_restore(args: &Args, ink: Painter, root: bool, ask: bool) -> Result<u8, (u8, String)> {
    if !root {
        // docs/spec/cli.md: a non-root restore prints the one line and exits 3 before the backup is
        // opened. Nothing below this point has read a byte of it.
        println!("{}", sudo_command(args));
        return Ok(3);
    }
    let backup_root = Path::new(apply::BACKUP_ROOT);
    let apt_root = Path::new(apply::APT_DIR);
    // The id this restore creates is fixed before the confirmation, so the prompt and the write
    // name the same directory, exactly as the mirror path names its own backup.
    let now = now_secs()?;
    let plan = restore::build(backup_root, apt_root).map_err(|e| (e.exit_code(), e.to_string()))?;
    let plan::Authority::Restore { backup } = plan.authority() else {
        return Err((
            1,
            "the restore plan is authorized by no backup, so nothing was written. This is a bug in apt-scout; re-run it."
                .to_string(),
        ));
    };
    let created = manifest::BackupId::from_secs(now).map_err(|e| {
        (
            1,
            format!("cannot name the backup directory for {now}: {e}. Nothing was written."),
        )
    })?;
    if ask {
        for line in restore_confirm_lines(backup, &plan, &created) {
            println!("{line}");
        }
        match confirm(
            &mut io::stdin().lock(),
            &format!("\n{} ", ink.bold("Restore this backup? [y/N]")),
        )? {
            Answer::Yes => {}
            // A no is the user's decision, not a failure: the run prints the one sentence that
            // says the backup is still the newest one and exits 0. The write path refuses a no
            // instead, because there the write is the whole point of the run.
            Answer::No => {
                println!("Nothing was written: the backup is still the newest one.");
                return Ok(0);
            }
        }
    }
    // The plan the confirmation prints is the plan the writer is handed: nothing re-derives it
    // between the answer and the write, so a backup that appears or vanishes while the person is
    // deciding cannot change what is written.
    let outcome = restore::run(&plan, now).map_err(|e| (e.exit_code(), e.to_string()))?;
    restore_report(ink, backup, &plan, &outcome, args.verbose).print();
    Ok(0)
}

/// The whole block a finished restore prints: the `Restore` heading, then the lines that name the
/// backup. Assembled here rather than at the call site so the one accent site a run's own report
/// never reaches can be painted by a test, in the form docs/spec/output.md gives it. `restored` is read
/// from the plan that was written, so the block names the backup that was actually put back.
fn restore_report(
    ink: Painter,
    restored: &manifest::BackupId,
    plan: &plan::Plan,
    outcome: &apply::Outcome,
    verbose: bool,
) -> Report {
    let mut report = Report::default();
    report.line(ink.accent_bold("Restore"));
    report.block(restore_lines(restored, plan, outcome, verbose));
    report
}

/// What the confirmation names before a restore writes anything: the backup it reads, the files it
/// writes or removes, and the backup it creates for what it replaces.
fn restore_confirm_lines(
    restored: &manifest::BackupId,
    plan: &plan::Plan,
    created: &manifest::BackupId,
) -> Vec<String> {
    let mut lines = vec![format!("Restore backup {}", restored.as_str())];
    for write in plan.writes() {
        let path = format!("{}/{}", apply::APT_DIR, write.target.relative().display());
        // A restore plan carries no creation: `Plan::for_restore` sets no platform, so `validate`
        // refuses one, and a write it does carry is a replacement or a removal.
        let verb = if matches!(write.effect, plan::Effect::Remove) {
            "remove"
        } else {
            "write"
        };
        lines.push(format!("  {verb} {path}"));
    }
    lines.push(format!(
        "  copies: {}/{}",
        apply::BACKUP_ROOT,
        created.as_str()
    ));
    lines
}

/// The one block a finished restore prints: the backup it put back, the files it wrote and removed,
/// and where it copied what it replaced. `--verbose` adds the digest, mode and owner the writer
/// already holds for each target, and nothing here is a mirror report's heading or a second style.
fn restore_lines(
    restored: &manifest::BackupId,
    plan: &plan::Plan,
    outcome: &apply::Outcome,
    verbose: bool,
) -> Vec<String> {
    let mut lines = vec![format!("  backup: {}", restored.as_str())];
    for touched in &outcome.touched {
        let path = format!("{}/{}", apply::APT_DIR, touched.target.relative().display());
        // As in the confirmation: a restore removes a file it is undoing the creation of, and
        // writes every other one. A creation is not in a restore plan at all.
        let verb = if matches!(touched.effect, plan::Effect::Remove) {
            "removed"
        } else {
            "wrote"
        };
        lines.push(format!("  {verb} {path}"));
        if !verbose {
            continue;
        }
        // The detail is the plan's, because the same write set is what the writer was handed; a
        // target the writer changed that the plan does not name cannot happen (the plan is the
        // write set) and prints only the line above.
        let Some(write) = plan.writes().iter().find(|w| w.target == touched.target) else {
            continue;
        };
        // `validate` refuses a replacement or a removal without the state it replaces, so the mode
        // and owner printed here are the record's own and no fallback is invented for them.
        let Some(original) = &write.original else {
            continue;
        };
        if !matches!(touched.effect, plan::Effect::Remove) {
            lines.push(format!(
                "    now sha256:{} mode {:04o} owner {}:{}",
                digest::hex(&write.digest),
                original.mode,
                original.uid,
                original.gid,
            ));
        }
        lines.push(format!(
            "    was sha256:{} mode {:04o} owner {}:{}",
            digest::hex(&digest::sha256(&original.bytes)),
            original.mode,
            original.uid,
            original.gid,
        ));
    }
    lines.push(format!(
        "  copies: {}/{}",
        apply::BACKUP_ROOT,
        outcome.backup_id.as_str()
    ));
    lines
}

/// `dpkg --print-architecture`; only amd64 and i386 have mirror choice (docs/spec/platform.md). The path is
/// fixed rather than resolved through `PATH`, because this run reaches the write and SPEC.md's
/// Privilege boundary forbids a write-path command resolved from the environment.
const DPKG: &str = "/usr/bin/dpkg";

/// The command that asks `dpkg` for the architecture.
///
/// It is built the way the verifier builds `gpgv`: the environment is cleared and no stdin is
/// inherited, so a variable set before `sudo` cannot load an object into a process the run starts
/// as root (docs/threat-model.md A2 and the environment row, `ROADMAP.md` D87).
fn cleared_command(program: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
    let mut command = std::process::Command::new(program);
    command.env_clear().stdin(std::process::Stdio::null());
    command
}

fn dpkg_command() -> std::process::Command {
    let mut command = cleared_command(DPKG);
    command.arg("--print-architecture");
    command
}

fn architecture() -> Result<String, (u8, String)> {
    let out = dpkg_command()
        .output()
        .map_err(|e| (1, format!("cannot run '{DPKG} --print-architecture' to find the CPU architecture: {e}. Is dpkg installed?")))?;
    if !out.status.success() {
        let said = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let why = if said.is_empty() {
            out.status.to_string()
        } else {
            format!("{}: {said}", out.status)
        };
        return Err((
            1,
            format!(
                "cannot read the CPU architecture: '{DPKG} --print-architecture' failed with {why}. Is dpkg installed and working?"
            ),
        ));
    }
    let arch = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if arch.is_empty() {
        return Err((
            1,
            format!(
                "cannot read the CPU architecture: '{DPKG} --print-architecture' printed nothing. Is dpkg installed and working?"
            ),
        ));
    }
    match arch.as_str() {
        "amd64" | "i386" => Ok(arch),
        other => Err((
            4,
            format!(
                "architecture '{other}' uses ports.ubuntu.com, which has no mirrors to choose from; apt-scout supports amd64 and i386 only."
            ),
        )),
    }
}

/// The lines the TUI's root Result screen carries after a landed write (docs/spec/tui.md, TUI-7
/// step 3): the backup path, the per-file lines, the `changed …` sentence, the undo line and the
/// refresh note, and no `sudo apt update` anywhere. Pure, so the wording is testable without a root
/// write.
fn written_result_lines(
    backup_id: &manifest::BackupId,
    touched: &[apply::Touched],
    uri: Option<&str>,
) -> Vec<String> {
    let mut lines = vec![format!(
        "backup: {}/{}",
        apply::BACKUP_ROOT,
        backup_id.as_str()
    )];
    lines.extend(touched.iter().map(touched_line));
    if let Some(uri) = uri {
        lines.push(changed_line(touched, uri));
        lines.push(String::from(TUI_UNDO_LINE));
        lines.push(String::from(TUI_NEXT_STEP));
    }
    lines
}

/// The post-write refresh of the package lists (docs/spec/apply.md, APPLY-15; docs/spec/tui.md,
/// TUI-7): the pure gate, the fixed-path command, the bounded runner that reaches the child's
/// descendants and readers within one deadline, and the report composer. Nothing here runs in a
/// `Driver::commit`: the terminal is still the TUI's there, and the refresh runs after the source
/// writer returned and the TUI restored the terminal.
///
/// Root, a landed write, a Result that was drawn and left, and a terminal that was restored:
/// all five, and nothing else (docs/spec/apply.md, APPLY-15; docs/threat-model.md section 5, fact 9).
fn should_refresh(
    root: bool,
    landed: bool,
    result_shown: bool,
    result_exited: bool,
    restored: bool,
) -> bool {
    root && landed && result_shown && result_exited && restored
}

/// The terminal-failure line, written without panicking: a stderr that cannot be written MUST NOT
/// abort the run before the skipped-refresh report or replace the landed write's exit 0
/// (`APPLY-15`, `TUI-7`, `TUI-11`, `NFR-4`). `eprintln!` panics on a failed write, so it is not used.
fn write_terminal_failure(error: &io::Error, out: &mut impl io::Write) {
    let _ = writeln!(out, "apt-scout: the terminal failed: {error}");
}

/// The line a root run that landed a write prints instead of the refresh report when the gate
/// refused the refresh. `None` when no refresh was owed: a non-root run, a run that wrote nothing,
/// a refused write, or the all-five-true case that refreshes. A skip never changes the run's exit
/// code (`APPLY-15`).
fn refresh_skipped_line(
    root: bool,
    landed: bool,
    result_shown: bool,
    result_exited: bool,
    restored: bool,
    error: Option<&str>,
) -> Option<String> {
    if !root || !landed || should_refresh(root, landed, result_shown, result_exited, restored) {
        return None;
    }
    Some(if let Some(error) = error {
        format!(
            "refresh: skipped — the terminal failed before the Result screen was left: {}",
            escape::control_free(error)
        )
    } else if !result_shown || !result_exited {
        String::from("refresh: skipped — the Result screen was not drawn and left")
    } else {
        String::from("refresh: skipped — the terminal was not restored")
    })
}

/// The one program the refresh runs, named by its absolute path so no `PATH` lookup can choose it.
const APT_GET: &str = "/usr/bin/apt-get";
const REFRESH_TIMEOUT: Duration = Duration::from_secs(120);
/// One shared capture budget across stdout and stderr together (docs/spec/apply.md, APPLY-15).
const REFRESH_CAP: usize = 64 * 1024;
const REFRESH_ENV: [(&str, &str); 3] = [
    ("LC_ALL", "C"),
    ("DEBIAN_FRONTEND", "noninteractive"),
    ("PATH", "/usr/sbin:/usr/bin:/sbin:/bin"),
];
const REFRESH_CWD: &str = "/";

/// The refresh command: `/usr/bin/apt-get update` with the three variables APT reads, cwd `/`,
/// its own process group, and the cleared environment and null stdin [`cleared_command`] pins.
/// `std::process::Command` cannot be introspected for stdin, so the null stdin rests on
/// `a_cleared_command_starts_with_no_environment`; the process group is pinned by the descendant
/// test below, which fails if `process_group(0)` is dropped.
fn refresh_command() -> std::process::Command {
    let mut command = cleared_command(APT_GET);
    command.arg("update");
    for (key, value) in REFRESH_ENV {
        command.env(key, value);
    }
    command.current_dir(REFRESH_CWD);
    // The child leads its own process group (pgid == child pid), so the limit can reach the
    // descendants apt-get itself spawns. std-only: `std::os::unix::process::CommandExt`.
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    command
}

#[cfg(unix)]
// SAFETY: the declaration matches the POSIX `kill(2)` libc signature and C ABI — two `i32`
// arguments, returning `i32` — and touches no Rust-managed memory, so no argument or result can
// violate a Rust invariant. It exists only on unix, and only `kill_group` calls it, while the
// child's leader is still unreaped.
unsafe extern "C" {
    /// POSIX `kill(2)`: with a negative `pid` it signals every process in that process group.
    fn kill(pid: i32, sig: i32) -> i32;
}

#[cfg(unix)]
const SIGKILL: i32 = 9;

/// End the child's own process group. Called only while the leader has not been reaped: a zombie
/// still holds its pid, so the pgid still names this group and no other (APPLY-15).
#[cfg(unix)]
fn kill_group(pgid: i32) {
    // SAFETY: kill takes two integers and dereferences nothing; a negative pid addresses the process
    // group the child leads (process_group(0) made its pid the pgid), the group exists because the
    // child has not been reaped yet, and the return value is ignored because the outcome is decided
    // by the bounded wait that follows.
    let _ = unsafe { kill(-pgid, SIGKILL) };
}

/// A non-unix target has no process group to signal: `child.kill()` remains the fallback there.
#[cfg(not(unix))]
fn kill_group(_pgid: i32) {}

/// The bytes and the cut flag one run captured, shared by both readers under one lock so the
/// 64 KiB budget is an aggregate across stdout and stderr (docs/spec/apply.md, APPLY-15).
struct Captured {
    bytes: Vec<u8>,
    cut: bool,
}

/// The captured bytes and the cut flag, read under the lock: a live reader can only have added
/// bytes since the last look.
fn snapshot(captured: &Arc<Mutex<Captured>>) -> (Vec<u8>, bool) {
    let guard = match captured.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    (guard.bytes.clone(), guard.cut)
}

/// Drain one pipe into the shared buffer until EOF, keeping at most `cap` bytes in total and
/// setting `cut` once a byte is dropped. A reader never stops draining on overflow, so a full pipe
/// can never block the child; it then signals the main thread on `done`.
fn read_pipe(
    mut pipe: impl io::Read,
    captured: &Arc<Mutex<Captured>>,
    cap: usize,
    done: mpsc::Sender<()>,
) {
    let mut chunk = [0u8; 8192];
    loop {
        match pipe.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let mut guard = match captured.lock() {
                    Ok(guard) => guard,
                    Err(poisoned) => poisoned.into_inner(),
                };
                let room = cap.saturating_sub(guard.bytes.len());
                let keep = n.min(room);
                guard.bytes.extend_from_slice(&chunk[..keep]);
                if keep < n {
                    guard.cut = true;
                }
            }
        }
    }
    let _ = done.send(());
}

/// Wait until `need` reader-done signals have arrived or `deadline` passes, whichever is first.
/// Over the channel, so its bound is asserted without a spawn.
fn wait_for_readers(ready: &mpsc::Receiver<()>, need: usize, deadline: Instant) -> usize {
    let mut got = 0usize;
    while got < need {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        match ready.recv_timeout(remaining) {
            Ok(()) => got += 1,
            Err(_) => break, // Timeout, or every sender dropped
        }
    }
    got
}

/// What the wait does next, from evidence that does not reap the leader (APPLY-15).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// The leader exited and `try_wait` reaped it: the run is over, nothing is signalled.
    Exited,
    /// No exit yet before the deadline: keep polling.
    Wait,
    /// The deadline arrived with the leader unreaped: end the group, then reap and bound.
    Cleanup,
    /// The wait failed, so the group's identity is not trusted: signal nothing.
    WaitFailed,
}

fn next_step(waited: Result<Option<()>, String>, now: Instant, deadline: Instant) -> Step {
    match waited {
        Ok(Some(())) => Step::Exited,
        Ok(None) if now >= deadline => Step::Cleanup,
        Ok(None) => Step::Wait,
        Err(_) => Step::WaitFailed,
    }
}

/// End the child's process group and reap the leader within a bound: the only caller of
/// `kill_group`. `received` is how many reader-done signals already arrived; the rest are waited
/// for at most one second before a still-blocked reader is detached. Returns the captured bytes
/// and the cut flag read under the lock. Never called after `try_wait` reported an exit: a reaped
/// leader's pid may already name another process group.
fn end_group(
    child: &mut std::process::Child,
    pgid: i32,
    received: usize,
    done: &mpsc::Receiver<()>,
    captured: &Arc<Mutex<Captured>>,
) -> (Vec<u8>, bool) {
    kill_group(pgid);
    let _ = child.kill();
    let reap_deadline = Instant::now() + Duration::from_secs(1);
    loop {
        match child.try_wait() {
            Ok(Some(_)) | Err(_) => break,
            Ok(None) => {
                if Instant::now() >= reap_deadline {
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
        }
    }
    let _ = wait_for_readers(
        done,
        2usize.saturating_sub(received),
        Instant::now() + Duration::from_secs(1),
    );
    snapshot(captured)
}

/// What one bounded run ended as: every outcome after the child started carries the captured
/// bytes and the cut flag (docs/spec/apply.md, APPLY-15).
enum Bounded {
    Exited {
        status: std::process::ExitStatus,
        output: Vec<u8>,
        cut: bool,
    },
    TimedOut {
        output: Vec<u8>,
        cut: bool,
    },
    WaitFailed {
        message: String,
        output: Vec<u8>,
        cut: bool,
    },
    Unstartable {
        message: String,
    },
}

/// The refresh outcome: the bounded run's answer plus the skipped line a gate-refused run prints.
enum Refresh {
    Exited {
        status: std::process::ExitStatus,
        output: Vec<u8>,
        cut: bool,
    },
    TimedOut {
        output: Vec<u8>,
        cut: bool,
    },
    WaitFailed {
        message: String,
        output: Vec<u8>,
        cut: bool,
    },
    Unstartable {
        message: String,
    },
    Skipped(String),
}

impl From<Bounded> for Refresh {
    fn from(bounded: Bounded) -> Self {
        match bounded {
            Bounded::Exited {
                status,
                output,
                cut,
            } => Refresh::Exited {
                status,
                output,
                cut,
            },
            Bounded::TimedOut { output, cut } => Refresh::TimedOut { output, cut },
            Bounded::WaitFailed {
                message,
                output,
                cut,
            } => Refresh::WaitFailed {
                message,
                output,
                cut,
            },
            Bounded::Unstartable { message } => Refresh::Unstartable { message },
        }
    }
}

/// Run `command` under one deadline that covers the child, its descendants and the readers, with
/// one shared capture budget (docs/spec/apply.md, APPLY-15). The leader is never reaped before
/// the cleanup decision: `try_wait` runs only once both readers finished, so a leader that exits
/// while a descendant holds the pipes ends as an explicit timeout after the bounded cleanup.
fn run_bounded(command: &mut std::process::Command, timeout: Duration, cap: usize) -> Bounded {
    // Every bounded child leads its own process group so the cleanup's group kill reaches the
    // descendants it spawns (APPLY-15); the refresh builder sets this too, and the runner enforces
    // it for the children the bounded-runner tests build themselves.
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = match command
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
    {
        Ok(child) => child,
        Err(error) => {
            return Bounded::Unstartable {
                message: format!("{error}"),
            };
        }
    };
    let pgid = child.id() as i32;
    let captured = Arc::new(Mutex::new(Captured {
        bytes: Vec::new(),
        cut: false,
    }));
    let (done_tx, done_rx) = mpsc::channel::<()>();
    let deadline = Instant::now() + timeout;

    // Take both pipes and start one reader each. A pipe-take or thread-spawn failure is a
    // `WaitFailed` with the bytes captured so far: the child already started.
    let pipes: Vec<Box<dyn io::Read + Send>> = match (child.stdout.take(), child.stderr.take()) {
        (Some(stdout), Some(stderr)) => vec![Box::new(stdout), Box::new(stderr)],
        _ => Vec::new(),
    };
    let mut spawn_error: Option<String> = None;
    let mut readers_started = 0usize;
    if pipes.len() != 2 {
        spawn_error = Some(String::from("the child's pipes were not created"));
    } else {
        for pipe in pipes {
            let captured = Arc::clone(&captured);
            let tx = done_tx.clone();
            match thread::Builder::new().spawn(move || read_pipe(pipe, &captured, cap, tx)) {
                Ok(_handle) => readers_started += 1,
                Err(error) => {
                    spawn_error = Some(format!("{error}"));
                    break;
                }
            }
        }
    }
    // The main thread keeps no sender, so the channel disconnects once every reader has sent and
    // dropped its own.
    drop(done_tx);
    if let Some(message) = spawn_error {
        let (output, cut) = end_group(
            &mut child,
            pgid,
            2usize.saturating_sub(readers_started),
            &done_rx,
            &captured,
        );
        return Bounded::WaitFailed {
            message,
            output,
            cut,
        };
    }

    // The readers, not the child, are what the first wait is on: both finishing first means every
    // pipe writer closed, so the leader is the only thing the wait still needs.
    let received = wait_for_readers(&done_rx, 2, deadline);
    if received < 2 {
        let (output, cut) = end_group(&mut child, pgid, received, &done_rx, &captured);
        return Bounded::TimedOut { output, cut };
    }

    let mut exited: Option<std::process::ExitStatus> = None;
    let mut wait_error: Option<String> = None;
    let step = loop {
        let waited = match child.try_wait() {
            Ok(Some(status)) => {
                exited = Some(status);
                Ok(Some(()))
            }
            Ok(None) => Ok(None),
            Err(error) => {
                let message = format!("{error}");
                wait_error = Some(message.clone());
                Err(message)
            }
        };
        let step = next_step(waited, Instant::now(), deadline);
        if step == Step::Wait {
            thread::sleep(Duration::from_millis(10));
            continue;
        }
        break step;
    };
    match step {
        Step::Exited => match exited {
            Some(status) => {
                let (output, cut) = snapshot(&captured);
                Bounded::Exited {
                    status,
                    output,
                    cut,
                }
            }
            None => {
                let (output, cut) = snapshot(&captured);
                Bounded::WaitFailed {
                    message: String::from("the wait reported an exit without a status"),
                    output,
                    cut,
                }
            }
        },
        Step::Cleanup => {
            let (output, cut) = end_group(&mut child, pgid, 2, &done_rx, &captured);
            Bounded::TimedOut { output, cut }
        }
        Step::WaitFailed => {
            // The wait cannot say whether the leader was already reaped, so the group is NOT
            // signalled: its ID may name another process. The readers are bounded and a still-blocked
            // one detached; the bytes captured so far survive (APPLY-15).
            let _ = wait_for_readers(&done_rx, 2, Instant::now() + Duration::from_secs(1));
            let (output, cut) = snapshot(&captured);
            Bounded::WaitFailed {
                message: wait_error
                    .unwrap_or_else(|| String::from("the wait for the child failed")),
                output,
                cut,
            }
        }
        Step::Wait => {
            let (output, cut) = snapshot(&captured);
            Bounded::WaitFailed {
                message: String::from("the wait loop stopped without deciding"),
                output,
                cut,
            }
        }
    }
}

/// The one way a run refreshes: the fixed command, the 120 s deadline and the 64 KiB total budget.
fn run_refresh() -> Refresh {
    Refresh::from(run_bounded(
        &mut refresh_command(),
        REFRESH_TIMEOUT,
        REFRESH_CAP,
    ))
}

/// The captured bytes as report fragments: one per `\n`-terminated fragment and one for an
/// unterminated final fragment, which is printed rather than dropped (docs/spec/apply.md, APPLY-15).
fn output_fragments(output: &[u8]) -> Vec<String> {
    let text = String::from_utf8_lossy(output);
    text.split_inclusive('\n')
        .map(|fragment| fragment.strip_suffix('\n').unwrap_or(fragment).to_string())
        .collect()
}

/// The report lines one refresh outcome prints, each passed through `escape::control_free` where
/// the line is composed (`OUT-12`, `B7`): the outcome line, the captured fragments, and the cut
/// mark when the budget cut the output. Pure, so the wording and the escaping are testable without
/// a spawn, and it never returns an error: a refresh cannot move the run's exit code (APPLY-15).
fn refresh_report(outcome: &Refresh) -> Vec<String> {
    let mut lines = Vec::new();
    let (output, cut) = match outcome {
        Refresh::Exited {
            status,
            output,
            cut,
        } => {
            lines.push(format!(
                "refresh: {APT_GET} update — {}",
                escape::control_free(&status.to_string())
            ));
            (output, cut)
        }
        Refresh::TimedOut { output, cut } => {
            lines.push(format!(
                "refresh: {APT_GET} update — timed out after {} s",
                REFRESH_TIMEOUT.as_secs()
            ));
            (output, cut)
        }
        Refresh::Unstartable { message } => {
            lines.push(format!(
                "refresh: {APT_GET} update — could not start: {}",
                escape::control_free(message)
            ));
            return lines;
        }
        Refresh::WaitFailed {
            message,
            output,
            cut,
        } => {
            lines.push(format!(
                "refresh: {APT_GET} update — could not be waited for: {}",
                escape::control_free(message)
            ));
            (output, cut)
        }
        Refresh::Skipped(line) => {
            // Already composed and escaped by `refresh_skipped_line`, its own composer and one
            // call site; escaping it again would print the escape a second time.
            lines.push(line.clone());
            return lines;
        }
    };
    lines.extend(
        output_fragments(output)
            .iter()
            .map(|fragment| format!("  {}", escape::control_free(fragment))),
    );
    if *cut {
        lines.push(format!("  … output cut at {} KiB", REFRESH_CAP / 1024));
    }
    lines
}

/// Write the refresh report without panicking: `println!` panics on a failed write, and a broken
/// stdout MUST NOT abort the run or replace the landed write's exit 0 (docs/spec/apply.md,
/// APPLY-15; `NFR-4`).
fn write_report(outcome: &Refresh, out: &mut impl io::Write) {
    for line in refresh_report(outcome) {
        let _ = writeln!(out, "{line}");
    }
}

fn report_refresh(outcome: &Refresh) {
    let stdout = io::stdout();
    write_report(outcome, &mut stdout.lock());
}

/// The `verified` column: three values, and only one of them authorizes a write (SPEC: Freshness
/// trust boundary). `yes` is an `InRelease` that `/usr/bin/gpgv` accepted with the Ubuntu archive
/// keyring, `no` is a body that was readable but unsigned, altered or signed by an unknown key, and
/// `?` is verification that could not run at all — no `gpgv` or keyring, an oversized body, a
/// timeout. So `?` is never a pass: the cell says "could not check", not "checked and fine".
fn signature_cell(status: &verify::SignatureStatus) -> &'static str {
    match status {
        verify::SignatureStatus::Verified(_) => "yes",
        verify::SignatureStatus::Invalid(_) => "no",
        verify::SignatureStatus::Unavailable(_) => "?",
    }
}

/// The `verified` column in its ink: `yes` green, `no` and `?` yellow (docs/spec/output.md). The cell
/// names itself; the ink repeats it for a reader who scans the column, and it never paints `?` the
/// colour of a pass.
fn signature_cell_painted(status: &verify::SignatureStatus, ink: Painter) -> String {
    let cell = signature_cell(status);
    match status {
        verify::SignatureStatus::Verified(_) => ink.green(cell),
        verify::SignatureStatus::Invalid(_) | verify::SignatureStatus::Unavailable(_) => {
            ink.yellow(cell)
        }
    }
}

/// Why a check that is not a pass is not one, in the one wording both places that need it read: the
/// `--verbose` recommendation appends it after the table's cell, and [`signature_words`] wraps it for
/// the `Detail` panel. `Verified` has no reason: `verified yes` is the whole of what `gpgv` reported,
/// so `--verbose` adds nothing there and the default line stands unchanged (docs/spec/output.md).
fn signature_reason(status: &verify::SignatureStatus) -> Option<&'static str> {
    match status {
        verify::SignatureStatus::Verified(_) => None,
        verify::SignatureStatus::Invalid(_) => Some("invalid signature"),
        verify::SignatureStatus::Unavailable(_) => Some("signature unavailable"),
    }
}

/// The same status in words, for the facts that carry no cell in front of them: the `Detail` panel's
/// `signature:` line and the context line's reference. A default recommendation asks
/// `signature_cell` for the column's word instead, and a `--verbose` one asks
/// [`signature_reason`], because there the cell is already on the line.
fn signature_words(status: &verify::SignatureStatus) -> String {
    match signature_reason(status) {
        None => "verified".to_string(),
        Some(reason) => format!("unverified ({reason})"),
    }
}

/// The `as` cell value for one mirror: the ASN Team Cymru answered and whether it is the server's,
/// together (`12929 same`), because `docs/spec/pipeline.md` step 9 asks for both facts and one cell can carry both.
/// `None` when the run has no AS answer for this mirror at all, which the table prints as
/// `unknown`: never imply an AS preference the lookup did not support.
fn as_cell(
    resolved: &std::collections::HashMap<String, ResolvedAs>,
    server_asn: Option<&str>,
    url: &str,
) -> Option<String> {
    resolved.get(as_key(url)).map(|found| {
        format!(
            "{} {}",
            asn_number(&found.asn),
            as_status(server_asn, Some(&found.asn))
        )
    })
}

/// `AS12929` as `12929`: the cell already says what the number is, and the prefix would spend two
/// columns of every row on nothing.
fn asn_number(asn: &str) -> &str {
    asn.strip_prefix("AS").unwrap_or(asn)
}

fn as_status(server_asn: Option<&str>, mirror_asn: Option<&str>) -> &'static str {
    match (server_asn, mirror_asn) {
        (Some(server), Some(mirror)) if server == mirror => "same",
        (Some(_), Some(_)) => "diff",
        _ => "unknown",
    }
}

fn mirror_host_port(url: &str) -> Option<(String, u16)> {
    let (scheme, rest) = url.split_once("://")?;
    let default_port = match scheme {
        "http" => 80,
        "https" => 443,
        _ => return None,
    };
    let authority = rest.split(['/', '?', '#']).next()?;
    let authority = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    if let Some(v6) = authority.strip_prefix('[') {
        let (host, tail) = v6.split_once(']')?;
        let port = match tail {
            "" => default_port,
            tail => tail.strip_prefix(':')?.parse().ok()?,
        };
        return Some((host.to_string(), port));
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) if port.bytes().all(|b| b.is_ascii_digit()) => {
            (host, port.parse().ok()?)
        }
        _ => (authority, default_port),
    };
    Some((host.to_string(), port))
}

/// The AS Team Cymru names for one candidate, and (with `--verbose`) its holder name (`docs/spec/pipeline.md` step 5).
/// `name` is display detail only: grouping and ranking read `asn`, never `name`.
struct ResolvedAs {
    ip: std::net::IpAddr,
    asn: String,
    name: Option<String>,
}

/// The spelling every AS answer is keyed and looked up by. The probe reports a mirror without its
/// trailing slash, the mirror list may carry one, and a map keyed on the other spelling answers
/// `unknown` for every row it is asked about.
fn as_key(url: &str) -> &str {
    url.trim_end_matches('/')
}

/// One total budget for every AS number. `--verbose` holder names are a separate pass with the
/// smaller `NAME_BUDGET` of their own, so no name can spend this one.
const AS_BUDGET: Duration = Duration::from_secs(20);
/// The budget for `--verbose` holder names, spent after every AS number is recorded: a run that
/// loses this detail loses only a name.
const NAME_BUDGET: Duration = Duration::from_secs(5);

/// AS of each mirror host via Team Cymru DNS, in two phases that cannot spend each other's budget:
/// first every AS number (`resolve_asns`, `AS_BUDGET`), then, for `--verbose` only, the holder names
/// (`attach_names`, `NAME_BUDGET`). The names start from the answers the first phase has already
/// returned and can only fill in a name, so `--verbose` can add a name and can lose a name but
/// cannot change which mirror has an AS — and therefore cannot change how any row groups or ranks.
/// Returns the answers it got and, when any lookup failed, the first real reason (sorted by URL, so
/// a run is repeatable) so the table can say why it has no AS data instead of printing `unknown`.
fn resolve_mirror_asns(
    urls: &[String],
    with_names: bool,
) -> (
    std::collections::HashMap<String, ResolvedAs>,
    Option<String>,
) {
    let (mut out, failure) = resolve_asns(urls);
    if with_names {
        attach_names(&mut out, NAME_BUDGET, |asn| cymru::lookup_name(asn).ok());
    }
    (out, failure)
}

/// Every AS number, at most 8 lookups at a time and one total `AS_BUDGET` for all resolution and
/// queries. Standard-library hostname resolution is offloaded to a worker thread because it cannot
/// be interrupted; after the budget, results are discarded.
fn resolve_asns(
    urls: &[String],
) -> (
    std::collections::HashMap<String, ResolvedAs>,
    Option<String>,
) {
    let deadline = Instant::now() + AS_BUDGET;
    let mut out = std::collections::HashMap::new();
    let mut failures: std::collections::BTreeMap<String, String> =
        std::collections::BTreeMap::new();
    for chunk in urls.chunks(8) {
        if Instant::now() >= deadline {
            eprintln!(
                "note: AS lookup time budget ({} s) exhausted; remaining mirrors ranked without AS preference",
                AS_BUDGET.as_secs()
            );
            break;
        }
        let handles: Vec<_> = chunk
            .iter()
            .cloned()
            .map(|url| thread::spawn(move || resolve_one(&url)))
            .collect();
        let (tx, rx) = std::sync::mpsc::channel();
        for h in handles {
            let tx = tx.clone();
            thread::spawn(move || {
                let _ = tx.send(h.join().ok());
            });
        }
        drop(tx);
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            match rx.recv_timeout(remaining) {
                Ok(Some((url, Ok(resolved)))) => {
                    out.insert(as_key(&url).to_string(), resolved);
                }
                Ok(Some((url, Err(why)))) => {
                    failures.insert(url, why);
                }
                // The probe thread panicked: its URL has no AS, and the run continues.
                Ok(None) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        if Instant::now() >= deadline {
            eprintln!(
                "note: AS lookup time budget ({} s) exhausted; remaining mirrors ranked without AS preference",
                AS_BUDGET.as_secs()
            );
            break;
        }
    }
    (out, failures.into_iter().next().map(|(_, why)| why))
}

/// Resolve one candidate's host, then its AS. Every failure is returned with its URL so the caller
/// can name the first one: an AS answer is information, never a reason to stop the run (SPEC.md,
/// Resilience).
fn resolve_one(url: &str) -> (String, Result<ResolvedAs, String>) {
    use std::net::ToSocketAddrs;
    let fail = |why: String| (url.to_string(), Err(why));
    let Some((host, port)) = mirror_host_port(url) else {
        return fail(format!("{url} has no http(s) host to resolve"));
    };
    let addrs = match (host.as_str(), port).to_socket_addrs() {
        Ok(addrs) => addrs,
        Err(e) => return fail(format!("cannot resolve {host}: {e}")),
    };
    let Some(ip) = addrs.map(|a| a.ip()).find(|ip| !mirrors::is_private(*ip)) else {
        return fail(format!("{host} resolves only to a private address"));
    };
    let asn = match cymru::lookup(ip) {
        Ok(asn) => asn,
        Err(e) => return fail(format!("Team Cymru names no AS for {ip}: {e}")),
    };
    (
        url.to_string(),
        Ok(ResolvedAs {
            ip,
            asn,
            name: None,
        }),
    )
}

/// `--verbose` holder names, filled in on answers that already exist and inside `budget` of their
/// own. `lookup` answers `None` when Cymru has no name, and a lookup that does not answer before
/// the budget is spent leaves `name` empty: a name is display detail, so this pass adds detail or
/// drops detail, and the AS numbers it decorates are already recorded and cannot be lost here.
fn attach_names(
    out: &mut std::collections::HashMap<String, ResolvedAs>,
    budget: Duration,
    lookup: impl Fn(&str) -> Option<String>,
) {
    let deadline = Instant::now() + budget;
    // Sorted, so two runs that only fit some names inside the budget fill the same ones.
    let mut keys: Vec<String> = out.keys().cloned().collect();
    keys.sort();
    for key in keys {
        if Instant::now() >= deadline {
            break;
        }
        let Some(asn) = out.get(&key).map(|resolved| resolved.asn.clone()) else {
            continue;
        };
        if let Some(entry) = out.get_mut(&key) {
            entry.name = lookup(&asn);
        }
    }
}

/// Read-only fallback baseline (`docs/spec/pipeline.md` step 8): the newest candidate date, but a date more than
/// `MAX_LAG_SECS` ahead of the median is treated as bogus and ignored, so one mirror with a wrong
/// clock cannot make every other mirror look stale. Verified or not: ranking must work without `gpgv`.
fn display_baseline_fallback(mut dates: Vec<i64>) -> Option<i64> {
    if dates.is_empty() {
        return None;
    }
    dates.sort_unstable();
    let median = dates[dates.len() / 2];
    dates
        .into_iter()
        .rfind(|d| *d - median <= fresh::MAX_LAG_SECS)
}

/// Write fallback baseline (SPEC: Freshness trust boundary, ruling 5): the same newest-sane-date rule,
/// restricted to candidate dates whose own `-updates` `InRelease` is `Verified`. `None` when nothing
/// verified, so a write fails closed instead of trusting an unverified date.
fn fallback_baseline(dates: Vec<verify::VerifiedDate>) -> Option<verify::VerifiedDate> {
    let newest = display_baseline_fallback(dates.iter().map(|d| d.seconds()).collect())?;
    dates.into_iter().find(|d| d.seconds() == newest)
}

/// The freshness baseline a write may trust: the canonical reference when it is `Verified`, otherwise
/// the newest verified candidate date. `None` means no write (SPEC: Freshness trust boundary).
fn write_baseline(
    reference: Option<&probe::Reference>,
    candidates: Vec<verify::VerifiedDate>,
) -> Option<verify::VerifiedDate> {
    reference
        .and_then(|r| r.verified_updates)
        .or_else(|| fallback_baseline(candidates))
}

/// The country a run narrows to: the code the `mirrors.ubuntu.com` fallback needs and the name
/// Launchpad groups its entries under. `None` only under `--any` with no country known, where the
/// country is display-only and nothing needs narrowing (`docs/spec/pipeline.md` step 4).
struct Country<'a> {
    cc: &'a str,
    name: &'a str,
}

/// What one mirror-list source produced. `found` is what this run probes; `rest` is the same loaded
/// list un-narrowed, kept so the one widening of `docs/spec/pipeline.md` step 4 can add every other country without a
/// second fetch, and `None` when the list names one country and cannot widen. `roots` is the rewrite
/// eligibility set (see `load_candidates` for its contract).
#[derive(Debug)]
struct LoadedCandidates {
    found: Vec<mirrors::Mirror>,
    source: &'static str,
    roots: Vec<sources::MirrorRoot>,
    rest: Option<Vec<mirrors::Mirror>>,
}

/// `cap` mirrors out of a set that is **not** narrowed to one country, chosen by Launchpad's own
/// declared link speed, descending, then by URL so the answer is deterministic. `None` sorts last:
/// a mirror that declares no speed is not read as a fast one (`docs/spec/pipeline.md` step 4). This decides what is
/// probed and never what ranks.
fn global_selection(all: &[mirrors::Mirror], cap: usize) -> Vec<mirrors::Mirror> {
    let speed = |m: &mirrors::Mirror| mirrors::declared_speed_bps(m.speed.as_deref().unwrap_or(""));
    let mut sorted: Vec<&mirrors::Mirror> = all.iter().collect();
    sorted.sort_by(|a, b| speed(b).cmp(&speed(a)).then_with(|| a.url.cmp(&b.url)));
    sorted.into_iter().take(cap).cloned().collect()
}

/// The dedupe key of one candidate: a trailing slash and the case of the host do not make a second
/// mirror, so the same entry can never be probed twice (`docs/spec/pipeline.md` step 4).
fn candidate_key(url: &str) -> String {
    url.trim_end_matches('/').to_ascii_lowercase()
}

/// What pass 1 found out about `docs/spec/pipeline.md` step 4's one widening: whether it was not asked for, not needed,
/// done, or impossible with the list this run loaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Widening {
    /// `--any`: the candidate set already is every country, so an empty one means nothing usable
    /// anywhere and there is nothing to widen from or to.
    NotAsked,
    /// The run's own country had a usable mirror. The set is untouched and nothing is spawned.
    NotNeeded,
    /// `added` mirrors from other countries were probed and appended to the same results.
    Widened { added: usize },
    /// The only list this run loaded names one country, so there is nothing to widen to.
    Impossible,
}

/// One probe batch's answers, one per mirror that produced a result: a crashed probe thread is
/// reported by whoever ran the batch, so a batch answer is never ambiguous about a mirror.
type ProbeBatch = Vec<(mirrors::Mirror, Result<probe::Outcome, probe::ProbeError>)>;

/// The freshness baseline a read-only run ranks against (`docs/spec/pipeline.md` step 8): the canonical reference;
/// when it was unreachable, the newest sane candidate date, verified or not, because ranking must
/// work without `gpgv`. It is a function of the candidate set, so a widened run ranks the union
/// against the union's newest date instead of pass 1's.
fn ranking_baseline(
    reference: Option<&probe::Reference>,
    results: &[(mirrors::Mirror, Result<probe::Outcome, probe::ProbeError>)],
) -> i64 {
    reference
        .map(|r| r.updates)
        .or_else(|| {
            display_baseline_fallback(
                results
                    .iter()
                    .filter_map(|(_, r)| r.as_ref().ok())
                    .map(|o| o.updates_date)
                    .collect(),
            )
        })
        .unwrap_or(0)
}

/// How many of a pass's candidates produced a usable mirror: a probe that answered and whose
/// `-updates` date is not stale against `baseline`. Every other outcome — unreachable, non-200, no
/// usable `InRelease` or `Date`, no speed sample, a crashed probe — is not usable.
fn usable_mirrors(
    results: &[(mirrors::Mirror, Result<probe::Outcome, probe::ProbeError>)],
    baseline: i64,
) -> usize {
    results
        .iter()
        .filter(|(_, answer)| match answer {
            Ok(o) => !fresh::is_stale(fresh::lag(baseline, o.updates_date)),
            Err(_) => false,
        })
        .count()
}

/// `docs/spec/pipeline.md` step 4's one automatic widening, and the only place it may happen: when the run's own
/// country yielded nothing usable, add the mirrors the **already loaded** list names for every other
/// country, probe them in one extra pass and append them to the same results, so one pipeline ranks
/// one union. `--any` never widens. A run that found one usable mirror in its own country never
/// widens, and no candidate is probed twice: both are the difference between an answer to an empty
/// set and a preference for foreign mirrors.
fn widen_if_empty(
    results: &mut Vec<(mirrors::Mirror, Result<probe::Outcome, probe::ProbeError>)>,
    rest: Option<&[mirrors::Mirror]>,
    already: &std::collections::HashSet<String>,
    own_country: &str,
    reference: Option<&probe::Reference>,
    cap: usize,
    probe_batch: &mut dyn FnMut(&[mirrors::Mirror]) -> ProbeBatch,
) -> Widening {
    if usable_mirrors(results, ranking_baseline(reference, results)) > 0 {
        return Widening::NotNeeded;
    }
    let Some(rest) = rest else {
        return Widening::Impossible;
    };
    // The same dedupe key as pass 1, seeded with what pass 1 probed, so a mirror that is in the
    // un-narrowed list *and* in the country's own set is never probed twice.
    let mut seen = already.clone();
    let mut others: Vec<mirrors::Mirror> = Vec::new();
    for m in rest {
        if m.country == own_country || !seen.insert(candidate_key(&m.url)) {
            continue;
        }
        others.push(m.clone());
    }
    let selection = global_selection(&others, cap);
    if selection.is_empty() {
        // Nothing outside the country is left to probe, so the candidate set does not change and
        // there is nothing to announce: the run fails exactly as it did before.
        return Widening::Widened { added: 0 };
    }
    let mut added = 0;
    for (m, answer) in probe_batch(&selection) {
        results.push((m, answer));
        added += 1;
    }
    Widening::Widened { added }
}

/// The one line a widened run owes the user, in `as_note`'s voice, printed under the report header
/// and before the table: the one thing this feature must not do is silently prefer a foreign mirror
/// (`docs/spec/pipeline.md` step 4). `--any` never widens, and a run whose candidate set did not change says nothing.
fn set_note(
    widening: &Widening,
    any: bool,
    rest_is_none: bool,
    country: &str,
    cc: &str,
    source: &str,
) -> Option<String> {
    match widening {
        Widening::Widened { added } if *added > 0 => Some(format!(
            "note: no usable mirror in {country} ({cc}), so every country's mirrors were added and ranked together"
        )),
        Widening::Impossible => Some(format!(
            "note: no usable mirror in {country} ({cc}), and the list from {source} names only that country, so there is nothing to widen to"
        )),
        // `--any` cannot widen, so a run whose only list names one country says which set it read
        // instead of presenting one country's mirrors as every country's.
        _ if any && rest_is_none => Some(format!(
            "note: --any, but the list from {source} names only one country"
        )),
        _ => None,
    }
}

/// The `(host, path)` pairs of `urls`, in the order the list gave them, plus every URL that failed
/// candidate validation. A URL whose authority or path does not parse contributes nothing, so a tree
/// is never guessed from a broken link.
fn mirror_roots<'a>(
    urls: impl Iterator<Item = &'a str>,
) -> (Vec<sources::MirrorRoot>, Vec<String>) {
    let mut roots = Vec::new();
    let mut rejected = Vec::new();
    for url in urls {
        match mirrors::validate_url(url) {
            Ok(()) => match sources::mirror_root(url) {
                Some(root) => roots.push(root),
                None => rejected.push(url.to_string()),
            },
            Err(_) => rejected.push(url.to_string()),
        }
    }
    (roots, rejected)
}

/// The warning for the entries a list named that never entered the rewrite set, or `None` when every
/// entry entered it. An entry that fails candidate validation is left out **and said so**, on the same
/// channel as the fallback warning, rather than silently trusted (SPEC: Apply). Returned as text, so
/// the caller decides when the line lands: it may have a live progress line to erase first
/// (docs/spec/output.md).
fn rejected_note(list: &str, rejected: &[String]) -> Option<String> {
    if rejected.is_empty() {
        return None;
    }
    Some(format!(
        "warning: {list} names {} mirror URL(s) that cannot make an apt source rewritable, so they are left out of that set: {}",
        rejected.len(),
        rejected
            .iter()
            .map(|u| escape::control_free(u))
            .collect::<Vec<_>>()
            .join(", ")
    ))
}

/// The run's list phase: name it, do the load, and let what the load has to say land on lines of its
/// own. Extracted from `run()` so the order is pinned by a test rather than by reading it: the line
/// goes up **before** the work (the load is the longest silent stretch of a run — Launchpad up to
/// 10 s, then `mirrors.ubuntu.com` up to another 10 s) and is erased after it, so a warning or an
/// error that follows never lands on top of a live line (docs/spec/output.md).
fn load_with_progress<S: Sink + Send + 'static>(
    net: &dyn Fetch,
    country: Option<Country<'_>>,
    narrow: bool,
    https_only: bool,
    progress: &mut Progress<S>,
) -> Result<LoadedCandidates, (u8, String)> {
    progress.load();
    let mut notes = Vec::new();
    let loaded = load_candidates(net, country, narrow, https_only, &mut notes);
    // The load is over whether it worked or not, so its notes get lines of their own and the error
    // that may follow starts where the live line was.
    progress.clear();
    for note in &notes {
        eprintln!("{note}");
    }
    loaded
}

/// `docs/spec/pipeline.md` step 3: Launchpad first, then `mirrors.ubuntu.com/<CC>.txt`. Returns the candidates, the
/// name of the source that supplied them, the run's mirror roots and the un-narrowed list; every
/// failed source is reported with its reason.
///
/// `narrow` is false under `--any`, where the country stops constraining the candidate set: `found`
/// is then every kept mirror the list names, whatever country it puts it in (`docs/spec/pipeline.md` step 4).
///
/// A Launchpad page that parsed is a loaded list even when the country filter kept nothing: `found`
/// is then empty and `rest` is every other country's entry, so a run whose own country the page does
/// not name reaches the one widening of `docs/spec/pipeline.md` step 4 instead of failing with no list at all. The
/// `<CC>.txt` fallback still has its turn first (`docs/spec/pipeline.md` step 3), and only a fallback that names
/// nothing of its own hands the page back.
///
/// The lines this load has to tell the user are pushed onto `notes` instead of written here, because
/// the caller owns a live progress line that has to be erased before the first of them lands
/// (docs/spec/output.md). A note is produced whether the load succeeds or not, so the caller prints them
/// before it handles the result.
///
/// Contract for `roots`: every mirror in the returned `Vec<Mirror>` has its `(host, path)` in it.
/// From Launchpad that set is every host and path the page names, in every country, collected
/// before the country filter and before `keep`, so a mirror a previous run wrote stays rewritable
/// after the operator changes country and `--https-only` does not narrow what is recognized (SPEC:
/// Apply). When the run falls back to `<CC>.txt`, the set is that file's validated entries, because
/// that list arrives over plain HTTP: the set fails closed rather than widening on an unverified list.
/// Load the candidate mirrors. `crate`-visible so the write-harness build can drive it with a
/// served list instead of the network (the escaping case).
pub(crate) fn load_candidates(
    net: &dyn Fetch,
    country: Option<Country<'_>>,
    narrow: bool,
    https_only: bool,
    notes: &mut Vec<String>,
) -> Result<LoadedCandidates, (u8, String)> {
    let keep =
        |m: &mirrors::Mirror| mirrors::validate_url(&m.url).is_ok() && (!https_only || m.https);
    let mut failures = Vec::new();
    // A page that answered stays in hand even when the country filter kept nothing, because a country
    // with no entry at all is exactly the case `docs/spec/pipeline.md` step 4's widening exists for
    // and that page names every other country. It is held, not returned: the fallback below still
    // has its turn (`docs/spec/pipeline.md` step 3 reads it when Launchpad returns no mirror
    // for the country), and this page is what the run
    // falls back to when the fallback yields nothing.
    let mut answered_by_launchpad: Option<LoadedCandidates> = None;
    match net.get(LAUNCHPAD, http::MAX_PAGE, None) {
        Ok(page) => match mirrors::parse_launchpad(&String::from_utf8_lossy(&page.body)) {
            Ok(all) => {
                // Every country's entry, not only this run's, and before `keep`: eligibility answers
                // recognizability, never use. Both list sources pass the same validation here.
                let (roots, rejected) = mirror_roots(all.iter().map(|m| m.url.as_str()));
                notes.extend(rejected_note("Launchpad", &rejected));
                // The same list un-narrowed, so the one widening can add another country's mirrors
                // without a second fetch of this page. `--https-only` already applied by `keep`.
                let kept: Vec<_> = all.into_iter().filter(|m| keep(m)).collect();
                let found: Vec<_> = if narrow {
                    let own = country.as_ref().map(|c| c.name);
                    kept.iter()
                        .filter(|m| Some(m.country.as_str()) == own)
                        .cloned()
                        .collect()
                } else {
                    kept.clone()
                };
                if !found.is_empty() {
                    return Ok(LoadedCandidates {
                        found,
                        source: "Launchpad",
                        roots,
                        rest: Some(kept),
                    });
                }
                failures.push(match country.as_ref() {
                    Some(c) if narrow => {
                        format!("Launchpad lists no usable mirrors for {}", c.name)
                    }
                    _ => "Launchpad lists no usable mirrors".to_string(),
                });
                // The country kept nothing while the page names mirrors somewhere: those mirrors are
                // every country but this run's, so the page is what a widening would add.
                if !kept.is_empty() {
                    answered_by_launchpad = Some(LoadedCandidates {
                        found,
                        source: "Launchpad",
                        roots,
                        rest: Some(kept),
                    });
                }
            }
            Err(e) => failures.push(format!("cannot read {LAUNCHPAD}: {e}")),
        },
        Err(e) => failures.push(format!("cannot load the Launchpad mirror list: {e}")),
    }

    // Anything the fallback pushed here belongs to a list this run does not end up using, so it goes
    // when the page that already answered is the answer.
    let notes_before_fallback = notes.len();

    // `mirrors.ubuntu.com` names one country per run and no run fetches another country's file, so
    // without a country there is no file to ask for and nothing to widen to (`docs/spec/pipeline.md` step 4). The list
    // that is left cannot supply every country, and the run says so instead of pretending.
    let Some(country) = country else {
        failures.push(
            "the mirrors.ubuntu.com fallback needs a country code, and --any without a country has none"
                .to_string(),
        );
        return Err((1, no_mirror_list(&failures)));
    };
    let url = format!("{TEXT_LIST}/{}.txt", country.cc);
    match net.get(&url, http::MAX_SMALL, None) {
        Ok(got) => {
            let all: Vec<_> = mirrors::parse_text_list(&String::from_utf8_lossy(&got.body))
                .into_iter()
                .map(|u| mirrors::Mirror {
                    country: country.name.to_string(),
                    name: String::new(),
                    https: u.starts_with("https://"),
                    url: u,
                    speed: None,
                    status: mirrors::Status::Unknown,
                })
                .collect();
            // One validation for both sources: `mirror_roots` is the only place an entry enters the
            // set, so a list cannot skip the candidate check the other list applies. `--https-only`
            // still does not narrow it — it picks what may be selected, never what may be recognized,
            // so a mirror written over `http` stays rewritable in a later run.
            let (roots, rejected) = mirror_roots(all.iter().map(|m| m.url.as_str()));
            notes.extend(rejected_note("mirrors.ubuntu.com", &rejected));
            let found: Vec<_> = all.into_iter().filter(keep).collect();
            if !found.is_empty() {
                notes.push(fallback_warning(&failures, &url));
                return Ok(LoadedCandidates {
                    found,
                    source: "mirrors.ubuntu.com (unverified)",
                    roots,
                    // One country in this file: widening has nothing to reach, and the run says so.
                    rest: None,
                });
            }
            failures.push(format!("{url} has no usable mirrors"));
        }
        Err(e) => failures.push(format!("cannot load {url}: {e}")),
    }
    // Neither list gave this run a candidate, but one of them answered with the whole world: the run
    // ranks it after its one widening instead of failing on a country the page happens not to name.
    if let Some(page) = answered_by_launchpad {
        notes.truncate(notes_before_fallback);
        return Ok(page);
    }
    Err((1, no_mirror_list(&failures)))
}

/// The one sentence a run with no usable list fails with, so both exits from `load_candidates` say
/// the same thing.
fn no_mirror_list(failures: &[String]) -> String {
    format!(
        "no mirror list is available: {}. Check the network connection, or try another country with --country.",
        failures.join("; ")
    )
}

fn main() -> ExitCode {
    // The write harness exists only in a `--cfg apt_scout_write_harness` build, and it is
    // dispatched before argument parsing. A plain build therefore parses `__write-harness` as an
    // ordinary argument and fails it as an unknown option (W2), so the harness cannot be reached
    // by accident.
    #[cfg(apt_scout_write_harness)]
    if let Some(code) = harness::main(std::env::args().skip(1).collect()) {
        return code;
    }
    match run() {
        Ok(code) => ExitCode::from(code),
        Err((code, msg)) => {
            eprintln!("{}", error_line(&msg));
            ExitCode::from(code)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::Canned;
    use std::os::unix::process::ExitStatusExt;
    use tui::Driver;

    /// Every host listed at `/` — the whole-host case — as the eligibility set these tests use.
    fn listed(hosts: &[&str]) -> Vec<sources::MirrorRoot> {
        hosts
            .iter()
            .map(|host| sources::MirrorRoot {
                host: (*host).to_string(),
                path: "/".to_string(),
            })
            .collect()
    }

    /// The one hook into `build_plan`'s second read of a planned file: `(path, the bytes to hand back
    /// instead of the disk's)`. It is consumed by the next read of that path, so it cannot leak into
    /// another test, and no shipped build compiles it at all.
    static REREAD: std::sync::Mutex<Option<(std::path::PathBuf, Vec<u8>)>> =
        std::sync::Mutex::new(None);

    pub(super) fn reread_override(path: &Path) -> Option<Vec<u8>> {
        let mut armed = REREAD.lock().ok()?;
        match armed.as_ref() {
            Some((armed_path, bytes)) if armed_path == path => {
                let bytes = bytes.clone();
                *armed = None;
                Some(bytes)
            }
            _ => None,
        }
    }

    /// Arm the seam for the next read of `path`.
    fn reread_with(path: std::path::PathBuf, bytes: Vec<u8>) {
        *REREAD.lock().expect("the seam is not poisoned") = Some((path, bytes));
    }

    /// The harness is compiled out unless `--cfg apt_scout_write_harness` is passed, so a
    /// `build.rs` that ever set the cfg unconditionally fails here instead of silently shipping
    /// the write cases in a release binary. Weak on its own: the built binaries are what W1/W2
    /// check.
    #[test]
    fn harness_cfg_is_off_in_a_default_build() {
        let compiled_in = cfg!(apt_scout_write_harness);
        assert!(
            !compiled_in,
            "a default build must not carry the write harness"
        );
    }

    /// The fixture launch is compiled out of every build but the one `scripts/tui-demo.sh` makes, so
    /// a `build.rs` that ever set its cfg unconditionally fails here instead of shipping a binary
    /// that answers network requests from a constant (`docs/spec/testing.md` TEST-11, ADR-0017).
    #[test]
    fn demo_cfg_is_off_in_a_default_build() {
        let compiled_in = cfg!(apt_scout_offline_demo);
        assert!(
            !compiled_in,
            "a default build must not carry the fixture launch"
        );
    }

    #[test]
    fn preflight_rejects_unknown_country_and_architecture_before_network() {
        let unknown = parse_args_from(["--country", "ZZ"].into_iter().map(str::to_string)).unwrap();
        let (code, msg) = validate_preflight(&unknown, "amd64").unwrap_err();
        assert_eq!(code, 2);
        assert!(msg.contains("unknown country code 'ZZ'"));

        let unsupported =
            parse_args_from(["--country", "LT"].into_iter().map(str::to_string)).unwrap();
        let (code, msg) = validate_preflight(&unsupported, "arm64").unwrap_err();
        assert_eq!(code, 4);
        assert!(msg.contains("architecture 'arm64'"));
    }

    #[test]
    fn preflight_accepts_supported_country_and_architecture() {
        let args = parse_args_from(["--country", "LT"].into_iter().map(str::to_string)).unwrap();
        assert!(validate_preflight(&args, "amd64").is_ok());
        assert!(validate_preflight(&args, "i386").is_ok());
    }

    /// `--no-geo` has nothing but `--country` or `--any` to tell it where the server is, so the usage
    /// error names both and either satisfies it (docs/spec/cli.md: `--any` needs no country at all).
    #[test]
    fn no_geo_needs_a_country_or_any() {
        let args = parse_args_from(["--no-geo"].into_iter().map(str::to_string)).unwrap();
        assert_eq!(
            validate_geo_args(&args).unwrap_err(),
            "--no-geo needs --country <CC> or --any, because nothing else can tell which country you are in. Example: --no-geo --country LT"
        );
        let args = parse_args_from(
            ["--no-geo", "--country", "LT"]
                .into_iter()
                .map(str::to_string),
        )
        .unwrap();
        assert!(args.no_geo);
        assert_eq!(args.country.as_deref(), Some("LT"));
        // `--any` needs no country, so it is the other way to satisfy `--no-geo`.
        let args = parse_args_from(["-n", "-a"].into_iter().map(str::to_string)).unwrap();
        assert!(args.any);
        assert!(validate_geo_args(&args).is_ok());
        let args = parse_args_from(
            ["-n", "-a", "--country", "LT"]
                .into_iter()
                .map(str::to_string),
        )
        .unwrap();
        assert!(validate_geo_args(&args).is_ok());
        // The country code is still validated when one is given.
        let args =
            parse_args_from(["-a", "--country", "ZZ"].into_iter().map(str::to_string)).unwrap();
        assert!(validate_geo_args(&args).is_err());
    }

    /// Every approved short alias is the same flag as its long form: the same `Args`, so the same
    /// decisions. The pairing is the contract — a row that drifted from its long form would be a
    /// flag that silently changed meaning.
    #[test]
    fn short_aliases_parse_to_the_same_args_as_their_long_forms() {
        let parse = |argv: &[&str]| {
            parse_args_from(argv.iter().copied().map(str::to_string))
                .unwrap_or_else(|e| panic!("{argv:?} must parse: {e}"))
        };
        for (long, short) in [
            (&["--country", "LT"][..], &["-c", "LT"][..]),
            (&["--top", "3"][..], &["-t", "3"][..]),
            (&["--list"][..], &["-l"][..]),
            (&["--yes"][..], &["-y"][..]),
            (
                &["--no-geo", "--country", "LT"][..],
                &["-n", "-c", "LT"][..],
            ),
            (&["--https-only"][..], &["-s"][..]),
            (&["--verbose"][..], &["-v"][..]),
            (&["--any"][..], &["-a"][..]),
            (&["--restore"][..], &["-r"][..]),
        ] {
            assert_eq!(parse(short), parse(long), "{short:?} must be {long:?}");
        }
        // A run that typed only aliases still recommends a long-form command to copy.
        assert_eq!(
            sudo_command(&parse(&["-c", "LT", "-y", "-t", "3"])),
            "sudo apt-scout --country LT --top 3 --yes"
        );
        // A `sudo` line that dropped `--any` would run against a different candidate set.
        assert_eq!(
            sudo_command(&parse(&["-a", "-c", "DE"])),
            "sudo apt-scout --country DE --any"
        );
        // A non-root `--tui` run repeats its mode: without it the line runs the plain pipeline,
        // and the round trip below proves the copy parses back into the same mode.
        let line = sudo_command(&parse(&["--tui", "-c", "LT"]));
        assert_eq!(line, "sudo apt-scout --country LT --tui");
        let argv: Vec<&str> = line.split_whitespace().skip(2).collect();
        let round_trip = parse(&argv);
        assert!(round_trip.tui, "the printed line lost --tui: {line}");
        // A restore's line is exactly the long form, whatever else the run was given: the backup
        // and the write are the whole command, and `-r` is spelled out for a reader copying it.
        for argv in [
            &["-r"][..],
            &["--restore", "--yes"][..],
            &["-r", "-v", "--no-color"][..],
        ] {
            assert_eq!(
                sudo_command(&parse(argv)),
                "sudo apt-scout --restore",
                "{argv:?}"
            );
        }
    }

    /// `-h` and `--help` are one request: both spellings print the same text and exit 0, and that
    /// text lists the short form beside every long one, `-h` included.
    #[test]
    fn help_is_recognized_in_both_spellings_and_lists_every_short_form() {
        assert!(help_requested("-h"));
        assert!(help_requested("--help"));
        // Neither a bundled flag nor a misspelling is a help request.
        assert!(!help_requested("-hx"));
        assert!(!help_requested("--helpp"));
        for (long, short) in [
            ("--help", "-h"),
            ("--version", "-V"),
            ("--country", "-c"),
            ("--any", "-a"),
            ("--no-geo", "-n"),
            ("--https-only", "-s"),
            ("--top", "-t"),
            ("--verbose", "-v"),
            ("--list", "-l"),
            ("--yes", "-y"),
            ("--restore", "-r"),
        ] {
            let pair = format!("{short}, {long}");
            assert!(
                HELP.contains(&pair),
                "{pair} is missing from --help:\n{HELP}"
            );
        }
    }

    /// `-V` and `--version` are one request, answered the way `--help` is, and the line it prints is
    /// the crate's own version so a bump in `Cargo.toml` is the only place a version is written.
    #[test]
    fn version_is_two_spellings_and_the_line_is_the_crate_version() {
        assert!(version_requested("-V"));
        assert!(version_requested("--version"));
        // `-v` is `--verbose` and keeps it, and neither a bundle nor a misspelling is a request.
        assert!(!version_requested("-v"));
        assert!(!version_requested("-VV"));
        assert!(!version_requested("--versions"));
        assert!(!version_requested("-vV"));

        // The expectation is the crate version recomposed from Cargo's split parts, not the
        // `CARGO_PKG_VERSION` string `VERSION_LINE` interpolates: `MAJOR`, `MINOR`, `PATCH` and `PRE`
        // are separate manifest reads, so a constant that stopped naming the crate version — a
        // hardcoded one, a changed prefix — fails here instead of matching itself. `PRE` carries no
        // leading hyphen, so one is added only when the version has a pre-release part.
        // Only a default build: a fixture-launch build appends what it is, and that build's own test
        // (`demo_cfg_is_off_in_a_default_build`) rules the configuration out (delta review of #195).
        #[cfg(not(apt_scout_offline_demo))]
        {
            let pre = env!("CARGO_PKG_VERSION_PRE");
            let version = format!(
                "{}.{}.{}{}{}",
                env!("CARGO_PKG_VERSION_MAJOR"),
                env!("CARGO_PKG_VERSION_MINOR"),
                env!("CARGO_PKG_VERSION_PATCH"),
                if pre.is_empty() { "" } else { "-" },
                pre
            );
            assert_eq!(
                VERSION_LINE,
                format!("apt-scout {version}"),
                "the line names the crate version"
            );
        }
        // One line, ending in no newline of its own: `println!` adds the one terminator.
        assert_eq!(VERSION_LINE.lines().count(), 1, "{VERSION_LINE}");
        assert!(!VERSION_LINE.contains('\n'), "{VERSION_LINE}");
    }

    /// One alias and one value per argument, never a bundle: `-lyc NO` stays an unknown option. The
    /// one reserved short stays unknown too, so `--refresh` can still claim it.
    #[test]
    fn unknown_and_bundled_short_options_are_refused() {
        for argv in [&["-lyc", "NO"][..], &["-ly"][..], &["-R"][..]] {
            let err = parse_args_from(argv.iter().copied().map(str::to_string))
                .expect_err(&format!("{argv:?} must be refused"));
            assert_eq!(
                err,
                format!("unknown option '{}'; try --help", argv[0]),
                "{argv:?}"
            );
        }
    }

    /// A value-taking alias names itself in its error, so the message points at the spelling the
    /// user typed instead of one they did not.
    #[test]
    fn a_missing_or_invalid_value_names_the_spelling_that_was_typed() {
        let err = |argv: &[&str]| {
            parse_args_from(argv.iter().copied().map(str::to_string))
                .expect_err(&format!("{argv:?} must be refused"))
        };
        assert_eq!(
            err(&["-c"]),
            "-c needs a two-letter country code, for example -c LT"
        );
        assert_eq!(
            err(&["--country"]),
            "--country needs a two-letter country code, for example --country LT"
        );
        assert_eq!(err(&["-t"]), "-t needs a number, for example -t 5");
        assert_eq!(err(&["--top"]), "--top needs a number, for example --top 5");
        assert_eq!(
            err(&["-c", "L1"]),
            "-c 'L1' is not a two-letter country code, for example LT"
        );
        assert_eq!(err(&["-t", "0"]), "-t '0' is not a positive number");
        // The value is the next argument, never a flag glued on: `-c -y` reads `-y` as its country.
        assert_eq!(
            err(&["-c", "-y"]),
            "-c '-Y' is not a two-letter country code, for example LT"
        );
    }

    #[test]
    fn as_status_reports_same_diff_and_unknown() {
        assert_eq!(as_status(Some("AS64500"), Some("AS64500")), "same");
        assert_eq!(as_status(Some("AS64500"), Some("AS64501")), "diff");
        assert_eq!(as_status(Some("AS64500"), None), "unknown");
        assert_eq!(as_status(None, Some("AS64500")), "unknown");
        // Lookup unavailable: no ASN values, so never imply an AS preference.
        assert_eq!(as_status(None, None), "unknown");
    }

    #[test]
    fn mirror_host_uses_url_scheme_and_explicit_port() {
        assert_eq!(
            mirror_host_port("https://example.org:8443/ubuntu"),
            Some(("example.org".into(), 8443))
        );
        assert_eq!(
            mirror_host_port("http://[2001:4860:4860::8888]:8080/ubuntu"),
            Some(("2001:4860:4860::8888".into(), 8080))
        );
        assert_eq!(
            mirror_host_port("https://[2001:4860:4860::8888]/ubuntu"),
            Some(("2001:4860:4860::8888".into(), 443))
        );
        assert_eq!(
            mirror_host_port("https://example.org/ubuntu"),
            Some(("example.org".into(), 443))
        );
        assert_eq!(
            mirror_host_port("http://example.org/ubuntu"),
            Some(("example.org".into(), 80))
        );
        assert_eq!(mirror_host_port("not-a-url"), None);
    }

    /// A `VerifiedDate` built the only way one exists: the verifier's in-region read of the body, with
    /// a proof attached. A test that could name the date without that read would be the abuse this
    /// type exists to make inexpressible.
    fn vd(rfc: &str) -> verify::VerifiedDate {
        verify::verified_date_for_test(&format!(
            "-----BEGIN PGP SIGNED MESSAGE-----\nHash: SHA512\n\nDate: {rfc}\n"
        ))
        .expect("the armour and the date parse")
    }

    #[test]
    fn display_baseline_fallback_ignores_a_bogus_future_date() {
        assert_eq!(display_baseline_fallback(vec![]), None);
        assert_eq!(display_baseline_fallback(vec![100, 100, 100]), Some(100));
        // one mirror claims a date two days ahead: ignored
        assert_eq!(
            display_baseline_fallback(vec![1000, 1000, 1000 + 2 * 86_400]),
            Some(1000)
        );
        // a normal 6 h spread keeps the newest
        assert_eq!(
            display_baseline_fallback(vec![0, 0, 6 * 3600]),
            Some(6 * 3600)
        );
    }

    #[test]
    fn fallback_baseline_takes_only_verified_dates() {
        assert_eq!(fallback_baseline(vec![]), None);
        let secs = |d: Option<verify::VerifiedDate>| d.map(|d| d.seconds());
        // same arithmetic as the read-only fallback, over trusted values only
        assert_eq!(
            secs(fallback_baseline(vec![
                vd("Thu, 01 Jan 1970 00:16:40 UTC");
                3
            ])),
            Some(1000)
        );
        assert_eq!(
            secs(fallback_baseline(vec![
                vd("Thu, 01 Jan 1970 00:16:40 UTC"),
                vd("Thu, 01 Jan 1970 00:16:40 UTC"),
                vd("Sat, 03 Jan 1970 00:16:40 UTC"),
            ])),
            Some(1000)
        );
        assert_eq!(
            secs(fallback_baseline(vec![
                vd("Thu, 01 Jan 1970 00:00:00 UTC"),
                vd("Thu, 01 Jan 1970 00:00:00 UTC"),
                vd("Thu, 01 Jan 1970 06:00:00 UTC"),
            ])),
            Some(21_600)
        );
        // an unverified date cannot enter at all: only a verification pass hands a `VerifiedDate` out
        assert_eq!(
            verify::SignatureStatus::Invalid("bad".into())
                .proof_date()
                .map(|d| d.seconds()),
            None
        );
        assert_eq!(
            verify::SignatureStatus::Unavailable("missing".into())
                .proof_date()
                .map(|d| d.seconds()),
            None
        );
    }

    #[test]
    fn write_baseline_prefers_a_verified_reference() {
        let reference_date = fresh::parse_date("Thu, 12 Nov 2026  8:29:02 UTC").unwrap();
        let verified = probe::Reference {
            updates: reference_date,
            verified_updates: Some(vd("Thu, 12 Nov 2026  8:29:02 UTC")),
            updates_signature: verify::SignatureStatus::verified_for_test(),
            security: None,
        };
        let unverified = probe::Reference {
            updates: reference_date,
            verified_updates: None,
            updates_signature: verify::SignatureStatus::Invalid("unsigned".into()),
            security: None,
        };
        let candidate = vd("Thu, 12 Nov 2026  4:23:38 UTC");
        let candidate_secs = fresh::parse_date("Thu, 12 Nov 2026  4:23:38 UTC").ok();
        // the verified reference wins over any candidate
        assert_eq!(
            write_baseline(Some(&verified), vec![candidate]).map(|d| d.seconds()),
            Some(reference_date)
        );
        // an unverified reference falls back to the newest verified candidate
        assert_eq!(
            write_baseline(Some(&unverified), vec![candidate]).map(|d| d.seconds()),
            candidate_secs
        );
        // nothing verified: a write fails closed
        assert_eq!(write_baseline(Some(&unverified), vec![]), None);
        assert_eq!(write_baseline(None, vec![]), None);
    }

    const LT_TXT: &[u8] = b"https://mirror.vpsnet.com/ubuntu/\nhttp://ubuntu.mirror.vu.lt/ubuntu/\nftp://x.example/\n";
    const LAUNCHPAD_OK: &[u8] = include_bytes!("../tests/fixtures/launchpad-archivemirrors.html");
    /// A page with no country section at all: present, but not a mirror list.
    const LAUNCHPAD_EMPTY: &[u8] = b"<html></html>";

    #[test]
    fn launchpad_is_preferred() {
        let net = Canned(vec![
            (LAUNCHPAD, Ok(LAUNCHPAD_OK)),
            ("http://mirrors.ubuntu.com/LT.txt", Ok(LT_TXT)),
        ]);
        let LoadedCandidates {
            found: c,
            source: src,
            ..
        } = load_candidates(
            &net,
            Some(Country {
                cc: "LT",
                name: "Lithuania",
            }),
            true,
            false,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(src, "Launchpad");
        assert!(c.iter().all(|m| m.country == "Lithuania"));
        assert!(c.len() >= 4);
    }

    #[test]
    fn falls_back_to_text_list_when_launchpad_is_down() {
        let net = Canned(vec![
            (LAUNCHPAD, Err(503)),
            ("http://mirrors.ubuntu.com/LT.txt", Ok(LT_TXT)),
        ]);
        let LoadedCandidates {
            found: c,
            source: src,
            ..
        } = load_candidates(
            &net,
            Some(Country {
                cc: "LT",
                name: "Lithuania",
            }),
            true,
            false,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(src, "mirrors.ubuntu.com (unverified)");
        assert_eq!(c.len(), 2); // the ftp:// line is dropped
        assert!(c.iter().any(|m| m.https));
    }

    #[test]
    fn falls_back_when_launchpad_has_no_such_country() {
        let net = Canned(vec![
            (LAUNCHPAD, Ok(LAUNCHPAD_OK)),
            (
                "http://mirrors.ubuntu.com/IS.txt",
                Ok(b"http://ftp.is.example/ubuntu/\n"),
            ),
        ]);
        let LoadedCandidates {
            found: c,
            source: src,
            ..
        } = load_candidates(
            &net,
            Some(Country {
                cc: "IS",
                name: "Iceland",
            }),
            true,
            false,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(src, "mirrors.ubuntu.com (unverified)");
        assert_eq!(c.len(), 1);
    }

    #[test]
    fn https_only_filters_the_fallback() {
        let net = Canned(vec![
            (LAUNCHPAD, Err(503)),
            ("http://mirrors.ubuntu.com/LT.txt", Ok(LT_TXT)),
        ]);
        let LoadedCandidates { found: c, .. } = load_candidates(
            &net,
            Some(Country {
                cc: "LT",
                name: "Lithuania",
            }),
            true,
            true,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(c.len(), 1);
        assert!(c[0].https);
    }

    #[test]
    fn hostile_entries_in_the_text_list_are_dropped() {
        let txt: &[u8] = b"http://127.0.0.1/ubuntu/\nhttp://169.254.169.254/\nhttp://user:pw@a.example/\nhttp://ok.example/ubuntu/\n";
        let net = Canned(vec![
            (LAUNCHPAD, Err(503)),
            ("http://mirrors.ubuntu.com/LT.txt", Ok(txt)),
        ]);
        let LoadedCandidates {
            found: c, roots, ..
        } = load_candidates(
            &net,
            Some(Country {
                cc: "LT",
                name: "Lithuania",
            }),
            true,
            false,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].url, "http://ok.example/ubuntu/");
        // The fallback list arrives over plain HTTP, so only its validated entries join the set: a
        // loopback or metadata address named there can never become rewritable.
        assert_eq!(
            roots,
            [sources::MirrorRoot {
                host: "ok.example".to_string(),
                path: "/ubuntu/".to_string(),
            }]
        );
    }

    /// The real page with one mirror's only `http` link pointed at a loopback address: a list entry
    /// that fails candidate validation. Fixture-derived on purpose, so the page keeps the shape the
    /// parser reads instead of being a hand-written one that could drift from it.
    fn launchpad_one_bad() -> &'static [u8] {
        Box::leak(
            String::from_utf8_lossy(LAUNCHPAD_OK)
                .replace("http://ftp.litnet.lt/ubuntu/", "http://127.0.0.1/ubuntu/")
                .into_bytes()
                .into_boxed_slice(),
        )
    }

    /// An entry that fails candidate validation, or whose path carries a dot segment, never enters the
    /// rewrite set, and the run reports it instead of trusting it: one `validate_url` filter for the
    /// Launchpad page and the fallback alike (SPEC: Apply).
    #[test]
    fn mirror_roots_drops_and_reports_invalid_entries() {
        let (roots, rejected) = mirror_roots(
            [
                "http://mirror.example/ubuntu/",
                "http://127.0.0.1/ubuntu/",
                "http://2130706433/ubuntu/",
                "http://mirror.example:0/ubuntu/",
                "http://mirror.example/ubuntu/../debian",
                "http://mirror.example/ubuntu/%2e%2e/debian",
            ]
            .into_iter(),
        );
        assert_eq!(
            roots,
            [sources::MirrorRoot {
                host: "mirror.example".to_string(),
                path: "/ubuntu/".to_string(),
            }]
        );
        assert_eq!(
            rejected,
            [
                "http://127.0.0.1/ubuntu/",
                "http://2130706433/ubuntu/",
                "http://mirror.example:0/ubuntu/",
                "http://mirror.example/ubuntu/../debian",
                "http://mirror.example/ubuntu/%2e%2e/debian",
            ]
        );

        // The same rule on the Launchpad side: its valid entries are still in the set, the invalid
        // one is in neither the set nor silence.
        let net = Canned(vec![(LAUNCHPAD, Ok(launchpad_one_bad()))]);
        let LoadedCandidates {
            source: src, roots, ..
        } = load_candidates(
            &net,
            Some(Country {
                cc: "DE",
                name: "Germany",
            }),
            true,
            false,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(src, "Launchpad");
        assert!(
            roots.iter().all(|r| r.host != "127.0.0.1"),
            "a loopback entry must not enter the set: {roots:?}"
        );
        assert!(
            roots.iter().any(|r| r.host == "ubuntu.uib.no"),
            "its valid entries are still there: {roots:?}"
        );
    }

    /// A piped run draws nothing: the animation starts only where a person is watching, and the sink
    /// is inert otherwise (docs/spec/output.md). It is the one path `--tui` no longer needs, so it is
    /// pinned here (review of #177).
    #[test]
    fn a_progress_without_a_terminal_writes_nothing() {
        let trace = Trace::default();
        let mut progress = Progress::new(TracingSink(trace.clone()), false);
        progress.phase(String::from("reading the mirror list"));
        progress.probe(1, 2);
        progress.finish(1, 1);
        assert!(
            trace.lines().is_empty(),
            "a run with no terminal must write no progress: {:?}",
            trace.lines()
        );
    }

    /// The live screen is dropped before the table opens its session, and this is the property that
    /// makes that true: `finish` joins the animation thread, so the sink has exactly one owner left
    /// when the caller drops the progress (review of #171).
    #[test]
    fn finishing_the_progress_leaves_the_sink_with_one_owner() {
        let mut progress = Progress::new(TracingSink(Trace::default()), true);
        progress.phase(String::from("probing 2 mirrors… 0/2"));
        progress.probe(1, 2);
        progress.finish(1, 1);
        assert_eq!(
            std::sync::Arc::strong_count(&progress.sink),
            1,
            "the animation thread still holds the sink, so its cleanup could run after the table opens"
        );
    }

    #[test]
    fn both_sources_failing_names_both_reasons() {
        let net = Canned(vec![
            (LAUNCHPAD, Err(503)),
            ("http://mirrors.ubuntu.com/LT.txt", Err(404)),
        ]);
        let (code, msg) = load_candidates(
            &net,
            Some(Country {
                cc: "LT",
                name: "Lithuania",
            }),
            true,
            false,
            &mut Vec::new(),
        )
        .unwrap_err();
        assert_eq!(code, 1);
        assert!(msg.contains("Launchpad"), "{msg}");
        assert!(msg.contains("LT.txt"), "{msg}");
        assert!(msg.contains("--country"), "{msg}");
    }

    /// One ordered log of what a run showed and what it asked the network for, so a test can pin which
    /// came first.
    /// Shared and `Send`, because the same log is written from two threads: the run draws its phase
    /// lines and the animation redraws them with each frame.
    #[derive(Clone, Default)]
    struct Trace(Arc<Mutex<Vec<String>>>);

    impl Trace {
        fn note(&self, what: impl Into<String>) {
            lock(&self.0).push(what.into());
        }

        fn lines(&self) -> Vec<String> {
            lock(&self.0).clone()
        }
    }

    /// The real sink's contract, recorded into the shared log.
    struct TracingSink(Trace);

    impl Sink for TracingSink {
        fn rewrite(&mut self, line: &PhaseLine) {
            self.0.note(format!("show: {}", line.text));
        }

        fn clear(&mut self) {
            self.0.note("clear");
        }

        fn settle(&mut self, line: &PhaseLine) {
            self.0.note(format!("settle: {}", line.text));
        }
    }

    /// A `Canned` net that enters every request into the same log.
    struct TracedNet {
        canned: Canned,
        trace: Trace,
    }

    impl Fetch for TracedNet {
        fn get(
            &self,
            url: &str,
            max_bytes: u64,
            range: Option<(u64, u64)>,
        ) -> Result<http::Fetched, http::HttpError> {
            self.trace.note(format!("fetch: {url}"));
            self.canned.get(url, max_bytes, range)
        }
    }

    /// The phase goes up **before** the work it names. The list load is up to 20 s of silence — 10 s of
    /// Launchpad, then 10 s of `mirrors.ubuntu.com` — so a line printed after it returns is the one
    /// phase a person never sees happen, which is the complaint the progress line exists to answer
    /// (docs/spec/output.md).
    #[test]
    fn the_list_phase_is_shown_before_the_list_is_loaded() {
        let trace = Trace::default();
        let net = TracedNet {
            canned: Canned(vec![
                (LAUNCHPAD, Err(503)),
                ("http://mirrors.ubuntu.com/LT.txt", Ok(LT_TXT)),
            ]),
            trace: trace.clone(),
        };
        let mut progress = Progress::new(TracingSink(trace.clone()), true);
        let LoadedCandidates {
            found: cands,
            source: src,
            ..
        } = load_with_progress(
            &net,
            Some(Country {
                cc: "LT",
                name: "Lithuania",
            }),
            true,
            false,
            &mut progress,
        )
        .unwrap();
        assert!(!cands.is_empty(), "{src}");
        // The order is the contract, not the number of frames: the animation redraws the same phase
        // line while the work runs, so the assertions are about what came first and what came last.
        let events = trace.lines();
        let phase = events
            .iter()
            .position(|e| e.starts_with("show: ") && e.ends_with("loading the mirror list"))
            .unwrap_or_else(|| panic!("no phase line: {events:?}"));
        assert_eq!(
            phase, 0,
            "the phase line goes up before the work: {events:?}"
        );
        let first_fetch = events
            .iter()
            .position(|e| e.starts_with("fetch: "))
            .unwrap_or_else(|| panic!("nothing was fetched: {events:?}"));
        assert!(phase < first_fetch, "{events:?}");
        // Launchpad first, then the fallback, in that order.
        let launchpad = events
            .iter()
            .position(|e| e == "fetch: https://launchpad.net/ubuntu/+archivemirrors")
            .unwrap_or_else(|| panic!("Launchpad was not tried: {events:?}"));
        let fallback = events
            .iter()
            .position(|e| e == "fetch: http://mirrors.ubuntu.com/LT.txt")
            .unwrap_or_else(|| panic!("the fallback was not tried: {events:?}"));
        assert!(launchpad < fallback, "{events:?}");
        // The line is erased once the load is over, before the warning it produced prints, and that
        // erase is the last thing the sink sees.
        let cleared = events
            .iter()
            .position(|e| e == "clear")
            .unwrap_or_else(|| panic!("the line was never erased: {events:?}"));
        assert_eq!(
            cleared,
            events.len() - 1,
            "the erase comes last: {events:?}"
        );
    }

    /// The load's own lines are data now, not a side effect: the caller decides when they land, and a
    /// test can check what the run would say.
    #[test]
    fn a_fallback_load_reports_its_reasons_as_notes() {
        let net = Canned(vec![
            (LAUNCHPAD, Err(503)),
            ("http://mirrors.ubuntu.com/LT.txt", Ok(LT_TXT)),
        ]);
        let mut notes = Vec::new();
        let LoadedCandidates {
            found: cands,
            source: src,
            ..
        } = load_candidates(
            &net,
            Some(Country {
                cc: "LT",
                name: "Lithuania",
            }),
            true,
            false,
            &mut notes,
        )
        .unwrap();
        assert_eq!(src, "mirrors.ubuntu.com (unverified)");
        assert!(!cands.is_empty());
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(
            notes[0].contains("cannot load the Launchpad mirror list"),
            "{}",
            notes[0]
        );
        assert!(
            notes[0].contains("Using http://mirrors.ubuntu.com/LT.txt instead"),
            "{}",
            notes[0]
        );
    }

    /// The rewrite-eligibility set is every host and path the Launchpad page names, in every country,
    /// so a mirror this tool wrote stays rewritable after the operator changes country (SPEC: Apply).
    #[test]
    fn the_host_list_names_every_country_not_only_the_run_s_country() {
        let net = Canned(vec![(LAUNCHPAD, Ok(LAUNCHPAD_OK))]);
        let LoadedCandidates {
            found: cands,
            source: src,
            roots,
            ..
        } = load_candidates(
            &net,
            Some(Country {
                cc: "DE",
                name: "Germany",
            }),
            true,
            false,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(src, "Launchpad");
        assert!(cands.iter().all(|m| m.country == "Germany"));
        assert!(
            roots.iter().any(|r| r.host == "ftp.uni-stuttgart.de"),
            "a German mirror's host: {roots:?}"
        );
        assert!(
            roots.iter().any(|r| r.host == "ubuntu.uib.no"),
            "a Norwegian mirror written by an earlier run must stay recognizable: {roots:?}"
        );
        assert!(
            roots.iter().any(|r| r.host == "ftp.litnet.lt"),
            "a Lithuanian mirror written by an earlier run must stay recognizable: {roots:?}"
        );
        // The path travels with the host: `ubuntu.uib.no` is listed under `/archive/`.
        assert!(
            roots
                .iter()
                .any(|r| r.host == "ubuntu.uib.no" && r.path == "/archive/"),
            "the listed path must be the one carried in the set: {roots:?}"
        );
    }

    /// `--https-only` filters candidates, never eligibility: a mirror written over `http` stays
    /// recognizable in a later `--https-only` run, so the fix is not order-dependent.
    #[test]
    fn https_only_does_not_narrow_the_host_list() {
        let net = Canned(vec![(LAUNCHPAD, Ok(LAUNCHPAD_OK))]);
        let LoadedCandidates {
            found: cands,
            roots,
            ..
        } = load_candidates(
            &net,
            Some(Country {
                cc: "DE",
                name: "Germany",
            }),
            true,
            true,
            &mut Vec::new(),
        )
        .unwrap();
        assert!(cands.iter().all(|m| m.https));
        // ftp.litnet.lt's only HTTP link in the fixture is `http`, so no candidate may carry it,
        // while its host must still be in the set.
        assert!(
            cands
                .iter()
                .all(|m| m.url != "http://ftp.litnet.lt/ubuntu/")
        );
        assert!(
            roots.iter().any(|r| r.host == "ftp.litnet.lt"),
            "an http-only mirror host must stay recognizable: {roots:?}"
        );
    }

    /// The same rule on the fallback list: `--https-only` drops the `http` candidates, and a mirror
    /// an earlier run wrote over `http` stays recognizable. Candidate validation still applies,
    /// because this list arrives over plain HTTP.
    #[test]
    fn https_only_does_not_narrow_the_fallback_host_list() {
        let net = Canned(vec![
            (LAUNCHPAD, Err(503)),
            ("http://mirrors.ubuntu.com/LT.txt", Ok(LT_TXT)),
        ]);
        let LoadedCandidates {
            found: cands,
            roots,
            ..
        } = load_candidates(
            &net,
            Some(Country {
                cc: "LT",
                name: "Lithuania",
            }),
            true,
            true,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(cands.len(), 1);
        assert!(cands.iter().all(|m| m.https));
        assert!(
            roots.iter().any(|r| r.host == "ubuntu.mirror.vu.lt"),
            "an http mirror host must stay recognizable: {roots:?}"
        );
        // The `ftp://` line: not a candidate and not an entry, whatever the flags say.
        assert_eq!(roots.len(), 2, "{roots:?}");
    }

    /// The contract `main` relies on when it builds the set from the third element alone:
    /// every returned candidate's `(host, path)` is in the returned set, in both branches.
    #[test]
    fn every_candidate_host_is_in_the_returned_host_list() {
        let cases = vec![
            (Canned(vec![(LAUNCHPAD, Ok(LAUNCHPAD_OK))]), "DE", "Germany"),
            (
                Canned(vec![
                    (LAUNCHPAD, Err(503)),
                    ("http://mirrors.ubuntu.com/LT.txt", Ok(LT_TXT)),
                ]),
                "LT",
                "Lithuania",
            ),
        ];
        for (net, cc, name) in cases {
            let LoadedCandidates {
                found: cands,
                source: src,
                roots,
                ..
            } = load_candidates(
                &net,
                Some(Country { cc, name }),
                true,
                false,
                &mut Vec::new(),
            )
            .unwrap();
            assert!(!cands.is_empty(), "{src}");
            for m in &cands {
                let mine = sources::mirror_root(&m.url).expect("a validated candidate has a host");
                assert!(roots.contains(&mine), "{src}: {mine:?} is not in {roots:?}");
            }
        }
    }

    /// Launchpad is the only list that names every country, so when it is unavailable or unreadable
    /// the set is the entries of the list the run did load: it shrinks, and a foreign host stays
    /// unrecognized rather than becoming rewritable on an unverified list.
    #[test]
    fn the_host_list_shrinks_to_the_fallback_when_launchpad_fails() {
        for launchpad in [Err(500), Ok(LAUNCHPAD_EMPTY)] {
            let net = Canned(vec![
                (LAUNCHPAD, launchpad),
                ("http://mirrors.ubuntu.com/LT.txt", Ok(LT_TXT)),
            ]);
            let LoadedCandidates {
                found: cands,
                source: src,
                roots,
                ..
            } = load_candidates(
                &net,
                Some(Country {
                    cc: "LT",
                    name: "Lithuania",
                }),
                true,
                false,
                &mut Vec::new(),
            )
            .unwrap();
            assert_eq!(src, "mirrors.ubuntu.com (unverified)");
            let mut expected: Vec<sources::MirrorRoot> = cands
                .iter()
                .map(|m| sources::mirror_root(&m.url).expect("a validated candidate has a host"))
                .collect();
            expected.sort_unstable_by(|a, b| a.host.cmp(&b.host).then_with(|| a.path.cmp(&b.path)));
            let mut got = roots.clone();
            got.sort_unstable_by(|a, b| a.host.cmp(&b.host).then_with(|| a.path.cmp(&b.path)));
            assert_eq!(got, expected);
            // No entry of the Launchpad fixture may leak in through the fallback.
            for foreign in ["ubuntu.uib.no", "ftp.litnet.lt", "ftp.uni-stuttgart.de"] {
                assert!(!roots.iter().any(|r| r.host == foreign), "{roots:?}");
            }
        }
    }

    /// A candidate as a list names it, with the speed the cap sorts by when one is given.
    fn candidate(country: &str, url: &str, speed: Option<&str>) -> mirrors::Mirror {
        mirrors::Mirror {
            country: country.to_string(),
            name: String::new(),
            url: url.to_string(),
            https: url.starts_with("https://"),
            speed: speed.map(str::to_string),
            status: mirrors::Status::Up,
        }
    }

    /// A known instant every probe answer in these tests is dated around, so a lag is arithmetic
    /// rather than a real clock.
    const NOW: i64 = 1_760_000_000;

    /// The panel's `(same as server)` fact is true only for the run's own autonomous system, and an
    /// unknown server AS matches nothing: `assemble` fills it, and the first probe and a re-probe both
    /// come through there (docs/spec/tui.md, TUI-3; ADR-0016).
    #[test]
    fn the_same_as_fact_is_true_only_for_the_runs_own_autonomous_system() {
        fn batch(urls: &[&str]) -> ProbeBatch {
            urls.iter()
                .map(|url| (candidate("Lithuania", url, None), Ok(answer_at(url, NOW))))
                .collect()
        }
        let urls = ["https://one.example/ubuntu/", "https://two.example/ubuntu/"];
        let mut asn: std::collections::HashMap<String, ResolvedAs> =
            std::collections::HashMap::new();
        for (url, number) in [(urls[0], "12929"), (urls[1], "64500")] {
            asn.insert(
                as_key(url).to_string(),
                ResolvedAs {
                    ip: std::net::Ipv4Addr::new(192, 0, 2, 7).into(),
                    asn: number.to_string(),
                    name: None,
                },
            );
        }

        let assembled = assemble(batch(&urls), Vec::new(), None, &asn, Some("12929"));
        let same = |url: &str| {
            assembled
                .ranked
                .iter()
                .find(|probed| probed.url == url)
                .expect("every probed mirror is ranked")
                .same_as
        };
        assert!(same(urls[0]), "the run's own AS is not marked as its own");
        assert!(!same(urls[1]), "another AS was marked as the run's own");

        // With no server AS the fact is never true: nothing is "the same as" an unknown.
        let unknown = assemble(batch(&urls), Vec::new(), None, &asn, None);
        assert!(
            unknown.ranked.iter().all(|probed| !probed.same_as),
            "an unknown server AS matched a mirror"
        );
    }

    /// A probe answer a test can hold: the fields the widening, the note and the report read.
    fn answer_at(url: &str, updates_date: i64) -> probe::Outcome {
        probe::Outcome {
            url: format!("{}/", url.trim_end_matches('/')),
            updates_date,
            verified_updates: None,
            updates_signature: verify::SignatureStatus::Unavailable(
                "not verified in a test".to_string(),
            ),
            security_date: None,
            latency_ms: 10,
            throughput_bps: 1_000_000,
            redirected_to: None,
        }
    }

    /// `--any` removes the country from the candidate set instead of replacing it: every country's
    /// kept entry is what the run probes, and the same list is still on hand for the one widening
    /// (`docs/spec/pipeline.md` step 4).
    #[test]
    fn any_does_not_narrow_the_candidates_to_one_country() {
        let net = Canned(vec![(LAUNCHPAD, Ok(LAUNCHPAD_OK))]);
        let LoadedCandidates { found, rest, .. } = load_candidates(
            &net,
            Some(Country {
                cc: "LT",
                name: "Lithuania",
            }),
            false,
            false,
            &mut Vec::new(),
        )
        .unwrap();
        let countries: std::collections::BTreeSet<&str> =
            found.iter().map(|m| m.country.as_str()).collect();
        assert!(
            countries.len() > 1,
            "every country's mirrors enter the set: {countries:?}"
        );
        assert!(found.iter().any(|m| m.country == "Lithuania"));
        assert!(found.iter().any(|m| m.country == "Germany"));
        assert_eq!(
            rest.map(|r| r.len()),
            Some(found.len()),
            "one list, read once, kept un-narrowed"
        );

        // The same list narrowed to Lithuania is a different set, so the country still decides the
        // candidates whenever it is allowed to.
        let net = Canned(vec![(LAUNCHPAD, Ok(LAUNCHPAD_OK))]);
        let narrowed = load_candidates(
            &net,
            Some(Country {
                cc: "LT",
                name: "Lithuania",
            }),
            true,
            false,
            &mut Vec::new(),
        )
        .unwrap();
        assert!(narrowed.found.iter().all(|m| m.country == "Lithuania"));
        assert!(narrowed.found.len() < found.len());

        // No country known at all: Launchpad needs no country code, so the set is every country.
        let net = Canned(vec![(LAUNCHPAD, Ok(LAUNCHPAD_OK))]);
        let LoadedCandidates {
            found: everywhere,
            rest,
            ..
        } = load_candidates(&net, None, false, false, &mut Vec::new()).unwrap();
        assert_eq!(everywhere.len(), found.len());
        assert!(rest.is_some());
    }

    /// Without a country the `mirrors.ubuntu.com` fallback has no file to ask for, so a `--any` run
    /// with no country and no Launchpad says so instead of reading one country's list as every
    /// country's (`docs/spec/pipeline.md` step 4).
    #[test]
    fn any_without_a_country_says_the_fallback_needs_one() {
        let net = Canned(vec![(LAUNCHPAD, Err(503))]);
        let (code, msg) = load_candidates(&net, None, false, false, &mut Vec::new()).unwrap_err();
        assert_eq!(code, 1);
        assert!(
            msg.contains("the mirrors.ubuntu.com fallback needs a country code"),
            "{msg}"
        );
        assert!(msg.contains("--any without a country has none"), "{msg}");
    }

    /// The no-preference rule: one usable mirror in the run's own country and the set is left exactly
    /// as it was, so widening can never top up a working run (`docs/spec/pipeline.md` step 4).
    #[test]
    fn widening_is_not_triggered_when_one_usable_mirror_exists() {
        let mut results = vec![(
            candidate("Lithuania", "http://lt.example/ubuntu/", None),
            Ok(answer_at("http://lt.example/ubuntu", NOW)),
        )];
        let rest = vec![
            candidate("Lithuania", "http://lt.example/ubuntu/", None),
            candidate("Germany", "http://de.example/ubuntu/", None),
            candidate("Norway", "http://no.example/ubuntu/", None),
        ];
        let mut asked: Vec<String> = Vec::new();
        let widening = widen_if_empty(
            &mut results,
            Some(&rest),
            &std::collections::HashSet::new(),
            "Lithuania",
            None,
            MAX_CANDIDATES,
            &mut |batch| {
                asked.extend(batch.iter().map(|m| m.url.clone()));
                Vec::new()
            },
        );
        assert_eq!(widening, Widening::NotNeeded);
        assert_eq!(results.len(), 1, "the candidate set is not touched");
        assert!(asked.is_empty(), "nothing is probed: {asked:?}");
        assert_eq!(
            set_note(&widening, false, false, "Lithuania", "LT", "Launchpad"),
            None,
            "a run that did not widen owes no line"
        );
    }

    /// Every candidate rejected and the run widens once, to the other countries only, and says why:
    /// the note is the announcement the feature is not allowed to skip.
    #[test]
    fn every_candidate_rejected_widens_once_and_the_note_says_why() {
        let mut results = vec![
            (
                candidate("Lithuania", "http://lt.example/ubuntu/", None),
                Err(probe::ProbeError::BadSample("no sample".to_string())),
            ),
            (
                candidate("Lithuania", "http://lt2.example/ubuntu/", None),
                Err(probe::ProbeError::Unreachable(http::HttpError::Status(
                    404,
                    "http://lt2.example/ubuntu/dists/noble-updates/InRelease".to_string(),
                ))),
            ),
        ];
        let rest = vec![
            candidate("Lithuania", "http://lt.example/ubuntu/", None),
            candidate("Lithuania", "http://lt2.example/ubuntu/", None),
            candidate("Germany", "http://de.example/ubuntu/", None),
            candidate("Norway", "http://no.example/ubuntu/", None),
        ];
        let mut asked: Vec<String> = Vec::new();
        let widening = widen_if_empty(
            &mut results,
            Some(&rest),
            &std::collections::HashSet::from([
                candidate_key("http://lt.example/ubuntu/"),
                candidate_key("http://lt2.example/ubuntu/"),
            ]),
            "Lithuania",
            None,
            MAX_CANDIDATES,
            &mut |batch| {
                asked.extend(batch.iter().map(|m| m.url.clone()));
                batch
                    .iter()
                    .map(|m| (m.clone(), Ok(answer_at(&m.url, NOW))))
                    .collect()
            },
        );
        assert_eq!(widening, Widening::Widened { added: 2 });
        assert_eq!(
            asked,
            ["http://de.example/ubuntu/", "http://no.example/ubuntu/"],
            "only the other countries' mirrors are added"
        );
        assert_eq!(results.len(), 4, "one results vector holds the union");
        assert_eq!(
            set_note(&widening, false, false, "Lithuania", "LT", "Launchpad").as_deref(),
            Some(
                "note: no usable mirror in Lithuania (LT), so every country's mirrors were added and ranked together"
            )
        );
    }

    /// A widened run never probes a candidate twice: a mirror the country's own pass already saw is
    /// skipped whatever its spelling, and a list that names the same mirror twice adds it once.
    #[test]
    fn a_widened_run_never_probes_a_candidate_twice() {
        let mut results = vec![(
            candidate("Lithuania", "http://lt.example/ubuntu/", None),
            Err(probe::ProbeError::BadSample("no sample".to_string())),
        )];
        let rest = vec![
            // The same mirror pass 1 probed, spelled without its trailing slash.
            candidate("Lithuania", "http://lt.example/ubuntu", None),
            // The same mirror listed twice under two countries, with a different case and a
            // trailing slash: one entry, probed once.
            candidate("Germany", "http://de.example/ubuntu/", None),
            candidate("Germany", "http://DE.example/ubuntu", Some("1 Mbps")),
        ];
        let mut asked: Vec<String> = Vec::new();
        let widening = widen_if_empty(
            &mut results,
            Some(&rest),
            &std::collections::HashSet::from([candidate_key("http://lt.example/ubuntu/")]),
            "Lithuania",
            None,
            MAX_CANDIDATES,
            &mut |batch| {
                asked.extend(batch.iter().map(|m| candidate_key(&m.url)));
                batch
                    .iter()
                    .map(|m| (m.clone(), Ok(answer_at(&m.url, NOW))))
                    .collect()
            },
        );
        assert_eq!(widening, Widening::Widened { added: 1 });
        assert_eq!(asked, [candidate_key("http://de.example/ubuntu/")]);
        let keys: Vec<String> = results.iter().map(|(m, _)| candidate_key(&m.url)).collect();
        let mut unique = keys.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(
            unique.len(),
            keys.len(),
            "no candidate appears twice: {keys:?}"
        );
        assert!(
            !asked.iter().any(|k| k.contains("lt.example")),
            "the run's own country is never re-probed: {asked:?}"
        );
    }

    /// A run whose only list is the one-country `mirrors.ubuntu.com` file cannot widen, and it says
    /// so instead of silently ranking one country as if it were every country (`docs/spec/pipeline.md` step 4).
    #[test]
    fn a_run_whose_only_list_names_one_country_cannot_widen() {
        let mut results = vec![(
            candidate("Lithuania", "http://lt.example/ubuntu/", None),
            Err(probe::ProbeError::BadSample("no sample".to_string())),
        )];
        let mut asked = 0;
        let widening = widen_if_empty(
            &mut results,
            None,
            &std::collections::HashSet::new(),
            "Lithuania",
            None,
            MAX_CANDIDATES,
            &mut |_batch| {
                asked += 1;
                Vec::new()
            },
        );
        assert_eq!(widening, Widening::Impossible);
        assert_eq!(asked, 0, "there is nothing to probe");
        assert_eq!(results.len(), 1);
        assert_eq!(
            set_note(
                &widening,
                false,
                true,
                "Lithuania",
                "LT",
                "mirrors.ubuntu.com (unverified)"
            )
            .as_deref(),
            Some(
                "note: no usable mirror in Lithuania (LT), and the list from mirrors.ubuntu.com (unverified) names only that country, so there is nothing to widen to"
            )
        );
        // The list the fallback branch hands back really is the one-country one.
        let net = Canned(vec![
            (LAUNCHPAD, Err(503)),
            ("http://mirrors.ubuntu.com/LT.txt", Ok(LT_TXT)),
        ]);
        let LoadedCandidates { source, rest, .. } = load_candidates(
            &net,
            Some(Country {
                cc: "LT",
                name: "Lithuania",
            }),
            true,
            false,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(source, "mirrors.ubuntu.com (unverified)");
        assert!(
            rest.is_none(),
            "this list names one country and nothing else"
        );
    }

    /// The case the feature exists for: a country Launchpad has no section for. The page that
    /// answered is still a loaded list, the fallback that names one country has nothing, and the run
    /// widens from that page and ranks the other countries' mirrors — without a second fetch and
    /// without the "no mirror list is available" exit (`docs/spec/pipeline.md` step 4).
    #[test]
    fn a_country_the_page_does_not_name_widens_from_the_page_in_hand() {
        // The fixture's country sections do not include Iceland, and nothing is canned for
        // `mirrors.ubuntu.com/IS.txt`, so the fallback answers as it does for an empty file.
        let net = Canned(vec![(LAUNCHPAD, Ok(LAUNCHPAD_OK))]);
        let LoadedCandidates {
            found: own,
            source,
            rest,
            ..
        } = load_candidates(
            &net,
            Some(Country {
                cc: "IS",
                name: "Iceland",
            }),
            true,
            false,
            &mut Vec::new(),
        )
        .expect("a page that answered is a loaded list, even with no entry for the country");
        assert!(own.is_empty(), "no Icelandic mirror is listed: {own:?}");
        assert_eq!(source, "Launchpad");
        let rest = rest.expect("the page names every other country, so the run can widen to them");
        assert!(
            rest.iter().any(|m| m.country == "Germany"),
            "the un-narrowed page is what the widening reads"
        );

        // One widening from that page, exactly as `run()` makes it: an empty candidate set, the page
        // in hand, and every answer appended to the same results vector.
        let mut results = Vec::new();
        let widening = widen_if_empty(
            &mut results,
            Some(&rest),
            &std::collections::HashSet::new(),
            "Iceland",
            None,
            MAX_CANDIDATES,
            &mut |batch| {
                batch
                    .iter()
                    .map(|m| (m.clone(), Ok(answer_at(&m.url, NOW))))
                    .collect()
            },
        );
        assert!(
            matches!(widening, Widening::Widened { added } if added > 0),
            "the empty country is what triggers the widening: {widening:?}"
        );
        let countries: std::collections::BTreeSet<&str> =
            results.iter().map(|(m, _)| m.country.as_str()).collect();
        assert!(
            !countries.is_empty(),
            "the union is what ranks, not the empty set"
        );
        assert!(
            !countries.contains("Iceland"),
            "a widened set is the other countries: {countries:?}"
        );
        // The union is ranked as one set, which is the only thing the table is built from.
        let ranked = fresh::rank(
            results
                .iter()
                .filter_map(|(_, answer)| answer.as_ref().ok())
                .map(|o| fresh::Probed {
                    url: o.url.clone(),
                    updates_date: o.updates_date,
                    verified_updates: o.verified_updates,
                    lag_secs: 0,
                    throughput_bps: o.throughput_bps,
                    latency_ms: o.latency_ms,
                    same_as: false,
                    signature: o.updates_signature.clone(),
                })
                .collect(),
        );
        assert_eq!(ranked.len(), results.len(), "every widened mirror ranks");
    }

    /// `--any` never widens: its set already is every country, so an empty one means nothing usable
    /// anywhere, and an empty widening would only cost a second pass and a false note.
    #[test]
    fn any_never_widens() {
        assert_eq!(
            set_note(
                &Widening::NotAsked,
                true,
                false,
                "Lithuania",
                "LT",
                "Launchpad"
            ),
            None
        );
        // The one line `--any` does owe: its only list named one country, so it is not "every
        // country's mirrors" and must not read as if it were.
        assert_eq!(
            set_note(
                &Widening::NotAsked,
                true,
                true,
                "any",
                "unknown",
                "mirrors.ubuntu.com (unverified)"
            )
            .as_deref(),
            Some(
                "note: --any, but the list from mirrors.ubuntu.com (unverified) names only one country"
            )
        );
    }

    /// A set that is not narrowed to one country is capped by Launchpad's declared link speed,
    /// descending, then by URL: the page names about 560 mirrors and probing them all is not a burst
    /// any run makes (`docs/spec/pipeline.md` step 4). A mirror that declares no speed sorts last.
    #[test]
    fn the_global_selection_is_capped_by_declared_speed_then_url() {
        let page = mirrors::parse_launchpad(&String::from_utf8_lossy(LAUNCHPAD_OK))
            .expect("fixture parses");
        let picked = global_selection(&page, MAX_CANDIDATES);
        assert_eq!(picked.len(), MAX_CANDIDATES);
        let speeds: Vec<Option<u64>> = picked
            .iter()
            .map(|m| mirrors::declared_speed_bps(m.speed.as_deref().unwrap_or("")))
            .collect();
        assert!(
            speeds.windows(2).all(|pair| pair[0] >= pair[1]),
            "declared speed descending: {speeds:?}"
        );
        let fastest = page
            .iter()
            .filter_map(|m| mirrors::declared_speed_bps(m.speed.as_deref().unwrap_or("")))
            .max();
        assert_eq!(speeds[0], fastest, "the fastest declared mirror is first");
        // Two runs read the same page and probe the same mirrors.
        assert_eq!(global_selection(&page, MAX_CANDIDATES), picked);

        let tied = vec![
            candidate("A", "http://b.example/ubuntu/", Some("10 Mbps")),
            candidate("A", "http://a.example/ubuntu/", Some("10 Mbps")),
            candidate("A", "http://z.example/ubuntu/", Some("100 Gbps")),
            candidate("A", "http://u.example/ubuntu/", None),
        ];
        let picked_ties = global_selection(&tied, 3);
        let urls: Vec<&str> = picked_ties.iter().map(|m| m.url.as_str()).collect();
        assert_eq!(
            urls,
            [
                "http://z.example/ubuntu/",
                "http://a.example/ubuntu/",
                "http://b.example/ubuntu/",
            ],
            "ties break by URL, and an unknown speed sorts last"
        );
        assert_eq!(
            global_selection(&tied, 10).len(),
            4,
            "a cap above the set keeps it whole"
        );
    }

    /// Under `--any` the country stays visible in the header and says it decides nothing: a run that
    /// ignores the country must not read as one narrowed to it (`docs/spec/pipeline.md` step 4).
    #[test]
    fn any_is_not_a_constraint_on_the_header() {
        assert_eq!(
            origin_label(true, true, true),
            "--country, not a constraint"
        );
        assert_eq!(
            origin_label(true, true, false),
            "detected, not a constraint"
        );
        assert_eq!(origin_label(true, false, false), "--any");
        // Without `--any` the country is what narrowed the set, and the header says which won.
        assert_eq!(origin_label(false, true, true), "--country");
        assert_eq!(origin_label(false, true, false), "detected");
        assert_eq!(
            header_identity(
                "0.1.0",
                "Ubuntu 24.04 (noble)",
                "Lithuania",
                origin_label(true, true, true),
                Painter::plain(),
            ),
            "apt-scout 0.1.0 · Ubuntu 24.04 (noble) · country: Lithuania (--country, not a constraint)"
        );
        assert_eq!(
            header_identity(
                "0.1.0",
                "Ubuntu 24.04 (noble)",
                "any",
                origin_label(true, false, false),
                Painter::plain(),
            ),
            "apt-scout 0.1.0 · Ubuntu 24.04 (noble) · country: any (--any)"
        );
    }

    /// The recommendation names the **mirror's** country, not the run's: the two are the same value
    /// only while every run is narrowed to its own country, so a widened or `--any` run would
    /// otherwise report a country the selected mirror is not in (docs/spec/cli.md).
    #[test]
    fn the_recommendation_names_the_mirrors_country() {
        let best = probed(MIRROR, verify::SignatureStatus::verified_for_test());
        let mut details = std::collections::HashMap::new();
        details.insert(
            MIRROR.to_string(),
            Detail {
                country: "Germany".to_string(),
                security_date: None,
                security_lag: None,
                redirected_to: None,
            },
        );
        // A Lithuanian run whose best mirror is German.
        let country = recommendation_country(&details, MIRROR);
        assert_eq!(country, "Germany");
        assert_eq!(
            recommendation(&best, country, None, false, Painter::plain()),
            "  https://mirror.example/ubuntu/ — freshest, verified yes, Germany, 0m behind, 1.0 MB/s, 10 ms latency"
        );
        // A mirror whose probe recorded no country still gets a word, never a blank.
        assert_eq!(
            recommendation_country(&details, "http://elsewhere.example/ubuntu/"),
            "unknown"
        );
    }

    /// A run writes the selected mirror URI without the trailing slash the page spells
    /// (`probe::probe` trims it), so a later run must still recognize it: the roots of a German run
    /// name a Norwegian mirror at `/archive/`, and the URI that first run wrote is `/archive`. Checked
    /// at the seam the run itself uses — the inventory — so this fails if the whole-host or
    /// own-country-only version of the rule ever comes back, not only if one helper regresses.
    #[test]
    fn a_mirror_a_run_wrote_stays_rewritable_under_a_country_change() {
        let net = Canned(vec![(LAUNCHPAD, Ok(LAUNCHPAD_OK))]);
        let LoadedCandidates {
            source: src, roots, ..
        } = load_candidates(
            &net,
            Some(Country {
                cc: "DE",
                name: "Germany",
            }),
            true,
            false,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(src, "Launchpad");
        assert!(
            roots
                .iter()
                .any(|r| r.host == "ubuntu.uib.no" && r.path == "/archive/"),
            "the fixture lists this mirror in Norway, so a German run's set must still name it: \
             {roots:?}"
        );
        let apt = TempApt::new("country-change");
        apt.write(
            "sources.list",
            "deb http://ubuntu.uib.no/archive noble main\n",
        );
        let inventory = sources::inventory(&apt.0, &roots, false);
        assert!(
            inventory.has_rewritable_uri(),
            "run 2 cannot recognize the mirror run 1 wrote: {:?}",
            inventory.files[0].entries
        );
        // The seeded lines that made W24 fail stay refused while that line is eligible.
        apt.write(
            "sources.list",
            "deb http://ubuntu.uib.no/archive noble main\ndeb http://deb.example.com/stable ./\ndeb https://ppa.launchpadcontent.net/x/y/ubuntu noble main\n",
        );
        let mixed = sources::inventory(&apt.0, &roots, false);
        let rewritable: Vec<bool> = mixed.files[0]
            .entries
            .iter()
            .flat_map(|e| e.rewritable.iter().copied())
            .collect();
        assert_eq!(rewritable, [true, false, false]);
    }

    #[test]
    fn the_uid_and_the_flags_decide_whether_the_run_writes() {
        // `--list` never writes, whatever the uid, and exits 0 (docs/spec/cli.md table).
        assert_eq!(decide(false, true, false, false), Mode::List);
        assert_eq!(decide(false, true, true, false), Mode::List);
        assert_eq!(decide(false, true, true, true), Mode::List);
        // A non-root run recommends and exits 3, with or without --yes.
        assert_eq!(decide(false, false, false, false), Mode::Recommend);
        assert_eq!(decide(false, false, false, true), Mode::Recommend);
        // A root run writes, and asks once unless --yes skipped the prompt.
        assert_eq!(
            decide(false, false, true, false),
            Mode::Write { confirm: true }
        );
        assert_eq!(
            decide(false, false, true, true),
            Mode::Write { confirm: false }
        );
        // `--restore` is its own mode whatever the other flags say; a non-root run has nothing to
        // confirm, and a root run confirms once unless --yes.
        assert_eq!(
            decide(true, false, false, false),
            Mode::Restore { confirm: false }
        );
        assert_eq!(
            decide(true, false, true, false),
            Mode::Restore { confirm: true }
        );
        assert_eq!(
            decide(true, false, true, true),
            Mode::Restore { confirm: false }
        );
    }

    #[test]
    fn yes_is_parsed_and_the_sudo_line_repeats_the_flags() {
        let args = parse_args_from(["--yes"].into_iter().map(str::to_string)).unwrap();
        assert!(args.yes);
        assert_eq!(sudo_command(&args), "sudo apt-scout --yes");

        let plain = parse_args_from(std::iter::empty()).unwrap();
        assert_eq!(sudo_command(&plain), "sudo apt-scout");

        let flags = parse_args_from(
            [
                "--country",
                "lt",
                "--no-geo",
                "--top",
                "3",
                "--https-only",
                "--no-color",
            ]
            .into_iter()
            .map(str::to_string),
        )
        .unwrap();
        assert_eq!(
            sudo_command(&flags),
            "sudo apt-scout --country LT --no-geo --top 3 --https-only --no-color"
        );
    }

    /// `--restore` is a mode of its own and a run may not combine it with a flag the mirror
    /// pipeline runs on: a restore never probes, ranks or rewrites, so the pair is a usage error
    /// that names the flag the user typed and the command that does work.
    #[test]
    fn restore_parses_and_refuses_every_mirror_flag() {
        let parse = |argv: &[&str]| parse_args_from(argv.iter().copied().map(str::to_string));
        for argv in [&["--restore"][..], &["-r"][..]] {
            let args = parse(argv).unwrap_or_else(|e| panic!("{argv:?} must parse: {e}"));
            assert!(args.restore, "{argv:?}");
            assert_eq!(
                decide(args.restore, args.list, false, args.yes),
                Mode::Restore { confirm: false },
                "{argv:?}"
            );
        }
        // Both orders, and every short spelling, so the error can never depend on which flag came
        // first or on how it was written.
        for (argv, flag) in [
            (&["--restore", "--country", "LT"][..], "--country"),
            (&["-c", "LT", "--restore"][..], "-c"),
            (&["--restore", "--any"][..], "--any"),
            (&["-a", "-r"][..], "-a"),
            (&["--restore", "--top", "3"][..], "--top"),
            // An explicit default is still the flag the user typed.
            (&["--top", "5", "-r"][..], "--top"),
            (&["--restore", "--https-only"][..], "--https-only"),
            (&["-s", "-r"][..], "-s"),
            (&["--restore", "--list"][..], "--list"),
            (&["-l", "-r"][..], "-l"),
            (&["--restore", "--no-geo"][..], "--no-geo"),
            (&["-n", "-r"][..], "-n"),
            // The TUI is a view of the mirror pipeline, so a restore refuses it too.
            (&["--restore", "--tui"][..], "--tui"),
        ] {
            let err = parse(argv).expect_err(&format!("{argv:?} must be a usage error"));
            assert!(err.contains(flag), "{argv:?}: {err}");
            assert!(
                err.contains("cannot be combined with --restore"),
                "{argv:?}: {err}"
            );
            assert!(err.contains("sudo apt-scout --restore"), "{argv:?}: {err}");
        }
        // `--yes` is the unattended form, and the display flags are display only, so a restore
        // accepts all three.
        let args =
            parse(&["--restore", "--yes", "--verbose", "--no-color"]).expect("restore flags");
        assert!(args.restore && args.yes && args.verbose && args.no_color);
    }

    /// The restore prints its own block, not the mirror report's: the backup it put back, the
    /// files it wrote and removed, and where it copied what it replaced. `--verbose` adds the
    /// digest, mode and owner the writer already holds; the default block carries no digest.
    #[test]
    fn a_restore_block_names_the_backup_the_files_and_the_copies() {
        let original = plan::FileState {
            dev: 1,
            ino: 2,
            mode: 0o644,
            uid: 0,
            gid: 0,
            bytes: b"deb http://archive.ubuntu.com/ubuntu noble main\n".to_vec(),
        };
        let new_bytes = b"Types: deb\nURIs: http://archive.ubuntu.com/ubuntu\n".to_vec();
        let replaced =
            plan::Target::SourcesListD(plan::SourceName::parse("ubuntu.sources").unwrap());
        let removed =
            plan::Target::SourcesListD(plan::SourceName::parse("system-security.sources").unwrap());
        let writes = vec![
            plan::PlannedWrite {
                target: replaced.clone(),
                digest: digest::sha256(&new_bytes),
                new_bytes,
                original: Some(original.clone()),
                effect: plan::Effect::Replace,
            },
            plan::PlannedWrite {
                target: removed.clone(),
                digest: digest::sha256(&[]),
                new_bytes: Vec::new(),
                original: Some(original.clone()),
                effect: plan::Effect::Remove,
            },
        ];
        let restored = manifest::BackupId::parse("20261112T000000Z").expect("id");
        let created = manifest::BackupId::parse("20261113T101500Z").expect("id");
        let plan = plan::Plan::for_restore(
            &restore::validated_backup_for_test(restored.clone()),
            writes,
        )
        .expect("a restore plan");
        assert_eq!(
            restore_confirm_lines(&restored, &plan, &created),
            [
                "Restore backup 20261112T000000Z".to_string(),
                "  write /etc/apt/sources.list.d/ubuntu.sources".to_string(),
                "  remove /etc/apt/sources.list.d/system-security.sources".to_string(),
                "  copies: /var/backups/apt-scout/20261113T101500Z".to_string(),
            ]
        );
        let outcome = apply::Outcome {
            backup_id: created,
            touched: vec![
                apply::Touched {
                    target: replaced,
                    effect: plan::Effect::Replace,
                },
                apply::Touched {
                    target: removed,
                    effect: plan::Effect::Remove,
                },
            ],
        };
        let plain = restore_lines(&restored, &plan, &outcome, false);
        // The `Restore` heading is the one accent site a painted report cannot reach, because a
        // restore prints its own block instead of the mirror report: it is pinned here, in exact
        // bytes, so a site that reverted to the plain accent or to the bold-only ink the accent
        // replaced fails this assertion and nothing else catches it.
        assert_eq!(
            restore_report(
                Painter::new(true, Accent::EightBit),
                &restored,
                &plan,
                &outcome,
                false,
            )
            .0[0],
            "\u{1b}[1;38;5;166mRestore\u{1b}[0m"
        );
        assert_eq!(
            plain,
            [
                "  backup: 20261112T000000Z".to_string(),
                "  wrote /etc/apt/sources.list.d/ubuntu.sources".to_string(),
                "  removed /etc/apt/sources.list.d/system-security.sources".to_string(),
                "  copies: /var/backups/apt-scout/20261113T101500Z".to_string(),
            ]
        );
        assert!(!plain.iter().any(|line| line.contains("sha256")));
        let verbose = restore_lines(&restored, &plan, &outcome, true);
        let was = format!(
            "    was sha256:{} mode 0644 owner 0:0",
            digest::hex(&digest::sha256(&original.bytes))
        );
        assert_eq!(
            verbose.iter().filter(|line| *line == &was).count(),
            2,
            "{verbose:#?}"
        );
        let now = format!(
            "    now sha256:{} mode 0644 owner 0:0",
            digest::hex(&plan.writes()[0].digest)
        );
        assert!(verbose.contains(&now), "{verbose:#?}");
        // A removal has no new content, so it carries the old state only.
        assert_eq!(
            verbose
                .iter()
                .filter(|line| line.starts_with("    now "))
                .count(),
            1
        );
    }

    #[test]
    fn a_default_answer_or_a_no_at_the_prompt_writes_nothing() {
        let ask = |answer: &str| {
            confirm_write(&mut std::io::Cursor::new(answer.to_string()), "").map_err(|e| e.1)
        };
        assert!(ask("y\n").is_ok());
        assert!(ask("YES\n").is_ok());
        let no = ask("n\n").expect_err("a no must refuse the write");
        assert!(no.contains("nothing was written"), "{no}");
        // A closed stdin is not a yes: the answer is required, or --yes.
        let eof = ask("").expect_err("no answer must refuse the write");
        assert!(eof.contains("--yes"), "{eof}");
    }

    /// A fixture apt root under the temp directory, removed however the test ends. Every plan test
    /// below reads and writes inside it and nowhere else.
    struct TempApt(std::path::PathBuf);

    impl TempApt {
        fn new(tag: &str) -> TempApt {
            let path =
                std::env::temp_dir().join(format!("apt-scout-d11-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(path.join("sources.list.d")).expect("temp apt root");
            TempApt(path)
        }

        fn write(&self, name: &str, content: &str) {
            std::fs::write(self.0.join(name), content).expect("fixture file");
        }

        fn read(&self, name: &str) -> String {
            std::fs::read_to_string(self.0.join(name)).expect("fixture file")
        }
    }

    impl Drop for TempApt {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A probed mirror shaped the way `probe::probe` builds one: the verified date is the one the
    /// verification pass handed out, so a mirror whose status did not verify carries none.
    fn probed(url: &str, signature: verify::SignatureStatus) -> fresh::Probed {
        fresh::Probed {
            url: url.to_string(),
            updates_date: 1000,
            verified_updates: signature
                .is_verified()
                .then(|| vd("Thu, 01 Jan 1970 00:16:40 UTC")),
            lag_secs: 0,
            throughput_bps: 1_000_000,
            latency_ms: 10,
            same_as: false,
            signature,
        }
    }

    const MIRROR: &str = "https://mirror.example/ubuntu/";

    #[test]
    fn a_rerun_at_the_selected_mirror_is_success_not_a_failure() {
        // The file already points at the mirror this run selected: the rewrite replaces the URI with
        // itself, so the plan is empty. An empty plan here is the re-run, not "nothing eligible".
        let apt = TempApt::new("already");
        let current = format!("deb {MIRROR} noble main\n");
        apt.write("sources.list", &current);
        let hosts = listed(&["mirror.example"]);
        let inventory = sources::inventory(&apt.0, &hosts, false);
        assert!(inventory.has_rewritable_uri());
        let change = build_plan(
            &apt.0,
            &inventory,
            &hosts,
            &probed(MIRROR, verify::SignatureStatus::verified_for_test()),
            &[],
            plan::Platform::Ubuntu,
        )
        .expect("a run whose write already happened must not fail");
        assert!(change.is_none(), "nothing to change, so no plan");
        // Success is still a run that writes nothing.
        assert_eq!(apt.read("sources.list"), current);
    }

    /// Every entry the plan refuses is still reported to the user — in the `Sources` section, before
    /// probing, which is where docs/spec/apply.md puts it — and the confirmation that follows repeats none
    /// of them (docs/spec/cli.md). The two reports read the same apt files, so a skip cannot fall between
    /// them.
    #[test]
    fn a_skip_is_named_in_sources_and_never_again_in_the_confirmation() {
        let apt = TempApt::new("skipped");
        apt.write(
            "sources.list",
            "deb http://archive.ubuntu.com/ubuntu noble main\ndeb https://security.ubuntu.com/ubuntu noble-security main\n",
        );
        // Not valid UTF-8: the inventory reports the file instead of dropping it (docs/spec/apply.md:
        // every skipped file with its reason).
        std::fs::write(apt.0.join("sources.list.d/bad.list"), [0xff, 0xfe]).expect("fixture file");
        let hosts = listed(&["archive.ubuntu.com", "mirror.example"]);
        let inventory = sources::inventory(&apt.0, &hosts, false);
        let plan = build_plan(
            &apt.0,
            &inventory,
            &hosts,
            &probed(MIRROR, verify::SignatureStatus::verified_for_test()),
            &[],
            plan::Platform::Ubuntu,
        )
        .expect("one URI is rewritable")
        .expect("the archive URI is rewritten");
        let sources = sources_section(&apt.0, &inventory, Painter::plain()).join("\n");
        assert!(
            sources.contains("bad.list                   skip     file is not valid UTF-8"),
            "{sources}"
        );
        assert!(
            sources.contains("security.ubuntu.com — security suite is never rewritten"),
            "{sources}"
        );
        let confirmation = planned_change_lines(
            &apt.0,
            &inventory,
            &plan,
            Some(&manifest::BackupId::from_secs(1_700_000_000).expect("a valid backup id")),
            Painter::plain(),
        )
        .join("\n");
        assert!(!confirmation.contains("bad.list"), "{confirmation}");
        assert!(!confirmation.contains("security"), "{confirmation}");
    }

    /// The confirmation names the files, the URI pairs and the backup directory it will create — and
    /// nothing it would only repeat. `Sources` already listed every skip, alternatives appear only
    /// when the run has some, and this run has none (docs/spec/cli.md).
    #[test]
    fn the_planned_change_names_the_uri_pairs_and_the_backup_and_no_skip() {
        let apt = TempApt::new("planned");
        apt.write(
            "sources.list.d/ubuntu.sources",
            "# noble\nTypes: deb\nURIs: http://archive.ubuntu.com/ubuntu\nSuites: noble noble-updates\nComponents: main\n\nTypes: deb\nURIs: http://security.ubuntu.com/ubuntu\nSuites: noble-security\nComponents: main\n",
        );
        let hosts = listed(&["archive.ubuntu.com", "mirror.example"]);
        let inventory = sources::inventory(&apt.0, &hosts, false);
        let plan = build_plan(
            &apt.0,
            &inventory,
            &hosts,
            &probed(MIRROR, verify::SignatureStatus::verified_for_test()),
            &[],
            plan::Platform::Ubuntu,
        )
        .expect("the archive stanza is rewritable")
        .expect("one file changes");
        let id = manifest::BackupId::from_secs(1_700_000_000).expect("a valid backup id");
        let lines = planned_change_lines(&apt.0, &inventory, &plan, Some(&id), Painter::plain());
        assert_eq!(
            lines,
            [
                "  sources.list.d/ubuntu.sources:2".to_string(),
                "    - http://archive.ubuntu.com/ubuntu".to_string(),
                "    + https://mirror.example/ubuntu/".to_string(),
                format!(
                    "  backup: {}/{} (every replaced file is copied there, mode 0700, before the first write)",
                    apply::BACKUP_ROOT,
                    id.as_str()
                ),
            ]
        );
        let text = lines.join("\n");
        assert!(!text.contains("keep as is"), "{text}");
        assert!(!text.contains("was not changed"), "{text}");
        assert!(!text.contains("alternatives"), "{text}");
        // A `--list` run creates no backup directory, so it prints the URI pairs and no backup line.
        let listed = planned_change_lines(&apt.0, &inventory, &plan, None, Painter::plain());
        assert_eq!(listed, lines[..3].to_vec());
    }

    #[test]
    fn the_plan_refuses_a_file_that_changed_while_it_was_built() {
        let apt = TempApt::new("changed");
        let original = "deb http://archive.ubuntu.com/ubuntu noble main\n";
        apt.write("sources.list", original);
        let hosts = listed(&["archive.ubuntu.com", "mirror.example"]);
        let inventory = sources::inventory(&apt.0, &hosts, false);
        // The rewrite is computed from one read; the plan is bound by a second one. Hand that second
        // read different bytes, which is what a file edited between the two reads looks like.
        reread_with(
            apt.0.join("sources.list"),
            b"deb http://archive.ubuntu.com/ubuntu noble main universe\n".to_vec(),
        );
        let (code, msg) = build_plan(
            &apt.0,
            &inventory,
            &hosts,
            &probed(MIRROR, verify::SignatureStatus::verified_for_test()),
            &[],
            plan::Platform::Ubuntu,
        )
        .expect_err("a file that changed under the plan must be refused");
        assert_eq!(code, 1);
        assert!(
            msg.contains(
                "changed while the plan was built, so the planned bytes no longer match the disk"
            ),
            "{msg}"
        );
        assert!(msg.contains("Nothing was written"), "{msg}");
        assert!(msg.contains("sources.list"), "{msg}");
        // A refusal writes nothing.
        assert_eq!(apt.read("sources.list"), original);
    }

    /// A root write that finds nothing to write says the remedy once, and does not re-punctuate a
    /// sentence that already ends in a full stop. A container run printed `and run again..` and the
    /// same hint twice, because the report had already printed it two lines above.
    #[test]
    fn the_no_eligible_hint_is_printed_once_and_its_full_stop_is_not_doubled() {
        let args = parse_args_from(["--country", "LT"].into_iter().map(str::to_string)).unwrap();
        let hint = no_eligible_hint("Launchpad");
        let (code, msg) = no_eligible_uri(Mode::Write { confirm: true }, &args, "Launchpad")
            .expect_err("a root run with nothing to write must fail");
        assert_eq!(code, 1);
        // The refusal keeps the remedy, because a refusal has to say how to fix what it reports
        // (`docs/spec/errors.md`) — exactly once:
        assert_eq!(msg.matches(&hint).count(), 1, "{msg}");
        // …and a hint that stops is followed by a new sentence, never by a second full stop.
        assert!(hint.ends_with('.'), "{hint}");
        assert!(!msg.contains(".."), "{msg}");
        assert!(
            msg.contains("run again. Run with --list"),
            "one full stop between the two sentences: {msg}"
        );
        // The report leaves the hint out exactly when the refusal carries it, so no run prints it
        // twice, and a run that stops without a message still gets it. Both halves are the shipped
        // ones: the report lines come from `no_eligible_report`, which is what the run prints.
        let report = |mode: Mode| no_eligible_report(mode, "Launchpad").join("\n");
        for mode in [
            Mode::Write { confirm: true },
            Mode::Restore { confirm: false },
        ] {
            let (code, msg) = no_eligible_uri(mode, &args, "Launchpad")
                .expect_err("a root run with nothing to write must fail");
            assert_eq!(code, 1);
            assert!(!hint_in_report(mode), "{mode:?}");
            assert!(
                !report(mode).contains(&hint),
                "{mode:?}: the report repeats what the refusal says: {}",
                report(mode)
            );
            assert_eq!(
                format!("{}\n{msg}", report(mode)).matches(&hint).count(),
                1,
                "{mode:?}: the hint is printed once per run"
            );
        }
        for mode in [Mode::List, Mode::Recommend] {
            assert!(hint_in_report(mode), "{mode:?}");
            assert_eq!(
                report(mode).matches(&hint).count(),
                1,
                "{mode:?}: a run that stops without a refusal still says it: {}",
                report(mode)
            );
        }
    }

    #[test]
    fn a_cleared_command_starts_with_no_environment() {
        if !std::path::Path::new("/usr/bin/env").exists() {
            return;
        }
        let mut probe = cleared_command("/usr/bin/env");
        probe.env("APT_SCOUT_PROBE", "kept");
        let out = probe.output().expect("the probe must run");
        let text = String::from_utf8_lossy(&out.stdout);
        assert_eq!(
            text.trim(),
            "APT_SCOUT_PROBE=kept",
            "a cleared command runs as root from the write path and must inherit nothing but what it sets"
        );
    }

    #[test]
    fn the_run_level_exit_codes_are_pinned() {
        let args = parse_args_from(["--country", "LT"].into_iter().map(str::to_string)).unwrap();
        // No eligible URI, `--list`: read-only whatever the uid (docs/spec/cli.md table).
        assert_eq!(no_eligible_uri(Mode::List, &args, "Launchpad"), Ok(0));
        // No eligible URI, non-root: the `sudo` line and exit 3.
        assert_eq!(no_eligible_uri(Mode::Recommend, &args, "Launchpad"), Ok(3));
        // No eligible URI, root that was going to write: exit 1, and it says nothing was written.
        let (code, msg) = no_eligible_uri(Mode::Write { confirm: true }, &args, "Launchpad")
            .expect_err("a root run with nothing to write must fail");
        assert_eq!(code, 1);
        assert!(
            msg.contains("no official Ubuntu apt source URI can be changed"),
            "{msg}"
        );
        assert!(msg.contains("Nothing was written"), "{msg}");
        // The refusal says what to do: name the host as the problem and point at the two ways back
        // that exist now, the URIs by hand and the newest backup through `--restore`.
        assert!(
            msg.contains("set those URIs back to archive.ubuntu.com"),
            "{msg}"
        );
        assert!(msg.contains("--restore"), "{msg}");
        // The hint is one line and names the list the run did load, so the reason is checkable.
        for source in ["Launchpad", "mirrors.ubuntu.com (unverified)"] {
            let hint = no_eligible_hint(source);
            assert!(hint.contains(source), "{hint}");
            assert!(hint.contains("archive.ubuntu.com"), "{hint}");
            assert!(!hint.contains('\n'), "the hint stays one line: {hint}");
        }
        // Nothing survived the checks: exit 1 with the reason, never a panic on an empty ranking.
        let (code, msg) = no_fresh_mirror();
        assert_eq!(code, 1);
        assert!(
            msg.contains("no mirror passed the freshness and reachability checks"),
            "{msg}"
        );
    }

    /// Exit code 4 answers two questions of a run, and both tables used to name only one of them.
    /// The first is the preflight: a distribution that is not Ubuntu, and an architecture with no
    /// mirror choice. The second is Pipeline 8's reference reply: the `<codename>-updates`
    /// `InRelease` answered 404 because the release moved to `old-releases.ubuntu.com`, which has no
    /// mirrors. A reader who met 4 for the second case and looked it up learned the first, so the
    /// one line this block gives a code has to carry both meanings, in the words that tell them
    /// apart (docs/spec/non-functional.md, Pipeline 8).
    #[test]
    fn the_help_line_for_exit_code_four_names_both_meanings() {
        let line = HELP
            .lines()
            .find(|line| line.trim_start().starts_with("4 "))
            .expect("`--help` has a line for exit code 4");
        // The preflight half, in the words the table already used.
        assert!(
            line.contains("unsupported distribution or architecture"),
            "the distribution and architecture half is missing from the line for 4: {line}"
        );
        // The Pipeline 8 half: the release is no longer on `archive.ubuntu.com`. The host is the
        // word that makes it recognisable, because a run that exits 4 here and a run that exits 4
        // there share no other fact.
        assert!(
            line.contains("old-releases.ubuntu.com"),
            "the release-moved half is missing from the line for 4: {line}"
        );
        // Both on the one line a code gets, not one here and one elsewhere: each meaning is spelled
        // exactly once in `--help`, so a reader meets the whole meaning of 4 in one place.
        for meaning in ["unsupported distribution", "old-releases.ubuntu.com"] {
            assert_eq!(
                HELP.lines().filter(|l| l.contains(meaning)).count(),
                1,
                "{meaning} is spelled once, on the line for exit code 4:\n{HELP}"
            );
        }
    }

    /// Every path a write names, named once, and the sentence that names it given no verb. A
    /// container run printed `changed wrote /etc/apt/sources.list.d/ubuntu.sources`, because the
    /// block was handed the per-file lines instead of the paths. Both the check here and the write
    /// path hand `write_closing_block` the same `Touched` list the writer returns, so the sentence
    /// cannot be given a line one way and a path the other, and a regression fails this test rather
    /// than only a root run in a container.
    #[test]
    fn a_write_names_each_path_once_and_the_changed_sentence_carries_no_verb() {
        let target = |name: &str| plan::Target::parse(name).expect("a target the plan accepts");
        let touched = [
            apply::Touched {
                target: target("sources.list"),
                effect: plan::Effect::Replace,
            },
            apply::Touched {
                target: target("sources.list.d/ubuntu.sources"),
                effect: plan::Effect::Create,
            },
            apply::Touched {
                target: target("sources.list.d/system-security.sources"),
                effect: plan::Effect::Remove,
            },
        ];
        // The per-file lines keep the verb, one per file, and say which way the file moved.
        assert_eq!(
            touched.iter().map(touched_line).collect::<Vec<_>>(),
            [
                "wrote /etc/apt/sources.list",
                "wrote /etc/apt/sources.list.d/ubuntu.sources",
                "removed /etc/apt/sources.list.d/system-security.sources",
            ]
        );
        // The closing sentence names the same three paths, once each, and none of the verbs: that
        // is the `changed …` line README.md and the man page promise, not `changed wrote …`.
        let block =
            write_closing_block(&touched, "http://mirror.example/ubuntu/", next_step_hint());
        assert!(
            block.starts_with(
                "\nchanged /etc/apt/sources.list, /etc/apt/sources.list.d/ubuntu.sources, /etc/apt/sources.list.d/system-security.sources:"
            ),
            "{block}"
        );
        for verb in ["wrote", "removed"] {
            assert!(
                !block.contains(verb),
                "the closing sentence carries `{verb}`: {block}"
            );
        }
        // The sentence names the three paths and nothing else: once each, in the order they were
        // written. `sources.list` occurs inside the two `sources.list.d` paths, so the list is
        // compared as a list and not by substring.
        let listed = block
            .trim_start()
            .lines()
            .next()
            .and_then(|line| line.strip_prefix("changed "))
            .and_then(|rest| rest.split_once(": "))
            .map(|(names, _)| names)
            .unwrap_or_default();
        assert_eq!(
            listed.split(", ").collect::<Vec<_>>(),
            touched.iter().map(touched_path).collect::<Vec<_>>(),
            "{block}"
        );
    }

    /// The last line a write prints names a command the reader can run from the shell they are back
    /// in. The write was made by a root run started as `sudo apt-scout …`, which has exited, so a
    /// bare `apt update` fails with permission denied where they stand. What is held here is the
    /// block the write path builds as one string before it prints it; that the call site keeps
    /// printing that block is not held, because a write needs root and `tests/cli.rs` cannot reach
    /// the path.
    #[test]
    fn the_next_step_after_a_write_names_a_command_an_unprivileged_shell_can_run() {
        let touched = [apply::Touched {
            target: plan::Target::parse("sources.list").expect("a target the plan accepts"),
            effect: plan::Effect::Replace,
        }];
        let block =
            write_closing_block(&touched, "http://mirror.example/ubuntu/", next_step_hint());
        assert!(block.ends_with(next_step_hint()), "{block}");
        assert!(block.contains("'sudo apt update'"), "{block}");
        // A command without its own `sudo` is the defect this line is written not to have.
        assert!(!block.contains("run 'apt update'"), "{block}");
        // One hint, one line, whatever the `changed …` sentence above it says.
        assert_eq!(next_step_hint().lines().count(), 1, "{block}");
    }

    #[test]
    fn the_plan_is_refused_when_the_selected_mirror_is_not_verified() {
        let apt = TempApt::new("no-proof");
        let original = "deb http://archive.ubuntu.com/ubuntu noble main\n";
        apt.write("sources.list", original);
        let hosts = listed(&["archive.ubuntu.com"]);
        let inventory = sources::inventory(&apt.0, &hosts, false);
        assert!(inventory.has_rewritable_uri());
        let selected = probed(
            MIRROR,
            verify::SignatureStatus::Invalid("the signature is from an unknown key".into()),
        );
        let (code, msg) = build_plan(
            &apt.0,
            &inventory,
            &hosts,
            &selected,
            &[],
            plan::Platform::Ubuntu,
        )
        .expect_err("an unverified mirror must not be written");
        assert_eq!(code, 1);
        assert!(msg.contains("not proven fresh"), "{msg}");
        assert!(msg.contains("Nothing was written"), "{msg}");
        // The refusal is a refusal: the file still holds the bytes it was read from.
        assert_eq!(apt.read("sources.list"), original);
    }

    #[test]
    fn the_plan_is_refused_when_no_uri_is_eligible() {
        let apt = TempApt::new("no-uri");
        apt.write(
            "sources.list",
            "deb https://security.ubuntu.com/ubuntu noble-security main\ndeb https://ppa.example/ubuntu noble main\n",
        );
        let hosts = listed(&["archive.ubuntu.com"]);
        let inventory = sources::inventory(&apt.0, &hosts, false);
        assert!(!inventory.has_rewritable_uri());
        let (code, msg) = build_plan(
            &apt.0,
            &inventory,
            &hosts,
            &probed(MIRROR, verify::SignatureStatus::verified_for_test()),
            &[],
            plan::Platform::Ubuntu,
        )
        .expect_err("an empty plan must be refused, not written");
        assert_eq!(code, 1);
        assert!(msg.contains("no apt source file would change"), "{msg}");
        // Both halves of the refusal: the reason each inspected entry was left alone, and the fact
        // that the run wrote nothing. The skips reach the user only through this message.
        assert!(
            msg.contains("https://security.ubuntu.com/ubuntu was not changed"),
            "{msg}"
        );
        assert!(
            msg.contains("https://ppa.example/ubuntu was not changed"),
            "{msg}"
        );
        assert!(msg.contains("Nothing was written"), "{msg}");
    }

    #[test]
    fn the_plan_rewrites_only_the_eligible_uris_and_binds_the_bytes_on_disk() {
        let apt = TempApt::new("plan");
        let legacy = "deb http://archive.ubuntu.com/ubuntu noble main universe\n# keep this comment\ndeb-src https://security.ubuntu.com/ubuntu noble-security main\n";
        apt.write("sources.list", legacy);
        let deb822 = "# noble\nTypes: deb\nURIs: http://archive.ubuntu.com/ubuntu\nSuites: noble noble-updates\nComponents: main\n";
        apt.write("sources.list.d/ubuntu.sources", deb822);
        let hosts = listed(&["archive.ubuntu.com", "mirror.example"]);
        let inventory = sources::inventory(&apt.0, &hosts, false);
        let plan = build_plan(
            &apt.0,
            &inventory,
            &hosts,
            &probed(MIRROR, verify::SignatureStatus::verified_for_test()),
            &[],
            plan::Platform::Ubuntu,
        )
        .expect("both inspected files have a rewritable URI")
        .expect("both inspected files are written");
        let plan::Authority::Mirror { uri, proof, .. } = plan.authority() else {
            panic!("an apply plan is authorized by its mirror");
        };
        assert_eq!(uri, MIRROR);
        assert_eq!(proof.seconds(), 1000);
        let targets: Vec<String> = plan
            .writes()
            .iter()
            .map(|w| w.target.relative().display().to_string())
            .collect();
        assert_eq!(targets, ["sources.list", "sources.list.d/ubuntu.sources"]);
        for write in plan.writes() {
            // The bytes the writer re-checks are the bytes this plan was computed from, read from
            // the real file rather than from the inventory's parse.
            let original = write.original.as_ref().expect("both files exist");
            assert_eq!(write.effect, plan::Effect::Replace);
            let new = String::from_utf8_lossy(&write.new_bytes).into_owned();
            assert!(new.contains(MIRROR), "{new}");
            assert!(!new.contains("archive.ubuntu.com"), "{new}");
            let on_disk = apt.read(&write.target.relative().display().to_string());
            assert_eq!(original.bytes, on_disk.as_bytes());
            // The writer compares the plan's state against `st_mode & 0o7777`; a mode that still
            // carried the file-type bits would make every file look changed and refuse the write.
            let meta = std::fs::symlink_metadata(apt.0.join(write.target.relative()))
                .expect("fixture metadata");
            assert_eq!(original.mode & !0o7777, 0);
            assert_eq!(original.mode, meta.mode() & 0o7777);
            assert_eq!(write.digest, crate::digest::sha256(&write.new_bytes));
        }
        // Building a plan writes nothing.
        let legacy_new = String::from_utf8_lossy(&plan.writes()[0].new_bytes).into_owned();
        assert!(
            legacy_new.contains("deb-src https://security.ubuntu.com/ubuntu noble-security main"),
            "{legacy_new}"
        );
        assert!(legacy_new.contains("# keep this comment"), "{legacy_new}");
        // The change the confirmation and --list show: the old URI and the new one per target,
        // and nothing else.
        assert_eq!(
            plan_changes(&apt.0, &inventory, &plan, Painter::plain()),
            [
                "  sources.list:1",
                "    - http://archive.ubuntu.com/ubuntu",
                "    + https://mirror.example/ubuntu/",
                "  sources.list.d/ubuntu.sources:2",
                "    - http://archive.ubuntu.com/ubuntu",
                "    + https://mirror.example/ubuntu/",
            ]
        );
        assert_eq!(apt.read("sources.list"), legacy);
        assert_eq!(apt.read("sources.list.d/ubuntu.sources"), deb822);
    }

    #[test]
    fn the_plan_creates_the_pop_os_security_source_without_an_original() {
        let apt = TempApt::new("pop");
        let system = "Types: deb\nURIs: http://apt.pop-os.org/ubuntu\nSuites: jammy jammy-security jammy-updates\nComponents: main\n";
        apt.write("sources.list.d/system.sources", system);
        let hosts = listed(&["apt.pop-os.org", "mirror.example"]);
        let inventory = sources::inventory(&apt.0, &hosts, true);
        let plan = build_plan(
            &apt.0,
            &inventory,
            &hosts,
            &probed(MIRROR, verify::SignatureStatus::verified_for_test()),
            &[],
            plan::Platform::PopOs,
        )
        .expect("the Pop!_OS split is planned")
        .expect("the Pop!_OS split is written");
        assert_eq!(plan.writes().len(), 2);
        let created = plan
            .writes()
            .iter()
            .find(|w| w.effect == plan::Effect::Create)
            .expect("the security source is a planned creation");
        assert_eq!(
            created.target.relative().display().to_string(),
            "sources.list.d/system-security.sources"
        );
        assert!(created.original.is_none());
        // Planned, never incidental: the file does not exist until the writer creates it.
        assert!(
            !apt.0
                .join("sources.list.d/system-security.sources")
                .exists()
        );
    }

    /// The `verified` column's whole job: a verified `-updates` `InRelease` is the only `yes`, and
    /// the writer's own gate agrees with the label it prints.
    #[test]
    fn signature_cell_is_yes_only_for_verified() {
        assert_eq!(
            signature_cell(&verify::SignatureStatus::verified_for_test()),
            "yes"
        );
        // `no` is a body that was readable and did not verify; `?` is verification that could not
        // run at all — no gpgv, no keyring, an oversized body, a timeout. Neither is a pass, and
        // neither label may read like one.
        assert_eq!(
            signature_cell(&verify::SignatureStatus::Invalid("bad".into())),
            "no"
        );
        assert_eq!(
            signature_cell(&verify::SignatureStatus::Unavailable("no gpgv".into())),
            "?"
        );
        // The words the recommendation and --verbose use say what the cell cannot.
        assert_eq!(
            signature_words(&verify::SignatureStatus::Invalid("bad".into())),
            "unverified (invalid signature)"
        );
        assert_eq!(
            signature_words(&verify::SignatureStatus::Unavailable("no gpgv".into())),
            "unverified (signature unavailable)"
        );
        // Only `yes` may authorize a write (SPEC: Freshness trust boundary). The writer's own gate
        // is `is_verified`, so this pins the labels to exactly what the writer grants: a `no` or a
        // `?` cell never reads as one it would accept.
        assert!(verify::SignatureStatus::verified_for_test().is_verified());
        assert!(!verify::SignatureStatus::Invalid("bad".into()).is_verified());
        assert!(!verify::SignatureStatus::Unavailable("no gpgv".into()).is_verified());
    }

    fn row<'a>(
        url: &'a str,
        lag_secs: i64,
        signature: &'a verify::SignatureStatus,
        as_cell: Option<&'a str>,
    ) -> Row<'a> {
        Row {
            url,
            updates_date: 1_000,
            lag_secs,
            throughput_bps: 1_200_000,
            latency_ms: 1235,
            signature,
            as_cell: as_cell.map(str::to_string),
            redirect_host: None,
        }
    }

    /// The same row with the one fact the default `notes` column carries. `--verbose` prints the
    /// redirect whole and the table prints it cut, and both read the same row.
    fn noted<'a>(mut row: Row<'a>, redirect_host: Option<&'a str>) -> Row<'a> {
        row.redirect_host = redirect_host;
        row
    }

    /// The AS column exists only when the run has AS data for at least one row: a table of
    /// `unknown` would read as "every lookup answered", which is exactly the silent failure the
    /// column used to have. When it does exist, every row carries a cell, so the columns stay
    /// aligned and a mirror without an answer says `unknown` rather than writing nothing. Only a
    /// `--verbose` run fills the column in at all (`table_rows`), so a default table has none.
    #[test]
    fn the_ranked_table_renders_the_as_column_only_with_as_data() {
        let ok = verify::SignatureStatus::verified_for_test();
        let without = ranked_rows(
            &[
                row("http://a.example/ubuntu", 0, &ok, None),
                row("http://b.example/ubuntu", 600, &ok, None),
            ],
            Painter::plain(),
        );
        assert_eq!(
            without,
            [
                "   #  mirror                                       behind      speed   latency  verified"
                    .to_string(),
                "   1  http://a.example/ubuntu                          0m   1.2 MB/s   1235 ms  yes"
                    .to_string(),
                "   2  http://b.example/ubuntu                         10m   1.2 MB/s   1235 ms  yes"
                    .to_string(),
            ]
        );
        let with = ranked_rows(
            &[
                row("http://a.example/ubuntu", 0, &ok, Some("12929 same")),
                row("http://b.example/ubuntu", 0, &ok, None),
            ],
            Painter::plain(),
        );
        assert_eq!(
            with,
            [
                "   #  mirror                                       behind      speed   latency         as  verified"
                    .to_string(),
                "   1  http://a.example/ubuntu                          0m   1.2 MB/s   1235 ms 12929 same  yes"
                    .to_string(),
                "   2  http://b.example/ubuntu                          0m   1.2 MB/s   1235 ms    unknown  yes"
                    .to_string(),
            ]
        );
    }

    /// The `notes` column: the redirect, compact and cut, and only when a shown row redirected — a
    /// plain table gains no empty column. The `-security` lag used to ride here and is a `--verbose`
    /// fact now (`Detail` prints it in full), so no default row carries `sec:`.
    #[test]
    fn the_notes_column_carries_the_redirect_and_only_when_present() {
        let ok = verify::SignatureStatus::verified_for_test();
        let plain = ranked_rows(
            &[row("http://a.example/ubuntu", 0, &ok, None)],
            Painter::plain(),
        );
        assert_eq!(
            plain[0],
            "   #  mirror                                       behind      speed   latency  verified"
        );
        assert_eq!(
            plain[1],
            "   1  http://a.example/ubuntu                          0m   1.2 MB/s   1235 ms  yes"
        );

        // A mirror that redirects to another host says which one, by default.
        let redirected = ranked_rows(
            &[noted(
                row("http://a.example/ubuntu", 0, &ok, None),
                Some("mirror2.example"),
            )],
            Painter::plain(),
        );
        assert_eq!(
            redirected[0],
            "   #  mirror                                       behind      speed   latency  verified  notes"
        );
        assert_eq!(
            redirected[1],
            "   1  http://a.example/ubuntu                          0m   1.2 MB/s   1235 ms  yes       redir:mirror2.example"
        );
        // The note starts under its own heading: `verified` is as wide as the heading word, so a
        // note does not drift left by the length of the cell before it.
        assert_eq!(redirected[0].find("notes"), redirected[1].find("redir:"));
    }

    /// One long host cannot wrap the table: the cell keeps the fact and cuts the name, ends the cut
    /// in `CUT_MARKER` so it cannot be read as a host of that name, and `--verbose` is where the
    /// whole name is printed.
    #[test]
    fn a_long_redirect_host_is_cut_and_verbose_prints_it_whole() {
        let ok = verify::SignatureStatus::verified_for_test();
        let long = "a-very-long-mirror-host.example.org";
        let cell = noted(row("http://a.example/ubuntu", 0, &ok, None), Some(long));
        assert_eq!(note_cell(&cell), Some("redir:a-very-long-mir~".to_string()));
        // The cut is bounded, so a run of long hostnames cannot widen the table without limit.
        let cut = note_cell(&cell).expect("a redirect is a note");
        assert_eq!(cut.len(), "redir:".len() + REDIR_HOST_MAX);

        // A host of exactly the limit is not cut, so it carries no marker: the marker means "cut"
        // and nothing else.
        let exact = "a".repeat(REDIR_HOST_MAX);
        assert_eq!(
            note_cell(&noted(
                row("http://a.example/ubuntu", 0, &ok, None),
                Some(&exact),
            )),
            Some(format!("redir:{exact}"))
        );
        // A non-ASCII host is cut on a character boundary, so it cannot panic, and still fits.
        // A multi-byte character that is not a Lithuanian letter: the CI English-only guard
        // rejects the Lithuanian alphabet in `*.rs`, and this test only needs a char boundary.
        let wide = "→".repeat(REDIR_HOST_MAX + 2);
        let wide_cell = note_cell(&noted(
            row("http://a.example/ubuntu", 0, &ok, None),
            Some(&wide),
        ))
        .expect("a redirect is a note");
        assert_eq!(wide_cell.chars().count(), "redir:".len() + REDIR_HOST_MAX);
        assert!(wide_cell.ends_with(CUT_MARKER), "{wide_cell}");

        // `--verbose` prints the same fact long, from the same row data.
        let mut details = std::collections::HashMap::new();
        details.insert(
            "http://a.example/ubuntu".to_string(),
            Detail {
                country: "Lithuania".to_string(),
                security_date: Some(400),
                security_lag: Some(778 * 60),
                redirected_to: Some(long.to_string()),
            },
        );
        let verbose = detail_section(
            &[cell],
            &details,
            &std::collections::HashMap::new(),
            Painter::plain(),
        );
        assert!(
            verbose
                .iter()
                .any(|l| l == &format!("     redirects to {long}")),
            "{verbose:?}"
        );
        // The `-security` lag moved here with the note: printed in full, in minutes, and never in the
        // table's `sec:` shorthand.
        assert!(
            verbose.iter().any(|l| l.contains("778m lag")),
            "{verbose:?}"
        );
        assert!(
            !verbose.iter().any(|l| l.contains("sec:")),
            "the shorthand is the table's, and the table no longer prints it: {verbose:?}"
        );
    }

    /// The `-updates` fixture: a real signed `InRelease`, so the probe path parses a real body.
    const UPDATES_INRELEASE: &[u8] =
        include_bytes!("../tests/fixtures/signed/noble-updates-InRelease");
    /// A `-security` body whose `Date` is 6 h 09 m 30 s behind the fixture's, so its lag is a real
    /// number instead of one the test wrote into a `Row`.
    const SECURITY_INRELEASE: &[u8] =
        b"-----BEGIN PGP SIGNED MESSAGE-----\nHash: SHA512\n\nOrigin: Ubuntu\nDate: Thu, 12 Nov 2026  2:19:32 UTC\n";

    /// One mirror answering every pocket a probe asks for. `http::Canned` always ends where it
    /// started, so a redirect (`docs/spec/pipeline.md` step 7) can only come from a fake that owns the `-updates`
    /// final URL.
    struct Mirror {
        security: Option<&'static [u8]>,
        sample: Vec<u8>,
        updates_final: Option<String>,
    }

    fn answered(body: &[u8], final_url: String) -> http::Fetched {
        http::Fetched {
            body: body.to_vec(),
            elapsed: std::time::Duration::from_millis(50),
            ttfb: std::time::Duration::from_millis(5),
            final_url,
        }
    }

    impl http::Fetch for Mirror {
        fn get(
            &self,
            url: &str,
            _max: u64,
            _range: Option<(u64, u64)>,
        ) -> Result<http::Fetched, http::HttpError> {
            if url.ends_with("-updates/InRelease") {
                let final_url = self
                    .updates_final
                    .clone()
                    .unwrap_or_else(|| url.to_string());
                return Ok(answered(UPDATES_INRELEASE, final_url));
            }
            if url.ends_with("-security/InRelease") {
                return match self.security {
                    Some(body) => Ok(answered(body, url.to_string())),
                    None => Err(http::HttpError::Status(404, url.to_string())),
                };
            }
            if url.ends_with("Packages.xz") {
                return Ok(answered(&self.sample, url.to_string()));
            }
            Err(http::HttpError::Status(404, url.to_string()))
        }
    }

    /// Both reports for one probe result, through the wiring the run uses: `probe` → `detail_of` →
    /// `table_rows` → `ranked_rows` for the default table, and `detail_section` over the same rows
    /// for the `--verbose` run.
    fn reports_for(
        outcome: &probe::Outcome,
        reference_security: Option<i64>,
    ) -> (Vec<String>, Vec<String>) {
        let details = std::collections::HashMap::from([(
            outcome.url.clone(),
            detail_of(reference_security, "Lithuania", outcome),
        )]);
        let no_as: std::collections::HashMap<String, ResolvedAs> = std::collections::HashMap::new();
        let ranked = [fresh::Probed {
            url: outcome.url.clone(),
            updates_date: outcome.updates_date,
            verified_updates: outcome.verified_updates,
            lag_secs: 0,
            throughput_bps: outcome.throughput_bps,
            latency_ms: outcome.latency_ms,
            same_as: false,
            signature: outcome.updates_signature.clone(),
        }];
        let table = ranked_rows(
            &table_rows(&ranked, &details, &no_as, None, 5, false),
            Painter::plain(),
        );
        let rows = table_rows(&ranked, &details, &no_as, None, 5, true);
        let detail = detail_section(&rows, &details, &no_as, Painter::plain());
        (table, detail)
    }

    /// The table's `notes` cell and `Detail`'s `-security` line are filled from the run's own probe
    /// result, not from a `Row` a test built: the redirect reaches the default table here, and the
    /// `-security` date and lag reach the `--verbose` one, and neither appears when the mirror served
    /// neither. Cutting this test off from the probe is what let the two facts regress silently, so
    /// it stays on the real path.
    #[test]
    fn the_notes_come_from_the_probe_result() {
        let mut sample = vec![0u8; 70_000];
        sample[..6].copy_from_slice(&[0xFD, b'7', b'z', b'X', b'Z', 0]);

        let redirecting = Mirror {
            security: Some(SECURITY_INRELEASE),
            sample: sample.clone(),
            updates_final: Some(
                "http://mirror2.example/ubuntu/dists/noble-updates/InRelease".to_string(),
            ),
        };
        let outcome = probe::probe(&redirecting, "http://a.example/ubuntu", "noble", "amd64")
            .expect("the fake answers every pocket the probe asks for");
        let security_date = fresh::release_date_tolerant(
            std::str::from_utf8(SECURITY_INRELEASE).expect("the body is ascii"),
        )
        .expect("-security has a parsable Date");
        let lag = (outcome.updates_date - security_date) / 60;
        let (table, detail) = reports_for(&outcome, Some(outcome.updates_date));
        assert!(
            table[0].contains("notes"),
            "the notes column is missing: {table:?}"
        );
        assert!(
            table[1].contains("redir:mirror2.example"),
            "the redirect is missing: {table:?}"
        );
        // The `-security` lag is `--verbose`'s: the default row carries no `sec:`, and the detail
        // line carries the same number the probe saw, on the pocket nobody writes from.
        assert!(
            !table[1].contains("sec:"),
            "the -security lag is not a default fact: {table:?}"
        );
        assert!(
            detail.iter().any(|l| l.contains(&format!(
                "-security: {}, {lag}m lag",
                utc_stamp(security_date)
            ))),
            "the -security date and lag are missing from --verbose: {detail:?}"
        );

        // The same mirror without a `-security` pocket and without a redirect: no notes column, no
        // token that would read as one, and a detail line that says the pocket was not served.
        let quiet = Mirror {
            security: None,
            sample,
            updates_final: None,
        };
        let outcome = probe::probe(&quiet, "http://a.example/ubuntu", "noble", "amd64")
            .expect("the fake answers every pocket the probe asks for");
        assert_eq!(
            (outcome.security_date, outcome.redirected_to.clone()),
            (None, None)
        );
        let (table, detail) = reports_for(&outcome, Some(outcome.updates_date));
        assert!(!table[0].contains("notes"), "{table:?}");
        assert!(
            !table[1].contains("sec:") && !table[1].contains("redir:"),
            "{table:?}"
        );
        assert!(
            detail.iter().any(|l| l.contains("-security: no InRelease")),
            "{detail:?}"
        );
    }

    /// The table is a terminal table, so its width is pinned: one column that grows turns every row
    /// into a wrapped row. Measured on the shapes the default report prints, each with the longest
    /// fact its cells can carry: a `--no-geo` row (no AS column — what the 44-column mirror column
    /// was sized for), a row with a note, a `--verbose` row with an AS cell, and the widest row this
    /// report can produce (a `?` cell, an AS cell and a full-length redirect). The widest row adds up
    /// as `6 prefix, 44 mirror, 1, 6 behind, 1, 10 speed, 1, 9 latency, 1, 10 as, 2, 8 verified, 2,
    /// 22 notes`, which is 123 columns; the redirect host is the only cell that can grow with input,
    /// and `REDIR_HOST_MAX` is what bounds it, so the `notes` column costs a fixed 24 columns instead
    /// of an unbounded amount. The two renamed words are why the numeric field is six wide and the
    /// cell eight: `behind` is one column past `lag` and `verified` five past `sig`, and a heading
    /// wider than its field drifts every column after it. Reaching 80 would mean dropping the full
    /// mirror URL (which the container matrix anchors on) or one of the numeric columns — a layout
    /// decision, not a note-column one.
    #[test]
    fn the_ranked_table_width_is_pinned() {
        let ok = verify::SignatureStatus::verified_for_test();
        let bad = verify::SignatureStatus::Unavailable("no gpgv".into());
        let url = "http://lt.archive.ubuntu.com/ubuntu";
        let longest_note = "a-very-long-mirror-host.example.org";
        let width = |rows: &[Row]| {
            ranked_rows(rows, Painter::plain())
                .iter()
                .map(|line| line.chars().count())
                .max()
                .unwrap_or(0)
        };
        let no_as = width(&[row(url, 0, &ok, None)]);
        let a_note = width(&[noted(row(url, 0, &ok, None), Some(longest_note))]);
        let with_as = width(&[row(url, 0, &ok, Some("12929 same"))]);
        let widest = width(&[noted(
            row(url, 10_080 * 60, &bad, Some("12929 diff")),
            Some(longest_note),
        )]);
        assert_eq!((no_as, a_note, with_as, widest), (88, 112, 99, 123));
    }

    /// `--help` is where the table's shorthand is defined: without the column words a reader cannot
    /// tell freshness from latency, without the `yes`/`no`/`?` mapping the `verified` cell is a guess
    /// about a write, without the token name the `notes` column is unreadable, and without the
    /// pointer a reader cannot find the cut host again.
    #[test]
    fn the_help_defines_the_table_columns() {
        for column in ["behind", "latency", "verified"] {
            assert!(HELP.contains(column), "{column} is not in --help: {HELP}");
        }
        assert!(HELP.contains("yes = gpgv accepted it"), "{HELP}");
        assert!(HELP.contains("? = verification could not run"), "{HELP}");
        assert!(HELP.contains("notes"), "{HELP}");
        assert!(HELP.contains("redir:<host>"), "{HELP}");
        assert!(HELP.contains("cut"), "{HELP}");
        assert!(HELP.contains("ends in ~"), "{HELP}");
        assert!(HELP.contains("--verbose"), "{HELP}");
        // The rule that only a verified InRelease may authorize a write stays where it was, in the
        // table's own new words: `no` and `?` never do either, and the help says so.
        assert!(HELP.contains("Only yes may authorize a write"), "{HELP}");
        assert!(HELP.contains("no and ? never do"), "{HELP}");
        assert!(
            !HELP.contains("only ok"),
            "`ok` is not a cell value: {HELP}"
        );
    }

    /// `--help` promises only what the binary prints. It promised "the alternatives when the run has
    /// any" and no code path printed one: an alternative mirror is another **checked** mirror, written
    /// as a `# alternative:` comment, and a non-interactive run checks exactly one, so it has none to
    /// print — the promise belongs to the TUI and to no line of this report (GLOSSARY: Alternative
    /// mirror; docs/spec/output.md). The confirmation's own test is what proves the report prints none.
    #[test]
    fn the_help_promises_no_alternatives_the_report_never_prints() {
        assert!(
            HELP.contains("--verbose adds the proof behind these words"),
            "{HELP}"
        );
        assert!(!HELP.contains("alternative"), "{HELP}");
    }

    /// "N of M usable" counts what is shown against what survived, and the legend underneath states
    /// one clause per column that needs one, in the columns' own words (docs/spec/output.md): without it
    /// `behind` has no baseline and `latency` could be read as freshness.
    #[test]
    fn the_ranked_title_counts_what_is_shown() {
        assert_eq!(
            ranked_title(3, 12, 7, Painter::plain()),
            "Ranked — 3 of 12 usable, 7 rejected            behind = -updates age vs freshest · latency = round trip · verified = InRelease signature"
        );
    }

    /// The one line under the table: only in a `--verbose` run, only when no row has AS data, and it
    /// names the run's own reason rather than a bare `unknown`. The default table has no AS column, so
    /// it has no gap to explain and gets no note.
    #[test]
    fn the_as_note_appears_only_when_no_row_has_as_data() {
        let ok = verify::SignatureStatus::verified_for_test();
        assert_eq!(as_note(&[], Some("whatever"), true), None);
        assert_eq!(
            as_note(
                &[row("http://a.example/ubuntu", 0, &ok, Some("12929 same"))],
                Some("x"),
                true
            ),
            None
        );
        assert_eq!(
            as_note(&[row("http://a.example/ubuntu", 0, &ok, None)], Some("Team Cymru names no AS for 192.0.2.1: no AS data for this address"), true),
            Some("note: AS data unavailable (Team Cymru names no AS for 192.0.2.1: no AS data for this address)".to_string())
        );
        // No reason was kept (nothing was ever asked): the note still says so, it does not vanish.
        assert_eq!(
            as_note(&[row("http://a.example/ubuntu", 0, &ok, None)], None, true),
            Some("note: AS data unavailable (no AS lookup answered)".to_string())
        );
        // The default report never prints an AS column, so it never explains its absence either.
        assert_eq!(
            as_note(&[row("http://a.example/ubuntu", 0, &ok, None)], None, false),
            None
        );
    }

    /// Nothing was rejected, so there is no `Rejected — 0` heading: a section with nothing to say
    /// prints nothing at all, no heading and no `0` count (docs/spec/output.md).
    #[test]
    fn a_report_with_no_rejection_prints_no_rejected_heading() {
        assert!(rejected_lines(&[], false, Painter::plain()).is_empty());
        assert!(rejected_lines(&[], true, Painter::plain()).is_empty());
        // The report it feeds gains no line and no gap for it: `Report::block` skips an empty section,
        // so nothing needs a case here.
        let mut report = Report::default();
        report.line("apt-scout 0.1.0 · Ubuntu 24.04 (noble)".to_string());
        report.block(rejected_lines(&[], false, Painter::plain()));
        assert_eq!(report.0, ["apt-scout 0.1.0 · Ubuntu 24.04 (noble)"]);
    }

    /// The recommendation's reason carries every fact docs/spec/cli.md asks for in it, in the table's own
    /// words for the two numbers, and never a second spelling of the same fact — the signature
    /// included: the default line names the column and its cell, and the exact status is `--verbose`'s
    /// (docs/spec/output.md).
    #[test]
    fn the_recommendation_carries_country_behind_latency_and_signature() {
        let best = probed(MIRROR, verify::SignatureStatus::verified_for_test());
        // The default line: no AS, because the AS the tie-break used is proof of how the ranking was
        // audited, not a fact a person choosing a mirror acts on, and the signature in the table's
        // own words (docs/spec/output.md).
        assert_eq!(
            recommendation(
                &best,
                "Lithuania",
                Some("12929 same"),
                false,
                Painter::plain()
            ),
            "  https://mirror.example/ubuntu/ — freshest, verified yes, Lithuania, 0m behind, 1.0 MB/s, 10 ms latency"
        );
        // The same mirror under --verbose names the AS the tie-break used: the bare match word
        // cannot be checked against the table. Every fact of the default line is still there, in the
        // same words.
        assert_eq!(
            recommendation(
                &best,
                "Lithuania",
                Some("12929 same"),
                true,
                Painter::plain()
            ),
            "  https://mirror.example/ubuntu/ — freshest, verified yes, Lithuania, AS 12929 same, 0m behind, 1.0 MB/s, 10 ms latency"
        );
        // A mirror one generation behind says so instead of claiming to be the freshest.
        let mut lagging = best;
        lagging.lag_secs = 6 * 3600;
        assert_eq!(
            recommendation(&lagging, "Lithuania", None, false, Painter::plain()),
            "  https://mirror.example/ubuntu/ — closest, verified yes, Lithuania, 360m behind, 1.0 MB/s, 10 ms latency"
        );
        assert_eq!(
            recommendation(&lagging, "Lithuania", None, true, Painter::plain()),
            "  https://mirror.example/ubuntu/ — closest, verified yes, Lithuania, AS unknown, 360m behind, 1.0 MB/s, 10 ms latency"
        );
    }

    /// The default recommendation speaks the table's word for the signature and never the exact
    /// status: a mirror whose check could not run reads `verified ?` and one whose signature was
    /// invalid reads `verified no`, while the phrases that say *why* stay `--verbose`'s
    /// (`docs/spec/output.md`).
    /// Without this the default line printed the same `unverified (…)` text `Detail` does.
    #[test]
    fn the_default_recommendation_says_the_tables_word_never_the_proof() {
        let unchecked = &verify::SignatureStatus::Unavailable("no gpgv in this image".into());
        let invalid = &verify::SignatureStatus::Invalid("altered".into());
        let line = |status: &verify::SignatureStatus, verbose: bool| {
            recommendation(
                &probed(MIRROR, status.clone()),
                "Lithuania",
                None,
                verbose,
                Painter::plain(),
            )
        };
        assert_eq!(
            line(unchecked, false),
            "  https://mirror.example/ubuntu/ — freshest, verified ?, Lithuania, 0m behind, 1.0 MB/s, 10 ms latency"
        );
        assert_eq!(
            line(invalid, false),
            "  https://mirror.example/ubuntu/ — freshest, verified no, Lithuania, 0m behind, 1.0 MB/s, 10 ms latency"
        );
        // The cell word is the table's: the same three words, in the same order as the column.
        assert_eq!(
            [
                unchecked,
                invalid,
                &verify::SignatureStatus::verified_for_test()
            ]
            .map(signature_cell),
            ["?", "no", "yes"]
        );
        // Not one reason in either default line, and both in the `--verbose` ones, each after the
        // cell it explains: `--verbose` adds the proof, it never replaces the word the table uses.
        for (status, cell, reason) in [
            (unchecked, "?", "signature unavailable"),
            (invalid, "no", "invalid signature"),
        ] {
            let plain = line(status, false);
            assert!(!plain.contains(reason), "the proof leaked: {plain}");
            assert!(!plain.contains("unverified"), "the proof leaked: {plain}");
            let verbose = line(status, true);
            assert!(
                verbose.contains(&format!("verified {cell} ({reason})")),
                "{status:?}: {verbose}"
            );
        }
    }

    /// `-v` adds to the default report instead of replacing any part of it (docs/spec/output.md). The two
    /// renderings are compared to each other, never each to a copy of itself. A `--verbose` run
    /// printed `freshest verified` where the default printed `freshest, verified yes`, so the cell's
    /// value and the comma that separates the freshness word from it were replaced rather than added
    /// to; both checks below fail on that shape.
    #[test]
    fn the_verbose_recommendation_keeps_every_word_of_the_default_one() {
        /// The words of a line, with the commas the sentence puts between facts cut off: where a
        /// fact is added, the commas around it move, and that is not a word changing.
        fn words(line: &str) -> Vec<&str> {
            line.split_whitespace()
                .map(|word| word.trim_end_matches(','))
                .collect()
        }
        /// Every word of `kept` appears in `line`, in the order `kept` has them.
        fn keeps_in_order(kept: &[&str], line: &[&str]) -> bool {
            let mut rest = line.iter();
            kept.iter().all(|word| rest.any(|next| next == word))
        }
        for status in [
            verify::SignatureStatus::verified_for_test(),
            verify::SignatureStatus::Invalid("altered".into()),
            verify::SignatureStatus::Unavailable("no gpgv in this image".into()),
        ] {
            let best = probed(MIRROR, status.clone());
            let plain = recommendation(
                &best,
                "Lithuania",
                Some("12929 same"),
                false,
                Painter::plain(),
            );
            let verbose = recommendation(
                &best,
                "Lithuania",
                Some("12929 same"),
                true,
                Painter::plain(),
            );
            // Not one word of the default line is lost, and none is reordered. The cell's value is
            // the word `freshest verified` dropped.
            assert!(
                keeps_in_order(&words(&plain), &words(&verbose)),
                "a default word is missing from the verbose line for {status:?}:\n{plain}\n{verbose}"
            );
            // Nor does the seam it was replaced at move: the freshness word, then a comma, then the
            // column's word and its cell, in both lines.
            let seam = format!("freshest, verified {}", signature_cell(&status));
            assert!(plain.contains(&seam), "{plain}");
            assert!(verbose.contains(&seam), "{verbose}");
            // The one fact it adds, added where the default line keeps its country.
            assert!(verbose.contains(", AS 12929 same"), "{verbose}");
            assert_ne!(
                plain, verbose,
                "a `--verbose` line that added nothing is not the proof: {verbose}"
            );
        }
    }

    /// The rejected section is grouped: a count in the header, one line per reason, the numbers a
    /// stale mirror needs, and a reason that caught one host still prints its line.
    #[test]
    fn rejected_mirrors_are_grouped_by_reason_with_a_count() {
        let rejected = vec![
            Rejected {
                host: "mirror.b.example".into(),
                kind: Reject::NotFound,
                why:
                    "http://mirror.b.example/ubuntu/dists/noble-updates/InRelease answered HTTP 404"
                        .into(),
            },
            Rejected {
                host: "mirror.a.example".into(),
                kind: Reject::NotFound,
                why:
                    "http://mirror.a.example/ubuntu/dists/noble-updates/InRelease answered HTTP 404"
                        .into(),
            },
            Rejected {
                host: "mirror.c.example".into(),
                kind: Reject::NoDate,
                why: "no Date".into(),
            },
            Rejected {
                host: "mirror.e.example".into(),
                kind: Reject::Stale(162 * 3600),
                why: "stale: 162 h behind the freshest date; the limit is 24 h".into(),
            },
            Rejected {
                host: "mirror.d.example".into(),
                kind: Reject::Unreachable,
                why: "cannot reach http://mirror.d.example/ubuntu: connection refused".into(),
            },
        ];
        assert_eq!(
            rejected_section(&rejected, Painter::plain()),
            [
                "Rejected — 5",
                "  404                2  mirror.b.example, mirror.a.example",
                "  no Date header     1  mirror.c.example",
                "  stale              1  mirror.e.example (162 h)",
                "  unreachable        1  mirror.d.example",
            ]
        );
        // --verbose trades the groups for each mirror's own line and its full reason.
        let verbose = rejected_detail(&rejected, Painter::plain());
        assert_eq!(verbose.len(), rejected.len() + 1);
        assert!(
            verbose.iter().any(|l| l.contains("mirror.a.example")
                && l.contains("404")
                && l.contains("answered HTTP 404")),
            "{verbose:?}"
        );
        assert!(
            verbose.iter().any(|l| l.contains("mirror.e.example")
                && l.contains("stale")
                && l.contains("162 h behind")),
            "{verbose:?}"
        );
    }

    /// Each class of reason carries its own count, which is the reading docs/spec/output.md and the man
    /// page promise: "how many mirrors failed *this way*". The expectation is derived from this
    /// test's input — the labels spelled out here, the hosts it hands over and the number it counts
    /// off them, in the host order it saw them — so no rendered line is copied from a run, a count
    /// that is dropped changes its line, and a class that printed a neighbour's count or hosts fails
    /// instead of reading as plausible. The counts are 3, 2 and 1 on purpose: equal counts would let
    /// a swap pass.
    #[test]
    fn each_rejected_class_line_carries_the_count_of_its_own_hosts() {
        let input: [(&str, Reject, &[&str]); 3] = [
            // The order the section prints them in: by class, hosts in the order they came.
            (
                "404",
                Reject::NotFound,
                &["mirror.b.example", "mirror.a.example", "mirror.c.example"],
            ),
            ("no Date header", Reject::NoDate, &["mirror.f.example"]),
            (
                "unreachable",
                Reject::Unreachable,
                &["mirror.d.example", "mirror.e.example"],
            ),
        ];
        let mut rejected = Vec::new();
        for (_, kind, hosts) in &input {
            for host in *hosts {
                rejected.push(Rejected {
                    host: (*host).to_string(),
                    kind: kind.to_owned(),
                    why: format!("{host} was rejected"),
                });
            }
        }
        let total: usize = input.iter().map(|(_, _, hosts)| hosts.len()).sum();
        let mut expected = vec![format!("Rejected — {total}")];
        for (label, _, hosts) in &input {
            expected.push(format!(
                "  {label:<17}{count:>3}  {hosts}",
                count = hosts.len(),
                hosts = hosts.join(", ")
            ));
        }
        assert_eq!(rejected_section(&rejected, Painter::plain()), expected);
    }

    /// The classifier reads the real error values the probe and the date parser produce, so a
    /// rewording there fails here instead of quietly becoming one big "other" group.
    #[test]
    fn a_probe_failure_is_grouped_by_what_went_wrong() {
        let url = "http://m.example/ubuntu/dists/noble-updates/InRelease".to_string();
        let cases = [
            (
                probe::ProbeError::Unreachable(http::HttpError::Status(404, url.clone())),
                "404",
            ),
            (
                probe::ProbeError::Unreachable(http::HttpError::Status(403, url.clone())),
                "HTTP 403",
            ),
            (
                probe::ProbeError::Unreachable(http::HttpError::Transport(
                    "connection refused".into(),
                    url.clone(),
                )),
                "unreachable",
            ),
            (
                probe::ProbeError::Unreachable(http::HttpError::TooLarge(524_288, url.clone())),
                "oversized InRelease",
            ),
            (
                probe::ProbeError::BadSample("not xz".into()),
                "no speed sample",
            ),
            (
                probe::ProbeError::BadUpdates(format!("{url}: {}", fresh::DateError::NoDateHeader)),
                "no Date header",
            ),
            (
                probe::ProbeError::BadUpdates(format!(
                    "{url}: {}",
                    fresh::DateError::NotCleartextSigned
                )),
                "no usable InRelease",
            ),
        ];
        for (error, label) in cases {
            assert_eq!(rejection(&error).label(), label, "{error}");
        }
        assert_eq!(Reject::Stale(3600).label(), "stale");
        assert_eq!(Reject::Crashed.label(), "probe crashed");
    }

    /// A URL with no host never reaches a resolver, so the failure reason is deterministic and the
    /// first one (by URL) is the one reported. No network is touched.
    #[test]
    fn an_as_lookup_failure_keeps_its_reason() {
        let (resolved, reason) = resolve_mirror_asns(&["not-a-url".to_string()], false);
        assert!(resolved.is_empty());
        let reason = reason.expect("a failed lookup must leave a reason");
        assert!(reason.contains("not-a-url"), "{reason}");
        assert!(reason.contains("no http(s) host"), "{reason}");
    }

    fn resolved(asn: &str) -> ResolvedAs {
        ResolvedAs {
            ip: "192.0.2.1".parse().expect("a literal address"),
            asn: asn.to_string(),
            name: None,
        }
    }

    /// `--verbose` names are a pass of their own, with a budget that only a name can spend: spent
    /// out, no name is even asked for and every AS answer stands exactly as it was. This is what
    /// keeps `--verbose` from changing which mirror has an AS, and therefore from changing a group
    /// or a rank.
    #[test]
    fn verbose_names_cannot_take_an_as_answer_with_them() {
        let mut answers = std::collections::HashMap::from([
            ("http://a.example".to_string(), resolved("12929")),
            ("http://b.example".to_string(), resolved("64500")),
        ]);
        let before = answers
            .iter()
            .map(|(url, resolved)| (url.clone(), resolved.asn.clone()))
            .collect::<Vec<_>>();

        // No name may be asked for once the name budget is gone.
        attach_names(&mut answers, Duration::ZERO, |_| {
            panic!("a name was asked for after the budget")
        });
        assert!(answers.values().all(|resolved| resolved.name.is_none()));

        // A generous budget fills both names, and a name that Cymru does not know leaves `None`.
        attach_names(&mut answers, Duration::from_secs(30), |asn| {
            (asn == "12929").then(|| "TELEKOM SLOVENIJE".to_string())
        });
        assert_eq!(
            answers["http://a.example"].name.as_deref(),
            Some("TELEKOM SLOVENIJE")
        );
        assert!(answers["http://b.example"].name.is_none());

        // Whatever the names did, every AS number is the one the AS pass recorded.
        for (url, asn) in before {
            assert_eq!(answers[&url].asn, asn, "{url}");
        }
    }

    /// `2026-11-12 08:29 UTC` is what a reader needs; the round trip pins it to the same civil
    /// arithmetic the freshness parser uses.
    #[test]
    fn utc_stamps_round_trip_through_the_date_parser() {
        let text = "Thu, 12 Nov 2026  8:29:02 UTC";
        let secs = fresh::parse_date(text).expect("the fixture parses");
        assert_eq!(utc_stamp(secs), "2026-11-12 08:29 UTC");
        assert_eq!(utc_stamp(0), "1970-01-01 00:00 UTC");
        assert_eq!(utc_stamp(1_700_000_000), "2023-11-14 22:13 UTC");
    }

    /// The Sources section is the inventory, one line per file and per URI, with the reason a URI
    /// is skipped (docs/spec/apply.md). A host another country's Launchpad entry names is `rewrite`, a
    /// listed host at a path outside the listed tree is `skip`, while the PPA and `-security` lines
    /// keep their own reasons.
    #[test]
    fn the_sources_section_escapes_every_row_kind_it_can_print() {
        let root = Path::new("/etc/apt");
        let esc = "\u{1b}[2J";
        let file = Path::new("/etc/apt/sources.list.d/one.list");
        let mut inventory = sources::Inventory {
            files: vec![sources::FileReport {
                path: Path::new("/etc/apt/sources.list.d/bad").join(format!("utf8{}.list", esc)),
                issue: Some(format!("not valid UTF-8{}", esc)),
                entries: vec![sources::Entry {
                    file: file.to_path_buf(),
                    line: 7,
                    format: sources::Format::Legacy,
                    enabled: true,
                    suites: vec![],
                    uris: vec![],
                    rewritable: vec![],
                    issue: Some(format!("no URI{}", esc)),
                }],
            }],
        };
        let third = Path::new("/etc/apt/sources.list.d").join(format!("three{}.list", esc));
        inventory.files.push(sources::FileReport {
            path: third.to_path_buf(),
            issue: None,
            entries: vec![sources::Entry {
                file: third.to_path_buf(),
                line: 9,
                format: sources::Format::Legacy,
                enabled: true,
                suites: vec![],
                uris: vec![],
                rewritable: vec![],
                issue: Some(format!("no URI{}", esc)),
            }],
        });
        let second = Path::new("/etc/apt/sources.list.d").join(format!("two{}.list", esc));
        inventory.files.push(sources::FileReport {
            path: second.to_path_buf(),
            issue: None,
            entries: vec![
                sources::Entry {
                    file: second.to_path_buf(),
                    line: 1,
                    format: sources::Format::Legacy,
                    enabled: true,
                    suites: vec![],
                    uris: vec![format!("http://m.example{}/ubuntu", esc)],
                    rewritable: vec![true],
                    issue: None,
                },
                sources::Entry {
                    file: second.to_path_buf(),
                    line: 2,
                    format: sources::Format::Legacy,
                    enabled: true,
                    suites: vec![],
                    uris: vec![format!("https://ppa.example{}/ubuntu", esc)],
                    rewritable: vec![false],
                    issue: Some(format!("third-party mirror{}", esc)),
                },
            ],
        });
        let fourth = Path::new("/etc/apt/sources.list.d").join(format!("four{}.list", esc));
        inventory.files.push(sources::FileReport {
            path: fourth,
            issue: None,
            entries: vec![],
        });
        let lines = sources_section(root, &inventory, Painter::plain());
        assert_no_control(&lines);
    }

    #[test]
    fn the_sources_section_lists_every_file_entry_and_reason() {
        let apt = TempApt::new("sources-section");
        apt.write(
            "sources.list",
            "deb http://archive.ubuntu.com/ubuntu noble main\ndeb http://ubuntu.uib.no/archive/ noble-updates main\ndeb https://security.ubuntu.com/ubuntu noble-security main\ndeb https://ppa.example/ubuntu noble main\ndeb http://ubuntu.uib.no/debian trixie main\n",
        );
        apt.write("sources.list.d/empty.list", "# nothing active\n");
        std::fs::write(apt.0.join("sources.list.d/bad.list"), [0xff, 0xfe]).expect("fixture file");
        // `ubuntu.uib.no` is a Norwegian mirror listed at `/archive/`: a run in another country still
        // recognizes its Ubuntu tree, and only that tree.
        let hosts = vec![
            sources::MirrorRoot {
                host: "archive.ubuntu.com".to_string(),
                path: "/".to_string(),
            },
            sources::MirrorRoot {
                host: "mirror.example".to_string(),
                path: "/".to_string(),
            },
            sources::MirrorRoot {
                host: "ubuntu.uib.no".to_string(),
                path: "/archive/".to_string(),
            },
        ];
        let inventory = sources::inventory(&apt.0, &hosts, false);
        let lines = sources_section(&apt.0, &inventory, Painter::plain());
        // The title names the root, so the list itself carries only paths relative to it.
        assert!(lines[0].starts_with("Sources"), "{lines:?}");
        assert_eq!(
            &lines[1..],
            [
                "  sources.list                              rewrite  line 1  archive.ubuntu.com",
                "  sources.list                              rewrite  line 2  ubuntu.uib.no",
                "  sources.list                              skip     line 3  security.ubuntu.com — security suite is never rewritten",
                "  sources.list                              skip     line 4  ppa.example — URI 'https://ppa.example/ubuntu' is not an official Ubuntu archive mirror",
                "  sources.list                              skip     line 5  ubuntu.uib.no — URI 'http://ubuntu.uib.no/debian' is not an official Ubuntu archive mirror",
                "  sources.list.d/bad.list                   skip     file is not valid UTF-8; skipped without changes",
                "  sources.list.d/empty.list                 no active entries",
            ]
        );
    }

    /// The header says which country won and where the answer came from; a run whose reference was
    /// unreachable says that instead of pretending it had one. The server's AS is `--verbose`'s, so
    /// the default line keeps `mirrors:` and `reference:` and nothing else (docs/spec/output.md).
    #[test]
    fn the_header_names_the_release_country_and_reference() {
        assert_eq!(
            header_identity(
                "0.1.0",
                "Ubuntu 24.04 (noble)",
                "United States",
                "--country",
                Painter::plain(),
            ),
            "apt-scout 0.1.0 · Ubuntu 24.04 (noble) · country: United States (--country)"
        );
        let reference = probe::Reference {
            updates: 1_000,
            verified_updates: Some(vd("Thu, 01 Jan 1970 00:16:40 UTC")),
            updates_signature: verify::SignatureStatus::verified_for_test(),
            security: None,
        };
        assert_eq!(
            header_context(Some("AS12929"), "Launchpad", Some(&reference), true),
            "server AS12929 · mirrors: Launchpad · reference: archive.ubuntu.com (verified)"
        );
        assert_eq!(
            header_context(Some("AS12929"), "Launchpad", Some(&reference), false),
            "mirrors: Launchpad · reference: archive.ubuntu.com (verified)"
        );
        assert_eq!(
            header_context(None, "mirrors.ubuntu.com (unverified)", None, true),
            "server AS unknown · mirrors: mirrors.ubuntu.com (unverified) · reference: newest mirror date (archive.ubuntu.com unreachable)"
        );
        assert_eq!(
            header_context(None, "mirrors.ubuntu.com (unverified)", None, false),
            "mirrors: mirrors.ubuntu.com (unverified) · reference: newest mirror date (archive.ubuntu.com unreachable)"
        );
    }

    /// A fact string reaches the panel with every control character replaced, at the one place that
    /// builds it. A later renderer cannot forget what it never had to do (`docs/threat-model.md`, A10).
    #[test]
    fn detail_facts_replaces_a_control_character_in_every_field_it_carries() {
        let ok = verify::SignatureStatus::verified_for_test();
        let rows = [row(
            "http://a.example/\u{1b}[31mubuntu",
            0,
            &ok,
            Some("same"),
        )];
        let mut resolved = std::collections::HashMap::new();
        resolved.insert(
            "http://a.example/\u{1b}[31mubuntu".to_string(),
            ResolvedAs {
                ip: "192.0.2.10".parse().expect("a fixture address"),
                asn: "AS12929".to_string(),
                name: Some("EX\u{1b}[2JAMPLE".to_string()),
            },
        );
        let mut details = std::collections::HashMap::new();
        details.insert(
            "http://a.example/\u{1b}[31mubuntu".to_string(),
            Detail {
                country: "Uni\u{1b}[1mted".to_string(),
                security_date: Some(0),
                security_lag: Some(0),
                redirected_to: Some("mirror\u{1b}[0m2.example".to_string()),
            },
        );
        let facts = detail_facts(
            &rows[0],
            details.get(rows[0].url),
            resolved.get(rows[0].url),
        );
        for value in [
            &facts.url,
            &facts.place,
            &facts.as_label,
            facts.redirect.as_ref().expect("a fixture redirect"),
        ] {
            assert!(
                !value.chars().any(char::is_control),
                "a control character survived: {value}"
            );
            assert!(
                value.contains("\\x1b"),
                "the replacement is invisible: {value}"
            );
        }
    }

    /// `DetailFacts` is escaped as a set, not field by field: the hostile mirror reaches every arm
    /// of `detail_facts`, and the destructuring names every field with no `..`, so a field added
    /// later that nobody escaped stops this test compiling (`docs/threat-model.md`, A10).
    #[test]
    fn every_detail_facts_field_is_control_free_for_a_hostile_mirror() {
        let hostile = "http://a.example/\u{1b}[31mubuntu";
        let refused = verify::SignatureStatus::Invalid("bad\u{1b}[2J".into());
        let rows = [row(hostile, 0, &refused, Some("same"))];
        let mut resolved = std::collections::HashMap::new();
        resolved.insert(
            hostile.to_string(),
            ResolvedAs {
                ip: "192.0.2.10".parse().expect("a fixture address"),
                asn: "AS12\u{1b}[2J929".to_string(),
                name: Some("EX\u{1b}[2JAMPLE".to_string()),
            },
        );
        let mut details = std::collections::HashMap::new();
        details.insert(
            hostile.to_string(),
            Detail {
                country: "Uni\u{1b}[1mted".to_string(),
                security_date: Some(0),
                security_lag: Some(0),
                redirected_to: Some("mirror\u{1b}[0m2.example".to_string()),
            },
        );
        let facts = detail_facts(
            &rows[0],
            details.get(rows[0].url),
            resolved.get(rows[0].url),
        );
        let DetailFacts {
            url,
            place,
            ip,
            as_label,
            as_number,
            as_name,
            updates_text,
            updates_date,
            updates_behind,
            security_text,
            security_date,
            security_behind,
            signature_text,
            redirect,
        } = &facts;
        for (field, value) in [
            ("url", url.clone()),
            ("place", place.clone()),
            ("ip", ip.clone()),
            ("as_label", as_label.clone()),
            ("as_number", as_number.clone()),
            ("as_name", as_name.clone()),
            ("updates_text", updates_text.clone()),
            ("updates_date", updates_date.clone()),
            ("updates_behind", updates_behind.clone()),
            ("security_text", security_text.clone()),
            ("security_date", security_date.clone().unwrap_or_default()),
            (
                "security_behind",
                security_behind.clone().unwrap_or_default(),
            ),
            ("signature_text", signature_text.clone()),
            ("redirect", redirect.clone().expect("a fixture redirect")),
        ] {
            assert!(
                !value.chars().any(char::is_control),
                "{field} carried a control character: {value}"
            );
        }
    }

    /// The new `DetailFacts` fields: the AS number and name, the pocket dates and lags, and the
    /// `unknown` / `None` arms. The plain report's strings are untouched, so `detail_section` still
    /// prints the exact lines it did before the inspector gained its fields (TUI-3).
    #[test]
    fn detail_facts_carries_the_inspector_fields_without_moving_the_plain_report() {
        let ok = verify::SignatureStatus::verified_for_test();
        let rows = [row("http://a.example/ubuntu", 300, &ok, None)];
        let found = ResolvedAs {
            ip: "192.0.2.10".parse().expect("a fixture address"),
            asn: "AS64512".to_string(),
            name: Some("Example Transit".to_string()),
        };
        let facts = detail_facts(&rows[0], None, Some(&found));
        assert_eq!(facts.as_number, "64512");
        assert_eq!(facts.as_name, "Example Transit");
        assert_eq!(facts.updates_date, utc_stamp(rows[0].updates_date));
        assert_eq!(facts.updates_behind, "5m");
        assert_eq!(facts.security_date, None);
        assert_eq!(facts.security_behind, None);
        assert_eq!(facts.security_text, "no InRelease");

        let unknown = detail_facts(&rows[0], None, None);
        assert_eq!(unknown.as_number, "unknown");
        assert_eq!(unknown.as_name, "unknown");
        assert_eq!(unknown.as_label, "unknown");

        let detail = Detail {
            country: String::from("Norway"),
            security_date: Some(600),
            security_lag: Some(300),
            redirected_to: None,
        };
        let security = detail_facts(&rows[0], Some(&detail), Some(&found));
        assert_eq!(security.security_date, Some(utc_stamp(600)));
        assert_eq!(security.security_behind.as_deref(), Some("5m"));
        assert_eq!(
            security.security_text,
            format!("{}, 5m lag", utc_stamp(600))
        );
        // The plain report's line still reads the same words it did before the inspector changed.
        let mut details = std::collections::HashMap::new();
        details.insert("http://a.example/ubuntu".to_string(), detail);
        let mut resolved = std::collections::HashMap::new();
        resolved.insert("http://a.example/ubuntu".to_string(), found);
        assert_eq!(
            detail_section(&rows, &details, &resolved, Painter::plain()),
            [
                "Detail",
                "  1  http://a.example/ubuntu",
                "     country: Norway · ip: 192.0.2.10 · as: AS64512 (Example Transit)",
                "     -updates: 1970-01-01 00:16 UTC, 5m lag · -security: 1970-01-01 00:10 UTC, 5m lag",
                "     signature: verified",
            ]
        );
    }

    /// The frame's chrome fields are escaped at the boundary that composes them: no header value a
    /// mirror list or os-release supplied can carry a control character to the screen (`docs/threat-model.md`,
    /// A10).
    #[test]
    fn the_run_info_escapes_every_chrome_field() {
        let d = distro::Distro {
            id: String::from("UBU\u{1b}[31mNTU"),
            id_like: Vec::new(),
            codename: Some(String::from("no\u{9b}ble")),
            version_id: Some(String::from("24.0\u{1b}[2J4")),
            version: None,
        };
        let info = run_info(
            &d,
            d.is_lts(),
            "no\u{9b}ble",
            "amd\u{1b}[31m64",
            Some("N\u{9b}O"),
            "Launch\u{1b}[2Dpad",
            1,
        );
        assert_eq!(info.distro, "UBU\\X1B[31MNTU");
        for (field, value) in [
            ("list_source", info.list_source.clone()),
            ("distro", info.distro.clone()),
            ("release", info.release.clone()),
            ("codename", info.codename.clone()),
            ("arch", info.arch.clone()),
            ("country", info.country.clone().unwrap_or_default()),
        ] {
            assert!(
                !value.chars().any(char::is_control),
                "{field} carried a control character: {value}"
            );
            assert!(
                value.contains('\\'),
                "{field} lost its escape marker: {value}"
            );
        }
    }

    /// A wrapped run reads the exit code as "did the run work". A write that landed keeps its code
    /// even when the terminal broke afterwards; a terminal failure before anything landed is a failed
    /// run, because nothing else reports it (security audit of PR #162).
    #[test]
    fn a_landed_write_keeps_its_exit_code_when_the_terminal_breaks() {
        let landed = tui::Ended {
            exit: 0,
            error: Some(io::Error::other("the terminal went away")),
            landed: true,
            result_shown: true,
            result_exited: true,
            restored: false,
        };
        assert_eq!(
            tui_exit(&landed),
            Ok(0),
            "a landed write is not a failed run"
        );
        let broken = tui::Ended {
            exit: 0,
            error: Some(io::Error::other("the terminal went away")),
            landed: false,
            result_shown: false,
            result_exited: false,
            restored: false,
        };
        assert!(
            tui_exit(&broken).is_err(),
            "a terminal failure before anything landed is a failed run"
        );
        let clean = tui::Ended {
            exit: 3,
            error: None,
            landed: false,
            result_shown: false,
            result_exited: false,
            restored: true,
        };
        assert_eq!(tui_exit(&clean), Ok(3));
    }
    /// The seam's lines are the CLI's lines: the TUI composes nothing of its own, so a plan shown on
    /// the screen is the plan the report would print (docs/threat-model.md, A10).
    #[test]
    fn the_tui_seam_shows_the_lines_the_cli_would_print() {
        let apt = TempApt::new("seam");
        apt.write(
            "sources.list",
            "deb http://archive.ubuntu.com/ubuntu noble main\n",
        );
        let hosts = listed(&["mirror.example"]);
        let inventory = sources::inventory(&apt.0, &hosts, false);
        let selected = probed(MIRROR, verify::SignatureStatus::verified_for_test());
        let plan = build_plan(
            &apt.0,
            &inventory,
            &hosts,
            &selected,
            &[],
            plan::Platform::Ubuntu,
        )
        .expect("the fixture is writable")
        .expect("a plan for the selected mirror");
        let ranked = vec![selected];
        let mut driver = TuiDriver {
            root: false,
            sudo: String::from("sudo apt-scout --tui"),
            ranked,
            countries: std::collections::HashMap::new(),
            rejected: Vec::new(),
            run_country: None,
            apt_dir: &apt.0,
            inventory: &inventory,
            roots: &hosts,
            platform: plan::Platform::Ubuntu,
            baseline: None,
            pending: None,
            // The tests below are about `prepare` and `commit`, not about a re-probe: a driver with no
            // candidates answers `r` with `None` and leaves the table as it was.
            reference: None,
            candidates: Vec::new(),
            codename: String::from("noble"),
            arch: String::from("amd64"),
            mirror_asn: std::collections::HashMap::new(),
            server_asn: None,
            top: 30,
            verbose: false,
        };
        let planned = match driver.prepare(&[0]) {
            tui::Prepared::Plan { lines, .. } => lines,
            tui::Prepared::Refused { lines, .. } => {
                panic!("a verified mirror must plan: {lines:?}")
            }
        };
        // The plan the dialog shows names the backup directory the write will create, and it names it
        // from the instant the plan was built with — the same instant `commit` hands the writer, which
        // mints the directory's name from it and no other (docs/spec/tui.md, TUI-7).
        let (_, now) = driver.pending.as_ref().expect("prepare kept the plan");
        let id = manifest::BackupId::from_secs(*now).expect("a valid backup id");
        assert_eq!(
            planned,
            planned_change_lines(&apt.0, &inventory, &plan, Some(&id), Painter::plain()),
            "the dialog does not show the plan the write performs"
        );
        assert!(
            planned
                .iter()
                .any(|line| line.starts_with("  backup: /var/backups/apt-scout/")),
            "the plan carries no backup path: {planned:?}"
        );
        // The bytes the seam would write are the bytes the CLI would write for the same probe: the
        // plan travels inside the driver, so `commit` needs no argument from a key, and a key cannot
        // change what is written (security audit of PR #162).
        let (pending, _) = driver.pending.as_ref().expect("prepare kept the plan");
        assert_eq!(pending.writes().len(), plan.writes().len());
        for (from_seam, from_cli) in pending.writes().iter().zip(plan.writes()) {
            assert_eq!(from_seam.target, from_cli.target);
            assert_eq!(
                from_seam.new_bytes, from_cli.new_bytes,
                "the seam changed the bytes"
            );
            assert_eq!(from_seam.digest, from_cli.digest);
        }
        // One mirror checked: no alternative is planned, printed or written (APPLY-7).
        assert!(
            !planned.iter().any(|line| line.contains("# alternative:")),
            "a one-mirror plan printed an alternative: {planned:?}"
        );
        assert!(
            !String::from_utf8_lossy(&pending.writes()[0].new_bytes).contains("# alternative:"),
            "a one-mirror plan wrote an alternative"
        );
        // Two checked mirrors (D106): the second reaches the plan in rank order, so the dialog shows
        // it and the writer receives it inside the digest-bound bytes, and the bytes are the ones the
        // CLI's own builder produces for the same pair.
        const SECOND: &str = "https://second.example/ubuntu/";
        driver
            .ranked
            .push(probed(SECOND, verify::SignatureStatus::verified_for_test()));
        let dialog = match driver.prepare(&[0, 1]) {
            tui::Prepared::Plan { lines, .. } => lines,
            tui::Prepared::Refused { lines, .. } => {
                panic!("two verified mirrors must plan: {lines:?}")
            }
        };
        let (two, now_two) = driver.pending.as_ref().expect("prepare kept the plan");
        let id_two = manifest::BackupId::from_secs(*now_two).expect("a valid backup id");
        assert_eq!(
            dialog,
            planned_change_lines(&apt.0, &inventory, two, Some(&id_two), Painter::plain()),
            "the dialog does not show the plan the write performs"
        );
        let alternative_line = format!("    + # alternative: {SECOND}");
        let added = format!("    + {MIRROR}");
        let at = |needle: &str| dialog.iter().position(|line| *line == needle);
        let (added_at, alternative_at) = (
            at(&added).unwrap_or_else(|| panic!("the dialog shows no added URI: {dialog:?}")),
            at(&alternative_line)
                .unwrap_or_else(|| panic!("the dialog shows no alternative: {dialog:?}")),
        );
        assert!(
            alternative_at < added_at,
            "the alternative prints above the mirror it accompanies: {dialog:?}"
        );
        let written = String::from_utf8_lossy(&two.writes()[0].new_bytes).into_owned();
        assert_eq!(
            written,
            format!("# alternative: {SECOND}\ndeb {MIRROR} noble main\n"),
            "the bytes the writer receives carry no alternative above the changed line"
        );
        let cli_two = build_plan(
            &apt.0,
            &inventory,
            &hosts,
            &driver.ranked[0],
            &[SECOND.to_string()],
            plan::Platform::Ubuntu,
        )
        .expect("the fixture is writable")
        .expect("a plan carrying the alternative");
        assert_eq!(
            two.writes()[0].new_bytes,
            cli_two.writes()[0].new_bytes,
            "the seam wrote bytes the CLI would not have built"
        );
    }

    /// `commit` before `prepare`, and `commit` as a non-root uid, both refuse: the seam cannot write a
    /// plan it never built, and it cannot write at all without root (docs/spec/tui.md, TUI-10).
    #[test]
    fn the_tui_seam_refuses_to_write_what_it_has_nothing_to_write() {
        let hosts = listed(&["mirror.example"]);
        let inventory = sources::inventory(std::path::Path::new(apply::APT_DIR), &hosts, false);
        let mut nobody = TuiDriver {
            root: false,
            sudo: String::from("sudo apt-scout --tui"),
            ranked: Vec::new(),
            countries: std::collections::HashMap::new(),
            rejected: Vec::new(),
            run_country: None,
            apt_dir: std::path::Path::new(apply::APT_DIR),
            inventory: &inventory,
            roots: &hosts,
            platform: plan::Platform::Ubuntu,
            baseline: None,
            pending: None,
            // The tests below are about `prepare` and `commit`, not about a re-probe: a driver with no
            // candidates answers `r` with `None` and leaves the table as it was.
            reference: None,
            candidates: Vec::new(),
            codename: String::from("noble"),
            arch: String::from("amd64"),
            mirror_asn: std::collections::HashMap::new(),
            server_asn: None,
            top: 30,
            verbose: false,
        };
        match nobody.commit() {
            tui::Committed::NotRoot { line } => assert_eq!(line, "sudo apt-scout --tui"),
            _ => panic!("a non-root run must be told to use sudo, not written"),
        }
        nobody.root = true;
        match nobody.commit() {
            tui::Committed::Refused { lines, .. } => {
                assert!(lines.iter().any(|line| line.contains("no plan")));
            }
            _ => panic!("a commit with no prepared plan must refuse"),
        }
    }

    /// The non-root Result is the one `sudo` line and nothing else, and the TUI maps it to exit 3
    /// (docs/spec/tui.md, TUI-7 step 3).
    #[test]
    fn the_non_root_result_is_one_sudo_line_and_exits_three() {
        let hosts = listed(&["mirror.example"]);
        let inventory = sources::inventory(std::path::Path::new(apply::APT_DIR), &hosts, false);
        let mut nobody = TuiDriver {
            root: false,
            sudo: String::from("sudo apt-scout --tui"),
            ranked: Vec::new(),
            countries: std::collections::HashMap::new(),
            rejected: Vec::new(),
            run_country: None,
            apt_dir: std::path::Path::new(apply::APT_DIR),
            inventory: &inventory,
            roots: &hosts,
            platform: plan::Platform::Ubuntu,
            baseline: None,
            pending: None,
            reference: None,
            candidates: Vec::new(),
            codename: String::from("noble"),
            arch: String::from("amd64"),
            mirror_asn: std::collections::HashMap::new(),
            server_asn: None,
            top: 30,
            verbose: false,
        };
        match nobody.commit() {
            tui::Committed::NotRoot { line } => {
                assert_eq!(
                    line, "sudo apt-scout --tui",
                    "the non-root Result is the sudo line and nothing else"
                );
                assert!(!line.contains('\n'), "the sudo line is one line: {line}");
            }
            _ => panic!("a non-root run must be told the sudo line, not written"),
        }
    }

    /// A warning is composed from a mirror host, and the dialog only clips: without the escape
    /// boundary a host carrying a control character would reach the terminal (D93's class, #165).
    #[test]
    fn a_warning_escapes_a_control_character_in_the_host() {
        let hostile = probed(
            "http://evil\u{7}.example/ubuntu/",
            verify::SignatureStatus::verified_for_test(),
        );
        let warnings = tui_warnings(&hostile, None, None);
        assert!(
            !warnings.is_empty(),
            "the hostile mirror must earn a warning"
        );
        for line in &warnings {
            assert!(
                !line.contains('\u{7}'),
                "a control character reached a dialog line: {line:?}"
            );
        }
    }
    /// The country warning is a lookup against a map keyed by the candidate URL verbatim. A trimmed
    /// needle misses every key, which is how this warning was once unreachable while the spec promised
    /// it (review of PR #165).
    #[test]
    fn a_mirror_in_another_country_is_warned_about_before_the_confirmation() {
        let apt = TempApt::new("country-warning");
        apt.write(
            "sources.list",
            "deb http://archive.ubuntu.com/ubuntu noble main\n",
        );
        let hosts = listed(&["mirror.example"]);
        let inventory = sources::inventory(&apt.0, &hosts, false);
        let selected = probed(MIRROR, verify::SignatureStatus::verified_for_test());
        let mut countries = std::collections::HashMap::new();
        countries.insert(
            selected.url.clone(),
            Detail {
                country: String::from("Germany"),
                security_date: None,
                security_lag: None,
                redirected_to: None,
            },
        );
        let ranked = vec![selected];
        let mut driver = TuiDriver {
            root: false,
            sudo: String::from("sudo apt-scout --tui"),
            ranked,
            countries,
            rejected: Vec::new(),
            run_country: Some("Lithuania"),
            apt_dir: &apt.0,
            inventory: &inventory,
            roots: &hosts,
            platform: plan::Platform::Ubuntu,
            baseline: None,
            pending: None,
            // The tests below are about `prepare` and `commit`, not about a re-probe: a driver with no
            // candidates answers `r` with `None` and leaves the table as it was.
            reference: None,
            candidates: Vec::new(),
            codename: String::from("noble"),
            arch: String::from("amd64"),
            mirror_asn: std::collections::HashMap::new(),
            server_asn: None,
            top: 30,
            verbose: false,
        };
        match driver.prepare(&[0]) {
            tui::Prepared::Plan { warnings, .. } => {
                assert!(
                    warnings.iter().any(|w| w.contains("is in Germany")),
                    "the country warning never fired: {warnings:?}"
                );
            }
            tui::Prepared::Refused { lines, .. } => panic!("the fixture must plan: {lines:?}"),
        }
    }
    /// Nothing checked is its own answer, not an empty plan.
    #[test]
    fn the_tui_seam_says_when_nothing_is_checked() {
        let hosts = listed(&["mirror.example"]);
        let inventory = sources::inventory(std::path::Path::new(apply::APT_DIR), &hosts, false);
        let mut driver = TuiDriver {
            root: true,
            sudo: String::from("sudo apt-scout --tui"),
            ranked: Vec::new(),
            countries: std::collections::HashMap::new(),
            rejected: Vec::new(),
            run_country: None,
            apt_dir: std::path::Path::new(apply::APT_DIR),
            inventory: &inventory,
            roots: &hosts,
            platform: plan::Platform::Ubuntu,
            baseline: None,
            pending: None,
            // The tests below are about `prepare` and `commit`, not about a re-probe: a driver with no
            // candidates answers `r` with `None` and leaves the table as it was.
            reference: None,
            candidates: Vec::new(),
            codename: String::from("noble"),
            arch: String::from("amd64"),
            mirror_asn: std::collections::HashMap::new(),
            server_asn: None,
            top: 30,
            verbose: false,
        };
        match driver.prepare(&[]) {
            tui::Prepared::Refused { lines, .. } => {
                assert!(lines.iter().any(|line| line.contains("nothing is checked")));
            }
            _ => panic!("an empty selection must be refused with a reason"),
        }
    }
    /// `--verbose` detail: country, address, AS holder, both pocket dates with their lag, and the
    /// signature status. Unknown answers stay visible as unknown instead of disappearing.
    #[test]
    fn the_verbose_detail_names_dates_as_and_country() {
        let ok = verify::SignatureStatus::verified_for_test();
        let rows = vec![row("http://a.example/ubuntu", 0, &ok, Some("same"))];
        let mut resolved = std::collections::HashMap::new();
        resolved.insert(
            "http://a.example/ubuntu".to_string(),
            ResolvedAs {
                ip: "192.0.2.10".parse().expect("a fixture address"),
                asn: "AS12929".to_string(),
                name: Some("EXAMPLE-AS, US".to_string()),
            },
        );
        let mut details = std::collections::HashMap::new();
        details.insert(
            "http://a.example/ubuntu".to_string(),
            Detail {
                country: "United States".to_string(),
                security_date: Some(1_000 - 600),
                security_lag: Some(600),
                redirected_to: Some("mirror2.example".to_string()),
            },
        );
        assert_eq!(
            detail_section(&rows, &details, &resolved, Painter::plain()),
            [
                "Detail",
                "  1  http://a.example/ubuntu",
                "     country: United States · ip: 192.0.2.10 · as: AS12929 (EXAMPLE-AS, US)",
                "     -updates: 1970-01-01 00:16 UTC, 0m lag · -security: 1970-01-01 00:06 UTC, 10m lag",
                "     signature: verified",
                "     redirects to mirror2.example",
            ]
        );
        // Nothing looked up: the three answers say unknown, and the section still prints.
        assert_eq!(
            detail_section(
                &rows,
                &std::collections::HashMap::new(),
                &std::collections::HashMap::new(),
                Painter::plain(),
            ),
            [
                "Detail",
                "  1  http://a.example/ubuntu",
                "     country: unknown · ip: unknown · as: unknown",
                "     -updates: 1970-01-01 00:16 UTC, 0m lag · -security: no InRelease",
                "     signature: verified",
            ]
        );
    }

    /// `--verbose` is a display flag: it changes no decision and repeats in the `sudo` line.
    #[test]
    fn verbose_is_parsed_and_repeats_in_the_sudo_line() {
        let args = parse_args_from(
            ["--verbose", "--country", "LT"]
                .into_iter()
                .map(str::to_string),
        )
        .unwrap();
        assert!(args.verbose);
        assert_eq!(sudo_command(&args), "sudo apt-scout --country LT --verbose");
        let plain = parse_args_from(std::iter::empty()).unwrap();
        assert!(!plain.verbose);
    }

    /// The long redirect host every report test below uses: longer than `REDIR_HOST_MAX`, so the
    /// default table has to cut it and `--verbose` is the only place it appears whole.
    const LONG_HOST: &str = "a-very-long-mirror-host.example.org";

    /// The whole `--list` block a run prints, from fixture data, with `verbose` threaded exactly
    /// where `run()` threads it: one run, two reports. `the_list_report_reads_as_one_block` pins the
    /// default one line by line; the two tests after it read the pair for what moved.
    fn sample_report(verbose: bool, tag: &str) -> (Vec<String>, TempApt) {
        sample_report_with(verify::SignatureStatus::verified_for_test(), verbose, tag)
    }

    /// The same block with the **recommended** mirror's signature status chosen by the caller, so a
    /// test can make the run whose recommendation is unverified — the run a leak of the exact status
    /// would show up in.
    fn sample_report_with(
        best_signature: verify::SignatureStatus,
        verbose: bool,
        tag: &str,
    ) -> (Vec<String>, TempApt) {
        let apt = TempApt::new(tag);
        apt.write(
            "sources.list.d/ubuntu.sources",
            "# noble\nTypes: deb\nURIs: http://archive.ubuntu.com/ubuntu\nSuites: noble noble-updates\nComponents: main\n\nTypes: deb\nURIs: http://security.ubuntu.com/ubuntu\nSuites: noble-security\nComponents: main\n",
        );
        let hosts = listed(&["archive.ubuntu.com", "mirror.arizona.edu"]);
        let inventory = sources::inventory(&apt.0, &hosts, false);
        // The spelling a probe reports: the mirror's own URL without the trailing slash, which is
        // what the detail section keys the resolved address by.
        let selected = "https://mirror.example/ubuntu";
        let remote = "http://mirrors.usinternet.com/ubuntu";
        let plan = build_plan(
            &apt.0,
            &inventory,
            &hosts,
            &probed(selected, verify::SignatureStatus::verified_for_test()),
            &[],
            plan::Platform::Ubuntu,
        )
        .expect("the archive stanza is rewritable")
        .expect("one file changes");
        // One verified mirror one generation behind and one whose signature could not be checked, so
        // the three cell values and both arms of the `verified` ink are in the same report.
        let mut second = probed(
            remote,
            verify::SignatureStatus::Unavailable("no gpgv in this image".into()),
        );
        second.lag_secs = 6 * 3600;
        let ranked = vec![probed(selected, best_signature), second];
        // The chosen mirror redirects to a long host and has a `-security` lag worth printing; the
        // other mirror did neither, so its row must end at its own cell.
        let details = std::collections::HashMap::from([
            (
                selected.to_string(),
                Detail {
                    country: "United States".to_string(),
                    security_date: Some(600),
                    security_lag: Some(778 * 60),
                    redirected_to: Some(LONG_HOST.to_string()),
                },
            ),
            (
                remote.to_string(),
                Detail {
                    country: "United States".to_string(),
                    security_date: None,
                    security_lag: None,
                    redirected_to: None,
                },
            ),
        ]);
        let mirror_asn = std::collections::HashMap::from([
            (
                as_key(selected).to_string(),
                ResolvedAs {
                    ip: "192.0.2.10".parse().expect("a fixture address"),
                    asn: "AS12929".to_string(),
                    name: Some("ARIZONA, US".to_string()),
                },
            ),
            (
                as_key(remote).to_string(),
                ResolvedAs {
                    ip: "192.0.2.20".parse().expect("a fixture address"),
                    asn: "AS3356".to_string(),
                    name: None,
                },
            ),
        ]);
        let rejected = vec![
            Rejected {
                host: "mirror.lostpacket.org".into(),
                kind: Reject::NotFound,
                why: "http://mirror.lostpacket.org/ubuntu/dists/noble-updates/InRelease answered HTTP 404".into(),
            },
            Rejected {
                host: "mirror.pit.teraswitch.com".into(),
                kind: Reject::Stale(162 * 3600),
                why: "stale: 162 h behind the freshest date; the limit is 24 h".into(),
            },
        ];
        let rows = table_rows(&ranked, &details, &mirror_asn, Some("AS12929"), 5, verbose);
        let ink = Painter::plain();
        let mut report = Report::default();
        report.line(header_identity(
            "0.1.0",
            "Ubuntu 24.04 (noble)",
            "United States",
            "--country",
            ink,
        ));
        report.block(sources_section(&apt.0, &inventory, ink));
        report.block(vec![header_context(
            Some("AS12929"),
            "Launchpad",
            None,
            verbose,
        )]);
        let mut ranked_lines = vec![ranked_title(rows.len(), ranked.len(), rejected.len(), ink)];
        ranked_lines.extend(ranked_rows(&rows, ink));
        ranked_lines.extend(as_note(&rows, None, verbose));
        report.block(ranked_lines);
        if verbose && !rows.is_empty() {
            report.block(detail_section(&rows, &details, &mirror_asn, ink));
        }
        report.block(vec![
            ink.accent_bold("Recommendation"),
            recommendation(
                &ranked[0],
                "United States",
                as_cell(&mirror_asn, Some("AS12929"), selected).as_deref(),
                verbose,
                ink,
            ),
        ]);
        let mut planned = vec![titled(
            "Planned change",
            "nothing is written with --list",
            ink,
        )];
        planned.extend(plan_changes(&apt.0, &inventory, &plan, ink));
        report.block(planned);
        report.block(rejected_lines(&rejected, verbose, ink));
        (report.0, apt)
    }

    /// The whole `--list` block, section by section, from fixture data — the shape the human
    /// approved, as the default report prints it. It pins the section order and the column widths
    /// together; the container matrix is what proves a live run prints the same block.
    #[test]
    fn the_list_report_reads_as_one_block() {
        let (report, apt) = sample_report(false, "report");
        let expected = vec![
            "apt-scout 0.1.0 · Ubuntu 24.04 (noble) · country: United States (--country)".to_string(),
            String::new(),
            format!("{:<45}  {}", "Sources", apt.0.display()),
            "  sources.list.d/ubuntu.sources             rewrite  line 2  archive.ubuntu.com"
                .to_string(),
            "  sources.list.d/ubuntu.sources             skip     line 7  security.ubuntu.com — security suite is never rewritten"
                .to_string(),
            String::new(),
            "mirrors: Launchpad · reference: newest mirror date (archive.ubuntu.com unreachable)"
                .to_string(),
            String::new(),
            "Ranked — 2 of 2 usable, 2 rejected             behind = -updates age vs freshest · latency = round trip · verified = InRelease signature"
                .to_string(),
            "   #  mirror                                       behind      speed   latency  verified  notes"
                .to_string(),
            "   1  https://mirror.example/ubuntu                    0m   1.0 MB/s     10 ms  yes       redir:a-very-long-mir~"
                .to_string(),
            "   2  http://mirrors.usinternet.com/ubuntu           360m   1.0 MB/s     10 ms  ?"
                .to_string(),
            String::new(),
            "Recommendation".to_string(),
            "  https://mirror.example/ubuntu — freshest, verified yes, United States, 0m behind, 1.0 MB/s, 10 ms latency"
                .to_string(),
            String::new(),
            "Planned change                                 nothing is written with --list"
                .to_string(),
            "  sources.list.d/ubuntu.sources:2".to_string(),
            "    - http://archive.ubuntu.com/ubuntu".to_string(),
            "    + https://mirror.example/ubuntu".to_string(),
            String::new(),
            "Rejected — 2".to_string(),
            "  404                1  mirror.lostpacket.org".to_string(),
            "  stale              1  mirror.pit.teraswitch.com (162 h)".to_string(),
        ];
        assert_eq!(report, expected);
    }

    /// The default report is the decision, and this is the test that keeps it so: one assertion per
    /// fact docs/spec/output.md moved to `--verbose`, so a leak names itself instead of hiding in a
    /// diff of the whole block. Each of these would fail on the report the previous release printed.
    /// The recommended mirror's own signature is **invalid** here on purpose: it is the run in which
    /// the default recommendation printed the exact status, so the assertion below has something to
    /// catch instead of passing on a mirror whose status happened to read `verified`.
    #[test]
    fn a_default_report_carries_no_verbose_fact() {
        let (report, _) = sample_report_with(
            verify::SignatureStatus::Invalid("altered".into()),
            false,
            "default-facts",
        );
        let text = report.join("\n");

        // Each row's AS number and its same/diff/unknown match with the server.
        assert!(
            !text.contains(" AS "),
            "an AS is in the default report:\n{text}"
        );
        assert!(!text.contains("12929"), "an AS number is in it:\n{text}");
        assert!(
            !text.contains(" same"),
            "an AS match word is in it:\n{text}"
        );
        assert!(
            !text.contains(" diff"),
            "an AS match word is in it:\n{text}"
        );
        assert!(
            !text.contains("unknown"),
            "an AS match word is in it:\n{text}"
        );
        // The server's AS on the context line; the line itself stays.
        assert!(
            !text.contains("server AS"),
            "the server's AS is in it:\n{text}"
        );
        assert!(
            text.contains("mirrors: Launchpad · reference:"),
            "the context line lost its own fields:\n{text}"
        );
        // Each row's country and the address the run resolved for it.
        assert!(
            !text.contains("country: United States · ip:"),
            "a per-row country is in it:\n{text}"
        );
        assert!(
            !text.contains("192.0.2.10"),
            "a resolved address is in it:\n{text}"
        );
        // Both pocket dates in full and the `-security` lag.
        assert!(
            !text.contains("UTC"),
            "a full pocket date is in it:\n{text}"
        );
        assert!(
            !text.contains("-updates:"),
            "a pocket date line is in it:\n{text}"
        );
        assert!(
            !text.contains("-security"),
            "the -security pocket is in it:\n{text}"
        );
        assert!(
            !text.contains("sec:"),
            "the -security lag is in it:\n{text}"
        );
        // The exact signature status as `Detail`'s own line, instead of the table's yes/no/?.
        assert!(
            !text.contains("     signature:"),
            "the detail signature line is in it:\n{text}"
        );
        // And nowhere else either: the recommendation the default run prints names the column and
        // its cell, never the phrase `Detail` and a `--verbose` run use, and this run's chosen
        // mirror is the invalid one.
        assert!(
            !text.contains("unverified"),
            "the exact signature status is in the recommendation:\n{text}"
        );
        assert!(
            text.contains(" — freshest, verified no, United States,"),
            "the recommendation does not speak the table's word:\n{text}"
        );
        // And the row itself carries the short form: `?` for a check that could not run, which is
        // what the unreachable-keyring row is.
        let unchecked = report
            .iter()
            .find(|l| l.starts_with("   2  "))
            .unwrap_or_else(|| panic!("no second row:\n{text}"));
        assert!(
            unchecked.ends_with("  ?"),
            "the unchecked row must read ?: {unchecked}"
        );
        // A redirect host in full, instead of the cut form.
        assert!(
            text.contains("redir:a-very-long-mir~"),
            "the cut redirect is missing:\n{text}"
        );
        assert!(
            !text.contains(LONG_HOST),
            "an uncut redirect host is in it:\n{text}"
        );
        // The full text of every rejection reason, instead of the grouped class and its count.
        assert!(
            text.contains("  404                1  mirror.lostpacket.org"),
            "the grouped class and its count are missing:\n{text}"
        );
        assert!(
            !text.contains("answered HTTP 404"),
            "a full rejection reason is in it:\n{text}"
        );
        assert!(
            !text.contains("the limit is 24 h"),
            "a full rejection reason is in it:\n{text}"
        );
        // The `Detail` section is the holder of all of the above, so it is not in the default report.
        assert!(
            !text.contains("Detail"),
            "the Detail section is in it:\n{text}"
        );
    }

    /// The other half of the contract: `--verbose` carries every fact the default report dropped, on
    /// its own named line, so deleting one from the verbose path fails here by name rather than
    /// leaving a quietly thinner proof.
    #[test]
    fn the_verbose_report_carries_every_moved_fact() {
        let (report, _) = sample_report(true, "verbose-facts");
        let text = report.join("\n");
        // Each row's AS number and match, and the chosen mirror's in the recommendation.
        assert!(text.contains("12929 same"), "no AS cell:\n{text}");
        assert!(text.contains("3356 diff"), "no AS cell:\n{text}");
        assert!(
            text.contains(", AS 12929 same, 0m behind"),
            "the recommendation names no AS:\n{text}"
        );
        // The server's AS on the context line, which keeps `mirrors:` and `reference:`.
        assert!(
            text.contains("server AS12929 · mirrors: Launchpad · reference:"),
            "no server AS:\n{text}"
        );
        // Each row's country and the address the run resolved.
        assert!(
            text.contains("country: United States · ip: 192.0.2.10 · as: AS12929 (ARIZONA, US)"),
            "no per-row country, address or AS holder:\n{text}"
        );
        // Both pocket dates in full and the `-security` lag.
        assert!(
            text.contains("-updates: 1970-01-01 00:16 UTC, 0m lag"),
            "no -updates date:\n{text}"
        );
        assert!(
            text.contains("-security: 1970-01-01 00:10 UTC, 778m lag"),
            "no -security date and lag:\n{text}"
        );
        // The exact signature status.
        assert!(
            text.contains("signature: unverified (signature unavailable)"),
            "no exact signature status:\n{text}"
        );
        assert!(
            text.contains("signature: verified"),
            "no exact signature status for the verified row:\n{text}"
        );
        // A redirect host in full.
        assert!(
            text.contains(&format!("redirects to {LONG_HOST}")),
            "no uncut redirect host:\n{text}"
        );
        // The full text of every rejection reason.
        assert!(
            text.contains("answered HTTP 404"),
            "no full rejection reason:\n{text}"
        );
        assert!(
            text.contains("stale: 162 h behind the freshest date; the limit is 24 h"),
            "no full stale reason:\n{text}"
        );
    }

    /// `--verbose` adds to the default report instead of replacing any part of it: everything the
    /// default says about this run that is not one of the moved facts is still there, byte for byte,
    /// and each row keeps the same numbers in both.
    #[test]
    fn the_verbose_report_adds_to_the_default_one() {
        let (default, _) = sample_report(false, "adds-default");
        let (verbose, _) = sample_report(true, "adds-verbose");
        for needle in [
            "apt-scout 0.1.0 ·",
            "  sources.list",
            "Planned change",
            "    - http://archive.ubuntu.com/ubuntu",
            "    + https://mirror.example/ubuntu",
        ] {
            let from_default: Vec<&String> =
                default.iter().filter(|l| l.contains(needle)).collect();
            let from_verbose: Vec<&String> =
                verbose.iter().filter(|l| l.contains(needle)).collect();
            assert!(
                !from_default.is_empty(),
                "{needle} is missing from both reports"
            );
            assert_eq!(
                from_default, from_verbose,
                "{needle} differs between the two"
            );
        }
        // The `Sources` heading names the apt root, and each fixture has its own, so it is compared by
        // shape rather than by the directory one test happened to use.
        for report in [&default, &verbose] {
            assert!(
                report.iter().any(|l| l.starts_with("Sources ")),
                "no Sources heading: {report:?}"
            );
        }
        // The same run, so each row carries the same behind, speed, latency and cell word in both:
        // what `--verbose` adds is the AS column, not a different measurement.
        let row_of = |report: &[String], rank: usize| {
            report
                .iter()
                .find(|l| l.starts_with(&format!("   {rank}  ")))
                .cloned()
                .unwrap_or_else(|| panic!("no row {rank}: {report:?}"))
        };
        for rank in [1, 2] {
            let a = row_of(&default, rank);
            let b = row_of(&verbose, rank);
            for fact in ["0m", "360m", "1.0 MB/s", "10 ms", "yes", "?"] {
                assert_eq!(
                    a.contains(fact),
                    b.contains(fact),
                    "{fact} in row {rank}:\n{a}\n{b}"
                );
            }
        }
        // The AS column is the only difference in that row: take the field out of the verbose row and
        // it is the default row again, byte for byte.
        assert_eq!(
            row_of(&verbose, 1).replacen(" 12929 same", "", 1),
            row_of(&default, 1),
            "the AS column is the only difference between the two rows"
        );
    }

    /// The AS map is keyed by `as_key`, which is the spelling the probe reports. A mirror listed
    /// with a trailing slash must still find its answer, or the column reads `unknown` for every
    /// row while the lookup succeeded.
    #[test]
    fn the_as_column_finds_a_mirror_listed_with_a_trailing_slash() {
        let mut resolved = std::collections::HashMap::new();
        resolved.insert(
            as_key("http://a.example/ubuntu/").to_string(),
            ResolvedAs {
                ip: "192.0.2.10".parse().expect("a fixture address"),
                asn: "AS64500".to_string(),
                name: None,
            },
        );
        assert_eq!(
            as_key("http://a.example/ubuntu/"),
            "http://a.example/ubuntu"
        );
        assert_eq!(
            as_cell(&resolved, Some("AS64500"), "http://a.example/ubuntu"),
            Some("64500 same".to_string())
        );
        assert_eq!(
            as_cell(&resolved, Some("AS64500"), "http://a.example/ubuntu/"),
            Some("64500 same".to_string())
        );
        assert_eq!(
            as_cell(&resolved, Some("AS64501"), "http://a.example/ubuntu"),
            Some("64500 diff".to_string())
        );
        // No answer for that host at all: no column value, so the note explains the gap.
        assert_eq!(
            as_cell(&resolved, Some("AS64500"), "http://b.example/ubuntu"),
            None
        );
        // The lookup answered but the server's own AS is unknown: the ASN is still a fact.
        assert_eq!(
            as_cell(&resolved, None, "http://a.example/ubuntu"),
            Some("64500 unknown".to_string())
        );
    }

    /// An apt root, its inventory and the plan a write would make, so a report test can print the
    /// `Planned change` section without going near a real `/etc/apt`.
    fn sample_plan(tag: &str) -> (TempApt, sources::Inventory, plan::Plan) {
        let apt = TempApt::new(tag);
        apt.write(
            "sources.list.d/ubuntu.sources",
            "# noble\nTypes: deb\nURIs: http://archive.ubuntu.com/ubuntu\nSuites: noble noble-updates\nComponents: main\n\nTypes: deb\nURIs: http://security.ubuntu.com/ubuntu\nSuites: noble-security\nComponents: main\n",
        );
        let hosts = listed(&["archive.ubuntu.com", "mirror.example"]);
        let inventory = sources::inventory(&apt.0, &hosts, false);
        let plan = build_plan(
            &apt.0,
            &inventory,
            &hosts,
            &probed(MIRROR, verify::SignatureStatus::verified_for_test()),
            &[],
            plan::Platform::Ubuntu,
        )
        .expect("the archive stanza is rewritable")
        .expect("one file changes");
        (apt, inventory, plan)
    }

    /// Every styled site in one report — the identity line, the four headings, the `verified` column,
    /// both diff signs, a rejection reason — built with whichever painter it is given, so a colour run
    /// and a plain run can be compared line for line (docs/spec/output.md). It is a `--verbose` report, so
    /// the styled `verified` cells and the `Detail` heading are both in it.
    fn painted_report(
        ink: Painter,
        apt: &TempApt,
        inventory: &sources::Inventory,
        plan: &plan::Plan,
    ) -> Vec<String> {
        let verified = verify::SignatureStatus::verified_for_test();
        let invalid = verify::SignatureStatus::Invalid("bad signature".into());
        // All three `verified` cells in one report, so each ink site is here: `yes` green, `no` and
        // `?` yellow.
        let unavailable = verify::SignatureStatus::Unavailable("no gpgv in this image".into());
        let rows = vec![
            row(MIRROR, 0, &verified, Some("12929 same")),
            row("http://b.example/ubuntu", 600, &invalid, None),
            row(
                "http://c.example/ubuntu",
                700,
                &unavailable,
                Some("3356 diff"),
            ),
        ];
        let rejected = vec![Rejected {
            host: "mirror.lostpacket.org".into(),
            kind: Reject::NotFound,
            why: "answered HTTP 404".into(),
        }];
        let mut report = Report::default();
        report.line(header_identity(
            "0.1.0",
            "Ubuntu 24.04 (noble)",
            "United States",
            "--country",
            ink,
        ));
        report.block(sources_section(&apt.0, inventory, ink));
        let mut ranked_lines = vec![ranked_title(rows.len(), rows.len(), rejected.len(), ink)];
        ranked_lines.extend(ranked_rows(&rows, ink));
        report.block(ranked_lines);
        report.block(detail_section(
            &rows,
            &Default::default(),
            &Default::default(),
            ink,
        ));
        report.block(vec![
            ink.accent_bold("Recommendation"),
            recommendation(
                &probed(MIRROR, verify::SignatureStatus::verified_for_test()),
                "United States",
                Some("12929 same"),
                true,
                ink,
            ),
        ]);
        let mut planned = vec![titled(
            "Planned change",
            "written only after the confirmation",
            ink,
        )];
        planned.extend(planned_change_lines(
            &apt.0,
            inventory,
            plan,
            Some(&manifest::BackupId::from_secs(1_700_000_000).expect("a valid backup id")),
            ink,
        ));
        report.block(planned);
        report.block(rejected_lines(&rejected, false, ink));
        report.0
    }

    /// `\x1b[…m` removed. `paint` writes nothing else, so scanning for the closing `m` is exact,
    /// and a colour run must differ from the plain one by nothing else.
    fn strip_escapes(line: &str) -> String {
        let mut out = String::with_capacity(line.len());
        let mut rest = line;
        while let Some(at) = rest.find('\u{1b}') {
            out.push_str(&rest[..at]);
            let after = &rest[at + 1..];
            let end = after.find('m').expect("paint closes every escape with 'm'");
            rest = &after[end + 1..];
        }
        out.push_str(rest);
        out
    }

    /// docs/spec/output.md: colour appears only when the three inputs agree. One lone `false` is enough to
    /// turn it off, and no pair of them turns it back on.
    #[test]
    fn colour_needs_all_three_conditions() {
        assert!(colour_enabled(true, false, false));
        assert!(!colour_enabled(false, false, false));
        assert!(!colour_enabled(true, true, false));
        assert!(!colour_enabled(true, false, true));
        assert!(!colour_enabled(true, true, true));
        assert!(!colour_enabled(false, true, false));
        assert!(!colour_enabled(false, false, true));
        assert!(!colour_enabled(false, true, true));
    }

    /// A plain painter returns its input, whatever the ink: this is what makes the plain bytes the
    /// coloured bytes minus the escapes, without a branch in any render site.
    #[test]
    fn a_plain_painter_returns_its_input() {
        let plain = Painter::plain();
        assert_eq!(plain.bold("Ranked"), "Ranked");
        assert_eq!(plain.green("yes"), "yes");
        assert_eq!(plain.yellow("no"), "no");
        assert_eq!(plain.yellow("?"), "?");
        assert_eq!(plain.red("- old"), "- old");
        assert_eq!(plain.dim("behind"), "behind");
        // The accent too, both weights: a run with colour off makes no escape whichever form it
        // would have taken.
        assert_eq!(plain.accent("Sources"), "Sources");
        assert_eq!(plain.accent_bold("Sources"), "Sources");
        assert_eq!(paint(Style::Accent(Accent::TrueColor), "x", false), "x");
        assert_eq!(paint(Style::AccentBold(Accent::TrueColor), "x", false), "x");
    }

    /// The accent's two forms, each pinned as its own literal, and `accent_for` choosing between them
    /// (docs/spec/output.md). The two sides of the `assert_ne!` are two separately written expectations, so
    /// collapsing the branch — returning `TrueColor` for everything, or `EightBit` for everything —
    /// fails an `accent_for` assertion below instead of passing both.
    #[test]
    fn the_accent_is_truecolor_only_when_the_terminal_says_it_can_render_it() {
        assert_eq!(
            paint(Style::Accent(Accent::TrueColor), "\u{280b}", true),
            "\u{1b}[38;2;233;84;32m\u{280b}\u{1b}[0m"
        );
        assert_eq!(
            paint(Style::Accent(Accent::EightBit), "\u{280b}", true),
            "\u{1b}[38;5;166m\u{280b}\u{1b}[0m"
        );
        assert_ne!(
            paint(Style::Accent(Accent::TrueColor), "\u{280b}", true),
            paint(Style::Accent(Accent::EightBit), "\u{280b}", true),
            "the two forms are one escape, and a fallback that shares it is decorative"
        );

        // The bold form of the same ink, pinned the same way. It is `SGR 1` in the same sequence and
        // not a second escape, so the weight travels with the colour and cannot be applied to one
        // form only.
        assert_eq!(
            paint(Style::AccentBold(Accent::TrueColor), "\u{280b}", true),
            "\u{1b}[1;38;2;233;84;32m\u{280b}\u{1b}[0m"
        );
        assert_eq!(
            paint(Style::AccentBold(Accent::EightBit), "\u{280b}", true),
            "\u{1b}[1;38;5;166m\u{280b}\u{1b}[0m"
        );
        assert_ne!(
            paint(Style::AccentBold(Accent::TrueColor), "\u{280b}", true),
            paint(Style::AccentBold(Accent::EightBit), "\u{280b}", true),
            "the bold forms differ too; one shared bold escape would be one form wearing a name"
        );
        // The fallback pair differs only in the colour part: replace the colour with the other form's
        // and the bytes match, so the bold prefix and the reset cannot drift apart between them.
        assert_eq!(
            paint(Style::AccentBold(Accent::EightBit), "\u{280b}", true)
                .replace("38;5;166", "38;2;233;84;32"),
            paint(Style::AccentBold(Accent::TrueColor), "\u{280b}", true)
        );
        assert_eq!(
            paint(Style::Accent(Accent::EightBit), "\u{280b}", true)
                .replace("38;5;166", "38;2;233;84;32"),
            paint(Style::Accent(Accent::TrueColor), "\u{280b}", true)
        );
        // And the bold form is the plain one plus `1;`: the weight is the only thing added to it.
        assert_eq!(
            paint(Style::AccentBold(Accent::EightBit), "x", true).replace("1;38", "38"),
            paint(Style::Accent(Accent::EightBit), "x", true)
        );

        // `COLORTERM` naming a capability: the two spellings real terminals export, in either case.
        assert_eq!(accent_for(Some("truecolor")), Accent::TrueColor);
        assert_eq!(accent_for(Some("24bit")), Accent::TrueColor);
        assert_eq!(accent_for(Some("TrueColor")), Accent::TrueColor);
        // Everything else is the cube, and unset is what a pipe and a bare term both give.
        assert_eq!(accent_for(None), Accent::EightBit);
        assert_eq!(accent_for(Some("256")), Accent::EightBit);
        assert_eq!(accent_for(Some("yes")), Accent::EightBit);
        assert_eq!(accent_for(Some("")), Accent::EightBit);
        // A value that is not UTF-8 never reaches the rule as text, so it is the same fallback.
        assert_eq!(accent_for(None), Accent::EightBit);
    }

    /// The ink table, and that `paint` is the only function that makes an escape.
    #[test]
    fn an_enabled_painter_wraps_the_text_in_one_escape() {
        let ink = Painter::new(true, Accent::EightBit);
        assert_eq!(ink.bold("Section"), "\u{1b}[1mSection\u{1b}[0m");
        assert_eq!(ink.green("yes"), "\u{1b}[32myes\u{1b}[0m");
        assert_eq!(ink.yellow("?"), "\u{1b}[33m?\u{1b}[0m");
        assert_eq!(ink.red("- x"), "\u{1b}[31m- x\u{1b}[0m");
        assert_eq!(ink.dim("behind"), "\u{1b}[2mbehind\u{1b}[0m");
        assert_eq!(paint(Style::Dim, "x", true), "\u{1b}[2mx\u{1b}[0m");
        // The accent's two weights: the spinner's frame keeps the colour alone, a heading carries the
        // bold too, and neither is two escapes from a call site.
        assert_eq!(ink.accent("\u{280b}"), "\u{1b}[38;5;166m\u{280b}\u{1b}[0m");
        assert_eq!(
            ink.accent_bold("Section"),
            "\u{1b}[1;38;5;166mSection\u{1b}[0m"
        );
        // A plain painter over the same text is the identity, so the two differ by the escape only.
        assert_eq!(
            strip_escapes(&ink.bold("Section")),
            Painter::plain().bold("Section")
        );
        assert_eq!(
            strip_escapes(&ink.accent_bold("Section")),
            Painter::plain().accent_bold("Section")
        );
    }

    /// The three ways colour is off (docs/spec/output.md): stdout is not a terminal — a pipe, a file, or the
    /// container matrix, whose cases read captured output — `--no-color`, and `NO_COLOR` set to any
    /// value, the empty one included. What this does **not** cover is the accent choice itself: the
    /// TTY gate is exercised by the matrix, but which of the two accent forms is printed is pinned by
    /// the unit tests below and was observed by hand on a PTY, and no container case reads a TTY.
    /// Each one alone is enough, and each one must leave the report byte for byte as the plain one.
    #[test]
    fn a_report_with_colour_off_is_the_plain_report_byte_for_byte() {
        let (apt, inventory, plan) = sample_plan("colour-off");
        let plain = painted_report(Painter::plain(), &apt, &inventory, &plan);
        for (stdout_is_terminal, no_color_flag, no_color_set) in [
            (false, false, false),
            (true, true, false),
            (true, false, true),
        ] {
            // The accent is the exact colour here, so the gate is proved to win over it: a run with
            // colour off makes no escape whichever form the accent would have taken.
            let ink = Painter::new(
                colour_enabled(stdout_is_terminal, no_color_flag, no_color_set),
                Accent::TrueColor,
            );
            assert_eq!(
                painted_report(ink, &apt, &inventory, &plan),
                plain,
                "stdout a terminal: {stdout_is_terminal}, --no-color: {no_color_flag}, NO_COLOR set: {no_color_set}"
            );
        }
        // What a capture sees: no escape sequence at all, which is what the container matrix greps.
        assert!(
            !plain.iter().any(|line| line.contains('\u{1b}')),
            "{plain:?}"
        );
    }

    /// The same report painted: every other byte identical, and each docs/spec/output.md site carries the
    /// ink it names. Column width is part of the comparison, so painting a cell before padding it
    /// would fail here.
    #[test]
    fn a_coloured_report_differs_from_the_plain_one_only_by_escapes() {
        let (apt, inventory, plan) = sample_plan("colour-escapes");
        let plain = painted_report(Painter::plain(), &apt, &inventory, &plan);
        let coloured = painted_report(
            Painter::new(true, Accent::EightBit),
            &apt,
            &inventory,
            &plan,
        );
        assert_ne!(coloured, plain, "something must be painted");
        let stripped: Vec<String> = coloured.iter().map(|line| strip_escapes(line)).collect();
        assert_eq!(stripped, plain);

        // Site by site (docs/spec/output.md): the accent on the identity line and every section heading,
        // and in the bold form `SGR 1;38;5;166` — one sequence, because the weight is what separates
        // the structure ink from the semantic red; bold on the recommended host alone otherwise;
        // green `yes` and `+` lines; yellow `no` and `?`; red rejection reasons and `-` lines; dim
        // `behind`, `speed` and `latency`.
        let any = |needle: &str| coloured.iter().any(|line| line.contains(needle));
        assert!(
            coloured[0].starts_with("\u{1b}[1;38;5;166mapt-scout 0.1.0"),
            "{}",
            coloured[0]
        );
        assert!(any("\u{1b}[1;38;5;166mSources "));
        assert!(any("\u{1b}[1;38;5;166mRanked — "));
        assert!(any("\u{1b}[1;38;5;166mDetail\u{1b}[0m"));
        assert!(any("\u{1b}[1;38;5;166mRecommendation\u{1b}[0m"));
        assert!(any("\u{1b}[1;38;5;166mRejected — 1\u{1b}[0m"));
        assert!(any("\u{1b}[1;38;5;166mPlanned change "));
        // No accent site lost the weight: a heading at the plain accent, and the identity line at it,
        // would be the reading the human rejected — orange next to red with nothing else to tell them
        // apart. Each one is named, so a site that reverts fails its own assertion.
        for site in [
            "\u{1b}[38;5;166mapt-scout ",
            "\u{1b}[38;5;166mSources ",
            "\u{1b}[38;5;166mRanked — ",
            "\u{1b}[38;5;166mDetail\u{1b}[0m",
            "\u{1b}[38;5;166mRecommendation\u{1b}[0m",
            "\u{1b}[38;5;166mRejected — 1\u{1b}[0m",
            "\u{1b}[38;5;166mPlanned change ",
        ] {
            assert!(
                !any(site),
                "this accent site lost its bold and is the plain accent again: {site}"
            );
        }
        // The bold that used to be the heading ink is gone: the accent replaced it, and both inks on
        // one heading would be a vocabulary nobody asked for.
        assert!(!any("\u{1b}[1mSources"), "{coloured:?}");
        assert!(!any("\u{1b}[1mRanked"), "{coloured:?}");
        // The recommended host keeps bold.
        assert!(any("\u{1b}[1mhttps://mirror.example/ubuntu/\u{1b}[0m"));
        // And neither accent weight reaches a semantic cell: a table cell, a diff line, a rejection
        // reason and a dim column heading keep the ink docs/spec/output.md gives them and gain nothing.
        // Both forms are probed, because a cell painted in the bold accent does not contain the plain
        // accent's opening bytes.
        for cell in [
            "yes", "no", "?", "behind", "speed", "latency", "404", "- ", "+ ", "12929",
        ] {
            for ink in ["\u{1b}[38;5;166m", "\u{1b}[1;38;5;166m"] {
                let painted = format!("{ink}{cell}");
                assert!(
                    !any(&painted),
                    "the accent reached the semantic cell {painted}: {coloured:?}"
                );
            }
        }
        assert!(any("\u{1b}[2mbehind\u{1b}[0m"));
        assert!(any("\u{1b}[2m     speed\u{1b}[0m"));
        assert!(any("\u{1b}[2m  latency\u{1b}[0m"));
        assert!(any("\u{1b}[32myes\u{1b}[0m"));
        assert!(any("\u{1b}[33mno\u{1b}[0m"));
        // `?` is a yellow cell too: "could not check" is never painted like a pass.
        assert!(
            coloured
                .iter()
                .any(|line| line.contains("\u{1b}[33m?\u{1b}[0m")),
            "no yellow ? cell: {coloured:?}"
        );
        assert!(any("\u{1b}[31m  404"));
        assert!(any("\u{1b}[31m    - http://archive.ubuntu.com/ubuntu"));
        assert!(any("\u{1b}[32m    + https://mirror.example/ubuntu/"));
    }

    /// `--no-color` is a flag of its own and has no short form, so no one can bundle or guess it
    /// (docs/spec/cli.md: the one implemented flag without one).
    #[test]
    fn no_color_parses_and_has_no_short_form() {
        let args =
            parse_args_from(["--no-color"].map(str::to_string)).expect("--no-color is a flag");
        assert!(args.no_color);
        assert!(
            !parse_args_from(std::iter::empty::<String>())
                .expect("no flags")
                .no_color
        );
        // `-N` and every other guess stay an unknown option, and one that exits 2.
        for argv in ["-N", "-C", "-x"] {
            let err = parse_args_from([argv].map(str::to_string))
                .expect_err(&format!("{argv} must be refused"));
            assert_eq!(err, format!("unknown option '{argv}'; try --help"));
        }
    }

    /// `--help` stays in sync with what the run does: the flag is listed, and the help says colour and
    /// the progress line are for a terminal only, because that is the difference a user sees between
    /// a run here and the same run in a pipe.
    #[test]
    fn the_help_lists_no_color_and_says_display_is_terminal_only() {
        assert!(HELP.contains("--no-color"), "{HELP}");
        assert!(
            HELP.contains("colour and the progress line are terminal-only"),
            "{HELP}"
        );
        assert!(HELP.contains("NO_COLOR is unset"), "{HELP}");
        // The flag has no short form, so the help must not invent one beside it.
        assert!(!HELP.contains("-N, --no-color"), "{HELP}");
    }

    /// The test sink: what the run would have shown, in order, with no terminal anywhere. `events`
    /// keeps all three calls in one sequence, because "was that frame drawn after the summary" is a
    /// question about order that three separate vectors cannot answer.
    #[derive(Default)]
    struct RecordingSink {
        lines: Vec<String>,
        clears: usize,
        settled: Vec<String>,
        events: Vec<String>,
    }

    impl Sink for RecordingSink {
        fn rewrite(&mut self, line: &PhaseLine) {
            let shown = shown(line);
            self.events.push(format!("rewrite:{shown}"));
            self.lines.push(shown);
        }

        fn clear(&mut self) {
            self.clears += 1;
            self.events.push("clear".to_string());
        }

        fn settle(&mut self, line: &PhaseLine) {
            let shown = shown(line);
            self.events.push(format!("settle:{shown}"));
            self.settled.push(shown);
        }
    }

    /// One phase line as a test reads it: the frame cell when the line carries one, then the text.
    /// No paint is in the record, because the sink that paints is the only owner of its bytes
    /// (docs/spec/tui.md, TUI-13).
    fn shown(line: &PhaseLine) -> String {
        match line.frame {
            Some(frame) => format!("{frame} {}", line.text),
            None => line.text.clone(),
        }
    }

    /// The distinct lines a run drew, in order, with the frame cell and any repeated frame of the same
    /// text taken out: the animation redraws one line, so "which lines did it show" is the sequence of
    /// distinct texts whatever the frames did or how many of them a slow ticker squeezed in.
    fn drawn(progress: &Progress<RecordingSink>) -> Vec<String> {
        let sink = lock(&progress.sink);
        let mut out: Vec<String> = Vec::new();
        for line in &sink.lines {
            let text = match line.split_once(' ') {
                Some((_, rest)) => rest.to_string(),
                None => line.clone(),
            };
            if out.last() != Some(&text) {
                out.push(text);
            }
        }
        out
    }

    /// The real sink's whole job: rewrite in place and erase what it leaves, so a shorter line never
    /// leaves the tail of a longer one behind and the summary stops being transient.
    #[test]
    fn the_stderr_sink_rewrites_in_place_and_erases_what_it_leaves() {
        let mut sink = StderrSink::with_writer(Painter::plain(), Vec::new());
        sink.rewrite(&PhaseLine::named("ranking"));
        sink.clear();
        sink.settle(&PhaseLine::settled(
            "done — 1 usable, 0 rejected in 0.2 s".to_string(),
        ));
        assert_eq!(
            String::from_utf8(sink.err).expect("UTF-8"),
            "\rranking\u{1b}[K\r\u{1b}[K\rdone — 1 usable, 0 rejected in 0.2 s\u{1b}[K\n"
        );
    }

    /// One phase line exactly as the real sink writes it, so the bytes a terminal would receive for
    /// that line are asserted without a terminal anywhere (docs/spec/tui.md, TUI-13).
    fn written(line: &PhaseLine, ink: Painter) -> String {
        let mut sink = StderrSink::with_writer(ink, Vec::new());
        sink.rewrite(line);
        String::from_utf8(sink.err).expect("UTF-8")
    }

    /// A piped or logged stderr is silent: no line, no frame, no thread — nothing is started to draw
    /// one, so the silence is structural rather than a branch inside the loop (docs/spec/output.md).
    #[test]
    fn progress_writes_nothing_when_stderr_is_not_a_terminal() {
        let mut progress = Progress::new(RecordingSink::default(), false);
        assert!(progress.ticker.is_none(), "no terminal, no animation");
        progress.load();
        progress.reference();
        progress.probe(1, 3);
        progress.probe(2, 3);
        progress.probe(3, 3);
        progress.ranked();
        progress.clear();
        progress.finish(4, 0);
        let sink = lock(&progress.sink);
        assert!(sink.events.is_empty(), "{:?}", sink.events);
        assert!(sink.lines.is_empty(), "{:?}", sink.lines);
        assert_eq!(sink.clears, 0);
        assert!(sink.settled.is_empty(), "{:?}", sink.settled);
    }

    /// A re-probe reports through the screen that owns the terminal: the inline progress starts no
    /// animation thread and hands every phase, count and settled line to its sink on the calling
    /// thread, in the same words the first probe uses (docs/spec/tui.md, TUI-15 and TUI-13).
    #[test]
    fn an_inline_progress_draws_through_its_sink_and_starts_no_thread() {
        let mut progress = Progress::inline(RecordingSink::default());
        assert!(
            progress.ticker.is_none(),
            "a re-probe must not draw the terminal from a second thread"
        );
        progress.load();
        progress.probe(0, 2);
        progress.probe(1, 2);
        progress.probe(2, 2);
        progress.ranked();
        progress.finish(1, 1);
        let sink = lock(&progress.sink);
        assert_eq!(
            sink.lines,
            [
                "loading the mirror list",
                "probing 2 mirrors\u{2026} 0/2",
                "probing 2 mirrors\u{2026} 1/2",
                "probing 2 mirrors\u{2026} 2/2",
                "ranking",
            ],
            "a re-probe shows the first probe's lines"
        );
        assert_eq!(sink.settled.len(), 1, "{:?}", sink.settled);
        assert!(
            sink.settled[0].starts_with("done \u{2014} 1 usable, 1 rejected in"),
            "{:?}",
            sink.settled
        );
        // A phase and a count each replace the one line, and only the summary stays as its own line:
        // nothing erases the terminal the screen is drawing on.
        let (last, drawn) = sink.events.split_last().expect("the summary");
        assert_eq!(last, &format!("settle:{}", sink.settled[0]));
        assert!(
            drawn.iter().all(|event| event.starts_with("rewrite:")),
            "an inline progress cleared the terminal mid-run: {:?}",
            sink.events
        );
    }

    /// At a terminal the run names each phase it is in and how far probing got, and it ends with the one
    /// summary line: nothing transient survives into the report (docs/spec/output.md).
    #[test]
    fn progress_names_each_phase_and_ends_with_the_summary() {
        let mut progress = Progress::new(RecordingSink::default(), true);
        progress.load();
        progress.reference();
        progress.probe(1, 3);
        progress.probe(2, 3);
        progress.probe(3, 3);
        progress.ranked();
        // A warning that lands mid-run erases the live line instead of sharing it.
        progress.clear();
        progress.finish(4, 0);
        // The animation is joined by `finish`, so every line it drew is already in the sink.
        assert_eq!(
            drawn(&progress),
            [
                "loading the mirror list",
                "verifying the reference",
                "probing 3 mirrors… 1/3",
                "probing 3 mirrors… 2/3",
                "probing 3 mirrors… 3/3",
                "ranking",
            ]
        );
        let sink = lock(&progress.sink);
        assert_eq!(sink.clears, 1);
        assert_eq!(sink.settled.len(), 1, "one summary, and nothing after it");
        let summary = &sink.settled[0];
        let number = summary
            .strip_prefix("done — 4 usable, 0 rejected in ")
            .and_then(|rest| rest.strip_suffix(" s"))
            .unwrap_or_else(|| panic!("not the summary line: {summary}"));
        assert!(number.parse::<f64>().is_ok(), "{summary}");
    }

    /// One candidate is not "1 mirrors": the line counts the way a person says it.
    #[test]
    fn a_single_candidate_is_not_plural() {
        assert_eq!(probing_line(1, 1), "probing 1 mirror… 1/1");
        assert_eq!(probing_line(1, 3), "probing 3 mirrors… 1/3");
    }

    /// "The candidates probed so far" (docs/spec/output.md): the count comes from the probes that have
    /// finished, not from the joins, so it starts at the truth and moves while the slow ones run —
    /// with the first probe slow, a join-driven count would sit on `1/2` while `2/2` was the truth.
    #[test]
    fn the_probe_count_follows_the_probes_that_finished() {
        let slow = thread::spawn(|| thread::sleep(Duration::from_millis(60)));
        let quick = thread::spawn(|| ());
        let mut progress = Progress::new(RecordingSink::default(), true);
        assert_eq!(await_probes(vec![slow, quick], &mut progress).len(), 2);
        let frames = drawn(&progress);
        // The first frame is honest: nothing has finished yet, so it does not claim one.
        assert_eq!(
            frames.first().map(String::as_str),
            Some("probing 2 mirrors… 0/2")
        );
        let counts: Vec<usize> = frames
            .iter()
            .map(|frame| {
                frame
                    .split_once('/')
                    .and_then(|(left, _)| left.split_whitespace().next_back())
                    .and_then(|n| n.parse().ok())
                    .unwrap_or_else(|| panic!("not a counting frame: {frame}"))
            })
            .collect();
        assert!(counts.len() >= 2, "{frames:?}");
        // Each frame counts exactly one more than the one before it, so the line never claims a probe
        // that is not done, never stands still while a probe lands, and reaches the whole batch.
        // Strict because `drawn` already dropped a repeated text: a count that repeated after a poll
        // interval cannot survive it, so `<=` would only give up the claim.
        assert!(counts.windows(2).all(|w| w[0] < w[1]), "{frames:?}");
        assert_eq!(counts.last(), Some(&2));
    }

    /// The one widening probes more candidates into the same set, so the line continues the count:
    /// a viewer who saw `2/2` is never shown `0/1` next (docs/spec/output.md: `n/m` is the candidates
    /// probed **so far** in the run).
    #[test]
    fn the_probe_count_continues_into_the_widening_pass() {
        let mut progress = Progress::new(RecordingSink::default(), true);
        assert_eq!(
            await_probes(
                vec![thread::spawn(|| ()), thread::spawn(|| ())],
                &mut progress
            )
            .len(),
            2
        );
        // The second pass is the one widening's batch.
        await_probes(vec![thread::spawn(|| ())], &mut progress);
        let counts: Vec<(usize, usize)> = drawn(&progress)
            .iter()
            .map(|frame| {
                let (_, counted) = frame
                    .split_once('…')
                    .unwrap_or_else(|| panic!("not a counting frame: {frame}"));
                let (done, total) = counted
                    .trim()
                    .split_once('/')
                    .unwrap_or_else(|| panic!("not a counting frame: {frame}"));
                (
                    done.parse()
                        .unwrap_or_else(|_| panic!("not a frame: {frame}")),
                    total
                        .parse()
                        .unwrap_or_else(|_| panic!("not a frame: {frame}")),
                )
            })
            .collect();
        assert_eq!(counts.first(), Some(&(0, 2)), "{:?}", drawn(&progress));
        assert_eq!(
            counts.last(),
            Some(&(3, 3)),
            "the union is counted to its end: {:?}",
            drawn(&progress)
        );
        assert!(
            counts
                .windows(2)
                .all(|w| w[0].0 <= w[1].0 && w[0].1 <= w[1].1),
            "the line never goes backwards: {:?}",
            drawn(&progress)
        );
        assert!(
            counts.iter().any(|&(_, total)| total == 3),
            "the widening pass raises the total: {:?}",
            drawn(&progress)
        );
    }

    /// A run whose own country the page does not name probes nothing before it widens, and an empty
    /// candidate set has no count to show: no `0/0` line that a viewer reads as a stuck run.
    #[test]
    fn an_empty_candidate_set_shows_no_probing_line() {
        let mut progress = Progress::new(RecordingSink::default(), true);
        let none: Vec<thread::JoinHandle<()>> = Vec::new();
        assert!(await_probes(none, &mut progress).is_empty());
        assert!(drawn(&progress).is_empty(), "{:?}", drawn(&progress));
        // The widening pass that follows counts from that zero, so its first line is still honest.
        await_probes(vec![thread::spawn(|| ())], &mut progress);
        assert_eq!(
            drawn(&progress).first().map(String::as_str),
            Some("probing 1 mirror… 0/1")
        );
    }

    /// The frame is a pure function of the time a phase has been active: ten Braille cells, one every
    /// `SPIN_INTERVAL`, and it starts over rather than sticking (docs/spec/output.md).
    #[test]
    fn the_spinner_frame_is_a_pure_function_of_time() {
        assert_eq!(SPIN, ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏']);
        // Every cell is one character inside the Braille block, so a frame never shifts the text it
        // carries and a captured line is one cell plus the text.
        assert!(SPIN.iter().all(|c| c.to_string().chars().count() == 1));
        assert!(SPIN.iter().all(|c| ('\u{2800}'..='\u{28ff}').contains(c)));
        assert_eq!(spinner_frame(Duration::ZERO), '⠋');
        assert_eq!(spinner_frame(Duration::from_millis(99)), '⠋');
        assert_eq!(spinner_frame(Duration::from_millis(100)), '⠙');
        assert_eq!(spinner_frame(Duration::from_millis(300)), '⠸');
        // Ten frames, then it starts over: an eleven-second phase is still moving, not stuck.
        assert_eq!(spinner_frame(Duration::from_millis(1_000)), '⠋');
        assert_eq!(spinner_frame(Duration::from_millis(1_100)), '⠙');
    }

    /// The one line a frame carries: the frame for the time the phase has been active, the role that
    /// frame is painted from, and the phase's own text, so the probing count rides inside the same
    /// line instead of becoming a second line (docs/spec/output.md). No byte of the line is painted
    /// or escaped here: the face that draws it decides that, so a surface that draws cells never
    /// receives a sequence the run already spelled (docs/spec/tui.md, TUI-13).
    #[test]
    fn the_frame_line_carries_the_probing_count() {
        let line = phase_line(Duration::from_millis(200), &probing_line(2, 3));
        assert_eq!(line.role, Role::Accent, "the frame is the accent role");
        assert_eq!(line.frame, Some('⠹'), "the frame follows the time");
        assert_eq!(line.text, "probing 3 mirrors… 2/3");
        assert!(
            !line.text.contains('\u{1b}'),
            "the seam carries no escape byte: {}",
            line.text
        );
        // One line, whatever it carries: no newline, and the frame is the first cell.
        let line = phase_line(Duration::ZERO, "ranking");
        assert_eq!(line.frame, Some('⠋'));
        assert_eq!(shown(&line), "⠋ ranking");
        assert_eq!(shown(&line).lines().count(), 1);
        // A settled line is plain text with no frame and no accent role.
        let settled = PhaseLine::settled(String::from("done — 3 usable, 0 rejected in 1.0 s"));
        assert_eq!(settled.role, Role::Plain);
        assert_eq!(settled.frame, None);
    }

    /// The spinner's frame is the accent and the phase's words beside it are not (docs/spec/output.md):
    /// the Braille cell is painted, the text is left exactly as a plain run prints it, and the two
    /// accent forms differ on the same frame.
    #[test]
    fn the_accent_paints_the_spinner_frame_and_not_the_phase_text() {
        let line = phase_line(Duration::ZERO, "loading the mirror list");
        let eight = written(&line, Painter::new(true, Accent::EightBit));
        assert_eq!(
            eight,
            "\r\u{1b}[38;5;166m⠋\u{1b}[0m loading the mirror list\u{1b}[K"
        );
        // The text after the frame cell is not painted in any form: the escapes on the line are the
        // frame's own and the erase of the line's tail.
        let (_, tail) = eight
            .split_once("\u{1b}[0m ")
            .expect("the painted frame, its reset and a space");
        let text = tail
            .strip_suffix("\u{1b}[K")
            .expect("the erase of the line's tail");
        assert_eq!(
            text, "loading the mirror list",
            "the phase text is painted: {tail}"
        );

        let true_color = written(&line, Painter::new(true, Accent::TrueColor));
        assert_eq!(
            true_color,
            "\r\u{1b}[38;2;233;84;32m⠋\u{1b}[0m loading the mirror list\u{1b}[K"
        );
        assert_ne!(eight, true_color);

        // Colour off on the very line the animation draws: the bytes a pipe and a log see.
        assert_eq!(
            written(&line, Painter::plain()),
            "\r⠋ loading the mirror list\u{1b}[K"
        );
        // A settled line has no frame, so the plain face paints nothing on it whichever ink it has.
        let settled = PhaseLine::settled(String::from("done — 1 usable, 0 rejected in 0.2 s"));
        assert_eq!(
            written(&settled, Painter::new(true, Accent::TrueColor)),
            "\rdone — 1 usable, 0 rejected in 0.2 s\u{1b}[K"
        );
    }

    /// The painting reaches the real sink through the ticker: `Progress` starts one animation and the
    /// sink paints the frame it hands over, so the first frame a terminal would show is the accented
    /// one and nothing else on the line is.
    #[test]
    fn the_progress_line_carries_the_accent_when_colour_is_on() {
        let ink = Painter::new(true, Accent::EightBit);
        let mut progress = Progress::new(StderrSink::with_writer(ink, Vec::new()), true);
        progress.load();
        progress.stop();
        let sink = lock(&progress.sink);
        let bytes = String::from_utf8(sink.err.clone()).expect("UTF-8");
        let first = bytes
            .strip_prefix('\r')
            .and_then(|rest| rest.split_once("\u{1b}[K"))
            .map(|(frame, _)| frame.to_string())
            .unwrap_or_else(|| panic!("the loading phase drew no frame: {bytes:?}"));
        assert_eq!(first, "\u{1b}[38;5;166m⠋\u{1b}[0m loading the mirror list");
        assert!(
            bytes
                .split('\r')
                .filter(|frame| !frame.is_empty() && *frame != "\u{1b}[K")
                .all(|frame| frame.contains("loading the mirror list")),
            "every frame carries the phase text: {bytes:?}"
        );
        assert!(
            !bytes.contains("done —"),
            "a run that stopped before ranking prints no summary: {bytes:?}"
        );
    }

    /// The animation's loop with no thread and no sleep: a synthetic phase of three ticks draws four
    /// frames, each carrying the same text, and the frames advance **because time passed** and not
    /// because a count changed — the difference a still, count-driven line could not show.
    #[test]
    fn the_ticker_advances_a_frame_every_tick() {
        let mut sink = RecordingSink::default();
        let (ack, acked) = mpsc::sync_channel(1);
        let script = [
            Wake::Message(Tick::Text("probing 3 mirrors… 1/3".to_string(), ack)),
            Wake::Timeout,
            Wake::Timeout,
            Wake::Timeout,
            Wake::Message(Tick::Stop),
        ];
        let mut waits = script.into_iter();
        run_ticker(&mut sink, move |_| {
            waits.next().expect("the script ends with Stop")
        });
        assert_eq!(
            sink.lines,
            [
                "⠋ probing 3 mirrors… 1/3",
                "⠙ probing 3 mirrors… 1/3",
                "⠹ probing 3 mirrors… 1/3",
                "⠸ probing 3 mirrors… 1/3",
            ]
        );
        // The text never changed, and the four lines are four different frames: that is the whole fix.
        assert_eq!(
            sink.lines
                .iter()
                .filter_map(|l| l.chars().next())
                .collect::<Vec<char>>(),
            SPIN[..4].to_vec()
        );
        // The draw was acknowledged only after it happened.
        assert_eq!(acked.try_recv(), Ok(()));
    }

    /// The frame is a pure function of the time **this** phase has been active (docs/spec/output.md), so a
    /// phase starts on the first cell however long the run has been going, while a count change under
    /// the same phase leaves the clock where it was. Without the reset each phase's first frame would
    /// be a function of the whole run's elapsed time instead.
    #[test]
    fn a_new_phase_starts_the_frame_over_and_a_count_does_not() {
        let mut sink = RecordingSink::default();
        let script = [
            Wake::Message(Tick::Phase(probing_line(1, 3), {
                let (ack, _) = mpsc::sync_channel(1);
                ack
            })),
            Wake::Timeout,
            Wake::Timeout,
            // The same phase, one more probe finished: the clock keeps running.
            Wake::Message(Tick::Text(probing_line(2, 3), {
                let (ack, _) = mpsc::sync_channel(1);
                ack
            })),
            Wake::Timeout,
            // A new phase: the clock starts over, so its first frame is the first cell.
            Wake::Message(Tick::Phase("ranking".to_string(), {
                let (ack, _) = mpsc::sync_channel(1);
                ack
            })),
            Wake::Timeout,
            Wake::Message(Tick::Stop),
        ];
        let mut waits = script.into_iter();
        run_ticker(&mut sink, move |_| {
            waits.next().expect("the script ends with Stop")
        });
        assert_eq!(
            sink.lines,
            [
                "⠋ probing 3 mirrors… 1/3",
                "⠙ probing 3 mirrors… 1/3",
                "⠹ probing 3 mirrors… 1/3",
                // The count changed and the cell did not: the phase's clock kept running.
                "⠹ probing 3 mirrors… 2/3",
                "⠸ probing 3 mirrors… 2/3",
                // A new phase opens on the first cell, whatever the run had already drawn.
                "⠋ ranking",
                "⠙ ranking",
            ]
        );
    }

    /// A warning keeps its own line: `hide` erases the live line and acknowledges the erase, so nothing
    /// the animation drew can sit over the warning, and the next phase starts a fresh line
    /// (docs/spec/output.md).
    #[test]
    fn the_ticker_hides_the_line_before_a_warning_and_resumes() {
        let mut sink = RecordingSink::default();
        let (shown, drawn_ack) = mpsc::sync_channel(1);
        let (hidden, hidden_ack) = mpsc::sync_channel(1);
        let script = [
            Wake::Message(Tick::Text("verifying the reference".to_string(), shown)),
            Wake::Message(Tick::Hide(hidden)),
            Wake::Message(Tick::Text("ranking".to_string(), {
                let (ack, _) = mpsc::sync_channel(1);
                ack
            })),
            Wake::Message(Tick::Stop),
        ];
        let mut waits = script.into_iter();
        run_ticker(&mut sink, move |_| {
            waits.next().expect("the script ends with Stop")
        });
        assert_eq!(sink.events.len(), 3, "{:?}", sink.events);
        assert_eq!(sink.events[0], "rewrite:⠋ verifying the reference");
        assert_eq!(sink.events[1], "clear");
        // The line comes back with the next phase, so the animation resumes instead of stopping.
        assert!(sink.events[2].ends_with("ranking"), "{:?}", sink.events);
        // Both acknowledgements were sent, which is what makes "the line is gone" a fact.
        assert_eq!(drawn_ack.try_recv(), Ok(()));
        assert_eq!(hidden_ack.try_recv(), Ok(()));
    }

    /// The run's own `clear` reaches the animation, so a warning mid-run erases the live line instead
    /// of sharing it, and the animation draws again for the phase that follows.
    #[test]
    fn progress_hands_the_live_line_back_before_a_warning() {
        let mut progress = Progress::new(RecordingSink::default(), true);
        progress.load();
        progress.clear();
        progress.ranked();
        progress.finish(1, 0);
        let sink = lock(&progress.sink);
        let at = sink
            .events
            .iter()
            .position(|e| e == "clear")
            .unwrap_or_else(|| panic!("the clear never reached the sink: {:?}", sink.events));
        assert_eq!(sink.clears, 1);
        assert!(
            sink.events[at - 1].ends_with("loading the mirror list"),
            "the cleared line was not the phase on screen: {:?}",
            sink.events
        );
        assert!(
            sink.events[at + 1].ends_with("ranking"),
            "the animation did not resume: {:?}",
            sink.events
        );
    }

    /// The animation never outlives the summary: it is joined before the `done` line is written, so no
    /// frame can land on the summary or on the report's first line (docs/spec/output.md).
    #[test]
    fn progress_stops_its_ticker_before_the_done_line() {
        let mut progress = Progress::new(RecordingSink::default(), true);
        progress.load();
        progress.ranked();
        progress.finish(4, 0);
        let sink = lock(&progress.sink);
        let settled = sink
            .events
            .iter()
            .position(|e| e.starts_with("settle:"))
            .unwrap_or_else(|| panic!("no summary: {:?}", sink.events));
        assert_eq!(
            settled,
            sink.events.len() - 1,
            "a frame was drawn after the summary: {:?}",
            sink.events
        );
        assert!(
            sink.events[settled].starts_with("settle:done — 4 usable, 0 rejected in "),
            "{:?}",
            sink.events
        );
    }

    /// `stop` joins: once it returns the animation cannot draw again, which is what makes an early
    /// `return Err` in `run()` safe — the progress owns the animation and its `Drop` stops it.
    #[test]
    fn stopping_the_animation_joins_it() {
        let sink = Arc::new(Mutex::new(RecordingSink::default()));
        let mut ticker = Ticker::start(Arc::clone(&sink));
        ticker.text("ranking".to_string());
        ticker.hide();
        let drawn_before = lock(&sink).events.len();
        assert!(drawn_before >= 2, "{:?}", lock(&sink).events);
        ticker.stop();
        assert!(ticker.handle.is_none(), "the thread was not joined");
        // A message after the join has nobody to draw it: the thread has ended.
        ticker.text("probing 3 mirrors… 3/3".to_string());
        assert_eq!(lock(&sink).events.len(), drawn_before);
    }

    /// An early exit stops and joins the animation **before** it prints: the line is erased, no
    /// `done` line follows a run with no count, and nothing can draw a frame over the report that
    /// prints next (docs/spec/output.md). Hiding the line and printing while the thread still lived was the
    /// earlier shape, and it left the report's first line at the mercy of a frame.
    #[test]
    fn an_early_stop_joins_the_animation_before_the_report() {
        let mut progress = Progress::new(RecordingSink::default(), true);
        progress.load();
        progress.stop();
        let stopped = lock(&progress.sink).events.clone();
        assert_eq!(
            stopped.last().map(String::as_str),
            Some("clear"),
            "the live line was not the last thing drawn: {stopped:?}"
        );
        assert_eq!(
            stopped.iter().filter(|e| *e == "clear").count(),
            1,
            "the one erase came from the stop: {stopped:?}"
        );
        assert!(
            progress.ticker.as_ref().is_some_and(|t| t.handle.is_none()),
            "the animation outlived the stop"
        );
        assert!(
            lock(&progress.sink).settled.is_empty(),
            "an early stop has no count, so it prints no summary"
        );
        // A phase named after the join draws nothing: there is no thread left to draw it.
        progress.load();
        progress.stop();
        assert_eq!(lock(&progress.sink).events, stopped);
    }

    /// A piped run has no animation to stop, and stopping one is neither an error nor a line.
    #[test]
    fn stopping_a_piped_run_writes_nothing() {
        let mut progress = Progress::new(RecordingSink::default(), false);
        progress.stop();
        let sink = lock(&progress.sink);
        assert!(sink.events.is_empty(), "{:?}", sink.events);
    }

    /// The one line that survives, with one decimal place, as docs/spec/output.md spells it.
    #[test]
    fn the_summary_line_has_one_decimal_place() {
        assert_eq!(
            done_line(4, 0, Duration::from_millis(3_100)),
            "done — 4 usable, 0 rejected in 3.1 s"
        );
        assert_eq!(
            done_line(2, 7, Duration::from_millis(59_940)),
            "done — 2 usable, 7 rejected in 59.9 s"
        );
        // The counts come from the ranked title, which a run with nothing usable still carries.
        assert_eq!(
            done_line(0, 0, Duration::from_millis(40)),
            "done — 0 usable, 0 rejected in 0.0 s"
        );
    }

    #[test]
    fn the_closing_line_of_a_write_escapes_the_uri_it_interpolates() {
        let touched = Vec::new();
        let line = write_closing_block(
            &touched,
            "http://m.example/\u{1b}[31mubuntu",
            next_step_hint(),
        );
        let flat = line.replace('\n', " ");
        assert!(
            !flat.chars().any(char::is_control),
            "raw control character in {line}"
        );
        assert!(
            line.contains("\\x1b"),
            "the escape is not spelled out: {line}"
        );
    }

    #[test]
    fn the_rejected_note_escapes_every_url_it_lists() {
        let url = "http://m.example/\u{1b}]8;;http://evil/\u{7}";
        let note = rejected_note("Launchpad", &[url.to_string()]).expect("a note");
        assert!(
            !note.chars().any(char::is_control),
            "raw control character in {note}"
        );
        assert!(note.contains("\\x1b") && note.contains("\\x07"));
    }

    #[test]
    fn the_rejected_section_escapes_a_host_taken_from_a_url() {
        let rejected = vec![Rejected {
            host: "m.example\u{1b}[2J".to_string(),
            kind: Reject::Other("bad host".to_string()),
            why: "no".to_string(),
        }];
        let lines = rejected_section(&rejected, Painter::plain());
        for line in &lines {
            assert!(
                !line.chars().any(char::is_control),
                "raw control character in {line}"
            );
        }
    }

    #[test]
    fn the_report_rows_escape_a_url_with_a_control_character() {
        let status = verify::SignatureStatus::Unavailable("no gpgv".to_string());
        let row = Row {
            url: "http://m.example/\u{1b}[31mubuntu",
            updates_date: 0,
            lag_secs: 0,
            throughput_bps: 0,
            latency_ms: 0,
            signature: &status,
            as_cell: None,
            redirect_host: Some("other.example\u{9b}2J"),
        };
        let lines = ranked_rows(std::slice::from_ref(&row), Painter::plain());
        assert_no_control(&lines);
        if let Some(cell) = note_cell(&row) {
            assert_no_control(&[cell]);
        }
    }

    #[test]
    fn the_detail_block_escapes_the_url_the_country_and_the_as_name() {
        let status = verify::SignatureStatus::Unavailable("no gpgv".to_string());
        let url = "http://m.example/\u{9b}2J";
        let row = Row {
            url,
            updates_date: 0,
            lag_secs: 0,
            throughput_bps: 0,
            latency_ms: 0,
            signature: &status,
            as_cell: None,
            redirect_host: None,
        };
        let mut details = std::collections::HashMap::new();
        details.insert(
            url.to_string(),
            Detail {
                country: "LT\u{1b}[2J".to_string(),
                security_date: None,
                security_lag: None,
                redirected_to: Some("other.example\u{7}".to_string()),
            },
        );
        let mut resolved = std::collections::HashMap::new();
        resolved.insert(
            url.to_string(),
            ResolvedAs {
                ip: std::net::IpAddr::from([192, 0, 2, 1]),
                asn: "64496".to_string(),
                name: Some("Example\u{1b}]52;c;Zm9v\u{7}".to_string()),
            },
        );
        let lines = detail_section(
            std::slice::from_ref(&row),
            &details,
            &resolved,
            Painter::plain(),
        );
        assert_no_control(&lines);
    }

    #[test]
    fn the_tui_entry_escapes_the_country_it_shows() {
        let row = Row {
            url: "http://m.example/ubuntu/\u{1b}[2J",
            updates_date: 0,
            lag_secs: 0,
            throughput_bps: 1_000,
            latency_ms: 5,
            signature: &verify::SignatureStatus::Invalid(String::from("no")),
            as_cell: None,
            redirect_host: None,
        };
        let detail = Detail {
            country: String::from("L\u{9b}T"),
            security_date: None,
            security_lag: None,
            redirected_to: None,
        };
        let entry = tui_entry(0, &row, Some(&detail));
        assert!(entry.country.contains("\\x9b"), "{}", entry.country);
        assert!(!entry.country.contains('\u{9b}'), "{}", entry.country);
        assert!(!entry.host.is_empty());
    }
    #[test]
    fn the_verbose_rejection_line_escapes_the_reason_it_quotes() {
        let rejected = vec![Rejected {
            host: "m.example\u{1b}[2J".to_string(),
            kind: Reject::Other("no".to_string()),
            why: "unsupported relative redirect '\u{9b}2Jfoo'".to_string(),
        }];
        let lines = rejected_detail(&rejected, Painter::plain());
        assert_no_control(&lines);
    }

    /// The group label is composed by the probe (`Reject::Other` is `HTTP {code}`), so it is escaped
    /// with the host and the reason, not trusted because it looks short (D93).
    #[test]
    fn the_rejection_label_escapes_what_the_probe_composed() {
        let rejected = vec![Rejected {
            host: "m.example".to_string(),
            kind: Reject::Other("HTTP 4\u{9b}04".to_string()),
            why: "the server answered with a status".to_string(),
        }];
        let section = rejected_section(&rejected, Painter::plain());
        let detail = rejected_detail(&rejected, Painter::plain());
        assert_no_control(&section);
        assert_no_control(&detail);
        assert!(
            section
                .iter()
                .chain(detail.iter())
                .any(|line| line.contains("\\x9b")),
            "the escaped label is invisible: {section:?} {detail:?}"
        );
    }

    /// The TUI's refused rows carry a host, a short kind and a full reason, all from the probe:
    /// the renderer must be able to trust every one of them.
    #[test]
    fn the_tui_rejected_rows_escape_the_host_the_kind_and_the_reason() {
        let rejected = vec![Rejected {
            host: "m.example\u{1b}[2J".to_string(),
            kind: Reject::Other("no\u{9b}2J".to_string()),
            why: "unsupported\u{1b} redirect".to_string(),
        }];
        let rows = tui_rejected(&rejected);
        for value in [&rows[0].host, &rows[0].kind, &rows[0].why] {
            assert!(
                !value.chars().any(char::is_control),
                "a control character survived: {value}"
            );
        }
        assert!(rows[0].kind.contains("\\x9b"), "kind: {}", rows[0].kind);
    }

    /// Root, a landed write, a Result that was drawn and left, and a terminal that was restored:
    /// all five, and nothing else (docs/spec/apply.md, APPLY-15; docs/threat-model.md section 5,
    /// fact 9).
    #[test]
    fn the_refresh_runs_only_as_root_after_a_shown_left_result_on_a_restored_terminal() {
        assert!(should_refresh(true, true, true, true, true));
        for row in [
            (false, true, true, true, true),
            (true, false, true, true, true),
            (true, true, false, true, true),
            (true, true, true, false, true),
            (true, true, true, true, false),
        ] {
            assert!(
                !should_refresh(row.0, row.1, row.2, row.3, row.4),
                "a single missing fact must refuse the refresh: {row:?}"
            );
        }
    }

    /// A root run that landed a write and did not refresh says so in one escaped line; no other run
    /// prints one, because no refresh was owed (docs/spec/apply.md, APPLY-15).
    #[test]
    fn a_skipped_refresh_is_reported_for_a_terminal_failure_after_a_landed_write() {
        // Terminal failure after the landed write and after the Result was drawn: the error is
        // quoted (escaped where the line is composed).
        assert_eq!(
            refresh_skipped_line(
                true,
                true,
                true,
                true,
                false,
                Some("the terminal went away")
            )
            .as_deref(),
            Some(
                "refresh: skipped — the terminal failed before the Result screen was left: the terminal went away"
            )
        );
        let hostile =
            refresh_skipped_line(true, true, true, true, false, Some("bad \u{1b}[2J error"))
                .expect("a skipped line");
        assert!(
            !hostile.chars().any(char::is_control),
            "a raw control character reached the skipped line: {hostile}"
        );
        assert!(hostile.contains("\\x1b"), "{hostile}");

        // Draw failure: landed write, but the Result was never shown.
        assert_eq!(
            refresh_skipped_line(true, true, false, false, true, None).as_deref(),
            Some("refresh: skipped — the Result screen was not drawn and left")
        );
        // Read failure: shown, but never left by a key.
        assert_eq!(
            refresh_skipped_line(true, true, true, false, true, None).as_deref(),
            Some("refresh: skipped — the Result screen was not drawn and left")
        );
        // Restore failure: shown and left, terminal not restored.
        assert_eq!(
            refresh_skipped_line(true, true, true, true, false, None).as_deref(),
            Some("refresh: skipped — the terminal was not restored")
        );

        // No skipped line: non-root, no write, a refused write, and the all-true case that refreshes.
        assert_eq!(
            refresh_skipped_line(false, true, true, true, true, None),
            None,
            "a non-root run prints no refresh line"
        );
        assert_eq!(
            refresh_skipped_line(true, false, false, false, false, None),
            None,
            "a run that wrote nothing prints no refresh line"
        );
        assert_eq!(
            refresh_skipped_line(true, true, true, true, true, None),
            None,
            "the all-true case must refresh, not skip"
        );
    }

    /// The TUI's root Result names the changed files, the backup, the undo line and the refresh, in
    /// that order, and no `sudo apt update` anywhere (docs/spec/tui.md, TUI-7 step 3).
    #[test]
    fn the_tui_result_names_the_refresh_and_the_undo_and_not_the_sudo_hint() {
        let target = plan::Target::parse("sources.list").expect("a target the plan accepts");
        let touched = [apply::Touched {
            target,
            effect: plan::Effect::Replace,
        }];
        let id = manifest::BackupId::from_secs(1_700_000_000).expect("a valid backup id");
        let lines = written_result_lines(&id, &touched, Some(MIRROR));
        assert_eq!(
            lines.first().map(String::as_str),
            Some(format!("backup: {}/{}", apply::BACKUP_ROOT, id.as_str()).as_str()),
            "{lines:?}"
        );
        assert_eq!(
            lines.get(1).map(String::as_str),
            Some(touched_line(&touched[0]).as_str())
        );
        assert_eq!(
            lines.get(2).map(String::as_str),
            Some(changed_line(&touched, MIRROR).as_str())
        );
        assert_eq!(lines.get(3).map(String::as_str), Some(TUI_UNDO_LINE));
        assert_eq!(lines.get(4).map(String::as_str), Some(TUI_NEXT_STEP));
        assert_eq!(
            lines.len(),
            5,
            "the Result must carry no extra line: {lines:?}"
        );
        for line in &lines {
            assert!(
                !line.contains("sudo apt update"),
                "the root TUI Result still suggests `sudo apt update`: {line}"
            );
        }
        assert!(
            lines.iter().any(|line| line == TUI_UNDO_LINE),
            "the Result names no undo: {lines:?}"
        );
        assert!(
            TUI_NEXT_STEP.contains("/usr/bin/apt-get update"),
            "{TUI_NEXT_STEP}"
        );
    }

    /// The plain run's write block is byte-identical to what it printed before the split: the
    /// `changed …` sentence and the `sudo apt update` hint, on the same lines (docs/spec/output.md).
    #[test]
    fn the_plain_run_block_is_unchanged_and_still_ends_with_the_hint() {
        let target = |name: &str| plan::Target::parse(name).expect("a target the plan accepts");
        let one = [apply::Touched {
            target: target("sources.list"),
            effect: plan::Effect::Replace,
        }];
        assert_eq!(
            write_closing_block(&one, MIRROR, next_step_hint()),
            format!(
                "\nchanged /etc/apt/sources.list: every eligible official archive URI in those files now points at {MIRROR}.\nNext: run 'sudo apt update' to refresh the package lists."
            )
        );
        let two = [
            apply::Touched {
                target: target("sources.list"),
                effect: plan::Effect::Replace,
            },
            apply::Touched {
                target: target("sources.list.d/ubuntu.sources"),
                effect: plan::Effect::Create,
            },
        ];
        assert_eq!(
            write_closing_block(&two, MIRROR, next_step_hint()),
            format!(
                "\nchanged /etc/apt/sources.list, /etc/apt/sources.list.d/ubuntu.sources: every eligible official archive URI in those files now points at {MIRROR}.\nNext: run 'sudo apt update' to refresh the package lists."
            )
        );
        let hostile = "http://m.example/\u{1b}[31mubuntu";
        let escaped = write_closing_block(&one, hostile, next_step_hint());
        let flat = escaped.replace('\n', " ");
        assert!(
            !flat.chars().any(char::is_control),
            "raw control character in {escaped}"
        );
        assert!(escaped.contains("\\x1b"), "{escaped}");
        assert_eq!(
            escaped,
            "\nchanged /etc/apt/sources.list: every eligible official archive URI in those files now points at http://m.example/\\x1b[31mubuntu.\nNext: run 'sudo apt update' to refresh the package lists."
        );
        assert!(escaped.ends_with(next_step_hint()), "{escaped}");
    }

    /// The root confirmation names the refresh before consent as its last plan line, inside the
    /// lines the fit gate measures; a non-root confirmation carries no such line
    /// (docs/spec/tui.md, TUI-7 step 2 and TUI-14).
    #[test]
    fn the_root_confirmation_names_the_refresh_before_the_consent() {
        use ratatui::layout::Rect;
        let apt = TempApt::new("root-refresh-line");
        apt.write(
            "sources.list",
            "deb http://archive.ubuntu.com/ubuntu noble main\n",
        );
        let hosts = listed(&["mirror.example"]);
        let inventory = sources::inventory(&apt.0, &hosts, false);
        let selected = probed(MIRROR, verify::SignatureStatus::verified_for_test());
        let mut driver = TuiDriver {
            root: true,
            sudo: String::from("sudo apt-scout --tui"),
            ranked: vec![selected],
            countries: std::collections::HashMap::new(),
            rejected: Vec::new(),
            run_country: None,
            apt_dir: &apt.0,
            inventory: &inventory,
            roots: &hosts,
            platform: plan::Platform::Ubuntu,
            baseline: None,
            pending: None,
            reference: None,
            candidates: Vec::new(),
            codename: String::from("noble"),
            arch: String::from("amd64"),
            mirror_asn: std::collections::HashMap::new(),
            server_asn: None,
            top: 30,
            verbose: false,
        };
        let root_lines = match driver.prepare(&[0]) {
            tui::Prepared::Plan { lines, .. } => lines,
            tui::Prepared::Refused { lines, .. } => {
                panic!("a verified mirror must plan: {lines:?}")
            }
        };
        assert_eq!(
            root_lines.last().map(String::as_str),
            Some(REFRESH_DIALOG_LINE),
            "the root dialog must name the refresh last: {root_lines:?}"
        );
        assert!(
            !root_lines
                .iter()
                .any(|line| line.contains("sudo apt update")),
            "the root dialog suggests `sudo apt update`: {root_lines:?}"
        );
        driver.root = false;
        let nonroot_lines = match driver.prepare(&[0]) {
            tui::Prepared::Plan { lines, .. } => lines,
            tui::Prepared::Refused { lines, .. } => {
                panic!("a verified mirror must plan: {lines:?}")
            }
        };
        assert!(
            !nonroot_lines.iter().any(|line| line == REFRESH_DIALOG_LINE),
            "a non-root dialog must not name a refresh: {nonroot_lines:?}"
        );
        // The added line is inside the same fit measure: it moves the smallest terminal that can
        // draw the dialog by one row, and a terminal one row shorter refuses the root plan while
        // still drawing the non-root one (TUI-14).
        let root_rows = tui::plan_rows(&root_lines, 80);
        let nonroot_rows = tui::plan_rows(&nonroot_lines, 80);
        // Derived from the refresh line itself: at the wider box's content column the line takes
        // more than one row, and those rows are what the fit measure must add.
        let refresh_rows = tui::plan_rows(&[String::from(REFRESH_DIALOG_LINE)], 80) - 5;
        assert!(refresh_rows >= 1, "the refresh line measures no row");
        assert_eq!(
            root_rows,
            nonroot_rows + refresh_rows,
            "the refresh line escaped the fit measure"
        );
        assert!(tui::plan_fits(&root_lines, Rect::new(0, 0, 80, root_rows)));
        assert!(
            !tui::plan_fits(&root_lines, Rect::new(0, 0, 80, root_rows - 1)),
            "a terminal one row short of the added line must refuse to open the dialog"
        );
        assert!(tui::plan_fits(
            &nonroot_lines,
            Rect::new(0, 0, 80, root_rows - 1)
        ));
    }

    /// The refresh command is `/usr/bin/apt-get update` with the three variables APT reads, no
    /// inherited environment, cwd `/` (docs/spec/apply.md, APPLY-15).
    #[test]
    fn the_refresh_command_is_the_fixed_path_with_the_three_variables() {
        let command = refresh_command();
        assert_eq!(
            command.get_program().to_string_lossy(),
            "/usr/bin/apt-get",
            "the refresh must name its program by absolute path"
        );
        let args: Vec<String> = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert_eq!(args, ["update"], "the refresh runs update and nothing else");
        let mut envs: Vec<(String, Option<String>)> = command
            .get_envs()
            .map(|(key, value)| {
                (
                    key.to_string_lossy().into_owned(),
                    value.map(|v| v.to_string_lossy().into_owned()),
                )
            })
            .collect();
        envs.sort();
        assert_eq!(
            envs,
            [
                (
                    String::from("DEBIAN_FRONTEND"),
                    Some(String::from("noninteractive"))
                ),
                (String::from("LC_ALL"), Some(String::from("C"))),
                (
                    String::from("PATH"),
                    Some(String::from("/usr/sbin:/usr/bin:/sbin:/bin"))
                ),
            ],
            "the refresh sets exactly its three variables and inherits nothing"
        );
        assert_eq!(
            command.get_current_dir(),
            Some(std::path::Path::new("/")),
            "the refresh runs from /"
        );
    }

    /// Every control character the refresh report prints is escaped where the line is composed,
    /// on every outcome variant (`OUT-12`, `B7`).
    #[test]
    fn the_refresh_report_escapes_every_control_character_it_prints() {
        let hostile = b"bad \x1b[2J and \x07 bell\n".to_vec();
        let cases = [
            Refresh::Exited {
                status: std::process::ExitStatus::from_raw(0),
                output: hostile.clone(),
                cut: false,
            },
            Refresh::TimedOut {
                output: hostile.clone(),
                cut: false,
            },
            Refresh::Unstartable {
                message: String::from("no \x1b[2J program"),
            },
            Refresh::WaitFailed {
                message: String::from("wait \x07 failed"),
                output: hostile.clone(),
                cut: false,
            },
            Refresh::Skipped(
                refresh_skipped_line(true, true, true, true, false, Some("err \x1b[2J"))
                    .expect("a skipped line"),
            ),
        ];
        for outcome in &cases {
            let lines = refresh_report(outcome);
            for line in &lines {
                assert!(
                    !line.chars().any(char::is_control),
                    "a raw control character reached the report: {line:?}"
                );
            }
            assert!(
                lines.iter().any(|line| line.contains("\\x1b")),
                "the escape is not spelled out: {lines:?}"
            );
        }
    }

    /// The report prints an unterminated final fragment rather than dropping it, and a trailing
    /// newline does not add an empty fragment (docs/spec/apply.md, APPLY-15).
    #[test]
    fn the_refresh_report_keeps_an_unterminated_final_fragment() {
        assert_eq!(output_fragments(b"before"), ["before"]);
        assert_eq!(output_fragments(b"one\ntwo"), ["one", "two"]);
        assert_eq!(output_fragments(b"one\n"), ["one"]);
        let before = Refresh::TimedOut {
            output: b"before".to_vec(),
            cut: false,
        };
        let lines = refresh_report(&before);
        assert!(
            lines.iter().any(|line| line == "  before"),
            "the unterminated fragment was dropped: {lines:?}"
        );
        assert!(
            lines.iter().all(|line| line != "  "),
            "an empty fragment was printed: {lines:?}"
        );
        let two = Refresh::TimedOut {
            output: b"one\ntwo".to_vec(),
            cut: false,
        };
        let lines = refresh_report(&two);
        assert!(lines.iter().any(|line| line == "  one"), "{lines:?}");
        assert!(lines.iter().any(|line| line == "  two"), "{lines:?}");
        let trailing = Refresh::TimedOut {
            output: b"one\n".to_vec(),
            cut: false,
        };
        assert_eq!(
            refresh_report(&trailing)
                .iter()
                .filter(|line| line.starts_with("  ") && !line.starts_with("  \u{2026}"))
                .count(),
            1,
            "a trailing newline added an empty fragment: {:?}",
            refresh_report(&trailing)
        );
    }

    /// A failed wait keeps the bytes captured so far and the cut flag, including an unterminated
    /// final fragment (docs/spec/apply.md, APPLY-15).
    #[test]
    fn a_wait_failure_keeps_the_output_and_the_cut_flag() {
        let outcome = Refresh::WaitFailed {
            message: String::from("wait failed"),
            output: b"partial\n".to_vec(),
            cut: true,
        };
        let lines = refresh_report(&outcome);
        assert_eq!(
            lines.first().map(String::as_str),
            Some("refresh: /usr/bin/apt-get update — could not be waited for: wait failed")
        );
        assert!(lines.iter().any(|line| line == "  partial"), "{lines:?}");
        assert!(
            lines
                .iter()
                .any(|line| line == "  \u{2026} output cut at 64 KiB"),
            "the cut mark is missing: {lines:?}"
        );
        let unterminated = Refresh::WaitFailed {
            message: String::from("wait failed"),
            output: b"partial".to_vec(),
            cut: false,
        };
        let lines = refresh_report(&unterminated);
        assert!(
            lines.iter().any(|line| line == "  partial"),
            "the unterminated fragment was dropped from a failed wait: {lines:?}"
        );
    }

    /// A stand-in stream whose every write fails, counting the attempts: a broken stdout cannot
    /// abort the run or replace the landed write's exit 0 (docs/spec/apply.md, APPLY-15; `NFR-4`).
    struct FailingWriter {
        attempts: usize,
    }

    impl io::Write for FailingWriter {
        fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
            self.attempts += 1;
            Err(io::Error::other("closed"))
        }

        fn flush(&mut self) -> io::Result<()> {
            Err(io::Error::other("closed"))
        }
    }

    /// `write_report` writes through `let _ = writeln!`, so a broken stream is ignored line by line
    /// and never panics.
    #[test]
    fn a_report_written_to_a_failing_stream_does_not_panic() {
        let outcome = Refresh::Exited {
            status: std::process::ExitStatus::from_raw(0),
            output: b"oops\n".to_vec(),
            cut: true,
        };
        let expected = refresh_report(&outcome).len();
        let mut failing = FailingWriter { attempts: 0 };
        write_report(&outcome, &mut failing);
        assert_eq!(
            failing.attempts, expected,
            "every report line must be attempted once on a failing stream"
        );
    }

    /// The terminal-failure line is written without `eprintln!`, so a broken stderr neither panics
    /// nor aborts the run before the skipped-refresh report (docs/spec/apply.md, APPLY-15;
    /// docs/spec/tui.md, TUI-11; `NFR-4`).
    #[test]
    fn a_terminal_failure_line_written_to_a_failing_stream_does_not_panic() {
        let error = io::Error::other("the terminal went away");
        let mut failing = FailingWriter { attempts: 0 };
        write_terminal_failure(&error, &mut failing);
        assert_eq!(
            failing.attempts, 1,
            "the terminal-failure line must be attempted exactly once"
        );
        let mut bytes = Vec::new();
        write_terminal_failure(&error, &mut bytes);
        assert_eq!(
            String::from_utf8(bytes).expect("the line is UTF-8"),
            "apt-scout: the terminal failed: the terminal went away\n"
        );
    }

    /// An unconfirmed restoration skips the refresh and leaves the landed write's exit 0 alone
    /// (docs/spec/apply.md, APPLY-15; docs/spec/tui.md, TUI-11).
    #[test]
    fn an_unconfirmed_restoration_skips_the_refresh_and_keeps_the_landed_exit_zero() {
        assert!(!should_refresh(true, true, true, true, false));
        assert_eq!(
            refresh_skipped_line(true, true, true, true, false, None).as_deref(),
            Some("refresh: skipped — the terminal was not restored")
        );
        let ended = tui::Ended {
            exit: 0,
            error: None,
            landed: true,
            result_shown: true,
            result_exited: true,
            restored: false,
        };
        assert_eq!(
            tui_exit(&ended),
            Ok(0),
            "an unconfirmed restoration must not change the landed write's exit code"
        );
    }

    /// A failed refresh is reported with the status it printed and its output, including the cut
    /// mark, and never moves the exit code; proven with a synthetic outcome and the harmless
    /// `/usr/bin/false`, never with a live apt-get (docs/spec/apply.md, APPLY-15).
    #[test]
    fn a_refresh_that_failed_still_reports_the_status_it_printed() {
        let status = std::process::ExitStatus::from_raw(100 << 8);
        let expected = format!("refresh: /usr/bin/apt-get update — {status}");
        let outcome = Refresh::Exited {
            status,
            output: b"E: failed\n".to_vec(),
            cut: false,
        };
        let lines = refresh_report(&outcome);
        assert_eq!(lines.first().map(String::as_str), Some(expected.as_str()));
        assert!(lines.iter().any(|line| line == "  E: failed"), "{lines:?}");
        let capped = Refresh::Exited {
            status,
            output: b"x".to_vec(),
            cut: true,
        };
        assert!(
            refresh_report(&capped)
                .iter()
                .any(|line| line == "  \u{2026} output cut at 64 KiB"),
            "a capped output must print the cut mark"
        );
        let mut written = Vec::new();
        write_report(&outcome, &mut written);
        assert_eq!(
            String::from_utf8(written).expect("the report is UTF-8"),
            format!("{expected}\n  E: failed\n")
        );

        // The harmless failing fixed-path program: a non-zero status is reported with its output
        // and the exit code of the run cannot move, because `refresh_report` returns lines only.
        if std::path::Path::new("/usr/bin/false").exists() {
            let mut command = std::process::Command::new("/usr/bin/false");
            let bounded = run_bounded(&mut command, Duration::from_secs(10), 1024);
            let reported = Refresh::from(bounded);
            let status_text = match &reported {
                Refresh::Exited {
                    status,
                    output,
                    cut,
                    ..
                } => {
                    assert!(!status.success(), "/usr/bin/false must fail");
                    assert!(output.is_empty(), "{output:?}");
                    assert!(!cut, "/usr/bin/false writes nothing");
                    status.to_string()
                }
                _ => panic!("/usr/bin/false must exit with a status"),
            };
            let lines = refresh_report(&reported);
            assert_eq!(
                lines.first().map(String::as_str),
                Some(format!("refresh: /usr/bin/apt-get update — {status_text}").as_str()),
                "{lines:?}"
            );
        }
    }

    /// `wait_for_readers` waits on the reader signals and stops at the deadline: a held, silent
    /// sender returns with what arrived rather than blocking the run (docs/spec/apply.md,
    /// APPLY-15).
    #[test]
    fn wait_for_readers_stops_at_the_deadline_without_both_signals() {
        let (_tx, rx) = mpsc::channel::<()>();
        let started = Instant::now();
        let got = wait_for_readers(&rx, 2, started + Duration::from_millis(60));
        assert_eq!(got, 0);
        assert!(
            started.elapsed() >= Duration::from_millis(50),
            "returned before the deadline: {:?}",
            started.elapsed()
        );
        let (tx2, rx2) = mpsc::channel::<()>();
        tx2.send(()).expect("send");
        tx2.send(()).expect("send");
        let started = Instant::now();
        assert_eq!(
            wait_for_readers(&rx2, 2, started + Duration::from_secs(1)),
            2
        );
        assert!(
            started.elapsed() < Duration::from_millis(200),
            "both signals should return at once: {:?}",
            started.elapsed()
        );
        let (tx3, rx3) = mpsc::channel::<()>();
        tx3.send(()).expect("send");
        let started = Instant::now();
        assert_eq!(
            wait_for_readers(&rx3, 2, started + Duration::from_millis(60)),
            1
        );
        assert!(
            started.elapsed() >= Duration::from_millis(50),
            "one signal must still wait for the second until the deadline: {:?}",
            started.elapsed()
        );
        // A dropped sender with a signal already buffered counts that signal and returns at once:
        // `WaitFailed` waits for both readers so a finished one is counted, not waited out.
        let (tx4, rx4) = mpsc::channel::<()>();
        tx4.send(()).expect("send");
        drop(tx4);
        let started = Instant::now();
        assert_eq!(
            wait_for_readers(&rx4, 2, started + Duration::from_secs(1)),
            1
        );
        assert!(
            started.elapsed() < Duration::from_millis(200),
            "a dropped sender must not hold the wait until the deadline: {:?}",
            started.elapsed()
        );
    }

    /// `next_step` keeps waiting until the deadline and cleans up only there; a wait error never
    /// turns into a cleanup signal (docs/spec/apply.md, APPLY-15).
    #[test]
    fn next_step_keeps_waiting_until_the_deadline_and_cleans_up_there() {
        let now = Instant::now();
        let deadline = now + Duration::from_secs(1);
        assert_eq!(next_step(Ok(Some(())), now, deadline), Step::Exited);
        assert_eq!(
            next_step(Ok(Some(())), deadline + Duration::from_secs(1), deadline),
            Step::Exited
        );
        assert_eq!(next_step(Ok(None), now, deadline), Step::Wait);
        assert_eq!(next_step(Ok(None), deadline, deadline), Step::Cleanup);
        assert_eq!(
            next_step(Ok(None), deadline + Duration::from_secs(1), deadline),
            Step::Cleanup
        );
    }

    #[test]
    fn next_step_never_answers_cleanup_after_a_wait_error() {
        let now = Instant::now();
        let deadline = now + Duration::from_secs(1);
        assert_eq!(
            next_step(Err(String::from("wait failed")), now, deadline),
            Step::WaitFailed
        );
        assert_eq!(
            next_step(
                Err(String::from("wait failed")),
                deadline + Duration::from_secs(1),
                deadline
            ),
            Step::WaitFailed
        );
    }

    /// One shared budget across both pipes: 400 lines on each stream is ~16 KiB, so a per-pipe cap
    /// of 4096 would keep more than 4096 in total and fail this test (docs/spec/apply.md, APPLY-15).
    #[test]
    fn a_bounded_run_shares_one_budget_across_both_pipes() {
        let mut command = std::process::Command::new("/bin/sh");
        command.arg("-c").arg(
            "i=0; while [ $i -lt 400 ]; do echo oooooooooooooooooooo; echo eeeeeeeeeeeeeeeeeeee >&2; i=$((i+1)); done",
        );
        let bounded = run_bounded(&mut command, Duration::from_secs(10), 4096);
        let (output, cut) = match bounded {
            Bounded::Exited { output, cut, .. } => (output, cut),
            _ => panic!("the loop must exit"),
        };
        assert!(
            output.len() <= 4096,
            "the shared budget was exceeded: {} bytes",
            output.len()
        );
        assert!(cut, "a capped output must set the cut flag");
        let lines = refresh_report(&Refresh::Exited {
            status: std::process::ExitStatus::from_raw(0),
            output,
            cut,
        });
        assert!(
            lines
                .iter()
                .any(|line| line == "  \u{2026} output cut at 64 KiB"),
            "the report must name the cut: {lines:?}"
        );
    }

    /// A child that keeps its pipe full is drained and ended by the deadline, not blocked on a full
    /// pipe (docs/spec/apply.md, APPLY-15).
    #[test]
    fn a_bounded_run_keeps_draining_a_child_that_fills_its_pipe() {
        let mut command = std::process::Command::new("/usr/bin/yes");
        let started = Instant::now();
        let bounded = run_bounded(&mut command, Duration::from_millis(150), 1024);
        let elapsed = started.elapsed();
        match bounded {
            Bounded::TimedOut { output, cut } => {
                assert!(
                    output.len() <= 1024,
                    "the capped output exceeded the budget: {}",
                    output.len()
                );
                assert!(cut, "a full pipe with a small cap must set the cut flag");
            }
            _ => panic!("a child that never exits must end as a timeout"),
        }
        assert!(
            elapsed < Duration::from_secs(1),
            "yes was not ended by the deadline: {elapsed:?}"
        );
    }

    /// A unique marker path under the temp directory, cleaned before and after the test.
    fn marker_path(tag: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("apt-scout-d117-{tag}-{}", std::process::id()))
    }

    /// A leader that exits while a descendant retains its pipe ends as an explicit timeout, and the
    /// group kill reaches the descendant: the leader is never reaped before the cleanup decision
    /// (docs/spec/apply.md, APPLY-15).
    #[test]
    fn a_leader_that_exits_while_a_descendant_holds_its_pipe_ends_as_a_timeout() {
        let marker = marker_path("leader-exits");
        let _ = std::fs::remove_file(&marker);
        let mut command = std::process::Command::new("/bin/sh");
        command
            .arg("-c")
            .arg("printf before; ( /bin/sleep 1; printf alive > \"$1\") & exit 0")
            .arg("sh")
            .arg(&marker);
        let started = Instant::now();
        let bounded = run_bounded(&mut command, Duration::from_millis(150), 1024);
        let elapsed = started.elapsed();
        match bounded {
            Bounded::TimedOut { output, .. } => {
                assert!(
                    String::from_utf8_lossy(&output).contains("before"),
                    "the bytes captured before the deadline were lost: {output:?}"
                );
            }
            _ => {
                panic!("a leader that exited under a pipe-holding descendant must end as a timeout")
            }
        }
        assert!(
            elapsed < Duration::from_secs(1),
            "the bounded cleanup took {elapsed:?}"
        );
        thread::sleep(Duration::from_millis(1300));
        assert!(
            !marker.exists(),
            "the descendant survived the group kill and wrote its marker"
        );
        let _ = std::fs::remove_file(&marker);
    }

    /// A leader alive at the deadline has its descendant killed too: the group kill reaches a
    /// descendant that holds the pipe, which `child.kill()` alone would not (docs/spec/apply.md,
    /// APPLY-15).
    #[test]
    fn a_group_kill_reaches_a_descendant_that_holds_the_pipe() {
        let marker = marker_path("group-kill");
        let _ = std::fs::remove_file(&marker);
        let mut command = std::process::Command::new("/bin/sh");
        command
            .arg("-c")
            .arg("( /bin/sleep 1; printf alive > \"$1\") & exec /bin/sleep 5")
            .arg("sh")
            .arg(&marker);
        let started = Instant::now();
        let bounded = run_bounded(&mut command, Duration::from_millis(150), 1024);
        let elapsed = started.elapsed();
        match bounded {
            Bounded::TimedOut { output, .. } => {
                assert!(output.is_empty(), "{output:?}");
            }
            _ => panic!("a live leader must end as a timeout"),
        }
        assert!(
            elapsed < Duration::from_secs(1),
            "the bounded cleanup took {elapsed:?}"
        );
        thread::sleep(Duration::from_millis(1300));
        assert!(
            !marker.exists(),
            "the descendant survived the group kill and wrote its marker"
        );
        let _ = std::fs::remove_file(&marker);
    }

    /// The run returns well before a descendant's own lifetime: the readers are never joined
    /// unboundedly (docs/spec/apply.md, APPLY-15).
    #[test]
    fn a_bounded_run_does_not_hang_on_a_descendant_holding_the_pipe() {
        let (tx, rx) = mpsc::channel::<bool>();
        let handle = thread::spawn(move || {
            let mut command = std::process::Command::new("/bin/sh");
            command
                .arg("-c")
                .arg("( /bin/sleep 5 ) & exec /bin/sleep 5");
            let bounded = run_bounded(&mut command, Duration::from_millis(200), 1024);
            let _ = tx.send(matches!(bounded, Bounded::TimedOut { .. }));
        });
        let timed_out = rx
            .recv_timeout(Duration::from_secs(3))
            .expect("the bounded run hung on a descendant holding the pipe");
        assert!(timed_out, "the run must end as a timeout");
        handle.join().expect("the runner thread must finish");
    }

    /// A bounded run reports the exit status and its output, and an unstartable fixed path is the
    /// one outcome with no bytes (docs/spec/apply.md, APPLY-15).
    #[test]
    fn a_bounded_run_reports_a_failure_status_with_its_output() {
        let mut failure = std::process::Command::new("/usr/bin/false");
        match run_bounded(&mut failure, Duration::from_secs(10), 1024) {
            Bounded::Exited {
                status,
                output,
                cut,
            } => {
                assert!(!status.success(), "/usr/bin/false must fail");
                assert!(output.is_empty(), "{output:?}");
                assert!(!cut);
            }
            _ => panic!("/usr/bin/false must exit with a status"),
        }
        let mut echo = std::process::Command::new("/bin/echo");
        echo.arg("ok");
        match run_bounded(&mut echo, Duration::from_secs(10), 1024) {
            Bounded::Exited {
                status,
                output,
                cut,
            } => {
                assert!(status.success(), "/bin/echo ok must succeed");
                assert_eq!(output, b"ok\n");
                assert!(!cut);
            }
            _ => panic!("/bin/echo must exit with a status"),
        }
        let mut missing = std::process::Command::new("/nonexistent/apt-scout-not-a-program");
        match run_bounded(&mut missing, Duration::from_secs(10), 1024) {
            Bounded::Unstartable { message } => {
                assert!(!message.is_empty(), "the spawn error must be reported");
                let lines = refresh_report(&Refresh::Unstartable { message });
                assert!(
                    lines
                        .first()
                        .is_some_and(|line| line.contains("could not start")),
                    "{lines:?}"
                );
            }
            _ => panic!("a missing fixed path must be unstartable"),
        }
    }

    /// A bounded run cuts oversized output and kills a timeout while preserving bytes captured
    /// before the deadline (docs/spec/apply.md, APPLY-15).
    #[test]
    fn a_bounded_run_cuts_the_output_and_kills_a_timeout() {
        let mut command = std::process::Command::new("/bin/sh");
        command
            .arg("-c")
            .arg("i=0; while [ $i -lt 400 ]; do echo oooooooooooooooooooo; i=$((i+1)); done");
        match run_bounded(&mut command, Duration::from_secs(10), 1024) {
            Bounded::Exited { output, cut, .. } => {
                assert!(output.len() <= 1024, "{} bytes", output.len());
                assert!(cut, "the output exceeded its cap and must be cut");
            }
            _ => panic!("the loop must exit"),
        }
        let mut slow = std::process::Command::new("/bin/sh");
        slow.arg("-c").arg("printf before; exec /bin/sleep 5");
        match run_bounded(&mut slow, Duration::from_millis(100), 1024) {
            Bounded::TimedOut { output, .. } => {
                assert!(
                    String::from_utf8_lossy(&output).contains("before"),
                    "output captured before the deadline was lost: {output:?}"
                );
            }
            _ => panic!("a slow child must end as a timeout"),
        }
    }

    /// Every `escape::control_free` call site in this file, counted.
    ///
    /// A new print site bumps the number and, with it, this test: the developer either pins the new site
    /// with a test or records why it carries no foreign text. The number is the check, not a claim in prose:
    /// `rg -o 'escape::control_free\(' src/main.rs | wc -l` prints it.
    const ESCAPE_SITES: usize = 56;

    /// The tests that pin those sites, by name, so a rename or a deletion is caught here.
    const PINNING_TESTS: &[&str] = &[
        "the_tui_entry_escapes_the_country_it_shows",
        "a_warning_escapes_a_control_character_in_the_host",
        "the_geolocation_note_escapes_what_the_source_answered",
        "the_fallback_warning_escapes_both_of_its_arguments",
        "the_error_line_escapes_the_message_it_prints",
        "the_sources_section_escapes_every_row_kind_it_can_print",
        "the_report_rows_escape_a_url_with_a_control_character",
        "the_detail_block_escapes_the_url_the_country_and_the_as_name",
        "the_recommendation_line_escapes_the_mirror_url_country_and_as_name",
        "the_closing_line_of_a_write_escapes_the_uri_it_interpolates",
        "the_rejected_note_escapes_every_url_it_lists",
        "the_rejected_section_escapes_a_host_taken_from_a_url",
        "the_rejected_section_escapes_a_stale_host_as_well",
        "the_verbose_rejection_line_escapes_the_reason_it_quotes",
        "the_as_note_escapes_the_reason_it_quotes",
        "the_planned_diff_escapes_the_bytes_and_both_uris_it_prints",
        "the_as_lookup_note_reference_warning_and_nothing_to_change_line_escape",
        "the_tui_rejected_rows_escape_the_host_the_kind_and_the_reason",
        "the_rejection_label_escapes_what_the_probe_composed",
        "every_detail_facts_field_is_control_free_for_a_hostile_mirror",
        "the_run_info_escapes_every_chrome_field",
        "the_planned_target_name_escapes_a_control_character",
        "the_refused_plan_escapes_the_error_build_plan_handed_over",
        "the_list_refusal_line_escapes_the_why_it_quotes",
        "the_commit_result_line_escapes_the_error_it_shows",
        "the_refresh_report_escapes_every_control_character_it_prints",
        "a_skipped_refresh_is_reported_for_a_terminal_failure_after_a_landed_write",
        "the_refresh_report_keeps_an_unterminated_final_fragment",
        "a_wait_failure_keeps_the_output_and_the_cut_flag",
    ];

    #[test]
    fn every_escape_call_site_is_counted_and_every_pinning_test_exists() {
        let source = include_str!("main.rs");
        // Split so this line does not count itself: the needle appears whole only in the call sites.
        let needle = concat!("escape::control_free", "(");
        let sites = source.matches(needle).count();
        assert_eq!(
            sites, ESCAPE_SITES,
            "a new escape call site needs a pinning test and a bump of ESCAPE_SITES, or a recorded reason"
        );
        for name in PINNING_TESTS {
            assert!(
                source.contains(&format!("fn {name}(")),
                "pinning test {name} is gone: the site it covered is unproven again"
            );
        }
    }

    fn assert_no_control(lines: &[String]) {
        for line in lines {
            let flat = line.replace('\n', " ");
            assert!(
                !flat.chars().any(char::is_control),
                "raw control character in {line}"
            );
        }
    }

    #[test]
    fn the_recommendation_line_escapes_the_mirror_url_country_and_as_name() {
        let best = probed(
            "https://mirror.example/\u{9b}2Jubuntu/",
            verify::SignatureStatus::Unavailable("no gpgv".to_string()),
        );
        let line = recommendation(
            &best,
            "Lithuania\u{1b}[2J",
            Some("64496 Example\u{1b}]52;c;Zm9v"),
            true,
            Painter::plain(),
        );
        assert_no_control(&[line]);
    }
    #[test]
    fn the_rejected_section_escapes_a_stale_host_as_well() {
        let rejected = vec![Rejected {
            host: "m.example\u{1b}[2J".to_string(),
            kind: Reject::Stale(7200),
            why: "old".to_string(),
        }];
        assert_no_control(&rejected_section(&rejected, Painter::plain()));
    }

    #[test]
    fn the_geolocation_note_escapes_what_the_source_answered() {
        let note = geolocation_note("ipinfo said\u{1b}[2J");
        assert_no_control(std::slice::from_ref(&note));
        assert!(note.starts_with("note: geolocation: "), "{note}");
        assert!(
            !note.contains("\n"),
            "one line: a reflowed literal would print two ({})",
            note
        );
    }

    #[test]
    fn the_fallback_warning_escapes_both_of_its_arguments() {
        let failures = vec!["cannot load https://m.example/\u{1b}[2J".to_string()];
        let warning = fallback_warning(&failures, "http://mirrors.ubuntu.com/LT.txt\u{7}");
        assert_no_control(std::slice::from_ref(&warning));
        assert!(warning.starts_with("warning: "), "{warning}");
        assert!(
            !warning.contains("\n"),
            "one line: a reflowed literal would print two ({})",
            warning
        );
    }

    #[test]
    fn the_error_line_escapes_the_message_it_prints() {
        let line = error_line("cannot reach https://m.example/\u{9b}2J");
        assert_no_control(std::slice::from_ref(&line));
        assert!(line.starts_with("error: "), "{line}");
        assert!(
            !line.contains("\n"),
            "one line: a reflowed literal would print two ({})",
            line
        );
    }
    #[test]
    fn the_planned_diff_escapes_the_bytes_and_both_uris_it_prints() {
        let line = added_line(
            "deb http://m.example/ubuntu/\u{1b}[2J noble main",
            Painter::plain(),
        );
        let old = removed_line("http://m.example/ubuntu/\u{1b}[2J", Painter::plain());
        let new = added_line("http://m.example/ubuntu/\u{1b}[2J", Painter::plain());
        assert_no_control(&[line.clone(), old.clone(), new.clone()]);
        assert!(line.starts_with("    + "), "{line}");
        assert!(old.starts_with("    - "), "{old}");
    }

    /// The planned-change rows name their target through one function, and it escapes the name
    /// before the rows interpolate it (docs/spec/output.md, OUT-12).
    #[test]
    fn the_planned_target_name_escapes_a_control_character() {
        let name = planned_target_name("sources.list.d/evil\u{1b}[2J.list");
        assert_no_control(std::slice::from_ref(&name));
        assert!(name.contains("\\x1b"), "{name}");
    }

    #[test]
    fn the_as_lookup_note_reference_warning_and_nothing_to_change_line_escape() {
        let note = as_lookup_note("cannot resolve m.example\u{1b}[2J");
        let warning = reference_warning("connection reset\u{9b}2J");
        assert!(
            !warning.contains("\n"),
            "the warning is one line: a reflowed literal would print two",
        );
        assert!(warning.contains("as the baseline instead"),);
        let line = nothing_to_change_line("http://m.example/ubuntu/\u{1b}[2J");
        assert_no_control(&[note.clone(), warning.clone(), line.clone()]);
        assert!(note.starts_with("note: server AS lookup"), "{note}");
        assert!(
            warning.starts_with("warning: cannot read the reference"),
            "{warning}"
        );
        assert!(line.contains("nothing to change"), "{line}");
    }

    #[test]
    fn the_as_note_escapes_the_reason_it_quotes() {
        let row = Row {
            url: "https://m.example/ubuntu/",
            updates_date: 0,
            lag_secs: 0,
            throughput_bps: 0,
            latency_ms: 0,
            signature: &verify::SignatureStatus::Unavailable("no gpgv".to_string()),
            as_cell: None,
            redirect_host: None,
        };
        let reason = "cannot resolve m.example\u{1b}[2J";
        let note = as_note(&[row], Some(reason), true).expect("a note");
        assert_no_control(std::slice::from_ref(&note));
        assert!(
            !note.contains("\n"),
            "one line: a reflowed literal would print two ({})",
            note
        );
    }

    /// The refusal line a `--list` run prints carries no raw control character from the refusal it
    /// quotes (docs/spec/output.md, OUT-12).
    #[test]
    fn the_list_refusal_line_escapes_the_why_it_quotes() {
        let line = refused_write_line("cannot read /etc/apt/sources.list.d/evil\u{1b}[2J.list");
        assert_no_control(std::slice::from_ref(&line));
        assert!(line.contains("\\x1b"), "{line}");
    }

    /// A failed write reaches the result dialog as one line made from `ApplyError`'s text, which
    /// quotes a URI and a path, so the line is escaped where it is composed (docs/spec/output.md,
    /// OUT-12).
    #[test]
    fn the_commit_result_line_escapes_the_error_it_shows() {
        let line = write_result_line("cannot replace /etc/apt/sources.list.d/evil\u{1b}[2J.list");
        assert_no_control(std::slice::from_ref(&line));
        assert!(line.contains("\\x1b"), "{line}");
    }

    /// A refused plan reaches the result dialog as the lines it was handed, so the `build_plan`
    /// error text is escaped where the dialog's lines are composed (docs/spec/output.md, OUT-12).
    #[test]
    fn the_refused_plan_escapes_the_error_build_plan_handed_over() {
        let apt = TempApt::new("refused-escape");
        let hostile = "sources.list.d/evil\u{1b}[2J.list";
        apt.write(hostile, "deb http://archive.ubuntu.com/ubuntu noble main\n");
        let hosts = listed(&["mirror.example"]);
        let inventory = sources::inventory(&apt.0, &hosts, false);
        std::fs::remove_file(apt.0.join(hostile)).expect("remove the hostile source");
        let mut driver = TuiDriver {
            root: true,
            sudo: String::from("sudo apt-scout --tui"),
            ranked: vec![probed(MIRROR, verify::SignatureStatus::verified_for_test())],
            countries: std::collections::HashMap::new(),
            rejected: Vec::new(),
            run_country: None,
            apt_dir: &apt.0,
            inventory: &inventory,
            roots: &hosts,
            platform: plan::Platform::Ubuntu,
            baseline: None,
            pending: None,
            reference: None,
            candidates: Vec::new(),
            codename: String::from("noble"),
            arch: String::from("amd64"),
            mirror_asn: std::collections::HashMap::new(),
            server_asn: None,
            top: 30,
            verbose: false,
        };
        match driver.prepare(&[0]) {
            tui::Prepared::Refused { lines, .. } => {
                assert_no_control(&lines);
                assert!(
                    lines.iter().any(|line| line.contains("\\x1b")),
                    "the refused line lost its escape: {lines:?}"
                );
            }
            _ => panic!("a source removed after the inventory must refuse the plan"),
        }
    }

    /// The demo root confirmation — the fixture plan the demo writes plus the refresh line — fits
    /// an 80x24 frame with its button row, so the demo's Confirm never refuses to open there
    /// (docs/spec/tui.md, TUI-14 and TUI-16).
    #[test]
    fn the_demo_confirm_fits_the_80x24_frame_with_its_button_row() {
        use ratatui::layout::Rect;
        let apt = TempApt::new("demo-confirm-fit");
        apt.write(
            "sources.list",
            "deb http://archive.ubuntu.com/ubuntu noble main\n",
        );
        let hosts = listed(&["mirror.example"]);
        let inventory = sources::inventory(&apt.0, &hosts, false);
        let selected = probed(MIRROR, verify::SignatureStatus::verified_for_test());
        let mut driver = TuiDriver {
            root: true,
            sudo: String::from("sudo apt-scout --tui"),
            ranked: vec![selected],
            countries: std::collections::HashMap::new(),
            rejected: Vec::new(),
            run_country: None,
            apt_dir: &apt.0,
            inventory: &inventory,
            roots: &hosts,
            platform: plan::Platform::Ubuntu,
            baseline: None,
            pending: None,
            reference: None,
            candidates: Vec::new(),
            codename: String::from("noble"),
            arch: String::from("amd64"),
            mirror_asn: std::collections::HashMap::new(),
            server_asn: None,
            top: 30,
            verbose: false,
        };
        let frame = Rect::new(0, 0, 80, 24);
        for root in [true, false] {
            driver.root = root;
            let lines = match driver.prepare(&[0]) {
                tui::Prepared::Plan { lines, .. } => lines,
                tui::Prepared::Refused { lines, .. } => {
                    panic!("a verified mirror must plan: {lines:?}")
                }
            };
            if root {
                assert_eq!(
                    lines.last().map(String::as_str),
                    Some(REFRESH_DIALOG_LINE),
                    "the root demo plan must include the refresh line: {lines:?}"
                );
            }
            let rows = tui::plan_rows(&lines, 80);
            assert!(
                rows <= 24,
                "the {} demo plan needs {rows} rows and cannot open in 80x24: {lines:?}",
                if root { "root" } else { "non-root" }
            );
            assert!(
                tui::plan_fits(&lines, frame),
                "the {} demo plan does not fit the 80x24 frame: {lines:?}",
                if root { "root" } else { "non-root" }
            );
        }
    }
}
