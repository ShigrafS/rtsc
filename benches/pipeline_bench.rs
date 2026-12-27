use criterion::{black_box, criterion_group, criterion_main, BenchmarkId, Criterion, Throughput};
use rtsc::ast::AstArena;
use rtsc::binder::Binder;
use rtsc::checker::TypeChecker;
use rtsc::emitter::Emitter;
use rtsc::fixtures::{representative_workloads, scaling_workloads};
use rtsc::interner::StringInterner;
use rtsc::lexer::{Lexer, Token, TokenKind};
use rtsc::parser::Parser;

// Helper to pre-lex tokens for parser/binder/checker phase benchmarks
fn tokenize_all(src: &str) -> Vec<Token> {
    let mut lexer = Lexer::new(src);
    lexer.skip_trivia = true;
    let mut tokens = Vec::new();
    loop {
        let tok = lexer.next_token();
        if tok.kind == TokenKind::Eof {
            break;
        }
        tokens.push(tok);
    }
    tokens
}

fn bench_pipeline_phases(c: &mut Criterion) {
    let workloads = representative_workloads();

    for fixture in &workloads {
        let src = &fixture.source;
        let name = fixture.name;
        let tokens = tokenize_all(src);

        let mut group = c.benchmark_group(format!("pipeline_phases/{}", name));
        group.throughput(Throughput::Bytes(src.len() as u64));

        group.bench_function("lex", |b| {
            b.iter(|| {
                let mut lexer = Lexer::new(black_box(src));
                lexer.skip_trivia = true;
                let mut count = 0;
                loop {
                    let tok = lexer.next_token();
                    if tok.kind == TokenKind::Eof {
                        break;
                    }
                    count += 1;
                }
                count
            });
        });

        group.bench_function("parse", |b| {
            b.iter(|| {
                let mut interner = StringInterner::new();
                let mut arena = AstArena::new();
                let mut parser = Parser::new(black_box(&tokens), black_box(src));
                parser.parse_program(&mut interner, &mut arena)
            });
        });

        let mut interner_base = StringInterner::new();
        let mut arena_base = AstArena::new();
        let mut parser = Parser::new(&tokens, src);
        let root = parser.parse_program(&mut interner_base, &mut arena_base);

        group.bench_function("bind", |b| {
            b.iter(|| {
                let mut binder = Binder::new();
                binder.bind_program(black_box(root), black_box(&arena_base));
                binder
            });
        });

        group.bench_function("check", |b| {
            b.iter(|| {
                let mut checker = TypeChecker::new();
                checker.check_node(black_box(root), black_box(&arena_base))
            });
        });

        group.bench_function("emit", |b| {
            b.iter(|| {
                let mut emitter = Emitter::new();
                emitter.emit_program(
                    black_box(root),
                    black_box(&arena_base),
                    black_box(&interner_base),
                )
            });
        });

        group.bench_function("full_clean_build", |b| {
            b.iter(|| {
                let mut lexer = Lexer::new(black_box(src));
                lexer.skip_trivia = true;
                let mut tokens = Vec::new();
                loop {
                    let tok = lexer.next_token();
                    if tok.kind == TokenKind::Eof {
                        break;
                    }
                    tokens.push(tok);
                }

                let mut interner = StringInterner::new();
                let mut arena = AstArena::new();
                let mut parser = Parser::new(&tokens, src);
                let root = parser.parse_program(&mut interner, &mut arena);

                let mut binder = Binder::new();
                binder.bind_program(root, &arena);

                let mut checker = TypeChecker::new();
                checker.check_node(root, &arena);

                let mut emitter = Emitter::new();
                emitter.emit_program(root, &arena, &interner)
            });
        });

        group.finish();
    }
}

fn bench_pipeline_scales(c: &mut Criterion) {
    let mut group = c.benchmark_group("compiler_workload_scales");
    group.sample_size(10);

    for fixture in scaling_workloads() {
        let src = fixture.source;
        group.throughput(Throughput::Bytes(src.len() as u64));
        group.bench_with_input(
            BenchmarkId::new("full_build", fixture.name),
            &src,
            |b, input| {
                b.iter(|| {
                    let mut lexer = Lexer::new(black_box(input));
                    lexer.skip_trivia = true;
                    let mut tokens = Vec::new();
                    loop {
                        let tok = lexer.next_token();
                        if tok.kind == TokenKind::Eof {
                            break;
                        }
                        tokens.push(tok);
                    }

                    let mut interner = StringInterner::new();
                    let mut arena = AstArena::new();
                    let mut parser = Parser::new(&tokens, input);
                    let root = parser.parse_program(&mut interner, &mut arena);

                    let mut binder = Binder::new();
                    binder.bind_program(root, &arena);

                    let mut checker = TypeChecker::new();
                    checker.check_node(root, &arena);

                    let mut emitter = Emitter::new();
                    emitter.emit_program(root, &arena, &interner)
                });
            },
        );
    }

    group.finish();
}

criterion_group!(benches, bench_pipeline_phases, bench_pipeline_scales);
criterion_main!(benches);
