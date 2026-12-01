#!/usr/bin/env python3
"""Triage check for the delivery loop: every open issue must be named in ROADMAP.md.

AGENTS.md says an open issue is triaged before new roadmap work: it becomes a roadmap item
with its own id and a link, or it is closed with the reason it is not work. Prose cannot check
that, so this script does. It prints each open issue and whether the ledger mentions it, and
exits non-zero while one is unaccounted for.

Usage:
    python3 scripts/issue-triage.py                    # ask gh
    python3 scripts/issue-triage.py --from issues.json # a saved `gh issue list --json ...` dump
    python3 scripts/issue-triage.py --roadmap other.md   # a ledger other than ROADMAP.md

Exit: 0 every open issue is triaged, 1 one is not, 2 the check could not run.
"""

import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
ROADMAP = ROOT / "ROADMAP.md"

# The largest list gh is asked for. Asking for a page and then trusting a full page is how a check
# silently stops looking, so a list of this size is reported as a check that could not run.
LIMIT = 100


def open_issues(argv):
    """The open issues, from gh or from a saved dump. Raises SystemExit(2) when neither works."""
    if "--from" in argv:
        path = Path(value_of(argv, "--from"))
        try:
            return json.loads(path.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError) as error:
            print(f"issue-triage: cannot read {path}: {error}", file=sys.stderr)
            raise SystemExit(2)
    try:
        done = subprocess.run(
            ["gh", "issue", "list", "--state", "open", "--limit", str(LIMIT), "--json", "number,title"],
            capture_output=True,
            text=True,
            check=True,
        )
    except (OSError, subprocess.CalledProcessError) as error:
        print(f"issue-triage: gh issue list failed ({error}); a check that cannot run is a failure", file=sys.stderr)
        raise SystemExit(2)
    try:
        return json.loads(done.stdout)
    except json.JSONDecodeError as error:
        print(f"issue-triage: gh printed no JSON ({error}); a check that cannot run is a failure", file=sys.stderr)
        raise SystemExit(2)


def value_of(argv, flag):
    """The value after `flag`, or a clean exit 2: an option without a value is a check that cannot run."""
    at = argv.index(flag)
    if at + 1 >= len(argv):
        print(f"issue-triage: {flag} needs a value", file=sys.stderr)
        raise SystemExit(2)
    return argv[at + 1]


def main(argv):
    ledger_path = ROADMAP
    if "--roadmap" in argv:
        ledger_path = Path(value_of(argv, "--roadmap"))
    if not ledger_path.is_file():
        print(f"issue-triage: no ROADMAP.md at {ledger_path}", file=sys.stderr)
        return 2
    ledger = ledger_path.read_text(encoding="utf-8")
    issues = open_issues(argv)
    if not isinstance(issues, list):
        print("issue-triage: the issue list is not a list; a check that cannot run is a failure", file=sys.stderr)
        return 2
    if len(issues) >= LIMIT:
        print(
            f"issue-triage: {LIMIT} issues came back, so the list may be capped; raise LIMIT before trusting it",
            file=sys.stderr,
        )
        return 2
    if not issues:
        print("issue-triage: no open issues")
        return 0
    untriaged = []
    for issue in sorted(issues, key=lambda i: i["number"]):
        number = issue["number"]
        title = issue.get("title", "")
        if re.search(rf"issues/{number}\)", ledger):
            print(f"TRIAGED   #{number}  {title}")
        else:
            print(f"UNTRIAGED #{number}  {title}")
            untriaged.append(number)
    print(f"issues {len(issues)}  untriaged {len(untriaged)}")
    if untriaged:
        print(
            "an open issue is triaged before new roadmap work: give it a ROADMAP id and a link,",
            "or close it with the reason it is not work (AGENTS.md, before starting a task)",
            file=sys.stderr,
        )
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))