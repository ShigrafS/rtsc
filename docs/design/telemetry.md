# Compiler Telemetry

`src/telemetry.rs` instruments every compiler phase independently and exposes a
machine-readable JSON representation for CI and external tooling.

## Phase metrics

For each pipeline run the harness records:

- input: `source_bytes`
- lexer: `tokens`, `lex_ms`
- parser: `ast_nodes`, `parse_ms`
- binder: `symbols`, `scopes`, `bind_ms`
- checker: `check_ms`, `diagnostics`, `errors`, `warnings`
- emitter: `emit_bytes`, `emit_ms`
- totals: `total_ms`, `mb_per_sec`, `tokens_per_sec`, `nodes_per_sec`,
  `symbols_per_sec`
- capacity indicators: `interner_entries`, `arena_capacity`
- memory: `peak_rss_bytes`, `peak_rss_available`

`cargo run --release -- profile input.ts --format json` prints one JSON object
with these fields. `profile --fixture <name>` profiles built-in fixtures.

Allocation counters are intentionally not injected into hot compiler paths.
The capacity indicators (`arena_capacity`, `interner_entries`, token vector
growth and `emit_bytes`) provide practical allocation visibility without
changing production compilation behavior. Dedicated per-phase allocation
counting can be added later behind a feature flag or external tooling.

## Peak memory semantics across platforms

`get_peak_rss_bytes()` returns `Option<usize>`:

| Platform | Source | Unit | Meaning |
| --- | --- | --- | --- |
| Windows | `K32GetProcessMemoryInfo` | bytes | peak working set size (resident pages touched by the process) |
| macOS | `getrusage(RUSAGE_SELF).ru_maxrss` | bytes | peak resident set size |
| Linux / BSD | `getrusage(RUSAGE_SELF).ru_maxrss` | kilobytes (converted to bytes by the API) | peak resident set size |
| Other | — | — | `None` (unavailable) |

Important distinctions:

- **Current RSS** is the working set right now.
- **Peak RSS** is the highest resident memory observed for the process.
- **Working set** is the set of resident pages; Windows reports its peak, not a
  Linux-style `ru_maxrss` value.
- **Maximum resident set size** is the historical high-water mark reported by
  `getrusage`.
- The metric is process-wide, not a sum of per-phase heap allocations, and is
  not directly comparable across operating systems without accounting for
  units and page-accounting differences.

If the OS call fails or the platform is unsupported, the API returns `None`
and JSON emits `"peak_rss_bytes": null` together with
`"peak_rss_available": false`. It never substitutes a misleading zero.

## Isolation from production compilation

Profiling code lives in `telemetry.rs` and CLI profile commands. Compiler
phases remain unaware of profiling; they simply run and optionally expose
diagnostics. Benchmarking and profiling do not alter compiled output or add
instrumentation allocations to production paths.
