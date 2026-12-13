# Why the fixture launch is a compiled-in answer set

The TUI has to be inspected on the developer's own laptop against data that reaches no network and does not depend
on what a mirror answers today.
`scripts/tui-demo.sh` already fixes the apt side of a run: it mounts a fixture `/etc/apt` and starts the binary
against it.
The other side is not fixed.
A run asks for the Launchpad page, the reference `InRelease`, every candidate's `InRelease` and sample, and four
geolocation sources, and those answers decide what the table, the panel and the plan show.
This record decides where a fixed set of answers enters, so that one screen is reproducible and nothing leaves the
process.

## The forces

- The inspection has to show the production renderer.
  A fixture entry that starts below the pipeline would draw a screen nobody ships, and the plan, the confirmation and
  the writer's call all sit behind the same path the release binary takes.
- The seam already exists.
  `src/http.rs` has a `Fetch` trait with one implementation for the network and a `Canned` one compiled only for
  tests (`src/http.rs:55`, `:231`), so the pipeline reads bytes through one narrow interface already.
- A release binary must not gain a way to be fed a mirror list.
  A flag, an environment variable or a path would be exactly that, and it would sit in the shipped artifact where
  every future patch has to keep it safe.
- The write harness set the precedent.
  `apt_scout_write_harness` is a `--cfg` passed through `RUSTFLAGS`, declared in `build.rs` so the compiler knows the
  name, compiled out of every other build, and pinned by a unit test that asserts a default build has none of it.
- A Cargo feature was rejected for that harness and the reasons hold here too: a feature is a build knob anyone can
  turn, it appears in the shipped crate's feature list, and it invites a default that enables it.

## What was decided

- **A second cfg, `apt_scout_offline_demo`, and one module behind it.**
  `src/demo.rs` holds a type that implements `http::Fetch`, and every answer it gives is a constant or a file under
  `tests/fixtures/tui/`.
  The name says what the build is for, and it is the second of the two names `build.rs` declares.
- **The seam is a function, not a type change.**
  The pipeline takes its fetch from one `net()` call, in `run()` and in the probe threads, and the cfg swaps that
  function's body; everything downstream keeps taking `&dyn Fetch` and cannot tell which implementation it was
  given.
- **The fixture answers nothing it does not carry.**
  Any other URL is an error, so a scene that needs an answer nobody wrote fails loudly instead of reaching the
  network, and the offline claim does not depend on the boundary holding.
- **The geolocation sources fail, on purpose.**
  An answer there would be an IP, and an IP sends the run to Team Cymru over plain DNS, which no `Fetch` can serve.
  The scene therefore states the state the run has when geolocation answers nothing: `ip: unknown`, `as: unknown`,
  and the reason the table already prints for it.
- **It replaces the network, not a path.**
  Every build still reads the `/etc/apt` it is given and gains no path override, so the disposable-container rule
  the threat model holds for the write harness is not touched: the demo build writes only what the container it runs
  in already holds.
- **`src/demo.rs` is compiled by `cargo test` as well as by the demo build**, through
  `#[cfg(any(test, apt_scout_offline_demo))]`, and its unit tests tie the page to the answer table.
  The write harness needed a second CI clippy pass because nothing else compiled it; this module does not, because
  `check` already runs the tests that hold it.

## What this rules out

- A runtime knob: `--mirror-list <path>`, `--offline`, `APT_SCOUT_FIXTURE`, a config file, or any other input that
  selects fixture data in a binary anyone can download.
- A `__demo` subcommand, or a second binary that builds the model and hands it to the renderer.
  The write harness can drive the writer through `tui::run`'s own seam because writing is what it proves; a screen
  is proved by the run that produces its rows, and a subcommand would skip the pipeline.
- A local HTTP server inside the container.
  It needs a listener in the run that claims to be offline, a second program in the image, and hostnames that
  resolve, and it turns the mirror list back into data supplied from outside the binary.
- Reusing `apt_scout_write_harness` for both surfaces: the harness is the write entry point, and one name would make
  a build that compiles the fixture also compile the write cases.
- A `/.dockerenv` guard on the demo build.
  The write harness has one because a write case changes the files of the machine it runs on; the demo build adds no
  authority a release build does not have, so a guard would protect nothing and would stop the one place the TUI can
  be looked at without Docker.

## What it costs

- A third build configuration to keep compiling, and a second name in `build.rs`.
- `src/demo.rs` and its page are tree code that only a test run and the demo build compile, so a change to the
  pipeline's request pattern can pass every default gate and still break the demo; the capture run is what finds
  that.
- The scene is authored, not a saved response.
  One screen has to carry a long host, a wide character, a control character, a fresh row and refused rows at once,
  and no single saved answer does; `docs/spec/testing.md` `TEST-2`'s rule about real responses stays about the
  parsers' fixtures, and the capture's manifest says which revision the scene was rendered at.
- The demo build cannot show anything geolocation would add, so the AS column and the panel's `ip:` and `as:` lines
  are part of the scene, not a measurement.

## What this does not decide

- What the scene contains, which sizes are captured, and where the captures are written: `docs/spec/testing.md`
  `TEST-11` holds those, and `scripts/tui-demo.sh` is where they happen.
- Localization. v1 prints English only (D79), and this record adds no locale path to the demo build: the captures
  are English pictures and claim nothing about a catalogue.
- Whether a capture is visual acceptance. It is what the user inspects, and the acceptance is the user's.
