# Diagnostic System & Error Recovery Architecture

## 1. Zero Overhead on Hot Path
- Compiler phases store compact structured diagnostics; they do not format
  strings, compute line/column locations, or allocate on successful paths.
- `Diagnostic` stores `code`, `severity`, `span`, `kind`, plus optional related
  spans, notes, help text and fix-it suggestions. Optional vectors stay empty
  and unallocated unless needed.
- `DiagnosticKind` owns structured payloads such as `TypeMismatch`,
  `CannotFindName(NameId)`, `UnexpectedToken`, `MissingDelimiter`, `InvalidEscape`
  and `DuplicateDeclaration(NameId)` so interner references remain symbolic
  until rendering.
- Formatting, source excerpts, line/column mapping and JSON serialization occur
  only on the cold path when the frontend or CLI requests output.

## 2. Stable Codes and Categories
Codes are grouped by phase and must not be renumbered once shipped:

| Range | Category | Examples |
| --- | --- | --- |
| `1xxx` | lexical | `1001` invalid character, `1002` unterminated string, `1003` unterminated template, `1004` unterminated comment, `1005` invalid escape, `1006` invalid numeric literal |
| `2xxx` | syntax | `2001` unexpected token, `2002` unexpected EOF, `2003` missing delimiter, `2004` invalid declaration, `2005` invalid expression, `2006` invalid statement |
| `3xxx` | binder | `3001` duplicate declaration, `3002` unresolved identifier, `3003` invalid scope reference, `3004` invalid declaration context |
| `4xxx` | type check | `4001` type mismatch, `4002` invalid operator operands, `4003` invalid call, `4004` invalid property access, `4005` incompatible return |
| `5xxx` | emitter | `5001` emit error |

`Diagnostic::category()` derives the category from the code. `DiagnosticKind`
carries structured details. Related spans, notes, help and suggestions are
attached when a phase has extra context.

## 3. Integration Across Phases
Each phase owns a `DiagnosticsBag` and exposes it to callers:

- **Lexer** (`src/lexer/mod.rs`): unterminated strings/templates/comments,
  invalid escapes, invalid numeric literals, invalid characters.
- **Parser** (`src/parser/mod.rs`): unexpected tokens, unexpected EOF, missing
  type delimiters, invalid expressions.
- **Binder** (`src/binder/mod.rs`): duplicate declarations with related spans,
  unresolved references, invalid scope references, invalid declaration roots.
- **Type checker** (`src/checker/mod.rs`): invalid operator operands, invalid
  calls, type mismatches and incompatible returns (`check_assignable`,
  `check_return`).

Callers merge bags with `DiagnosticsBag::merge`. Bags support deterministic
sorting (`sort`, `sorted`), a configurable maximum diagnostic count with
suppressed counter, severity counts and clearing.

## 4. Source Rendering
`LineStarts` precomputes line start offsets for binary search. The renderer
distinguishes three coordinates and reports the relevant ones in JSON:

- **byte offset** (UTF-8 offset into the source)
- **character column** (1-based Unicode scalar count within the line)
- **display column** (visual column with tab expansion and wide-character
  widths; used to align carets)

Handled cases:

- multi-line spans (including spans ending at the next line's start)
- tabs (configurable tab width)
- Unicode characters and wide/combining scalar values
- UTF-8 byte offsets
- CRLF line endings
- zero-length spans and EOF diagnostics (including a virtual trailing line)
- errors at line boundaries and multiple diagnostics on the same line
- very long lines (windowed with `...` while keeping the caret aligned)
- missing or out-of-bounds spans (clamped; inverted spans collapse to empty)

## 5. Machine-Readable Output
`DiagnosticsBag::render_json(src, file, interner)` emits diagnostic count,
error/warning counts, suppressed count, and per-diagnostic `code`, `severity`,
`category`, `file`, `line`, `column`, `display_column`, `byte_column`, `span`,
`message`, `related`, `notes`, `help` and `suggestion` metadata.

CLI usage:

```bash
rtsc check input.ts --format json
```

## 6. Snapshot and Regression Testing
`tests/diagnostics_snapshots.rs` compares rendered output against
`tests/fixtures/diagnostics/<case>/expected.txt`. Intentional changes are
updated with `UPDATE_SNAPSHOTS=1` and reviewed through git diffs.

## 7. Resilient Compilation
Compiler phases are designed to continue on valid subtrees and accumulate
multiple diagnostics in one pass. `DiagnosticsBag` limits retained diagnostics
to avoid unbounded memory use on pathological input while tracking how many
were suppressed.
