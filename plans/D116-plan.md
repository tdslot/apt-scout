# D116 plan — the TUI visual pass

Working plan for the coder; untracked. Base `ca299fb` on `feat/tui-d116`. The brief is
`docs/tasks/D116.md`; the requirements are `docs/spec/tui.md` (`TUI-1`, `TUI-3`, `TUI-12`, `TUI-14`,
`TUI-16`), `docs/spec/testing.md` (`TEST-11`), and `DESIGN.md`.

## Scope and exclusions

- Files to change: `src/tui.rs`, `scripts/tui-demo.sh` (checks only), `tests/fixtures/tui/table-80x24.txt`
  (regenerated), and `tests/fixtures/tui/launchpad.html` only if the human chooses the shorter heading
  (see Open questions). Do not change `src/escape.rs`, `src/main.rs` escaping or `ESCAPE_SITES` (47),
  `src/apply.rs`, `src/plan.rs`, `src/restore.rs`, `Cargo.toml`, `.github/**` or any protected path.
- The TUI keeps the same keys, the same driver seam, the same plan, the same write path. No `D106`
  alternatives, no new key, no `--refresh`.
- `control_free` keeps its `\xNN` output (`OUT-12`); the placeholder `␛` is a TUI display rule only.

## Anchors on base `ca299fb`

- `src/tui.rs:932-979` — `Token` enum, `Token::ALL`, `Token::values()` (exact/256/16).
- `src/tui.rs:1016-1075` — `Palette::paint`, `canvas`, `bold`, `good` (Mint), `warn`, `bad`, `accent`
  (Orange), `body`, `ice` (rename to `purple`), `quiet`, `dim`.
- `src/tui.rs:1101-1117` — `wordmark_lines` (`APT` Orange, `SCOUT` Mint -> Purple).
- `src/tui.rs:1139-1211` — `draw()` (draws only the dialog today; must draw the frame behind + box).
- `src/tui.rs:1283-1288` — `too_small_footer`.
- `src/tui.rs:1291-1337` — `wrapped`, `plan_rows`, `plan_fits`, `plan_opens` (width must be box inner).
- `src/tui.rs:1343-1390` — `draw_dialog`, `dialog_style` (Plan `+` line uses `good()`; move to `Body`).
- `src/tui.rs:1401-1495` — `draw_frame` (layout, `roomy`, collapse).
- `src/tui.rs:1523-1533` — `badge_style` (read-only fill `Ice` -> `Purple`).
- `src/tui.rs:1549-1613` — `identity_lines` (`SCOUT` Mint -> Purple).
- `src/tui.rs:1616-1636` — `section_line` (Orange, keep).
- `src/tui.rs:1638-1669` — `summary_line` (primary URL Mint -> Purple; `PRIMARY` quiet).
- `src/tui.rs:1695-1729` — `key_bar` (Mint background -> Orange background, Canvas foreground, plain under Mono).
- `src/tui.rs:456-560` — `table_rows`: recommended tone `good()` (keep), checked `[x]` `good().bold()`
  -> `Body.bold()`, cursor fill `CursorFill`, country/host cells.
- `src/tui.rs:839` — progress bar `good()` -> Purple (data bar).
- `src/tui.rs:1731-1820` — `draw_table`: `inspector_beside = area.width >= 120`; panel room and height;
  pass `inspector_beside` into `panel_title`/`panel_lines` as the compact flag.
- `src/tui.rs:1822-1837` — `counted_cut`; unchanged, still used below 80x24.
- `src/tui.rs:1839` — `INSPECTOR_WIDTH: u16 = 47` -> `49` (14 label + 1 gap + 32 URL + 2 border).
- `src/tui.rs:1843-1856` — `panel_title` (add pocket spans in compact form).
- `src/tui.rs:1857-1904` — `clip`, `clip_line` (add `visible` placeholder helper nearby).
- `src/tui.rs:1906-2050` — `panel_lines` (structured rows, rejected rows, pocket block, dividers).
- `src/main.rs:2516-2600` — `DetailFacts` / `detail_facts` (already escaped; leave unchanged).
- `src/main.rs:2615-2630`, `:3238` — `RunInfo` and TUI `Model` construction (already escaped; leave).
- `src/escape.rs:13-34` — `control_free` (unchanged).
- `tests/fixtures/tui/launchpad.html:34` — `Lit<ESC>[2Jhuania` control-character heading.
- `tests/fixtures/tui/table-80x24.txt` — pinned frame fixture.
- `scripts/tui-demo.sh:69-77` — seven capture cases; `:401-412` `colour_problem`, `:414-492`
  `banner_problem`, `:521-535` per-capture `missing` expectations.
- `scripts/tui-capture-text.py` — last-screen reconstruction; no rewrite needed except checks.

## Steps

1. Palette (`TUI-12`, `DESIGN.md` colour table).
   - Rename `Token::Ice` to `Token::Purple`; `values()`: `Orange` (`0xE9,0x54,0x20`, 166, Red), `Purple`
     (`0xC8,0x8A,0xF0`, 177, Magenta), `CursorFill` (`0x77,0x21,0x6F`, 89, Blue); leave the other
     seven values as they are. Update `Token::ALL`.
   - Rename `Palette::ice` to `purple`; audit every `Token::Mint`/`palette.good()` use:
     Mint stays only on the recommended row (`table_rows:472`, `panel_lines:2039`), the verified
     signature (`panel_lines:2020`) and the recommendation value; everything else moves:
     wordmark/identity `SCOUT` -> Purple, key bar -> Orange background + Canvas foreground, checked box
     -> `Body` bold, progress bar -> Purple, primary URL -> Purple, read-only badge -> Purple,
     active pocket -> Purple, dialog border/title -> Purple, plan `+` line -> `Body` (`-` stays Error).
   - Check the new 16-colour fallbacks remain distinct in `the_palette_has_all_four_paths_for_every_token`
     (`Color::Magenta` and `Color::Blue` exist in ratatui; the test requires all ten 16-colour fallbacks
     to differ).
2. Inspector (`TUI-1`, `TUI-3`, `DESIGN.md` frame).
   - `INSPECTOR_WIDTH = 49`. In `panel_lines`, build every row as
     `format!("{label:<14} ")` with the label in `Secondary` and the value in `Body` (or `Mint` for the
     recommendation and verified signature value, `Caution` for unverified). Keep `clip`/`clip_line`.
   - Rows in order: `URL`, `Country`, `IP`, `AS`, [divider], [pocket], `Date`, `Behind`, `Signature`,
     [divider], `Recommendation` (recommended row only), `Source`. Values exactly as `TUI-3`:
     `AS<number> / <name>` / `AS<number> / unknown` / `unknown`; `Date ...` or `no InRelease`;
     `Behind <N>m` + ` / ranking input` for `-updates`; `Signature` -> `✓ verified` / `unverified (<reason>)`
     / `not measured for -security` (no tick); `Recommendation` -> `freshest, fastest in tie`; `Source` ->
     `<list source> / <codename>-<pocket>`; unknown and never-measured values `unknown` / `—` in
     `Secondary`.
   - Remove the separate `InRelease (-pocket)` row; the pocket row (or the title in compact) names the
     subject. Rejected rows: `Host`, `Status`, `Reason`, `Selection` with the values `TUI-3` lists.
   - Compact form when `!inspector_beside` (inspector sits under the table, below 120 columns): omit both
     dividers and put the pocket row into the title: `02 / INSPECTOR  [ -updates ]   -security`, active
     pocket bracketed and in `Purple`. In the side column keep the pocket row on its own row and both
     `Rule` dividers.
   - Verify the 80x24 arithmetic in `draw_frame`/`draw_table`: badge 1 + rule 1 + section 1 + table
     (border+header+4 rows+bottom = 7) + inspector (border+9 rows+border = 11) + rule 1 + summary 1 +
     key bar 1 = 24. Panel lines = 9, `panel_room = 18 - 6 = 12`, `counted_cut` keeps all 9. The
     existing `… N more` cut stays for terminals shorter than 80x24.
3. Dialog box (`TUI-16`, `TUI-14`, `DESIGN.md`).
   - In `draw()`, for every non-`Table` screen draw `draw_frame(...)` first and apply a dim style
     (`Modifier::DIM`) to it, then draw the box. Add a `Palette` helper that patches `dim` onto the
     frame styles; under `Depth::Mono` it must add nothing (`TUI-12`, `no_color_paints_every_cell_the_same`).
   - `draw_dialog`: compute `box_width = min(area.width.saturating_sub(2), 80)`, `inner = box_width - 2`,
     wrap content to `inner`, `box_height = wrapped_rows + 3` (top border, content, key row, bottom
     border), centre `x = area.x + (area.width - box_width)/2`, `y = area.y +
     (area.height - box_height)/2`. Render a bordered `Block` with the title on the top border, content
     inside, key footer inside the border in `Secondary`. Border and title `Purple`. Clamp a box taller
     than the frame at the frame edge, except the confirmation, whose `plan_fits` gate refuses to open
     (TUI-14).
   - `plan_rows`/`plan_fits` must measure wrapped lines at `box_width - 2` (at most 78), not
     `area.width - 2`; the `too small: needs N rows, has M · Esc back` footer and the
     `the plan needs N rows and the terminal has M` line use the same numbers. Recompute the expected
     N/M in the fit tests if needed.
4. Control-character placeholder (`TUI-3`, `TEST-11`, `DESIGN.md` glyphs).
   - Add a display-only helper in `src/tui.rs` (e.g. `fn visible(text: &str) -> String`): replace every
     `\xNN` spelling of a control code (`00`–`1f`, `7f`, `80`–`9f`) with `␛` (U+241B), keep printable
     `[2J`, and leave everything else unchanged. Apply it to every model-derived string at the cell/line
     composition point: table host/country, header fields and country, panel values/reason, rejected
     host/why/kind, summary URL, quit host, dialog lines. Do not change `escape::control_free`.
   - The fixture heading is `Lit<ESC>[2Jhuania`, so the rendered value is `Lit␛[2Jhuania`: `[2J` are
     printable characters in the fixture and stay. If the human asks for `Lit␛huania`, regenerate the
     fixture heading at `tests/fixtures/tui/launchpad.html:34` to `Lit<ESC>huania` and update the
     comments there; do not make the renderer parse escape sequences.
   - `\xNN` in a URL becomes `␛` in the TUI too; this is display-only and `control_free` is already
     non-injective (`src/tui.rs:38`, `:3564`), so the security property is unchanged (no raw control
     byte, `ESCAPE_SITES` stays 47).
5. Captures and capture check (`TEST-11`).
   - Update `scripts/tui-demo.sh` expectations: `wide` checks `Signature` + `✓ verified` (not
     `✓ Signature verified`) and `Launchpad / noble-updates`; `medium` expects the structured
     `rejected`/`Reason`/`checkable` words; add the `TUI-16` check that a dialog capture shows a centred
     box (top/bottom border, title on top border, key row inside, at least one frame cell outside on each
     side) and fails when the dialog fills the frame; update `banner_problem` so dialog captures are
     judged on the frame behind (the frame now draws behind the box) and the `\xNN` glyph rule fails a
     capture that draws the backslash-hex spelling.
   - Retake all seven captures with `bash scripts/tui-demo.sh --capture-all` under
     `/tmp/apt-scout-captures/<revision>/`: `wide` 160x50, `medium` 120x40, `compact` 80x24,
     `undersized` 30x8, `monochrome` 100x30 `--no-color`, `nonroot-confirm` 120x40, `root-write` 120x40.
6. Fixtures and tests.
   - Regenerate `tests/fixtures/tui/table-80x24.txt` with
     `cargo test --locked regenerate_the_frame_fixture -- --ignored` and review the whole diff (every
     changed line is a decision).
   - Update or add tests per requirement (names on base):
     - `TUI-1`: `the_table_keeps_its_three_rows_at_80x24` (`src/tui.rs:4499`) -> four ranked rows and no
       `… N more`; `the_narrow_panel_counts_the_facts_it_cannot_fit` (`:4436`),
       `a_short_terminal_counts_the_facts_the_panel_left_out` (`:5549`) and
       `the_counted_cut_marks_what_it_kept_back_at_a_line_boundary` (`:5596`) keep the below-80x24 cut;
       `the_table_frame_is_pinned` (`:4396`).
     - `TUI-3`: `the_panel_shows_the_facts_of_the_highlighted_mirror` (`:2903`) for labels/values/order;
       `an_unknown_as_reads_unknown_and_a_non_recommended_row_has_no_recommendation` (`:2854`) for
       `unknown`, `—`, and the `Recommendation` row;
       `the_inspector_title_reads_02_and_the_pockets_sit_on_their_own_row` (`:4517`) for the two forms;
       `the_signature_line_is_scoped_to_the_pocket` (`:4552`);
       `a_narrow_terminal_ellipsizes_the_panel_instead_of_clipping_it` (`:2973`);
       `clip_marks_what_it_cut` (`:2896`); add a rejected-row label test.
     - `TUI-12`: `the_palette_has_all_four_paths_for_every_token` (`:4193`);
       `the_recommended_row_is_green_at_its_own_cells` (`:3842`); `no_color_paints_every_cell_the_same`
       (`:3940`); `the_frame_says_whether_this_run_can_write` (`:4294`);
       `the_wordmark_is_five_rows_of_equal_width` (`:4255`); add a test that checked boxes and the key
       bar carry no `Mint` and that `Mint` appears only on the recommended row/signature.
     - `TUI-14`/`TUI-16`: `a_plan_the_terminal_cannot_draw_does_not_open` (`:5402`),
       `an_undersized_confirmation_keeps_its_plan_and_refuses_y` (`:5471`),
       `a_refused_resize_keeps_y_off_a_plan_the_screen_cannot_draw` (`:5253`),
       `a_dialog_line_wraps_and_loses_no_character` (`:5612`),
       `the_confirmation_wraps_a_long_plan_line_instead_of_cutting_it` (`:5623`); add tests for the
       centred box geometry and `Modifier::DIM` on the frame behind (and none under `Palette::off()`),
       and for help/warnings/result/quit all using the box.
     - `TEST-11`: a unit test that `visible(control_free("\u{1b}[2Jhuania"))` is `␛[2Jhuania` (no
       backslash-hex and no raw control byte) and that a literal printable `[2J` survives; capture
       checks updated as above.

## Verification

- `CARGO_TARGET_DIR=/tmp/apt-scout-target cargo fmt --all -- --check`
- `CARGO_TARGET_DIR=/tmp/apt-scout-target cargo clippy --all-targets --locked -- -D warnings`
- Harness cfg clippy, with `CARGO_TARGET_DIR=/tmp/apt-scout-target`:
  `RUSTFLAGS='--cfg apt_scout_write_harness' cargo clippy --all-targets --locked -- -D warnings`
- `CARGO_TARGET_DIR=/tmp/apt-scout-target cargo test --locked`
- `python3 scripts/check-docs.py origin/develop` (after the docs PR; the code PR runs it too)
- `bash scripts/tui-demo.sh --smoke` and `bash scripts/tui-demo.sh --capture-all`
- Docker gate before the PR: `timeout 420 bash scripts/docker-test.sh > /tmp/docker.log 2>&1`, then
  poll the log; the last line must be `SUITE <n> PASS, <n> FAIL, <n> SKIP`.

## Risks and open questions

- The fixture heading contains printable `[2J`, so the cell reads `Lit␛[2Jhuania`, not `Lit·huania`;
  dropping `[2J` is a fixture change the human must confirm.
- `control_free` is not injective, so a literal `\x1b` in foreign text also shows `␛`; display-only.
- `INSPECTOR_WIDTH` 49 shrinks the 120-column table to 71 cells; confirm the wide-table test and its
  column set still pass.
- `plan_rows`/`plan_fits` must use the box width everywhere, or TUI-14's `N`/`M` and the gate disagree.
- The dialog captures now draw the frame behind, so `banner_problem` and the dim style must be checked
  against all seven captures, not only the table ones.
