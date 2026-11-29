# Why the tests are shaped this way

Three decisions in `docs/spec/testing.md` are reasons rather than rules: why an assertion must
not derive its own expectation, why the container matrix is those four releases, and why
localization is tested in two layers. They are recorded here so the chapter can state the rules.

## An assertion whose two sides come from one expression cannot fail

A test that computes its expectation from the value it checks, or whose expected side cannot
differ from the produced one in the environment it runs in, passes whatever the code does: the
comparison is the defect, and a green run proves nothing. That is why a test written or changed has
to be shown to fail against broken code — mutate it, watch the test report, restore it — and why a
pull request that cannot produce such a mutation says so instead of quietly shipping the assertion.

## The container matrix is four releases, measured once

Measured on 2026-11-11, the supported releases and the shape of their sources are:

| Release | Codename | Sources format |
| --- | --- | --- |
| 20.04 | focal | legacy `/etc/apt/sources.list` (10 `deb` lines) |
| 22.04 | jammy | legacy `/etc/apt/sources.list` |
| 24.04 | noble | deb822 `/etc/apt/sources.list.d/ubuntu.sources` |
| 26.04 | resolute | deb822 `/etc/apt/sources.list.d/ubuntu.sources` |

`focal-updates` was still receiving updates on that date (`Date` 2026-11-11), so freshness stays
meaningful for 20.04 and a focal fixture earns its place. `i386` is in scope but covered by fixtures
only, because no i386 image is used.

The `amd64` images run under `--platform linux/amd64`; on Apple Silicon that is emulation, slower
but equivalent, which is why the matrix is affordable on a laptop at all.

## Localization is tested where each layer can be discriminated

In-process, over the files the binary carries, a test can see every catalog, every id and every
plural category — the completeness and parse gates live there because that is where the data is.

Only a container pair can show that a locale changes the words and nothing else, so the pair
compares four things — the exit code, the bytes of the container's `/etc/apt`, the backup
manifest's bytes for the write pair, and the harness tokens — and allows the printed text to
differ.

With English as the only shipped catalog, that pair is two copies of one run and discriminates
nothing; it becomes evidence from the first translated catalog on. Neither layer is claimed to
cover a path its fixture does not reach, which is the rule that keeps a green suite from meaning
more than it does.

**Spec**: `docs/spec/testing.md`, `TEST-1` (the assertion), `TEST-3` (the matrix) and `TEST-4`
  (the two layers). **Aliases**: D22, D29, D53.