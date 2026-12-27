// Cursor-based parser operating over compact token slice.
// Pushes nodes into AstArena without heap allocation per AST node.

use crate::ast::{AstArena, ColdNode, HotNode, NodeId, NodeKind};
use crate::diagnostics::{codes, DiagnosticKind, DiagnosticsBag};
use crate::interner::StringInterner;
use crate::lexer::{Token, TokenKind};
use crate::span::Span;

pub struct Parser<'a> {
    tokens: &'a [Token],
    src: &'a str,
    pos: u32,
    pending: [Token; 3],
    pending_len: u8,
    diagnostics: DiagnosticsBag,
}

impl<'a> Parser<'a> {
    pub fn new(tokens: &'a [Token], src: &'a str) -> Self {
        Self {
            tokens,
            src,
            pos: 0,
            pending: [Token::new(TokenKind::Unknown, 0, 0); 3],
            pending_len: 0,
            diagnostics: DiagnosticsBag::new(),
        }
    }

    /// Structured syntax diagnostics collected while parsing.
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

    fn peek_span(&self) -> Span {
        if self.pending_len > 0 {
            let tok = self.pending[0];
            return Span::new(tok.start, tok.end);
        }
        if (self.pos as usize) < self.tokens.len() {
            let tok = self.tokens[self.pos as usize];
            return Span::new(tok.start, tok.end);
        }
        let end = self.src.len() as u32;
        Span::new(end, end)
    }

    fn emit_unexpected_token(&mut self, expected: &'static str) {
        let kind = self.peek();
        let span = self.peek_span();
        if kind == TokenKind::Eof {
            self.diagnostics.error(
                codes::UNEXPECTED_EOF,
                span,
                DiagnosticKind::UnexpectedEof { expected },
            );
        } else {
            self.diagnostics.error(
                codes::UNEXPECTED_TOKEN,
                span,
                DiagnosticKind::UnexpectedToken {
                    expected,
                    found: describe_token(kind),
                },
            );
        }
    }

    #[inline(always)]
    pub fn peek(&self) -> TokenKind {
        if self.pending_len > 0 {
            return self.pending[0].kind;
        }
        if (self.pos as usize) < self.tokens.len() {
            self.tokens[self.pos as usize].kind
        } else {
            TokenKind::Eof
        }
    }

    #[inline(always)]
    pub fn bump(&mut self) -> Token {
        if self.pending_len > 0 {
            let tok = self.pending[0];
            let len = self.pending_len as usize;
            for i in 1..len {
                self.pending[i - 1] = self.pending[i];
            }
            self.pending_len -= 1;
            return tok;
        }
        if (self.pos as usize) < self.tokens.len() {
            let tok = self.tokens[self.pos as usize];
            self.pos += 1;
            tok
        } else {
            let end = self.src.len() as u32;
            Token::new(TokenKind::Eof, end, end)
        }
    }

    fn queue_token(&mut self, tok: Token) {
        if (self.pending_len as usize) < self.pending.len() {
            self.pending[self.pending_len as usize] = tok;
            self.pending_len += 1;
        }
    }

    pub fn parse_program(&mut self, interner: &mut StringInterner, arena: &mut AstArena) -> NodeId {
        let start_pos = if let Some(first) = self.tokens.first() {
            first.start
        } else {
            0
        };

        let mut first_stmt = NodeId::DUMMY;
        let mut last_stmt = NodeId::DUMMY;

        while self.peek() != TokenKind::Eof {
            let stmt_id = self.parse_statement(interner, arena);
            if first_stmt == NodeId::DUMMY {
                first_stmt = stmt_id;
            } else {
                arena.link_next_stmt(last_stmt, stmt_id);
            }
            last_stmt = stmt_id;
        }

        let end_pos = if self.pos > 0 && (self.pos as usize - 1) < self.tokens.len() {
            self.tokens[self.pos as usize - 1].end
        } else {
            self.src.len() as u32
        };

        arena.alloc(
            HotNode::new(NodeKind::Program, first_stmt, last_stmt, crate::interner::NameId::EMPTY),
            ColdNode::new(Span::new(start_pos, end_pos)),
        )
    }

    fn parse_statement(&mut self, interner: &mut StringInterner, arena: &mut AstArena) -> NodeId {
        match self.peek() {
            TokenKind::Const | TokenKind::Let | TokenKind::Var => self.parse_variable_declaration(interner, arena),
            _ => self.parse_expression_statement(interner, arena),
        }
    }

    fn parse_variable_declaration(&mut self, interner: &mut StringInterner, arena: &mut AstArena) -> NodeId {
        let kw_tok = self.bump(); // const / let / var
        if self.peek() != TokenKind::Identifier {
            self.emit_unexpected_token("identifier");
        }
        let ident_tok = self.bump();
        let ident_text = ident_tok.span_text(self.src);
        let name_id = interner.intern(ident_text);

        let ident_node = arena.alloc(
            HotNode::new(NodeKind::Identifier, NodeId::DUMMY, NodeId::DUMMY, name_id),
            ColdNode::new(Span::new(ident_tok.start, ident_tok.end)),
        );

        if self.peek() == TokenKind::Colon {
            self.bump();
            self.parse_type();
        }

        let mut init_node = NodeId::DUMMY;
        if self.peek() == TokenKind::Equals {
            self.bump();
            init_node = self.parse_expression(interner, arena);
        }

        if self.peek() == TokenKind::Semicolon {
            self.bump();
        }

        let end_pos = if init_node != NodeId::DUMMY {
            arena.get_cold(init_node).span.end
        } else {
            ident_tok.end
        };

        arena.alloc(
            HotNode::new(NodeKind::VariableDecl, ident_node, init_node, name_id),
            ColdNode::new(Span::new(kw_tok.start, end_pos)),
        )
    }

    fn parse_expression_statement(&mut self, interner: &mut StringInterner, arena: &mut AstArena) -> NodeId {
        let expr = self.parse_expression(interner, arena);
        if self.peek() == TokenKind::Semicolon {
            self.bump();
        }
        let cold_span = arena.get_cold(expr).span;
        arena.alloc(
            HotNode::new(NodeKind::ExprStmt, expr, NodeId::DUMMY, crate::interner::NameId::EMPTY),
            ColdNode::new(cold_span),
        )
    }

    // Consumes a type reference. Types are not stored in the AST yet.
    fn parse_type(&mut self) {
        if !self.consume_type_name() {
            self.emit_unexpected_token("type");
            return;
        }
        if self.peek() == TokenKind::LessThan {
            self.bump();
            loop {
                self.parse_type();
                if self.peek() == TokenKind::Comma {
                    self.bump();
                    continue;
                }
                break;
            }
            if !self.consume_type_close() {
                let kind = self.peek();
                let span = self.peek_span();
                if kind == TokenKind::Eof {
                    self.diagnostics.error(
                        codes::UNEXPECTED_EOF,
                        span,
                        DiagnosticKind::UnexpectedEof { expected: ">" },
                    );
                } else {
                    self.diagnostics.error(
                        codes::MISSING_DELIMITER,
                        span,
                        DiagnosticKind::MissingDelimiter { expected: ">" },
                    );
                }
            }
        }
    }

    // Consumes one closing `>` for a generic argument list. A `>>`, `>>>`,
    // `>=`, `>>=`, or `>>>=` token can contain closing `>` characters and the
    // start of an assignment, so the remaining tokens are queued for the outer
    // lists and the declaration.
    fn consume_type_close(&mut self) -> bool {
        match self.peek() {
            TokenKind::GreaterThan => {
                self.bump();
                true
            }
            TokenKind::GreaterThanGreaterThan => {
                let tok = self.bump();
                self.queue_token(Token::new(TokenKind::GreaterThan, tok.start + 1, tok.end));
                true
            }
            TokenKind::GreaterThanGreaterThanGreaterThan => {
                let tok = self.bump();
                self.queue_token(Token::new(
                    TokenKind::GreaterThan,
                    tok.start + 1,
                    tok.start + 2,
                ));
                self.queue_token(Token::new(TokenKind::GreaterThan, tok.start + 2, tok.end));
                true
            }
            TokenKind::GreaterThanEquals => {
                let tok = self.bump();
                self.queue_token(Token::new(TokenKind::Equals, tok.start + 1, tok.end));
                true
            }
            TokenKind::GreaterThanGreaterThanEquals => {
                let tok = self.bump();
                self.queue_token(Token::new(
                    TokenKind::GreaterThan,
                    tok.start + 1,
                    tok.start + 2,
                ));
                self.queue_token(Token::new(TokenKind::Equals, tok.start + 2, tok.end));
                true
            }
            TokenKind::GreaterThanGreaterThanGreaterThanEquals => {
                let tok = self.bump();
                self.queue_token(Token::new(
                    TokenKind::GreaterThan,
                    tok.start + 1,
                    tok.start + 2,
                ));
                self.queue_token(Token::new(
                    TokenKind::GreaterThan,
                    tok.start + 2,
                    tok.start + 3,
                ));
                self.queue_token(Token::new(TokenKind::Equals, tok.start + 3, tok.end));
                true
            }
            _ => false,
        }
    }

    fn consume_type_name(&mut self) -> bool {
        match self.peek() {
            TokenKind::Identifier
            | TokenKind::Void
            | TokenKind::Null
            | TokenKind::Undefined
            | TokenKind::True
            | TokenKind::False => {
                self.bump();
                true
            }
            _ => false,
        }
    }

    fn parse_expression(&mut self, interner: &mut StringInterner, arena: &mut AstArena) -> NodeId {
        self.parse_assignment_expression(interner, arena)
    }

    // Assignment expressions are right-associative and have the lowest
    // precedence.
    fn parse_assignment_expression(
        &mut self,
        interner: &mut StringInterner,
        arena: &mut AstArena,
    ) -> NodeId {
        let left = self.parse_binary_expression(interner, arena, 0);
        if !is_assignment_operator(self.peek()) {
            return left;
        }

        let op_tok = self.bump();
        let right = self.parse_assignment_expression(interner, arena);
        let start = arena.get_cold(left).span.start;
        let end = arena.get_cold(right).span.end;
        arena.alloc(
            HotNode::new(
                NodeKind::AssignmentExpr,
                left,
                right,
                crate::interner::NameId::EMPTY,
            )
            .with_op(op_tok.kind),
            ColdNode::new(Span::new(start, end)),
        )
    }

    // Precedence climbing for additive and shift binary operators.
    fn parse_binary_expression(
        &mut self,
        interner: &mut StringInterner,
        arena: &mut AstArena,
        min_precedence: u8,
    ) -> NodeId {
        let mut left = self.parse_primary_expression(interner, arena);

        loop {
            let precedence = binary_precedence(self.peek());
            if precedence == 0 || precedence < min_precedence {
                break;
            }
            let op_tok = self.bump();
            let right = self.parse_binary_expression(interner, arena, precedence + 1);
            let start = arena.get_cold(left).span.start;
            let end = arena.get_cold(right).span.end;

            left = arena.alloc(
                HotNode::new(
                    NodeKind::BinaryExpr,
                    left,
                    right,
                    crate::interner::NameId::EMPTY,
                )
                .with_op(op_tok.kind),
                ColdNode::new(Span::new(start, end)),
            );
        }

        left
    }

    fn parse_primary_expression(&mut self, interner: &mut StringInterner, arena: &mut AstArena) -> NodeId {
        let tok = self.bump();
        let (kind, name) = match tok.kind {
            TokenKind::NumericLiteral => (NodeKind::NumericLiteral, tok.span_text(self.src)),
            TokenKind::StringLiteral => (NodeKind::StringLiteral, tok.span_text(self.src)),
            TokenKind::RegularExpressionLiteral => (
                NodeKind::RegularExpressionLiteral,
                tok.span_text(self.src),
            ),
            TokenKind::NoSubstitutionTemplateLiteral => {
                (NodeKind::TemplateLiteral, tok.span_text(self.src))
            }
            TokenKind::TemplateHead => {
                return self.parse_template_literal(tok, interner, arena);
            }
            TokenKind::Identifier => (NodeKind::Identifier, tok.span_text(self.src)),
            _ => {
                let span = Span::new(tok.start, tok.end);
                if tok.kind == TokenKind::Eof {
                    self.diagnostics.error(
                        codes::UNEXPECTED_EOF,
                        span,
                        DiagnosticKind::UnexpectedEof { expected: "expression" },
                    );
                } else {
                    self.diagnostics.error(
                        codes::INVALID_EXPRESSION,
                        span,
                        DiagnosticKind::InvalidExpression(describe_token(tok.kind)),
                    );
                }
                return arena.alloc(
                    HotNode::new(
                        NodeKind::Identifier,
                        NodeId::DUMMY,
                        NodeId::DUMMY,
                        crate::interner::NameId::EMPTY,
                    ),
                    ColdNode::new(span),
                );
            }
        };
        let name = interner.intern(name);
        arena.alloc(
            HotNode::new(kind, NodeId::DUMMY, NodeId::DUMMY, name),
            ColdNode::new(Span::new(tok.start, tok.end)),
        )
    }

    // Parses a template literal with substitutions. Each template piece becomes
    // one TemplateLiteral node: name holds the raw piece, child_a the
    // substitution expression, and child_b the next piece.
    fn parse_template_literal(
        &mut self,
        piece: Token,
        interner: &mut StringInterner,
        arena: &mut AstArena,
    ) -> NodeId {
        let name = interner.intern(piece.span_text(self.src));
        let expr = self.parse_expression(interner, arena);
        let mut end = arena.get_cold(expr).span.end;

        let next = if self.peek() == TokenKind::TemplateMiddle
            || self.peek() == TokenKind::TemplateTail
        {
            let next_piece = self.bump();
            if next_piece.kind == TokenKind::TemplateMiddle {
                let next_id = self.parse_template_literal(next_piece, interner, arena);
                end = arena.get_cold(next_id).span.end;
                next_id
            } else {
                end = next_piece.end;
                let tail_name = interner.intern(next_piece.span_text(self.src));
                arena.alloc(
                    HotNode::new(
                        NodeKind::TemplateLiteral,
                        NodeId::DUMMY,
                        NodeId::DUMMY,
                        tail_name,
                    ),
                    ColdNode::new(Span::new(next_piece.start, next_piece.end)),
                )
            }
        } else {
            NodeId::DUMMY
        };

        arena.alloc(
            HotNode::new(NodeKind::TemplateLiteral, expr, next, name),
            ColdNode::new(Span::new(piece.start, end)),
        )
    }
}

fn describe_token(kind: TokenKind) -> &'static str {
    match kind {
        TokenKind::Eof => "end of file",
        TokenKind::Unknown => "unknown character",
        TokenKind::Invalid => "invalid token",
        TokenKind::Identifier => "identifier",
        TokenKind::NumericLiteral => "numeric literal",
        TokenKind::StringLiteral => "string literal",
        TokenKind::TemplateHead
        | TokenKind::TemplateMiddle
        | TokenKind::TemplateTail
        | TokenKind::NoSubstitutionTemplateLiteral => "template literal",
        TokenKind::Const => "'const'",
        TokenKind::Let => "'let'",
        TokenKind::Var => "'var'",
        TokenKind::Function => "'function'",
        TokenKind::Return => "'return'",
        TokenKind::OpenParen => "'('",
        TokenKind::CloseParen => "')'",
        TokenKind::OpenBrace => "'{'",
        TokenKind::CloseBrace => "'}'",
        TokenKind::OpenBracket => "'['",
        TokenKind::CloseBracket => "']'",
        TokenKind::Semicolon => "';'",
        TokenKind::Comma => "','",
        TokenKind::Colon => "':'",
        TokenKind::Equals => "'='",
        TokenKind::Plus => "'+'",
        TokenKind::Minus => "'-'",
        TokenKind::Asterisk => "'*'",
        TokenKind::Slash => "'/'",
        TokenKind::LessThan => "'<'",
        TokenKind::GreaterThan => "'>'",
        _ => "token",
    }
}

fn binary_precedence(kind: TokenKind) -> u8 {
    match kind {
        TokenKind::Plus | TokenKind::Minus => 2,
        TokenKind::LessThanLessThan
        | TokenKind::GreaterThanGreaterThan
        | TokenKind::GreaterThanGreaterThanGreaterThan => 1,
        _ => 0,
    }
}

fn is_assignment_operator(kind: TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::Equals
            | TokenKind::PlusEquals
            | TokenKind::MinusEquals
            | TokenKind::AsteriskEquals
            | TokenKind::AsteriskAsteriskEquals
            | TokenKind::SlashEquals
            | TokenKind::PercentEquals
            | TokenKind::LessThanLessThanEquals
            | TokenKind::GreaterThanGreaterThanEquals
            | TokenKind::GreaterThanGreaterThanGreaterThanEquals
            | TokenKind::AmpersandEquals
            | TokenKind::BarEquals
            | TokenKind::CaretEquals
            | TokenKind::QuestionQuestionEquals
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::Lexer;

    #[test]
    fn test_parse_simple_const_decl() {
        let code = "const x = 42;";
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
        assert_eq!(arena.get_hot(root).kind, NodeKind::Program);
    }

    fn lex_tokens(code: &str) -> Vec<Token> {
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
        tokens
    }

    fn parse_init(code: &str) -> (AstArena, StringInterner, NodeId) {
        let tokens = lex_tokens(code);
        let mut interner = StringInterner::new();
        let mut arena = AstArena::new();
        let mut parser = Parser::new(&tokens, code);
        let root = parser.parse_program(&mut interner, &mut arena);
        let program = arena.get_hot(root);
        let decl = arena.get_hot(program.child_a);
        let init = decl.child_b;
        (arena, interner, init)
    }

    fn parse_program_nodes(code: &str) -> (AstArena, StringInterner, NodeId) {
        let tokens = lex_tokens(code);
        let mut interner = StringInterner::new();
        let mut arena = AstArena::new();
        let mut parser = Parser::new(&tokens, code);
        let root = parser.parse_program(&mut interner, &mut arena);
        (arena, interner, root)
    }

    #[test]
    fn test_parse_program_links_statements() {
        let code = "const a = 1; const b = 2; a + b;";
        let tokens = lex_tokens(code);
        let mut interner = StringInterner::new();
        let mut arena = AstArena::new();
        let mut parser = Parser::new(&tokens, code);
        let root = parser.parse_program(&mut interner, &mut arena);

        let program = arena.get_hot(root);
        let first = program.child_a;
        assert_eq!(arena.get_hot(first).kind, NodeKind::VariableDecl);
        let second = arena.get_cold(first).next_stmt;
        assert_eq!(arena.get_hot(second).kind, NodeKind::VariableDecl);
        let third = arena.get_cold(second).next_stmt;
        assert_eq!(arena.get_hot(third).kind, NodeKind::ExprStmt);
        assert_eq!(arena.get_cold(third).next_stmt, NodeId::DUMMY);
        assert_eq!(program.child_b, third);
    }

    #[test]
    fn test_parse_string_and_regex_literals() {
        let (arena, interner, init) = parse_init("const s = 'hi';");
        let node = arena.get_hot(init);
        assert_eq!(node.kind, NodeKind::StringLiteral);
        assert_eq!(interner.resolve(node.name), Some("'hi'"));

        let (arena, interner, init) = parse_init("const r = /a+/g;");
        let node = arena.get_hot(init);
        assert_eq!(node.kind, NodeKind::RegularExpressionLiteral);
        assert_eq!(interner.resolve(node.name), Some("/a+/g"));
    }

    #[test]
    fn test_parse_template_literals() {
        let (arena, interner, init) = parse_init("const t = `plain`;");
        let node = arena.get_hot(init);
        assert_eq!(node.kind, NodeKind::TemplateLiteral);
        assert_eq!(interner.resolve(node.name), Some("`plain`"));
        assert_eq!(node.child_a, NodeId::DUMMY);
        assert_eq!(node.child_b, NodeId::DUMMY);

        let (arena, interner, init) = parse_init("const t = `a${x}b${y}c`;");
        let head = arena.get_hot(init);
        assert_eq!(head.kind, NodeKind::TemplateLiteral);
        assert_eq!(interner.resolve(head.name), Some("`a${"));
        let x = arena.get_hot(head.child_a);
        assert_eq!(x.kind, NodeKind::Identifier);
        assert_eq!(interner.resolve(x.name), Some("x"));

        let middle = arena.get_hot(head.child_b);
        assert_eq!(middle.kind, NodeKind::TemplateLiteral);
        assert_eq!(interner.resolve(middle.name), Some("}b${"));
        let y = arena.get_hot(middle.child_a);
        assert_eq!(interner.resolve(y.name), Some("y"));

        let tail = arena.get_hot(middle.child_b);
        assert_eq!(tail.kind, NodeKind::TemplateLiteral);
        assert_eq!(interner.resolve(tail.name), Some("}c`"));
        assert_eq!(tail.child_a, NodeId::DUMMY);
        assert_eq!(tail.child_b, NodeId::DUMMY);
    }

    #[test]
    fn test_parse_simple_type_annotation() {
        let (arena, _, init) = parse_init("const x: number = 42;");
        assert_eq!(arena.get_hot(init).kind, NodeKind::NumericLiteral);

        let tokens = lex_tokens("let y: string;");
        let mut interner = StringInterner::new();
        let mut arena = AstArena::new();
        let mut parser = Parser::new(&tokens, "let y: string;");
        let root = parser.parse_program(&mut interner, &mut arena);
        assert_eq!(arena.get_hot(root).kind, NodeKind::Program);
        // Program, identifier, and variable declaration. The type is consumed.
        assert_eq!(arena.len(), 3);
    }

    #[test]
    fn test_parse_generic_type_arguments() {
        let (arena, _, init) = parse_init("const a: Array<number> = 1;");
        assert_eq!(arena.get_hot(init).kind, NodeKind::NumericLiteral);

        let (arena, _, init) = parse_init("const b: Map<string, number> = 2;");
        assert_eq!(arena.get_hot(init).kind, NodeKind::NumericLiteral);
    }

    #[test]
    fn test_parse_nested_generic_type_closing_brackets() {
        for code in [
            "const a: Array<Array<number>> = 1;",
            "const b: Map<string, Array<number>> = 2;",
            "const c: Array<Array<Array<number>>> = 3;",
        ] {
            let (arena, _, init) = parse_init(code);
            assert_eq!(arena.get_hot(init).kind, NodeKind::NumericLiteral);
        }

        let code = "let d: Outer<Inner<number>>;";
        let tokens = lex_tokens(code);
        let mut interner = StringInterner::new();
        let mut arena = AstArena::new();
        let mut parser = Parser::new(&tokens, code);
        parser.parse_program(&mut interner, &mut arena);
        assert_eq!(parser.pos as usize, tokens.len());
    }

    #[test]
    fn test_parse_generic_type_close_before_assignment() {
        for code in [
            "const a: Array<number>= 1;",
            "const b: Map<string, Array<number>>= 2;",
            "const c: Outer<Inner<Array<number>>>= 3;",
        ] {
            let tokens = lex_tokens(code);
            let mut interner = StringInterner::new();
            let mut arena = AstArena::new();
            let mut parser = Parser::new(&tokens, code);
            let root = parser.parse_program(&mut interner, &mut arena);
            assert_eq!(parser.pos as usize, tokens.len(), "{code}");

            let program = arena.get_hot(root);
            let decl = arena.get_hot(program.child_a);
            assert_eq!(decl.kind, NodeKind::VariableDecl, "{code}");
            assert_ne!(decl.child_b, NodeId::DUMMY, "{code}");
            assert_eq!(arena.get_hot(decl.child_b).kind, NodeKind::NumericLiteral, "{code}");
        }
    }

    #[test]
    fn test_parse_assignment_expressions() {
        for (code, op, left_text, right_text) in [
            ("x += 1;", TokenKind::PlusEquals, "x", "1"),
            ("x -= 1;", TokenKind::MinusEquals, "x", "1"),
            ("x *= 2;", TokenKind::AsteriskEquals, "x", "2"),
            ("x /= 2;", TokenKind::SlashEquals, "x", "2"),
            ("x <<= 2;", TokenKind::LessThanLessThanEquals, "x", "2"),
            (
                "x >>= 2;",
                TokenKind::GreaterThanGreaterThanEquals,
                "x",
                "2",
            ),
            (
                "x >>>= 2;",
                TokenKind::GreaterThanGreaterThanGreaterThanEquals,
                "x",
                "2",
            ),
            ("x ??= 2;", TokenKind::QuestionQuestionEquals, "x", "2"),
            ("x = 2;", TokenKind::Equals, "x", "2"),
        ] {
            let (arena, interner, root) = parse_program_nodes(code);
            let stmt = arena.get_hot(root).child_a;
            let expr = arena.get_hot(stmt).child_a;
            let node = arena.get_hot(expr);
            assert_eq!(node.kind, NodeKind::AssignmentExpr, "{code}");
            assert_eq!(node.op, op, "{code}");
            assert_eq!(
                interner.resolve(arena.get_hot(node.child_a).name),
                Some(left_text),
                "{code}"
            );
            assert_eq!(
                interner.resolve(arena.get_hot(node.child_b).name),
                Some(right_text),
                "{code}"
            );
        }

        let (arena, interner, root) = parse_program_nodes("a = b = 1;");
        let stmt = arena.get_hot(root).child_a;
        let expr = arena.get_hot(stmt).child_a;
        let outer = arena.get_hot(expr);
        assert_eq!(outer.kind, NodeKind::AssignmentExpr);
        assert_eq!(outer.op, TokenKind::Equals);
        let inner = arena.get_hot(outer.child_b);
        assert_eq!(inner.kind, NodeKind::AssignmentExpr);
        assert_eq!(inner.op, TokenKind::Equals);
        assert_eq!(interner.resolve(arena.get_hot(outer.child_a).name), Some("a"));
        assert_eq!(interner.resolve(arena.get_hot(inner.child_a).name), Some("b"));
    }

    #[test]
    fn test_parse_shift_expressions_and_precedence() {
        let (arena, interner, init) = parse_init("const x = a << b + c;");
        let shift = arena.get_hot(init);
        assert_eq!(shift.kind, NodeKind::BinaryExpr);
        assert_eq!(shift.op, TokenKind::LessThanLessThan);
        let left = arena.get_hot(shift.child_a);
        assert_eq!(interner.resolve(left.name), Some("a"));
        let sum = arena.get_hot(shift.child_b);
        assert_eq!(sum.kind, NodeKind::BinaryExpr);
        assert_eq!(sum.op, TokenKind::Plus);

        let (arena, _, init) = parse_init("const x = a >> b >>> c << d;");
        let outer = arena.get_hot(init);
        assert_eq!(outer.op, TokenKind::LessThanLessThan);
        let inner = arena.get_hot(outer.child_a);
        assert_eq!(inner.op, TokenKind::GreaterThanGreaterThanGreaterThan);
        let first = arena.get_hot(inner.child_a);
        assert_eq!(first.op, TokenKind::GreaterThanGreaterThan);
    }

    fn parse_diagnostics(code: &str) -> DiagnosticsBag {
        let tokens = lex_tokens(code);
        let mut interner = StringInterner::new();
        let mut arena = AstArena::new();
        let mut parser = Parser::new(&tokens, code);
        parser.parse_program(&mut interner, &mut arena);
        parser.take_diagnostics()
    }

    #[test]
    fn test_parser_emits_structured_diagnostics() {
        let bag = parse_diagnostics("const = 1;");
        assert!(bag.iter().any(|d| d.code == codes::UNEXPECTED_TOKEN));

        let bag = parse_diagnostics("const x: Array<number = 1;");
        assert!(bag.iter().any(|d| d.code == codes::MISSING_DELIMITER));

        let bag = parse_diagnostics("const x: = 1;");
        assert!(bag.iter().any(|d| d.code == codes::UNEXPECTED_TOKEN));

        let bag = parse_diagnostics("const x = + ;");
        assert!(bag.iter().any(|d| d.code == codes::INVALID_EXPRESSION));
    }

    #[test]
    fn test_parser_valid_source_has_no_diagnostics() {
        let bag = parse_diagnostics("const a: Array<number> = 1; a + 2;");
        assert!(bag.is_empty(), "unexpected diagnostics: {:?}", bag.as_slice());
    }
}
