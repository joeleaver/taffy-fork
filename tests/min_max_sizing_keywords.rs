//! The sizing keywords on `min-width`, `max-width`, `min-height` and `max-height`
//! (`min-content`, `max-content`, `fit-content`, `stretch`; css-sizing-3 §3.1,
//! css-sizing-4 §4; rinch #1275). They laid out as `auto`/`none`: `min_size` and
//! `max_size` were `LengthPercentageAuto`, which has no keyword.
//!
//! Every number is Chrome 159's, measured on the same shapes. The content is
//! font-free: `wrap()` is a wrapping flex row of two 100x20 boxes, so its
//! min-content width is 100 (40 tall) and its max-content width 200 (20 tall);
//! `tall(h)` is a block `h` tall. `rinch-dom`'s `min_max_keyword_tests.rs` has
//! the same shapes in HTML.
#![cfg(all(feature = "block_layout", feature = "flexbox", feature = "grid"))]

use taffy::prelude::*;
use taffy::{Overflow, Point};

const KEYWORDS: [&str; 5] = ["auto", "min-content", "max-content", "fit-content", "stretch"];

fn keyword(k: &str) -> Dimension {
    match k {
        "auto" => Dimension::auto(),
        "min-content" => Dimension::min_content(),
        "max-content" => Dimension::max_content(),
        "fit-content" => Dimension::fit_content(),
        "stretch" => Dimension::stretch(),
        _ => unreachable!(),
    }
}

/// Two 100x20 boxes in a wrapping flex row: min-content 100x40, max-content 200x20.
fn wrap(tree: &mut TaffyTree<()>) -> NodeId {
    let boxes: Vec<_> = (0..2)
        .map(|_| {
            tree.new_leaf(Style {
                size: Size { width: length(100.0), height: length(20.0) },
                flex_shrink: 0.0,
                ..Default::default()
            })
            .unwrap()
        })
        .collect();
    tree.new_with_children(Style { display: Display::Flex, flex_wrap: FlexWrap::Wrap, ..Default::default() }, &boxes)
        .unwrap()
}

/// A block `height` tall.
fn tall(tree: &mut TaffyTree<()>, height: f32) -> NodeId {
    tree.new_leaf(Style {
        display: Display::Block,
        size: Size { width: auto(), height: length(height) },
        ..Default::default()
    })
    .unwrap()
}

/// Lay `root` out in an 800x600 viewport and answer `target`'s border box.
fn size_of(tree: &mut TaffyTree<()>, root: NodeId, target: NodeId) -> (f32, f32) {
    tree.compute_layout(root, Size { width: length(800.0), height: length(600.0) }).unwrap();
    let layout = tree.layout(target).unwrap();
    (layout.size.width, layout.size.height)
}

fn block(style: Style) -> Style {
    Style { display: Display::Block, ..style }
}

/// One shape per context: `build(tree, keyword)` returns the root and the box under test.
type Build = fn(&mut TaffyTree<()>, Dimension) -> (NodeId, NodeId);

fn check(label: &str, build: Build, chrome: [(f32, f32); 5]) {
    for (k, want) in KEYWORDS.iter().zip(chrome) {
        let mut tree = TaffyTree::new();
        let (root, target) = build(&mut tree, keyword(k));
        assert_eq!(size_of(&mut tree, root, target), want, "{label}, `{k}`");
    }
}

/// rinchmon's cards: a grid item spanning two of four `1fr` rows of a 100px grid,
/// holding 120px of content. Its automatic minimum is 0 (it spans flexible tracks,
/// css-grid-1 §6.6), so `auto` stretches it to its 50px area; a content keyword
/// keeps it its content's height (it overflows the area, the rows stay 25).
#[test]
fn a_grid_item_spanning_flexible_rows() {
    check(
        "grid item over 1fr rows, min-height",
        |tree, k| {
            let content = tall(tree, 120.0);
            let item = tree
                .new_with_children(
                    block(Style {
                        grid_row: Line { start: line(1), end: span(2) },
                        min_size: Size { width: auto(), height: k },
                        ..Default::default()
                    }),
                    &[content],
                )
                .unwrap();
            let other_content = tall(tree, 10.0);
            let other = tree
                .new_with_children(
                    block(Style { grid_row: Line { start: line(3), end: span(2) }, ..Default::default() }),
                    &[other_content],
                )
                .unwrap();
            let grid = tree
                .new_with_children(
                    Style {
                        display: Display::Grid,
                        grid_template_rows: vec![fr(1.0), fr(1.0), fr(1.0), fr(1.0)],
                        size: Size { width: length(200.0), height: length(100.0) },
                        ..Default::default()
                    },
                    &[item, other],
                )
                .unwrap();
            (grid, item)
        },
        [(200.0, 50.0), (200.0, 120.0), (200.0, 120.0), (200.0, 120.0), (200.0, 50.0)],
    );
}

/// A grid item spanning two of four `1fr` columns of a 120px grid.
#[test]
fn a_grid_item_spanning_flexible_columns() {
    check(
        "grid item over 1fr columns, min-width",
        |tree, k| {
            let content = wrap(tree);
            let item = tree
                .new_with_children(
                    block(Style {
                        grid_column: Line { start: line(1), end: span(2) },
                        min_size: Size { width: k, height: auto() },
                        ..Default::default()
                    }),
                    &[content],
                )
                .unwrap();
            let grid = tree
                .new_with_children(
                    Style {
                        display: Display::Grid,
                        grid_template_columns: vec![fr(1.0), fr(1.0), fr(1.0), fr(1.0)],
                        size: Size { width: length(120.0), height: auto() },
                        ..Default::default()
                    },
                    &[item],
                )
                .unwrap();
            (grid, item)
        },
        [(60.0, 40.0), (100.0, 40.0), (200.0, 20.0), (100.0, 40.0), (60.0, 40.0)],
    );
}

/// A scroll container flexed from a zero basis in a 100px column, beside a sibling
/// flexed the same: `auto`'s minimum is 0, so each takes half.
#[test]
fn a_column_item_min_height() {
    check(
        "flex column item, min-height",
        |tree, k| {
            let content = tall(tree, 120.0);
            let item = tree
                .new_with_children(
                    block(Style {
                        flex_grow: 1.0,
                        flex_shrink: 1.0,
                        flex_basis: length(0.0),
                        overflow: Point { x: Overflow::Hidden, y: Overflow::Hidden },
                        min_size: Size { width: auto(), height: k },
                        ..Default::default()
                    }),
                    &[content],
                )
                .unwrap();
            let other = tree
                .new_leaf(block(Style {
                    flex_grow: 1.0,
                    flex_shrink: 1.0,
                    flex_basis: length(0.0),
                    ..Default::default()
                }))
                .unwrap();
            let column = tree
                .new_with_children(
                    Style {
                        display: Display::Flex,
                        flex_direction: FlexDirection::Column,
                        size: Size { width: length(200.0), height: length(100.0) },
                        ..Default::default()
                    },
                    &[item, other],
                )
                .unwrap();
            (column, item)
        },
        [(200.0, 50.0), (200.0, 120.0), (200.0, 120.0), (200.0, 120.0), (200.0, 100.0)],
    );
}

/// rinchmon's list (joeleaver/rinchmon#44): `flex: 1 1 27px; height: 0; min-height:
/// 27px; overflow-y: auto` in a 400px column, holding 81px of rows. `max-height:
/// max-content` stops it at its content.
#[test]
fn a_column_item_max_height() {
    check(
        "flex column item, max-height",
        |tree, k| {
            let content = tall(tree, 81.0);
            let item = tree
                .new_with_children(
                    block(Style {
                        flex_grow: 1.0,
                        flex_shrink: 1.0,
                        flex_basis: length(27.0),
                        size: Size { width: auto(), height: length(0.0) },
                        min_size: Size { width: auto(), height: length(27.0) },
                        max_size: Size { width: auto(), height: k },
                        overflow: Point { x: Overflow::Visible, y: Overflow::Scroll },
                        scrollbar_width: 0.0,
                        ..Default::default()
                    }),
                    &[content],
                )
                .unwrap();
            let other = tree
                .new_leaf(block(Style {
                    size: Size { width: auto(), height: length(10.0) },
                    flex_shrink: 0.0,
                    ..Default::default()
                }))
                .unwrap();
            let column = tree
                .new_with_children(
                    Style {
                        display: Display::Flex,
                        flex_direction: FlexDirection::Column,
                        size: Size { width: length(200.0), height: length(400.0) },
                        ..Default::default()
                    },
                    &[item, other],
                )
                .unwrap();
            (column, item)
        },
        [(200.0, 390.0), (200.0, 81.0), (200.0, 81.0), (200.0, 81.0), (200.0, 390.0)],
    );
}

/// A scroll container flexed from a zero basis in a 150px row, beside a sibling.
#[test]
fn a_row_item_min_width() {
    check(
        "flex row item, min-width",
        |tree, k| {
            let content = wrap(tree);
            let item = tree
                .new_with_children(
                    block(Style {
                        flex_grow: 1.0,
                        flex_shrink: 1.0,
                        flex_basis: length(0.0),
                        overflow: Point { x: Overflow::Hidden, y: Overflow::Hidden },
                        min_size: Size { width: k, height: auto() },
                        ..Default::default()
                    }),
                    &[content],
                )
                .unwrap();
            let other = tree
                .new_leaf(block(Style {
                    flex_grow: 1.0,
                    flex_shrink: 1.0,
                    flex_basis: length(0.0),
                    ..Default::default()
                }))
                .unwrap();
            let row = tree
                .new_with_children(
                    Style {
                        display: Display::Flex,
                        size: Size { width: length(150.0), height: auto() },
                        ..Default::default()
                    },
                    &[item, other],
                )
                .unwrap();
            (row, item)
        },
        [(75.0, 40.0), (100.0, 40.0), (200.0, 20.0), (150.0, 40.0), (150.0, 40.0)],
    );
}

/// An item grown from a zero basis in a 500px row.
#[test]
fn a_row_item_max_width() {
    check(
        "flex row item, max-width",
        |tree, k| {
            let content = wrap(tree);
            let item = tree
                .new_with_children(
                    block(Style {
                        flex_grow: 1.0,
                        flex_shrink: 1.0,
                        flex_basis: length(0.0),
                        max_size: Size { width: k, height: auto() },
                        ..Default::default()
                    }),
                    &[content],
                )
                .unwrap();
            let row = tree
                .new_with_children(
                    Style {
                        display: Display::Flex,
                        size: Size { width: length(500.0), height: auto() },
                        ..Default::default()
                    },
                    &[item],
                )
                .unwrap();
            (row, item)
        },
        [(500.0, 20.0), (100.0, 40.0), (200.0, 20.0), (200.0, 20.0), (500.0, 20.0)],
    );
}

/// A block in a block `cb_width` wide (300 tall), with `prop` set to the keyword.
fn block_in_block(tree: &mut TaffyTree<()>, cb_width: f32, item: Style) -> (NodeId, NodeId) {
    let content = wrap(tree);
    let item = tree.new_with_children(block(item), &[content]).unwrap();
    let cb = tree
        .new_with_children(
            block(Style { size: Size { width: length(cb_width), height: length(300.0) }, ..Default::default() }),
            &[item],
        )
        .unwrap();
    (cb, item)
}

#[test]
fn a_block_min_width() {
    check(
        "block in a 150px block, min-width",
        |tree, k| {
            block_in_block(tree, 150.0, Style { min_size: Size { width: k, height: auto() }, ..Default::default() })
        },
        [(150.0, 40.0), (150.0, 40.0), (200.0, 20.0), (150.0, 40.0), (150.0, 40.0)],
    );
    check(
        "block in a 50px block, min-width",
        |tree, k| {
            block_in_block(tree, 50.0, Style { min_size: Size { width: k, height: auto() }, ..Default::default() })
        },
        [(50.0, 40.0), (100.0, 40.0), (200.0, 20.0), (100.0, 40.0), (50.0, 40.0)],
    );
}

#[test]
fn a_block_max_width() {
    check(
        "block in an 800px block, max-width",
        |tree, k| {
            block_in_block(tree, 800.0, Style { max_size: Size { width: k, height: auto() }, ..Default::default() })
        },
        [(800.0, 20.0), (100.0, 40.0), (200.0, 20.0), (200.0, 20.0), (800.0, 20.0)],
    );
}

/// `height: 10px` (or `500px`) on a block of 40px content in a 150x300 block.
#[test]
fn a_block_min_and_max_height() {
    check(
        "height 10, min-height",
        |tree, k| {
            block_in_block(
                tree,
                150.0,
                Style {
                    size: Size { width: auto(), height: length(10.0) },
                    min_size: Size { width: auto(), height: k },
                    ..Default::default()
                },
            )
        },
        [(150.0, 10.0), (150.0, 40.0), (150.0, 40.0), (150.0, 40.0), (150.0, 300.0)],
    );
    check(
        "height 500, max-height",
        |tree, k| {
            block_in_block(
                tree,
                150.0,
                Style {
                    size: Size { width: auto(), height: length(500.0) },
                    max_size: Size { width: auto(), height: k },
                    ..Default::default()
                },
            )
        },
        [(150.0, 500.0), (150.0, 40.0), (150.0, 40.0), (150.0, 40.0), (150.0, 300.0)],
    );
}

#[test]
fn a_block_auto_height_min_height() {
    // Chrome 159: an `auto` height is the content's, which only a `stretch` floor moves
    check(
        "height auto, min-height",
        |tree, k| {
            block_in_block(tree, 150.0, Style { min_size: Size { width: auto(), height: k }, ..Default::default() })
        },
        [(150.0, 40.0), (150.0, 40.0), (150.0, 40.0), (150.0, 40.0), (150.0, 300.0)],
    );
}

#[cfg(feature = "float_layout")]
#[test]
fn a_float_min_and_max_width() {
    check(
        "float, min-width",
        |tree, k| {
            block_in_block(
                tree,
                150.0,
                Style { float: taffy::Float::Left, min_size: Size { width: k, height: auto() }, ..Default::default() },
            )
        },
        [(150.0, 40.0), (150.0, 40.0), (200.0, 20.0), (150.0, 40.0), (150.0, 40.0)],
    );
    check(
        "float, width 300, max-width",
        |tree, k| {
            block_in_block(
                tree,
                150.0,
                Style {
                    float: taffy::Float::Left,
                    size: Size { width: length(300.0), height: auto() },
                    max_size: Size { width: k, height: auto() },
                    ..Default::default()
                },
            )
        },
        [(300.0, 20.0), (100.0, 40.0), (200.0, 20.0), (150.0, 40.0), (150.0, 40.0)],
    );
}

/// A root block, laid out in an 800px viewport: nothing above it resolves its keywords, so
/// `compute_root_layout` does (rinch lays an atomic inline out as a root). Chrome 159, a block
/// in an 800px containing block.
#[test]
fn a_root_block_max_width() {
    check(
        "root block in 800, max-width",
        |tree, k| {
            let content = wrap(tree);
            let root = tree
                .new_with_children(
                    block(Style { max_size: Size { width: k, height: auto() }, ..Default::default() }),
                    &[content],
                )
                .unwrap();
            (root, root)
        },
        [(800.0, 20.0), (100.0, 40.0), (200.0, 20.0), (200.0, 20.0), (800.0, 20.0)],
    );
}

/// rinch #3820, the reported case: a 200px grid of four `1fr` rows, #a spanning two with
/// `min-height: min-content` over 150px of content, #b spanning the other two. Chrome 159:
/// #a is 150 tall (it overflows its 100px area), #b stays at y 100, 100 tall; the rows do not
/// grow (a `min-height: 150px` would grow them: #a 150, #b at 150, 50 tall).
#[test]
fn the_reported_grid() {
    let mut tree = TaffyTree::new();
    let content = tall(&mut tree, 150.0);
    let a = tree
        .new_with_children(
            block(Style {
                grid_row: Line { start: line(1), end: span(2) },
                min_size: Size { width: auto(), height: Dimension::min_content() },
                ..Default::default()
            }),
            &[content],
        )
        .unwrap();
    let b =
        tree.new_leaf(block(Style { grid_row: Line { start: line(3), end: span(2) }, ..Default::default() })).unwrap();
    let grid = tree
        .new_with_children(
            Style {
                display: Display::Grid,
                grid_template_rows: vec![fr(1.0), fr(1.0), fr(1.0), fr(1.0)],
                size: Size { width: length(200.0), height: length(200.0) },
                ..Default::default()
            },
            &[a, b],
        )
        .unwrap();
    tree.compute_layout(grid, Size { width: length(800.0), height: length(600.0) }).unwrap();
    let (a, b) = (tree.layout(a).unwrap(), tree.layout(b).unwrap());
    assert_eq!((a.location.y, a.size.height), (0.0, 150.0), "#a");
    assert_eq!((b.location.y, b.size.height), (100.0, 100.0), "#b");
}

/// An absolutely positioned box in a block and in a flex container: Chrome 159, a
/// shrink-to-fit box in a 150px containing block and a `left: 0; right: 0` one in 800px.
#[test]
fn an_absolute_box_min_and_max_width() {
    for display in [Display::Block, Display::Flex] {
        let abs = |tree: &mut TaffyTree<()>, cb_width: f32, item: Style| {
            let content = wrap(tree);
            let item =
                tree.new_with_children(block(Style { position: Position::Absolute, ..item }), &[content]).unwrap();
            let cb = tree
                .new_with_children(
                    Style {
                        display,
                        size: Size { width: length(cb_width), height: length(300.0) },
                        ..Default::default()
                    },
                    &[item],
                )
                .unwrap();
            (cb, item)
        };
        let min_w = [(150.0, 40.0), (150.0, 40.0), (200.0, 20.0), (150.0, 40.0), (150.0, 40.0)];
        let max_w = [(800.0, 20.0), (100.0, 40.0), (200.0, 20.0), (200.0, 20.0), (800.0, 20.0)];
        for (k, (min_want, max_want)) in KEYWORDS.iter().zip(min_w.into_iter().zip(max_w)) {
            let mut tree = TaffyTree::new();
            let style = Style { min_size: Size { width: keyword(k), height: auto() }, ..Default::default() };
            let (root, target) = abs(&mut tree, 150.0, style);
            assert_eq!(size_of(&mut tree, root, target), min_want, "{display:?}, absolute, min-width `{k}`");
            let mut tree = TaffyTree::new();
            let style = Style {
                inset: Rect { left: length(0.0), right: length(0.0), top: auto(), bottom: auto() },
                max_size: Size { width: keyword(k), height: auto() },
                ..Default::default()
            };
            let (root, target) = abs(&mut tree, 800.0, style);
            assert_eq!(size_of(&mut tree, root, target), max_want, "{display:?}, absolute, max-width `{k}`");
        }
    }
}

/// A shrink-to-fit absolute box in a 150px containing block, around a block child with the
/// `min-width`: in an intrinsic contribution `stretch` is `auto`, so a 50px child keeps the box
/// 50 wide, and `fit-content` is measured in the room the box is measured in (Chrome 159).
#[test]
fn a_min_width_inside_a_shrink_to_fit_box() {
    fn build(tree: &mut TaffyTree<()>, k: Dimension, content: NodeId) -> (NodeId, NodeId) {
        let child = tree
            .new_with_children(
                block(Style { min_size: Size { width: k, height: auto() }, ..Default::default() }),
                &[content],
            )
            .unwrap();
        let abs = tree
            .new_with_children(block(Style { position: Position::Absolute, ..Default::default() }), &[child])
            .unwrap();
        let cb = tree
            .new_with_children(
                block(Style { size: Size { width: length(150.0), height: length(300.0) }, ..Default::default() }),
                &[abs],
            )
            .unwrap();
        (cb, abs)
    }
    check(
        "a 50px child",
        |tree, k| {
            let content = tree
                .new_leaf(block(Style {
                    size: Size { width: length(50.0), height: length(10.0) },
                    ..Default::default()
                }))
                .unwrap();
            build(tree, k, content)
        },
        [(50.0, 10.0); 5],
    );
    check(
        "a wrapping child",
        |tree, k| {
            let content = wrap(tree);
            build(tree, k, content)
        },
        [(150.0, 40.0), (150.0, 40.0), (200.0, 20.0), (150.0, 40.0), (150.0, 40.0)],
    );
}

/// An absolutely positioned box's own `min-height`/`min-width: stretch` fills its containing
/// block less its insets, whatever lays its content out (Chrome 159, an 800x300 block).
#[test]
fn an_absolute_box_min_stretch_less_its_insets() {
    check(
        "block, top 10, min-height",
        |tree, k| {
            let content = tall(tree, 20.0);
            let abs = tree
                .new_with_children(
                    block(Style {
                        position: Position::Absolute,
                        inset: Rect { left: auto(), right: auto(), top: length(10.0), bottom: auto() },
                        min_size: Size { width: auto(), height: k },
                        ..Default::default()
                    }),
                    &[content],
                )
                .unwrap();
            let cb = tree
                .new_with_children(
                    block(Style { size: Size { width: length(800.0), height: length(300.0) }, ..Default::default() }),
                    &[abs],
                )
                .unwrap();
            (cb, abs)
        },
        [(0.0, 20.0), (0.0, 20.0), (0.0, 20.0), (0.0, 20.0), (0.0, 290.0)],
    );
    check(
        "grid, left 5, top 10, min-width and min-height",
        |tree, k| {
            let content = tree
                .new_leaf(block(Style {
                    size: Size { width: length(30.0), height: length(20.0) },
                    ..Default::default()
                }))
                .unwrap();
            let abs = tree
                .new_with_children(
                    Style {
                        display: Display::Grid,
                        position: Position::Absolute,
                        inset: Rect { left: length(5.0), right: auto(), top: length(10.0), bottom: auto() },
                        min_size: Size { width: k, height: k },
                        ..Default::default()
                    },
                    &[content],
                )
                .unwrap();
            let cb = tree
                .new_with_children(
                    block(Style { size: Size { width: length(800.0), height: length(300.0) }, ..Default::default() }),
                    &[abs],
                )
                .unwrap();
            (cb, abs)
        },
        [(30.0, 20.0), (30.0, 20.0), (30.0, 20.0), (30.0, 20.0), (795.0, 290.0)],
    );
}
