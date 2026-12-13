//! The fixture launch: one authored scene served through `http::Fetch` (ADR-0017,
//! `docs/spec/testing.md` TEST-11).
//!
//! A `--tui` run draws what the pipeline learned from five kinds of answer: the Launchpad page, the
//! canonical archive's `-updates` `InRelease`, every candidate's `-updates` and `-security`
//! `InRelease`, and its throughput sample. This module answers all five from constants compiled into
//! the binary, so a screen is reproducible and nothing leaves the process.
//!
//! The rules it keeps, because they are what makes the launch honest:
//!
//! - It reads no environment variable and no path for its answers, so no shipped binary gains a way
//!   to be fed a mirror list. The `/etc/apt` a run reads is still the real one it was given.
//! - A URL the scene does not carry is an error, so a scene that needs an answer nobody wrote fails
//!   loudly instead of reaching a network, and the offline claim does not depend on the boundary
//!   holding.
//! - The geolocation sources answer a failure and never an address. An address would send the run to
//!   Team Cymru over plain DNS, which no `Fetch` can serve, so the scene states the state a run has
//!   when geolocation answers nothing: `ip: unknown`, `as: unknown`, and the reason it prints.
//! - The scene is authored rather than saved from a run: one screen has to carry a host long enough
//!   to be clipped, a country name with a wide character, a country name with a control character,
//!   accepted rows and refused rows at once, and no single real response does.
//! - Every scene URL is one `mirrors::validate_url` accepts, so the rows are what production would
//!   probe rather than a shape only the fixture can reach.

use std::time::Duration;

use crate::http::{Fetch, Fetched, HttpError};

/// The Launchpad archive-mirrors page, as the parser reads it (`tests/fixtures/tui/launchpad.html`).
const PAGE: &str = include_str!("../tests/fixtures/tui/launchpad.html");
/// The canonical archive's real, signed `-updates` InRelease, the same file the parsers' fixtures
/// carry: `gpgv` verifies it against the image's Ubuntu archive keyring, so the run has a verified
/// freshness baseline and a write is possible.
const ARCHIVE_INRELEASE: &[u8] = include_bytes!("../tests/fixtures/signed/noble-updates-InRelease");
/// The release every answer here is about, the one the fixture `/etc/apt` names.
const CODENAME: &str = "noble";
/// The pocket whose `Date` the ranking baseline is.
const UPDATES_SUITE: &str = "noble-updates";
/// The informational pocket: `Date` only, and one mirror serves none at all.
const SECURITY_SUITE: &str = "noble-security";
/// The canonical archive a run reads its ranking baseline from (`main::REFERENCE`).
const ARCHIVE_HOST: &str = "archive.ubuntu.com";
/// The path under which that archive serves the release.
const ARCHIVE_ROOT: &str = "/ubuntu";
/// The size of the throughput sample: over `probe::MIN_SAMPLE`, and one body for every mirror.
const SAMPLE_BYTES: usize = 65_536;
/// The four geolocation sources (`geo::SOURCES`). Every one answers a failure here.
const GEOLOCATION: [&str; 4] = [
    "http://geoip.ubuntu.com/lookup",
    "https://ifconfig.co/json",
    "https://ipinfo.io/json",
    "https://www.cloudflare.com/cdn-cgi/trace",
];

/// The scene's `-updates` dates, as the `Date:` header a mirror serves. They are absolute rather
/// than derived from a clock: the reference is the archive's own `Date`, and each mirror is a fixed
/// number of hours behind it.
const LT_SLOW: &str = "Date: Wed, 11 Nov 2026 11:29:02 UTC\n";
const LONG_HOST: &str = "Date: Thu, 12 Nov 2026 06:29:02 UTC\n";
const JP: &str = "Date: Thu, 12 Nov 2026 05:29:02 UTC\n";
const ESCAPED: &str = "Date: Thu, 12 Nov 2026 04:29:02 UTC\n";
const UNVERIFIED: &str = "Date: Thu, 12 Nov 2026 02:29:02 UTC\n";
const NOT_XZ: &str = "Date: Thu, 12 Nov 2026 07:29:02 UTC\n";
const STALE: &str = "Date: Wed, 11 Nov 2026 02:29:02 UTC\n";

/// The `-security` dates: informational only, and one mirror serves no `-security` pocket at all.
const SEC_LT: &str = "Date: Thu, 12 Nov 2026 06:29:02 UTC\n";
const SEC_LONG_HOST: &str = "Date: Thu, 12 Nov 2026 04:29:02 UTC\n";
const SEC_JP: &str = "Date: Thu, 12 Nov 2026 03:29:02 UTC\n";
const SEC_ESCAPED: &str = "Date: Thu, 12 Nov 2026 01:29:02 UTC\n";
const SEC_UNVERIFIED: &str = "Date: Thu, 12 Nov 2026 00:29:02 UTC\n";
const SEC_NOT_XZ: &str = "Date: Thu, 12 Nov 2026 07:29:02 UTC\n";
const SEC_STALE: &str = "Date: Wed, 11 Nov 2026 02:29:02 UTC\n";

/// The fixture `Fetch` a `--cfg apt_scout_offline_demo` build hands the pipeline. A unit struct: the
/// answers are constants, so there is nothing to carry.
pub(crate) struct Offline;

/// What one pocket answers.
enum Answer {
    /// The archive's signed InRelease, verbatim.
    Signed,
    /// A `Date:` line and nothing else: a real mirror with no signature, which verification calls
    /// invalid and ranking still accepts.
    Dated(&'static str),
    /// The mirror does not serve this pocket.
    NotFound,
    /// The request never completed.
    Unreachable(&'static str),
}

/// What the throughput request answers.
enum Sample {
    /// An xz-shaped body, read in `Duration`.
    Xz(Duration),
    /// An error page served with HTTP 200: the state `probe` refuses as a bad sample.
    NotXz,
}

/// One mirror of the scene: where it lives, what its two pockets say, how fast it answers, and
/// whether it redirects the request to another host.
struct Scene {
    host: &'static str,
    https: bool,
    updates: Answer,
    security: Answer,
    /// Time to first byte of the `-updates` request.
    ttfb: Duration,
    sample: Sample,
    final_host: Option<&'static str>,
}

impl Scene {
    fn scheme(&self) -> &'static str {
        if self.https { "https" } else { "http" }
    }

    /// The mirror's URL as the page lists it and as `probe` trims it: no trailing slash.
    fn base(&self) -> String {
        format!("{}://{}/ubuntu", self.scheme(), self.host)
    }
}

/// The scene, in the order the page lists it. Ranking re-sorts the accepted rows; the refused ones
/// keep their place after them, so the screen shows every state at once.
const SCENE: [Scene; 10] = [
    Scene {
        host: "mirror.lt.example",
        https: true,
        updates: Answer::Signed,
        security: Answer::Dated(SEC_LT),
        ttfb: Duration::from_millis(21),
        sample: Sample::Xz(Duration::from_millis(5)),
        final_host: Some("cdn.lt.example"),
    },
    Scene {
        host: "mirror2.lt.example",
        https: true,
        updates: Answer::Dated(LT_SLOW),
        security: Answer::NotFound,
        ttfb: Duration::from_millis(40),
        sample: Sample::Xz(Duration::from_millis(8)),
        final_host: None,
    },
    Scene {
        host: "mirror-with-a-long-hostname.eu.archive.example-mirror.net",
        https: true,
        updates: Answer::Dated(LONG_HOST),
        security: Answer::Dated(SEC_LONG_HOST),
        ttfb: Duration::from_millis(55),
        sample: Sample::Xz(Duration::from_millis(12)),
        final_host: None,
    },
    Scene {
        host: "mirror.jp.example",
        https: true,
        updates: Answer::Dated(JP),
        security: Answer::Dated(SEC_JP),
        ttfb: Duration::from_millis(60),
        sample: Sample::Xz(Duration::from_millis(20)),
        final_host: None,
    },
    Scene {
        host: "mirror.esc.example",
        https: false,
        updates: Answer::Dated(ESCAPED),
        security: Answer::Dated(SEC_ESCAPED),
        ttfb: Duration::from_millis(70),
        sample: Sample::Xz(Duration::from_millis(30)),
        final_host: None,
    },
    Scene {
        host: "unverified.example",
        https: true,
        updates: Answer::Dated(UNVERIFIED),
        security: Answer::Dated(SEC_UNVERIFIED),
        ttfb: Duration::from_millis(90),
        sample: Sample::Xz(Duration::from_millis(40)),
        final_host: None,
    },
    Scene {
        host: "notxz.example",
        https: true,
        updates: Answer::Dated(NOT_XZ),
        security: Answer::Dated(SEC_NOT_XZ),
        ttfb: Duration::from_millis(50),
        sample: Sample::NotXz,
        final_host: None,
    },
    Scene {
        host: "stale.example",
        https: true,
        updates: Answer::Dated(STALE),
        security: Answer::Dated(SEC_STALE),
        ttfb: Duration::from_millis(80),
        sample: Sample::Xz(Duration::from_millis(25)),
        final_host: None,
    },
    Scene {
        host: "gone.example",
        https: true,
        updates: Answer::NotFound,
        security: Answer::NotFound,
        ttfb: Duration::from_millis(30),
        sample: Sample::NotXz,
        final_host: None,
    },
    Scene {
        host: "unreachable.example",
        https: false,
        updates: Answer::Unreachable("the connection was refused"),
        security: Answer::NotFound,
        ttfb: Duration::from_millis(30),
        sample: Sample::NotXz,
        final_host: None,
    },
];

/// The one throughput sample every mirror serves: an xz header and filler, so `probe`'s magic check
/// and its `MIN_SAMPLE` floor both pass without pretending to be an archive.
static SAMPLE: [u8; SAMPLE_BYTES] = build_sample();

const fn build_sample() -> [u8; SAMPLE_BYTES] {
    let mut out = [b'x'; SAMPLE_BYTES];
    out[0] = 0xFD;
    out[1] = b'7';
    out[2] = b'z';
    out[3] = b'X';
    out[4] = b'Z';
    out[5] = 0;
    out
}

/// What a mirror serves instead of the sample when it answers HTTP 200 with an error page.
const NOT_AN_XZ_FILE: &str = "<html><body>404 Not Found</body></html>\n";

impl Fetch for Offline {
    fn get(
        &self,
        url: &str,
        max_bytes: u64,
        _range: Option<(u64, u64)>,
    ) -> Result<Fetched, HttpError> {
        if url == crate::LAUNCHPAD {
            return Ok(fetched(
                url,
                PAGE.as_bytes().to_vec(),
                Duration::from_millis(9),
                Duration::from_millis(14),
                None,
                max_bytes,
            ));
        }
        // No address is ever handed to the run, so no Team Cymru lookup can follow: a plain DNS
        // query is the one thing this scene cannot answer.
        if GEOLOCATION.contains(&url) {
            return Err(HttpError::Transport(
                String::from("the fixture launch answers no geolocation"),
                String::from(url),
            ));
        }
        let Some((_, host, path)) = split(url) else {
            return Err(miss(url));
        };
        if host == ARCHIVE_HOST {
            return archive(url, path, max_bytes);
        }
        // The scene's own mirrors: the base URL the row was written for, then one of the three paths
        // a probe asks for.
        let Some(scene) = SCENE.iter().find(|scene| url.starts_with(&scene.base())) else {
            return Err(miss(url));
        };
        let rest = &url[scene.base().len()..];
        if rest == inrelease_path(UPDATES_SUITE) {
            return scene.inrelease(url, &scene.updates, true, max_bytes);
        }
        if rest == inrelease_path(SECURITY_SUITE) {
            return scene.inrelease(url, &scene.security, false, max_bytes);
        }
        if is_sample(rest) {
            return Ok(scene.throughput(url, max_bytes));
        }
        Err(miss(url))
    }
}

impl Scene {
    /// One `InRelease` answer, with the request's own timings. Only the `-updates` pocket redirects:
    /// the scene names a second host for the answer a run decides on.
    fn inrelease(
        &self,
        url: &str,
        answer: &Answer,
        moves: bool,
        max_bytes: u64,
    ) -> Result<Fetched, HttpError> {
        let elapsed = self.ttfb + Duration::from_millis(3);
        let final_url = self.redirect(url, moves);
        match answer {
            Answer::Signed => Ok(fetched(
                url,
                ARCHIVE_INRELEASE.to_vec(),
                self.ttfb,
                elapsed,
                final_url,
                max_bytes,
            )),
            Answer::Dated(body) => Ok(fetched(
                url,
                body.as_bytes().to_vec(),
                self.ttfb,
                elapsed,
                final_url,
                max_bytes,
            )),
            Answer::NotFound => Err(HttpError::Status(404, String::from(url))),
            Answer::Unreachable(why) => {
                Err(HttpError::Transport(String::from(*why), String::from(url)))
            }
        }
    }

    /// Where the answer came from: the request's own URL, or the same path on the scene's second
    /// host. `moves` is false for the informational `-security` pocket, whose final URL nothing reads
    /// and which therefore never moves.
    fn redirect(&self, url: &str, moves: bool) -> Option<String> {
        let to = self.final_host.filter(|_| moves)?;
        let (_, _, path) = split(url)?;
        Some(format!("https://{to}{path}"))
    }

    /// The throughput answer: the shared sample read in the scene's time, or an error page where the
    /// mirror has nothing to serve.
    fn throughput(&self, url: &str, max_bytes: u64) -> Fetched {
        match self.sample {
            Sample::Xz(read_in) => fetched(
                url,
                SAMPLE.to_vec(),
                self.ttfb,
                read_in,
                Some(String::from(url)),
                max_bytes,
            ),
            Sample::NotXz => fetched(
                url,
                NOT_AN_XZ_FILE.as_bytes().to_vec(),
                self.ttfb,
                self.ttfb + Duration::from_millis(2),
                Some(String::from(url)),
                max_bytes,
            ),
        }
    }
}

/// The canonical archive: the reference `-updates` InRelease, and a `-security` pocket the archive
/// does not serve in this scene (informational only, so the run continues without it).
fn archive(url: &str, path: &str, max_bytes: u64) -> Result<Fetched, HttpError> {
    let Some(pocket) = path.strip_prefix(ARCHIVE_ROOT) else {
        return Err(miss(url));
    };
    if pocket == inrelease_path(UPDATES_SUITE) {
        let ttfb = Duration::from_millis(12);
        return Ok(fetched(
            url,
            ARCHIVE_INRELEASE.to_vec(),
            ttfb,
            ttfb + Duration::from_millis(3),
            None,
            max_bytes,
        ));
    }
    if pocket == inrelease_path(SECURITY_SUITE) {
        return Err(HttpError::Status(404, String::from(url)));
    }
    Err(miss(url))
}

/// The `Date` every `Dated` answer carries, so the tests can state the lag each row is meant to have
/// without a clock: the reference is the archive's own signed `Date`.
#[cfg(test)]
fn scene_date(body: &str) -> i64 {
    crate::fresh::release_date_tolerant(body).expect("a scene date parses")
}

fn inrelease_path(suite: &str) -> String {
    format!("/dists/{suite}/InRelease")
}

/// A candidate's throughput request: `dists/<codename>/main/binary-<arch>/Packages.xz`. The arch is
/// the container's, not the scene's, so it is matched rather than pinned; the codename is the release
/// the fixture `/etc/apt` names, and a run for another release is a scene this module does not carry.
fn is_sample(path: &str) -> bool {
    path.starts_with(&format!("/dists/{CODENAME}/main/binary-")) && path.ends_with("/Packages.xz")
}

/// `scheme`, `authority` and `path` of an absolute URL, or `None` for anything else. Not a URL
/// parser: the scene carries only the shapes `mirrors::validate_url` accepts.
fn split(url: &str) -> Option<(&str, &str, &str)> {
    let (scheme, rest) = url.split_once("://")?;
    let end = rest.find('/').unwrap_or(rest.len());
    let (authority, path) = rest.split_at(end);
    Some((scheme, authority, path))
}

/// The refusal a URL nobody wrote an answer for gets, naming the URL so the run says what it asked
/// for instead of quietly answering something else.
fn miss(url: &str) -> HttpError {
    HttpError::Transport(String::from("not in the fixture scene"), String::from(url))
}

/// One answer, cut at the caller's cap the way a ranged read is: every body here is smaller than
/// every cap, so the cut exists to keep the contract rather than to be taken.
fn fetched(
    url: &str,
    mut body: Vec<u8>,
    ttfb: Duration,
    elapsed: Duration,
    final_url: Option<String>,
    max_bytes: u64,
) -> Fetched {
    if body.len() as u64 > max_bytes {
        body.truncate(max_bytes as usize);
    }
    Fetched {
        body,
        elapsed,
        ttfb,
        final_url: final_url.unwrap_or_else(|| String::from(url)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mirrors;

    /// The page names every mirror the scene answers for, and no other: a row added to one and not
    /// the other is a mirror the screen shows with no data, or data for a row nobody sees.
    #[test]
    fn the_scene_page_and_the_answer_table_name_the_same_mirrors() {
        let page = mirrors::parse_launchpad(PAGE).expect("the scene page parses");
        let mut listed: Vec<&str> = page.iter().map(|m| m.url.trim_end_matches('/')).collect();
        listed.sort_unstable();
        let mut answered: Vec<String> = SCENE.iter().map(Scene::base).collect();
        answered.sort_unstable();
        assert_eq!(listed, answered);
    }

    /// The escaping case needs a country heading with a control character and the wide-character case
    /// needs one with a wide character: both live in this page and nowhere else in a run.
    #[test]
    fn the_scene_carries_a_wide_character_and_a_control_character() {
        assert!(
            PAGE.contains('\u{1b}'),
            "the page carries no control character"
        );
        assert!(
            PAGE.contains('\u{65e5}'),
            "the page carries no wide character"
        );
        // `strip_tags` is the only thing between the page and the row, so the escape has to survive
        // it: a heading that lost one would make the renderer look honest with nothing to escape.
        let page = mirrors::parse_launchpad(PAGE).expect("the scene page parses");
        assert!(
            page.iter().any(|m| m.country.contains('\u{1b}')),
            "no country heading carries the control character"
        );
        assert!(
            page.iter().any(|m| m.country.contains('\u{65e5}')),
            "no country heading carries the wide character"
        );
    }

    /// A URL nobody wrote an answer for is an error, not a fabricated body: a scene that silently
    /// answered its own URL would hide the moment the pipeline started asking for something new.
    #[test]
    fn a_url_the_scene_does_not_carry_is_an_error() {
        for url in [
            "https://example.invalid/x",
            "https://mirror.lt.example/ubuntu/dists/noble-backports/InRelease",
            "https://mirror.lt.example/ubuntu/pool/main/a/a/x.deb",
        ] {
            match Offline.get(url, 1024, None) {
                Err(HttpError::Transport(why, named)) => {
                    assert_eq!(why, "not in the fixture scene", "{url}");
                    assert_eq!(named, url);
                }
                other => panic!("{url} answered {other:?} instead of an error"),
            }
        }
    }

    /// The geolocation sources must fail and never answer an address: an address sends the run to
    /// Team Cymru over plain DNS, which no `Fetch` can serve, and the capture would then be a run
    /// against a name this scene never learned.
    #[test]
    fn the_geolocation_sources_answer_a_failure() {
        for url in GEOLOCATION {
            match Offline.get(url, 4096, None) {
                Err(HttpError::Transport(..)) => {}
                other => panic!("{url} answered {other:?} instead of a failure"),
            }
        }
        // The same claim through the pipeline's own source list: nothing learned, four reasons.
        let (geo, notes) = crate::geo::detect(&Offline);
        assert_eq!(geo.country, None);
        assert_eq!(geo.ip, None);
        assert_eq!(geo.asn, None);
        assert_eq!(notes.len(), GEOLOCATION.len());
    }

    /// Every mirror the page lists is one production would probe: a scene URL the validator refuses
    /// would never become a row, so the screen would show a mirror no real run can reach.
    #[test]
    fn every_scene_url_passes_the_production_validator() {
        let page = mirrors::parse_launchpad(PAGE).expect("the scene page parses");
        for mirror in &page {
            assert_eq!(
                mirrors::validate_url(&mirror.url),
                Ok(()),
                "{} is not a URL production would probe",
                mirror.url
            );
        }
    }

    /// Each dated row is the lag the scene says it is, read from the archive's own date: a `Date`
    /// edited without its lag would silently change which mirror is stale and which earns the
    /// warning the capture is meant to show.
    #[test]
    fn every_dated_answer_is_the_lag_the_scene_declares() {
        let reference =
            crate::fresh::release_date_tolerant(&String::from_utf8_lossy(ARCHIVE_INRELEASE))
                .expect("the archive InRelease carries a date");
        let lags: [(&str, i64); 7] = [
            (LT_SLOW, 21 * 3600),
            (LONG_HOST, 2 * 3600),
            (JP, 3 * 3600),
            (ESCAPED, 4 * 3600),
            (UNVERIFIED, 6 * 3600),
            (NOT_XZ, 3600),
            (STALE, 30 * 3600),
        ];
        for (body, lag) in lags {
            assert_eq!(
                crate::fresh::lag(reference, scene_date(body)),
                lag,
                "{body:?} is not {lag} s behind the reference"
            );
        }
        // One row is stale, one is a warning, and the rest are ordinary: the screen has to show all
        // three states, so the numbers above are the scene and not decoration.
        assert!(crate::fresh::is_stale(30 * 3600));
        assert!(!crate::fresh::is_stale(21 * 3600));
        let margin = crate::fresh::MAX_LAG_SECS - crate::fresh::MAX_LAG_SECS / 5;
        assert!(21 * 3600 > margin, "the slow row earns the lag warning");
        assert!(6 * 3600 < margin, "the ordinary rows earn none");
    }

    /// The `Signed` body is the archive's own file, so the demo build verifies it with the same
    /// `gpgv` call production makes. Pinned here as the fixture it is: a body that lost its armour
    /// would leave a root write with no baseline.
    #[test]
    fn the_signed_answer_starts_like_a_cleartext_signed_file() {
        assert!(ARCHIVE_INRELEASE.starts_with(b"-----BEGIN PGP SIGNED MESSAGE-----"));
        assert!(crate::fresh::release_date(&String::from_utf8_lossy(ARCHIVE_INRELEASE)).is_ok());
    }
}
