// Differential Fuzzing and Invariant Testbed module for compiler correctness.
// Validates span monotonicity, lossless string reconstruction, AST arena integrity,
// scope graphs, type IDs, emitter output, corpus mutation and reproducible seeds.

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::ast::{AstArena, NodeKind};
use crate::binder::Binder;
use crate::checker::TypeChecker;
use crate::emitter::Emitter;
use crate::interner::StringInterner;
use crate::lexer::{Lexer, Token, TokenKind};
use crate::parser::Parser;

// Fast, deterministic pseudo-random number generator for reproducible fuzz test runs
#[derive(Debug, Clone)]
pub struct DeterministicRng {
    state: u64,
}

impl DeterministicRng {
    pub fn new(seed: u64) -> Self {
        Self {
            state: if seed == 0 { 0x853c49e6748fea9b } else { seed },
        }
    }

    #[inline]
    pub fn next_u64(&mut self) -> u64 {
        // SplitMix64 PRNG
        self.state = self.state.wrapping_add(0x9e3779b97f4a7c15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
        z ^ (z >> 31)
    }

    #[inline]
    pub fn next_range(&mut self, min: usize, max: usize) -> usize {
        if min >= max {
            return min;
        }
        let range = max - min;
        min + (self.next_u64() as usize % range)
    }

    #[inline]
    pub fn choose<'a, T>(&mut self, slice: &'a [T]) -> &'a T {
        &slice[self.next_range(0, slice.len())]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FuzzTarget {
    Lexer,
    Parser,
    Binder,
    Checker,
    Emitter,
}

impl FuzzTarget {
    pub const ALL: [FuzzTarget; 5] = [
        FuzzTarget::Lexer,
        FuzzTarget::Parser,
        FuzzTarget::Binder,
        FuzzTarget::Checker,
        FuzzTarget::Emitter,
    ];

    pub fn name(&self) -> &'static str {
        match self {
            Self::Lexer => "lexer",
            Self::Parser => "parser",
            Self::Binder => "binder",
            Self::Checker => "checker",
            Self::Emitter => "emitter",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "lexer" => Some(Self::Lexer),
            "parser" => Some(Self::Parser),
            "binder" => Some(Self::Binder),
            "checker" => Some(Self::Checker),
            "emitter" => Some(Self::Emitter),
            _ => None,
        }
    }
}

/// A reproducible fuzz failure. The seed recreates the input, and the input is
/// retained so callers can minimize and persist a regression fixture.
#[derive(Debug, Clone)]
pub struct FuzzFailure {
    pub target: FuzzTarget,
    pub seed: u64,
    pub input: String,
    pub message: String,
}

impl fmt::Display for FuzzFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} invariant failed (seed: {}): {}\ninput:\n{}",
            self.target.name(),
            self.seed,
            self.message,
            self.input
        )
    }
}

impl std::error::Error for FuzzFailure {}

#[derive(Debug, Clone, Default)]
pub struct FuzzSummary {
    pub iterations: usize,
    pub total_bytes: usize,
    pub total_tokens: usize,
    pub duration: Duration,
    pub corpus_cases: usize,
}

#[derive(Debug, Clone)]
pub struct CorpusEntry {
    pub name: String,
    pub source: String,
}

impl CorpusEntry {
    pub fn new(name: impl Into<String>, source: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            source: source.into(),
        }
    }
}

/// Default persistent corpus directory, relative to the crate root.
pub fn default_corpus_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("fuzz").join("corpus")
}

/// Default regression directory for minimized reproducers.
pub fn default_regressions_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fuzz")
        .join("regressions")
}

/// Loads every `.ts` file from a corpus directory in deterministic name order.
/// Missing directories return an empty list so callers can use a built-in fallback.
pub fn load_corpus_dir(dir: &Path) -> Result<Vec<CorpusEntry>, String> {
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut paths: Vec<PathBuf> = fs::read_dir(dir)
        .map_err(|e| format!("cannot read corpus directory {}: {}", dir.display(), e))?
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|path| path.extension().is_some_and(|ext| ext == "ts"))
        .collect();
    paths.sort();
    let mut entries = Vec::with_capacity(paths.len());
    for path in paths {
        let source = fs::read_to_string(&path)
            .map_err(|e| format!("cannot read corpus file {}: {}", path.display(), e))?;
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("unknown")
            .to_string();
        entries.push(CorpusEntry { name, source });
    }
    Ok(entries)
}

/// Small built-in corpus used when no on-disk corpus is available.
pub fn builtin_corpus() -> Vec<CorpusEntry> {
    vec![
        CorpusEntry::new("declarations", "const x = 1; let y = x + 2; var z = y;"),
        CorpusEntry::new(
            "functions",
            "function add(a, b) { return a + b; } const value = add(1, 2);",
        ),
        CorpusEntry::new(
            "types",
            "const map: Map<string, Array<number>> = 1; const list: Array<number> = 2;",
        ),
        CorpusEntry::new("template", "const t = `a${x}b${y}c`;"),
        CorpusEntry::new("unicode", "const café = 42; const _ಠ_ಠ = café;"),
        CorpusEntry::new("malformed", "const = ; /* open\nconst s = \"unterminated\n0x;"),
    ]
}

pub struct DifferentialFuzzer {
    corpus_dir: PathBuf,
}

impl Default for DifferentialFuzzer {
    fn default() -> Self {
        Self {
            corpus_dir: default_corpus_dir(),
        }
    }
}

impl DifferentialFuzzer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_corpus_dir(dir: impl Into<PathBuf>) -> Self {
        Self {
            corpus_dir: dir.into(),
        }
    }

    pub fn corpus_dir(&self) -> &Path {
        &self.corpus_dir
    }

    /// Tokenize source into compact Token vector (with option to preserve trivia)
    pub fn tokenize_all(&self, src: &str, skip_trivia: bool) -> Vec<Token> {
        let mut lexer = Lexer::new(src);
        lexer.skip_trivia = skip_trivia;
        let mut tokens = Vec::with_capacity(128);

        loop {
            let tok = lexer.next_token();
            if tok.kind == TokenKind::Eof {
                break;
            }
            tokens.push(tok);
        }
        tokens
    }

    // Tokenize source with rtsc lexer into normalized (kind, text) pairs
    pub fn tokenize_rtsc(&self, src: &str) -> Vec<(TokenKind, String)> {
        let tokens = self.tokenize_all(src, true);
        tokens
            .into_iter()
            .map(|tok| (tok.kind, tok.span_text(src).to_string()))
            .collect()
    }

    // Generates a rich, pseudo-random TypeScript/JavaScript source text
    pub fn generate_random_js(&self, seed: u64) -> String {
        let mut rng = DeterministicRng::new(seed);
        let keywords = [
            "const", "let", "var", "function", "return", "if", "else", "class", "interface",
            "type", "enum", "async", "await", "import", "export", "true", "false", "null",
            "undefined",
        ];
        let idents = [
            "x",
            "y",
            "foo",
            "bar",
            "_temp",
            "$val",
            "result2",
            "MyClass",
            "calculate_total",
            "foo_µ",
            "_ಠ_ಠ",
        ];
        let numbers = [
            "0", "1", "42", "3.14159", "1000", "0.5", "1e5", "0xFF", "0b101",
        ];
        let strings = [
            "\"hello\"",
            "'world'",
            "\"escaped \\\" quote\"",
            "'nested \\' quote'",
            "`template string`",
            "\"multiline\\nline\"",
        ];
        let operators = [
            "+", "-", "*", "/", "%", "=", "==", "===", "!=", "!==", "+=", "-=", "++", "--",
            "&&", "||", "=>", "?.", "...", ";", "(", ")", "{", "}", "[", "]", ",", ":", "`",
        ];
        let comments = [
            "// single line comment\n",
            "/* inline multi-line comment */ ",
            "// trailing note\n",
            "/** jsdoc styled comment */ ",
        ];
        let whitespace = [" ", "\t", "\n", "\r\n", "  "];

        let token_count = rng.next_range(15, 60);
        let mut src = String::with_capacity(token_count * 8);

        for _ in 0..token_count {
            let kind_choice = rng.next_range(0, 10);
            match kind_choice {
                0..=2 => {
                    src.push_str(rng.choose(&keywords));
                }
                3..=4 => {
                    src.push_str(rng.choose(&idents));
                }
                5 => {
                    src.push_str(rng.choose(&numbers));
                }
                6 => {
                    src.push_str(rng.choose(&strings));
                }
                7 => {
                    src.push_str(rng.choose(&comments));
                }
                _ => {
                    src.push_str(rng.choose(&operators));
                }
            }
            src.push_str(rng.choose(&whitespace));
        }

        src
    }

    // Generates arbitrary, potentially invalid UTF-8 byte streams to verify lexer robustness
    pub fn generate_arbitrary_bytes(&self, seed: u64, length: usize) -> Vec<u8> {
        let mut rng = DeterministicRng::new(seed);
        let mut bytes = Vec::with_capacity(length);
        for _ in 0..length {
            bytes.push(rng.next_u64() as u8);
        }
        bytes
    }

    /// Mutates a corpus input deterministically. The result is always valid UTF-8.
    pub fn mutate_corpus_source(&self, source: &str, seed: u64) -> String {
        let mut rng = DeterministicRng::new(seed);
        let mut chars: Vec<char> = source.chars().collect();
        let fragments = [
            "const x = 1;",
            "function f() { return 1; }",
            "`a${x}b`",
            "\"unterminated",
            "/* open comment",
            "}",
            "😀",
            "\t\t",
            "0x",
            "class C { }",
            "const value: Array<number> = 1;",
        ];

        let rounds = 1 + rng.next_range(0, 4);
        for _ in 0..rounds {
            let len = chars.len();
            match rng.next_range(0, 7) {
                0 if len > 0 => {
                    let start = rng.next_range(0, len);
                    let end = (start + rng.next_range(1, 16)).min(len);
                    chars.drain(start..end);
                }
                1 if len > 0 => {
                    let start = rng.next_range(0, len);
                    let end = (start + rng.next_range(1, 16)).min(len);
                    let copy: Vec<char> = chars[start..end].to_vec();
                    let at = rng.next_range(0, len + 1);
                    chars.splice(at..at, copy);
                }
                2 => {
                    let fragment = rng.choose(&fragments);
                    let at = rng.next_range(0, chars.len() + 1);
                    let inserted: Vec<char> = fragment.chars().collect();
                    chars.splice(at..at, inserted);
                }
                3 if len > 0 => {
                    let at = rng.next_range(0, len);
                    let replacement = rng.choose(&fragments);
                    let replacement: Vec<char> = replacement.chars().collect();
                    let end = (at + 1).min(len);
                    chars.splice(at..end, replacement);
                }
                4 if len > 0 => {
                    let at = rng.next_range(0, len);
                    chars.truncate(at);
                }
                5 => {
                    let at = rng.next_range(0, chars.len() + 1);
                    let byte = (rng.next_range(32, 127)) as u8 as char;
                    chars.insert(at, byte);
                }
                _ => {
                    let at = rng.next_range(0, chars.len() + 1);
                    chars.insert(at, if rng.next_range(0, 2) == 0 { '\n' } else { '\t' });
                }
            }
        }
        chars.into_iter().collect()
    }

    pub fn generate_corpus_sample(&self, corpus: &[CorpusEntry], seed: u64) -> String {
        if corpus.is_empty() {
            return self.generate_random_js(seed);
        }
        let mut rng = DeterministicRng::new(seed);
        let base = &corpus[rng.next_range(0, corpus.len())].source;
        self.mutate_corpus_source(base, seed ^ 0xA5A5_5A5A_1234_5678)
    }

    // Invariant 1: Token span monotonicity and boundary containment
    pub fn verify_span_invariants(&self, src: &str, tokens: &[Token]) -> Result<(), String> {
        let mut last_end = 0u32;
        let src_len = src.len() as u32;

        for (idx, tok) in tokens.iter().enumerate() {
            if tok.start > tok.end {
                return Err(format!(
                    "Token #{} span inverted: start={} > end={}",
                    idx, tok.start, tok.end
                ));
            }
            if tok.end > src_len {
                return Err(format!(
                    "Token #{} span exceeds source bounds: end={} > src_len={}",
                    idx, tok.end, src_len
                ));
            }
            if tok.start < last_end {
                return Err(format!(
                    "Token #{} overlaps with preceding token: start={} < last_end={}",
                    idx, tok.start, last_end
                ));
            }
            last_end = tok.end;
        }

        Ok(())
    }

    // Invariant 2: Lossless source reconstruction from all non-trivia and trivia tokens
    pub fn verify_reconstruction(&self, src: &str) -> Result<(), String> {
        let tokens = self.tokenize_all(src, false);
        self.verify_span_invariants(src, &tokens)?;

        let mut reconstructed = String::with_capacity(src.len());
        for tok in tokens {
            reconstructed.push_str(tok.span_text(src));
        }

        if reconstructed != src {
            return Err(format!(
                "Reconstruction failed! Original length: {}, Reconstructed length: {}",
                src.len(),
                reconstructed.len()
            ));
        }

        Ok(())
    }

    fn parse_source(&self, src: &str) -> (AstArena, StringInterner, crate::ast::NodeId) {
        let tokens = self.tokenize_all(src, true);
        let mut interner = StringInterner::new();
        let mut arena = AstArena::new();
        let mut parser = Parser::new(&tokens, src);
        let root = parser.parse_program(&mut interner, &mut arena);
        (arena, interner, root)
    }

    // Invariant 3: Parser arena safety on arbitrary fuzzed token stream
    pub fn verify_parser_safety(&self, src: &str) -> Result<(), String> {
        let (arena, _interner, root) = self.parse_source(src);
        if arena.get_hot(root).kind != NodeKind::Program {
            return Err("Parser root node kind is not Program".to_string());
        }
        arena.validate(root, src.len())
    }

    /// Lexer target: no panic, ordered in-bounds spans, lossless reconstruction.
    pub fn verify_lexer_target(&self, src: &str) -> Result<(), String> {
        let tokens = self.tokenize_all(src, true);
        self.verify_span_invariants(src, &tokens)?;
        self.verify_reconstruction(src)
    }

    /// Parser target: no panic, valid root, all AST IDs resolve, spans in bounds.
    pub fn verify_parser_target(&self, src: &str) -> Result<(), String> {
        self.verify_parser_safety(src)
    }

    /// Binder target: scope graph and symbol references remain valid.
    pub fn verify_binder_target(&self, src: &str) -> Result<(), String> {
        let (arena, _interner, root) = self.parse_source(src);
        let mut binder = Binder::new();
        binder.bind_program(root, &arena);
        binder.validate(&arena)
    }

    /// Checker target: returned and stored TypeIds remain valid.
    pub fn verify_checker_target(&self, src: &str) -> Result<(), String> {
        let (arena, _interner, root) = self.parse_source(src);
        let mut checker = TypeChecker::new();
        let result = checker.check_node(root, &arena);
        checker.validate_type(result)?;
        checker.validate()
    }

    /// Emitter target: emission terminates and output is valid UTF-8.
    pub fn verify_emitter_target(&self, src: &str) -> Result<(), String> {
        let (arena, interner, root) = self.parse_source(src);
        let mut emitter = Emitter::new();
        let emitted = emitter.emit_program(root, &arena, &interner);
        if std::str::from_utf8(emitted.as_bytes()).is_err() {
            return Err("emitter produced invalid UTF-8".to_string());
        }
        Ok(())
    }

    pub fn verify_target(&self, target: FuzzTarget, src: &str) -> Result<(), String> {
        match target {
            FuzzTarget::Lexer => self.verify_lexer_target(src),
            FuzzTarget::Parser => self.verify_parser_target(src),
            FuzzTarget::Binder => self.verify_binder_target(src),
            FuzzTarget::Checker => self.verify_checker_target(src),
            FuzzTarget::Emitter => self.verify_emitter_target(src),
        }
    }

    pub fn verify_all_targets(&self, src: &str) -> Result<(), FuzzFailure> {
        for target in FuzzTarget::ALL {
            if let Err(message) = self.verify_target(target, src) {
                return Err(FuzzFailure {
                    target,
                    seed: 0,
                    input: src.to_string(),
                    message,
                });
            }
        }
        Ok(())
    }

    // Invariant 4: Differential assertion against reference tokens
    pub fn verify_differential(
        &self,
        src: &str,
        reference: &[(TokenKind, String)],
    ) -> Result<(), String> {
        let actual = self.tokenize_rtsc(src);
        if actual.len() != reference.len() {
            return Err(format!(
                "Token count mismatch: actual={}, reference={}",
                actual.len(),
                reference.len()
            ));
        }

        for (i, (act, ref_tok)) in actual.iter().zip(reference.iter()).enumerate() {
            if act.0 != ref_tok.0 || act.1 != ref_tok.1 {
                return Err(format!(
                    "Mismatch at index {}: actual=({:?}, {:?}), reference=({:?}, {:?})",
                    i, act.0, act.1, ref_tok.0, ref_tok.1
                ));
            }
        }
        Ok(())
    }

    fn sample_for_seed(&self, corpus: &[CorpusEntry], seed: u64) -> String {
        if !corpus.is_empty() && seed % 3 != 0 {
            self.generate_corpus_sample(corpus, seed)
        } else {
            self.generate_random_js(seed)
        }
    }

    /// Loads the persistent corpus, falling back to the built-in corpus.
    pub fn load_corpus(&self) -> Result<Vec<CorpusEntry>, String> {
        let entries = load_corpus_dir(&self.corpus_dir)?;
        if entries.is_empty() {
            Ok(builtin_corpus())
        } else {
            Ok(entries)
        }
    }

    /// Runs a batch fuzzing suite verifying all invariants across iterations.
    pub fn run_fuzz_suite(&self, iterations: usize, seed_base: u64) -> Result<FuzzSummary, String> {
        self.run_fuzz_suite_detailed(iterations, seed_base)
            .map_err(|failure| failure.to_string())
    }

    /// Runs the suite and returns a structured, reproducible failure.
    pub fn run_fuzz_suite_detailed(
        &self,
        iterations: usize,
        seed_base: u64,
    ) -> Result<FuzzSummary, FuzzFailure> {
        let start = Instant::now();
        let mut total_bytes = 0;
        let mut total_tokens = 0;
        let corpus = self.load_corpus().map_err(|message| FuzzFailure {
            target: FuzzTarget::Lexer,
            seed: seed_base,
            input: String::new(),
            message,
        })?;

        for i in 0..iterations {
            let seed = seed_base.wrapping_add(i as u64 * 7919);
            let sample = self.sample_for_seed(&corpus, seed);
            total_bytes += sample.len();
            total_tokens += self.tokenize_all(&sample, true).len();

            for target in FuzzTarget::ALL {
                if let Err(message) = self.verify_target(target, &sample) {
                    return Err(FuzzFailure {
                        target,
                        seed,
                        input: sample,
                        message,
                    });
                }
            }

            // Stress test: arbitrary lossy string parsing through the lexer.
            let raw_bytes = self.generate_arbitrary_bytes(seed, 256);
            let lossy_str = String::from_utf8_lossy(&raw_bytes);
            if let Err(message) = self.verify_lexer_target(&lossy_str) {
                return Err(FuzzFailure {
                    target: FuzzTarget::Lexer,
                    seed,
                    input: lossy_str.to_string(),
                    message,
                });
            }
        }

        Ok(FuzzSummary {
            iterations,
            total_bytes,
            total_tokens,
            duration: start.elapsed(),
            corpus_cases: corpus.len(),
        })
    }

    /// Runs a single fuzz target deterministically from a seed.
    pub fn run_target_suite(
        &self,
        target: FuzzTarget,
        iterations: usize,
        seed_base: u64,
    ) -> Result<FuzzSummary, FuzzFailure> {
        let start = Instant::now();
        let corpus = self.load_corpus().map_err(|message| FuzzFailure {
            target,
            seed: seed_base,
            input: String::new(),
            message,
        })?;
        let mut total_bytes = 0;
        let mut total_tokens = 0;
        for i in 0..iterations {
            let seed = seed_base.wrapping_add(i as u64 * 7919);
            let sample = self.sample_for_seed(&corpus, seed);
            total_bytes += sample.len();
            total_tokens += self.tokenize_all(&sample, true).len();
            if let Err(message) = self.verify_target(target, &sample) {
                return Err(FuzzFailure {
                    target,
                    seed,
                    input: sample,
                    message,
                });
            }
        }
        Ok(FuzzSummary {
            iterations,
            total_bytes,
            total_tokens,
            duration: start.elapsed(),
            corpus_cases: corpus.len(),
        })
    }

    /// Simple deterministic delta-debugging minimizer. `still_fails` must return
    /// true while the candidate input still reproduces the failure.
    pub fn minimize_reproducer<F>(&self, input: &str, mut still_fails: F) -> String
    where
        F: FnMut(&str) -> bool,
    {
        let mut current: Vec<char> = input.chars().collect();
        if current.is_empty() {
            return String::new();
        }

        let mut chunk = current.len();
        while chunk > 1 {
            let mut start = 0usize;
            let mut changed = false;
            while start < current.len() {
                let end = (start + chunk).min(current.len());
                let mut candidate = current.clone();
                candidate.drain(start..end);
                let text: String = candidate.iter().collect();
                if still_fails(&text) {
                    current = candidate;
                    changed = true;
                } else {
                    start = end;
                }
            }
            if !changed {
                chunk /= 2;
            }
        }

        // Final single-character pass.
        let mut idx = 0usize;
        while idx < current.len() {
            let mut candidate = current.clone();
            candidate.remove(idx);
            let text: String = candidate.iter().collect();
            if still_fails(&text) {
                current = candidate;
            } else {
                idx += 1;
            }
        }

        current.into_iter().collect()
    }

    /// Minimizes a failure for its target and returns the smaller input.
    pub fn minimize_failure(&self, failure: &FuzzFailure) -> String {
        let target = failure.target;
        self.minimize_reproducer(&failure.input, |candidate| {
            self.verify_target(target, candidate).is_err()
        })
    }

    /// Writes a reproducible input to the regression directory.
    pub fn save_reproducer(
        &self,
        failure: &FuzzFailure,
        dir: &Path,
    ) -> Result<PathBuf, String> {
        fs::create_dir_all(dir)
            .map_err(|e| format!("cannot create regression directory {}: {}", dir.display(), e))?;
        let path = dir.join(format!(
            "{}_{:016x}.ts",
            failure.target.name(),
            failure.seed
        ));
        fs::write(&path, &failure.input)
            .map_err(|e| format!("cannot write reproducer {}: {}", path.display(), e))?;
        Ok(path)
    }

    /// Loads regression fixtures and validates each with its target.
    pub fn run_regressions(&self, dir: &Path) -> Result<usize, FuzzFailure> {
        let entries = load_corpus_dir(dir).map_err(|message| FuzzFailure {
            target: FuzzTarget::Lexer,
            seed: 0,
            input: String::new(),
            message,
        })?;
        for entry in &entries {
            let target = entry
                .name
                .split('_')
                .next()
                .and_then(FuzzTarget::from_name)
                .unwrap_or(FuzzTarget::Lexer);
            if let Err(message) = self.verify_target(target, &entry.source) {
                return Err(FuzzFailure {
                    target,
                    seed: 0,
                    input: entry.source.clone(),
                    message: format!("{}: {}", entry.name, message),
                });
            }
        }
        Ok(entries.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_fuzz_deterministic_reproducibility() {
        let fuzzer = DifferentialFuzzer::new();
        let js1 = fuzzer.generate_random_js(42);
        let js2 = fuzzer.generate_random_js(42);
        assert_eq!(js1, js2);

        let mutated1 = fuzzer.mutate_corpus_source("const x = 1;", 7);
        let mutated2 = fuzzer.mutate_corpus_source("const x = 1;", 7);
        assert_eq!(mutated1, mutated2);
    }

    #[test]
    fn test_fuzz_reconstruction_invariant() {
        let fuzzer = DifferentialFuzzer::new();
        for seed in 1..=25 {
            let sample = fuzzer.generate_random_js(seed);
            assert_eq!(fuzzer.verify_reconstruction(&sample), Ok(()));
        }
    }

    #[test]
    fn test_fuzz_arbitrary_bytes_no_panic() {
        let fuzzer = DifferentialFuzzer::new();
        for seed in 100..120 {
            let raw_bytes = fuzzer.generate_arbitrary_bytes(seed, 512);
            let lossy_str = String::from_utf8_lossy(&raw_bytes);
            let tokens = fuzzer.tokenize_all(&lossy_str, false);
            assert_eq!(fuzzer.verify_span_invariants(&lossy_str, &tokens), Ok(()));
        }
    }

    #[test]
    fn test_fuzz_failure_seed_reproduces_same_sample() {
        let fuzzer = DifferentialFuzzer::new();
        let corpus = fuzzer.load_corpus().expect("corpus loads");
        for seed in [1u64, 2, 3, 4, 5, 6] {
            // Reproducing with `--seed <seed>` starts at iteration 0 with the
            // same seed, so sample selection must depend only on the seed.
            let sample = fuzzer.sample_for_seed(&corpus, seed);
            assert_eq!(sample, fuzzer.sample_for_seed(&corpus, seed));
            let single = fuzzer
                .run_target_suite(FuzzTarget::Parser, 1, seed)
                .expect("single-seed run passes");
            assert_eq!(single.total_bytes, sample.len());
            assert_eq!(single.total_tokens, fuzzer.tokenize_all(&sample, true).len());
        }
    }

    #[test]
    fn test_fuzz_suite_execution() {
        let fuzzer = DifferentialFuzzer::new();
        let summary = fuzzer.run_fuzz_suite(50, 9999).expect("Fuzz suite passed");
        assert_eq!(summary.iterations, 50);
        assert!(summary.total_bytes > 0);
        assert!(summary.total_tokens > 0);
        assert!(summary.corpus_cases > 0);
    }

    #[test]
    fn test_all_targets_on_corpus() {
        let fuzzer = DifferentialFuzzer::new();
        let corpus = fuzzer.load_corpus().expect("corpus loads");
        assert!(!corpus.is_empty());
        for entry in corpus {
            for target in FuzzTarget::ALL {
                fuzzer
                    .verify_target(target, &entry.source)
                    .unwrap_or_else(|e| panic!("{} failed for {}: {}", target.name(), entry.name, e));
            }
        }
    }

    #[test]
    fn test_minimize_reproducer_shrinks_input() {
        let fuzzer = DifferentialFuzzer::new();
        let input = "const x = 1;\nconst y = 2;\n/* unterminated";
        let minimized = fuzzer.minimize_reproducer(input, |candidate| {
            candidate.contains("/*")
        });
        assert!(minimized.chars().count() < input.chars().count());
        assert!(minimized.contains("/*"));
        assert!(!minimized.contains("const"));
    }

    #[test]
    fn test_regression_fixtures_pass() {
        let fuzzer = DifferentialFuzzer::new();
        let count = fuzzer
            .run_regressions(&default_regressions_dir())
            .unwrap_or_else(|failure| panic!("{}", failure));
        assert!(count > 0);
    }
}
