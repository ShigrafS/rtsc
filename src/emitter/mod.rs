// JavaScript and D.TS Emitter / Code Generator module.

use crate::ast::{AstArena, NodeId, NodeKind};
use crate::diagnostics::{codes, DiagnosticKind, DiagnosticsBag};
use crate::interner::StringInterner;

#[derive(Default)]
pub struct Emitter {
    output: String,
    diagnostics: DiagnosticsBag,
}

impl Emitter {
    pub fn new() -> Self {
        Self {
            output: String::with_capacity(1024),
            diagnostics: DiagnosticsBag::new(),
        }
    }

    /// Structured emission diagnostics collected while generating output.
    #[inline]
    pub fn diagnostics(&self) -> &DiagnosticsBag {
        &self.diagnostics
    }

    #[inline]
    pub fn diagnostics_mut(&mut self) -> &mut DiagnosticsBag {
        &mut self.diagnostics
    }

    pub fn take_diagnostics(&mut self) -> DiagnosticsBag {
        std::mem::take(&mut self.diagnostics)
    }

    #[inline]
    pub fn has_errors(&self) -> bool {
        self.diagnostics.has_errors()
    }

    pub fn emit_program(&mut self, root: NodeId, arena: &AstArena, interner: &StringInterner) -> String {
        self.output.clear();
        if root == NodeId::DUMMY {
            return self.output.clone();
        }

        let hot = arena.get_hot(root);
        if hot.kind == NodeKind::Program {
            let mut curr = hot.child_a;
            while curr != NodeId::DUMMY {
                self.emit_node(curr, arena, interner);
                self.output.push('\n');
                curr = arena.get_cold(curr).next_stmt;
            }
        } else {
            self.diagnostics.error(
                codes::EMIT_ERROR,
                arena.get_cold(root).span,
                DiagnosticKind::InvalidStatement("emission root must be a program"),
            );
        }
        self.output.clone()
    }

    fn emit_node(&mut self, node: NodeId, arena: &AstArena, interner: &StringInterner) {
        if node == NodeId::DUMMY {
            return;
        }

        let hot = arena.get_hot(node);
        match hot.kind {
            NodeKind::VariableDecl => {
                self.output.push_str("const ");
                if let Some(name) = interner.resolve(hot.name) {
                    self.output.push_str(name);
                } else {
                    self.diagnostics.error(
                        codes::EMIT_ERROR,
                        arena.get_cold(node).span,
                        DiagnosticKind::InvalidDeclaration("unresolved variable name"),
                    );
                }
                if hot.child_b != NodeId::DUMMY {
                    self.output.push_str(" = ");
                    self.emit_node(hot.child_b, arena, interner);
                }
                self.output.push(';');
            }
            NodeKind::NumericLiteral
            | NodeKind::StringLiteral
            | NodeKind::RegularExpressionLiteral
            | NodeKind::Identifier => {
                if let Some(val) = interner.resolve(hot.name) {
                    self.output.push_str(val);
                }
            }
            NodeKind::TemplateLiteral => {
                if let Some(val) = interner.resolve(hot.name) {
                    self.output.push_str(val);
                }
                self.emit_node(hot.child_a, arena, interner);
                self.emit_node(hot.child_b, arena, interner);
            }
            NodeKind::BinaryExpr | NodeKind::AssignmentExpr => {
                self.emit_node(hot.child_a, arena, interner);
                self.output.push_str(operator_text(hot.op));
                self.emit_node(hot.child_b, arena, interner);
            }
            NodeKind::ExprStmt => {
                self.emit_node(hot.child_a, arena, interner);
                self.output.push(';');
            }
            _ => {}
        }
    }
}

fn operator_text(op: crate::lexer::TokenKind) -> &'static str {
    use crate::lexer::TokenKind;

    match op {
        TokenKind::Minus => " - ",
        TokenKind::LessThanLessThan => " << ",
        TokenKind::GreaterThanGreaterThan => " >> ",
        TokenKind::GreaterThanGreaterThanGreaterThan => " >>> ",
        TokenKind::Equals => " = ",
        TokenKind::PlusEquals => " += ",
        TokenKind::MinusEquals => " -= ",
        TokenKind::AsteriskEquals => " *= ",
        TokenKind::AsteriskAsteriskEquals => " **= ",
        TokenKind::SlashEquals => " /= ",
        TokenKind::PercentEquals => " %= ",
        TokenKind::LessThanLessThanEquals => " <<= ",
        TokenKind::GreaterThanGreaterThanEquals => " >>= ",
        TokenKind::GreaterThanGreaterThanGreaterThanEquals => " >>>= ",
        TokenKind::AmpersandEquals => " &= ",
        TokenKind::BarEquals => " |= ",
        TokenKind::CaretEquals => " ^= ",
        TokenKind::QuestionQuestionEquals => " ??= ",
        _ => " + ",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::{Lexer, TokenKind};
    use crate::parser::Parser;

    #[test]
    fn test_emitter_simple_const() {
        let code = "const foo = 42;";
        let mut lexer = Lexer::new(code);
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
        let mut parser = Parser::new(&tokens, code);

        let root = parser.parse_program(&mut interner, &mut arena);
        let mut emitter = Emitter::new();
        let emitted = emitter.emit_program(root, &mut arena, &interner);

        assert!(emitted.contains("const foo = 42;"));
    }

    fn emit_single(code: &str) -> String {
        let mut lexer = Lexer::new(code);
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
        let mut parser = Parser::new(&tokens, code);
        let root = parser.parse_program(&mut interner, &mut arena);
        let mut emitter = Emitter::new();
        emitter.emit_program(root, &arena, &interner)
    }

    #[test]
    fn test_emitter_literals_and_templates() {
        assert!(emit_single("const s = 'hi';").contains("const s = 'hi';"));
        assert!(emit_single("const r = /a+/g;").contains("const r = /a+/g;"));
        assert!(
            emit_single("const t = `a${x}b${y}c`;")
                .contains("const t = `a${x}b${y}c`;")
        );
    }

    #[test]
    fn test_emitter_binary_operators() {
        assert!(emit_single("const x = a << b + c;").contains("const x = a << b + c;"));
        assert!(emit_single("const x = a - b >>> c;").contains("const x = a - b >>> c;"));
    }

    #[test]
    fn test_emitter_assignment_expressions() {
        assert!(emit_single("x += 1;").contains("x += 1;"));
        assert!(emit_single("x <<= 2;").contains("x <<= 2;"));
        assert!(emit_single("const y = x = 2;").contains("const y = x = 2;"));
    }

    #[test]
    fn test_emitter_emits_all_program_statements() {
        let emitted = emit_single("const a = 1; const b = a + 2; a + b;");
        assert_eq!(emitted, "const a = 1;\nconst b = a + 2;\na + b;\n");
    }

    #[test]
    fn test_emitter_emits_diagnostic_for_invalid_root() {
        let mut arena = AstArena::new();
        let node = arena.alloc(
            crate::ast::HotNode::new(
                NodeKind::NumericLiteral,
                NodeId::DUMMY,
                NodeId::DUMMY,
                crate::interner::NameId::EMPTY,
            ),
            crate::ast::ColdNode::new(crate::span::Span::new(0, 1)),
        );
        let mut interner = StringInterner::new();
        let mut emitter = Emitter::new();
        emitter.emit_program(node, &arena, &mut interner);
        assert!(emitter
            .diagnostics()
            .iter()
            .any(|d| d.code == crate::diagnostics::codes::EMIT_ERROR));
    }
}
