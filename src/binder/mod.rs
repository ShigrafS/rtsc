// Binder & Scope Analysis engine.
// Uses compact integer SymbolId and ScopeId with contiguous arrays to prevent pointer-chasing and allocation overhead.

use std::collections::HashMap;
use crate::ast::{AstArena, NodeId, NodeKind};
use crate::diagnostics::{codes, Diagnostic, DiagnosticKind, DiagnosticsBag};
use crate::interner::NameId;
use crate::span::Span;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct SymbolId(pub u32);

impl SymbolId {
    pub const DUMMY: SymbolId = SymbolId(u32::MAX);
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct ScopeId(pub u32);

impl ScopeId {
    pub const GLOBAL: ScopeId = ScopeId(0);
}

#[derive(Debug, Clone)]
pub struct Symbol {
    pub name: NameId,
    pub flags: u16,
    pub declaration: NodeId,
}

impl Symbol {
    pub fn new(name: NameId, flags: u16, declaration: NodeId) -> Self {
        Self {
            name,
            flags,
            declaration,
        }
    }
}

pub struct Scope {
    pub parent: Option<ScopeId>,
    pub bindings: HashMap<NameId, SymbolId>,
}

impl Scope {
    pub fn new(parent: Option<ScopeId>) -> Self {
        Self {
            parent,
            bindings: HashMap::with_capacity(16),
        }
    }
}

#[derive(Default)]
pub struct Binder {
    pub symbols: Vec<Symbol>,
    pub scopes: Vec<Scope>,
    diagnostics: DiagnosticsBag,
}

impl Binder {
    pub fn new() -> Self {
        let mut binder = Self {
            symbols: Vec::with_capacity(512),
            scopes: Vec::with_capacity(64),
            diagnostics: DiagnosticsBag::new(),
        };
        // Initialize global scope (ScopeId(0))
        binder.scopes.push(Scope::new(None));
        binder
    }

    /// Structured bind/scope diagnostics collected during binding.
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

    pub fn bind_program(&mut self, root: NodeId, arena: &AstArena) {
        if root == NodeId::DUMMY {
            return;
        }

        let hot = arena.get_hot(root);
        if hot.kind != NodeKind::Program {
            self.diagnostics.error(
                codes::INVALID_DECLARATION_CONTEXT,
                arena.get_cold(root).span,
                DiagnosticKind::InvalidDeclarationContext("root node must be a program"),
            );
            return;
        }

        // Traverse declarations at root and then check identifier references.
        let mut curr = hot.child_a;
        while curr != NodeId::DUMMY {
            let stmt_hot = arena.get_hot(curr);
            match stmt_hot.kind {
                NodeKind::VariableDecl => {
                    if let Some(existing) = self.resolve_symbol(stmt_hot.name, ScopeId::GLOBAL) {
                        let existing_decl = self.symbols[existing.0 as usize].declaration;
                        let original_span = if existing_decl != NodeId::DUMMY {
                            arena.get_cold(existing_decl).span
                        } else {
                            Span::new(0, 0)
                        };
                        let diag = Diagnostic::error(
                            codes::DUPLICATE_DECLARATION,
                            arena.get_cold(curr).span,
                            DiagnosticKind::DuplicateDeclaration(stmt_hot.name),
                        )
                        .with_related(original_span, "first declaration is here");
                        self.diagnostics.add(diag);
                    }
                    self.declare_symbol(stmt_hot.name, 1 /* Variable */, curr, ScopeId::GLOBAL);
                    self.walk_references(stmt_hot.child_b, arena, ScopeId::GLOBAL);
                }
                NodeKind::ExprStmt => {
                    self.walk_references(stmt_hot.child_a, arena, ScopeId::GLOBAL);
                }
                _ => {
                    self.walk_references(curr, arena, ScopeId::GLOBAL);
                }
            }
            curr = arena.get_cold(curr).next_stmt;
        }
    }

    fn walk_references(&mut self, node: NodeId, arena: &AstArena, scope_id: ScopeId) {
        if node == NodeId::DUMMY {
            return;
        }
        let hot = arena.get_hot(node);
        match hot.kind {
            NodeKind::Identifier => {
                if hot.name != NameId::EMPTY
                    && self.resolve_symbol(hot.name, scope_id).is_none()
                {
                    self.diagnostics.error(
                        codes::UNRESOLVED_IDENTIFIER,
                        arena.get_cold(node).span,
                        DiagnosticKind::UnresolvedIdentifier(hot.name),
                    );
                }
            }
            NodeKind::VariableDecl => {
                self.walk_references(hot.child_b, arena, scope_id);
            }
            NodeKind::BinaryExpr
            | NodeKind::AssignmentExpr
            | NodeKind::CallExpr
            | NodeKind::TemplateLiteral
            | NodeKind::ExprStmt
            | NodeKind::BlockStmt
            | NodeKind::ReturnStmt => {
                self.walk_references(hot.child_a, arena, scope_id);
                self.walk_references(hot.child_b, arena, scope_id);
            }
            _ => {}
        }
    }

    pub fn declare_symbol(&mut self, name: NameId, flags: u16, decl: NodeId, scope_id: ScopeId) -> SymbolId {
        let sym_id = SymbolId(self.symbols.len() as u32);
        self.symbols.push(Symbol::new(name, flags, decl));

        if let Some(scope) = self.scopes.get_mut(scope_id.0 as usize) {
            scope.bindings.insert(name, sym_id);
        } else {
            let span = Span::new(0, 0);
            self.diagnostics.error(
                codes::INVALID_SCOPE_REFERENCE,
                span,
                DiagnosticKind::InvalidScopeReference,
            );
        }

        sym_id
    }

    pub fn resolve_symbol(&self, name: NameId, mut scope_id: ScopeId) -> Option<SymbolId> {
        loop {
            let scope = self.scopes.get(scope_id.0 as usize)?;
            if let Some(&sym_id) = scope.bindings.get(&name) {
                return Some(sym_id);
            }
            scope_id = scope.parent?;
        }
    }

    /// Validates scope graph and symbol ownership invariants.
    pub fn validate(&self, arena: &AstArena) -> Result<(), String> {
        for (idx, scope) in self.scopes.iter().enumerate() {
            let mut seen = vec![false; self.scopes.len()];
            let mut cursor = Some(ScopeId(idx as u32));
            while let Some(scope_id) = cursor {
                let sidx = scope_id.0 as usize;
                if sidx >= self.scopes.len() {
                    return Err(format!(
                        "scope #{} references invalid parent scope {}",
                        idx, scope_id.0
                    ));
                }
                if seen[sidx] {
                    return Err(format!("scope graph contains a cycle at scope #{}", sidx));
                }
                seen[sidx] = true;
                cursor = self.scopes[sidx].parent;
            }
            for (name, &sym_id) in &scope.bindings {
                let sym = self.symbols.get(sym_id.0 as usize).ok_or_else(|| {
                    format!(
                        "scope #{} binding '{}' references invalid symbol {}",
                        idx, name.0, sym_id.0
                    )
                })?;
                if sym.name != *name {
                    return Err(format!(
                        "scope #{} binding name {} does not match symbol {} name {}",
                        idx, name.0, sym_id.0, sym.name.0
                    ));
                }
            }
        }
        for (idx, sym) in self.symbols.iter().enumerate() {
            if sym.declaration != NodeId::DUMMY && sym.declaration.0 as usize >= arena.len() {
                return Err(format!(
                    "symbol #{} references invalid declaration node {}",
                    idx, sym.declaration.0
                ));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_bind_program_declares_all_statements() {
        use crate::interner::StringInterner;
        use crate::lexer::{Lexer, TokenKind};
        use crate::parser::Parser;

        let code = "const a = 1; const b = 2; let c = 3;";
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

        let mut binder = Binder::new();
        binder.bind_program(root, &arena);
        assert_eq!(binder.symbols.len(), 3);
        for name in ["a", "b", "c"] {
            let id = interner.intern(name);
            assert!(binder.resolve_symbol(id, ScopeId::GLOBAL).is_some());
        }
    }

    #[test]
    fn test_binder_declare_and_resolve() {
        let mut binder = Binder::new();
        let name = NameId(42);
        let decl = NodeId(0);

        let sym_id = binder.declare_symbol(name, 1, decl, ScopeId::GLOBAL);
        let resolved = binder.resolve_symbol(name, ScopeId::GLOBAL);

        assert_eq!(resolved, Some(sym_id));
        assert_eq!(binder.symbols[sym_id.0 as usize].name, name);
    }

    fn bind_diagnostics(code: &str) -> DiagnosticsBag {
        use crate::interner::StringInterner;
        use crate::lexer::{Lexer, TokenKind};
        use crate::parser::Parser;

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
        let mut binder = Binder::new();
        binder.bind_program(root, &arena);
        binder.take_diagnostics()
    }

    #[test]
    fn test_binder_emits_duplicate_and_unresolved_diagnostics() {
        let bag = bind_diagnostics("const a = 1; const a = 2;");
        assert!(bag.iter().any(|d| d.code == codes::DUPLICATE_DECLARATION));

        let bag = bind_diagnostics("const a = missing;");
        assert!(bag.iter().any(|d| d.code == codes::UNRESOLVED_IDENTIFIER));

        let mut binder = Binder::new();
        binder.declare_symbol(NameId(1), 1, NodeId(0), ScopeId(99));
        assert!(binder
            .diagnostics()
            .iter()
            .any(|d| d.code == codes::INVALID_SCOPE_REFERENCE));
    }

    #[test]
    fn test_binder_valid_source_has_no_diagnostics() {
        let bag = bind_diagnostics("const a = 1; const b = a + 2;");
        assert!(bag.is_empty(), "unexpected diagnostics: {:?}", bag.as_slice());
    }
}
