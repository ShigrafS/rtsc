use std::env;
use std::fs;
use std::time::Instant;

use rtsc::ast::AstArena;
use rtsc::binder::Binder;
use rtsc::checker::TypeChecker;
use rtsc::diagnostics::DiagnosticsBag;
use rtsc::emitter::Emitter;
use rtsc::fuzz::DifferentialFuzzer;
use rtsc::interner::StringInterner;
use rtsc::lexer::{Lexer, TokenKind};
use rtsc::parser::Parser;

fn format_arg(args: &[String]) -> &str {
    for i in 0..args.len() {
        if args[i] == "--format" {
            return args.get(i + 1).map(|s| s.as_str()).unwrap_or("text");
        }
        if let Some(value) = args[i].strip_prefix("--format=") {
            return value;
        }
    }
    "text"
}

fn flag_value<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    for i in 0..args.len() {
        if args[i] == flag {
            return args.get(i + 1).map(|s| s.as_str());
        }
        if let Some(value) = args[i].strip_prefix(flag).and_then(|rest| rest.strip_prefix('=')) {
            return Some(value);
        }
    }
    None
}

fn json_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn positional_arg(args: &[String], start: usize) -> Option<&str> {
    let mut i = start;
    while i < args.len() {
        let arg = args[i].as_str();
        if matches!(
            arg,
            "--format" | "--seed" | "--fixture" | "--corpus-dir" | "--target" | "--iterations"
        ) {
            i += 2;
            continue;
        }
        if arg.starts_with("--") {
            i += 1;
            continue;
        }
        return Some(arg);
    }
    None
}

fn main() {
    let args: Vec<String> = env::args().collect();
    let command = args.get(1).map(|s| s.as_str()).unwrap_or("help");
    let format = format_arg(&args);

    match command {
        "check" | "build" => {
            let file_path = positional_arg(&args, 2).unwrap_or("src/index.ts");
            let source = match fs::read_to_string(file_path) {
                Ok(content) => content,
                Err(_) => {
                    // Fallback to sample TS source if file does not exist yet
                    "const x = 42; const y = x + 10;".to_string()
                }
            };

            let start = Instant::now();
            let mut diagnostics = DiagnosticsBag::new();

            let mut lexer = Lexer::new(&source);
            lexer.skip_trivia = true;
            let mut tokens = Vec::new();
            loop {
                let tok = lexer.next_token();
                if tok.kind == TokenKind::Eof {
                    break;
                }
                tokens.push(tok);
            }
            diagnostics.merge(&lexer.take_diagnostics());

            let mut interner = StringInterner::new();
            let mut arena = AstArena::new();
            let mut parser = Parser::new(&tokens, &source);
            let root = parser.parse_program(&mut interner, &mut arena);
            diagnostics.merge(&parser.take_diagnostics());

            let mut binder = Binder::new();
            binder.bind_program(root, &arena);
            diagnostics.merge(&binder.take_diagnostics());

            let mut checker = TypeChecker::new();
            checker.check_node(root, &arena);
            diagnostics.merge(&checker.take_diagnostics());

            let mut emitter = Emitter::new();
            let emitted = emitter.emit_program(root, &arena, &interner);

            let elapsed = start.elapsed();
            if format == "json" {
                let mut json = diagnostics.render_json(&source, file_path, Some(&interner));
                if command == "build" && json.ends_with('}') {
                    json.pop();
                    json.push_str(&format!(",\"emitted\":{}", json_escape(&emitted)));
                    json.push('}');
                }
                println!("{}", json);
            } else {
                if !diagnostics.is_empty() {
                    eprint!(
                        "{}",
                        diagnostics.format_all(&source, file_path, Some(&interner))
                    );
                }
                println!(
                    "⚡ [rtsc] Compiled {} tokens ({} bytes) in {:?}",
                    tokens.len(),
                    source.len(),
                    elapsed
                );
                if command == "build" {
                    println!("--- Emitted Output ---\n{}", emitted);
                }
            }
            if diagnostics.has_errors() {
                std::process::exit(1);
            }
        }
        "fuzz" => {
            let iters: usize = flag_value(&args, "--iterations")
                .or_else(|| positional_arg(&args, 2))
                .and_then(|s| s.parse().ok())
                .unwrap_or(100);
            let seed: u64 = flag_value(&args, "--seed")
                .and_then(|s| s.parse().ok())
                .unwrap_or(1234567);
            let target = match flag_value(&args, "--target") {
                Some(name) => match rtsc::fuzz::FuzzTarget::from_name(name) {
                    Some(target) => Some(target),
                    None => {
                        eprintln!("Unknown fuzz target '{}'", name);
                        std::process::exit(2);
                    }
                },
                None => None,
            };
            let mut fuzzer = DifferentialFuzzer::new();
            if let Some(dir) = flag_value(&args, "--corpus-dir") {
                fuzzer = DifferentialFuzzer::with_corpus_dir(dir);
            }

            if format != "json" {
                println!(
                    "🔥 Running differential fuzzing & invariant testbed ({} iterations, seed {})...",
                    iters, seed
                );
            }
            let result = match target {
                Some(target) => fuzzer.run_target_suite(target, iters, seed),
                None => fuzzer.run_fuzz_suite_detailed(iters, seed),
            };
            match result {
                Ok(summary) => {
                    if format == "json" {
                        println!(
                            "{{\"iterations\":{},\"seed\":{},\"total_bytes\":{},\"total_tokens\":{},\"corpus_cases\":{},\"duration_ms\":{:.3},\"passed\":true}}",
                            summary.iterations,
                            seed,
                            summary.total_bytes,
                            summary.total_tokens,
                            summary.corpus_cases,
                            summary.duration.as_secs_f64() * 1000.0
                        );
                    } else {
                        println!(
                            "✅ All {} fuzzing iterations passed cleanly in {:?}!",
                            summary.iterations, summary.duration
                        );
                        println!(
                            "   Verified {} tokens across {} bytes ({:.1} MB/s throughput, {} corpus files)",
                            summary.total_tokens,
                            summary.total_bytes,
                            (summary.total_bytes as f64 / (1024.0 * 1024.0))
                                / summary.duration.as_secs_f64().max(0.000001),
                            summary.corpus_cases
                        );
                    }
                }
                Err(failure) => {
                    let minimized = fuzzer.minimize_failure(&failure);
                    let mut saved_failure = failure.clone();
                    saved_failure.input = minimized.clone();
                    if format == "json" {
                        println!(
                            "{{\"passed\":false,\"seed\":{},\"target\":\"{}\",\"message\":{},\"minimized\":{}}}",
                            failure.seed,
                            failure.target.name(),
                            json_escape(&failure.message),
                            json_escape(&minimized)
                        );
                    } else {
                        eprintln!("❌ Fuzz failure detected: {}", failure);
                        eprintln!("   Reproduce with: rtsc fuzz --target {} --seed {}", failure.target.name(), failure.seed);
                        eprintln!("   Minimized input:\n{}", minimized);
                    }
                    if args.iter().any(|a| a == "--save-failure") {
                        match fuzzer.save_reproducer(&saved_failure, &rtsc::fuzz::default_regressions_dir()) {
                            Ok(path) => eprintln!("   Saved reproducer to {}", path.display()),
                            Err(err) => eprintln!("   Could not save reproducer: {}", err),
                        }
                    }
                    std::process::exit(1);
                }
            }
        }
        "profile" => {
            let fixture_name = flag_value(&args, "--fixture");
            let (source, label) = if let Some(name) = fixture_name {
                match rtsc::fixtures::representative_workloads()
                    .into_iter()
                    .chain(rtsc::fixtures::scaling_workloads())
                    .find(|fixture| fixture.name == name)
                {
                    Some(fixture) => (fixture.source, Some(fixture.name)),
                    None => {
                        eprintln!("Unknown fixture '{}'", name);
                        std::process::exit(2);
                    }
                }
            } else {
                let file_path = positional_arg(&args, 2).unwrap_or("src/index.ts");
                let source = match fs::read_to_string(file_path) {
                    Ok(content) => content,
                    Err(_) => {
                        // Fallback to synthetic multi-statement TS source for profiling demo
                        let mut s = String::new();
                        for i in 0..500 {
                            s.push_str(&format!("const item_{} = {} + {};\n", i, i, i * 2));
                        }
                        s
                    }
                };
                (source, None)
            };
            let (metrics, _) = rtsc::telemetry::profile_compiler_pipeline(&source);
            if format == "json" {
                let mut json = metrics.to_json();
                if let Some(label) = label {
                    if json.ends_with('}') {
                        json.pop();
                        json.push_str(&format!(",\"workload\":\"{}\"}}", label));
                    }
                }
                println!("{}", json);
            } else {
                println!(
                    "📊 Profiling compiler pipeline across {} bytes of TypeScript...",
                    source.len()
                );
                metrics.print_dashboard();
            }
        }
        _ => {
            println!("⚡ rtsc - Rust TypeScript Compiler");
            println!("Usage:");
            println!("  rtsc check [file.ts] [--format json]    Run type checking pipeline");
            println!("  rtsc build [file.ts] [--format json]    Compile and emit JS output");
            println!("  rtsc profile [file.ts] [--format json]  Profile pipeline stages and memory");
            println!("  rtsc fuzz [iterations]                  Run differential fuzzing suite");
        }
    }
}
