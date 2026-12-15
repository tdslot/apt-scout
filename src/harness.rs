//! The write harness: the case runner `scripts/docker-test.sh --write-only` drives.
//!
//! Compiled only into a binary built with `--cfg apt_scout_write_harness`, so a plain release
//! binary carries neither this code nor the `__write-harness` option (the shell's W2 case asserts
//! exactly that). One process handles one case, against the real `/etc/apt` of a disposable
//! container, and prints exactly one machine-readable line.
//!
//! It reads no environment variable and takes no path: every path is compiled in, and every date
//! comes from `tests/fixtures/signed/noble-updates-InRelease`, so two runs in one container see the
//! same backup id and the same bytes.

use std::fs;
use std::io::{self, Write as _};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use crate::apply::{self, APT_DIR, ApplyError, Touched};
use crate::digest::sha256;
use crate::fresh::{self, Probed};
use crate::manifest;
use crate::plan::{Effect, FileState, Plan, PlanError, PlannedWrite, Platform, SourceName, Target};
use crate::sources::{self, MirrorRoot};
use crate::tui::{Committed, Driver};
use crate::verify::{self, SignatureStatus, VerifiedDate};
use crate::{DEFAULT_TOP, TuiDriver};

/// The `now_secs` every case hands `apply::apply`: 2026-11-12T00:00:00Z.
///
/// A wall clock would make the backup directory's name differ between two runs in one container,
/// so a second run would either collide there or depend on elapsed time. Here
/// `manifest::BackupId::from_secs` always yields `20261112T000000Z`, a name a case can spell.
const NOW_SECS: u64 = 1_794_441_600;

/// The fixture: a real `noble-updates` `InRelease`, and the proof of the mirror below.
const FIXTURE: &[u8] = include_bytes!("../tests/fixtures/signed/noble-updates-InRelease");
/// The fixture's `Date:` line, verbatim; `stale_inrelease` replaces exactly this.
const FIXTURE_DATE_LINE: &str = "Date: Thu, 12 Nov 2026  8:29:02 UTC";
/// The same date one second past `fresh::MAX_LAG_SECS`, which `fresh::is_stale` must refuse.
const STALE_DATE_LINE: &str = "Date: Fri, 13 Nov 2026 08:29:03 UTC";

/// The mirror every case plans against: unresolvable, so no case can depend on it answering.
const MIRROR_URL: &str = "http://mirror.example.invalid/ubuntu";
/// The host the rewrite replaces in the target file, and what it replaces it with.
const ARCHIVE_HOST: &[u8] = b"archive.ubuntu.com";
const MIRROR_HOST: &[u8] = b"mirror.example.invalid";
/// The line appended when the target does not name the archive host at all.
const APPENDED_LINE: &[u8] = b"# apt-scout harness\n";

/// The one file the `apply-pop` case creates. A case whose create target was also its replace
/// target would build a plan `Plan::validate` has to refuse, so this name is never selected.
const EXCLUDED_NAME: &str = "system-security.sources";

/// The other mirror the `tui-alternatives` case checks: unresolvable like `MIRROR_URL`, so no case
/// can depend on it answering, and named so the `# alternative:` line it produces is unmistakable.
const ALTERNATIVE_URL: &str = "http://mirror2.example.invalid/ubuntu";

/// What the `apply-pop` case puts in the file it creates: the security suite the plan restores.
/// The creation's mode is the writer's own (`apply::FILE_MODE`), never a plan field.
const SECURITY_SOURCES: &[u8] =
    b"Types: deb\nURIs: http://archive.ubuntu.com/ubuntu\nSuites: noble-security\nComponents: main universe\n";

/// Every case this build implements; the dispatch in `main` has one arm per entry.
const CASES: [&str; 13] = [
    "selftest",
    "apply",
    "apply-pop",
    "apply-partial",
    "apply-pause",
    "hostile-names",
    "no-baseline",
    "stale",
    "digest-mismatch",
    "prefixed",
    "escaped-list",
    "tui-seam",
    "tui-alternatives",
];

/// The names `hostile-names` hands the real parsers: the last one must be accepted, the rest not.
///
/// One accepted name is in the list on purpose, so the `UNDER` half of the printed contract is
/// exercised by a case instead of being a format nothing prints. The 65-byte entry is one byte
/// past `SourceName::parse`'s 64-byte cap, so length is the only rule it can fail; the empty entry
/// prints `REFUSED ` and is a refused name, not a missing one.
const HOSTILE_NAMES: [&str; 10] = [
    "..",
    "../../etc/passwd",
    "/etc/shadow",
    "foo.txt",
    ".list",
    ".hidden.sources",
    "a/b.list",
    "",
    "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.sources",
    "custom.sources",
];

/// How many cases the harness contract defines, `selftest` included.
///
/// Printed by `selftest`, which is the one line the shell can pin before it runs anything. It is
/// the count in the contract, not the number of arms compiled into one unit: grow the arms, leave
/// this alone.
const CONTRACT_CASES: usize = 9;

/// The pause protocol's paths, compiled in; no argument and no environment can move them.
const PAUSE_DIR: &str = "/tmp/apt-scout-harness";
const PAUSE_MARKER: &str = "/tmp/apt-scout-harness/paused";
const PAUSE_RELEASE: &str = "/tmp/apt-scout-harness/go";
/// How long a pause waits for its release, and how often it looks. The shell waits 15 s for the
/// marker, so a harness that never reaches the pause fails there instead of hanging the run.
const PAUSE_LIMIT: Duration = Duration::from_secs(30);
const PAUSE_POLL: Duration = Duration::from_millis(20);
/// The exit code of a pause that was never released: no other path in this process produces it.
const PAUSE_FAILED: u8 = 97;

/// Set by the `apply-pause` case only, before `apply::apply` runs.
static PAUSE_ENABLED: AtomicBool = AtomicBool::new(false);

/// The list the escaping case serves: a Launchpad-style page whose only mirror URL carries a control
/// character, the text the run did not author and must not print raw.
///
/// The entry fails `mirrors::validate_url`, so nothing is probed and nothing is written: the URL reaches
/// the rejection note, which is a print site, and the case asserts no raw control byte follows it.
const ESCAPED_LIST: &str = "<table><tr><th colspan=\"2\">Lithuania</th></tr><tr>\n<td><a href=\"/ubuntu/+mirror/m.example-archive\">m.example</a></td>\n<td><a href=\"http://m.example/ubuntu/\x1b[2J\">http</a></td></tr></table>";

/// The list source for the escaping case: one page, served from the constant above.
struct EscapedList;

impl crate::http::Fetch for EscapedList {
    fn get(
        &self,
        url: &str,
        _max: u64,
        _range: Option<(u64, u64)>,
    ) -> Result<crate::http::Fetched, crate::http::HttpError> {
        if url != crate::LAUNCHPAD {
            return Err(crate::http::HttpError::Transport(
                "no canned answer".into(),
                url.into(),
            ));
        }
        Ok(crate::http::Fetched {
            body: ESCAPED_LIST.as_bytes().to_vec(),
            elapsed: Duration::from_millis(1),
            ttfb: Duration::from_millis(1),
            final_url: url.into(),
        })
    }
}

/// Print what the run says about a list whose URL carries a control character, and nothing else.
fn escaped_list() -> Result<String, Fault> {
    let mut notes = Vec::new();
    let loaded = crate::load_candidates(&EscapedList, None, false, false, &mut notes);
    let mut out = notes.join("\n");
    if let Ok(loaded) = loaded {
        out.push_str(&format!(
            "\nsource: {} ({} candidates)",
            loaded.source,
            loaded.found.len()
        ));
    }
    Ok(out)
}
/// Run one case, or return `None` when this is not a harness invocation.
///
/// `None` is what keeps a plain build honest: there `__write-harness` is an ordinary argument and
/// fails as an unknown option (W2), so the harness cannot be reached by accident.
pub fn main(args: Vec<String>) -> Option<ExitCode> {
    let mut args = args.iter();
    if args.next().map(String::as_str) != Some("__write-harness") {
        return None;
    }
    let name = args.next().map(String::as_str).unwrap_or("");
    let outcome = match name {
        "selftest" => selftest(),
        "apply" => write_case(Case::Apply),
        "apply-pop" => write_case(Case::ApplyPop),
        "apply-partial" => write_case(Case::ApplyPartial),
        "apply-pause" => write_case(Case::ApplyPause),
        "hostile-names" => hostile_names(),
        "no-baseline" => write_case(Case::NoBaseline),
        "stale" => write_case(Case::Stale),
        "digest-mismatch" => digest_mismatch(),
        "prefixed" => prefixed(),
        "escaped-list" => escaped_list(),
        "tui-seam" => tui_seam(),
        "tui-alternatives" => tui_alternatives(),
        _ => {
            eprintln!(
                "error: unknown write-harness case '{name}'; cases are {}",
                CASES.join(", ")
            );
            return Some(ExitCode::from(2));
        }
    };
    Some(report(outcome))
}

/// Which case is running: the inputs its plan and its baseline depend on.
///
/// A variant per case that builds a plan through `plan_for`. A case that reads no apt file
/// (`selftest`), writes no plan (`hostile-names`) or prints before it refuses (`digest-mismatch`,
/// `prefixed`) has none, and each of those is a function of its own.
#[derive(Clone, Copy)]
enum Case {
    Apply,
    ApplyPause,
    /// The replace write plus the one creation a stock Pop!_OS install needs.
    ApplyPop,
    /// The same two-write plan with the pause armed, so the shell can break the *second* write while
    /// the first one is still unwritten and the whole run is past its last validation: the run then
    /// reports what it had already changed instead of claiming a clean system
    /// (docs/spec/tui.md, TUI-8; docs/spec/apply.md).
    ApplyPartial,
    /// `apply` with no baseline at all.
    NoBaseline,
    /// `apply` with a baseline `fresh::MAX_LAG_SECS + 1` ahead of the mirror's proof.
    Stale,
    /// `apply`'s write, carrying a digest that does not describe its bytes.
    DigestMismatch,
}

impl Case {
    /// The platform this case's plan claims.
    ///
    /// A case never reads `/etc/os-release`: `apply` takes a plan and never looks at the
    /// distribution, so a Pop case needs a platform value and nothing else.
    fn platform(self) -> Platform {
        match self {
            // The only cases whose plan creates a file: `plan::validate` refuses a creation on any
            // other platform, so this value is what makes the two-write plan representable.
            Case::ApplyPop | Case::ApplyPartial => Platform::PopOs,
            _ => Platform::Ubuntu,
        }
    }
}

/// Why a case produced no `OK` line.
enum Fault {
    /// The harness could not build the case at all: fixture, image layout, or IO.
    Harness(String),
    /// A broken harness constant. A `SELFTEST …` line, so a moved fixture fails loudly.
    Selftest(String),
    /// A write the plan itself refused, before any disk operation.
    Plan(PlanError),
    /// The writer refused the run, with its own exit code.
    Apply(ApplyError),
}

/// Print the one line this fault reports, on the stream the shell reads it from, and return the
/// process's exit code.
fn report(outcome: Result<String, Fault>) -> ExitCode {
    match outcome {
        Ok(line) => {
            println!("{line}");
            ExitCode::SUCCESS
        }
        Err(Fault::Harness(message)) => {
            eprintln!("error: {message}");
            ExitCode::from(1)
        }
        Err(Fault::Selftest(line)) => {
            println!("{line}");
            ExitCode::from(1)
        }
        Err(Fault::Plan(err)) => {
            println!("ERR Plan: {err}");
            ExitCode::from(1)
        }
        Err(Fault::Apply(err)) => {
            let code = err.exit_code();
            println!("ERR {}: {err}", token(&err));
            ExitCode::from(code)
        }
    }
}

/// The token that names this refusal in the one machine-readable line.
fn token(err: &ApplyError) -> &'static str {
    match err {
        ApplyError::NotRoot => "NotRoot",
        ApplyError::Plan(_) => "Plan",
        ApplyError::NoBaseline => "NoBaseline",
        ApplyError::Stale { .. } => "Stale",
        ApplyError::Read { .. } => "Read",
        ApplyError::TooLarge { .. } => "TooLarge",
        ApplyError::Target { .. } => "Target",
        ApplyError::Owner { .. } => "Owner",
        ApplyError::Changed { .. } => "Changed",
        ApplyError::Exists { .. } => "Exists",
        ApplyError::Backup { .. } => "Backup",
        ApplyError::Write { .. } => "Write",
        // The restore reader is reached by the CLI, not by this harness: its container cases are
        // W27–W33. The token must still name it, because this mapping is what a refusal printed
        // through the harness carries.
        ApplyError::Restore { .. } => "Restore",
        ApplyError::Time { .. } => "Time",
    }
}

/// One case that writes: guard, plan, baseline, apply.
fn write_case(case: Case) -> Result<String, Fault> {
    require_container()?;
    // Armed before the plan is built, so the hook inside `apply` sees it. `apply-partial` arms it for
    // the same reason `apply-pause` does: its second write is broken by the shell while the run is
    // held at the checkpoint, which is the only way a two-write plan can fail after its first write.
    if matches!(case, Case::ApplyPause | Case::ApplyPartial) {
        PAUSE_ENABLED.store(true, Ordering::SeqCst);
    }
    let plan = plan_for(case)?;
    let baseline = baseline_of(case)?;
    let outcome = apply::apply(&plan, baseline.as_ref(), NOW_SECS).map_err(Fault::Apply)?;
    Ok(format!(
        "OK backup={} wrote={}",
        outcome.backup_id.as_str(),
        written_of(&outcome.touched)
    ))
}

/// The TUI's own write path, exercised as root inside the disposable container: the plan a
/// `prepare` leaves in the driver is committed through the seam, which must reach the same writer
/// the CLI uses and leave the same backup behind (docs/spec/tui.md, TUI-10).
///
/// The `prepare` half is proven by `the_tui_seam_shows_the_lines_the_cli_would_print`, which
/// compares the seam's plan with the CLI's byte for byte; what this case adds is that the write
/// behind `commit()` actually lands.
fn tui_seam() -> Result<String, Fault> {
    require_container()?;
    let plan = plan_for(Case::Apply)?;
    let baseline = baseline_of(Case::Apply)?;
    let roots: [MirrorRoot; 0] = [];
    let inventory = sources::inventory(Path::new(apply::APT_DIR), &roots, false);
    let mut driver = TuiDriver {
        root: true,
        sudo: String::from("sudo apt-scout --tui"),
        // This case drives `commit`, so it writes the plan it was handed and reads no row: the
        // ranking, the country map and the refusals stay empty here instead of being invented.
        ranked: Vec::new(),
        apt_dir: Path::new(apply::APT_DIR),
        inventory: &inventory,
        roots: &roots,
        platform: Case::Apply.platform(),
        countries: std::collections::HashMap::new(),
        rejected: Vec::new(),
        run_country: None,
        baseline,
        pending: Some((plan, NOW_SECS)),
        // `r` is a re-probe, and this process makes no network request: with no candidate set
        // `TuiDriver::reprobe` answers `None` before it builds a `Progress` or a probe, so no key
        // this case could press reaches the network. The suite, the arch and the limit below are
        // what such a pass would carry — the fixture's own suite, the arch the container matrix
        // builds, the run's default row limit — and nothing here reads them.
        reference: None,
        candidates: Vec::new(),
        codename: String::from("noble"),
        arch: String::from("amd64"),
        top: DEFAULT_TOP,
        verbose: false,
        // The harness asks no AS source and reads no environment, so there is no AS answer to
        // remember and none to rank a mirror against.
        mirror_asn: std::collections::HashMap::new(),
        server_asn: None,
    };
    let lines = match driver.commit() {
        Committed::Written { lines } => lines,
        Committed::Refused { lines, .. } => {
            return Err(Fault::Harness(format!(
                "the seam refused a plan it was handed: {}",
                lines.join(" / ")
            )));
        }
        Committed::NotRoot { .. } => {
            return Err(Fault::Harness(String::from(
                "the seam reported a non-root uid inside the write container",
            )));
        }
    };
    // The directory the plan was named with, from the instant the seam holds the way `prepare` holds
    // it: a write that minted its own name instead would create a directory the dialog never printed
    // (docs/spec/tui.md, TUI-7).
    let (_, now) = driver
        .pending
        .as_ref()
        .ok_or_else(|| Fault::Harness(String::from("the seam wrote a plan it no longer holds")))?;
    let named = manifest::BackupId::from_secs(*now)
        .map_err(|e| Fault::Harness(format!("the seam's plan names no backup: {e}")))?;
    let backup = lines
        .first()
        .and_then(|line| line.strip_prefix("backup: "))
        .ok_or_else(|| Fault::Harness(String::from("the seam printed no backup line")))?;
    let expected = format!("{}/{}", apply::BACKUP_ROOT, named.as_str());
    if backup != expected {
        return Err(Fault::Harness(format!(
            "the plan named the backup {expected} and the write created {backup}"
        )));
    }
    let manifest = Path::new(backup).join("MANIFEST");
    if !manifest.is_file() {
        return Err(Fault::Harness(format!(
            "no MANIFEST in the backup the seam reported: {}",
            manifest.display()
        )));
    }
    Ok(format!("OK backup={backup} via=tui-seam"))
}

/// The alternatives half of the TUI seam (docs/spec/apply.md, APPLY-7; docs/spec/tui.md, TUI-5).
///
/// The first checked mirror is the active URI and every other checked mirror reaches the plan as a
/// `# alternative: <uri>` comment line, in rank order, so the confirmation dialog prints it and the
/// writer writes it. The case drives `prepare(&[0])` first — a one-mirror plan, which must print and
/// write no alternative line — then `prepare(&[0, 1])` and `commit()`, which must show the second
/// mirror in the dialog and write it above the changed line in the real `/etc/apt` file. Every
/// dialog line is printed so the shell asserts what the confirmation showed; the file itself is left
/// for the shell to read and hand to apt.
fn tui_alternatives() -> Result<String, Fault> {
    require_container()?;
    let roots = [MirrorRoot {
        host: String::from("archive.ubuntu.com"),
        path: String::from("/"),
    }];
    let inventory = sources::inventory(Path::new(APT_DIR), &roots, false);
    let proof_date = proof()?;
    let primary = probed_from(proof_date.seconds(), Some(proof_date));
    let alternative = Probed {
        url: String::from(ALTERNATIVE_URL),
        ..probed_from(proof_date.seconds(), Some(proof_date))
    };
    let mut driver = TuiDriver {
        root: true,
        sudo: String::from("sudo apt-scout --tui"),
        ranked: vec![primary, alternative],
        apt_dir: Path::new(APT_DIR),
        inventory: &inventory,
        roots: &roots,
        platform: Platform::Ubuntu,
        countries: std::collections::HashMap::new(),
        rejected: Vec::new(),
        run_country: None,
        baseline: Some(baseline()?),
        pending: None,
        reference: None,
        candidates: Vec::new(),
        codename: String::from("noble"),
        arch: String::from("amd64"),
        top: DEFAULT_TOP,
        verbose: false,
        mirror_asn: std::collections::HashMap::new(),
        server_asn: None,
    };
    let wanted = format!("# alternative: {ALTERNATIVE_URL}");
    let prepared = |driver: &mut TuiDriver<'_>, chosen: &[usize]| -> Result<Vec<String>, Fault> {
        match driver.prepare(chosen) {
            crate::tui::Prepared::Plan { lines, .. } => Ok(lines),
            crate::tui::Prepared::Refused { lines, exit } => Err(Fault::Harness(format!(
                "the seam refused {chosen:?} ({exit}): {}",
                lines.join(" / ")
            ))),
        }
    };
    // A one-mirror plan carries, prints and writes no alternative (APPLY-7).
    let single = prepared(&mut driver, &[0])?;
    if single.iter().any(|line| line.contains("# alternative:")) {
        return Err(Fault::Harness(format!(
            "a one-mirror plan printed an alternative: {}",
            single.join(" / ")
        )));
    }
    let single_bytes = driver
        .pending
        .as_ref()
        .map(|(plan, _)| plan.writes().first().map(|w| w.new_bytes.clone()))
        .ok_or_else(|| Fault::Harness(String::from("a one-mirror plan left no plan")))?
        .ok_or_else(|| Fault::Harness(String::from("a one-mirror plan left no write")))?;
    if String::from_utf8_lossy(&single_bytes).contains("# alternative:") {
        return Err(Fault::Harness(String::from(
            "a one-mirror plan wrote an alternative",
        )));
    }
    // Two checked mirrors: the second is the plan's alternative, in the dialog and in the bytes.
    let lines = prepared(&mut driver, &[0, 1])?;
    for line in &lines {
        println!("dialog: {line}");
    }
    if !lines.iter().any(|line| line.contains(&wanted)) {
        return Err(Fault::Harness(format!(
            "the confirmation dialog shows no '{wanted}': {}",
            lines.join(" / ")
        )));
    }
    let backup = match driver.commit() {
        Committed::Written { lines } => lines
            .first()
            .and_then(|line| line.strip_prefix("backup: "))
            .map(str::to_string)
            .ok_or_else(|| Fault::Harness(String::from("the write printed no backup line")))?,
        Committed::Refused { lines, exit } => {
            return Err(Fault::Harness(format!(
                "the write refused a plan the dialog showed ({exit}): {}",
                lines.join(" / ")
            )));
        }
        Committed::NotRoot { .. } => {
            return Err(Fault::Harness(String::from(
                "the seam reported a non-root uid inside the write container",
            )));
        }
    };
    let path = replace_target()?.from_under(Path::new(APT_DIR));
    let written = fs::read_to_string(&path)
        .map_err(|e| Fault::Harness(format!("cannot read {} back: {e}", path.display())))?;
    if !written.contains(&format!("{wanted}\n")) {
        return Err(Fault::Harness(format!(
            "{} does not carry the written '{wanted}' line: {}",
            path.display(),
            written.escape_debug()
        )));
    }
    if !written.contains(MIRROR_URL) {
        return Err(Fault::Harness(format!(
            "{} does not name the primary mirror: {}",
            path.display(),
            written.escape_debug()
        )));
    }
    // APPLY-7: the alternative is a comment directly above the changed line, never beside or below
    // it, so apt reads the primary URI and never the comment.
    let lines: Vec<&str> = written.lines().collect();
    let above = lines
        .windows(2)
        .any(|pair| pair[0] == wanted && pair[1].contains(MIRROR_URL));
    if !above {
        return Err(Fault::Harness(format!(
            "{} carries '{wanted}' but not directly above the changed line: {}",
            path.display(),
            written.escape_debug()
        )));
    }
    Ok(format!("OK backup={backup} via=tui-alternatives"))
}

/// The targets one run changed, relative to `/etc/apt`, comma-separated and in change order.
fn written_of(touched: &[Touched]) -> String {
    touched
        .iter()
        .map(|t| t.target.relative().display().to_string())
        .collect::<Vec<String>>()
        .join(",")
}

/// The one case that touches no file.
fn selftest() -> Result<String, Fault> {
    let proof = proof()?;
    let stale = stale_date()?;
    let stale_lag = fresh::lag(stale.seconds(), proof.seconds());
    if !fresh::is_stale(stale_lag) {
        return Err(Fault::Selftest(format!(
            "SELFTEST stale constant is {stale_lag} seconds, needs more than {}",
            fresh::MAX_LAG_SECS
        )));
    }
    Ok(format!(
        "HARNESS 1 cases={CONTRACT_CASES} proof={} baseline={} stale=yes",
        proof.seconds(),
        baseline()?.seconds()
    ))
}

/// Print every listed name's verdict, taken from the real parsers and the real path builder.
///
/// The spelling a name has as a target is the writer's own (`sources.list.d/<name>`), and the path
/// an accepted one prints is the one `Target::relative` builds, never the input echoed back with a
/// prefix. A runtime demonstration, not a regression guard: `plan.rs`'s enum makes an out-of-root
/// target unrepresentable, so no case can detect a writer that opened a path outside the two
/// roots — the type is the control. Nothing here writes.
fn hostile_names() -> Result<String, Fault> {
    require_container()?;
    let mut lines = Vec::with_capacity(HOSTILE_NAMES.len());
    for name in HOSTILE_NAMES {
        match Target::parse(&format!("sources.list.d/{name}")) {
            Ok(target) => lines.push(format!("UNDER {}", target.relative().display())),
            Err(_) => lines.push(format!("REFUSED {name}")),
        }
    }
    Ok(lines.join("\n"))
}

/// Refuse every write case outside a disposable container.
///
/// This is the only thing between a mistaken host run and the host's `/etc/apt`, so it comes
/// before `plan_for` reads anything: a refusal here means no apt file was even opened.
fn require_container() -> Result<(), Fault> {
    if Path::new("/.dockerenv").exists() || Path::new("/run/.containerenv").exists() {
        return Ok(());
    }
    Err(Fault::Harness(
        "refusing to run a write case outside a container: /.dockerenv and /run/.containerenv \
         are both absent. Write cases exist only in a disposable container, so nothing was written."
            .to_string(),
    ))
}

/// Build this case's plan from the apt configuration on disk. No network, no parameters.
fn plan_for(case: Case) -> Result<Plan, Fault> {
    let proof = proof()?;
    let probed = probed_from(proof.seconds(), Some(proof));
    Plan::for_apply(&probed, case.platform(), Vec::new(), writes_for(case)?).map_err(Fault::Plan)
}

/// The mirror every case plans against. Its URL is unresolvable, so no case can depend on it
/// answering, and `verified` is the date the verification pass handed out, or `None` when the only
/// date the mirror showed was outside the signed region.
fn probed_from(updates_date: i64, verified: Option<VerifiedDate>) -> Probed {
    Probed {
        url: MIRROR_URL.to_string(),
        updates_date,
        verified_updates: verified,
        lag_secs: 0,
        throughput_bps: 1,
        latency_ms: 1,
        same_as: false,
        signature: SignatureStatus::verified_for_test(),
    }
}

/// Every write this case's plan carries, in the order `apply` reaches them.
fn writes_for(case: Case) -> Result<Vec<PlannedWrite>, Fault> {
    let target = replace_target()?;
    let original = original_of(&target)?;
    let new_bytes = rewritten(&original.bytes);
    // `digest-mismatch` records the digest of the bytes being *replaced*: a real digest of the
    // wrong content, which is the confusion the digest rule exists to refuse. No other case can
    // reach it, because the rewrite always changes the bytes it describes.
    let digest = match case {
        Case::DigestMismatch => sha256(&original.bytes),
        _ => sha256(&new_bytes),
    };
    let replace = PlannedWrite {
        target,
        new_bytes,
        digest,
        original: Some(original),
        effect: Effect::Replace,
    };
    match case {
        // Creations run first, so the security source is the plan's first write. `apply-partial` is
        // the same plan: its second write is the one the shell breaks.
        Case::ApplyPop | Case::ApplyPartial => Ok(vec![security_sources()?, replace]),
        _ => Ok(vec![replace]),
    }
}

/// The write that repairs a Pop!_OS install: `system-security.sources`, absent and unused.
///
/// `original: None` is a claim about the disk, not a bug: `capture` is what finds a file where the
/// plan says there is none, so a pre-existing or symlinked create target is refused by the writer
/// with its own variant instead of being pre-empted here.
fn security_sources() -> Result<PlannedWrite, Fault> {
    let name = SourceName::parse(EXCLUDED_NAME).map_err(Fault::Plan)?;
    let new_bytes = SECURITY_SOURCES.to_vec();
    Ok(PlannedWrite {
        target: Target::SourcesListD(name),
        digest: sha256(&new_bytes),
        new_bytes,
        original: None,
        effect: Effect::Create,
    })
}

/// The one case that aims `plan::validate`'s digest rule at a plan that breaks it.
///
/// `Plan::for_apply` is the only constructor and the fields are private, so no writer code can hold
/// a plan whose digest is not its bytes: such a plan is refused where it is built, before `apply`
/// is called and before any disk operation.
fn digest_mismatch() -> Result<String, Fault> {
    require_container()?;
    match plan_for(Case::DigestMismatch) {
        Err(fault) => Err(fault),
        // Unreachable unless the construction stops checking the bytes against the digest.
        Ok(_) => Err(Fault::Harness(
            "a plan whose recorded digest is not the digest of its bytes was accepted, so nothing \
             refuses a write of one content behind a proof issued for another"
                .to_string(),
        )),
    }
}

/// The file this case replaces, by the one selection rule every case shares.
///
/// `/etc/apt/sources.list` when it exists at all (any type); otherwise the first `.sources` entry
/// of `/etc/apt/sources.list.d` in byte order, minus `EXCLUDED_NAME`. Symlinks are followed on
/// purpose, here and at `sources.list.d` alike: refusing a symlinked target is `apply`'s job, and
/// a case asserts exactly that refusal, so this function must not pre-empt it.
fn replace_target() -> Result<Target, Fault> {
    let apt = Path::new(APT_DIR);
    if fs::symlink_metadata(apt.join("sources.list")).is_ok() {
        return Ok(Target::SourcesList);
    }
    let dir = apt.join("sources.list.d");
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(no_source_file()),
        Err(e) => return Err(listing_failed(&dir, &e)),
    };
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| listing_failed(&dir, &e))?;
        if let Some(name) = entry.file_name().to_str() {
            names.push(name.to_string());
        }
    }
    names.sort();
    for name in names {
        if !name.ends_with(".sources") || name == EXCLUDED_NAME {
            continue;
        }
        // A name `SourceName::parse` refuses cannot be a target; that is a plan refusal, not a
        // missing file, so it is reported as one.
        return SourceName::parse(&name)
            .map(Target::SourcesListD)
            .map_err(Fault::Plan);
    }
    Err(no_source_file())
}

fn no_source_file() -> Fault {
    Fault::Harness("no apt source file to plan against".to_string())
}

fn listing_failed(dir: &Path, err: &io::Error) -> Fault {
    Fault::Harness(format!("cannot list {}: {err}", dir.display()))
}

/// The state `apply` compares the plan against, read the way `apply` reads it.
///
/// `fs::metadata` follows a symlink and `fs::read` follows it too, which is what `apply`'s own
/// capture compares against once it has taken its `lstat`.
fn original_of(target: &Target) -> Result<FileState, Fault> {
    let path = target.from_under(Path::new(APT_DIR));
    let failed = |e: io::Error| Fault::Harness(format!("cannot read {}: {e}", path.display()));
    let meta = fs::metadata(&path).map_err(failed)?;
    let bytes = fs::read(&path).map_err(failed)?;
    Ok(FileState {
        dev: meta.dev(),
        ino: meta.ino(),
        mode: meta.mode() & 0o7777,
        uid: meta.uid(),
        gid: meta.gid(),
        bytes,
    })
}

/// The bytes this case writes: the archive host replaced once, or one appended comment when the
/// file does not name it. Deterministic, so the digest is too.
fn rewritten(bytes: &[u8]) -> Vec<u8> {
    let Some(at) = bytes
        .windows(ARCHIVE_HOST.len())
        .position(|w| w == ARCHIVE_HOST)
    else {
        let mut out = bytes.to_vec();
        if !out.ends_with(b"\n") {
            out.push(b'\n');
        }
        out.extend_from_slice(APPENDED_LINE);
        return out;
    };
    let mut out = Vec::with_capacity(bytes.len());
    out.extend_from_slice(&bytes[..at]);
    out.extend_from_slice(MIRROR_HOST);
    out.extend_from_slice(&bytes[at + ARCHIVE_HOST.len()..]);
    out
}

/// The fixture's text.
fn fixture_text() -> Result<&'static str, Fault> {
    std::str::from_utf8(FIXTURE)
        .map_err(|e| Fault::Harness(format!("harness fixture is unusable: it is not UTF-8: {e}")))
}

/// The verified date of one `InRelease` body: the verifier's in-region read of that body, with a
/// proof attached. The harness can name no other date — `VerifiedDate` has one constructor and it
/// lives in `verify` (D25).
fn verified_date(text: &str) -> Result<VerifiedDate, Fault> {
    verify::verified_date_for_test(text).ok_or_else(|| {
        Fault::Harness(
            "harness fixture is unusable: the strict in-region parse found no Date to trust"
                .to_string(),
        )
    })
}

/// The mirror's proof, and the baseline of every case but `stale`: `1_794_472_142`.
fn proof() -> Result<VerifiedDate, Fault> {
    verified_date(fixture_text()?)
}

/// The fixture with its `Date:` line moved one second past `fresh::MAX_LAG_SECS`.
fn stale_inrelease() -> Result<String, Fault> {
    let text = fixture_text()?;
    if !text.contains(FIXTURE_DATE_LINE) {
        return Err(Fault::Harness(format!(
            "harness fixture is unusable: it has no '{FIXTURE_DATE_LINE}' line to replace"
        )));
    }
    Ok(text.replacen(FIXTURE_DATE_LINE, STALE_DATE_LINE, 1))
}

/// The stale body's date: `1_794_558_543`, exactly `MAX_LAG_SECS + 1` after the proof.
fn stale_date() -> Result<VerifiedDate, Fault> {
    verified_date(&stale_inrelease()?)
}

/// The fixture with a `Date:` line the signature does not cover placed before the armour.
///
/// The line is the same one `stale` rewrites the body with, so the forgery claims to be a day and a
/// second newer than the body it is glued to: a reader that took it would call the mirror fresher
/// than the mirror's own signature says it is.
fn prefixed_body() -> Result<String, Fault> {
    Ok(format!("{STALE_DATE_LINE}\n{}", fixture_text()?))
}

/// The run's verified baseline: the date the verification pass read in the fixture's signed region.
fn baseline() -> Result<VerifiedDate, Fault> {
    proof()
}

/// The baseline this case runs with, if it has one.
fn baseline_of(case: Case) -> Result<Option<VerifiedDate>, Fault> {
    match case {
        // The writer's own refusal: a run that cannot say how old its mirror is may not write.
        Case::NoBaseline => Ok(None),
        // `MAX_LAG_SECS + 1` ahead of the mirror's proof, so `check_freshness` must refuse it.
        Case::Stale => Ok(Some(stale_date()?)),
        _ => Ok(Some(baseline()?)),
    }
}

/// The one case that proves the strict in-region parse is what authorizes a write.
///
/// The same body is refused by the strict read and accepted by the tolerant one (the read-only
/// ranking's), and a mirror whose only date came from the tolerant read has no proof to write with.
fn prefixed() -> Result<String, Fault> {
    require_container()?;
    let body = prefixed_body()?;
    let Err(refusal) = fresh::release_date(&body) else {
        return Err(Fault::Harness(
            "the strict parse accepted a body with a Date: line before the armour, so a date the \
             signature does not cover could authorize a write"
                .to_string(),
        ));
    };
    println!("STRICT refused: {refusal}");
    let tolerated = fresh::release_date_tolerant(&body).map_err(|e| {
        Fault::Harness(format!(
            "harness fixture is unusable: the tolerant parse refused the prefixed body: {e}"
        ))
    })?;
    println!("TOLERANT {tolerated}");
    let writes = writes_for(Case::Apply)?;
    match Plan::for_apply(
        &probed_from(tolerated, None),
        Case::Apply.platform(),
        Vec::new(),
        writes,
    ) {
        Err(err) => Err(Fault::Plan(err)),
        // Unreachable unless the proof rule names the wrong half of the pair.
        Ok(_) => Err(Fault::Harness(
            "a mirror whose only date sits outside the signed region was given a proof, so the \
             tolerant read can authorize a write"
                .to_string(),
        )),
    }
}

/// The hook `apply::run` calls between its last validation and its first sweep.
///
/// Absent from every non-harness build (`apply` gates the call, not this function), and a no-op
/// here until the `apply-pause` case arms it. It reads no environment: both paths are compiled in.
pub fn pause_after_validation() {
    if !PAUSE_ENABLED.load(Ordering::SeqCst) {
        return;
    }
    if let Err(e) = pause() {
        eprintln!("error: the pause could not be taken: {e}; the case fails");
        std::process::exit(i32::from(PAUSE_FAILED));
    }
}

/// Land the marker the shell waits for, then hold the write zone until it is released.
///
/// The wait is bounded and monotonic: a release that never comes exits with a code no other path
/// produces, so a broken handshake fails its case instead of passing it on a substituted file.
fn pause() -> io::Result<()> {
    fs::create_dir_all(PAUSE_DIR)?;
    let mut marker = fs::File::create(PAUSE_MARKER)?;
    marker.write_all(b"paused\n")?;
    marker.sync_all()?;
    let started = Instant::now();
    while !Path::new(PAUSE_RELEASE).exists() {
        if started.elapsed() >= PAUSE_LIMIT {
            eprintln!("error: the pause was never released after 30 s; the case fails");
            std::process::exit(i32::from(PAUSE_FAILED));
        }
        thread::sleep(PAUSE_POLL);
    }
    Ok(())
}
