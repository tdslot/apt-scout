#!/usr/bin/env bash
# See the TUI in a real terminal without touching this machine's apt files.
#
# The binary always reads /etc/apt, so the only honest way to show it fixture data is a container
# whose /etc/apt is a fixture. The container gets a TTY, runs as uid 1000 (so the write path is
# refused and the run ends by printing the sudo apt-scout line), and its apt directory is mounted
# read-only: nothing here can reach the host.
#
#   bash scripts/tui-demo.sh                  build once, then look
#   bash scripts/tui-demo.sh --check          print what it would run, and why, then exit
#   bash scripts/tui-demo.sh --image ubuntu:22.04
set -euo pipefail

image=ubuntu:24.04
fixture=tests/fixtures/tui/apt
check_only=no
smoke=no
while [ "$#" -gt 0 ]; do
  case $1 in
    --check) check_only=yes ;;
    --smoke) smoke=yes ;;
    --image) shift; image=$1 ;;
    --fixture) shift; fixture=$1 ;;
    -h|--help) sed -n "2,11p" "$0"; exit 0 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
  shift
done

target=x86_64-unknown-linux-musl
platform=linux/amd64
builder=ghcr.io/cross-rs/$target:main
binary=target/tui-demo/apt-scout

[ -n "$image" ] && [ -n "$fixture" ] || { echo "a flag was given without a value" >&2; exit 2; }
[ -f "$fixture/sources.list" ] || {
  echo "no $fixture/sources.list: the demo needs a fixture apt directory" >&2; exit 2; }

if [ "$check_only" = yes ]; then
  cat <<EOF
This script would, in order:
  1. build $binary with $builder (linux/amd64, static musl)
  2. docker run --rm -it --platform $platform \
       -v "$PWD/$fixture":/etc/apt:ro -v "$PWD/$binary":/apt-scout:ro -u 1000:1000 \
       --entrypoint /apt-scout "$image" --tui --top 8
Reads: the fixture sources.list, and read-only /etc/apt inside the container.
Writes: nothing. uid 1000 cannot write, so the run ends by printing the sudo line.
Visual checklist:
  [ ] the table names each mirror with rank, country, latency, throughput and lag
  [ ] Space checks a row and the Detail panel follows the cursor
  [ ] Enter shows the plan, and its warning step when a mirror earns one
  [ ] y on that dialog prints the sudo line; Enter there does nothing
  [ ] q and Esc both leave the terminal as it was
EOF
  exit 0
fi

if [ "$smoke" = yes ]; then
  [ -x "$binary" ] || { echo "run the script once to build $binary" >&2; exit 2; }
  runner() {
    docker run --rm --platform "$platform" \
      -v "$PWD/$fixture":/etc/apt:ro -v "$PWD/$binary":/apt-scout:ro \
      -u 1000:1000 --entrypoint /apt-scout "$image" "$@"
  }
  version=$(runner --version)
  echo "PASS --version: $version"
  set +e
  out=$(runner --tui 2>&1)
  rc=$?
  set -e
  if [ "$rc" = 2 ] && printf "%s" "$out" | grep -q terminal; then
    echo "PASS --tui without a terminal exits 2 and names the terminal"
  else
    echo "FAIL --tui without a terminal: rc=$rc out=$out" >&2
    exit 1
  fi
  exit 0
fi
mkdir -p target/tui-demo
echo "building $binary ..."
# The build runs as the host user, not root: a root build leaves root-owned files in target/, and the
# one thing this script must not need is sudo to clean up after itself (review of #168).
docker run --rm --platform "$platform" -v "$PWD":/src -w /src \
  -u "$(id -u):$(id -g)" -e HOME=/tmp \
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

echo "opening the TUI: q or Esc leaves. Nothing is written."
docker run --rm -it --platform "$platform" \
  -v "$PWD/$fixture":/etc/apt:ro \
  -v "$PWD/$binary":/apt-scout:ro \
  -u 1000:1000 \
  --entrypoint /apt-scout "$image" --tui --top 8
