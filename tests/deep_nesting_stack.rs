//! RINCH (#3177): deeply nested containers must lay out on a small thread stack.
//!
//! Each level of nesting is a level of recursion through the layout algorithm, so the stack a
//! layout needs grows with the depth of the tree, by the size of the frames on that path. In a
//! debug build those frames were 15–33 KB a level (flexbox 14.6 KB, block 20 KB, grid 33 KB with
//! `TaffyTree`'s own frames), and about 140 nested flex boxes overflowed a 2 MiB stack. These
//! tests lay out 100 levels on a 1 MiB stack, a budget of about 10 KB a level, in every container
//! kind and on its in-flow and absolutely positioned paths. A stack overflow aborts the test binary.
#![cfg(feature = "taffy_tree")]

use taffy::prelude::*;

/// The depth of each chain of nested containers
const DEPTH: usize = 100;

/// The stack the layout runs on: about 10 KB per level of `DEPTH`
const STACK_SIZE: usize = 1 << 20;

/// The width of the leaf at the bottom of each chain
const LEAF_WIDTH: f32 = 50.0;

/// Lay out a chain of `DEPTH` containers of the style `style` makes (a `Style` is not `Send`),
/// each the only child of the one above it, under `available_space`, on a thread with a
/// `STACK_SIZE` stack, and return the leaf's laid out width.
fn lay_out_chain(style: fn() -> Style, available_space: Size<AvailableSpace>) -> f32 {
    std::thread::Builder::new()
        .stack_size(STACK_SIZE)
        .spawn(move || {
            let mut tree: TaffyTree<()> = TaffyTree::new();
            let leaf = Style { size: Size { width: length(LEAF_WIDTH), height: length(20.0) }, ..Default::default() };
            let leaf = tree.new_leaf(leaf).unwrap();
            let mut node = leaf;
            for _ in 0..DEPTH {
                node = tree.new_with_children(style(), &[node]).unwrap();
            }
            tree.compute_layout(node, available_space).unwrap();
            tree.layout(leaf).unwrap().size.width
        })
        .unwrap()
        .join()
        .unwrap()
}

/// Lay out a chain of `style` under a max-content and a definite available space. The leaf has
/// its own width once the layout has reached it, at the bottom of the chain.
fn assert_chain_lays_out(style: fn() -> Style) {
    assert_eq!(lay_out_chain(style, Size::MAX_CONTENT), LEAF_WIDTH);
    let definite = Size { width: AvailableSpace::Definite(800.0), height: AvailableSpace::Definite(600.0) };
    assert_eq!(lay_out_chain(style, definite), LEAF_WIDTH);
}

#[cfg(feature = "flexbox")]
#[test]
fn deep_flex_nesting_fits_a_small_stack() {
    assert_chain_lays_out(|| Style { display: Display::Flex, ..Default::default() });
    assert_chain_lays_out(|| Style {
        display: Display::Flex,
        flex_direction: FlexDirection::Column,
        ..Default::default()
    });
    assert_chain_lays_out(|| Style { display: Display::Flex, position: Position::Absolute, ..Default::default() });
}

#[cfg(feature = "block_layout")]
#[test]
fn deep_block_nesting_fits_a_small_stack() {
    assert_chain_lays_out(|| Style { display: Display::Block, ..Default::default() });
    assert_chain_lays_out(|| Style { display: Display::Block, position: Position::Absolute, ..Default::default() });
}

#[cfg(feature = "grid")]
#[test]
fn deep_grid_nesting_fits_a_small_stack() {
    assert_chain_lays_out(|| Style { display: Display::Grid, ..Default::default() });
    assert_chain_lays_out(|| Style { display: Display::Grid, position: Position::Absolute, ..Default::default() });
}
