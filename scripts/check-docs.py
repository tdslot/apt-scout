#!/usr/bin/env python3
"""Documentation checks that used to be run by hand before every docs pull request.

Seven checks. Each one exists because a defect reached review or a merge through a gap:

1. every row of the one table `SPEC.md` may hold, walked by position from the header to the blank
   line that ends it: it starts with a pipe, is five pipes wide (four cells: id, file, requirement,
   state), every cell is one space of padding per side, the id and file cells are code spans, the
   Requirement cell is not empty, and it occurs in its chapter with whitespace collapsed on both
   sides. A row above the header or below the blank line, a second header, a header without its
   --- separator, or an empty table is a failure; fenced blocks are skipped;
2. no line in `SPEC.md`, `docs/spec/` or `docs/decisions/` is longer than 120 characters or 120
   bytes, outside tables and fenced blocks, with a line that is one code span exempt because a
   quoted message cannot be wrapped;
3. parentheses balance in every changed Markdown file, outside fenced blocks;
4. every relative link resolves from the directory of the file that contains it, outside fenced
   blocks, with percent-encoding decoded;
5. `docs/history/` only grows at its end: against the merge base, the text a file had must still
   be a prefix of it now, so a bullet inserted into a frozen entry fails as surely as a
   deletion, and a file the branch adds is allowed.
6. the `D83` row of `ROADMAP.md`, in whatever state its box is, states how many
   requirements cite a record and lists them. The number and the list are compared with
   what the chapters hold: a requirement opens as a bullet of any kind, indented or not, or
   as a table row, an id outside the requirement prefixes (`ADR-0011`, say) is not a
   requirement, and the last requirement of a chapter counts too. A marker line that names
   a requirement id but opens none is reported rather than skipped, and a row that is gone
   is a failure, because that count went stale twice before this check existed.
7. a table row is one line: a line that starts with a pipe ends with one, and a line that ends with
   a pipe without starting with one is a row split at a cell boundary. Both break the table for
   every renderer that follows GFM, and no other check here can see either;

Usage: python3 scripts/check-docs.py [BASE]

A BASE revision (for example origin/develop) is what the parenthesis and history checks compare
against; without one they are skipped and the script says so. A check that cannot run is a
failure, not a pass: a base with no merge base (a shallow clone) fails rather than reporting
nothing.
"""

import os
import re
import subprocess
import sys
from urllib.parse import unquote

NL = chr(10)
BT = chr(96)
FENCE = BT * 3


class CheckError(Exception):
    """A check that cannot run is a failure, not a pass."""


def read(path):
    with open(path, encoding='utf-8') as handle:
        return handle.read()


def git(*args):
    result = subprocess.run(['git', *args], capture_output=True, text=True)
    if result.returncode != 0:
        raise CheckError('git ' + ' '.join(args) + ' failed: ' + result.stderr.strip())
    return result.stdout


def prose_lines(path):
    """The lines of a Markdown file that are not inside a fenced block."""
    fenced = False
    kept = []
    for line in read(path).split(NL):
        if line.strip().startswith(FENCE):
            fenced = not fenced
            continue
        if not fenced:
            kept.append(line)
    return kept


def markdown_files():
    return [line for line in git('ls-files', '*.md').split(NL) if line.strip()]


def spec_rows():
    """The one table SPEC.md is allowed to hold: its rows, their shape, and what they state.

    SPEC.md holds exactly one table, and the walk covers the whole file: a row above the header or
    below the blank line that ends the table is a failure, and a fenced block is skipped the way the
    other checks skip it.
    """
    lines = read('SPEC.md').split(NL)
    fenced = set()
    inside = False
    for number, line in enumerate(lines):
        if line.strip().startswith(FENCE):
            inside = not inside
            fenced.add(number)
            continue
        if inside:
            fenced.add(number)
    headers = [i for i, line in enumerate(lines) if line.startswith('| ID |') and i not in fenced]
    if len(headers) != 1:
        return 0, ['SPEC.md must hold exactly one | ID | header outside a fenced block, found ' + str(len(headers))]
    header = headers[0]
    if header + 1 >= len(lines) or not re.match(r'^\|\s*-{3}', lines[header + 1]):
        return 0, ['the | ID | header is not followed by a --- separator row']
    failures = []
    rows = 0
    body = header + 2
    table = set(range(header, body))
    while body < len(lines) and lines[body].strip():
        table.add(body)
        line = lines[body]
        body += 1
        if not line.startswith('|'):
            failures.append('table row does not start with a pipe: ' + line[:70])
            continue
        if line.rstrip().count('|') != 5:
            failures.append('table row does not have five pipes (four cells): ' + line[:70])
            continue
        parts = line.rstrip().split('|')
        cells = parts[1:5]
        padded = [c for c in cells if c != ' ' + ' '.join(c.split()) + ' ']
        if padded:
            failures.append('row cell is not one space of padding per side: ' + padded[0][:40])
            continue
        if not all(c.strip().startswith(BT) and c.strip().endswith(BT) for c in cells[:2]):
            failures.append('row id or file cell is not a code span: ' + line[:70])
            continue
        path = cells[1].strip().strip(BT)
        cell = cells[2].strip()
        if not cell:
            failures.append('row states no requirement: ' + line[:70])
            continue
        if not os.path.exists(path):
            failures.append('SPEC.md names a chapter that does not exist: ' + path)
            continue
        rows += 1
        if cell not in ' '.join(read(path).split()):
            failures.append('row not in its chapter: ' + path + ': ' + cell[:70])
    if not rows:
        failures.append('the SPEC.md table holds no rows')
    for number, line in enumerate(lines):
        if number in table or number in fenced:
            continue
        if re.match(r'^\s*\|', line):
            failures.append('table row outside the table: SPEC.md:' + str(number + 1))
    return rows, failures


def tables(files):
    """A table row is one line that starts and ends with a pipe.

    A row wrapped across lines ends the table for every renderer that follows GFM and leaves the
    remaining rows as prose, which no other check here can see.
    """
    failures = []
    for path in files:
        if not os.path.exists(path):
            continue
        fenced = False
        for number, line in enumerate(read(path).split(NL), 1):
            if line.strip().startswith(BT * 3):
                fenced = not fenced
                continue
            if fenced:
                continue
            if line.startswith('|') and not line.rstrip().endswith('|'):
                failures.append(path + ':' + str(number) + ' is a table row that does not end with a pipe')
            elif line.rstrip().endswith('|') and not line.startswith('|'):
                failures.append(path + ':' + str(number) + ' ends with a pipe but does not start with one')
                failures.append(path + ':' + str(number) + ' is a table row that does not end with a pipe')
    return failures

def width(files):
    """No prose line over 120 characters or bytes; tables, fences and quoted messages exempt."""
    failures = []
    single_span = re.compile(r'^\s*' + BT + r'[^' + BT + r']*' + BT + r'\s*$')
    for path in files:
        if not os.path.exists(path):
            failures.append(path + ' is tracked but missing')
            continue
        fenced = False
        for number, line in enumerate(read(path).split(NL), 1):
            stripped = line.strip()
            if stripped.startswith(FENCE):
                fenced = not fenced
                continue
            if fenced or stripped.startswith('|') or single_span.match(stripped):
                continue
            if len(stripped) > 120 or len(stripped.encode()) > 120:
                failures.append(path + ':' + str(number) + ' is ' + str(len(stripped.encode())) + ' bytes')
    return failures


def balance(files):
    """Parentheses balance, so a rewritten list cannot lose half a clause."""
    failures = []
    for path in files:
        if not os.path.exists(path):
            failures.append(path + ' is tracked but missing')
            continue
        net = 0
        for line in prose_lines(path):
            net += line.count('(') - line.count(')')
        if net:
            failures.append(path + ' does not balance: ' + str(net) + ' unmatched parenthesis')
    return failures


def links(files):
    """Relative links resolve from the directory of the file that contains them."""
    failures = []
    for path in files:
        if not os.path.exists(path):
            failures.append(path + ' is tracked but missing')
            continue
        for match in re.finditer(r'\]\(([^)]+)\)', NL.join(prose_lines(path))):
            # A Markdown link may carry a title: [text](path "title").
            raw_target = match.group(1).split(' "')[0]
            target = unquote(raw_target)
            if target.startswith(('http', '#', 'mailto')):
                continue
            resolved = os.path.normpath(os.path.join(os.path.dirname(path), target.split('#')[0]))
            if not os.path.exists(resolved):
                failures.append(path + ' links to nothing: ' + target)
    return failures


def changed(base):
    """Files this branch touches, committed or staged: an untracked file is invisible to git diff.

    A path this diff deletes is dropped: it has no text for the checks that follow, and keeping it
    would make an ordinary deletion fail as "tracked but missing", which is the state that guard
    exists to catch. A landed task's brief is therefore deleted, as D85 asks, without failing a gate.
    """
    names = set()
    for revision in (base + '...HEAD', base):
        for line in git('diff', '--name-only', revision).split(NL):
            if line.strip() and os.path.exists(line.strip()):
                names.add(line.strip())
    return sorted(names)


def append_only(merge_base):
    """docs/history/ only grows at its end, and nowhere else.

    The comparison is against the merge base, so a develop that moved under the branch cannot make an
    innocent pull request fail, and a file the branch adds is allowed: a new history entry is an
    append. A file counted by lines would let a bullet be inserted into a frozen entry, which is the
    defect this rule exists for, so the test is a prefix test on the text.
    """
    failures = []
    touched = set()
    for revision in (merge_base, 'HEAD'):
        for line in git('diff', '--name-only', revision, '--', 'docs/history/').split(NL):
            if line.strip():
                touched.add(line.strip())
    for path in sorted(touched):
        if not os.path.exists(path):
            failures.append(path + ' is history and was deleted')
            continue
        known = subprocess.run(['git', 'cat-file', '-e', merge_base + ':' + path], capture_output=True)
        if known.returncode != 0:
            continue  # a file the branch adds is an append by definition
        base_text = git('show', merge_base + ':' + path)
        if not read(path).startswith(base_text):
            failures.append(path + ' is history and an edit was written above its end')
    return failures


IDS = r'(?:CLI|OUT|PIPE|APPLY|RESTORE|ERR|LOC|TEST|NFR|PLAT|TUI)-[0-9]+'


def d83_row():
    """The roadmap row that counts its own citations, so the count cannot go stale.

    A number in prose is a promise to recompute it in every pull request that changes what it
    counts. This one went stale twice, so the row and the chapters are compared here.

    A requirement opens as a - * or + bullet, a numbered item closed with a dot or a bracket, indented or not, or as a table row. A citation is
    ADR-#### or decision ####, four digits. A line that names a requirement id but opens no
    requirement — a checkbox entry, a note, a bulleted or emphasised id — is reported rather than skipped,
    so is a citation on a line that names a requirement id. A line with no id belongs to the
    requirement above it, so a citation there counts for that requirement; before the first
    requirement of a chapter, a citation belongs to nobody. A shape this check cannot read
    must be loud, not invisible.
    """
    lines = read('ROADMAP.md').split(NL)
    # The box state is not the check's business: a finished D83 keeps its row and its sentence.
    start = next((i for i, line in enumerate(lines) if re.match(r'- \[[ xX]\] \*\*D83\b', line)), None)
    if start is None:
        return ['ROADMAP.md has no D83 row, so its citation count cannot be checked']
    end = next((x for x in range(start + 1, len(lines))
                if lines[x].strip().startswith('Acceptance:') or lines[x].startswith('- [')), len(lines))
    # Whitespace collapsed on both sides, so a rewrap of the sentence is not a failure.
    row = ' '.join(' '.join(lines[start:end]).split())
    claimed = re.search(r'cited back from ([a-z-]+) requirements', row)
    if not claimed:
        return ['the D83 row no longer states a citation count']
    words = {'seventeen': 17, 'eighteen': 18, 'nineteen': 19, 'twenty': 20, 'twenty-one': 21,
             'twenty-two': 22, 'twenty-three': 23, 'twenty-four': 24, 'twenty-five': 25,
             'twenty-six': 26, 'twenty-seven': 27, 'twenty-eight': 28, 'twenty-nine': 29,
             'thirty': 30, 'thirty-one': 31, 'thirty-two': 32, 'thirty-three': 33,
             'thirty-four': 34, 'thirty-five': 35, 'thirty-six': 36, 'thirty-seven': 37,
             'thirty-eight': 38, 'thirty-nine': 39, 'forty': 40}
    number = words.get(claimed.group(1))
    if number is None:
        return ['the D83 row counts with a word this check does not know: ' + claimed.group(1)]
    listed = set(re.findall(BT + '(' + IDS + ')' + BT, row))
    found = set()
    unread = set()
    stray = []
    opener = re.compile(r'^\s*(?:[0-9]+[.)]|[-*+])\s+' + BT + '(' + IDS + ')' + BT
                        + r'|^\|\s*' + BT + '(' + IDS + ')' + BT)
    looks_like = re.compile(r'^\s*(?:[0-9]+[.)]|[>#*+-])\s*(?:\[[ xX]\]\s*)?(?:\*\*|__)?' + BT + '(' + IDS + ')' + BT)
    any_id = re.compile(BT + '(' + IDS + ')' + BT)
    cites = re.compile(r'ADR-[0-9]{4}(?![0-9])|decision [0-9]{4}(?![0-9])')
    for path in markdown_files():
        if not path.startswith('docs/spec/') or path.endswith('AGENTS.md'):
            continue
        current, body, fenced = None, [], False
        for line in read(path).split(NL):
            if line.strip().startswith(BT * 3):
                fenced = not fenced
                continue
            if fenced:
                continue
            opening = opener.match(line)
            if opening:
                if current and cites.search(' '.join(body)):
                    found.add(current)
                current, body = (opening.group(1) or opening.group(2)), [line]
                continue
            if current is not None:
                body.append(line)
            maybe = looks_like.match(line)
            if maybe and not opening:
                unread.add(maybe.group(1))
            elif not opening and cites.search(line) and any_id.search(line):
                stray.append(path + ': ' + line.strip()[:60])
        if current and cites.search(' '.join(body)):
            found.add(current)
    failures = []
    if unread:
        failures.append('requirement lines in a shape this check cannot read: ' + ', '.join(sorted(unread)))
    if stray:
        failures.append('a citation sits on a line that opens no requirement: ' + '; '.join(stray[:3]))
    if len(found) != number:
        failures.append('the D83 row counts ' + str(number) + ' citations, the chapters hold ' + str(len(found)))
    missing = sorted(found - listed)
    extra = sorted(listed - found)
    if missing:
        failures.append('the D83 row omits: ' + ', '.join(missing))
    if extra:
        failures.append('the D83 row lists ids with no citation: ' + ', '.join(extra))
    return failures


def run(base):
    files = markdown_files()
    scope = ['SPEC.md']
    scope += sorted(p for p in files if p.startswith('docs/spec/'))
    scope += sorted(p for p in files if p.startswith('docs/decisions/'))

    rows, failures = spec_rows()
    print('spec rows', rows)
    failures += d83_row()
    failures += width(scope)
    failures += tables(scope)
    failures += links(files)
    if base:
        merge_base = ''
        try:
            merge_base = git('merge-base', base, 'HEAD').strip()
        except CheckError:
            pass
        if not merge_base:
            failures.append('no merge base with ' + base + ', so the parenthesis and history checks'
                            ' cannot run; a shallow clone needs git fetch --unshallow')
        else:
            touched = changed(merge_base)
            failures += balance([p for p in touched if p.endswith('.md')])
            failures += append_only(merge_base)
            print('base', base, 'files', len(touched))
    else:
        print('no base revision given: parenthesis balance and append-only are skipped')
    for failure in failures:
        print('FAIL ' + failure)
    print('failures', len(failures))
    return 1 if failures else 0


def main():
    base = sys.argv[1] if len(sys.argv) > 1 else ''
    try:
        return run(base)
    except CheckError as error:
        print('FAIL ' + str(error))
        print('failures 1')
        return 1


if __name__ == '__main__':
    sys.exit(main())
