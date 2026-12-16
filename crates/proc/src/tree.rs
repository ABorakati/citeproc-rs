use crate::prelude::*;
use core::convert::TryFrom;
use core::fmt;
use core::num::NonZeroU32;

/// Compact 4-byte arena node identifier (`Option<NodeId>` is also 4 bytes via `NonZeroU32` niche).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct NodeId(NonZeroU32);

impl NodeId {
    #[inline]
    fn from_index(idx: usize) -> Self {
        let raw = idx
            .checked_add(1)
            .and_then(|v| u32::try_from(v).ok())
            .and_then(NonZeroU32::new)
            .expect("IrArena capacity exceeded u32::MAX");
        Self(raw)
    }

    #[inline]
    fn index(self) -> usize {
        (self.0.get() - 1) as usize
    }

    #[inline]
    pub fn children<T>(self, arena: &Arena<T>) -> Children<'_, T> {
        let (front, back) = match arena.get(self) {
            Some(n) => (n.first_child, n.last_child),
            None => (None, None),
        };
        Children { arena, front, back }
    }

    #[inline]
    pub fn descendants<T>(self, arena: &Arena<T>) -> Descendants<'_, T> {
        let next = if arena.get(self).is_some() {
            Some(self)
        } else {
            None
        };
        Descendants {
            arena,
            root: self,
            next,
        }
    }

    #[inline]
    pub fn detach<T>(self, arena: &mut Arena<T>) {
        if arena.get(self).is_none() {
            return;
        }
        let (parent, prev_sib, next_sib) = {
            let n = &mut arena.nodes[self.index()];
            let info = (n.parent, n.prev_sib, n.next_sib);
            n.parent = None;
            n.prev_sib = None;
            n.next_sib = None;
            info
        };
        if let Some(p) = prev_sib {
            arena.nodes[p.index()].next_sib = next_sib;
        } else if let Some(par) = parent {
            arena.nodes[par.index()].first_child = next_sib;
        }
        if let Some(nx) = next_sib {
            arena.nodes[nx.index()].prev_sib = prev_sib;
        } else if let Some(par) = parent {
            arena.nodes[par.index()].last_child = prev_sib;
        }
    }

    #[inline]
    pub fn append<T>(self, new_child: NodeId, arena: &mut Arena<T>) {
        debug_assert_ne!(self, new_child);
        if arena.get(self).is_none() || arena.get(new_child).is_none() {
            return;
        }
        new_child.detach(arena);
        let old_last = arena.nodes[self.index()].last_child;
        {
            let child = &mut arena.nodes[new_child.index()];
            child.parent = Some(self);
            child.prev_sib = old_last;
            child.next_sib = None;
        }
        if let Some(last) = old_last {
            arena.nodes[last.index()].next_sib = Some(new_child);
        } else {
            arena.nodes[self.index()].first_child = Some(new_child);
        }
        arena.nodes[self.index()].last_child = Some(new_child);
    }

    #[inline]
    pub fn prepend<T>(self, new_child: NodeId, arena: &mut Arena<T>) {
        debug_assert_ne!(self, new_child);
        if arena.get(self).is_none() || arena.get(new_child).is_none() {
            return;
        }
        new_child.detach(arena);
        let old_first = arena.nodes[self.index()].first_child;
        {
            let child = &mut arena.nodes[new_child.index()];
            child.parent = Some(self);
            child.prev_sib = None;
            child.next_sib = old_first;
        }
        if let Some(first) = old_first {
            arena.nodes[first.index()].prev_sib = Some(new_child);
        } else {
            arena.nodes[self.index()].last_child = Some(new_child);
        }
        arena.nodes[self.index()].first_child = Some(new_child);
    }

    #[inline]
    pub fn insert_before<T>(self, new_sibling: NodeId, arena: &mut Arena<T>) {
        debug_assert_ne!(self, new_sibling);
        if arena.get(self).is_none() || arena.get(new_sibling).is_none() {
            return;
        }
        new_sibling.detach(arena);
        let (parent, prev) = {
            let s = &arena.nodes[self.index()];
            (s.parent, s.prev_sib)
        };
        {
            let ns = &mut arena.nodes[new_sibling.index()];
            ns.parent = parent;
            ns.prev_sib = prev;
            ns.next_sib = Some(self);
        }
        arena.nodes[self.index()].prev_sib = Some(new_sibling);
        if let Some(p) = prev {
            arena.nodes[p.index()].next_sib = Some(new_sibling);
        } else if let Some(par) = parent {
            arena.nodes[par.index()].first_child = Some(new_sibling);
        }
    }

    #[inline]
    pub fn insert_after<T>(self, new_sibling: NodeId, arena: &mut Arena<T>) {
        debug_assert_ne!(self, new_sibling);
        if arena.get(self).is_none() || arena.get(new_sibling).is_none() {
            return;
        }
        new_sibling.detach(arena);
        let (parent, next) = {
            let s = &arena.nodes[self.index()];
            (s.parent, s.next_sib)
        };
        {
            let ns = &mut arena.nodes[new_sibling.index()];
            ns.parent = parent;
            ns.prev_sib = Some(self);
            ns.next_sib = next;
        }
        arena.nodes[self.index()].next_sib = Some(new_sibling);
        if let Some(nx) = next {
            arena.nodes[nx.index()].prev_sib = Some(new_sibling);
        } else if let Some(par) = parent {
            arena.nodes[par.index()].last_child = Some(new_sibling);
        }
    }

    pub fn remove<T>(self, arena: &mut Arena<T>) {
        if arena.get(self).is_none() {
            return;
        }
        let (parent, prev_sib, next_sib, first_child, last_child) = {
            let n = &mut arena.nodes[self.index()];
            let info = (
                n.parent,
                n.prev_sib,
                n.next_sib,
                n.first_child,
                n.last_child,
            );
            n.parent = None;
            n.prev_sib = None;
            n.next_sib = None;
            n.first_child = None;
            n.last_child = None;
            n.data = None;
            info
        };
        if let (Some(fc), Some(lc)) = (first_child, last_child) {
            let mut cur = Some(fc);
            while let Some(c) = cur {
                let node = &mut arena.nodes[c.index()];
                node.parent = parent;
                cur = node.next_sib;
            }
            arena.nodes[fc.index()].prev_sib = prev_sib;
            arena.nodes[lc.index()].next_sib = next_sib;
            if let Some(p) = prev_sib {
                arena.nodes[p.index()].next_sib = Some(fc);
            } else if let Some(par) = parent {
                arena.nodes[par.index()].first_child = Some(fc);
            }
            if let Some(nx) = next_sib {
                arena.nodes[nx.index()].prev_sib = Some(lc);
            } else if let Some(par) = parent {
                arena.nodes[par.index()].last_child = Some(lc);
            }
        } else {
            if let Some(p) = prev_sib {
                arena.nodes[p.index()].next_sib = next_sib;
            } else if let Some(par) = parent {
                arena.nodes[par.index()].first_child = next_sib;
            }
            if let Some(nx) = next_sib {
                arena.nodes[nx.index()].prev_sib = prev_sib;
            } else if let Some(par) = parent {
                arena.nodes[par.index()].last_child = prev_sib;
            }
        }
    }

    pub fn remove_subtree<T>(self, arena: &mut Arena<T>) {
        if arena.get(self).is_none() {
            return;
        }
        self.detach(arena);
        let mut stack: smallvec::SmallVec<[NodeId; 16]> = smallvec::SmallVec::new();
        let fc = {
            let n = &mut arena.nodes[self.index()];
            let fc = n.first_child;
            n.parent = None;
            n.prev_sib = None;
            n.next_sib = None;
            n.first_child = None;
            n.last_child = None;
            n.data = None;
            fc
        };
        if let Some(child) = fc {
            stack.push(child);
        }
        while let Some(id) = stack.pop() {
            let (child, sib) = {
                let n = &mut arena.nodes[id.index()];
                let res = (n.first_child, n.next_sib);
                n.parent = None;
                n.prev_sib = None;
                n.next_sib = None;
                n.first_child = None;
                n.last_child = None;
                n.data = None;
                res
            };
            if let Some(s) = sib {
                stack.push(s);
            }
            if let Some(c) = child {
                stack.push(c);
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node<T> {
    parent: Option<NodeId>,
    prev_sib: Option<NodeId>,
    next_sib: Option<NodeId>,
    first_child: Option<NodeId>,
    last_child: Option<NodeId>,
    data: Option<T>,
}

#[allow(dead_code)]
impl<T> Node<T> {
    #[inline]
    pub fn get(&self) -> &T {
        self.data.as_ref().expect("accessed removed Node")
    }

    #[inline]
    pub fn get_mut(&mut self) -> &mut T {
        self.data.as_mut().expect("accessed removed Node")
    }

    #[inline]
    pub fn parent(&self) -> Option<NodeId> {
        self.parent
    }

    #[inline]
    pub fn first_child(&self) -> Option<NodeId> {
        self.first_child
    }

    #[inline]
    pub fn last_child(&self) -> Option<NodeId> {
        self.last_child
    }

    #[inline]
    pub fn previous_sibling(&self) -> Option<NodeId> {
        self.prev_sib
    }

    #[inline]
    pub fn next_sibling(&self) -> Option<NodeId> {
        self.next_sib
    }

    #[inline]
    pub fn is_removed(&self) -> bool {
        self.data.is_none()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Arena<T> {
    nodes: Vec<Node<T>>,
}

impl<T> Default for Arena<T> {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

#[allow(dead_code)]
impl<T> Arena<T> {
    #[inline]
    pub fn new() -> Self {
        Self { nodes: Vec::new() }
    }

    #[inline]
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            nodes: Vec::with_capacity(capacity),
        }
    }

    #[inline]
    pub fn new_node(&mut self, data: T) -> NodeId {
        let id = NodeId::from_index(self.nodes.len());
        self.nodes.push(Node {
            parent: None,
            prev_sib: None,
            next_sib: None,
            first_child: None,
            last_child: None,
            data: Some(data),
        });
        id
    }

    #[inline]
    pub fn get(&self, id: NodeId) -> Option<&Node<T>> {
        self.nodes.get(id.index()).filter(|n| n.data.is_some())
    }

    #[inline]
    pub fn get_mut(&mut self, id: NodeId) -> Option<&mut Node<T>> {
        self.nodes.get_mut(id.index()).filter(|n| n.data.is_some())
    }

    #[inline]
    pub fn first_child(&self, id: NodeId) -> Option<NodeId> {
        self.get(id).and_then(|n| n.first_child)
    }

    #[inline]
    pub fn next_sibling(&self, id: NodeId) -> Option<NodeId> {
        self.get(id).and_then(|n| n.next_sib)
    }

    #[inline]
    pub fn prev_sibling(&self, id: NodeId) -> Option<NodeId> {
        self.get(id).and_then(|n| n.prev_sib)
    }
}

pub struct Children<'a, T> {
    arena: &'a Arena<T>,
    front: Option<NodeId>,
    back: Option<NodeId>,
}

impl<'a, T> Iterator for Children<'a, T> {
    type Item = NodeId;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        let id = self.front?;
        if self.front == self.back {
            self.front = None;
            self.back = None;
        } else {
            self.front = self.arena.nodes[id.index()].next_sib;
        }
        Some(id)
    }
}

impl<'a, T> DoubleEndedIterator for Children<'a, T> {
    #[inline]
    fn next_back(&mut self) -> Option<Self::Item> {
        let id = self.back?;
        if self.front == self.back {
            self.front = None;
            self.back = None;
        } else {
            self.back = self.arena.nodes[id.index()].prev_sib;
        }
        Some(id)
    }
}

pub struct Descendants<'a, T> {
    arena: &'a Arena<T>,
    root: NodeId,
    next: Option<NodeId>,
}

impl<'a, T> Iterator for Descendants<'a, T> {
    type Item = NodeId;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        let cur = self.next?;
        let slot = &self.arena.nodes[cur.index()];
        if let Some(fc) = slot.first_child {
            self.next = Some(fc);
        } else if cur == self.root {
            self.next = None;
        } else if let Some(ns) = slot.next_sib {
            self.next = Some(ns);
        } else {
            let mut anc = slot.parent;
            self.next = None;
            while let Some(a) = anc {
                if a == self.root {
                    break;
                }
                let a_slot = &self.arena.nodes[a.index()];
                if let Some(ns) = a_slot.next_sib {
                    self.next = Some(ns);
                    break;
                }
                anc = a_slot.parent;
            }
        }
        Some(cur)
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct IrTree<O: OutputFormat = Markup> {
    pub(crate) root: NodeId,
    pub(crate) arena: IrArena<O>,
}

#[allow(dead_code)]
impl<O: OutputFormat> IrTree<O> {
    pub(crate) fn new(root: NodeId, arena: IrArena<O>) -> Self {
        Self { root, arena }
    }
    pub(crate) fn is_empty(node: NodeId, arena: &IrArena<O>) -> bool {
        (IrTreeRef { node, arena }).is_empty()
    }
    /// Returns the NodeId in self.arena that represents the copy of src.node.
    pub(crate) fn extend(&mut self, src: IrTreeRef<O>) -> Option<NodeId> {
        arena_copy_tree(src.node, src.arena, &mut self.arena)
    }
    pub(crate) fn tree_ref(&self) -> IrTreeRef<'_, O> {
        IrTreeRef {
            node: self.root,
            arena: &self.arena,
        }
    }
    pub(crate) fn tree_at_node(&self, node: NodeId) -> IrTreeRef<'_, O> {
        IrTreeRef {
            node,
            arena: &self.arena,
        }
    }
    pub(crate) fn get_mut(&mut self, node: NodeId) -> Option<&mut Node<IrSum<O>>> {
        self.arena.get_mut(node)
    }
    pub(crate) fn root_mut(&mut self) -> Option<&mut Node<IrSum<O>>> {
        self.arena.get_mut(self.root)
    }
}

#[allow(dead_code)]
impl<'a, O: OutputFormat> IrTreeRef<'a, O> {
    pub(crate) fn new(node: NodeId, arena: &'a IrArena<O>) -> Self {
        Self { node, arena }
    }
    pub(crate) fn with_node(&self, node: NodeId) -> IrTreeRef<'_, O> {
        IrTreeRef {
            node,
            arena: self.arena,
        }
    }
}

impl<O: OutputFormat> fmt::Display for IrTree<O> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.tree_ref().fmt(f)
    }
}

impl<O: OutputFormat> fmt::Debug for IrTree<O> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.tree_ref().fmt(f)
    }
}

impl<O: OutputFormat> fmt::Debug for IrTreeMut<'_, O> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        <IrTreeRef<'_, _> as fmt::Debug>::fmt(&self.as_ref(), f)
    }
}

pub(crate) struct IrTreeRef<'a, O: OutputFormat = Markup> {
    pub(crate) node: NodeId,
    pub(crate) arena: &'a IrArena<O>,
}

impl<'a, O: OutputFormat> Clone for IrTreeRef<'a, O> {
    fn clone(&self) -> Self {
        let Self { node, arena } = *self;
        Self { node, arena }
    }
}
impl<'a, O: OutputFormat> Copy for IrTreeRef<'a, O> {}

pub(crate) struct IrTreeMut<'a, O: OutputFormat = Markup> {
    pub node: NodeId,
    pub arena: &'a mut IrArena<O>,
}

#[allow(dead_code)]
impl<'a, O: OutputFormat> IrTreeRef<'a, O> {
    pub(crate) fn children<'b>(&'b self) -> impl Iterator<Item = IrTreeRef<'b, O>> + 'b {
        let Self { node, arena } = self;
        node.children(arena)
            .map(move |child| IrTreeRef { node: child, arena })
    }
    pub(crate) fn reverse_children<'b>(&'b self) -> impl Iterator<Item = IrTreeRef<'b, O>> + 'b {
        let Self { node, arena } = self;
        node.children(arena)
            .rev()
            .map(move |child| IrTreeRef { node: child, arena })
    }
    pub(crate) fn get_node(&self) -> Option<&'a Node<IrSum<O>>> {
        self.arena.get(self.node)
    }
    pub(crate) fn get_node_at(&self, node: NodeId) -> Option<&'a Node<IrSum<O>>> {
        self.arena.get(node)
    }
}

#[allow(dead_code)]
impl<'a, O: OutputFormat> IrTreeMut<'a, O> {
    pub(crate) fn root_mut(&mut self) -> Option<&mut Node<IrSum<O>>> {
        self.arena.get_mut(self.node)
    }
    pub(crate) fn get_mut(&mut self, node: NodeId) -> Option<&mut Node<IrSum<O>>> {
        self.arena.get_mut(node)
    }
    pub(crate) fn get(&self, node: NodeId) -> Option<&Node<IrSum<O>>> {
        self.arena.get(node)
    }
    pub(crate) fn get_node(&self) -> Option<&Node<IrSum<O>>> {
        self.arena.get(self.node)
    }
    pub(crate) fn get_node_at(&self, node: NodeId) -> Option<&Node<IrSum<O>>> {
        self.arena.get(node)
    }
    pub(crate) fn children<'b>(&'b self) -> impl Iterator<Item = IrTreeRef<'b, O>> + 'b {
        let arena: &'b IrArena<O> = self.arena;
        self.node
            .children(arena)
            .map(move |child| IrTreeRef { node: child, arena })
    }
    pub(crate) fn reverse_children<'b>(&'b self) -> impl Iterator<Item = IrTreeRef<'b, O>> + 'b {
        let arena: &'b IrArena<O> = self.arena;
        self.node
            .children(arena)
            .rev()
            .map(move |child| IrTreeRef { node: child, arena })
    }
    pub(crate) fn list_year_suffix_hooks(&self) -> Vec<NodeId> {
        self.as_ref().list_year_suffix_hooks()
    }
}

impl<'a, O: OutputFormat> fmt::Display for IrTreeRef<'a, O> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fn go<O2: OutputFormat>(
            indent: u32,
            node: NodeId,
            arena: &IrArena<O2>,
            f: &mut fmt::Formatter<'_>,
        ) -> fmt::Result {
            let pair = arena.get(node).unwrap().get();
            for _ in 0..indent {
                write!(f, "  ")?;
            }
            writeln!(f, " - [{:?}] {}", pair.1, pair.0)?;
            node.children(arena)
                .try_for_each(|ch| go(indent + 1, ch, arena, f))
        }
        writeln!(f)?;
        go(0, self.node, self.arena, f)
    }
}

impl<'a, O: OutputFormat> fmt::Debug for IrTreeRef<'a, O> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fn go<O2: OutputFormat>(
            indent: u32,
            node: NodeId,
            arena: &IrArena<O2>,
            f: &mut fmt::Formatter<'_>,
        ) -> fmt::Result {
            let pair = arena.get(node).unwrap().get();
            for _ in 0..indent {
                write!(f, "  ")?;
            }
            writeln!(f, " - [{:?}] {:?}", pair.1, pair.0)?;
            node.children(arena)
                .try_for_each(|ch| go(indent + 1, ch, arena, f))
        }
        writeln!(f)?;
        go(0, self.node, self.arena, f)
    }
}

fn arena_copy_node<T: Clone>(
    src_node: NodeId,
    src_arena: &Arena<T>,
    dst_arena: &mut Arena<T>,
) -> Option<NodeId> {
    let node = src_arena.get(src_node)?;
    let new_node = dst_arena.new_node(node.get().clone());
    Some(new_node)
}

fn arena_copy_children<T: Clone>(
    src_node: NodeId,
    src_arena: &Arena<T>,
    dst_node: NodeId,
    dst_arena: &mut Arena<T>,
) {
    for src_child in src_node.children(src_arena) {
        let dst_child = arena_copy_node(src_child, src_arena, dst_arena)
            .expect("children are always valid node ids");
        dst_node.append(dst_child, dst_arena);
        arena_copy_children(src_child, src_arena, dst_child, dst_arena);
    }
}

fn arena_copy_tree<T: Clone>(
    src_root: NodeId,
    src_arena: &Arena<T>,
    dst_arena: &mut Arena<T>,
) -> Option<NodeId> {
    let dst_root = arena_copy_node(src_root, src_arena, dst_arena)?;
    arena_copy_children(src_root, src_arena, dst_root, dst_arena);
    Some(dst_root)
}

#[allow(dead_code)]
impl<'a, O: OutputFormat> IrTreeRef<'a, O> {
    pub(crate) fn list_year_suffix_hooks(&self) -> Vec<NodeId> {
        fn list_ysh_inner<O: OutputFormat>(tree: IrTreeRef<O>, vec: &mut Vec<NodeId>) {
            let me = match tree.arena.get(tree.node) {
                Some(x) => x.get(),
                None => return,
            };
            match &me.0 {
                IR::YearSuffix(..) => vec.push(tree.node),
                IR::NameCounter(_) | IR::Rendered(_) | IR::Name(_) => {}
                IR::ConditionalDisamb(_) | IR::Seq(_) | IR::Substitute => {
                    tree.children().for_each(|child| list_ysh_inner(child, vec));
                }
            }
        }
        let mut vec = Vec::new();
        list_ysh_inner(*self, &mut vec);
        vec
    }
}

#[allow(dead_code)]
impl<O: OutputFormat> IrTree<O> {
    pub(crate) fn mutable(&mut self) -> IrTreeMut<'_, O> {
        IrTreeMut {
            node: self.root,
            arena: &mut self.arena,
        }
    }
    pub(crate) fn recompute_group_vars(&mut self) {
        self.mutable().recompute_group_vars()
    }
}

#[allow(dead_code)]
impl<'a, O: OutputFormat> IrTreeMut<'a, O> {
    pub(crate) fn tree_at_node(&self, node: NodeId) -> IrTreeRef<'_, O> {
        IrTreeRef {
            node,
            arena: self.arena,
        }
    }
    pub(crate) fn as_ref(&self) -> IrTreeRef<'_, O> {
        IrTreeRef {
            node: self.node,
            arena: self.arena,
        }
    }
    pub(crate) fn with_node<R>(
        &mut self,
        node: NodeId,
        f: impl FnOnce(&mut IrTreeMut<'_, O>) -> R,
    ) -> R {
        let my_node = core::mem::replace(&mut self.node, node);
        let res = f(self);
        self.node = my_node;
        res
    }
    pub(crate) fn recompute_group_vars(&mut self) {
        if self.root_mut().is_none() {
            return;
        }
        // todo: share this allocation over all nodes
        let mut queue: smallvec::SmallVec<[(NodeId, Option<GroupVars>); 16]> =
            smallvec::SmallVec::new();
        for node in self.node.descendants(&self.arena) {
            match &self.get(node).unwrap().get().0 {
                IR::Seq(seq) => {
                    queue.push((node, seq.dropped_gv));
                }
                _ => {}
            }
        }
        // Reverse, such that descendants are recalculated first
        for (seq_node, dropped_gv) in queue.into_iter().rev() {
            let seq_tree = self.tree_at_node(seq_node);
            let force = IrSeq::overall_group_vars(dropped_gv, seq_tree);
            let existing = self.arena.get(seq_node).unwrap().get().1;
            if existing != force {
                log::debug!("recompute rewriting gv to {:?} {}", force, seq_tree);
            }
            self.arena.get_mut(seq_node).unwrap().get_mut().1 = force;
        }
    }
}
