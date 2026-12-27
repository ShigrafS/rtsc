// Diagnostic snapshot tests. Each fixture directory contains an `input.ts` and
// an `expected.txt`. Changes to user-facing diagnostic output become visible
// and reviewable as diffs.
//
// To accept intentional output changes, run:
//   UPDATE_SNAPSHOTS=1 cargo test --test diagnostics_snapshots

use std::fs;
use std::path::{Path, PathBuf};

use rtsc::ast::AstArena;
use rtsc::binder::Binder;
use rtsc::checker::TypeChecker;
use rtsc::diagnostics::DiagnosticsBag;
use rtsc::interner::StringInterner;
use rtsc::lexer::{Lexer, TokenKind};
use rtsc::parser::Parser;

fn render_diagnostics(source: &str, display_name: &str) -> String {
    let mut bag = DiagnosticsBag::new();

    let mut lexer = Lexer::new(source);
    lexer.skip_trivia = true;
    let mut tokens = Vec::new();
    loop {
        let tok = lexer.next_token();
        if tok.kind == TokenKind::Eof {
            break;
        }
        tokens.push(tok);
    }
    bag.merge(&lexer.take_diagnostics());

    let mut interner = StringInterner::new();
    let mut arena = AstArena::new();
    let mut parser = Parser::new(&tokens, source);
    let root = parser.parse_program(&mut interner, &mut arena);
    bag.merge(&parser.take_diagnostics());

    let mut binder = Binder::new();
    binder.bind_program(root, &arena);
    bag.merge(&binder.take_diagnostics());

    let mut checker = TypeChecker::new();
    checker.check_node(root, &arena);
    bag.merge(&checker.take_diagnostics());

    bag.format_all(source, display_name, Some(&interner))
}

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("diagnostics")
}

#[test]
fn diagnostic_snapshots() {
    let dir = fixtures_dir();
    let update = std::env::var("UPDATE_SNAPSHOTS").is_ok();
    let mut case_dirs: Vec<PathBuf> = fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("cannot read {}: {}", dir.display(), e))
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|path| path.is_dir())
        .collect();
    case_dirs.sort();
    assert!(!case_dirs.is_empty(), "no diagnostic snapshot fixtures found");

    let mut checked = 0usize;
    for case_dir in case_dirs {
        let case_name = case_dir
            .file_name()
            .and_then(|n| n.to_str())
            .expect("valid case name");
        let input_path = case_dir.join("input.ts");
        let expected_path = case_dir.join("expected.txt");
        let source = fs::read_to_string(&input_path)
            .unwrap_or_else(|e| panic!("cannot read {}: {}", input_path.display(), e));
        let display_name = format!("{}.ts", case_name);
        let actual = render_diagnostics(&source, &display_name);

        if update {
            fs::write(&expected_path, &actual)
                .unwrap_or_else(|e| panic!("cannot write {}: {}", expected_path.display(), e));
            continue;
        }

        let expected = fs::read_to_string(&expected_path)
            .unwrap_or_else(|e| panic!("cannot read {}: {}", expected_path.display(), e))
            .replace("\r\n", "\n");
        assert_eq!(
            actual, expected,
            "diagnostic snapshot mismatch for {} (run UPDATE_SNAPSHOTS=1 to update)\n",
            case_name
        );
        checked += 1;
    }

    if !update {
        assert!(checked > 0);
    }
}

#[test]
fn snapshot_compiler_reports_multiple_diagnostics() {
    let source = "const a = 0x;\nconst b = \"unterminated\nconst a = 1;";
    let output = render_diagnostics(source, "multi.ts");
    assert!(output.contains("TS1006"), "{}", output);
    assert!(output.contains("TS1002"), "{}", output);
    assert!(output.contains("TS3001"), "{}", output);
}
