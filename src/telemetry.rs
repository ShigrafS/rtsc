// Telemetry and profiling harness for hardware metrics and per-phase compiler instrumentation.
// Tracks execution time, throughput (MB/s, tokens/s, nodes/s), diagnostic counts, and peak memory.
//
// Peak memory semantics across platforms:
// - Windows: `GetProcessMemoryInfo` peak working set size (resident pages touched by
//   the process). This is not identical to Linux `ru_maxrss`, which is a high-water
//   mark of resident set size in kilobytes.
// - macOS: `getrusage` `ru_maxrss` is reported in bytes and also tracks peak resident
//   set size.
// - Linux/BSD: `getrusage` `ru_maxrss` is reported in kilobytes.
// - Other platforms: the metric is reported as unavailable (`None`) instead of a
//   misleading zero. Values must not be compared directly across operating systems
//   without applying these unit and accounting differences.
//
// Current RSS, peak RSS, working set and maximum resident set size are distinct
// metrics: `peak_rss_bytes` here means "peak resident memory observed for the
// process", using the closest available OS counter. It is not a per-phase heap
// allocation counter.

use std::time::{Duration, Instant};

use crate::ast::AstArena;
use crate::binder::Binder;
use crate::checker::TypeChecker;
use crate::diagnostics::DiagnosticsBag;
use crate::emitter::Emitter;
use crate::interner::StringInterner;
use crate::lexer::{Lexer, TokenKind};
use crate::parser::Parser;

#[derive(Debug, Clone, Default)]
pub struct ProfileMetrics {
    pub source_bytes: usize,
    pub lex_duration: Duration,
    pub token_count: usize,
    pub parse_duration: Duration,
    pub node_count: usize,
    pub bind_duration: Duration,
    pub symbol_count: usize,
    pub scope_count: usize,
    pub check_duration: Duration,
    pub emit_duration: Duration,
    pub emit_bytes: usize,
    pub total_duration: Duration,
    /// Peak resident memory in bytes when the platform provides it.
    pub peak_rss_bytes: Option<usize>,
    /// Number of diagnostics produced across all phases.
    pub diagnostic_count: usize,
    pub error_count: usize,
    pub warning_count: usize,
    /// Number of interned strings after parsing.
    pub interner_entries: usize,
    /// Allocated AST arena capacity in nodes.
    pub arena_capacity: usize,
}

impl ProfileMetrics {
    // Calculates phase percentage of total build time
    fn pct(&self, d: Duration) -> f64 {
        if self.total_duration.as_nanos() == 0 {
            0.0
        } else {
            (d.as_nanos() as f64 / self.total_duration.as_nanos() as f64) * 100.0
        }
    }

    // Calculates MB/s throughput for a given duration
    fn mb_per_sec_for(&self, d: Duration) -> f64 {
        let secs = d.as_secs_f64();
        if secs <= 0.0 {
            0.0
        } else {
            (self.source_bytes as f64 / (1024.0 * 1024.0)) / secs
        }
    }

    pub fn mb_per_sec(&self) -> f64 {
        self.mb_per_sec_for(self.total_duration)
    }

    pub fn tokens_per_sec(&self) -> f64 {
        per_sec(self.token_count, self.lex_duration)
    }

    pub fn nodes_per_sec(&self) -> f64 {
        per_sec(self.node_count, self.parse_duration)
    }

    pub fn symbols_per_sec(&self) -> f64 {
        per_sec(self.symbol_count, self.bind_duration)
    }

    fn ms(d: Duration) -> f64 {
        d.as_secs_f64() * 1000.0
    }

    /// Machine-readable profile output for CI and external tooling.
    pub fn to_json(&self) -> String {
        let peak = match self.peak_rss_bytes {
            Some(bytes) => bytes.to_string(),
            None => "null".to_string(),
        };
        format!(
            concat!(
                "{{",
                "\"source_bytes\":{},",
                "\"tokens\":{},",
                "\"ast_nodes\":{},",
                "\"symbols\":{},",
                "\"scopes\":{},",
                "\"lex_ms\":{:.3},",
                "\"parse_ms\":{:.3},",
                "\"bind_ms\":{:.3},",
                "\"check_ms\":{:.3},",
                "\"emit_ms\":{:.3},",
                "\"total_ms\":{:.3},",
                "\"emit_bytes\":{},",
                "\"diagnostics\":{},",
                "\"errors\":{},",
                "\"warnings\":{},",
                "\"interner_entries\":{},",
                "\"arena_capacity\":{},",
                "\"tokens_per_sec\":{:.1},",
                "\"nodes_per_sec\":{:.1},",
                "\"symbols_per_sec\":{:.1},",
                "\"mb_per_sec\":{:.3},",
                "\"peak_rss_bytes\":{},",
                "\"peak_rss_available\":{}",
                "}}"
            ),
            self.source_bytes,
            self.token_count,
            self.node_count,
            self.symbol_count,
            self.scope_count,
            Self::ms(self.lex_duration),
            Self::ms(self.parse_duration),
            Self::ms(self.bind_duration),
            Self::ms(self.check_duration),
            Self::ms(self.emit_duration),
            Self::ms(self.total_duration),
            self.emit_bytes,
            self.diagnostic_count,
            self.error_count,
            self.warning_count,
            self.interner_entries,
            self.arena_capacity,
            self.tokens_per_sec(),
            self.nodes_per_sec(),
            self.symbols_per_sec(),
            self.mb_per_sec(),
            peak,
            self.peak_rss_bytes.is_some()
        )
    }

    pub fn print_dashboard(&self) {
        println!("\n╔══════════════════════════════════════════════════════════════════════╗");
        println!("║                      ⚡ RTSC PROFILER DASHBOARD                     ║");
        println!("╠══════════════════════╦══════════════╦═══════════╦════════════════════╣");
        println!("║ Phase                ║ Time         ║ % Total   ║ Throughput / Stats ║");
        println!("╠══════════════════════╬══════════════╬═══════════╬════════════════════╣");

        println!(
            "║ 1. Lexing            ║ {:>10.2?} ║ {:>8.1}% ║ {:>8.1} MB/s    ║",
            self.lex_duration,
            self.pct(self.lex_duration),
            self.mb_per_sec_for(self.lex_duration)
        );
        println!(
            "║ 2. Parsing (AST)     ║ {:>10.2?} ║ {:>8.1}% ║ {:>8} nodes    ║",
            self.parse_duration,
            self.pct(self.parse_duration),
            self.node_count
        );
        println!(
            "║ 3. Binding & Scopes  ║ {:>10.2?} ║ {:>8.1}% ║ {:>8} symbols  ║",
            self.bind_duration,
            self.pct(self.bind_duration),
            self.symbol_count
        );
        println!(
            "║ 4. Type Checking     ║ {:>10.2?} ║ {:>8.1}% ║ {:>8} diagnostics║",
            self.check_duration,
            self.pct(self.check_duration),
            self.diagnostic_count
        );
        println!(
            "║ 5. JS Code Emission  ║ {:>10.2?} ║ {:>8.1}% ║ {:>8} bytes out║",
            self.emit_duration,
            self.pct(self.emit_duration),
            self.emit_bytes
        );
        println!("╠══════════════════════╬══════════════╬═══════════╬════════════════════╣");
        println!(
            "║ TOTAL PIPELINE       ║ {:>10.2?} ║    100.0% ║ {:>8.1} MB/s    ║",
            self.total_duration,
            self.mb_per_sec()
        );
        println!("╠══════════════════════╩══════════════╩═══════════╩════════════════════╣");
        let peak_display = match self.peak_rss_bytes {
            Some(bytes) => format!("{:.2} MB", bytes as f64 / (1024.0 * 1024.0)),
            None => "unavailable".to_string(),
        };
        println!(
            "║ Peak RSS Memory: {:>12} | Tokens: {:>6} | Source: {:>6} bytes ║",
            peak_display, self.token_count, self.source_bytes
        );
        println!(
            "║ Errors: {:>4} | Warnings: {:>4} | Tokens/s: {:>10.1} | Nodes: {:>6} ║",
            self.error_count,
            self.warning_count,
            self.tokens_per_sec(),
            self.node_count
        );
        println!("╚══════════════════════════════════════════════════════════════════════╝\n");
    }
}

fn per_sec(count: usize, duration: Duration) -> f64 {
    let secs = duration.as_secs_f64();
    if secs <= 0.0 {
        0.0
    } else {
        count as f64 / secs
    }
}

// OS specific memory query for peak RSS.
// Returns `None` when the counter is unavailable or the platform is unsupported.
#[cfg(windows)]
pub fn get_peak_rss_bytes() -> Option<usize> {
    #[repr(C)]
    struct PROCESS_MEMORY_COUNTERS {
        cb: u32,
        page_fault_count: u32,
        peak_working_set_size: usize,
        working_set_size: usize,
        quota_peak_paged_pool_usage: usize,
        quota_paged_pool_usage: usize,
        quota_peak_non_paged_pool_usage: usize,
        quota_non_paged_pool_usage: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
    }

    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut std::ffi::c_void;
        fn K32GetProcessMemoryInfo(
            process: *mut std::ffi::c_void,
            pmc: *mut PROCESS_MEMORY_COUNTERS,
            cb: u32,
        ) -> i32;
    }

    unsafe {
        let mut counters: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
        counters.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        let proc = GetCurrentProcess();
        if K32GetProcessMemoryInfo(proc, &mut counters, counters.cb) != 0 {
            Some(counters.peak_working_set_size)
        } else {
            None
        }
    }
}

#[cfg(unix)]
pub fn get_peak_rss_bytes() -> Option<usize> {
    unsafe extern "C" {
        fn getrusage(who: i32, usage: *mut libc_rusage) -> i32;
    }

    #[repr(C)]
    struct libc_rusage {
        ru_utime: [usize; 2],
        ru_stime: [usize; 2],
        ru_maxrss: usize,
        ru_ixrss: usize,
        ru_idrss: usize,
        ru_isrss: usize,
        ru_minflt: usize,
        ru_majflt: usize,
        ru_nswap: usize,
        ru_inblock: usize,
        ru_oublock: usize,
        ru_msgsnd: usize,
        ru_msgrcv: usize,
        ru_nsignals: usize,
        ru_nvcsw: usize,
        ru_nivcsw: usize,
    }

    unsafe {
        let mut usage: libc_rusage = std::mem::zeroed();
        if getrusage(0, &mut usage) == 0 {
            #[cfg(target_os = "macos")]
            {
                Some(usage.ru_maxrss)
            }
            #[cfg(not(target_os = "macos"))]
            {
                Some(usage.ru_maxrss * 1024)
            }
        } else {
            None
        }
    }
}

#[cfg(not(any(windows, unix)))]
pub fn get_peak_rss_bytes() -> Option<usize> {
    None
}

// Executes full compiler pipeline while recording telemetry for each stage
pub fn profile_compiler_pipeline(source: &str) -> (ProfileMetrics, String) {
    let (metrics, emitted, _diagnostics) = profile_compiler_pipeline_detailed(source);
    (metrics, emitted)
}

/// Runs the full pipeline, returning metrics, emitted code, and collected diagnostics.
pub fn profile_compiler_pipeline_detailed(
    source: &str,
) -> (ProfileMetrics, String, DiagnosticsBag) {
    let total_start = Instant::now();
    let mut diagnostics = DiagnosticsBag::new();

    // 1. Lexing
    let lex_start = Instant::now();
    let mut lexer = Lexer::new(source);
    lexer.skip_trivia = true;
    let mut tokens = Vec::with_capacity(1024);
    loop {
        let tok = lexer.next_token();
        if tok.kind == TokenKind::Eof {
            break;
        }
        tokens.push(tok);
    }
    let lex_duration = lex_start.elapsed();
    diagnostics.merge(&lexer.take_diagnostics());

    // 2. Parsing
    let parse_start = Instant::now();
    let mut interner = StringInterner::new();
    let mut arena = AstArena::new();
    let mut parser = Parser::new(&tokens, source);
    let root = parser.parse_program(&mut interner, &mut arena);
    let parse_duration = parse_start.elapsed();
    diagnostics.merge(&parser.take_diagnostics());

    // 3. Binding
    let bind_start = Instant::now();
    let mut binder = Binder::new();
    binder.bind_program(root, &arena);
    let bind_duration = bind_start.elapsed();
    diagnostics.merge(&binder.take_diagnostics());

    // 4. Type Checking
    let check_start = Instant::now();
    let mut checker = TypeChecker::new();
    checker.check_node(root, &arena);
    let check_duration = check_start.elapsed();
    diagnostics.merge(&checker.take_diagnostics());

    // 5. Code Emission
    let emit_start = Instant::now();
    let mut emitter = Emitter::new();
    let emitted = emitter.emit_program(root, &arena, &interner);
    let emit_duration = emit_start.elapsed();
    diagnostics.merge(&emitter.take_diagnostics());

    let total_duration = total_start.elapsed();
    let peak_rss_bytes = get_peak_rss_bytes();

    let metrics = ProfileMetrics {
        source_bytes: source.len(),
        lex_duration,
        token_count: tokens.len(),
        parse_duration,
        node_count: arena.len(),
        bind_duration,
        symbol_count: binder.symbols.len(),
        scope_count: binder.scopes.len(),
        check_duration,
        emit_duration,
        emit_bytes: emitted.len(),
        total_duration,
        peak_rss_bytes,
        diagnostic_count: diagnostics.len(),
        error_count: diagnostics.error_count(),
        warning_count: diagnostics.warning_count(),
        interner_entries: interner.len(),
        arena_capacity: arena.capacity(),
    };

    (metrics, emitted, diagnostics)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_profile_pipeline_measures_metrics() {
        let src = "const x = 10; const y = 20; const z = x + y;";
        let (metrics, emitted) = profile_compiler_pipeline(src);

        assert_eq!(metrics.source_bytes, src.len());
        assert!(metrics.token_count > 0);
        assert!(metrics.node_count > 0);
        assert!(metrics.symbol_count > 0);
        assert!(!emitted.is_empty());
        assert!(metrics.interner_entries > 0);
        assert!(metrics.arena_capacity >= metrics.node_count);
        if cfg!(any(windows, unix)) {
            assert!(matches!(metrics.peak_rss_bytes, Some(bytes) if bytes > 0));
        }
    }

    #[test]
    fn test_dashboard_does_not_panic() {
        let src = "const foo = 42;";
        let (metrics, _) = profile_compiler_pipeline(src);
        // Ensure printing dashboard functions without arithmetic errors / div-by-zero
        metrics.print_dashboard();
    }

    #[test]
    fn test_profile_json_has_machine_readable_fields() {
        let src = "const x = 10; const y = \"s\" - 1;";
        let (metrics, _, diagnostics) = profile_compiler_pipeline_detailed(src);
        assert!(!diagnostics.is_empty());
        let json = metrics.to_json();
        for key in [
            "\"source_bytes\":",
            "\"tokens\":",
            "\"ast_nodes\":",
            "\"symbols\":",
            "\"scopes\":",
            "\"lex_ms\":",
            "\"parse_ms\":",
            "\"bind_ms\":",
            "\"check_ms\":",
            "\"emit_ms\":",
            "\"total_ms\":",
            "\"peak_rss_bytes\":",
            "\"diagnostics\":",
            "\"errors\":",
            "\"warnings\":",
            "\"tokens_per_sec\":",
            "\"nodes_per_sec\":",
            "\"mb_per_sec\":",
        ] {
            assert!(json.contains(key), "missing {key} in {json}");
        }
        assert!(json.contains("\"peak_rss_available\":true") || json.contains("\"peak_rss_bytes\":null"));
        assert!(json.ends_with('}'));
    }
}
