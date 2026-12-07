//! RINCH: `TaffyTree` keeps no rounded layout. `TaffyTree::layout` computes it from the unrounded
//! layout and the parent's rounding origin the last compute recorded (`taffy::rounded_layout`).
//! These tests hold that to the layouts `taffy::round_layout` stores, the walk `TaffyTree` used to
//! run at the end of every compute, on trees whose unrounded values are far off the pixel grid:
//! fractional insets nested deep enough that rounding each level on its own drifts.

use std::collections::HashMap;

use taffy::prelude::*;
use taffy::{round_layout, RoundTree, TraversePartialTree, TraverseTree};

/// `round_layout`'s stored output for a `TaffyTree`'s current unrounded layouts.
struct Reference<'t> {
    tree: &'t TaffyTree<()>,
    rounded: HashMap<NodeId, Layout>,
}

impl Reference<'_> {
    /// What `round_layout` stores for every node under `root`, rounding from `root`
    fn round(tree: &TaffyTree<()>, root: NodeId) -> HashMap<NodeId, Layout> {
        let mut reference = Reference { tree, rounded: HashMap::new() };
        round_layout(&mut reference, root);
        reference.rounded
    }
}

impl TraversePartialTree for Reference<'_> {
    type ChildIter<'a>
        = std::vec::IntoIter<NodeId>
    where
        Self: 'a;

    fn child_ids(&self, parent: NodeId) -> Self::ChildIter<'_> {
        self.tree.children(parent).unwrap().into_iter()
    }

    fn child_count(&self, parent: NodeId) -> usize {
        self.tree.child_count(parent)
    }

    fn get_child_id(&self, parent: NodeId, index: usize) -> NodeId {
        self.tree.child_at_index(parent, index).unwrap()
    }
}

impl TraverseTree for Reference<'_> {}

impl RoundTree for Reference<'_> {
    fn get_unrounded_layout(&self, node: NodeId) -> Layout {
        *self.tree.unrounded_layout(node)
    }

    fn set_final_layout(&mut self, node: NodeId, layout: &Layout) {
        self.rounded.insert(node, *layout);
    }
}

/// A chain of `depth` boxes, each inset in its parent by a fractional padding and border, with a
/// row of fractional-width leaves at the bottom. Returns the root and every node.
fn fractional_tree(taffy: &mut TaffyTree<()>, depth: usize) -> (NodeId, Vec<NodeId>) {
    let mut nodes = Vec::new();
    let leaves: Vec<NodeId> = [10.3, 20.45, 7.7]
        .into_iter()
        .map(|w| {
            taffy
                .new_leaf(Style {
                    size: Size { width: length(w), height: length(w / 3.0) },
                    margin: Rect { left: length(0.35), right: length(0.6), top: length(0.25), bottom: zero() },
                    ..Default::default()
                })
                .unwrap()
        })
        .collect();
    nodes.extend(&leaves);
    let mut inner = taffy.new_with_children(Style { display: Display::Flex, ..Default::default() }, &leaves).unwrap();
    nodes.push(inner);
    for level in 0..depth {
        let inset = 13.774 + level as f32 * 0.111;
        inner = taffy
            .new_with_children(
                Style {
                    display: if level % 2 == 0 { Display::Block } else { Display::Flex },
                    padding: Rect {
                        left: length(inset),
                        right: length(0.4),
                        top: length(inset / 2.0),
                        bottom: length(0.3),
                    },
                    border: Rect { left: length(0.45), right: length(1.55), top: length(0.5), bottom: length(0.75) },
                    ..Default::default()
                },
                &[inner],
            )
            .unwrap();
        nodes.push(inner);
    }
    (inner, nodes)
}

fn assert_matches_reference(taffy: &TaffyTree<()>, root: NodeId, nodes: &[NodeId]) {
    let reference = Reference::round(taffy, root);
    for &node in nodes {
        assert_eq!(taffy.layout(node).unwrap(), reference[&node], "node {node:?}");
    }
}

#[test]
fn a_layout_read_is_the_one_round_layout_stores() {
    let mut taffy: TaffyTree<()> = TaffyTree::new();
    let (root, nodes) = fractional_tree(&mut taffy, 10);
    taffy
        .compute_layout(root, Size { width: AvailableSpace::Definite(637.37), height: AvailableSpace::MaxContent })
        .unwrap();
    // Off the grid, or the test proves nothing: the unrounded and rounded layouts differ.
    let leaf = nodes[0];
    assert_ne!(*taffy.unrounded_layout(leaf), taffy.layout(leaf).unwrap());
    assert_matches_reference(&taffy, root, &nodes);
}

#[test]
fn a_relayout_reads_the_new_rounding() {
    let mut taffy: TaffyTree<()> = TaffyTree::new();
    let (root, nodes) = fractional_tree(&mut taffy, 6);
    taffy.compute_layout(root, Size::MAX_CONTENT).unwrap();
    let leaf = nodes[1];
    let (unrounded, rounded) = (*taffy.unrounded_layout(leaf), taffy.layout(leaf).unwrap());
    // Moving an ancestor moves every rounding origin below it, the leaf's own layout unchanged.
    let mut style = taffy.style(nodes[5]).unwrap().clone();
    style.padding.left = length(3.49);
    taffy.set_style(nodes[5], style).unwrap();
    taffy.compute_layout(root, Size::MAX_CONTENT).unwrap();
    assert_matches_reference(&taffy, root, &nodes);
    assert_eq!(*taffy.unrounded_layout(leaf), unrounded);
    assert_ne!(taffy.layout(leaf).unwrap(), rounded, "the move reached the leaf's rounding");
}

#[test]
fn a_subtree_compute_rounds_from_its_own_root() {
    let mut taffy: TaffyTree<()> = TaffyTree::new();
    let (root, nodes) = fractional_tree(&mut taffy, 6);
    taffy.compute_layout(root, Size::MAX_CONTENT).unwrap();
    let inner = nodes[6];
    taffy
        .compute_layout(inner, Size { width: AvailableSpace::Definite(301.6), height: AvailableSpace::MaxContent })
        .unwrap();
    let below: Vec<NodeId> = nodes[..=6].to_vec();
    assert_matches_reference(&taffy, inner, &below);
}

#[test]
fn a_detached_node_keeps_the_layout_it_was_last_given() {
    let mut taffy: TaffyTree<()> = TaffyTree::new();
    let (root, nodes) = fractional_tree(&mut taffy, 6);
    taffy.compute_layout(root, Size::MAX_CONTENT).unwrap();
    let (leaf, parent) = (nodes[1], nodes[3]);
    let last = taffy.layout(leaf).unwrap();
    taffy.remove_child(parent, leaf).unwrap();
    let mut style = taffy.style(nodes[6]).unwrap().clone();
    style.padding.left = length(40.7);
    taffy.set_style(nodes[6], style).unwrap();
    taffy.compute_layout(root, Size::MAX_CONTENT).unwrap();
    assert_eq!(taffy.layout(leaf).unwrap(), last);
}

#[test]
fn a_node_never_laid_out_reads_the_empty_layout() {
    let mut taffy: TaffyTree<()> = TaffyTree::new();
    let leaf = taffy.new_leaf(Style::default()).unwrap();
    assert_eq!(taffy.layout(leaf).unwrap(), Layout::new());
}

#[test]
fn without_rounding_a_layout_read_is_the_unrounded_one() {
    let mut taffy: TaffyTree<()> = TaffyTree::new();
    taffy.disable_rounding();
    let (root, nodes) = fractional_tree(&mut taffy, 4);
    taffy.compute_layout(root, Size::MAX_CONTENT).unwrap();
    for node in nodes {
        assert_eq!(taffy.layout(node).unwrap(), *taffy.unrounded_layout(node));
    }
}
