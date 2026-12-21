#!/usr/bin/env bash
# See the TUI in a real terminal without touching this machine's apt files or network.
#
# The binary always reads /etc/apt, so the only honest way to show it fixture data is a container
# whose /etc/apt is a fixture. Every build here carries `--cfg apt_scout_offline_demo`, so the mirror
# list, the probes and the geolocation sources come from a scene compiled into the binary
# (ADR-0017): nothing leaves the container and the screen is reproducible.
#
#   bash scripts/tui-demo.sh                  build once, then look
#   bash scripts/tui-demo.sh --check          print what it would run, and why, then exit
#   bash scripts/tui-demo.sh --smoke          run the cases that need no terminal
#   bash scripts/tui-demo.sh --capture-all    write every capture and its manifest under /tmp
#   bash scripts/tui-demo.sh --image ubuntu:22.04
#
# A capture is a picture of one screen for a person to inspect; it is not visual acceptance.
set -euo pipefail

# The directory this script lives in, so the capture reader is found from any working directory.
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)

# The counters and their three verbs are declared before anything that can fail: `build_demo` asserts
# what it built, and a call to `fail` from a function defined earlier than `fail` is a "command not
# found" that exits 127 with no FAIL line and no terminator (mutation test of #195).
passed=0
failed=0
status=0
pass() { passed=$((passed + 1)); echo "PASS $1"; }
fail() { failed=$((failed + 1)); echo "FAIL $1"; status=1; }

image=ubuntu:24.04
fixture=tests/fixtures/tui/apt
check_only=no
smoke=no
capture_all=no
while [ "$#" -gt 0 ]; do
  case $1 in
    --check) check_only=yes ;;
    --smoke) smoke=yes ;;
    --capture-all) capture_all=yes ;;
    --image) shift; image=$1 ;;
    --fixture) shift; fixture=$1 ;;
    -h|--help) sed -n "2,15p" "$0"; exit 0 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
  shift
done

target=x86_64-unknown-linux-musl
platform=linux/amd64
builder=ghcr.io/cross-rs/$target:main
binary=target/tui-demo/apt-scout
# The only build configuration that answers from a scene: the same cfg `build.rs` declares and
# `docs/spec/testing.md` TEST-11 requires. A plain build carries neither the scene nor the name.
demo_cfg='--cfg apt_scout_offline_demo'

[ -n "$image" ] && [ -n "$fixture" ] || { echo "a flag was given without a value" >&2; exit 2; }
[ -f "$fixture/sources.list" ] || {
  echo "no $fixture/sources.list: the demo needs a fixture apt directory" >&2; exit 2; }

# Keys are pressed `keys_delay` seconds after the container starts, not as it starts: the run drops
# the keys queued while it worked, by design (D16b), so input written before the table exists is
# input the run is right to ignore. The scene is compiled in, so the probe finishes well inside the
# delay; a run that is slower would keep the keys and fail its own assertions here, loudly.
keys_delay=4

# The captures, in the order `--capture-all` takes them: name|rows|cols|uid|extra args|keys|exit.
# The keys are printf escapes and reach the run through the pty, which is the only thing the run
# reads (a pipe on standard input would not be the terminal it draws on). A case's keys are a
# comma-separated token list: `feed_keys` writes one token, sleeps `key_gap` seconds, and writes the
# next, because a key that arrives while the confirmation frame is being drawn, or is still queued
# when the arming drain runs, is discarded (TEST-11; TUI-10). `\x1b[B` stays one token, so an arrow
# is never split across a sleep. The five dialog captures (confirm-root, confirm-compact,
# confirm-cancel, help-compact, monochrome-confirm) end with Ctrl-C while the dialog is on screen,
# so no write happens in any of them: a person inspecting them sees the dialog itself.
# root-result-compact is the one root capture that writes, once, in its disposable container, and
# leaves through the Result dialog rather than Ctrl-C.
cases='
wide|50|160|1000||\x1b|0
medium|40|120|1000||\x1b[B,\x1b[B,\x1b[B,\x1b[B,\x1b[B,\x1b[B,\x1b|0
compact|24|80|1000||\x1b|0
undersized|8|30|1000||\r,\r,\x1b,\x1b|0
monochrome|30|100|1000|--no-color|\x1b|0
nonroot-confirm|40|120|1000||\x1b[B,\r,\r,\r,\r|3
root-write|40|120|0||\r,\r,\r,\r|0
confirm-root|40|120|0||\r,\r,\x03|0
confirm-compact|24|80|1000||\r,\r,\x03|0
confirm-cancel|40|120|0||\r,\r,\x1b[C,\x03|0
help-compact|24|80|1000||?,\x03|0
monochrome-confirm|30|100|1000|--no-color|\r,\r,\x03|0
root-result-compact|24|80|0||\r,\r,\r,\r|0
'
# The count the checklist prints comes from the table itself, never from a second copy of it.
case_count=$(printf '%s\n' "$cases" | grep -c '|')
# What each capture's key script means, for the manifest a reader sees beside the picture.
key_legend() {
  case $1 in
    wide|compact|monochrome) echo 'Esc (quit, no changes)' ;;
    medium) echo 'Down x6 then Esc (panel on the first refused row)' ;;
    undersized) echo 'Enter x2 then Esc x2 (the plan does not fit, so no dialog)' ;;
    nonroot-confirm) echo 'Down, Enter, Enter, Enter, Enter (warning, dialog, sudo line, quit)' ;;
    root-write) echo 'Enter, Enter, Enter, Enter (warning, dialog, write, quit)' ;;
    confirm-root|confirm-compact) echo 'Enter, Enter, Ctrl-C (warning, dialog, leave without writing)' ;;
    confirm-cancel) echo 'Enter, Enter, Right, Ctrl-C (warning, dialog, focus Cancel, leave)' ;;
    help-compact) echo '? then Ctrl-C (help, leave)' ;;
    monochrome-confirm) echo 'Enter, Enter, Ctrl-C (warning, dialog, leave without writing)' ;;
    root-result-compact) echo 'Enter x4 (warning, dialog, write, leave from the Result)' ;;
  esac
}

# Seconds between two key tokens: enough for a dialog that a token opened to be drawn, drained and
# armed before the confirming token arrives (TUI-10).
key_gap=0.5

if [ "$check_only" = yes ]; then
  cat <<EOF
This script would, in order:
  1. build $binary with $builder (linux/amd64, static musl) and RUSTFLAGS='$demo_cfg'
  2. run it in $image as uid 1000 against a read-only fixture /etc/apt
Reads: the fixture sources.list, and read-only /etc/apt inside the container.
Writes: nothing on this machine. uid 1000 cannot write, and every answer comes from the scene.
The scene (tests/fixtures/tui/launchpad.html and src/demo.rs): a long host, a wide-character
country, a control-character country, six accepted mirrors and four refused ones. Geolocation
answers a failure on purpose, so the table's AS column and the panel's ip:/as: read unknown.

--capture-all would take these $case_count captures, in one run each, under /tmp/apt-scout-captures/<rev>/:
EOF
  # Read from the table that drives the run, never from a copy of it. The copy this block used to carry
  # named three sizes and three key scripts the run no longer took: undersized as 40x14, where the plan
  # fits and no refusal line is drawn, and both confirmation cases at a size where the plan does not fit
  # and Enter is inert. A checklist a person reads before a visual inspection is the last place to keep a
  # second copy of the run's parameters (review of #196).
  printf '  %-21s %-8s %-6s %s\n' name size uid 'keys'
  while IFS='|' read -r cname crows ccols cuid cextra _; do
    [ -n "$cname" ] || continue
    printf '  %-21s %-8s %-6s %s%s\n' "$cname" "${ccols}x${crows}" "$cuid" \
      "$(key_legend "$cname")" "${cextra:+ with $cextra}"
  done <<< "$cases"
  cat <<'EOF'
Each one is taken on a pseudo-terminal whose size was set with stty, records stty -g before the
launch and after it exits, and passes only when the two are equal (TUI-11). The root case writes a
container-local copy of the fixture and leaves no container behind; no host directory is mounted
writable and network is none everywhere.
Visual checklist:
  [ ] the table names each mirror with rank, country, latency, throughput and lag
  [ ] Space checks a row and the Detail panel follows the cursor
  [ ] Enter shows the plan, and its warning step when a mirror earns one
  [ ] a second Enter prints the sudo line (non-root) or writes the plan (root)
  [ ] the root dialog names the refresh before consent, and the Result names --restore
  [ ] leaving the TUI after a root write runs /usr/bin/apt-get update and prints its report
  [ ] q and Esc both leave the terminal as it was
EOF
  exit 0
fi

# The one build every mode runs: the scene is compiled in, so nothing here needs a network. The
# build runs as the host user, not root: a root build leaves root-owned files in target/, and the
# one thing this script must not need is sudo to clean up after itself (review of #168).
build_demo() {
  mkdir -p target/tui-demo
  echo "building $binary with $demo_cfg ..." >&2
  docker run --rm --platform "$platform" -v "$PWD":/src -w /src \
    -u "$(id -u):$(id -g)" -e HOME=/tmp \
    -e RUSTFLAGS="$demo_cfg" \
    -e CARGO_TARGET_DIR=/src/target/tui-demo -e CARGO_HOME=/src/target/docker-cargo \
    -e RUSTUP_HOME=/src/target/docker-rustup \
    "$builder" sh -c '
      set -e
      # The cross image carries a toolchain but not this target, so the installer always runs; it is a
      # no-op when the shared CARGO_HOME already has it (scripts/docker-test.sh uses the same one).
      base=https://static.rust-lang.org/rustup/dist/x86_64-unknown-linux-gnu
      cd /tmp
      curl -sSfLO "$base/rustup-init"
      curl -sSfLO "$base/rustup-init.sha256"
      sha256sum -c rustup-init.sha256
      chmod +x rustup-init
      ./rustup-init -y --profile minimal --default-toolchain stable -t x86_64-unknown-linux-musl >/dev/null 2>&1
      rm -f rustup-init rustup-init.sha256
      . /src/target/docker-cargo/env
      cd /src
      cargo build --release --locked --target x86_64-unknown-linux-musl
    ' >/dev/null
  cp "target/tui-demo/$target/release/apt-scout" "$binary"
  # TEST-11: the fixture build must say what it is, because it answers every request from compiled-in
  # constants. The line is asserted where the artifact is made, so a build that lost the marker fails
  # here and not in a reader's head.
  if ! demo_version=$(docker run --rm --network none --platform "$platform" \
    -v "$PWD/$binary":/apt-scout:ro --entrypoint /apt-scout "$image" --version 2>&1); then
    fail "the fixture build's --version could not be read: $demo_version"
  else
    case "$demo_version" in
      *offline-demo*) pass "the fixture build's --version names it: $demo_version" ;;
      *) fail "the fixture build's --version does not name it: $demo_version" ;;
    esac
  fi
}

# The reader every capture below is judged by must hold its one property before it judges anything:
# a control code in a capture never reaches the output (security audit of #195, P2-2).
if reader_why=$(python3 "$here/tui-capture-text.py" --self-test 2>&1); then
  pass "$reader_why"
else
  fail "the capture reader's self-test failed: $reader_why"
fi

if [ "$smoke" = yes ]; then
  # The artifact these cases describe is the one this tree builds: a binary left by an earlier run
  # would make every line below a statement about a file nobody just compiled (mutation test of #195).
  build_demo
  runner() {
    docker run --rm --platform "$platform" \
      -v "$PWD/$fixture":/etc/apt:ro -v "$PWD/$binary":/apt-scout:ro \
      -u 1000:1000 --entrypoint /apt-scout "$image" "$@"
  }
  # Through the same counters, and never as `pass "$(runner ...)"`: a substitution that fails
  # yields error text and the status of the substitution is not the status of `pass`, so a broken
  # runner would print PASS (final delta review of #195, P2-1).
  if version=$(runner --version 2>&1); then
    pass "--version: $version"
  else
    fail "--version could not be read: $version"
  fi
  set +e
  out=$(runner --tui 2>&1)
  rc=$?
  set -e
  if [ "$rc" = 2 ] && printf "%s" "$out" | grep -q terminal; then
    pass "--tui without a terminal exits 2 and names the terminal"
  else
    fail "--tui without a terminal: rc=$rc out=$out"
  fi
  echo "SMOKE $((passed + failed)) checked, $passed PASS, $failed FAIL"
  exit $status
fi

if [ "$capture_all" = no ]; then
  build_demo
  echo "opening the TUI: q or Esc leaves. Nothing is written."
  docker run --rm -it --platform "$platform" \
    -v "$PWD/$fixture":/etc/apt:ro \
    -v "$PWD/$binary":/apt-scout:ro \
    -u 1000:1000 \
    --entrypoint /apt-scout "$image" --tui --top 8 --any
  exit 0
fi

# ---------------------------------------------------------------------------------------------
# --capture-all: every capture of TEST-11 in one run, under /tmp/apt-scout-captures/<revision>/.
command -v timeout >/dev/null || {
  echo "no timeout command: every capture is bounded, so this refuses rather than risk a hang" >&2
  exit 2
}

revision=$(git rev-parse HEAD)
short=$(git rev-parse --short HEAD)
branch=$(git branch --show-current)
dirty=$(git status --porcelain | wc -l | tr -d ' ')
tree=clean
[ "$dirty" = 0 ] || tree="dirty ($dirty files)"
[ "$dirty" = 0 ] || short="$short-dirty"
dir="/tmp/apt-scout-captures/$short"
mkdir -p "$dir"
manifest="$dir/MANIFEST"
prefix="apt-scout-capture-$$"

build_demo

# The container's own shell, one script for every case: the case script arrives base64-encoded as
# position 1, so no quoting layer can rewrite a key. `script` is what allocates the pty; `docker run`
# without `-t` hands the container a pipe, and the run would exit 2 with its terminal message there.
# The script and the keys are this file's own constants: both come from the `cases` table below and
# from nothing a caller passes, so `sh` on a decoded script and `printf %b` on keystrokes never turn an
# argument or the environment into a command (security audit of #195, P2-5).
outer='set -u
printf "%s" "$1" | base64 -d > /tmp/case.sh || { echo "@@HARNESS base64 failed"; exit 1; }
script -q -e -c "sh /tmp/case.sh" /dev/null
exit 0'

# One capture. The pty script sets the size, records the modes, launches, and records them again.
# `stty -icrnl` runs before the modes are recorded and before the launch: a key that reaches the pty
# before the run's own raw mode would otherwise have its `\r` turned into `\n` by the line
# discipline, and crossterm reads that as Ctrl-J, not as Enter. The modes compared afterwards are
# still the ones the run found, so the restoration proof is unchanged. The root case copies the
# read-only fixture into its own /etc/apt: the fixture is never a target, and no host directory is
# mounted writable.
#
# The keys are written through a held-open pipe. The end of the input is a byte too: when `script`
# reads its own end of input it writes a 0x00 into the pty, and crossterm reads that as Ctrl-Space.
# A closed pipe after a lone `Esc` delivers `Esc` and that 0x00 in one read, which crossterm parses
# as Alt+Space, so the keystroke that was meant to quit ticks a checkbox instead and the capture
# hangs. The writer sleeps instead of closing, and the pipe ends after the run has already read its
# keys. Each key token is its own write, `key_gap` seconds apart (see the `cases` table).
feed_keys() {
  local tokens=$1 token first=yes
  local IFS=','
  for token in $tokens; do
    if [ "$first" = yes ]; then
      first=no
    else
      sleep "$key_gap"
    fi
    printf '%b' "$token" || true
  done
  sleep 30
}

capture() {
  local name=$1 rows=$2 cols=$3 run_uid=$4 extra=$5 keys=$6 want=$7
  local file="$dir/$name.ansi"
  local container="$prefix-$name"
  local pty encoded rc=0
  pty=$(cat <<PTY
set -u
if [ "\$(id -u)" = 0 ]; then
  rm -f /etc/apt/sources.list
  rm -rf /etc/apt/sources.list.d
  cp /fixture/sources.list /etc/apt/sources.list || { echo '@@SETUP the fixture could not be copied'; exit 1; }
  chmod 0644 /etc/apt/sources.list
fi
stty rows $rows cols $cols
stty -icrnl
printf '@@SIZE %s\n' "\$(stty size)"
stty -g > /tmp/before
/apt-scout --tui --top 8 --any $extra
rc=\$?
stty -g > /tmp/after
if [ "\$(cat /tmp/before)" = "\$(cat /tmp/after)" ]; then echo '@@RESTORED yes'; else echo '@@RESTORED no'; fi
echo "@@EXIT \$rc"
if [ "\$(id -u)" = 0 ]; then
  echo '@@BACKUP'
  ls -la /var/backups/apt-scout/ 2>&1
  cat /var/backups/apt-scout/*/MANIFEST 2>&1
  echo '@@SOURCES'
  cat /etc/apt/sources.list
fi
PTY
)
  encoded=$(printf '%s' "$pty" | base64 | tr -d '\n')
  if [ "$run_uid" = 0 ]; then
    timeout -s KILL 120 docker run --rm -i --name "$container" \
      --network none --platform "$platform" \
      -v "$PWD/$fixture":/fixture:ro -v "$PWD/$binary":/apt-scout:ro \
      -e TERM=xterm-256color -e COLORTERM=truecolor -e LANG=C.UTF-8 \
      --entrypoint sh "$image" -c "$outer" sh "$encoded" > "$file" 2>&1 \
      < <(sleep "$keys_delay"; feed_keys "$keys") || rc=$?
  else
    timeout -s KILL 120 docker run --rm -i --name "$container" \
      --network none --platform "$platform" \
      -v "$PWD/$fixture":/etc/apt:ro -v "$PWD/$binary":/apt-scout:ro -u 1000:1000 \
      -e TERM=xterm-256color -e COLORTERM=truecolor -e LANG=C.UTF-8 \
      --entrypoint sh "$image" -c "$outer" sh "$encoded" > "$file" 2>&1 \
      < <(sleep "$keys_delay"; feed_keys "$keys") || rc=$?
  fi
  # `timeout` kills the client, not the container, and a plain SIGTERM would not stop it either:
  # the Docker client forwards the signal into the container and keeps waiting, so the bound is a
  # SIGKILL. An unresponsive capture is removed here rather than left running behind the next one.
  docker rm -f "$container" >/dev/null 2>&1 || true

  # The keys are echoed by the line discipline before the case script runs, so a marker is not
  # necessarily at the start of a line: the echoed bytes precede `@@SIZE` on the first line.
  cap_measured=$(tr -d '\r' < "$file" | grep -a -o -m1 '@@SIZE [0-9]* [0-9]*' | sed 's/^@@SIZE //' || true)
  cap_restored=$(tr -d '\r' < "$file" | grep -a -o -m1 '@@RESTORED [a-z]*' | sed 's/^@@RESTORED //' || true)
  cap_code=$(tr -d '\r' < "$file" | grep -a -o -m1 '@@EXIT [0-9]*' | sed 's/^@@EXIT //' || true)
  printf 'capture %s %sx%s uid=%s exit=%s measured=%s restored=%s keys=%s file=%s\n' \
    "$name" "$cols" "$rows" "$run_uid" "${cap_code:-none}" "${cap_measured:-none}" \
    "${cap_restored:-none}" "$(key_legend "$name")" "$file" >> "$manifest"
  # Beside every capture, the last screen it drew as text: the same picture, readable without a
  # terminal, so a reader who cannot open the .ansi can still see what the run showed. A missing or
  # empty one fails the capture: the .txt is the artifact a reader inspects, so a run that cannot
  # produce it has not finished its job, whatever the picture contained.
  text_file="${file%.ansi}.txt"
  text_why=""
  if ! screen "$file" > "$text_file" 2>/dev/null; then
    text_why="the capture's screen could not be read back into $text_file"
  elif [ ! -s "$text_file" ]; then
    text_why="the capture's screen was read back empty into $text_file"
  fi

  cap_why=""
  if [ "$rc" = 137 ] || [ "$rc" = 124 ]; then
    cap_why="the capture did not finish within 120 s"
  elif [ -n "$text_why" ]; then
    cap_why="$text_why"
  elif [ -z "$cap_measured" ]; then
    cap_why="no @@SIZE line: the pty never ran the case"
  elif [ "$cap_measured" != "$rows $cols" ]; then
    cap_why="the pty is '$cap_measured', not '$rows $cols'"
  elif [ "$cap_restored" != yes ]; then
    cap_why="the terminal was not restored (TUI-11)"
  elif [ "$cap_code" != "$want" ]; then
    cap_why="exit $cap_code, not $want"
  fi
  return 0
}

# Every glyph a capture drew, in the order it drew them, without position and colour sequences. A
# capture is a cell diff, so a word can be split between two cursor moves and reading the bytes for a
# contiguous string answers the wrong question; this asks "did the run draw this text at all", which is
# what an assertion on a capture means. It answers from both views of the same picture, because either
# can split a phrase and neither can invent one: the order the run drew the glyphs in, and the last
# screen reconstructed by position (`screen()` reports that one on its own, for a person).
drawn() {
  awk '{ gsub(/\033\[[0-9;?]*[a-zA-Z]/, ""); gsub(/\r/, ""); print }' "$1"
  screen "$1"
}

# The last screen of a capture, reconstructed by position: what a person looking at the terminal would
# have read. Written beside the capture so the manifest is readable without a terminal.
screen() {
  python3 "$here/tui-capture-text.py" "$1"
}

# The same picture cut at the alternate-screen leave: what the dialog showed before the run exited
# and the normal screen printed the refresh report and the harness markers.
screen_before_exit() {
  python3 "$here/tui-capture-text.py" "$1" --before-exit
}

# The refresh report is printed on the normal screen after the alternate screen exits: the stream
# past the last `?1049l` switch is where a reader sees it, and only the report's shape is asserted
# there, never apt-get's exit code: with `--network none` APT can report fetch warnings and exit 0 or
# non-zero, and the run's own exit stays 0 either way (TEST-11; APPLY-15).
refresh_report_problem() {
  local file="$dir/$1.ansi" report esc=$'\033'
  report=$(LC_ALL=C sed -e "s/.*${esc}\[?1049l//" "$file" 2>/dev/null \
    | LC_ALL=C tr -d '\r' \
    | LC_ALL=C awk '{ gsub(/\033\[[0-9;?]*[a-zA-Z]/, ""); print }' || true)
  if [ -z "$report" ]; then
    printf '%s' "the capture has no stream past the alternate screen exit"
    return 0
  fi
  if ! grep -a -q -F -- 'refresh: /usr/bin/apt-get update' <<<"$report"; then
    printf '%s' "the post-exit stream carries no refresh report"
    return 0
  fi
  if ! grep -a -q -E -- 'refresh: /usr/bin/apt-get update — (exit status: [0-9]+|signal: [0-9]+|timed out after 120 s|could not start|could not be waited for)' <<<"$report"; then
    printf '%s' "the refresh report names no outcome"
    return 0
  fi
  # The captured output, one line per fragment, is indented under the outcome line; a report that
  # names the command and its outcome and prints nothing it read has dropped what the reader needs.
  if ! awk '
    /^refresh: \/usr\/bin\/apt-get update/ { seen = 1; next }
    seen && /^  ./ { found = 1 }
    END { exit !found }
  ' <<<"$report"; then
    printf '%s' "the refresh report prints no captured output"
    return 0
  fi
  return 0
}

# The first expected pattern the capture does not show, or the first forbidden one it does. Every
# pattern after `--` must be absent.
missing() {
  local name=$1
  shift
  local file="$dir/$name.ansi"
  local must=yes pattern text
  # Read it once, into a variable: `grep -q` exits at the first match, and under `pipefail` the reader
  # it left writing would fail the pipeline instead of passing it.
  text=$(drawn "$file" 2>/dev/null || true)
  for pattern in "$@"; do
    if [ "$pattern" = "--" ]; then
      must=no
      continue
    fi
    if [ "$must" = yes ]; then
      if ! grep -a -q -F -- "$pattern" <<<"$text"; then
        printf '%s' "the capture does not show '$pattern'"
        return 0
      fi
    else
      if grep -a -q -F -- "$pattern" <<<"$text"; then
        printf '%s' "the capture shows '$pattern', which it must not"
        return 0
      fi
    fi
  done
  return 0
}

# The last screen a capture drew, or with `--before-exit` the picture cut at the alternate-screen
# leave: `missing` reads the glyphs the run drew at any time, while a focus mark or a focused-button
# footer can only be asserted on one picture, so the two questions have separate readers.
screen_has() {          # [--before-exit] name pattern...
  local reader=screen
  if [ "$1" = --before-exit ]; then reader=screen_before_exit; shift; fi
  local name=$1; shift
  local text; text=$($reader "$dir/$name.ansi" 2>/dev/null || true)
  for pattern in "$@"; do
    grep -a -q -F -- "$pattern" <<<"$text" \
      || { printf '%s' "the last screen does not show '$pattern'"; return 0; }
  done
  return 0
}

screen_missing() {      # [--before-exit] name pattern...
  local reader=screen
  if [ "$1" = --before-exit ]; then reader=screen_before_exit; shift; fi
  local name=$1; shift
  local text; text=$($reader "$dir/$name.ansi" 2>/dev/null || true)
  for pattern in "$@"; do
    grep -a -q -F -- "$pattern" <<<"$text" \
      && { printf '%s' "the last screen shows '$pattern', which it must not"; return 0; }
  done
  return 0
}

# An SGR sequence that sets a colour: 30-38, 40-48, 90-99 or 100-109 among its parameters. `--no-color`
# must leave none of them. `39` and `49` are the terminal's own defaults, which a reset selects and a
# colour does not set, so a run with no palette is allowed to name them; bold and reverse are not
# colours either.
colour_problem() {
  local esc=$'\033'
  local re="${esc}\[([0-9]+;)*(3[0-8]|4[0-8]|9[0-9]|10[0-9])(;[0-9]+)*m"
  if LC_ALL=C grep -a -q -E "$re" "$dir/$1.ansi"; then
    printf '%s' "a colour escape survived --no-color"
  fi
  return 0
}

# The banner the table opens with — the rows above its first section line — and the glyphs the capture
# drew. The phase line once reached the screen already painted, so the app's own colour landed in those
# rows as text; TEST-11 fails a capture whose banner rows carry anything but the wordmark, its border
# and the words the frame itself writes, and one whose drawn glyphs spell the app's own escape
# sequence or a control character's backslash-hex spelling, even where a later frame painted over it.
# Every dialog draws the table frame behind its box, so a dialog capture is judged on the same rows.
banner_problem() {
  local file="$dir/$1.ansi" text
  text=$(drawn "$file" 2>/dev/null || true)
  if grep -a -q -E -- '\\x1b\[[0-9;]+m' <<<"$text"; then
    printf '%s' "the glyphs the capture drew spell the app's own escape sequence"
    return 0
  fi
  text=$(screen "$file" 2>/dev/null || true)
  if grep -a -q -E -- '\\x[0-9a-fA-F]{2}' <<<"$text"; then
    printf '%s' "the glyphs the capture drew spell a backslash-hex escape for a control character"
    return 0
  fi
  printf '%s\n' "$text" | python3 -c '
import sys

# Every cell the banner may hold: the wordmark mask, the borders the frame draws and the \u2026 a clipped
# line ends on. They are taken out first, because a border can stand in the space between two words.
ALLOWED = set("\u2588\u2500\u2502\u250c\u2510\u2514\u2518\u251c\u2524\u252c\u2534\u253c\u2026")
# The titles the frame draws on a dialog top border: a dialog over the table can cover the section
# line, and its top border still marks where the banner ends and the body starts.
TITLES = (" Help ", " Before you confirm ", " Apply changes? ", " Quit? ", " Result ")
# The words the frame writes on those rows: they are text and not residue, and a fragment of one may
# survive where the mask leaves a gap.
WORDS = (
    "APT SCOUT",
    "UBUNTU / MIRROR SCOUT",
    "24.04 LTS // noble // amd64 // unknown",
    "LAUNCHPAD / 10 HOSTS",
    "DEMO / READ ONLY",
    "DEMO / CAN WRITE",
    "NON-ROOT / READ ONLY",
    "ROOT / CAN WRITE",
    " HOSTS",
)
FRAGMENTS = set()
for word in WORDS:
    for i in range(len(word)):
        for j in range(i + 1, len(word) + 1):
            FRAGMENTS.add(word[i:j])
# A host count is digits and marks, never letters.
MARKS = set("0123456789/.,")


def opens_body(row):
    # A body row is the section line, which the focus mark and the empty bar track may stand in
    # front of, a dialog top border covering that line, or a dialog that opens and closes on its
    # own row.
    bare = "".join(c for c in row if not c.isspace() and c not in "\u2591\u25b8")
    if bare.startswith("01/MIRRORINDEX"):
        return True
    for title in TITLES:
        at = row.find(title)
        if at >= 0 and row.rfind("\u250c", 0, at) >= 0 and row.find("\u2510", at) >= 0:
            return True
    stripped = row.strip()
    return stripped.startswith("\u250c") and stripped.endswith("\u2510")


def leftover(row):
    token = ""
    for cell in row:
        if cell in ALLOWED or cell.isspace():
            if token and token not in FRAGMENTS and not set(token) <= MARKS:
                return token
            token = ""
        else:
            token += cell
    if token and token not in FRAGMENTS and not set(token) <= MARKS:
        return token
    return ""


rows = sys.stdin.read().split("\n")
problem = ""
for index, row in enumerate(rows):
    if not opens_body(row):
        continue
    # A capture with no body row is not the table screen (the CLI report and the write case draw
    # no wordmark), so it has no banner rows to judge.
    for above in rows[:index]:
        token = leftover(above)
        if token:
            problem = "the banner carries %r, not a glyph it draws: %s" % (token, above.strip())
            break
    break
print(problem, end="")
'
}

# A dialog capture draws a centred box over the table frame: the title rides the box's top border,
# two blank cells of padding sit on each side of every interior row, the button row is above the
# footer, the key row sits inside its border as the last row, and the frame is still drawn outside
# the box on each side. A dialog that fills the frame fails, and so does one without the padding or
# the button row (docs/spec/testing.md, TEST-11; docs/spec/tui.md, TUI-16).
box_problem() {
  local reader=screen
  if [ "$1" = --before-exit ]; then reader=screen_before_exit; shift; fi
  local file="$dir/$1.ansi"
  # The frame width is the capture's own column count (the pty size), not the decoded row's
  # length: the text reader rstrips every line, so a top border with no frame glyph to its right
  # ends at the box's own right corner and a length test would call a narrow box full-width.
  local frame_cols="$cols"
  $reader "$file" 2>/dev/null | python3 -c '
import sys

cols = int(sys.argv[1])
TITLES = (" Help ", " Before you confirm ", " Apply changes? ", " Quit? ", " Result ")
rows = sys.stdin.read().split("\n")
problem = "the dialog capture shows no dialog box"
for index, row in enumerate(rows):
    title = next((t for t in TITLES if t in row), None)
    if title is None:
        continue
    at = row.find(title)
    left = row.rfind("\u250c", 0, at)
    right = row.find("\u2510", at)
    if left < 0 or right < 0:
        problem = "the title does not ride the top border of a box"
    elif left < 1 or right >= cols - 1:
        problem = "the dialog box fills the frame: no frame cell is left outside it"
    else:
        bottom = next(
            (below for below in range(index + 1, len(rows))
             if len(rows[below]) > right
             and rows[below][left:left + 1] == "\u2514" and rows[below][right:right + 1] == "\u2518"),
            None,
        )
        if bottom is None:
            problem = "the box has no bottom border"
        else:
            padding = ""
            for inside in range(index + 1, bottom):
                line = rows[inside]
                for column in (left + 1, left + 2, right - 2, right - 1):
                    if column >= len(line) or line[column] != " ":
                        padding = (
                            "the box does not pad two blank cells on each side: row %d, column %d"
                            % (inside, column)
                        )
                        break
                if padding:
                    break
            if padding:
                problem = padding
            elif len(rows) <= bottom or bottom - 2 <= index:
                problem = "the box carries no button row above its footer"
            elif not rows[bottom - 2][left + 1:right].strip():
                problem = "the box carries no button row above its footer"
            elif "[" not in rows[bottom - 2][left + 1:right] or "]" not in rows[bottom - 2][left + 1:right]:
                problem = "the button row carries no brackets"
            elif not rows[bottom - 1][left + 1:right].strip():
                problem = "the box carries no key row inside its border"
            else:
                problem = ""
    break
print(problem, end="")
' "$frame_cols"
}

{
  echo "revision: $revision"
  echo "branch: $branch"
  echo "tree: $tree"
  echo "binary: apt-scout $(docker run --rm --network none --platform "$platform" \
    -v "$PWD/$binary":/apt-scout:ro --entrypoint /apt-scout "$image" --version)"
  echo "build: RUSTFLAGS='$demo_cfg' cargo build --release --locked --target $target"
  echo "run: docker run --rm -i --network none -e TERM=xterm-256color -e COLORTERM=truecolor -e LANG=C.UTF-8"
  echo "run: /apt-scout --tui --top 8 --any   (the monochrome case adds --no-color)"
  echo "image: $image"
  echo "network: none"
  echo "env: TERM=xterm-256color COLORTERM=truecolor LANG=C.UTF-8 NO_COLOR unset"
  echo "text: beside every <name>.ansi is <name>.txt, the last screen it drew, reconstructed by position"
  echo "mounts: the fixture read-only at /etc/apt (the root case: read-only at /fixture, copied into its own /etc/apt); the binary read-only at /apt-scout; no host directory writable"
  echo "scene: authored in src/demo.rs and tests/fixtures/tui/launchpad.html, not saved from a run"
  echo "scene: not reached: geolocation (no address, so no AS lookup), locale (English only, D79)"
  echo "captures:"
} > "$manifest"

while IFS='|' read -r name rows cols run_uid extra keys want_text; do
  [ -n "$name" ] || continue
  capture "$name" "$rows" "$cols" "$run_uid" "$extra" "$keys" "$want_text"
  why=$cap_why
  if [ -z "$why" ]; then
    case $name in
      wide)
        why=$(missing wide "mirror.lt.example" "Recommended" "02 / INSPECTOR" \
          "Signature      ✓ verified" "Launchpad / noble-updates" "DEMO / READ ONLY" \
          "LAUNCHPAD / 10 HOSTS" "PRIMARY  https://" "日本" "mirror-with-a-lo") ;;
      medium)
        why=$(missing medium "rejected" "Reason" "not checkable") ;;
      compact)
        why=$(missing compact "MB/s" "BEHIND" "VERIFIED") ;;
      undersized)
        why=$(missing undersized "the plan needs" -- "Apply changes?") ;;
      monochrome)
        why=$(missing monochrome "mirror.lt.example" "Recommended")
        [ -n "$why" ] || why=$(colour_problem monochrome) ;;
      nonroot-confirm)
        why=$(missing nonroot-confirm "Before you confirm" "Apply changes?" "Enter print sudo line" \
          "sudo apt-scout --any" "@@EXIT 3" -- "refresh:")
        [ -n "$why" ] || why=$(box_problem nonroot-confirm) ;;
      root-write)
        why=$(missing root-write "Before you confirm" "Apply changes?" "Enter write" \
          "/usr/bin/apt-get update" "@@BACKUP" "files 1" "mirror.lt.example" \
          "undo: sudo apt-scout --restore" "@@EXIT 0")
        [ -n "$why" ] || why=$(box_problem root-write)
        [ -n "$why" ] || why=$(refresh_report_problem root-write) ;;
      confirm-root)
        why=$(missing confirm-root "Before you confirm" "Apply changes?" "Enter write")
        [ -n "$why" ] || why=$(screen_has --before-exit confirm-root "Apply changes?" \
          "▸ [ OK ]" "[ Cancel ]" "Enter write" "Esc back" "←→/Tab focus")
        [ -n "$why" ] || why=$(screen_missing --before-exit confirm-root \
          "Enter print sudo line" "Enter cancel")
        [ -n "$why" ] || why=$(box_problem --before-exit confirm-root) ;;
      confirm-compact)
        why=$(screen_has --before-exit confirm-compact "Apply changes?" "▸ [ OK ]" \
          "[ Cancel ]" "Enter print sudo line" "Esc back" "←→/Tab focus")
        [ -n "$why" ] || why=$(missing confirm-compact -- "Enter write" "Enter cancel")
        [ -n "$why" ] || why=$(box_problem --before-exit confirm-compact) ;;
      confirm-cancel)
        why=$(screen_has --before-exit confirm-cancel "Apply changes?" "▸ [ Cancel ]" \
          "  [ OK ]" "Enter cancel" "Esc back" "←→/Tab focus")
        [ -n "$why" ] || why=$(screen_missing --before-exit confirm-cancel "Enter write")
        [ -n "$why" ] || why=$(box_problem --before-exit confirm-cancel) ;;
      help-compact)
        why=$(screen_has --before-exit help-compact "Help" "▸ [ Close ]" \
          "Enter close" "Esc/? close" "Ctrl-C quit")
        [ -n "$why" ] || why=$(screen_missing --before-exit help-compact "[ OK ]" "[ Cancel ]")
        [ -n "$why" ] || why=$(box_problem --before-exit help-compact) ;;
      monochrome-confirm)
        why=$(screen_has --before-exit monochrome-confirm "Apply changes?" "▸ [ OK ]" \
          "[ Cancel ]" "Enter print sudo line")
        [ -n "$why" ] || why=$(missing monochrome-confirm -- "Enter write")
        [ -n "$why" ] || why=$(colour_problem monochrome-confirm)
        [ -n "$why" ] || why=$(box_problem --before-exit monochrome-confirm) ;;
      root-result-compact)
        why=$(screen_has --before-exit root-result-compact "Result" "▸ [ Close ]" \
          "Enter close" "Esc/q quit")
        [ -n "$why" ] || why=$(screen_missing --before-exit root-result-compact "refresh:")
        [ -n "$why" ] || why=$(box_problem --before-exit root-result-compact)
        [ -n "$why" ] || why=$(missing root-result-compact "/usr/bin/apt-get update" "@@EXIT 0")
        [ -n "$why" ] || why=$(refresh_report_problem root-result-compact) ;;
    esac
  fi
  if [ -z "$why" ]; then
    why=$(banner_problem "$name")
  fi
  if [ -z "$why" ]; then
    pass "$name ($cols x $rows, uid $run_uid, exit $cap_code, restored)"
  else
    fail "$name: $why"
  fi
done <<< "$cases"

# `docker run --rm` removes the container it ran; a killed client does not, so the run says which
# containers with its own name are still there instead of assuming none are.
left=$(docker ps -aq --filter "name=$prefix" | tr '\n' ' ')
if [ -z "$left" ]; then
  pass "no container was left behind"
else
  fail "containers still running: $left"
  docker rm -f $left >/dev/null 2>&1 || true
fi

# The counters hold every check this run made, and the marker and the reader's self-test are checks
# rather than captures, so the two counts are reported apart instead of calling everything a capture.
captures=$(grep -c '^capture ' "$manifest" 2>/dev/null || true)
echo "TUI-DEMO $((passed + failed)) checks, $passed PASS, $failed FAIL, ${captures:-0} captures in $dir"
echo "A capture is a picture to inspect, not visual acceptance: the acceptance is the user's."
exit $status
