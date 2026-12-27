// Type Checker Engine with canonical types, integer TypeId, and assignability relation caching.

use std::collections::HashMap;
use crate::ast::{AstArena, NodeId, NodeKind};
use crate::diagnostics::{codes, DiagnosticKind, DiagnosticsBag};
use crate::interner::NameId;
use crate::lexer::TokenKind;
use crate::span::Span;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct TypeId(pub u32);

impl TypeId {
    pub const ANY: TypeId = TypeId(0);
    pub const UNKNOWN: TypeId = TypeId(1);
    pub const NUMBER: TypeId = TypeId(2);
    pub const STRING: TypeId = TypeId(3);
    pub const BOOLEAN: TypeId = TypeId(4);
    pub const VOID: TypeId = TypeId(5);
    pub const UNDEFINED: TypeId = TypeId(6);
    pub const NULL: TypeId = TypeId(7);
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypeKind {
    Any,
    Unknown,
    Number,
    String,
    Boolean,
    Void,
    Undefined,
    Null,
    Union(Vec<TypeId>),
    Object(Vec<(NameId, TypeId)>),
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct RelationKey {
    pub source: TypeId,
    pub target: TypeId,
}

pub struct TypeChecker {
    types: Vec<TypeKind>,
    assignability_cache: HashMap<RelationKey, bool>,
    diagnostics: DiagnosticsBag,
}

impl Default for TypeChecker {
    fn default() -> Self {
        let mut checker = Self {
            types: Vec::with_capacity(256),
            assignability_cache: HashMap::with_capacity(1024),
            diagnostics: DiagnosticsBag::new(),
        };
        // Register canonical built-in primitives
        checker.types.push(TypeKind::Any);       // 0
        checker.types.push(TypeKind::Unknown);   // 1
        checker.types.push(TypeKind::Number);    // 2
        checker.types.push(TypeKind::String);    // 3
        checker.types.push(TypeKind::Boolean);   // 4
        checker.types.push(TypeKind::Void);      // 5
        checker.types.push(TypeKind::Undefined); // 6
        checker.types.push(TypeKind::Null);      // 7
        checker
    }
}

impl TypeChecker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Structured type-checking diagnostics collected during checking.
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

    /// Assignability check that emits a structured `TypeMismatch` diagnostic
    /// when the source type is not assignable to the target type.
    pub fn check_assignable(&mut self, source: TypeId, target: TypeId, span: Span) -> bool {
        let ok = self.is_assignable(source, target);
        if !ok {
            self.diagnostics.error(
                codes::TYPE_MISMATCH,
                span,
                DiagnosticKind::TypeMismatch {
                    expected: target,
                    found: source,
                },
            );
        }
        ok
    }

    /// Emits an incompatible-return diagnostic when a returned value cannot be
    /// assigned to the declared return type.
    pub fn check_return(&mut self, expected: TypeId, found: TypeId, span: Span) -> bool {
        let ok = self.is_assignable(found, expected);
        if !ok {
            self.diagnostics.error(
                codes::INCOMPATIBLE_RETURN_TYPE,
                span,
                DiagnosticKind::IncompatibleReturn { expected, found },
            );
        }
        ok
    }

    pub fn get_type(&self, id: TypeId) -> Option<&TypeKind> {
        self.types.get(id.0 as usize)
    }

    /// Validates that a TypeId refers to a registered type.
    pub fn validate_type(&self, id: TypeId) -> Result<(), String> {
        if self.get_type(id).is_some() {
            Ok(())
        } else {
            Err(format!("invalid TypeId({})", id.0))
        }
    }

    /// Validates internal type table and assignment-cache references.
    pub fn validate(&self) -> Result<(), String> {
        for (idx, kind) in self.types.iter().enumerate() {
            match kind {
                TypeKind::Union(members) => {
                    for member in members {
                        if member.0 as usize >= self.types.len() {
                            return Err(format!(
                                "type #{} union references invalid TypeId({})",
                                idx, member.0
                            ));
                        }
                    }
                }
                TypeKind::Object(fields) => {
                    for (_, ty) in fields {
                        if ty.0 as usize >= self.types.len() {
                            return Err(format!(
                                "type #{} object references invalid TypeId({})",
                                idx, ty.0
                            ));
                        }
                    }
                }
                _ => {}
            }
        }
        for key in self.assignability_cache.keys() {
            if key.source.0 as usize >= self.types.len()
                || key.target.0 as usize >= self.types.len()
            {
                return Err(format!(
                    "assignability cache references invalid TypeId({}) or TypeId({})",
                    key.source.0, key.target.0
                ));
            }
        }
        Ok(())
    }

    pub fn is_assignable(&mut self, source: TypeId, target: TypeId) -> bool {
        // Fast path 1: Identity equality
        if source == target || target == TypeId::ANY || source == TypeId::ANY {
            return true;
        }

        let key = RelationKey { source, target };
        if let Some(&cached) = self.assignability_cache.get(&key) {
            return cached;
        }

        let result = match (self.get_type(source), self.get_type(target)) {
            (Some(TypeKind::Number), Some(TypeKind::Number)) => true,
            (Some(TypeKind::String), Some(TypeKind::String)) => true,
            (Some(TypeKind::Boolean), Some(TypeKind::Boolean)) => true,
            _ => false,
        };

        self.assignability_cache.insert(key, result);
        result
    }

    pub fn check_node(&mut self, node: NodeId, arena: &AstArena) -> TypeId {
        if node == NodeId::DUMMY {
            return TypeId::VOID;
        }

        let hot = arena.get_hot(node);
        match hot.kind {
            NodeKind::Program => {
                let mut curr = hot.child_a;
                while curr != NodeId::DUMMY {
                    self.check_node(curr, arena);
                    curr = arena.get_cold(curr).next_stmt;
                }
                TypeId::VOID
            }
            NodeKind::NumericLiteral => TypeId::NUMBER,
            NodeKind::StringLiteral => TypeId::STRING,
            NodeKind::TemplateLiteral => {
                self.check_node(hot.child_a, arena);
                self.check_node(hot.child_b, arena);
                TypeId::STRING
            }
            NodeKind::BinaryExpr => {
                let left = self.check_node(hot.child_a, arena);
                let right = self.check_node(hot.child_b, arena);
                if !binary_operands_valid(hot.op, left, right) {
                    self.diagnostics.error(
                        codes::INVALID_OPERATOR_OPERANDS,
                        arena.get_cold(node).span,
                        DiagnosticKind::InvalidOperatorOperands {
                            operator: operator_text(hot.op),
                        },
                    );
                }
                TypeId::NUMBER
            }
            NodeKind::AssignmentExpr => {
                let right = hot.child_b;
                let right_ty = self.check_node(right, arena);
                let left_ty = self.check_node(hot.child_a, arena);
                if matches!(left_ty, TypeId::NUMBER | TypeId::STRING | TypeId::BOOLEAN) {
                    let _ = self.check_assignable(right_ty, left_ty, arena.get_cold(node).span);
                }
                right_ty
            }
            NodeKind::CallExpr => {
                if hot.child_a == NodeId::DUMMY {
                    self.diagnostics.error(
                        codes::INVALID_CALL,
                        arena.get_cold(node).span,
                        DiagnosticKind::InvalidCall,
                    );
                } else {
                    self.check_node(hot.child_a, arena);
                }
                self.check_node(hot.child_b, arena);
                TypeId::ANY
            }
            NodeKind::ExprStmt | NodeKind::VariableDecl | NodeKind::BlockStmt | NodeKind::ReturnStmt => {
                self.check_node(hot.child_a, arena);
                if hot.kind == NodeKind::VariableDecl {
                    self.check_node(hot.child_b, arena);
                }
                TypeId::VOID
            }
            _ => TypeId::ANY,
        }
    }
}

fn binary_operands_valid(op: TokenKind, left: TypeId, right: TypeId) -> bool {
    let numeric = |ty: TypeId| {
        matches!(ty, TypeId::ANY | TypeId::UNKNOWN | TypeId::NUMBER)
    };
    match op {
        TokenKind::Plus => {
            numeric(left) && numeric(right)
                || (left == TypeId::STRING && right == TypeId::STRING)
                || left == TypeId::ANY
                || right == TypeId::ANY
        }
        TokenKind::Minus
        | TokenKind::Asterisk
        | TokenKind::AsteriskAsterisk
        | TokenKind::Slash
        | TokenKind::Percent
        | TokenKind::AsteriskEquals
        | TokenKind::SlashEquals
        | TokenKind::PercentEquals
        | TokenKind::AsteriskAsteriskEquals
        | TokenKind::Ampersand
        | TokenKind::Bar
        | TokenKind::Caret
        | TokenKind::LessThanLessThan
        | TokenKind::GreaterThanGreaterThan
        | TokenKind::GreaterThanGreaterThanGreaterThan => numeric(left) && numeric(right),
        _ => true,
    }
}

fn operator_text(op: TokenKind) -> &'static str {
    match op {
        TokenKind::Plus | TokenKind::PlusEquals => "+",
        TokenKind::Minus | TokenKind::MinusEquals => "-",
        TokenKind::Asterisk | TokenKind::AsteriskEquals => "*",
        TokenKind::AsteriskAsterisk | TokenKind::AsteriskAsteriskEquals => "**",
        TokenKind::Slash | TokenKind::SlashEquals => "/",
        TokenKind::Percent | TokenKind::PercentEquals => "%",
        TokenKind::Ampersand | TokenKind::AmpersandEquals => "&",
        TokenKind::Bar | TokenKind::BarEquals => "|",
        TokenKind::Caret | TokenKind::CaretEquals => "^",
        TokenKind::LessThanLessThan | TokenKind::LessThanLessThanEquals => "<<",
        TokenKind::GreaterThanGreaterThan | TokenKind::GreaterThanGreaterThanEquals => ">>",
        TokenKind::GreaterThanGreaterThanGreaterThan | TokenKind::GreaterThanGreaterThanGreaterThanEquals => ">>>",
        TokenKind::Equals => "=",
        _ => "operator",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_primitive_assignability_fast_path() {
        let mut checker = TypeChecker::new();
        assert!(checker.is_assignable(TypeId::NUMBER, TypeId::NUMBER));
        assert!(checker.is_assignable(TypeId::NUMBER, TypeId::ANY));
        assert!(!checker.is_assignable(TypeId::NUMBER, TypeId::STRING));
    }

    #[test]
    fn test_assignability_caching() {
        let mut checker = TypeChecker::new();
        let res1 = checker.is_assignable(TypeId::NUMBER, TypeId::STRING);
        let res2 = checker.is_assignable(TypeId::NUMBER, TypeId::STRING);

        assert_eq!(res1, res2);
        assert_eq!(checker.assignability_cache.len(), 1);
    }

    #[test]
    fn test_assignment_expression_has_right_type() {
        use crate::ast::HotNode;
        use crate::lexer::TokenKind;
        use crate::span::Span;

        let mut arena = AstArena::new();
        let right = arena.alloc(
            HotNode::new(NodeKind::NumericLiteral, NodeId::DUMMY, NodeId::DUMMY, NameId::EMPTY),
            crate::ast::ColdNode::new(Span::new(4, 5)),
        );
        let assign = arena.alloc(
            HotNode::new(NodeKind::AssignmentExpr, NodeId::DUMMY, right, NameId::EMPTY)
                .with_op(TokenKind::PlusEquals),
            crate::ast::ColdNode::new(Span::new(0, 5)),
        );
        let mut checker = TypeChecker::new();
        assert_eq!(checker.check_node(assign, &arena), TypeId::NUMBER);
    }

    #[test]
    fn test_template_literal_is_string() {
        use crate::ast::HotNode;
        use crate::span::Span;

        let mut arena = AstArena::new();
        let node = arena.alloc(
            HotNode::new(NodeKind::TemplateLiteral, NodeId::DUMMY, NodeId::DUMMY, NameId::EMPTY),
            crate::ast::ColdNode::new(Span::new(0, 1)),
        );
        let mut checker = TypeChecker::new();
        assert_eq!(checker.check_node(node, &arena), TypeId::STRING);
    }

    #[test]
    fn test_checker_emits_type_mismatch_and_return_diagnostics() {
        let mut checker = TypeChecker::new();
        assert!(!checker.check_assignable(TypeId::STRING, TypeId::NUMBER, Span::new(0, 1)));
        assert!(checker
            .diagnostics()
            .iter()
            .any(|d| d.code == codes::TYPE_MISMATCH));
        assert!(!checker.check_return(TypeId::NUMBER, TypeId::STRING, Span::new(0, 1)));
        assert!(checker
            .diagnostics()
            .iter()
            .any(|d| d.code == codes::INCOMPATIBLE_RETURN_TYPE));
    }

    #[test]
    fn test_checker_emits_invalid_operator_operands() {
        use crate::ast::{AstArena, ColdNode, HotNode, NodeId, NodeKind};
        use crate::interner::NameId;
        use crate::span::Span;

        let mut arena = AstArena::new();
        let left = arena.alloc(
            HotNode::new(NodeKind::StringLiteral, NodeId::DUMMY, NodeId::DUMMY, NameId(1)),
            ColdNode::new(Span::new(0, 3)),
        );
        let right = arena.alloc(
            HotNode::new(NodeKind::NumericLiteral, NodeId::DUMMY, NodeId::DUMMY, NameId(2)),
            ColdNode::new(Span::new(6, 7)),
        );
        let bin = arena.alloc(
            HotNode::new(NodeKind::BinaryExpr, left, right, NameId::EMPTY)
                .with_op(TokenKind::Minus),
            ColdNode::new(Span::new(0, 7)),
        );
        let mut checker = TypeChecker::new();
        checker.check_node(bin, &arena);
        assert!(checker
            .diagnostics()
            .iter()
            .any(|d| d.code == codes::INVALID_OPERATOR_OPERANDS));
    }
}
