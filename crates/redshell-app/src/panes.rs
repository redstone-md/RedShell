//! Split-pane layout of one tab.
//!
//! The tree is generic over its leaf so the layout logic (splitting,
//! closing, resizing) is plain data and unit-tested without a window.
//! Every split keeps one size ratio per child; ratios sum to 1.
//!
//! A tree of session ids is what is saved at exit to bring a tab's layout
//! back (see `restore`), so the tree serialises with serde.

use serde::{Deserialize, Serialize};

/// Direction children of a split are laid out in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Axis {
    /// Side by side (a vertical divider between children).
    Horizontal,
    /// Stacked (a horizontal divider between children).
    Vertical,
}

/// Smallest share a pane can be dragged down to.
pub const MIN_RATIO: f32 = 0.05;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PaneNode<L> {
    Leaf(L),
    Split { axis: Axis, children: Vec<PaneNode<L>>, ratios: Vec<f32> },
}

impl<L> PaneNode<L> {
    /// The same layout with every leaf turned into `f(leaf)`, in reading order.
    pub fn map<M>(self, mut f: impl FnMut(L) -> M) -> PaneNode<M> {
        self.map_with(&mut f)
    }

    fn map_with<M>(self, f: &mut dyn FnMut(L) -> M) -> PaneNode<M> {
        match self {
            PaneNode::Leaf(l) => PaneNode::Leaf(f(l)),
            PaneNode::Split { axis, children, ratios } => {
                PaneNode::Split { axis, children: children.into_iter().map(|c| c.map_with(f)).collect(), ratios }
            }
        }
    }

    /// The layout with every leaf turned into `f(leaf)`, without the leaves
    /// it gives `None` for. The rest of a split share a dropped pane's space
    /// in proportion, and a split left with one pane becomes that pane.
    /// `None` when no leaf is left.
    pub fn filter_map<M>(self, mut f: impl FnMut(L) -> Option<M>) -> Option<PaneNode<M>> {
        self.filter_map_with(&mut f)
    }

    fn filter_map_with<M>(self, f: &mut dyn FnMut(L) -> Option<M>) -> Option<PaneNode<M>> {
        let (axis, children, ratios) = match self {
            PaneNode::Leaf(l) => return f(l).map(PaneNode::Leaf),
            PaneNode::Split { axis, children, ratios } => (axis, children, ratios),
        };
        let (mut kept, mut shares) = (Vec::new(), Vec::new());
        for (child, share) in children.into_iter().zip(ratios) {
            match child.filter_map_with(f) {
                None => {}
                // A collapsed child with this split's axis merges into it.
                Some(PaneNode::Split { axis: inner, children, ratios }) if inner == axis => {
                    kept.extend(children);
                    shares.extend(ratios.into_iter().map(|r| r * share));
                }
                Some(child) => {
                    kept.push(child);
                    shares.push(share);
                }
            }
        }
        if kept.len() < 2 {
            return kept.pop();
        }
        let total: f32 = shares.iter().sum();
        Some(PaneNode::Split { axis, children: kept, ratios: shares.into_iter().map(|r| r / total).collect() })
    }

    /// Whether every split has two or more children, each with a finite,
    /// positive share: what the layout code relies on. A tree read back from
    /// disk is checked before it is used.
    pub fn is_sound(&self) -> bool {
        match self {
            PaneNode::Leaf(_) => true,
            PaneNode::Split { children, ratios, .. } => {
                children.len() >= 2
                    && ratios.len() == children.len()
                    && ratios.iter().all(|r| r.is_finite() && *r > 0.0)
                    && children.iter().all(Self::is_sound)
            }
        }
    }
}

impl<L: Clone + PartialEq> PaneNode<L> {
    /// Every leaf, in reading order.
    pub fn leaves(&self) -> Vec<L> {
        let mut out = Vec::new();
        self.collect(&mut out);
        out
    }

    fn collect(&self, out: &mut Vec<L>) {
        match self {
            PaneNode::Leaf(l) => out.push(l.clone()),
            PaneNode::Split { children, .. } => children.iter().for_each(|c| c.collect(out)),
        }
    }

    /// Splits the leaf `target`, placing `new` after it. Inside a split with
    /// the same axis the new pane becomes a sibling and takes half of the
    /// target's share; otherwise the target becomes a two-way split.
    pub fn split(&mut self, target: &L, new: L, axis: Axis) -> bool {
        match self {
            PaneNode::Leaf(l) if l == target => {
                let old = std::mem::replace(self, PaneNode::Split { axis, children: Vec::new(), ratios: Vec::new() });
                *self = PaneNode::Split { axis, children: vec![old, PaneNode::Leaf(new)], ratios: vec![0.5, 0.5] };
                true
            }
            PaneNode::Leaf(_) => false,
            PaneNode::Split { axis: a, children, ratios } => {
                for i in 0..children.len() {
                    if *a == axis && matches!(&children[i], PaneNode::Leaf(l) if l == target) {
                        children.insert(i + 1, PaneNode::Leaf(new));
                        split_share(ratios, i);
                        return true;
                    }
                    if children[i].split(target, new.clone(), axis) {
                        return true;
                    }
                }
                false
            }
        }
    }

    /// Removes a leaf. Its share goes to a neighbour, splits left with one
    /// child collapse, and a collapsed split with the parent's axis is merged
    /// into the parent.
    pub fn remove(&mut self, target: &L) -> bool {
        let PaneNode::Split { axis, children, ratios } = self else { return false };
        let removed = match children.iter().position(|c| matches!(c, PaneNode::Leaf(l) if l == target)) {
            Some(i) => {
                children.remove(i);
                remove_share(ratios, i);
                true
            }
            None => match children.iter_mut().position(|c| c.remove(target)) {
                Some(i) => {
                    flatten_child(*axis, children, ratios, i);
                    true
                }
                None => false,
            },
        };
        if children.len() == 1 {
            *self = children.pop().unwrap();
        }
        removed
    }

    /// Swaps the leaf `target` for `new`, keeping the layout.
    pub fn replace(&mut self, target: &L, new: L) -> bool {
        match self {
            PaneNode::Leaf(l) if l == target => {
                *l = new;
                true
            }
            PaneNode::Leaf(_) => false,
            PaneNode::Split { children, .. } => children.iter_mut().any(|c| c.replace(target, new.clone())),
        }
    }

    /// The node reached by following child indices from this one.
    pub fn at_mut(&mut self, path: &[usize]) -> Option<&mut PaneNode<L>> {
        match path.split_first() {
            None => Some(self),
            Some((&i, rest)) => match self {
                PaneNode::Split { children, .. } => children.get_mut(i)?.at_mut(rest),
                PaneNode::Leaf(_) => None,
            },
        }
    }

    /// Moves divider `divider` (between children `divider` and `divider + 1`)
    /// of the split at `path` to `at`, a fraction of the split's size.
    pub fn move_divider(&mut self, path: &[usize], divider: usize, at: f32) -> bool {
        match self.at_mut(path) {
            Some(PaneNode::Split { ratios, .. }) => set_divider(ratios, divider, at, MIN_RATIO),
            _ => false,
        }
    }

    /// Gives every child of the split at `path` an equal share.
    pub fn equalize(&mut self, path: &[usize]) -> bool {
        match self.at_mut(path) {
            Some(PaneNode::Split { ratios, .. }) => {
                let n = ratios.len() as f32;
                ratios.iter_mut().for_each(|r| *r = 1.0 / n);
                true
            }
            _ => false,
        }
    }
}

/// Inserts a share after `i`, splitting child `i`'s share in half.
pub fn split_share(ratios: &mut Vec<f32>, i: usize) {
    let half = ratios[i] / 2.0;
    ratios[i] = half;
    ratios.insert(i + 1, half);
}

/// Removes share `i` and gives it to the previous child (or the next one
/// when `i` was first).
pub fn remove_share(ratios: &mut Vec<f32>, i: usize) {
    let share = ratios.remove(i);
    if ratios.is_empty() {
        return;
    }
    let to = i.saturating_sub(1).min(ratios.len() - 1);
    ratios[to] += share;
}

/// Places divider `divider` at fraction `at` of the whole split. Only the two
/// children next to the divider change size; each keeps at least `min`.
pub fn set_divider(ratios: &mut [f32], divider: usize, at: f32, min: f32) -> bool {
    if divider + 1 >= ratios.len() {
        return false;
    }
    let start: f32 = ratios[..divider].iter().sum();
    let pair = ratios[divider] + ratios[divider + 1];
    let min = min.min(pair / 2.0);
    let first = (at - start).clamp(min, pair - min);
    if !first.is_finite() {
        return false;
    }
    ratios[divider] = first;
    ratios[divider + 1] = pair - first;
    true
}

/// Fractions (0..1) where each divider of a split sits.
pub fn divider_positions(ratios: &[f32]) -> Vec<f32> {
    ratios
        .iter()
        .take(ratios.len().saturating_sub(1))
        .scan(0.0, |acc, r| {
            *acc += r;
            Some(*acc)
        })
        .collect()
}

/// After child `i` changed, merges it into the parent when it collapsed to a
/// split with the parent's axis (keeping on-screen sizes).
fn flatten_child<L>(axis: Axis, children: &mut Vec<PaneNode<L>>, ratios: &mut Vec<f32>, i: usize) {
    if !matches!(&children[i], PaneNode::Split { axis: a, .. } if *a == axis) {
        return;
    }
    let PaneNode::Split { children: inner, ratios: inner_ratios, .. } = children.remove(i) else { unreachable!() };
    let share = ratios.remove(i);
    for (k, (child, r)) in inner.into_iter().zip(inner_ratios).enumerate() {
        children.insert(i + k, child);
        ratios.insert(i + k, r * share);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Node = PaneNode<u32>;

    fn close(a: &[f32], b: &[f32]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-5)
    }

    fn ratios(n: &Node) -> Vec<f32> {
        match n {
            PaneNode::Split { ratios, .. } => ratios.clone(),
            PaneNode::Leaf(_) => vec![],
        }
    }

    #[test]
    fn split_same_axis_halves_target_share() {
        let mut n = Node::Leaf(1);
        assert!(n.split(&1, 2, Axis::Horizontal));
        assert!(close(&ratios(&n), &[0.5, 0.5]));
        assert!(n.split(&2, 3, Axis::Horizontal));
        assert_eq!(n.leaves(), vec![1, 2, 3]);
        assert!(close(&ratios(&n), &[0.5, 0.25, 0.25]));
    }

    #[test]
    fn split_other_axis_nests() {
        let mut n = Node::Leaf(1);
        n.split(&1, 2, Axis::Horizontal);
        n.split(&2, 3, Axis::Vertical);
        assert_eq!(n.leaves(), vec![1, 2, 3]);
        match &n {
            PaneNode::Split { children, .. } => {
                assert!(matches!(&children[1], PaneNode::Split { axis: Axis::Vertical, .. }))
            }
            _ => panic!("expected split"),
        }
        assert!(!n.split(&9, 4, Axis::Vertical));
    }

    #[test]
    fn remove_gives_share_to_neighbour_and_collapses() {
        let mut n = Node::Leaf(1);
        n.split(&1, 2, Axis::Horizontal);
        n.split(&2, 3, Axis::Horizontal);
        assert!(n.remove(&2));
        assert_eq!(n.leaves(), vec![1, 3]);
        assert!(close(&ratios(&n), &[0.75, 0.25]));
        assert!(n.remove(&1));
        assert_eq!(n, Node::Leaf(3));
        assert!(!n.remove(&3), "the last pane is never removed from a leaf");
    }

    #[test]
    fn remove_flattens_same_axis_grandchildren() {
        // H[1, V[2, H[3, 4]]] — removing 2 leaves H[3, 4] inside H.
        let mut n = Node::Leaf(1);
        n.split(&1, 2, Axis::Horizontal);
        n.split(&2, 3, Axis::Vertical);
        n.split(&3, 4, Axis::Horizontal);
        assert!(n.remove(&2));
        assert_eq!(n.leaves(), vec![1, 3, 4]);
        match &n {
            PaneNode::Split { axis, children, ratios } => {
                assert_eq!(*axis, Axis::Horizontal);
                assert!(children.iter().all(|c| matches!(c, PaneNode::Leaf(_))));
                assert!(close(ratios, &[0.5, 0.25, 0.25]));
            }
            _ => panic!("expected split"),
        }
    }

    #[test]
    fn divider_moves_only_neighbours_and_clamps() {
        let mut r = vec![0.25, 0.25, 0.5];
        assert!(set_divider(&mut r, 0, 0.4, MIN_RATIO));
        assert!(close(&r, &[0.4, 0.1, 0.5]));
        assert!(set_divider(&mut r, 1, 0.0, MIN_RATIO));
        assert!(close(&r, &[0.4, MIN_RATIO, 0.6 - MIN_RATIO]));
        assert!(set_divider(&mut r, 1, 2.0, MIN_RATIO));
        assert!(close(&r, &[0.4, 0.6 - MIN_RATIO, MIN_RATIO]));
        assert!(!set_divider(&mut r, 2, 0.5, MIN_RATIO));
        assert!((r.iter().sum::<f32>() - 1.0).abs() < 1e-5);
    }

    #[test]
    fn move_divider_and_equalize_by_path() {
        let mut n = Node::Leaf(1);
        n.split(&1, 2, Axis::Horizontal);
        n.split(&2, 3, Axis::Vertical);
        assert!(n.move_divider(&[1], 0, 0.8));
        match n.at_mut(&[1]) {
            Some(PaneNode::Split { ratios, .. }) => assert!(close(ratios, &[0.8, 0.2])),
            _ => panic!("expected split"),
        }
        assert!(n.equalize(&[1]));
        match n.at_mut(&[1]) {
            Some(PaneNode::Split { ratios, .. }) => assert!(close(ratios, &[0.5, 0.5])),
            _ => panic!("expected split"),
        }
        assert!(!n.move_divider(&[0], 0, 0.5), "a leaf has no divider");
        assert!(n.at_mut(&[5]).is_none());
    }

    #[test]
    fn replace_keeps_layout() {
        let mut n = Node::Leaf(1);
        n.split(&1, 2, Axis::Horizontal);
        n.move_divider(&[], 0, 0.3);
        assert!(n.replace(&2, 7));
        assert_eq!(n.leaves(), vec![1, 7]);
        assert!(close(&ratios(&n), &[0.3, 0.7]));
    }

    /// H[1, V[2, 3]] with the vertical split dragged to 0.8 / 0.2.
    fn three_panes() -> Node {
        let mut n = Node::Leaf(1);
        n.split(&1, 2, Axis::Horizontal);
        n.split(&2, 3, Axis::Vertical);
        n.move_divider(&[1], 0, 0.8);
        n
    }

    #[test]
    fn layout_round_trips_through_json() {
        let n = three_panes();
        let json = serde_json::to_string(&n).unwrap();
        let back: Node = serde_json::from_str(&json).unwrap();
        assert_eq!(back, n);
        assert!(back.is_sound());
    }

    #[test]
    fn map_keeps_the_layout() {
        let n = three_panes().map(|l| l * 10);
        assert_eq!(n.leaves(), vec![10, 20, 30]);
        assert_eq!(n.map(|l| l / 10), three_panes());
    }

    /// Keeps the leaves `keep` accepts.
    fn keep(n: Node, keep: impl Fn(u32) -> bool) -> Option<Node> {
        n.filter_map(|l| keep(l).then_some(l))
    }

    #[test]
    fn filter_map_drops_leaves_and_collapses() {
        // 2 goes and V[3] collapses into H[1, 3]; 3 keeps the whole half.
        let n = keep(three_panes(), |l| l != 2).unwrap();
        assert_eq!(n.leaves(), vec![1, 3]);
        assert!(matches!(&n, PaneNode::Split { axis: Axis::Horizontal, .. }));
        assert!(close(&ratios(&n), &[0.5, 0.5]));
        assert!(n.is_sound());

        // 1 goes and the vertical split is all that is left, sizes intact.
        let n = keep(three_panes(), |l| l != 1).unwrap();
        assert!(matches!(&n, PaneNode::Split { axis: Axis::Vertical, .. }));
        assert!(close(&ratios(&n), &[0.8, 0.2]));

        assert_eq!(keep(three_panes(), |l| l == 3), Some(Node::Leaf(3)));
        assert_eq!(keep(three_panes(), |_| true), Some(three_panes()));
        assert_eq!(keep(three_panes(), |_| false), None);
        assert_eq!(three_panes().filter_map(|l| (l != 2).then(|| l * 10)).unwrap().leaves(), vec![10, 30]);
    }

    #[test]
    fn filter_map_shares_space_in_proportion_and_merges_same_axis_splits() {
        // H[1, V[2, H[3, 4]]]: without 2, H[3, 4] joins the outer split.
        let mut n = Node::Leaf(1);
        n.split(&1, 2, Axis::Horizontal);
        n.split(&2, 3, Axis::Vertical);
        n.split(&3, 4, Axis::Horizontal);
        let n = keep(n, |l| l != 2).unwrap();
        assert_eq!(n.leaves(), vec![1, 3, 4]);
        assert!(close(&ratios(&n), &[0.5, 0.25, 0.25]));

        let mut n = Node::Leaf(1);
        n.split(&1, 2, Axis::Horizontal);
        n.split(&2, 3, Axis::Horizontal);
        let n = keep(n, |l| l != 3).unwrap();
        assert!(close(&ratios(&n), &[2.0 / 3.0, 1.0 / 3.0]));
    }

    #[test]
    fn unsound_layouts_are_recognised() {
        let split = |children: Vec<Node>, ratios: Vec<f32>| Node::Split { axis: Axis::Vertical, children, ratios };
        assert!(!split(vec![Node::Leaf(1), Node::Leaf(2)], vec![1.0]).is_sound());
        assert!(!split(vec![Node::Leaf(1)], vec![1.0]).is_sound());
        assert!(!split(vec![Node::Leaf(1), Node::Leaf(2)], vec![0.5, f32::NAN]).is_sound());
        assert!(!split(vec![Node::Leaf(1), split(vec![], vec![])], vec![0.5, 0.5]).is_sound());
    }

    #[test]
    fn divider_positions_are_cumulative() {
        assert!(close(&divider_positions(&[0.5, 0.25, 0.25]), &[0.5, 0.75]));
        assert!(divider_positions(&[1.0]).is_empty());
    }
}
