pub mod char_class;
pub mod keyword;
pub mod kind;

pub use kind::TokenKind;

use crate::diagnostics::{codes, DiagnosticKind, DiagnosticsBag};
use crate::span::Span;

// Compact 12-byte Token structure layout. Zero heap allocations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct Token {
    pub kind: TokenKind,
    pub start: u32,
    pub end: u32,
}

impl Token {
    #[inline]
    pub const fn new(kind: TokenKind, start: u32, end: u32) -> Self {
        Self { kind, start, end }
    }

    #[inline]
    pub fn span_text<'a>(&self, src: &'a str) -> &'a str {
        &src[self.start as usize..self.end as usize]
    }
}

const MAX_TEMPLATE_NESTING: usize = 32;
const MAX_DELIMITER_NESTING: usize = 32;

#[derive(Clone, Copy)]
struct ClassHeader {
    is_declaration: bool,
    paren_depth: usize,
    bracket_depth: usize,
    brace_depth: usize,
}

#[derive(Clone, Copy)]
struct FunctionHeader {
    is_declaration: bool,
    paren_depth: usize,
    bracket_depth: usize,
    brace_depth: usize,
}

#[derive(Clone, Copy)]
struct CaseHeader {
    paren_depth: usize,
    bracket_depth: usize,
    brace_depth: usize,
    question_depth: u32,
}

pub struct Lexer<'a> {
    src: &'a [u8],
    pos: usize,
    end: usize,
    pub skip_trivia: bool,
    template_depths: [u32; MAX_TEMPLATE_NESTING],
    template_nesting: usize,
    prev_significant: Option<TokenKind>,
    paren_is_control: [bool; MAX_DELIMITER_NESTING],
    paren_depth: usize,
    regex_after_paren: bool,
    brace_is_block: [bool; MAX_DELIMITER_NESTING],
    brace_depth: usize,
    regex_after_brace: bool,
    bracket_depth: usize,
    after_line_break: bool,
    class_header: Option<ClassHeader>,
    function_header: Option<FunctionHeader>,
    async_declaration: Option<bool>,
    case_header: Option<CaseHeader>,
    case_colon: bool,
    diagnostics: DiagnosticsBag,
}

impl<'a> Lexer<'a> {
    pub fn new(src: &'a str) -> Self {
        Self {
            src: src.as_bytes(),
            pos: 0,
            end: src.len(),
            skip_trivia: false,
            template_depths: [0; MAX_TEMPLATE_NESTING],
            template_nesting: 0,
            prev_significant: None,
            paren_is_control: [false; MAX_DELIMITER_NESTING],
            paren_depth: 0,
            regex_after_paren: false,
            brace_is_block: [false; MAX_DELIMITER_NESTING],
            brace_depth: 0,
            regex_after_brace: false,
            bracket_depth: 0,
            after_line_break: false,
            class_header: None,
            function_header: None,
            async_declaration: None,
            case_header: None,
            case_colon: false,
            diagnostics: DiagnosticsBag::new(),
        }
    }

    /// Structured diagnostics collected while scanning. Diagnostics are only
    /// allocated on error paths; the ASCII fast path stays allocation-free.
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

    #[inline(always)]
    pub fn is_eof(&self) -> bool {
        self.pos >= self.end
    }

    #[inline(always)]
    fn peek_byte(&self) -> u8 {
        if self.pos < self.end {
            self.src[self.pos]
        } else {
            0
        }
    }

    #[inline(always)]
    fn bump(&mut self) -> u8 {
        let b = self.src[self.pos];
        self.pos += 1;
        b
    }

    // Zero-allocation main lexing loop
    pub fn next_token(&mut self) -> Token {
        loop {
            if self.is_eof() {
                return Token::new(TokenKind::Eof, self.pos as u32, self.pos as u32);
            }

            let start = self.pos as u32;
            let b = self.bump();

            let token = match b {
                // 1. Identifiers & Keywords (~40% of JS/TS tokens)
                b'a'..=b'z' | b'A'..=b'Z' | b'_' | b'$' => self.scan_identifier(start),

                // 2. Whitespace & Line breaks (~20-25% of tokens)
                b' ' | b'\t' | b'\x0B' | b'\x0C' => self.scan_whitespace(start),
                b'\n' | b'\r' => self.scan_line_break(start, b),

                // 3. Numbers (~5%)
                b'0'..=b'9' => self.scan_number(start),

                // 4. Strings, Templates, Comments
                b'"' | b'\'' => self.scan_string(start, b),
                b'`' => self.scan_template(start),
                b'/' => self.scan_slash(start),

                b'(' => self.scan_open_paren(start),
                b')' => self.scan_close_paren(start),
                b'{' => self.scan_open_brace(start),
                b'}' => self.scan_close_brace(start),
                b'[' => Token::new(TokenKind::OpenBracket, start, self.pos as u32),
                b']' => Token::new(TokenKind::CloseBracket, start, self.pos as u32),
                b';' => Token::new(TokenKind::Semicolon, start, self.pos as u32),
                b',' => Token::new(TokenKind::Comma, start, self.pos as u32),
                b':' => Token::new(TokenKind::Colon, start, self.pos as u32),
                b'~' => Token::new(TokenKind::Tilde, start, self.pos as u32),
                b'@' => Token::new(TokenKind::At, start, self.pos as u32),

                b'.' => self.scan_dot(start),
                b'=' => self.scan_equal(start),
                b'!' => self.scan_exclamation(start),
                b'+' => self.scan_plus(start),
                b'-' => self.scan_minus(start),
                b'*' => self.scan_asterisk(start),
                b'%' => self.scan_percent(start),
                b'^' => self.scan_caret(start),
                b'<' => self.scan_less_than(start),
                b'>' => self.scan_greater_than(start),
                b'&' => self.scan_ampersand(start),
                b'|' => self.scan_bar(start),
                b'?' => self.scan_question(start),

                // Unicode slow path invoked only when byte >= 128
                _ if b >= 128 => self.scan_unicode(start),
                _ => Token::new(TokenKind::Unknown, start, self.pos as u32),
            };

            if token.kind == TokenKind::Unknown {
                self.diagnostics.error(
                    codes::INVALID_CHARACTER,
                    Span::new(token.start, token.end),
                    DiagnosticKind::InvalidCharacter,
                );
            }
            if token.kind == TokenKind::LineBreak {
                self.after_line_break = true;
            }
            if token.kind.is_trivia() {
                if self.skip_trivia {
                    continue;
                }
                // Trivia does not change whether `/` starts a regex.
                return token;
            }

            self.track_regex_context(token.kind);
            if token.kind != TokenKind::CloseParen {
                self.regex_after_paren = false;
            }
            if token.kind != TokenKind::CloseBrace {
                self.regex_after_brace = false;
            }
            self.prev_significant = Some(token.kind);
            self.after_line_break = false;
            return token;
        }
    }

    // Tracks declaration headers and blocks that the previous-token check
    // cannot tell apart from object literals.
    fn track_regex_context(&mut self, kind: TokenKind) {
        match kind {
            TokenKind::OpenBracket => {
                self.bracket_depth = self.bracket_depth.saturating_add(1);
            }
            TokenKind::CloseBracket => {
                self.bracket_depth = self.bracket_depth.saturating_sub(1);
            }
            TokenKind::Case => {
                self.case_header = Some(CaseHeader {
                    paren_depth: self.paren_depth,
                    bracket_depth: self.bracket_depth,
                    brace_depth: self.brace_depth,
                    question_depth: 0,
                });
            }
            TokenKind::Default => {
                self.case_header = Some(CaseHeader {
                    paren_depth: self.paren_depth,
                    bracket_depth: self.bracket_depth,
                    brace_depth: self.brace_depth,
                    question_depth: 0,
                });
            }
            TokenKind::Question => {
                if let Some(mut header) = self
                    .case_header
                    .filter(|header| self.at_header_depth(header))
                {
                    header.question_depth += 1;
                    self.case_header = Some(header);
                }
            }
            TokenKind::Colon => {
                if let Some(header) = self
                    .case_header
                    .filter(|header| self.at_header_depth(header))
                {
                    if header.question_depth > 0 {
                        self.case_header = Some(CaseHeader {
                            question_depth: header.question_depth - 1,
                            ..header
                        });
                    } else {
                        self.case_header = None;
                        self.case_colon = true;
                    }
                }
            }
            TokenKind::Class => {
                let is_declaration =
                    starts_declaration(self.prev_significant, self.after_line_break);
                self.class_header = Some(ClassHeader {
                    is_declaration,
                    paren_depth: self.paren_depth,
                    bracket_depth: self.bracket_depth,
                    brace_depth: self.brace_depth,
                });
            }
            TokenKind::Async => {
                self.async_declaration = Some(starts_declaration(
                    self.prev_significant,
                    self.after_line_break,
                ));
            }
            TokenKind::Function => {
                let is_declaration = if self.prev_significant == Some(TokenKind::Async) {
                    self.async_declaration.unwrap_or(true)
                } else {
                    starts_declaration(self.prev_significant, self.after_line_break)
                };
                self.function_header = Some(FunctionHeader {
                    is_declaration,
                    paren_depth: self.paren_depth,
                    bracket_depth: self.bracket_depth,
                    brace_depth: self.brace_depth,
                });
            }
            TokenKind::Interface | TokenKind::Enum => {
                self.class_header = Some(ClassHeader {
                    is_declaration: true,
                    paren_depth: self.paren_depth,
                    bracket_depth: self.bracket_depth,
                    brace_depth: self.brace_depth,
                });
            }
            _ => {}
        }
        if kind != TokenKind::Colon {
            self.case_colon = false;
        }
    }

    #[inline]
    fn at_header_depth(&self, header: &CaseHeader) -> bool {
        self.paren_depth == header.paren_depth
            && self.bracket_depth == header.bracket_depth
            && self.brace_depth == header.brace_depth
    }

    #[inline(always)]
    fn scan_open_paren(&mut self, start: u32) -> Token {
        if self.paren_depth < MAX_DELIMITER_NESTING {
            self.paren_is_control[self.paren_depth] = matches!(
                self.prev_significant,
                Some(
                    TokenKind::If
                        | TokenKind::While
                        | TokenKind::For
                        | TokenKind::Switch
                        | TokenKind::Catch
                )
            );
            self.paren_depth += 1;
        }
        Token::new(TokenKind::OpenParen, start, self.pos as u32)
    }

    #[inline(always)]
    fn scan_close_paren(&mut self, start: u32) -> Token {
        let mut is_control = false;
        if self.paren_depth > 0 {
            self.paren_depth -= 1;
            is_control = self.paren_is_control[self.paren_depth];
        }
        self.regex_after_paren = is_control;
        Token::new(TokenKind::CloseParen, start, self.pos as u32)
    }

    #[inline(always)]
    fn allows_regex(&self) -> bool {
        match self.prev_significant {
            Some(TokenKind::CloseParen) => self.regex_after_paren,
            Some(TokenKind::CloseBrace) => self.regex_after_brace,
            other => allows_regex_after(other),
        }
    }

    #[inline(always)]
    fn scan_whitespace(&mut self, start: u32) -> Token {
        while self.pos < self.end && char_class::is_whitespace(self.src[self.pos]) {
            self.pos += 1;
        }
        Token::new(TokenKind::Whitespace, start, self.pos as u32)
    }

    #[inline(always)]
    fn scan_line_break(&mut self, start: u32, first: u8) -> Token {
        // Treat CRLF as a single line break token.
        if first == b'\r' && self.peek_byte() == b'\n' {
            self.bump();
        }
        Token::new(TokenKind::LineBreak, start, self.pos as u32)
    }

    #[inline(always)]
    fn scan_identifier(&mut self, start: u32) -> Token {
        while self.pos < self.end && char_class::is_ident_continue(self.src[self.pos]) {
            self.pos += 1;
        }
        if self.pos < self.end && self.src[self.pos] >= 128 {
            self.scan_identifier_tail();
        }
        let text = &self.src[start as usize..self.pos];
        let kind = keyword::lookup_keyword(text);
        Token::new(kind, start, self.pos as u32)
    }

    // Continues an identifier past its ASCII prefix, consuming Unicode identifier characters.
    #[inline]
    fn scan_identifier_tail(&mut self) {
        while self.pos < self.end {
            let b = self.src[self.pos];
            if b < 128 {
                if char_class::is_ident_continue(b) {
                    self.pos += 1;
                    continue;
                }
                break;
            }
            let Some((ch, len)) = self.decode_unicode_char(self.pos) else {
                break;
            };
            if is_unicode_ident_continue(ch) {
                self.pos += len;
            } else {
                break;
            }
        }
    }

    // Decodes one UTF-8 character starting at `idx`, returning it and its byte length.
    #[inline]
    fn decode_unicode_char(&self, idx: usize) -> Option<(char, usize)> {
        let b = *self.src.get(idx)?;
        let len = match b {
            0x00..=0x7F => 1,
            0xC2..=0xDF => 2,
            0xE0..=0xEF => 3,
            0xF0..=0xF4 => 4,
            _ => return None,
        };
        let end = idx.checked_add(len)?;
        if end > self.end {
            return None;
        }
        let ch = std::str::from_utf8(&self.src[idx..end])
            .ok()?
            .chars()
            .next()?;
        Some((ch, len))
    }

    #[inline(always)]
    fn scan_number(&mut self, start: u32) -> Token {
        // Hex / Binary / Octal prefix check (e.g. 0x1f, 0b101, 0o777)
        if self.src[start as usize] == b'0' && self.pos < self.end {
            let next = self.src[self.pos];
            match next {
                b'x' | b'X' => {
                    self.pos += 1;
                    let digits_start = self.pos;
                    let mut has_digit = false;
                    while self.pos < self.end {
                        let b = self.src[self.pos];
                        if b.is_ascii_hexdigit() {
                            has_digit = true;
                            self.pos += 1;
                        } else if b == b'_' {
                            self.pos += 1;
                        } else {
                            break;
                        }
                    }
                    if !has_digit {
                        self.record_invalid_number(start, digits_start);
                    }
                    if self.pos < self.end && self.src[self.pos] == b'n' {
                        self.pos += 1;
                    }
                    return Token::new(TokenKind::NumericLiteral, start, self.pos as u32);
                }
                b'b' | b'B' => {
                    self.pos += 1;
                    let digits_start = self.pos;
                    let mut has_digit = false;
                    while self.pos < self.end {
                        let b = self.src[self.pos];
                        if b == b'0' || b == b'1' {
                            has_digit = true;
                            self.pos += 1;
                        } else if b == b'_' {
                            self.pos += 1;
                        } else {
                            break;
                        }
                    }
                    if !has_digit {
                        self.record_invalid_number(start, digits_start);
                    }
                    if self.pos < self.end && self.src[self.pos] == b'n' {
                        self.pos += 1;
                    }
                    return Token::new(TokenKind::NumericLiteral, start, self.pos as u32);
                }
                b'o' | b'O' => {
                    self.pos += 1;
                    let digits_start = self.pos;
                    let mut has_digit = false;
                    while self.pos < self.end {
                        let b = self.src[self.pos];
                        if (b'0'..=b'7').contains(&b) {
                            has_digit = true;
                            self.pos += 1;
                        } else if b == b'_' {
                            self.pos += 1;
                        } else {
                            break;
                        }
                    }
                    if !has_digit {
                        self.record_invalid_number(start, digits_start);
                    }
                    if self.pos < self.end && self.src[self.pos] == b'n' {
                        self.pos += 1;
                    }
                    return Token::new(TokenKind::NumericLiteral, start, self.pos as u32);
                }
                _ => {}
            }
        }

        // Decimal integer / leading part
        while self.pos < self.end {
            let b = self.src[self.pos];
            if char_class::is_digit(b) || b == b'_' {
                self.pos += 1;
            } else {
                break;
            }
        }

        // Fractional part (.123)
        if self.pos < self.end
            && self.src[self.pos] == b'.'
            && self.pos + 1 < self.end
            && char_class::is_digit(self.src[self.pos + 1])
        {
            self.pos += 1;
            while self.pos < self.end {
                let b = self.src[self.pos];
                if char_class::is_digit(b) || b == b'_' {
                    self.pos += 1;
                } else {
                    break;
                }
            }
        }

        // Scientific exponent part (1e10, 2.5E-3)
        if self.pos < self.end && (self.src[self.pos] == b'e' || self.src[self.pos] == b'E') {
            let mut exp_pos = self.pos + 1;
            if exp_pos < self.end && (self.src[exp_pos] == b'+' || self.src[exp_pos] == b'-') {
                exp_pos += 1;
            }
            if exp_pos < self.end && char_class::is_digit(self.src[exp_pos]) {
                self.pos = exp_pos + 1;
                while self.pos < self.end {
                    let b = self.src[self.pos];
                    if char_class::is_digit(b) || b == b'_' {
                        self.pos += 1;
                    } else {
                        break;
                    }
                }
            }
        }

        // Optional BigInt 'n' suffix
        if self.pos < self.end && self.src[self.pos] == b'n' {
            self.pos += 1;
        }

        Token::new(TokenKind::NumericLiteral, start, self.pos as u32)
    }

    #[inline(always)]
    fn scan_string(&mut self, start: u32, quote: u8) -> Token {
        let mut closed = false;
        while self.pos < self.end {
            let b = self.src[self.pos];
            if b == quote {
                self.pos += 1;
                closed = true;
                break;
            }
            if b == b'\\' {
                let escape_start = self.pos;
                self.pos += 1;
                if self.pos < self.end {
                    // Backslash escapes the next code unit, including CRLF line continuations.
                    if self.src[self.pos] == b'\r'
                        && self.pos + 1 < self.end
                        && self.src[self.pos + 1] == b'\n'
                    {
                        self.pos += 2;
                    } else {
                        let escaped = self.src[self.pos];
                        self.pos += 1;
                        if !is_valid_escape(escaped) {
                            self.record_invalid_escape(escape_start as u32, self.pos as u32);
                        }
                    }
                }
                continue;
            }
            if b == b'\n' || b == b'\r' {
                // Unterminated single-line string literal: leave the line break for the next token.
                break;
            }
            self.pos += 1;
        }
        if !closed {
            self.diagnostics.error(
                codes::UNTERMINATED_STRING,
                Span::new(start, self.pos as u32),
                DiagnosticKind::UnterminatedString,
            );
        }
        Token::new(TokenKind::StringLiteral, start, self.pos as u32)
    }

    #[inline(always)]
    fn scan_template(&mut self, start: u32) -> Token {
        let end = self.scan_template_body();
        let kind = match end {
            TemplateEnd::Substitution => {
                self.push_template_substitution();
                TokenKind::TemplateHead
            }
            TemplateEnd::Eof => {
                self.diagnostics.error(
                    codes::UNTERMINATED_TEMPLATE,
                    Span::new(start, self.pos as u32),
                    DiagnosticKind::UnterminatedTemplate,
                );
                TokenKind::NoSubstitutionTemplateLiteral
            }
            TemplateEnd::Backtick => TokenKind::NoSubstitutionTemplateLiteral,
        };
        Token::new(kind, start, self.pos as u32)
    }

    // Scans a template piece from its opening backtick or leading `}` up to the
    // closing backtick or the next `${`.
    #[inline(always)]
    fn scan_template_body(&mut self) -> TemplateEnd {
        while self.pos < self.end {
            let b = self.bump();
            if b == b'`' {
                return TemplateEnd::Backtick;
            }
            if b == b'$' && self.pos < self.end && self.src[self.pos] == b'{' {
                self.bump();
                return TemplateEnd::Substitution;
            }
            if b == b'\\' && self.pos < self.end {
                self.bump();
            }
        }
        TemplateEnd::Eof
    }

    // Scans the rest of a template after the `}` that ends a `${...}` substitution.
    #[inline(always)]
    fn scan_template_continuation(&mut self, start: u32) -> Token {
        match self.scan_template_body() {
            TemplateEnd::Substitution => {
                self.push_template_substitution();
                Token::new(TokenKind::TemplateMiddle, start, self.pos as u32)
            }
            TemplateEnd::Backtick => Token::new(TokenKind::TemplateTail, start, self.pos as u32),
            TemplateEnd::Eof => {
                self.diagnostics.error(
                    codes::UNTERMINATED_TEMPLATE,
                    Span::new(start, self.pos as u32),
                    DiagnosticKind::UnterminatedTemplate,
                );
                Token::new(TokenKind::TemplateTail, start, self.pos as u32)
            }
        }
    }

    #[inline(always)]
    fn record_invalid_escape(&mut self, start: u32, end: u32) {
        self.diagnostics.error(
            codes::INVALID_ESCAPE,
            Span::new(start, end),
            DiagnosticKind::InvalidEscape,
        );
    }

    #[inline(always)]
    fn record_invalid_number(&mut self, start: u32, end: usize) {
        self.diagnostics.error(
            codes::INVALID_NUMERIC_LITERAL,
            Span::new(start, end as u32),
            DiagnosticKind::InvalidNumericLiteral,
        );
    }

    #[inline(always)]
    fn push_template_substitution(&mut self) {
        if self.template_nesting < MAX_TEMPLATE_NESTING {
            self.template_depths[self.template_nesting] = 0;
            self.template_nesting += 1;
        }
    }

    #[inline(always)]
    fn scan_open_brace(&mut self, start: u32) -> Token {
        if self.template_nesting > 0 {
            let depth = &mut self.template_depths[self.template_nesting - 1];
            *depth = depth.saturating_add(1);
        }
        let is_class_body = self.class_header.is_some_and(|header| {
            self.paren_depth == header.paren_depth
                && self.bracket_depth == header.bracket_depth
                && self.brace_depth == header.brace_depth
        });
        let is_function_body = self.function_header.is_some_and(|header| {
            self.paren_depth == header.paren_depth
                && self.bracket_depth == header.bracket_depth
                && self.brace_depth == header.brace_depth
        });
        if self.brace_depth < MAX_DELIMITER_NESTING {
            let starts_block = if is_class_body {
                let is_declaration = self
                    .class_header
                    .is_some_and(|header| header.is_declaration);
                self.class_header = None;
                is_declaration
            } else if is_function_body {
                let is_declaration = self
                    .function_header
                    .is_some_and(|header| header.is_declaration);
                self.function_header = None;
                is_declaration
            } else if self.case_colon {
                true
            } else {
                brace_starts_block(self.prev_significant)
            };
            self.brace_is_block[self.brace_depth] = starts_block;
            self.brace_depth += 1;
        }
        Token::new(TokenKind::OpenBrace, start, self.pos as u32)
    }

    #[inline(always)]
    fn scan_close_brace(&mut self, start: u32) -> Token {
        if self.template_nesting > 0 {
            let top = self.template_nesting - 1;
            if self.template_depths[top] > 0 {
                self.template_depths[top] -= 1;
                return self.finish_close_brace(start);
            }
            self.template_nesting -= 1;
            return self.scan_template_continuation(start);
        }
        self.finish_close_brace(start)
    }

    #[inline(always)]
    fn finish_close_brace(&mut self, start: u32) -> Token {
        let mut is_block = false;
        if self.brace_depth > 0 {
            self.brace_depth -= 1;
            is_block = self.brace_is_block[self.brace_depth];
        }
        self.regex_after_brace = is_block;
        Token::new(TokenKind::CloseBrace, start, self.pos as u32)
    }

    #[inline(always)]
    fn scan_slash(&mut self, start: u32) -> Token {
        if self.peek_byte() == b'/' {
            self.bump();
            self.scan_single_line_comment(start)
        } else if self.peek_byte() == b'*' {
            self.bump();
            self.scan_multi_line_comment(start)
        } else if self.peek_byte() == b'=' {
            self.bump();
            Token::new(TokenKind::SlashEquals, start, self.pos as u32)
        } else if self.allows_regex() {
            self.scan_regex(start)
        } else {
            Token::new(TokenKind::Slash, start, self.pos as u32)
        }
    }

    // Scans a regular expression literal after its opening `/`.
    #[inline(always)]
    fn scan_regex(&mut self, start: u32) -> Token {
        let mut in_class = false;
        while self.pos < self.end {
            let b = self.src[self.pos];
            match b {
                b'\\' => {
                    self.pos += 1;
                    if self.pos < self.end {
                        let next = self.src[self.pos];
                        if next != b'\n' && next != b'\r' {
                            self.pos += 1;
                        }
                    }
                }
                b'[' => {
                    in_class = true;
                    self.pos += 1;
                }
                b']' => {
                    in_class = false;
                    self.pos += 1;
                }
                b'/' if !in_class => {
                    self.pos += 1;
                    break;
                }
                b'\n' | b'\r' => break,
                0xE2 if self.pos + 2 < self.end
                    && self.src[self.pos + 1] == 0x80
                    && matches!(self.src[self.pos + 2], 0xA8 | 0xA9) =>
                {
                    break;
                }
                _ => self.pos += 1,
            }
        }
        self.scan_identifier_tail();
        Token::new(TokenKind::RegularExpressionLiteral, start, self.pos as u32)
    }

    #[inline(always)]
    fn scan_single_line_comment(&mut self, start: u32) -> Token {
        while self.pos < self.end {
            let b = self.src[self.pos];
            if b == b'\n' || b == b'\r' {
                break;
            }
            self.pos += 1;
        }
        Token::new(TokenKind::SingleLineComment, start, self.pos as u32)
    }

    #[inline(always)]
    fn scan_multi_line_comment(&mut self, start: u32) -> Token {
        let mut closed = false;
        while self.pos < self.end {
            if self.bump() == b'*' && self.peek_byte() == b'/' {
                self.bump();
                closed = true;
                break;
            }
        }
        if !closed {
            self.diagnostics.error(
                codes::UNTERMINATED_COMMENT,
                Span::new(start, self.pos as u32),
                DiagnosticKind::UnterminatedComment,
            );
        }
        Token::new(TokenKind::MultiLineComment, start, self.pos as u32)
    }

    #[inline(always)]
    fn scan_dot(&mut self, start: u32) -> Token {
        if self.peek_byte() == b'.' && self.pos + 1 < self.end && self.src[self.pos + 1] == b'.' {
            self.pos += 2;
            Token::new(TokenKind::DotDotDot, start, self.pos as u32)
        } else {
            Token::new(TokenKind::Dot, start, self.pos as u32)
        }
    }

    #[inline(always)]
    fn scan_equal(&mut self, start: u32) -> Token {
        if self.peek_byte() == b'=' {
            self.bump();
            if self.peek_byte() == b'=' {
                self.bump();
                Token::new(TokenKind::EqualsEqualsEquals, start, self.pos as u32)
            } else {
                Token::new(TokenKind::EqualsEquals, start, self.pos as u32)
            }
        } else if self.peek_byte() == b'>' {
            self.bump();
            Token::new(TokenKind::Arrow, start, self.pos as u32)
        } else {
            Token::new(TokenKind::Equals, start, self.pos as u32)
        }
    }

    #[inline(always)]
    fn scan_exclamation(&mut self, start: u32) -> Token {
        if self.peek_byte() == b'=' {
            self.bump();
            if self.peek_byte() == b'=' {
                self.bump();
                Token::new(TokenKind::ExclamationEqualsEquals, start, self.pos as u32)
            } else {
                Token::new(TokenKind::ExclamationEquals, start, self.pos as u32)
            }
        } else {
            Token::new(TokenKind::Exclamation, start, self.pos as u32)
        }
    }

    #[inline(always)]
    fn scan_plus(&mut self, start: u32) -> Token {
        if self.peek_byte() == b'+' {
            self.bump();
            Token::new(TokenKind::PlusPlus, start, self.pos as u32)
        } else if self.peek_byte() == b'=' {
            self.bump();
            Token::new(TokenKind::PlusEquals, start, self.pos as u32)
        } else {
            Token::new(TokenKind::Plus, start, self.pos as u32)
        }
    }

    #[inline(always)]
    fn scan_minus(&mut self, start: u32) -> Token {
        if self.peek_byte() == b'-' {
            self.bump();
            Token::new(TokenKind::MinusMinus, start, self.pos as u32)
        } else if self.peek_byte() == b'=' {
            self.bump();
            Token::new(TokenKind::MinusEquals, start, self.pos as u32)
        } else {
            Token::new(TokenKind::Minus, start, self.pos as u32)
        }
    }

    #[inline(always)]
    fn scan_asterisk(&mut self, start: u32) -> Token {
        if self.peek_byte() == b'*' {
            self.bump();
            if self.peek_byte() == b'=' {
                self.bump();
                Token::new(TokenKind::AsteriskAsteriskEquals, start, self.pos as u32)
            } else {
                Token::new(TokenKind::AsteriskAsterisk, start, self.pos as u32)
            }
        } else if self.peek_byte() == b'=' {
            self.bump();
            Token::new(TokenKind::AsteriskEquals, start, self.pos as u32)
        } else {
            Token::new(TokenKind::Asterisk, start, self.pos as u32)
        }
    }

    #[inline(always)]
    fn scan_percent(&mut self, start: u32) -> Token {
        if self.peek_byte() == b'=' {
            self.bump();
            Token::new(TokenKind::PercentEquals, start, self.pos as u32)
        } else {
            Token::new(TokenKind::Percent, start, self.pos as u32)
        }
    }

    #[inline(always)]
    fn scan_caret(&mut self, start: u32) -> Token {
        if self.peek_byte() == b'=' {
            self.bump();
            Token::new(TokenKind::CaretEquals, start, self.pos as u32)
        } else {
            Token::new(TokenKind::Caret, start, self.pos as u32)
        }
    }

    #[inline(always)]
    fn scan_ampersand(&mut self, start: u32) -> Token {
        if self.peek_byte() == b'&' {
            self.bump();
            Token::new(TokenKind::AmpersandAmpersand, start, self.pos as u32)
        } else if self.peek_byte() == b'=' {
            self.bump();
            Token::new(TokenKind::AmpersandEquals, start, self.pos as u32)
        } else {
            Token::new(TokenKind::Ampersand, start, self.pos as u32)
        }
    }

    #[inline(always)]
    fn scan_bar(&mut self, start: u32) -> Token {
        if self.peek_byte() == b'|' {
            self.bump();
            Token::new(TokenKind::BarBar, start, self.pos as u32)
        } else if self.peek_byte() == b'=' {
            self.bump();
            Token::new(TokenKind::BarEquals, start, self.pos as u32)
        } else {
            Token::new(TokenKind::Bar, start, self.pos as u32)
        }
    }

    #[inline(always)]
    fn scan_less_than(&mut self, start: u32) -> Token {
        if self.peek_byte() == b'=' {
            self.bump();
            Token::new(TokenKind::LessThanEquals, start, self.pos as u32)
        } else if self.peek_byte() == b'<' {
            self.bump();
            if self.peek_byte() == b'=' {
                self.bump();
                Token::new(TokenKind::LessThanLessThanEquals, start, self.pos as u32)
            } else {
                Token::new(TokenKind::LessThanLessThan, start, self.pos as u32)
            }
        } else {
            Token::new(TokenKind::LessThan, start, self.pos as u32)
        }
    }

    #[inline(always)]
    fn scan_greater_than(&mut self, start: u32) -> Token {
        if self.peek_byte() == b'=' {
            self.bump();
            Token::new(TokenKind::GreaterThanEquals, start, self.pos as u32)
        } else if self.peek_byte() == b'>' {
            self.bump();
            if self.peek_byte() == b'>' {
                self.bump();
                if self.peek_byte() == b'=' {
                    self.bump();
                    Token::new(
                        TokenKind::GreaterThanGreaterThanGreaterThanEquals,
                        start,
                        self.pos as u32,
                    )
                } else {
                    Token::new(
                        TokenKind::GreaterThanGreaterThanGreaterThan,
                        start,
                        self.pos as u32,
                    )
                }
            } else if self.peek_byte() == b'=' {
                self.bump();
                Token::new(
                    TokenKind::GreaterThanGreaterThanEquals,
                    start,
                    self.pos as u32,
                )
            } else {
                Token::new(TokenKind::GreaterThanGreaterThan, start, self.pos as u32)
            }
        } else {
            Token::new(TokenKind::GreaterThan, start, self.pos as u32)
        }
    }

    #[inline(always)]
    fn scan_question(&mut self, start: u32) -> Token {
        if self.peek_byte() == b'.' {
            if self.pos + 1 < self.end && char_class::is_digit(self.src[self.pos + 1]) {
                Token::new(TokenKind::Question, start, self.pos as u32)
            } else {
                self.bump();
                Token::new(TokenKind::QuestionDot, start, self.pos as u32)
            }
        } else if self.peek_byte() == b'?' {
            self.bump();
            if self.peek_byte() == b'=' {
                self.bump();
                Token::new(TokenKind::QuestionQuestionEquals, start, self.pos as u32)
            } else {
                Token::new(TokenKind::QuestionQuestion, start, self.pos as u32)
            }
        } else {
            Token::new(TokenKind::Question, start, self.pos as u32)
        }
    }

    fn scan_unicode(&mut self, start: u32) -> Token {
        // The leading byte was consumed by the dispatch; rewind and decode the full character.
        let start_idx = start as usize;
        let Some((ch, len)) = self.decode_unicode_char(start_idx) else {
            self.pos = start_idx + 1;
            return Token::new(TokenKind::Unknown, start, self.pos as u32);
        };
        self.pos = start_idx + len;

        if is_unicode_ident_start(ch) {
            self.scan_identifier_tail();
            return Token::new(TokenKind::Identifier, start, self.pos as u32);
        }

        if is_unicode_line_break(ch) {
            return Token::new(TokenKind::LineBreak, start, self.pos as u32);
        }

        if is_unicode_whitespace(ch) {
            while self.pos < self.end {
                let b = self.src[self.pos];
                if b < 128 {
                    if char_class::is_whitespace(b) {
                        self.pos += 1;
                        continue;
                    }
                    break;
                }
                match self.decode_unicode_char(self.pos) {
                    Some((next, len)) if is_unicode_whitespace(next) => self.pos += len,
                    _ => break,
                }
            }
            return Token::new(TokenKind::Whitespace, start, self.pos as u32);
        }

        Token::new(TokenKind::Unknown, start, self.pos as u32)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TemplateEnd {
    Backtick,
    Substitution,
    Eof,
}

#[inline]
fn is_valid_escape(byte: u8) -> bool {
    matches!(
        byte,
        b'\\' | b'\'' | b'"' | b'`' | b'b' | b'f' | b'n' | b'r' | b't' | b'v' | b'0'
            | b'x' | b'u' | b'\n' | b'\r'
    )
}

// Decides whether `class` or `function` starts a declaration instead of an
// expression. Same-line expressions follow `=`, `(`, `return`, and similar
// tokens. A line break makes it a declaration unless the previous token
// expects a continuation.
#[inline]
fn starts_declaration(prev: Option<TokenKind>, after_line_break: bool) -> bool {
    match prev {
        None => true,
        Some(
            TokenKind::Semicolon
            | TokenKind::OpenBrace
            | TokenKind::CloseBrace
            | TokenKind::Else
            | TokenKind::Export
            | TokenKind::Default
            | TokenKind::At
            | TokenKind::Do
            | TokenKind::Try
            | TokenKind::Finally,
        ) => true,
        Some(kind) if after_line_break => !continues_expression(kind),
        Some(_) => false,
    }
}

// Decides whether a line break before a class or function can still continue an
// expression.
#[inline]
fn continues_expression(kind: TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::Equals
            | TokenKind::Plus
            | TokenKind::Minus
            | TokenKind::Asterisk
            | TokenKind::Slash
            | TokenKind::Percent
            | TokenKind::AsteriskAsterisk
            | TokenKind::Ampersand
            | TokenKind::Bar
            | TokenKind::Caret
            | TokenKind::LessThan
            | TokenKind::GreaterThan
            | TokenKind::LessThanEquals
            | TokenKind::GreaterThanEquals
            | TokenKind::EqualsEquals
            | TokenKind::ExclamationEquals
            | TokenKind::EqualsEqualsEquals
            | TokenKind::ExclamationEqualsEquals
            | TokenKind::AmpersandAmpersand
            | TokenKind::BarBar
            | TokenKind::QuestionQuestion
            | TokenKind::PlusEquals
            | TokenKind::MinusEquals
            | TokenKind::AsteriskEquals
            | TokenKind::AsteriskAsteriskEquals
            | TokenKind::SlashEquals
            | TokenKind::PercentEquals
            | TokenKind::LessThanLessThan
            | TokenKind::GreaterThanGreaterThan
            | TokenKind::GreaterThanGreaterThanGreaterThan
            | TokenKind::LessThanLessThanEquals
            | TokenKind::GreaterThanGreaterThanEquals
            | TokenKind::GreaterThanGreaterThanGreaterThanEquals
            | TokenKind::AmpersandEquals
            | TokenKind::BarEquals
            | TokenKind::CaretEquals
            | TokenKind::QuestionQuestionEquals
            | TokenKind::OpenParen
            | TokenKind::Comma
            | TokenKind::OpenBracket
            | TokenKind::Colon
            | TokenKind::Question
            | TokenKind::Arrow
            | TokenKind::Return
            | TokenKind::Throw
            | TokenKind::New
            | TokenKind::TypeOf
            | TokenKind::Delete
            | TokenKind::Void
            | TokenKind::Await
            | TokenKind::Yield
            | TokenKind::In
            | TokenKind::InstanceOf
    )
}

// Decides whether `{` starts a block statement instead of an object literal.
// Uses the previous significant token because the lexer does not have parser
// context. Closing parentheses and statement keywords precede blocks; expression
// contexts such as `=`, `(`, `,`, or `:` precede object literals.
#[inline]
fn brace_starts_block(prev: Option<TokenKind>) -> bool {
    match prev {
        None => true,
        Some(
            TokenKind::Semicolon
            | TokenKind::OpenBrace
            | TokenKind::CloseBrace
            | TokenKind::CloseParen
            | TokenKind::Else
            | TokenKind::Do
            | TokenKind::Try
            | TokenKind::Finally,
        ) => true,
        Some(_) => false,
    }
}

// Decides whether `/` starts a regular expression literal. This uses the last
// significant token as a stand-in for parser context. After a value, `/` is
// division. Else it can start a regex.
#[inline]
fn allows_regex_after(prev: Option<TokenKind>) -> bool {
    match prev {
        None => true,
        Some(
            TokenKind::Identifier
            | TokenKind::NumericLiteral
            | TokenKind::StringLiteral
            | TokenKind::RegularExpressionLiteral
            | TokenKind::NoSubstitutionTemplateLiteral
            | TokenKind::TemplateTail
            | TokenKind::This
            | TokenKind::Super
            | TokenKind::True
            | TokenKind::False
            | TokenKind::Null
            | TokenKind::Undefined
            | TokenKind::CloseBracket
            | TokenKind::PlusPlus
            | TokenKind::MinusMinus,
        ) => false,
        Some(_) => true,
    }
}

#[inline]
fn is_unicode_ident_start(ch: char) -> bool {
    ch.is_alphabetic() || ch == '_' || ch == '$'
}

#[inline]
fn is_unicode_ident_continue(ch: char) -> bool {
    ch.is_alphanumeric() || matches!(ch, '_' | '$' | '\u{200C}' | '\u{200D}')
}

#[inline]
fn is_unicode_line_break(ch: char) -> bool {
    matches!(ch, '\u{2028}' | '\u{2029}')
}

#[inline]
fn is_unicode_whitespace(ch: char) -> bool {
    (ch.is_whitespace() && !is_unicode_line_break(ch)) || ch == '\u{FEFF}'
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::size_of;

    #[test]
    fn test_token_size_is_12_bytes() {
        assert_eq!(size_of::<Token>(), 12);
    }

    #[test]
    fn test_lexer_ascii_fast_path() {
        let code = "const foo = 42 + bar;";
        let mut lexer = Lexer::new(code);
        lexer.skip_trivia = true;

        let tokens: Vec<TokenKind> = std::iter::from_fn(|| {
            let tok = lexer.next_token();
            if tok.kind == TokenKind::Eof {
                None
            } else {
                Some(tok.kind)
            }
        })
        .collect();

        assert_eq!(
            tokens,
            vec![
                TokenKind::Const,
                TokenKind::Identifier,
                TokenKind::Equals,
                TokenKind::NumericLiteral,
                TokenKind::Plus,
                TokenKind::Identifier,
                TokenKind::Semicolon,
            ]
        );
    }

    #[test]
    fn test_unicode_identifiers() {
        let code = "let café = 42; αβ = 1; _ಠ_ಠ;";
        let mut lexer = Lexer::new(code);
        lexer.skip_trivia = true;

        let tokens: Vec<(TokenKind, &str)> = std::iter::from_fn(|| {
            let tok = lexer.next_token();
            if tok.kind == TokenKind::Eof {
                None
            } else {
                Some((tok.kind, tok.span_text(code)))
            }
        })
        .collect();

        assert_eq!(
            tokens,
            vec![
                (TokenKind::Let, "let"),
                (TokenKind::Identifier, "café"),
                (TokenKind::Equals, "="),
                (TokenKind::NumericLiteral, "42"),
                (TokenKind::Semicolon, ";"),
                (TokenKind::Identifier, "αβ"),
                (TokenKind::Equals, "="),
                (TokenKind::NumericLiteral, "1"),
                (TokenKind::Semicolon, ";"),
                (TokenKind::Identifier, "_ಠ_ಠ"),
                (TokenKind::Semicolon, ";"),
            ]
        );
    }

    #[test]
    fn test_unicode_whitespace_line_break_and_unknown() {
        let code = "a\u{00A0}b\u{2028}c§";
        let mut lexer = Lexer::new(code);

        let t1 = lexer.next_token();
        assert_eq!(t1.kind, TokenKind::Identifier);
        let t2 = lexer.next_token();
        assert_eq!(t2.kind, TokenKind::Whitespace);
        assert_eq!(t2.span_text(code), "\u{00A0}");
        let t3 = lexer.next_token();
        assert_eq!(t3.kind, TokenKind::Identifier);
        let t4 = lexer.next_token();
        assert_eq!(t4.kind, TokenKind::LineBreak);
        assert_eq!(t4.span_text(code), "\u{2028}");
        let t5 = lexer.next_token();
        assert_eq!(t5.kind, TokenKind::Identifier);
        let t6 = lexer.next_token();
        assert_eq!(t6.kind, TokenKind::Unknown);
        assert_eq!(t6.span_text(code), "§");
    }

    #[test]
    fn test_unicode_whitespace_is_trivia_when_skipped() {
        let code = "a\u{00A0}b";
        let mut lexer = Lexer::new(code);
        lexer.skip_trivia = true;

        assert_eq!(lexer.next_token().kind, TokenKind::Identifier);
        let next = lexer.next_token();
        assert_eq!(next.kind, TokenKind::Identifier);
        assert_eq!(next.span_text(code), "b");
    }

    #[test]
    fn test_unterminated_string_stops_before_line_break() {
        let code = "\"abc\nconst x = 1;";
        let mut lexer = Lexer::new(code);

        let t1 = lexer.next_token();
        assert_eq!(t1.kind, TokenKind::StringLiteral);
        assert_eq!(t1.span_text(code), "\"abc");

        let t2 = lexer.next_token();
        assert_eq!(t2.kind, TokenKind::LineBreak);
        assert_eq!(t2.span_text(code), "\n");

        let t3 = lexer.next_token();
        assert_eq!(t3.kind, TokenKind::Const);
    }

    #[test]
    fn test_string_line_continuation_stays_in_literal() {
        let code = "\"a\\\r\nb\" c";
        let mut lexer = Lexer::new(code);
        lexer.skip_trivia = true;

        let t1 = lexer.next_token();
        assert_eq!(t1.kind, TokenKind::StringLiteral);
        assert_eq!(t1.span_text(code), "\"a\\\r\nb\"");

        let t2 = lexer.next_token();
        assert_eq!(t2.kind, TokenKind::Identifier);
    }

    #[test]
    fn test_line_breaks_and_whitespace() {
        let code = "a\r\nb\n\tc\u{000B}\u{000C}d";
        let mut lexer = Lexer::new(code);

        let t1 = lexer.next_token();
        assert_eq!(t1.kind, TokenKind::Identifier);
        let t2 = lexer.next_token();
        assert_eq!(t2.kind, TokenKind::LineBreak);
        assert_eq!(t2.span_text(code), "\r\n");
        let t3 = lexer.next_token();
        assert_eq!(t3.kind, TokenKind::Identifier);
        let t4 = lexer.next_token();
        assert_eq!(t4.kind, TokenKind::LineBreak);
        assert_eq!(t4.span_text(code), "\n");
        let t5 = lexer.next_token();
        assert_eq!(t5.kind, TokenKind::Whitespace);
        assert_eq!(t5.span_text(code), "\t");
        let t6 = lexer.next_token();
        assert_eq!(t6.kind, TokenKind::Identifier);
        let t7 = lexer.next_token();
        assert_eq!(t7.kind, TokenKind::Whitespace);
        assert_eq!(t7.span_text(code), "\u{000B}\u{000C}");
        let t8 = lexer.next_token();
        assert_eq!(t8.kind, TokenKind::Identifier);
    }

    #[test]
    fn test_scan_number_formats() {
        let code = "0xFF 0b1010 0o755 3.14 1e-4 100n 1_000_000";
        let mut lexer = Lexer::new(code);
        lexer.skip_trivia = true;

        let mut count = 0;
        loop {
            let tok = lexer.next_token();
            if tok.kind == TokenKind::Eof {
                break;
            }
            assert_eq!(tok.kind, TokenKind::NumericLiteral);
            count += 1;
        }
        assert_eq!(count, 7);
    }

    #[test]
    fn test_scan_string_and_template_literals() {
        let code = "\"hello \\\"world\\\"\" `simple template` 'single' `head ${";
        let mut lexer = Lexer::new(code);
        lexer.skip_trivia = true;

        let t1 = lexer.next_token();
        assert_eq!(t1.kind, TokenKind::StringLiteral);
        assert_eq!(t1.span_text(code), "\"hello \\\"world\\\"\"");

        let t2 = lexer.next_token();
        assert_eq!(t2.kind, TokenKind::NoSubstitutionTemplateLiteral);
        assert_eq!(t2.span_text(code), "`simple template`");

        let t3 = lexer.next_token();
        assert_eq!(t3.kind, TokenKind::StringLiteral);
        assert_eq!(t3.span_text(code), "'single'");

        let t4 = lexer.next_token();
        assert_eq!(t4.kind, TokenKind::TemplateHead);
        assert_eq!(t4.span_text(code), "`head ${");
    }

    fn collect_tokens<'a>(code: &'a str, skip_trivia: bool) -> Vec<(TokenKind, &'a str)> {
        let mut lexer = Lexer::new(code);
        lexer.skip_trivia = skip_trivia;
        std::iter::from_fn(|| {
            let tok = lexer.next_token();
            if tok.kind == TokenKind::Eof {
                None
            } else {
                Some((tok.kind, tok.span_text(code)))
            }
        })
        .collect()
    }

    #[test]
    fn test_template_middle_and_tail() {
        let code = "`a${ x }b${ y }c` }";
        let tokens = collect_tokens(code, true);

        assert_eq!(
            tokens,
            vec![
                (TokenKind::TemplateHead, "`a${"),
                (TokenKind::Identifier, "x"),
                (TokenKind::TemplateMiddle, "}b${"),
                (TokenKind::Identifier, "y"),
                (TokenKind::TemplateTail, "}c`"),
                (TokenKind::CloseBrace, "}"),
            ]
        );
    }

    #[test]
    fn test_nested_templates_and_braces() {
        let code = "`a${ {k: v} }tail` `o${ `i${x}` }e`";
        let tokens = collect_tokens(code, true);

        assert_eq!(
            tokens,
            vec![
                (TokenKind::TemplateHead, "`a${"),
                (TokenKind::OpenBrace, "{"),
                (TokenKind::Identifier, "k"),
                (TokenKind::Colon, ":"),
                (TokenKind::Identifier, "v"),
                (TokenKind::CloseBrace, "}"),
                (TokenKind::TemplateTail, "}tail`"),
                (TokenKind::TemplateHead, "`o${"),
                (TokenKind::TemplateHead, "`i${"),
                (TokenKind::Identifier, "x"),
                (TokenKind::TemplateTail, "}`"),
                (TokenKind::TemplateTail, "}e`"),
            ]
        );
    }

    #[test]
    fn test_regex_literal_vs_division() {
        let code = "const re = /ab+c/gi; const q = a / b;";
        let tokens = collect_tokens(code, true);

        assert_eq!(
            tokens,
            vec![
                (TokenKind::Const, "const"),
                (TokenKind::Identifier, "re"),
                (TokenKind::Equals, "="),
                (TokenKind::RegularExpressionLiteral, "/ab+c/gi"),
                (TokenKind::Semicolon, ";"),
                (TokenKind::Const, "const"),
                (TokenKind::Identifier, "q"),
                (TokenKind::Equals, "="),
                (TokenKind::Identifier, "a"),
                (TokenKind::Slash, "/"),
                (TokenKind::Identifier, "b"),
                (TokenKind::Semicolon, ";"),
            ]
        );
    }

    #[test]
    fn test_regex_escapes_and_character_class() {
        let code = "return /a\\/b[/]c/g;";
        let tokens = collect_tokens(code, true);

        assert_eq!(
            tokens,
            vec![
                (TokenKind::Return, "return"),
                (TokenKind::RegularExpressionLiteral, "/a\\/b[/]c/g"),
                (TokenKind::Semicolon, ";"),
            ]
        );
    }

    #[test]
    fn test_unterminated_regex_stops_before_line_break() {
        let code = "x = /abc\nconst y = 1;";
        let tokens = collect_tokens(code, true);

        assert_eq!(
            tokens,
            vec![
                (TokenKind::Identifier, "x"),
                (TokenKind::Equals, "="),
                (TokenKind::RegularExpressionLiteral, "/abc"),
                (TokenKind::Const, "const"),
                (TokenKind::Identifier, "y"),
                (TokenKind::Equals, "="),
                (TokenKind::NumericLiteral, "1"),
                (TokenKind::Semicolon, ";"),
            ]
        );
    }

    #[test]
    fn test_trivia_does_not_hide_division_context() {
        let tokens = collect_tokens("a / b; x = /re/;", false);
        let slash = tokens
            .iter()
            .find(|(kind, _)| *kind == TokenKind::Slash)
            .expect("division slash");
        assert_eq!(slash.1, "/");
        assert!(tokens
            .iter()
            .any(|(kind, text)| *kind == TokenKind::RegularExpressionLiteral && *text == "/re/"));
    }

    #[test]
    fn test_regex_after_value_uses_division() {
        let code = "a / /b/ / c";
        let tokens = collect_tokens(code, true);

        assert_eq!(
            tokens,
            vec![
                (TokenKind::Identifier, "a"),
                (TokenKind::Slash, "/"),
                (TokenKind::RegularExpressionLiteral, "/b/"),
                (TokenKind::Slash, "/"),
                (TokenKind::Identifier, "c"),
            ]
        );
    }

    #[test]
    fn test_regex_after_control_flow_parentheses() {
        let code = "if (x) /re/.test(y); while (a) /b/g; for (i = 0; i < n; i++) /c/;";
        let tokens = collect_tokens(code, true);
        let regexes: Vec<&str> = tokens
            .iter()
            .filter(|(kind, _)| *kind == TokenKind::RegularExpressionLiteral)
            .map(|(_, text)| *text)
            .collect();
        assert_eq!(regexes, vec!["/re/", "/b/g", "/c/"]);
    }

    #[test]
    fn test_regex_after_block_braces() {
        let code = "if (x) { y(); } /re/.test(z); { q(); } /b/;";
        let tokens = collect_tokens(code, true);
        let regexes: Vec<&str> = tokens
            .iter()
            .filter(|(kind, _)| *kind == TokenKind::RegularExpressionLiteral)
            .map(|(_, text)| *text)
            .collect();
        assert_eq!(regexes, vec!["/re/", "/b/"]);
    }

    #[test]
    fn test_regex_after_class_declaration_braces() {
        let code = "class A {} /re/.test(z); class B { m() {} } /b/; interface I {} /i/; enum E { A } /e/;";
        let tokens = collect_tokens(code, true);
        let regexes: Vec<&str> = tokens
            .iter()
            .filter(|(kind, _)| *kind == TokenKind::RegularExpressionLiteral)
            .map(|(_, text)| *text)
            .collect();
        assert_eq!(regexes, vec!["/re/", "/b/", "/i/", "/e/"]);

        let code = "foo()\nclass A {}\n/re/";
        let tokens = collect_tokens(code, true);
        assert!(tokens
            .iter()
            .any(|(kind, text)| *kind == TokenKind::RegularExpressionLiteral && *text == "/re/"));
    }

    #[test]
    fn test_regex_after_switch_case_blocks() {
        let code =
            "switch (x) { case 1: { a(); } /re/; case 2: foo(); { b(); } /b/; default: { } /d/; }";
        let tokens = collect_tokens(code, true);
        let regexes: Vec<&str> = tokens
            .iter()
            .filter(|(kind, _)| *kind == TokenKind::RegularExpressionLiteral)
            .map(|(_, text)| *text)
            .collect();
        assert_eq!(regexes, vec!["/re/", "/b/", "/d/"]);
    }

    #[test]
    fn test_regex_after_case_block_with_ternary() {
        let code = "switch (x) { case a ? b : c: { } /re/; case { k: 1 }.k: { } /b/; }";
        let tokens = collect_tokens(code, true);
        let regexes: Vec<&str> = tokens
            .iter()
            .filter(|(kind, _)| *kind == TokenKind::RegularExpressionLiteral)
            .map(|(_, text)| *text)
            .collect();
        assert_eq!(regexes, vec!["/re/", "/b/"]);
    }

    #[test]
    fn test_regex_after_function_declaration_braces() {
        let code = "function f() {} /re/; async function g() {} /b/;";
        let tokens = collect_tokens(code, true);
        let regexes: Vec<&str> = tokens
            .iter()
            .filter(|(kind, _)| *kind == TokenKind::RegularExpressionLiteral)
            .map(|(_, text)| *text)
            .collect();
        assert_eq!(regexes, vec!["/re/", "/b/"]);
    }

    #[test]
    fn test_regex_after_function_and_arrow_expressions_uses_division() {
        let code = "const f = function() {} / 2; const g = () => {} / 2; const h = async function() {} / 2;";
        let tokens = collect_tokens(code, true);
        assert!(tokens
            .iter()
            .any(|(kind, text)| *kind == TokenKind::Slash && *text == "/"));
        assert!(!tokens
            .iter()
            .any(|(kind, _)| *kind == TokenKind::RegularExpressionLiteral));
    }

    #[test]
    fn test_regex_after_class_expression_uses_division() {
        let code =
            "const C = class {} / 2; const D = class { m() {} } / 3; const E =\nclass {} / 4;";
        let tokens = collect_tokens(code, true);
        assert!(tokens
            .iter()
            .any(|(kind, text)| *kind == TokenKind::Slash && *text == "/"));
        assert!(!tokens
            .iter()
            .any(|(kind, _)| *kind == TokenKind::RegularExpressionLiteral));
    }

    #[test]
    fn test_regex_after_object_literal_uses_division() {
        let code = "const x = {} / 2; const y = {a: {b: 1}} / 3;";
        let tokens = collect_tokens(code, true);
        assert!(tokens
            .iter()
            .any(|(kind, text)| *kind == TokenKind::Slash && *text == "/"));
        assert!(!tokens
            .iter()
            .any(|(kind, _)| *kind == TokenKind::RegularExpressionLiteral));
    }

    #[test]
    fn test_regex_after_non_control_parentheses_uses_division() {
        let code = "const q = (a) / b; const r = f(x) / 2;";
        let tokens = collect_tokens(code, true);
        assert!(tokens
            .iter()
            .any(|(kind, text)| *kind == TokenKind::Slash && *text == "/"));
        assert!(!tokens
            .iter()
            .any(|(kind, _)| *kind == TokenKind::RegularExpressionLiteral));
    }

    #[test]
    fn test_scan_arithmetic_and_bitwise_operators() {
        let code = "a % b ^ c %= d ^= e ** f **= g";
        let mut lexer = Lexer::new(code);
        lexer.skip_trivia = true;

        let kinds: Vec<TokenKind> = std::iter::from_fn(|| {
            let tok = lexer.next_token();
            if tok.kind == TokenKind::Eof {
                None
            } else {
                Some(tok.kind)
            }
        })
        .collect();

        assert_eq!(
            kinds,
            vec![
                TokenKind::Identifier,
                TokenKind::Percent,
                TokenKind::Identifier,
                TokenKind::Caret,
                TokenKind::Identifier,
                TokenKind::PercentEquals,
                TokenKind::Identifier,
                TokenKind::CaretEquals,
                TokenKind::Identifier,
                TokenKind::AsteriskAsterisk,
                TokenKind::Identifier,
                TokenKind::AsteriskAsteriskEquals,
                TokenKind::Identifier,
            ]
        );
    }

    #[test]
    fn test_scan_shift_operators() {
        let code = "a << b <<= c >> d >>= e >>> f >>>= g";
        let mut lexer = Lexer::new(code);
        lexer.skip_trivia = true;

        let tokens: Vec<(TokenKind, &str)> = std::iter::from_fn(|| {
            let tok = lexer.next_token();
            if tok.kind == TokenKind::Eof {
                None
            } else {
                Some((tok.kind, tok.span_text(code)))
            }
        })
        .collect();

        assert_eq!(
            tokens,
            vec![
                (TokenKind::Identifier, "a"),
                (TokenKind::LessThanLessThan, "<<"),
                (TokenKind::Identifier, "b"),
                (TokenKind::LessThanLessThanEquals, "<<="),
                (TokenKind::Identifier, "c"),
                (TokenKind::GreaterThanGreaterThan, ">>"),
                (TokenKind::Identifier, "d"),
                (TokenKind::GreaterThanGreaterThanEquals, ">>="),
                (TokenKind::Identifier, "e"),
                (TokenKind::GreaterThanGreaterThanGreaterThan, ">>>"),
                (TokenKind::Identifier, "f"),
                (TokenKind::GreaterThanGreaterThanGreaterThanEquals, ">>>="),
                (TokenKind::Identifier, "g"),
            ]
        );
    }

    #[test]
    fn test_scan_comments_and_operators() {
        let code = "a ?? b ??= c ?. d === e !== f => g // comment\n/* block */ h";
        let mut lexer = Lexer::new(code);
        lexer.skip_trivia = true;

        let kinds: Vec<TokenKind> = std::iter::from_fn(|| {
            let tok = lexer.next_token();
            if tok.kind == TokenKind::Eof {
                None
            } else {
                Some(tok.kind)
            }
        })
        .collect();

        assert_eq!(
            kinds,
            vec![
                TokenKind::Identifier,
                TokenKind::QuestionQuestion,
                TokenKind::Identifier,
                TokenKind::QuestionQuestionEquals,
                TokenKind::Identifier,
                TokenKind::QuestionDot,
                TokenKind::Identifier,
                TokenKind::EqualsEqualsEquals,
                TokenKind::Identifier,
                TokenKind::ExclamationEqualsEquals,
                TokenKind::Identifier,
                TokenKind::Arrow,
                TokenKind::Identifier,
                TokenKind::Identifier,
            ]
        );
    }

    fn lex_and_diagnostics(code: &str) -> DiagnosticsBag {
        let mut lexer = Lexer::new(code);
        lexer.skip_trivia = true;
        loop {
            let tok = lexer.next_token();
            if tok.kind == TokenKind::Eof {
                break;
            }
        }
        lexer.take_diagnostics()
    }

    #[test]
    fn test_lexer_emits_unterminated_diagnostics() {
        let bag = lex_and_diagnostics("const s = \"abc\n");
        assert!(bag.iter().any(|d| d.code == crate::diagnostics::codes::UNTERMINATED_STRING));

        let bag = lex_and_diagnostics("const t = `abc");
        assert!(bag.iter().any(|d| d.code == crate::diagnostics::codes::UNTERMINATED_TEMPLATE));

        let bag = lex_and_diagnostics("/* never closed");
        assert!(bag.iter().any(|d| d.code == crate::diagnostics::codes::UNTERMINATED_COMMENT));
    }

    #[test]
    fn test_lexer_emits_invalid_escape_number_and_character() {
        let bag = lex_and_diagnostics("const s = \"\\q\";");
        assert!(bag.iter().any(|d| d.code == crate::diagnostics::codes::INVALID_ESCAPE));

        let bag = lex_and_diagnostics("const n = 0x;");
        assert!(bag.iter().any(|d| d.code == crate::diagnostics::codes::INVALID_NUMERIC_LITERAL));

        let bag = lex_and_diagnostics("const x = #;");
        assert!(bag.iter().any(|d| d.code == crate::diagnostics::codes::INVALID_CHARACTER));
    }

    #[test]
    fn test_lexer_valid_source_has_no_diagnostics() {
        let bag = lex_and_diagnostics("const s = \"hello\\n\"; const t = `a${x}b`;");
        assert!(bag.is_empty(), "unexpected diagnostics: {:?}", bag.as_slice());
    }
}
