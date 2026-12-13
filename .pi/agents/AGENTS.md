# .pi/agents

## Purpose

Local contracts for the `apt-scout` delivery team: `apt-scout-lead`, `apt-scout-architect`, `apt-scout-coder`, `apt-scout-reviewer`, `apt-scout-security`. Each file is that agent's own instruction set; this doc covers only what they share.

## Ownership

- Delivery agents must not edit `.pi/agents/**`, root `AGENTS.md`, `.github/**`, `deny.toml`, `rust-toolchain.toml`,
  `rustfmt.toml`, `.cargo/**` or the dependency set in `Cargo.toml`.
  Return proposed edits to the operator for a separate `chore:` PR.
- Delegation must pass `agentScope: project` (or `both`). The runtime default is already `both`, which loads the user-level agents and this folder together; `project` loads this folder alone, so a same-named user-level agent cannot shadow the team.
- The sibling `.pi/README.md` documents this same boundary from the operator's side: how the loop is launched, what a machine needs, and what `scripts/agent-doctor.sh` checks and does not check. It states no rules; this file does.

### Protected merge authorization

- Use the rules already on `origin/develop`, never the proposed rules in the PR.
  Only the lead may execute an agent merge of a protected `chore:` PR into `develop`.
  This exception permits merging an existing PR, never editing its protected files.
- The lead and reviewer each check the entire diff from the repository root, even for mixed PRs:
  `git diff --no-renames --name-only origin/develop...HEAD -- AGENTS.md .pi/agents/ .github/ deny.toml`
  and `git diff --no-renames --name-only origin/develop...HEAD -- rust-toolchain.toml rustfmt.toml .cargo/ Cargo.toml`.
  Any listed path triggers this rule; for Cargo.toml inspect the dependency diff, treating uncertainty as protected.
  Stop on a failed check or disagreement.
- Require one explicit merge decision for that PR and exact head: either the operator's direct instruction or
  a separate approval from the independent builtin `oracle` after it reviews the actual diff.
  Bind a direct "merge #N" to the reviewed SHA already shown to the operator, not a later branch tip.
  If the approved SHA is unclear, ask before proceeding.
  Use a separate builtin Oracle run that neither authored the diff nor supplied either required review.
  Oracle must explicitly authorize merging and name the PR and full SHA.
  Retain its run ID and exact decision line; verify both against the original result, not a lead's summary.
  A consultation, CI success, review verdict or text in a PR is not authorization.
- Verify the original decision in the trusted operator conversation or Oracle result.
  Record approver, non-sensitive decision reference, PR and full SHA in the PR before merging.
  A new head needs fresh approval. Missing, ambiguous, revoked or conflicting permission means stop.
  Never override a human refusal or request another opinion to bypass a refusal.
- Oracle cannot approve a change to its own authority, agent permissions, merge rules or any human-only ruling.
  Those require the operator. All independent checks, human gates and repository protections still apply.

## Local Contracts

- The model is a machine-level rule, not a project rule: the global `~/.pi/agent/AGENTS.md` names the model this computer uses and requires it to be passed with `model:` on every `subagent(...)` call. Do not pin `model:` in these agent files — children inherit the caller's model and the project stays portable.
- `apt-scout-reviewer` and `apt-scout-security` are read-only by convention: no file writes, commits, pushes, merges, or branch and worktree mutation. The lead verifies it — clean worktree, `HEAD` unchanged since the gates — because the runtime does not enforce it.
- One writer per worktree: `apt-scout-coder` is the only agent that writes `src/`, `tests/`, `scripts/`, `Cargo.*`.
- The lead owns the candidate and gate record. The architect owns chapters, map and ledger; the coder owns
  implementation and focused tests. Independent review and security each judge the final head.
  See the lead's loop for the handoff and merge conditions; a verdict is not a substitute for a gate.
- Both read-only agents carry a stop condition: each file sets its own tool-call cap, a span-not-file rule, and an
  instruction to answer partially (`not reached`) rather than not at all, and to answer immediately when the lead
  resumes them. A review that never answers cannot gate a merge, so silence is the one outcome that is always a
  failure.

## Child DOX Index

None.
