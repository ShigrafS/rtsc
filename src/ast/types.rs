// Compact integer IDs for AST arena nodes.

use crate::interner::NameId;
use crate::lexer::TokenKind;
use crate::span::Span;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct NodeId(pub u32);

impl NodeId {
    pub const DUMMY: NodeId = NodeId(u32::MAX);
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct ExprId(pub u32);

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct StmtId(pub u32);

// Hot AST node containing kind, flags, and direct child IDs.
// Stored contiguously in arena for cache locality during traversal.
#[derive(Debug, Clone)]
pub struct HotNode {
    pub kind: NodeKind,
    pub child_a: NodeId,
    pub child_b: NodeId,
    pub name: NameId,
    pub flags: u16,
    pub op: TokenKind,
}

impl HotNode {
    pub fn new(kind: NodeKind, child_a: NodeId, child_b: NodeId, name: NameId) -> Self {
        Self {
            kind,
            child_a,
            child_b,
            name,
            flags: 0,
            op: TokenKind::Unknown,
        }
    }

    pub fn with_op(mut self, op: TokenKind) -> Self {
        self.op = op;
        self
    }
}

// Cold AST node containing source span and the next statement link.
// Accessed when rendering diagnostics or walking statement lists.
#[derive(Debug, Clone)]
pub struct ColdNode {
    pub span: Span,
    pub next_stmt: NodeId,
}

impl ColdNode {
    pub fn new(span: Span) -> Self {
        Self {
            span,
            next_stmt: NodeId::DUMMY,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum NodeKind {
    Program,
    VariableDecl,
    Identifier,
    NumericLiteral,
    StringLiteral,
    RegularExpressionLiteral,
    TemplateLiteral,
    BinaryExpr,
    AssignmentExpr,
    CallExpr,
    BlockStmt,
    FunctionDecl,
    ReturnStmt,
    ExprStmt,
}
