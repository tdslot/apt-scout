#!/usr/bin/env python3
"""Print what an ANSI capture shows, as text.

A capture is not a text file: the TUI draws a cell diff, so every glyph can be preceded by a cursor
position and the words of one line are not adjacent in the bytes. Reading the file as text therefore
answers the wrong question. This reconstructs the screen the terminal would have shown, which is what
an assertion about a capture means.

Usage: tui-capture-text.py CAPTURE [--rows N] [--cols N]
Exit status is 0 with the text on standard output; 2 when the file cannot be read.
"""
import re
import sys
import unicodedata

CSI = re.compile(r"\x1b\[([0-9;?]*)([A-Za-z])")
OTHER_ESC = re.compile(r"\x1b[()#][A-Za-z0-9]|\x1b[=>78]")
CONTROL = re.compile(r"[\x00-\x08\x0b-\x1f\x7f]")


def width(ch):
    return 2 if unicodedata.east_asian_width(ch) in ("W", "F") else 1


def render(data, rows, cols):
    grid = [[" "] * cols for _ in range(rows)]
    row = col = 0
    pos = 0
    while pos < len(data):
        match = CSI.match(data, pos)
        if match:
            args, cmd = match.group(1), match.group(2)
            if cmd in ("H", "f"):
                parts = (args.split(";") + ["1", "1"])[:2]
                row = max(0, int(parts[0] or 1) - 1)
                col = max(0, int(parts[1] or 1) - 1)
            elif cmd == "J":
                grid = [[" "] * cols for _ in range(rows)]
                row = col = 0
            elif cmd == "K":
                if 0 <= row < rows:
                    for x in range(min(col, cols), cols):
                        grid[row][x] = " "
            pos = match.end()
            continue
        skip = OTHER_ESC.match(data, pos)
        if skip:
            pos = skip.end()
            continue
        ch = data[pos]
        pos += 1
        if ch in "\r\n":
            if ch == "\r":
                col = 0
            else:
                row, col = row + 1, 0
            continue
        if CONTROL.match(ch):
            continue
        cell = width(ch)
        if 0 <= row < rows and 0 <= col < cols:
            grid[row][col] = ch
        col += cell
    return "\n".join("".join(line).rstrip() for line in grid)


def main(argv):
    if not argv or argv[0].startswith("-"):
        print(__doc__.strip(), file=sys.stderr)
        return 2
    path = argv[0]
    rows, cols = 200, 400
    rest = argv[1:]
    while rest:
        key = rest.pop(0)
        if key in ("--rows", "--cols") and rest:
            value = int(rest.pop(0))
            if key == "--rows":
                rows = value
            else:
                cols = value
    try:
        raw = open(path, "rb").read()
    except OSError as error:
        print(str(error), file=sys.stderr)
        return 2
    data = raw.decode("utf-8", "replace")
    # The harness writes its size as the first line; honour it unless the caller overrides it.
    first = data.split("\n", 1)[0].strip()
    if first.startswith("@@SIZE ") and "--rows" not in argv and "--cols" not in argv:
        parts = first.split()
        if len(parts) == 3:
            rows, cols = int(parts[1]), int(parts[2])
    text = render(data, rows, cols)
    lines = [line for line in text.split("\n")]
    while lines and not lines[-1].strip():
        lines.pop()
    print("\n".join(lines))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
