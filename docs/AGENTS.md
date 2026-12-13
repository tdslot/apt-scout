# docs

## Purpose

Durable design records for apt-scout: the normative spec chapters (`spec/`), the history archive (`history/`), the decision records
(`decisions/`), and the privilege-boundary record.

`threat-model.md` is the privilege-boundary record: what reaches the one process that writes as root, that the program never obtains privilege for itself, the S1–S17 security acceptance tests that gate D9, the twelve rulings in sections 7 and 8, the state of every `SPEC.md` or `spec/` delta those rulings require, and the tests and residual risks the record accepts.

## Ownership

The architect writes and maintains these records. Approval for a change to a ruling, to the S1–S17 acceptance set, or the closure of an open design gap comes from the human, or from an Oracle audit that names the ruling, states what it changes and why, shows the old and the new text side by side, and is recorded in `ROADMAP.md` with the pull request that makes it. An agent may not approve its own change and may not soften or re-open a ruling. Five acts are the human's alone, whatever audit exists, because each one lowers the boundary rather than amending the words around it: removing or weakening an S1–S17 acceptance test; narrowing a boundary that section 3 rules on; adding a boundary the record does not hold; contradicting a ruling the record already holds; and lowering any other control the record states, including an accepted risk in Appendix B and a validation in section 5.

Task order, task states, merged PRs, and verification evidence live in `ROADMAP.md`, except the evidence archive under `history/`; otherwise never here.

## Local Contracts

- One file per boundary decision; the privilege boundary is `threat-model.md`.
- This is a decision record, not a tutorial. It states what was decided, why, and what must be true before the next milestone. It does not restate `SPEC.md` and does not teach the codebase.
- It never adds a requirement that `SPEC.md` does not own. A requirement is written in the SPEC's voice and anchored by section; evidence about the current code is cited as `path:line` and is allowed to age.
- Superseded rulings are replaced in place, never annotated as history.
- Appendix A is the delta ledger: every `SPEC.md` change is either `APPLIED` with its section or `PENDING` with its owner. An item with neither is a defect.
- `plans/` is untracked scratch for the coder and the reviewer; nothing durable lives there. That is a working convention, not an enforced rule: `.gitignore` does not list it, so keeping it out of commits is the author's job.
- A gap is a question until it is ruled — by the human, or by an Oracle audit recorded as the ownership paragraph requires. Section 8 records the rulings that closed the three gaps; an agent may not re-open one, soften one, or read a ruling as if it answered a different question.

## Work Guidance

- Before changing a ruling, read `SPEC.md` "Privilege boundary and threat model", `spec/apply.md`, `spec/cli.md`, and `spec/pipeline.md`.
- One change: the entry in the decision record, the body text that depended on it, and Appendix A. Then apply the SPEC delta or name its new owner.
- A second privileged entry point, a plan path, a setuid bit, and an internal `sudo` are ruled out; do not reintroduce them as an "option". A root-spawned second privileged binary is out for v1 as well (decision record 4.4): the size of the privileged code reopens the ruling, it does not authorize a second artifact (4.6).
- The record's status line claims only what is true: twelve rulings decided (7.1–7.9 and G1–G3), `PENDING` items not yet in `SPEC.md`, and D6e open only while the independent security review has not returned PASS.
- One sentence per line; new text keeps every line outside a table under 120 characters; tables only for
  enumerations. The long lines that were in `threat-model.md` are reflowed, and the rule holds for new text.
- `spec/` is normative and says what apt-scout does; `decisions/` says why, one file per decision, and never
  restates a requirement; `threat-model.md` rules on the privilege boundary — what reaches the process that
  writes as root — and on the build-time inputs that produce that binary (B9), and on nothing else.
- English only.

## Verification

- Every claim about a control names a `SPEC.md` section, a `spec/` chapter and step, or an S1–S17 test
  ID.
  A requirement id is cited as it stands in `spec/`, and an id the chapters no longer carry is a
  defect.
- A control that exists is cited `path:line`; a control that must still be built is written as `must`, in the voice of the S tests, and says plainly that it does not exist yet. A present-tense sentence with no citation is a claim about shipped code, and a claim the code cannot support is a defect.
- `rg -n "OPEN — needs a human ruling" docs/threat-model.md` returns nothing; a gap left open with that marker, or a ruling that reads as if it answered a different question, is a defect.
- The ruling count is one number in the record and in `ROADMAP.md`: `rg -no '^- \*\*7\.[1-9]' docs/threat-model.md | wc -l` returns 9, `rg -no '^\*\*G[1-3]' docs/threat-model.md | wc -l` returns 3, and `rg -ni "twelve rulings" docs/threat-model.md ROADMAP.md docs/history/` returns five lines across those three files — one in the record and four in the archive (D6e, D9d, the D50 entry and the log line), none in `ROADMAP.md` since D84 moved them. A different count anywhere is a defect.
- `rg -n "^[0-9]+\. \*\*(APPLIED|PENDING)" docs/threat-model.md` lists the ledger; review it for an item that carries no state.
- `rg -n "^## " docs/threat-model.md` lists the record's sections; a ruling in the decision record that gates a write must point at least one S-ID.

## Child DOX Index

- `spec/AGENTS.md` — the contract for the normative chapters: one area per file, stable requirement ids
  with a `MUST`/`SHOULD`/`MAY` obligation in the sentence that opens each one, `(planned)`, no history
  or rationale, and the layout rule this folder also applies.
- `decisions/` holds one file per decision and an index of the ids recorded elsewhere; it has no `AGENTS.md` of its own and is covered by this file.
- `tasks/` holds the brief of an unstarted task, one file per task id, moved out of `ROADMAP.md` by D85.
  It is forward-looking: what has to be built, with its acceptance, and no evidence. The ledger keeps the claim and
  the state. An agent that starts a task reads its brief first: the brief is the acceptance, and the ledger line is
  the index. When a task lands, its brief is deleted rather than archived, but any sentence that limits what the
  work proves — a caveat, a not-claimed clause, a bound on the evidence — moves into the `history/` entry or the record
  before the file goes, because `history/` holds what was done and what it did not show.
- `history/` is the evidence archive: one file per `ROADMAP.md` section plus the change log — `m1` to `m5`, `backlog.md` for the Backlog section — moved out of the ledger by D77 and D84. It is read-only history — a correction goes in a new entry, never into a past one — and it states no rules.
