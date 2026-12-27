# Compiler Performance Baselines

This document defines how `rtsc` measures performance and when a change is
considered a regression.

## Measuring a single input

Human-readable phase dashboard:

```bash
cargo run --release -- profile input.ts
```

Machine-readable JSON (safe for CI and scripts):

```bash
cargo run --release -- profile input.ts --format json
```

Built-in representative fixture (fresh process, accurate peak memory):

```bash
cargo run --release -- profile --fixture large --format json
```

The JSON output includes source size, tokens, AST nodes, symbols, scopes,
per-phase durations (`lex_ms`, `parse_ms`, `bind_ms`, `check_ms`, `emit_ms`),
total duration, throughput (`tokens_per_sec`, `nodes_per_sec`,
`symbols_per_sec`, `mb_per_sec`), diagnostic counts, interner/arena sizes and
`peak_rss_bytes` (`null` when the platform cannot provide it).

## Representative fixtures

Fixtures live in `src/fixtures.rs` and are shared by profiling, benchmarks and
smoke tests:

- Size tiers: `tiny`, `small`, `medium`, `large`, `huge`
- Compiler characteristics: `many_declarations`,
  `deeply_nested_expressions`, `large_functions`, `large_object_literals`,
  `many_identifiers`, `heavy_type_relationships`, `many_scopes`,
  `large_generated_source`, `error_heavy_source`
- Scaling series: 1K, 5K, 10K, 50K and 100K generated statements

## Running benchmarks

Isolated phase benchmarks (lex, parse, bind, check, emit, full pipeline) exist
for every representative fixture. Scaling benchmarks cover the 1K–100K series.

```bash
cargo bench --bench lexer_bench
cargo bench --bench pipeline_bench
```

A quick smoke run (one iteration per benchmark) is suitable for CI:

```bash
cargo bench --bench pipeline_bench -- --test
```

## Recording a baseline

`docs/baselines.jsonl` contains one JSON object per representative fixture.
Regenerate it from a release build with one process per fixture so peak memory
is not polluted by earlier workloads:

```bash
cargo build --release
: > docs/baselines.jsonl
for name in tiny small medium large huge \
  many_declarations deeply_nested_expressions large_functions \
  large_object_literals many_identifiers heavy_type_relationships \
  many_scopes large_generated_source error_heavy_source; do
  ./target/release/rtsc profile --fixture "$name" --format json >> docs/baselines.jsonl
done
```

`examples/profile_workloads.rs` writes the same metrics for every fixture in a
single process (useful for phase comparisons, not for peak-memory trends).

### Captured baseline (2026-12-27, Windows x86_64, release)

| Workload | Bytes | Tokens | AST nodes | Total ms | Peak RSS bytes |
| --- | ---: | ---: | ---: | ---: | ---: |
| tiny | 12 | 5 | 4 | 0.199 | 5439488 |
| small | 785 | 240 | 161 | 0.310 | 5181440 |
| medium | 12793 | 2800 | 2001 | 1.248 | 5124096 |
| large | 152225 | 35000 | 25001 | 21.944 | 7303168 |
| huge | 652225 | 140000 | 100001 | 75.094 | 17297408 |
| many_declarations | 35780 | 10000 | 6001 | 5.587 | 5156864 |
| deeply_nested_expressions | 2974 | 1310 | 1307 | 1.229 | 5152768 |
| large_functions | 31710 | 7240 | 5441 | 3.902 | 5144576 |
| large_object_literals | 122890 | 41300 | 81901 | 15.510 | 8093696 |
| many_identifiers | 52670 | 7000 | 5001 | 4.374 | 5206016 |
| heavy_type_relationships | 25280 | 7000 | 1501 | 1.383 | 5173248 |
| many_scopes | 12760 | 2800 | 3801 | 1.204 | 5152768 |
| large_generated_source | 90225 | 21000 | 15001 | 11.870 | 6111232 |
| error_heavy_source | 21250 | 4600 | 3201 | 3.341 | 5197824 |

Timings are single-run measurements and vary with hardware, OS and noise. Use
Criterion medians from the same machine when judging small deltas.

### Scaling baseline (2026-12-27, Windows x86_64, release)

`docs/scaling-baselines.jsonl` records full metrics for the 1K–100K statement
series. Each workload can be profiled directly with
`rtsc profile --fixture <name> --format json`. Summary (milliseconds):

| Workload | Bytes | Tokens | AST nodes | Lex | Parse | Bind | Check | Emit | Total | Peak RSS bytes |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1k_statements | 28225 | 7000 | 5001 | 0.35 | 1.41 | 0.15 | 0.05 | 0.12 | 2.10 | 13733888 |
| 5k_statements | 152225 | 35000 | 25001 | 1.00 | 7.13 | 0.60 | 0.18 | 0.52 | 9.45 | 13778944 |
| 10k_statements | 312225 | 70000 | 50001 | 2.56 | 13.49 | 1.16 | 0.33 | 0.94 | 18.51 | 13819904 |
| 50k_statements | 1672225 | 350000 | 250001 | 11.15 | 99.75 | 6.91 | 1.75 | 5.67 | 125.25 | 40034304 |
| 100k_statements | 3422225 | 700000 | 500001 | 40.08 | 184.89 | 13.45 | 3.44 | 11.17 | 253.06 | 73781248 |

Across this series bytes grow about 121x while total time grows about 120x.
The phase breakdown makes sudden per-phase superlinear growth visible before it
shows up as an unexplained total slowdown.

## Regression thresholds

A change is investigated when, on the same machine and build profile:

- **Total compile time** grows by more than **10%** for a representative fixture.
- **Any individual phase** (`lex`, `parse`, `bind`, `check`, `emit`) grows by
  more than **15%**, even if total time looks unchanged.
- **Peak memory** grows by more than **15%** without a justified cause.
- **Scaling** is unexpectedly superlinear: for example, a 2x input increase
  causing roughly 10x compile time, or a phase that changes from linear to
  quadratic across the 1K → 5K → 10K series.
- **Diagnostic counts** change unexpectedly on fixtures that should be clean
  (all except `error_heavy_source`).

Thresholds were chosen after collecting the baseline above. Re-evaluate them
after a deliberate optimization or toolchain change and record the new baseline
in the same commit as the documented reason.
