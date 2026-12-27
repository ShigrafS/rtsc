pub mod types;

pub use types::{ColdNode, ExprId, HotNode, NodeId, NodeKind, StmtId};

// Contiguous arena storage for hot and cold AST node data.
#[derive(Debug, Default)]
pub struct AstArena {
    hot_nodes: Vec<HotNode>,
    cold_nodes: Vec<ColdNode>,
}

impl AstArena {
    pub fn new() -> Self {
        Self {
            hot_nodes: Vec::with_capacity(2048),
            cold_nodes: Vec::with_capacity(2048),
        }
    }

    pub fn alloc(&mut self, hot: HotNode, cold: ColdNode) -> NodeId {
        let id = NodeId(self.hot_nodes.len() as u32);
        self.hot_nodes.push(hot);
        self.cold_nodes.push(cold);
        id
    }

    #[inline]
    pub fn get_hot(&self, id: NodeId) -> &HotNode {
        &self.hot_nodes[id.0 as usize]
    }

    #[inline]
    pub fn get_cold(&self, id: NodeId) -> &ColdNode {
        &self.cold_nodes[id.0 as usize]
    }

    pub fn link_next_stmt(&mut self, prev: NodeId, next: NodeId) {
        self.cold_nodes[prev.0 as usize].next_stmt = next;
    }

    pub fn len(&self) -> usize {
        self.hot_nodes.len()
    }

    /// Allocated capacity of the hot/cold node arrays.
    pub fn capacity(&self) -> usize {
        self.hot_nodes.capacity()
    }

    pub fn is_empty(&self) -> bool {
        self.hot_nodes.is_empty()
    }

    /// Validates arena integrity: matching hot/cold lengths, valid child and
    /// statement references, and spans within source bounds.
    pub fn validate(&self, root: NodeId, source_len: usize) -> Result<(), String> {
        if self.hot_nodes.len() != self.cold_nodes.len() {
            return Err(format!(
                "arena hot/cold length mismatch: {} vs {}",
                self.hot_nodes.len(),
                self.cold_nodes.len()
            ));
        }
        let len = self.hot_nodes.len();
        if root == NodeId::DUMMY {
            return Err("root node is DUMMY".to_string());
        }
        if root.0 as usize >= len {
            return Err(format!("root node {} is out of bounds (len={})", root.0, len));
        }
        let check_ref = |id: NodeId, what: &str, idx: usize| -> Result<(), String> {
            if id != NodeId::DUMMY && id.0 as usize >= len {
                return Err(format!(
                    "node #{} has invalid {} reference {}",
                    idx, what, id.0
                ));
            }
            Ok(())
        };
        for idx in 0..len {
            let hot = &self.hot_nodes[idx];
            let cold = &self.cold_nodes[idx];
            check_ref(hot.child_a, "child_a", idx)?;
            check_ref(hot.child_b, "child_b", idx)?;
            check_ref(cold.next_stmt, "next_stmt", idx)?;
            if cold.span.start > cold.span.end {
                return Err(format!(
                    "node #{} has inverted span {}..{}",
                    idx, cold.span.start, cold.span.end
                ));
            }
            if cold.span.end as usize > source_len {
                return Err(format!(
                    "node #{} span end {} exceeds source length {}",
                    idx, cold.span.end, source_len
                ));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interner::NameId;
    use crate::span::Span;

    #[test]
    fn test_ast_arena_alloc() {
        let mut arena = AstArena::new();
        let hot = HotNode::new(
            NodeKind::Identifier,
            NodeId::DUMMY,
            NodeId::DUMMY,
            NameId(1),
        );
        let cold = ColdNode::new(Span::new(0, 3));
        let id = arena.alloc(hot, cold);

        assert_eq!(id, NodeId(0));
        assert_eq!(arena.get_hot(id).kind, NodeKind::Identifier);
        assert_eq!(arena.get_cold(id).span, Span::new(0, 3));
    }

    #[test]
    fn test_hot_node_stays_compact_and_stores_operator() {
        use crate::lexer::TokenKind;
        use std::mem::size_of;

        assert_eq!(size_of::<HotNode>(), 16);
        let hot = HotNode::new(
            NodeKind::BinaryExpr,
            NodeId::DUMMY,
            NodeId::DUMMY,
            NameId::EMPTY,
        )
        .with_op(TokenKind::LessThanLessThan);
        assert_eq!(hot.op, TokenKind::LessThanLessThan);
    }
}
