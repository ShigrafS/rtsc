# Developer Quality Workflow

This document describes how to validate compiler correctness, diagnostics and
performance locally and in CI.

## 1. Normal checks

```bash
cargo test --all-targets
cargo test --doc
```

`cargo test --all-targets` includes:

- compiler unit tests (lexer, parser, binder, checker, emitter, telemetry,
  fuzz infrastructure, fixtures)
- regression fixtures under `fuzz/regressions/`
- diagnostic snapshot tests under `tests/fixtures/diagnostics/`

## 2. Diagnostic snapshots

Diagnostics are user-facing output. Every change to rendering or diagnostic
messages must be an intentional, reviewable snapshot change.

Snapshots live in `tests/fixtures/diagnostics/<case>/` as `input.ts` and
`expected.txt`.

```bash
# Verify current output
cargo test --test diagnostics_snapshots

# Accept intentional changes, then review the git diff
UPDATE_SNAPSHOTS=1 cargo test --test diagnostics_snapshots
git diff tests/fixtures/diagnostics
```

The renderer handles multi-line spans, tabs, Unicode display columns, CRLF
line endings, zero-length/EOF spans, invalid spans and long lines. JSON
diagnostics are available with:

```bash
rtsc check input.ts --format json
```

## 3. Fuzzing tiers

Fuzzing is deterministic from a seed. Every target validates its invariants
and always persists the seed and input on failure.

```bash
# Quick local run (all targets)
cargo run --release -- fuzz 500 --seed 12345

# Single phase target
cargo run --release -- fuzz 5000 --target parser --seed 12345

# Machine-readable result
cargo run --release -- fuzz 100 --format json

# Use a custom corpus directory
cargo run --release -- fuzz 100 --corpus-dir path/to/corpus
```

Targets and invariants:

| Target | Checks |
| --- | --- |
| `lexer` | no panic, `start <= end`, spans in bounds, ordered/non-overlapping, lossless reconstruction |
| `parser` | root is `Program`, all AST IDs resolve, spans in bounds, termination |
| `binder` | scope graph acyclic, valid parent scopes, binding/symbol ownership, valid declarations |
| `checker` | returned and stored `TypeId`s valid, type table and cache references valid, termination |
| `emitter` | termination, valid UTF-8 output |

Tiers:

- **Pull request CI:** 1000 deterministic iterations (all targets) in
  `.github/workflows/ci.yml`.
- **Nightly:** 20,000 iterations per target (100,000 total) in
  `.github/workflows/nightly-fuzz.yml`.
- **Extended/weekly:** 50,000 iterations per target in
  `.github/workflows/extended-fuzz.yml`, also runnable manually with custom
  iteration and seed inputs.

## 4. Failure lifecycle

1. The fuzzer detects an invariant failure. The error includes target, seed
   and input.
2. The CLI minimizes the input with delta debugging and prints the reproducer.
3. Run with `--save-failure` to write a reproducible fixture to
   `fuzz/regressions/<target>_<seed>.ts`.
4. For permanent coverage, rename/copy a minimized input to a stable
   regression fixture name such as `fuzz/regressions/parser_0002.ts` and keep
   it in the test suite. Existing fixtures are validated by
   `test_regression_fixtures_pass`.
5. `corpus/` entries under `fuzz/corpus/` are seeded inputs; they are mutated
   deterministically during fuzz runs.

Reproduce any failure with:

```bash
rtsc fuzz --target <target> --seed <seed>
```

## 5. Performance and profiling

See [docs/performance.md](performance.md) for fixtures, baselines, thresholds
and the baseline recording process. Quick commands:

```bash
rtsc profile input.ts --format json
rtsc profile --fixture medium --format json
cargo bench --bench pipeline_bench -- --test
```

## 6. CI jobs

| Workflow | Trigger | Contents |
| --- | --- | --- |
| `CI` | push to `main`, pull requests | tests, doc tests, diagnostic snapshots, fuzz smoke, benchmark smoke, performance report artifact |
| `Nightly Fuzzing` | daily schedule, manual | extended fuzz campaign per target |
| `Extended Fuzzing` | weekly schedule, manual | long-running campaign per target |

CI should remain fast and deterministic. Long campaigns are separate workflows
and never block a normal pull request.

## 7. Telemetry notes

Peak memory is reported with platform-specific semantics; see
[docs/design/telemetry.md](design/telemetry.md) and the module comments in
`src/telemetry.rs`. An unavailable metric is reported as `null` in JSON, never
as a misleading zero.
