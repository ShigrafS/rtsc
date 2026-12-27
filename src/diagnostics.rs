// Zero-cost cold diagnostic reporting and error emission infrastructure.
// Keeps hot paths free of formatting and allocations; renders rich compiler diagnostics on demand.

use std::cmp::Ordering;

use crate::checker::TypeId;
use crate::interner::{NameId, StringInterner};
use crate::span::{char_display_width, floor_char_boundary, LineStarts, Span};

/// Stable diagnostic code conventions.
///
/// Codes are grouped by compiler phase so tooling can classify diagnostics
/// without parsing message text:
/// - `1xxx` lexical / scanner errors
/// - `2xxx` syntax / parser errors
/// - `3xxx` binder and scope errors
/// - `4xxx` type-checker errors
/// - `5xxx` emitter errors
///
/// Codes must never be renumbered once shipped. Add new codes at the end of a
/// range instead.
pub mod codes {
    // Lexical (1xxx)
    pub const INVALID_CHARACTER: u16 = 1001;
    pub const UNTERMINATED_STRING: u16 = 1002;
    pub const UNTERMINATED_TEMPLATE: u16 = 1003;
    pub const UNTERMINATED_COMMENT: u16 = 1004;
    pub const INVALID_ESCAPE: u16 = 1005;
    pub const INVALID_NUMERIC_LITERAL: u16 = 1006;

    // Syntax / parser (2xxx)
    pub const UNEXPECTED_TOKEN: u16 = 2001;
    pub const UNEXPECTED_EOF: u16 = 2002;
    pub const MISSING_DELIMITER: u16 = 2003;
    pub const INVALID_DECLARATION: u16 = 2004;
    pub const INVALID_EXPRESSION: u16 = 2005;
    pub const INVALID_STATEMENT: u16 = 2006;

    // Binder (3xxx)
    pub const DUPLICATE_DECLARATION: u16 = 3001;
    pub const UNRESOLVED_IDENTIFIER: u16 = 3002;
    pub const INVALID_SCOPE_REFERENCE: u16 = 3003;
    pub const INVALID_DECLARATION_CONTEXT: u16 = 3004;

    // Type checker (4xxx)
    pub const TYPE_MISMATCH: u16 = 4001;
    pub const INVALID_OPERATOR_OPERANDS: u16 = 4002;
    pub const INVALID_CALL: u16 = 4003;
    pub const INVALID_PROPERTY_ACCESS: u16 = 4004;
    pub const INCOMPATIBLE_RETURN_TYPE: u16 = 4005;

    // Emitter (5xxx)
    pub const EMIT_ERROR: u16 = 5001;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum DiagnosticSeverity {
    Error = 0,
    Warning = 1,
    Info = 2,
    Hint = 3,
}

impl DiagnosticSeverity {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Info => "info",
            Self::Hint => "hint",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum DiagnosticCategory {
    Lexical,
    Syntax,
    Binder,
    TypeCheck,
    Emitter,
    Other,
}

impl DiagnosticCategory {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Lexical => "lexical",
            Self::Syntax => "syntax",
            Self::Binder => "binder",
            Self::TypeCheck => "type-check",
            Self::Emitter => "emitter",
            Self::Other => "other",
        }
    }
}

/// Secondary span or note that adds context to a primary diagnostic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelatedDiagnostic {
    pub span: Span,
    pub message: String,
}

impl RelatedDiagnostic {
    pub fn new(span: Span, message: impl Into<String>) -> Self {
        Self {
            span,
            message: message.into(),
        }
    }
}

/// Optional machine-readable fix-it metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagnosticSuggestion {
    pub message: String,
    pub span: Span,
    pub replacement: String,
}

impl DiagnosticSuggestion {
    pub fn new(span: Span, replacement: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            span,
            replacement: replacement.into(),
        }
    }
}

// Structured diagnostic payload kept compact during compilation
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiagnosticKind {
    UnexpectedToken {
        expected: &'static str,
        found: &'static str,
    },
    UnexpectedEof {
        expected: &'static str,
    },
    UnterminatedString,
    UnterminatedComment,
    UnterminatedTemplate,
    InvalidCharacter,
    InvalidEscape,
    InvalidNumericLiteral,
    MissingDelimiter {
        expected: &'static str,
    },
    InvalidDeclaration(&'static str),
    InvalidExpression(&'static str),
    InvalidStatement(&'static str),
    DuplicateDeclaration(NameId),
    UnresolvedIdentifier(NameId),
    InvalidScopeReference,
    InvalidDeclarationContext(&'static str),
    CannotFindName(NameId),
    TypeMismatch {
        expected: TypeId,
        found: TypeId,
    },
    InvalidOperatorOperands {
        operator: &'static str,
    },
    InvalidCall,
    InvalidPropertyAccess,
    IncompatibleReturn {
        expected: TypeId,
        found: TypeId,
    },
    SyntaxError(&'static str),
    Custom(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub code: u16,
    pub severity: DiagnosticSeverity,
    pub span: Span,
    pub kind: DiagnosticKind,
    pub related: Vec<RelatedDiagnostic>,
    pub notes: Vec<String>,
    pub help: Option<String>,
    pub suggestion: Option<DiagnosticSuggestion>,
}

impl Diagnostic {
    pub fn new(code: u16, severity: DiagnosticSeverity, span: Span, kind: DiagnosticKind) -> Self {
        Self {
            code,
            severity,
            span,
            kind,
            related: Vec::new(),
            notes: Vec::new(),
            help: None,
            suggestion: None,
        }
    }

    pub fn error(code: u16, span: Span, kind: DiagnosticKind) -> Self {
        Self::new(code, DiagnosticSeverity::Error, span, kind)
    }

    pub fn warning(code: u16, span: Span, kind: DiagnosticKind) -> Self {
        Self::new(code, DiagnosticSeverity::Warning, span, kind)
    }

    pub fn info(code: u16, span: Span, kind: DiagnosticKind) -> Self {
        Self::new(code, DiagnosticSeverity::Info, span, kind)
    }

    pub fn hint(code: u16, span: Span, kind: DiagnosticKind) -> Self {
        Self::new(code, DiagnosticSeverity::Hint, span, kind)
    }

    pub fn with_related(mut self, span: Span, message: impl Into<String>) -> Self {
        self.related.push(RelatedDiagnostic::new(span, message));
        self
    }

    pub fn with_note(mut self, note: impl Into<String>) -> Self {
        self.notes.push(note.into());
        self
    }

    pub fn with_help(mut self, help: impl Into<String>) -> Self {
        self.help = Some(help.into());
        self
    }

    pub fn with_suggestion(mut self, suggestion: DiagnosticSuggestion) -> Self {
        self.suggestion = Some(suggestion);
        self
    }

    /// Category derived from the stable code convention.
    pub fn category(&self) -> DiagnosticCategory {
        match self.code {
            1000..=1999 => DiagnosticCategory::Lexical,
            2000..=2999 => DiagnosticCategory::Syntax,
            3000..=3999 => DiagnosticCategory::Binder,
            4000..=4999 => DiagnosticCategory::TypeCheck,
            5000..=5999 => DiagnosticCategory::Emitter,
            _ => DiagnosticCategory::Other,
        }
    }

    // Resolves diagnostic message string using optional interner for interned names
    pub fn message(&self, interner: Option<&StringInterner>) -> String {
        match &self.kind {
            DiagnosticKind::UnexpectedToken { expected, found } => {
                format!("expected '{}', found '{}'", expected, found)
            }
            DiagnosticKind::UnexpectedEof { expected } => {
                format!("expected '{}', reached end of file", expected)
            }
            DiagnosticKind::UnterminatedString => "unterminated string literal".to_string(),
            DiagnosticKind::UnterminatedComment => "unterminated multi-line comment".to_string(),
            DiagnosticKind::UnterminatedTemplate => "unterminated template literal".to_string(),
            DiagnosticKind::InvalidCharacter => "invalid character".to_string(),
            DiagnosticKind::InvalidEscape => "invalid escape sequence".to_string(),
            DiagnosticKind::InvalidNumericLiteral => "invalid numeric literal".to_string(),
            DiagnosticKind::MissingDelimiter { expected } => {
                format!("missing closing '{}'", expected)
            }
            DiagnosticKind::InvalidDeclaration(detail) => {
                format!("invalid declaration: {}", detail)
            }
            DiagnosticKind::InvalidExpression(detail) => {
                format!("invalid expression: {}", detail)
            }
            DiagnosticKind::InvalidStatement(detail) => {
                format!("invalid statement: {}", detail)
            }
            DiagnosticKind::DuplicateDeclaration(name_id) => {
                format!("duplicate declaration of '{}'", resolve_name(*name_id, interner))
            }
            DiagnosticKind::UnresolvedIdentifier(name_id) => {
                format!("cannot resolve identifier '{}'", resolve_name(*name_id, interner))
            }
            DiagnosticKind::InvalidScopeReference => "invalid scope reference".to_string(),
            DiagnosticKind::InvalidDeclarationContext(detail) => {
                format!("invalid declaration context: {}", detail)
            }
            DiagnosticKind::CannotFindName(name_id) => {
                if let Some(interner) = interner {
                    let name = interner.resolve(*name_id).unwrap_or("<unknown>");
                    format!("cannot find name '{}'", name)
                } else {
                    format!("cannot find name (id: {:?})", name_id)
                }
            }
            DiagnosticKind::TypeMismatch { expected, found } => {
                format!(
                    "type mismatch: expected TypeId({}), found TypeId({})",
                    expected.0, found.0
                )
            }
            DiagnosticKind::InvalidOperatorOperands { operator } => {
                format!("invalid operands for operator '{}'", operator)
            }
            DiagnosticKind::InvalidCall => "invalid call expression".to_string(),
            DiagnosticKind::InvalidPropertyAccess => "invalid property access".to_string(),
            DiagnosticKind::IncompatibleReturn { expected, found } => {
                format!(
                    "incompatible return type: expected TypeId({}), found TypeId({})",
                    expected.0, found.0
                )
            }
            DiagnosticKind::SyntaxError(msg) => msg.to_string(),
            DiagnosticKind::Custom(msg) => msg.clone(),
        }
    }
}

fn resolve_name(name_id: NameId, interner: Option<&StringInterner>) -> String {
    interner
        .and_then(|i| i.resolve(name_id))
        .unwrap_or("<unknown>")
        .to_string()
}

// Collector for diagnostics produced across scanner, parser, binder, and checker
#[derive(Debug, Clone)]
pub struct DiagnosticsBag {
    diagnostics: Vec<Diagnostic>,
    max_diagnostics: usize,
    suppressed: usize,
}

impl Default for DiagnosticsBag {
    fn default() -> Self {
        Self::new()
    }
}

impl DiagnosticsBag {
    pub const DEFAULT_MAX_DIAGNOSTICS: usize = 1000;

    pub fn new() -> Self {
        Self {
            diagnostics: Vec::with_capacity(16),
            max_diagnostics: Self::DEFAULT_MAX_DIAGNOSTICS,
            suppressed: 0,
        }
    }

    /// Sets the maximum number of retained diagnostics. Zero means unlimited.
    pub fn set_max_diagnostics(&mut self, max: usize) {
        self.max_diagnostics = max;
    }

    #[inline]
    pub fn add(&mut self, diagnostic: Diagnostic) {
        if self.max_diagnostics != 0 && self.diagnostics.len() >= self.max_diagnostics {
            self.suppressed += 1;
            return;
        }
        self.diagnostics.push(diagnostic);
    }

    #[inline]
    pub fn error(&mut self, code: u16, span: Span, kind: DiagnosticKind) {
        self.add(Diagnostic::error(code, span, kind));
    }

    #[inline]
    pub fn warning(&mut self, code: u16, span: Span, kind: DiagnosticKind) {
        self.add(Diagnostic::warning(code, span, kind));
    }

    #[inline]
    pub fn has_errors(&self) -> bool {
        self.diagnostics
            .iter()
            .any(|d| d.severity == DiagnosticSeverity::Error)
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.diagnostics.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.diagnostics.is_empty()
    }

    #[inline]
    pub fn suppressed_count(&self) -> usize {
        self.suppressed
    }

    pub fn error_count(&self) -> usize {
        self.count_severity(DiagnosticSeverity::Error)
    }

    pub fn warning_count(&self) -> usize {
        self.count_severity(DiagnosticSeverity::Warning)
    }

    pub fn count_severity(&self, severity: DiagnosticSeverity) -> usize {
        self.diagnostics
            .iter()
            .filter(|d| d.severity == severity)
            .count()
    }

    pub fn iter(&self) -> std::slice::Iter<'_, Diagnostic> {
        self.diagnostics.iter()
    }

    pub fn as_slice(&self) -> &[Diagnostic] {
        &self.diagnostics
    }

    pub fn clear(&mut self) {
        self.diagnostics.clear();
        self.suppressed = 0;
    }

    pub fn merge(&mut self, other: &DiagnosticsBag) {
        for diag in &other.diagnostics {
            self.add(diag.clone());
        }
        self.suppressed += other.suppressed;
    }

    /// Sorts diagnostics deterministically by source position, then severity,
    /// code and message-insensitive payload order.
    pub fn sort(&mut self) {
        self.diagnostics.sort_by(compare_diagnostics);
    }

    /// Returns diagnostics sorted without modifying the bag.
    pub fn sorted(&self) -> Vec<&Diagnostic> {
        let mut refs: Vec<&Diagnostic> = self.diagnostics.iter().collect();
        refs.sort_by(|a, b| compare_diagnostics(a, b));
        refs
    }

    pub fn render_json(
        &self,
        src: &str,
        file_name: &str,
        interner: Option<&StringInterner>,
    ) -> String {
        let mut out = String::from("{");
        out.push_str(&format!("\"file\":{},", json_string(file_name)));
        out.push_str(&format!("\"diagnostic_count\":{},", self.len()));
        out.push_str(&format!("\"suppressed_count\":{},", self.suppressed));
        out.push_str(&format!("\"error_count\":{},", self.error_count()));
        out.push_str(&format!("\"warning_count\":{},", self.warning_count()));
        out.push_str("\"diagnostics\":[");
        for (idx, diag) in self.sorted().iter().enumerate() {
            if idx > 0 {
                out.push(',');
            }
            out.push_str(&diagnostic_to_json(diag, src, file_name, interner));
        }
        out.push_str("]}");
        out
    }

    pub fn format_all(
        &self,
        src: &str,
        file_name: &str,
        interner: Option<&StringInterner>,
    ) -> String {
        let mut out = String::new();
        for diag in self.sorted() {
            out.push_str(&DiagnosticFormatter::format(diag, src, file_name, interner));
        }
        out
    }
}

fn compare_diagnostics(a: &Diagnostic, b: &Diagnostic) -> Ordering {
    a.span
        .start
        .cmp(&b.span.start)
        .then_with(|| a.span.end.cmp(&b.span.end))
        .then_with(|| (a.severity as u8).cmp(&(b.severity as u8)))
        .then_with(|| a.code.cmp(&b.code))
}

/// Formatting options for human-readable diagnostic output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiagnosticFormatOptions {
    /// Number of columns a tab advances to.
    pub tab_width: usize,
    /// Lines wider than this many display columns are windowed with `...`.
    pub max_line_width: usize,
    /// Render `related`, `note`, and `help` lines.
    pub show_notes: bool,
    pub show_related: bool,
}

impl Default for DiagnosticFormatOptions {
    fn default() -> Self {
        Self {
            tab_width: 4,
            max_line_width: 160,
            show_notes: true,
            show_related: true,
        }
    }
}

// Pretty-printer for diagnostics with source line snippet and carets
pub struct DiagnosticFormatter;

impl DiagnosticFormatter {
    pub fn format(
        diag: &Diagnostic,
        src: &str,
        file_name: &str,
        interner: Option<&StringInterner>,
    ) -> String {
        Self::format_with_options(
            diag,
            src,
            file_name,
            interner,
            DiagnosticFormatOptions::default(),
        )
    }

    pub fn format_with_options(
        diag: &Diagnostic,
        src: &str,
        file_name: &str,
        interner: Option<&StringInterner>,
        opts: DiagnosticFormatOptions,
    ) -> String {
        let width_opts = RenderOptions::from(opts);
        let span = diag.span.clamped(src.len());
        let line_starts = LineStarts::new(src);
        let message = diag.message(interner);

        let start_line = line_starts.line_index(span.start);
        let mut end_line = line_starts.line_index(span.end);
        // A span ending exactly at the start of the next line does not cover
        // that line (for example a multi-line span that includes its newline).
        if span.end > span.start && end_line > start_line {
            let next_start = line_starts.line_start(end_line);
            if span.end == next_start {
                end_line -= 1;
            }
        }
        end_line = end_line.max(start_line);

        let line_no = (start_line + 1) as u32;
        let char_col = line_starts.char_column(src, span.start);
        let gutter = format!("{}", end_line + 1).len();

        let mut out = String::new();
        out.push_str(&format!(
            "{}[TS{}]: {}\n",
            diag.severity.name(),
            diag.code,
            message
        ));
        out.push_str(&format!(
            "{}--> {}:{}:{}\n",
            " ".repeat(gutter + 1),
            file_name,
            line_no,
            char_col
        ));

        for line_idx in start_line..=end_line {
            let line_start = line_starts.line_start(line_idx);
            let line_end = line_starts.line_end(src, line_idx);
            let line_text = src
                .get(line_start as usize..line_end as usize)
                .unwrap_or("");
            let cells = expand_line_cells(line_text, width_opts.tab_width);
            let total_width: usize = cells.iter().map(|c| c.width).sum();

            let (underline_start_col, underline_end_col) = underline_columns(
                src,
                line_start,
                line_end,
                span,
                line_idx,
                start_line,
                end_line,
                width_opts.tab_width,
            );
            let underline_start = underline_start_col.min(total_width);
            let underline_width = underline_end_col
                .saturating_sub(underline_start_col)
                .max(1);

            let (window_start, window_end, prefix, suffix) =
                compute_window(total_width, underline_start, underline_width, width_opts.max_line_width);

            let rendered_line = render_cells(&cells, window_start, window_end);
            let prefix_width = if prefix { 3 } else { 0 };
            let caret_start = if prefix {
                underline_start.saturating_sub(window_start) + prefix_width
            } else {
                underline_start.saturating_sub(window_start)
            };
            let caret_len = underline_width
                .min(total_width.saturating_sub(underline_start).max(1))
                .max(1);

            let line_num = format!("{}", line_idx + 1);
            let pad = " ".repeat(gutter.saturating_sub(line_num.len()) + 1);
            out.push_str(&format!("{} |\n", pad));
            out.push_str(&format!("{} | {}{}{}\n", line_num, prefix_str(prefix), rendered_line, prefix_str(suffix)));
            out.push_str(&format!(
                "{} | {}{}\n",
                " ".repeat(gutter),
                " ".repeat(caret_start),
                "^".repeat(caret_len)
            ));
        }

        if opts.show_related {
            for rel in &diag.related {
                let rel_span = rel.span.clamped(src.len());
                let rel_line = line_starts.line_index(rel_span.start) + 1;
                let rel_col = line_starts.char_column(src, rel_span.start);
                out.push_str(&format!(
                    "  = related: {} ({}:{}:{})\n",
                    rel.message, file_name, rel_line, rel_col
                ));
            }
        }
        if opts.show_notes {
            for note in &diag.notes {
                out.push_str(&format!("  = note: {}\n", note));
            }
            if let Some(help) = &diag.help {
                out.push_str(&format!("  = help: {}\n", help));
            }
            if let Some(suggestion) = &diag.suggestion {
                let sug_span = suggestion.span.clamped(src.len());
                let sug_line = line_starts.line_index(sug_span.start) + 1;
                out.push_str(&format!(
                    "  = help: {} (replace with `{}` at line {})\n",
                    suggestion.message, suggestion.replacement, sug_line
                ));
            }
        }

        out
    }
}

struct RenderOptions {
    tab_width: usize,
    max_line_width: usize,
}

impl From<DiagnosticFormatOptions> for RenderOptions {
    fn from(opts: DiagnosticFormatOptions) -> Self {
        Self {
            tab_width: opts.tab_width.max(1),
            max_line_width: opts.max_line_width.max(16),
        }
    }
}

struct DisplayCell {
    ch: char,
    width: usize,
}

fn expand_line_cells(line: &str, tab_width: usize) -> Vec<DisplayCell> {
    let mut cells = Vec::with_capacity(line.len());
    let mut column = 0usize;
    for ch in line.chars() {
        let width = char_display_width(ch, column, tab_width);
        match ch {
            '\t' => {
                for _ in 0..width {
                    cells.push(DisplayCell { ch: ' ', width: 1 });
                }
            }
            '\r' => {}
            _ => cells.push(DisplayCell { ch, width }),
        }
        column += width;
    }
    cells
}

fn render_cells(cells: &[DisplayCell], from_col: usize, to_col: usize) -> String {
    let mut out = String::new();
    let mut col = 0usize;
    for cell in cells {
        let next = col + cell.width;
        if next <= from_col {
            col = next;
            continue;
        }
        if col >= to_col {
            break;
        }
        if cell.width == 0 {
            if col >= from_col && col < to_col {
                out.push(cell.ch);
            }
        } else if col >= from_col && next <= to_col {
            out.push(cell.ch);
        } else if col < from_col && next > from_col {
            // Wide character partially clipped on the left: pad with a space.
            for _ in 0..(next - from_col).min(to_col - from_col) {
                out.push(' ');
            }
        } else if col < to_col && next > to_col {
            for _ in 0..(to_col - col) {
                out.push(' ');
            }
        }
        col = next;
    }
    out
}

fn compute_window(
    total_width: usize,
    underline_start: usize,
    underline_width: usize,
    max_width: usize,
) -> (usize, usize, bool, bool) {
    if total_width <= max_width {
        return (0, total_width, false, false);
    }
    let content_budget = max_width.saturating_sub(6).max(8);
    let target_end = underline_start.saturating_add(underline_width);
    let center = if target_end <= content_budget {
        0
    } else {
        underline_start.saturating_sub(content_budget / 3)
    };
    let mut window_start = center;
    let mut window_end = (window_start + content_budget).min(total_width);
    if target_end > window_end {
        window_end = target_end.min(total_width);
        window_start = window_end.saturating_sub(content_budget);
    }
    let prefix = window_start > 0;
    let suffix = window_end < total_width;
    (window_start, window_end, prefix, suffix)
}

fn prefix_str(show: bool) -> &'static str {
    if show { "..." } else { "" }
}

fn underline_columns(
    src: &str,
    line_start: u32,
    line_end: u32,
    span: Span,
    line_idx: usize,
    start_line: usize,
    end_line: usize,
    tab_width: usize,
) -> (usize, usize) {
    let line_text = src
        .get(line_start as usize..line_end as usize)
        .unwrap_or("");
    let first_on_line = line_idx == start_line;
    let last_on_line = line_idx == end_line;

    let start_byte = if first_on_line {
        span.start.saturating_sub(line_start) as usize
    } else {
        // Start of the line's content on continuation lines.
        0
    };
    let end_byte = if last_on_line {
        span.end.saturating_sub(line_start) as usize
    } else {
        line_text.len()
    };
    let start_byte = start_byte.min(line_text.len());
    let end_byte = end_byte.min(line_text.len()).max(start_byte);

    let start_col = display_col_for_byte(line_text, start_byte, tab_width);
    let mut end_col = display_col_for_byte(line_text, end_byte, tab_width);
    if end_col <= start_col {
        // Zero-length spans, EOF, or a span covering only a newline.
        let width = char_display_width(' ', start_col, tab_width).max(1);
        end_col = start_col + width;
    }
    (start_col, end_col)
}

fn display_col_for_byte(line: &str, byte_idx: usize, tab_width: usize) -> usize {
    let clamped = floor_char_boundary(line, byte_idx.min(line.len()));
    let mut col = 0usize;
    for ch in line[..clamped].chars() {
        col += char_display_width(ch, col, tab_width);
    }
    col
}

fn json_string(value: &str) -> String {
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

fn diagnostic_to_json(
    diag: &Diagnostic,
    src: &str,
    file_name: &str,
    interner: Option<&StringInterner>,
) -> String {
    let span = diag.span.clamped(src.len());
    let line_starts = LineStarts::new(src);
    let line = line_starts.line_index(span.start) + 1;
    let byte_column = span.start.saturating_sub(line_starts.line_start(line - 1)) + 1;
    let char_column = line_starts.char_column(src, span.start);
    let display_column = line_starts.display_column(src, span.start, 4);
    let mut out = String::from("{");
    out.push_str(&format!("\"code\":{},", diag.code));
    out.push_str(&format!("\"severity\":{},", json_string(diag.severity.name())));
    out.push_str(&format!(
        "\"category\":{},",
        json_string(diag.category().name())
    ));
    out.push_str(&format!("\"file\":{},", json_string(file_name)));
    out.push_str(&format!("\"line\":{},", line));
    out.push_str(&format!("\"column\":{},", char_column));
    out.push_str(&format!("\"display_column\":{},", display_column));
    out.push_str(&format!("\"byte_column\":{},", byte_column));
    out.push_str(&format!(
        "\"span\":{{\"start\":{},\"end\":{}}},",
        span.start, span.end
    ));
    out.push_str(&format!(
        "\"message\":{},",
        json_string(&diag.message(interner))
    ));
    out.push_str("\"related\":[");
    for (idx, rel) in diag.related.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str(&format!(
            "{{\"span\":{{\"start\":{},\"end\":{}}},\"message\":{}}}",
            rel.span.start,
            rel.span.end,
            json_string(&rel.message)
        ));
    }
    out.push(']');
    out.push_str(",\"notes\":[");
    for (idx, note) in diag.notes.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str(&json_string(note));
    }
    out.push(']');
    if let Some(help) = &diag.help {
        out.push_str(&format!(",\"help\":{}", json_string(help)));
    } else {
        out.push_str(",\"help\":null");
    }
    if let Some(suggestion) = &diag.suggestion {
        out.push_str(&format!(
            ",\"suggestion\":{{\"message\":{},\"replacement\":{},\"span\":{{\"start\":{},\"end\":{}}}}}",
            json_string(&suggestion.message),
            json_string(&suggestion.replacement),
            suggestion.span.start,
            suggestion.span.end
        ));
    } else {
        out.push_str(",\"suggestion\":null");
    }
    out.push('}');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_diagnostics_bag_collection() {
        let mut bag = DiagnosticsBag::new();
        assert!(!bag.has_errors());

        bag.warning(1100, Span::new(0, 5), DiagnosticKind::UnterminatedComment);
        assert!(!bag.has_errors());
        assert_eq!(bag.len(), 1);

        bag.error(1005, Span::new(6, 10), DiagnosticKind::UnterminatedString);
        assert!(bag.has_errors());
        assert_eq!(bag.len(), 2);
        assert_eq!(bag.error_count(), 1);
        assert_eq!(bag.warning_count(), 1);
    }

    #[test]
    fn test_diagnostic_formatting_output() {
        let src = "const x: number = \"hello\";\nconst y = 20;";
        let diag = Diagnostic::error(
            2322,
            Span::new(18, 25), // "hello"
            DiagnosticKind::TypeMismatch {
                expected: TypeId::NUMBER,
                found: TypeId::STRING,
            },
        );

        let formatted = DiagnosticFormatter::format(&diag, src, "src/index.ts", None);
        assert!(formatted.contains("error[TS2322]"));
        assert!(formatted.contains("--> src/index.ts:1:19"));
        assert!(formatted.contains("const x: number = \"hello\";"));
        assert!(formatted.contains("^^^^^^^"));
    }

    #[test]
    fn test_categories_and_codes() {
        let diag = Diagnostic::error(
            codes::TYPE_MISMATCH,
            Span::new(0, 1),
            DiagnosticKind::TypeMismatch {
                expected: TypeId::NUMBER,
                found: TypeId::STRING,
            },
        );
        assert_eq!(diag.category(), DiagnosticCategory::TypeCheck);
        assert_eq!(codes::UNRESOLVED_IDENTIFIER, 3002);
    }

    #[test]
    fn test_bag_sorting_limits_and_merge() {
        let mut bag = DiagnosticsBag::new();
        bag.set_max_diagnostics(2);
        bag.error(2001, Span::new(10, 12), DiagnosticKind::SyntaxError("b"));
        bag.error(2001, Span::new(2, 4), DiagnosticKind::SyntaxError("a"));
        bag.error(2001, Span::new(5, 6), DiagnosticKind::SyntaxError("c"));
        assert_eq!(bag.len(), 2);
        assert_eq!(bag.suppressed_count(), 1);

        bag.sort();
        assert_eq!(bag.iter().next().unwrap().span.start, 2);

        let mut other = DiagnosticsBag::new();
        other.warning(2001, Span::new(1, 2), DiagnosticKind::SyntaxError("w"));
        bag.merge(&other);
        assert_eq!(bag.len(), 2);
        assert_eq!(bag.suppressed_count(), 2);

        bag.set_max_diagnostics(0);
        bag.merge(&other);
        assert_eq!(bag.len(), 3);
    }

    #[test]
    fn test_render_multiline_tabs_unicode_and_crlf() {
        let src = "const µ = 1;\r\nconst s = `line1\r\nline2`;";
        let start = src.find('`').unwrap() as u32;
        let end = src.rfind('`').unwrap() as u32 + 1;
        let diag = Diagnostic::error(
            codes::UNTERMINATED_TEMPLATE,
            Span::new(start, end),
            DiagnosticKind::UnterminatedTemplate,
        );
        let formatted = DiagnosticFormatter::format(&diag, src, "test.ts", None);
        assert!(formatted.contains("test.ts:2:11"));
        assert!(formatted.contains("line1"));
        assert!(formatted.contains("line2"));
        assert!(formatted.contains("^^^^^"));

        let tabbed = "\tconst x = 1;";
        let diag = Diagnostic::error(
            codes::INVALID_CHARACTER,
            Span::new(1, 6),
            DiagnosticKind::InvalidCharacter,
        );
        let formatted = DiagnosticFormatter::format(&diag, tabbed, "tab.ts", None);
        assert!(formatted.contains("    const x = 1;"));
        assert!(formatted.contains("    ^^^^^"));
    }

    #[test]
    fn test_render_zero_length_eof_and_invalid_spans() {
        let src = "const x = 1;\n";
        let eof = Diagnostic::error(
            codes::UNEXPECTED_EOF,
            Span::new(src.len() as u32, src.len() as u32),
            DiagnosticKind::UnexpectedEof { expected: ";" },
        );
        let formatted = DiagnosticFormatter::format(&eof, src, "eof.ts", None);
        assert!(formatted.contains("eof.ts:2:1"));
        assert!(formatted.contains("^"));

        let invalid = Diagnostic::error(
            codes::UNEXPECTED_TOKEN,
            Span::new(200, 100),
            DiagnosticKind::UnexpectedToken {
                expected: ";",
                found: "}",
            },
        );
        let formatted = DiagnosticFormatter::format(&invalid, "abc", "bad.ts", None);
        assert!(formatted.contains("bad.ts:1:4"));
    }

    #[test]
    fn test_render_mid_character_span_does_not_panic() {
        let src = "const é = 1;";
        let mid = src.find('é').unwrap() as u32 + 1;
        let diag = Diagnostic::error(
            codes::INVALID_CHARACTER,
            Span::new(mid, mid + 1),
            DiagnosticKind::InvalidCharacter,
        );
        let formatted = DiagnosticFormatter::format(&diag, src, "unicode.ts", None);
        assert!(formatted.contains("error[TS1001]"));
        let json = Diagnostic::error(
            codes::INVALID_CHARACTER,
            Span::new(mid, mid + 1),
            DiagnosticKind::InvalidCharacter,
        );
        let mut bag = DiagnosticsBag::new();
        bag.add(json);
        let rendered_json = bag.render_json(src, "unicode.ts", None);
        assert!(rendered_json.contains("diagnostic_count"));
        assert!(rendered_json.contains("TS") == false);
    }

    #[test]
    fn test_render_long_line_windows_around_span() {
        let src = format!("const x = {} + 1;", "a".repeat(300));
        let start = src.len() as u32 - 4;
        let diag = Diagnostic::error(
            codes::INVALID_EXPRESSION,
            Span::new(start, start + 1),
            DiagnosticKind::InvalidExpression("test"),
        );
        let formatted = DiagnosticFormatter::format(&diag, &src, "long.ts", None);
        assert!(formatted.contains("..."));
        assert!(formatted.contains('^'));
    }

    #[test]
    fn test_json_output_is_structured_and_escaped() {
        let src = "const s = \"a\\nb\";";
        let mut bag = DiagnosticsBag::new();
        bag.error(
            codes::UNTERMINATED_STRING,
            Span::new(10, 15),
            DiagnosticKind::UnterminatedString,
        );
        bag.add(
            Diagnostic::warning(
                2001,
                Span::new(0, 5),
                DiagnosticKind::Custom("say \"hi\"".to_string()),
            )
            .with_note("a note")
            .with_help("do this")
            .with_related(Span::new(6, 7), "declared here"),
        );
        let json = bag.render_json(src, "json.ts", None);
        assert!(json.contains("\"diagnostic_count\":2"));
        assert!(json.contains("\"category\":\"lexical\""));
        assert!(json.contains("\\\"hi\\\""));
        assert!(json.contains("\"display_column\""));
        assert!(json.contains("\"byte_column\""));
        assert!(json.contains("\"suggestion\":null"));
    }
}
