#!/usr/bin/env bash
# NFR-1 as an executable check (docs/spec/non-functional.md): the TLS provider is aws-lc-rs, whose
# aws-lc-sys builds C through cmake, and that is the one accepted C build surface. The requirement
# is an allowlist, not a prohibition: aws-lc-sys is the only crate carrying a C build step and
# cmake is reachable only through it, so a new cc or cmake user, a provider swap, or a returned
# OpenSSL link each fail here.
#
# The graph is read with --locked, so the check describes the committed Cargo.lock rather than
# whatever a fresh resolve would pick, and with --color never, because the parse below keys on the
# tree glyphs and a caller's CARGO_TERM_COLOR=always would wrap them in escape sequences and make
# every depend list read as empty -- a check that cannot see the tree must not print PASS. Nothing
# is built, nothing is written, no network is used beyond cargo's own index, and the script sets no
# other environment of its own: the caller's CARGO_TARGET_DIR, toolchain selection and PATH -- a
# stubbed `cargo` earlier on PATH included -- are inherited on purpose.
#
# Usage: bash scripts/check-c-surface.sh [-h|--help]
set -euo pipefail

usage() {
  cat <<'EOF'
Usage: bash scripts/check-c-surface.sh

Checks the locked dependency graph against NFR-1 and prints one PASS/FAIL line per check,
each FAIL followed by a one-line fix. Exits non-zero while anything failed.
No arguments; -h|--help prints this text.
EOF
}

while [ $# -gt 0 ]; do
  case $1 in
    -h | --help)
      usage
      exit 0
      ;;
    *)
      printf 'check-c-surface: unexpected argument: %s\n' "$1" >&2
      usage >&2
      exit 2
      ;;
  esac
done

script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)
root=$(cd -- "$script_dir/.." && pwd -P)
# cargo reads its manifest relative to the working directory; the tree being judged is this
# checkout's, whatever directory the caller stood in.
cd -- "$root"

failures=0
pass() { printf 'PASS  %s\n' "$1"; }
fail() { printf 'FAIL  %s\n' "$1"; printf '      fix: %s\n' "$2"; failures=$((failures + 1)); }

# The crates allowed to depend on cc: `cmake` is a Rust crate that drives a C compiler, and
# `aws-lc-sys` uses cc directly. Anything else here is a C build surface NFR-1 does not accept.
c_surface="cmake aws-lc-sys"

# Crates that depend directly on the package at the root of `cargo tree -i`, one name per line, in
# the order cargo reports them and not deduplicated: check 2 pipes this through `sort -u`, because
# a lock carrying two versions of one crate is still one dependency, and the other checks read the
# lines one at a time.
#
# The inverse-tree format is the fragile part, so the parse is narrow on purpose. `cargo tree -i`
# prints the queried package alone on the first line, then every crate that depends on it, one
# indent level per edge away from it, each level carrying the tree glyphs as its prefix. The
# dependents proper -- the only level this script reads -- are the lines prefixed `├── ` or `└── `
# at column 0; a deeper line is indented by one more group of four columns (four spaces, or
# `│   ` under a sibling) and repeats a crate the level above it already reported, so counting it
# again would only widen the allowlist. Two things in that output are not crates and are dropped
# by construction rather than by a special case: a `[build-dependencies]` pseudo-node, which cargo
# prints where the edge below it is of that kind -- in the cc tree the crate that depends on cc that
# way is aws-lc-sys, and in the cmake tree it is aws-lc-sys again -- and it never carries the glyphs,
# so it is skipped like any other non-depend line. A trailing `(*)` after a version, which cargo
# prints for a subtree it has already printed, sits after the crate name, so the first field of a
# column-0 line is the crate name with or without it.
#
# index() and length() are used instead of a regex character class because the glyphs are
# multibyte: a class over them is a locale-dependent trap in a C locale, while a literal prefix
# search is exact in every locale and length() stays consistent with substr() for the same input.
direct_dependents() {
  awk '
    BEGIN { n = split("├── |└── ", glyph, "|") }
    NR == 1 { next }
    {
      for (i = 1; i <= n; i++) {
        if (index($0, glyph[i]) == 1) {
          name = substr($0, length(glyph[i]) + 1)
          sub(/[[:space:]].*/, "", name)
          print name
          next
        }
      }
    }
  '
}

# Name list on one line for a message; "none" when the tree had no dependents at all.
oneline() {
  local joined
  if [ -z "$1" ]; then
    printf 'none'
    return 0
  fi
  joined=$(printf '%s' "$1" | tr '\n' ' ')
  printf '%s' "${joined% }"
}

# First line of captured output, so a FAIL stays one line of intent plus one line of fix.
first_line() { printf '%s\n' "$1" | sed -n '1p'; }

# stdout of the last `cargo tree -i` that succeeded.
tree=

# Run `cargo tree -i "$1" --locked --color never` from the repository root, keeping its output in
# `tree`. Returns cargo's status: a resolution failure is a FAIL with the reason, never an empty tree.
run_tree() {
  if tree=$(cargo tree -i "$1" --locked --color never 2>&1); then
    return 0
  fi
  return 1
}

# --- 1. cc is reached only by the accepted surface ---------------------------------------

if run_tree cc; then
  deps=$(printf '%s\n' "$tree" | direct_dependents)
  unexpected=
  while IFS= read -r name; do
    [ -n "$name" ] || continue
    case " $c_surface " in
      *" $name "*) ;;
      *) unexpected="$unexpected $name" ;;
    esac
  done < <(printf '%s\n' "$deps")
  if [ -z "$unexpected" ]; then
    pass "[1] only $c_surface depend on cc (dependents: $(oneline "$deps"))"
  else
    fail "[1] a crate outside $c_surface depends on cc:$unexpected (dependents: $(oneline "$deps"))" \
      "drop the crate that brings it in: each cc user is another C build surface, which NFR-1 and ADR-0015 refuse"
  fi
else
  fail "[1] 'cargo tree -i cc --locked' failed: $(first_line "${tree:-no output}")" \
    "fix what cargo tree reports at the repository root; without the graph cc's users cannot be judged"
fi

# --- 2. cmake is reachable only through aws-lc-sys --------------------------------------

if run_tree cmake; then
  # sort -u makes this a set: a lock carrying two aws-lc-sys versions for a moment is the same
  # dependency, not a second C build surface.
  deps=$(printf '%s\n' "$tree" | direct_dependents | sort -u)
  if [ "$deps" = "aws-lc-sys" ]; then
    pass "[2] cmake is reachable only through aws-lc-sys (dependents: aws-lc-sys)"
  else
    fail "[2] cmake dependents are '$(oneline "$deps")', which is not exactly 'aws-lc-sys'" \
      "remove the other cmake user: a second user is a second C build surface, and cmake may stay reachable only through aws-lc-sys"
  fi
else
  fail "[2] 'cargo tree -i cmake --locked' failed: $(first_line "${tree:-no output}")" \
    "fix what cargo tree reports at the repository root; without the graph cmake's users cannot be judged"
fi

# --- 3. the provider is aws-lc-rs, so aws-lc-sys is in the graph ------------------------

# Checks 1 and 2 are statements about who may depend on a crate; both hold trivially for a tree
# with no C build step at all. This check is what makes the TLS provider requirement executable:
# aws-lc-sys has to be there, depended on by something, or the allowlist above proves nothing.
if run_tree aws-lc-sys; then
  deps=$(printf '%s\n' "$tree" | direct_dependents)
  if [ -n "$deps" ]; then
    pass "[3] the TLS provider aws-lc-rs is in the graph through aws-lc-sys (dependents: $(oneline "$deps"))"
  else
    fail "[3] nothing depends on aws-lc-sys, so the TLS provider is not aws-lc-rs" \
      "keep aws-lc-rs as the rustls provider in Cargo.toml; a tree without aws-lc-sys makes checks 1 and 2 vacuous"
  fi
else
  fail "[3] 'cargo tree -i aws-lc-sys --locked' failed: $(first_line "${tree:-no output}")" \
    "restore aws-lc-rs as the rustls provider; NFR-1 requires it and a missing crate proves it was swapped"
fi

# --- 4. OpenSSL is not in the tree -----------------------------------------------------

# `cargo tree -i <absent crate> --locked` exits non-zero with cargo's "did not match any packages"
# on stderr. That exact outcome is the only accepted proof of absence: any other non-zero exit is
# a resolution error, and reading it as "not in the tree" would turn a broken graph into a pass.
check_absent() {
  local pkg=$1 label=$2 out
  if out=$(cargo tree -i "$pkg" --locked --color never 2>&1); then
    fail "$label $pkg is in the tree ('cargo tree -i $pkg --locked': $(first_line "$out"))" \
      "remove whatever pulls $pkg in; rustls with aws-lc-rs never links OpenSSL, and NFR-1 refuses it"
  elif grep -q 'did not match any packages' <<< "$out"; then
    pass "$label no crate depends on $pkg ('cargo tree -i $pkg --locked': did not match any packages)"
  else
    fail "$label 'cargo tree -i $pkg --locked' failed for another reason: $(first_line "$out")" \
      "fix the resolution error cargo reports; a failure that is not 'did not match any packages' is not proof that $pkg is absent"
  fi
}

check_absent openssl '[4a]'
check_absent openssl-sys '[4b]'

# --- Summary ----------------------------------------------------------------------------

if [ "$failures" -gt 0 ]; then
  printf '\ncheck-c-surface: %d check(s) failed. NFR-1 accepts aws-lc-sys as the only C build surface.\n' \
    "$failures"
  exit 1
fi
printf '\ncheck-c-surface: the TLS provider is the only C build surface, so NFR-1 holds.\n'
