//! The edges of the min and max sizing keywords left by rinch #1275 (rinch #3824): a block
//! child's `stretch` against margins that collapse through its parent, an absolutely positioned
//! box's `stretch` and `fit-content` room with both insets `auto`, and a definite preferred size
//! clamped by `max-height` in a grid item's minimum contribution.
//!
//! Every number is Chrome 159's, measured on the same shapes (`body { margin: 0 }`, so the
//! outermost box is at the origin). `wrap()` is a wrapping flex row of two 100x20 boxes: its
//! min-content width is 100 and its max-content width 200 (20 tall).
#![cfg(all(feature = "block_layout", feature = "flexbox", feature = "grid"))]

use taffy::prelude::*;
use taffy::BoxSizing;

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

fn block(style: Style) -> Style {
    Style { display: Display::Block, box_sizing: BoxSizing::ContentBox, ..style }
}

fn px(v: f32) -> LengthPercentage {
    length(v)
}

/// Lay `root` out in an 800x600 viewport and answer `target`'s border box, as x, y, width,
/// height from `root`'s border box (every box between them is at its parent's origin, or its
/// offset is added).
fn rect_of(tree: &mut TaffyTree<()>, root: NodeId, target: NodeId) -> (f32, f32, f32, f32) {
    tree.compute_layout(root, Size { width: length(800.0), height: length(600.0) }).unwrap();
    let (mut x, mut y) = (0.0, 0.0);
    let mut node = target;
    while node != root {
        let l = tree.layout(node).unwrap();
        (x, y) = (x + l.location.x, y + l.location.y);
        node = tree.parent(node).unwrap();
    }
    let l = tree.layout(target).unwrap();
    (x, y, l.size.width, l.size.height)
}

// ---- a block child's `stretch` and the margins that collapse through its parent ----

/// A child with `margin: 10px 0` and `sizes` in a parent with `parent` styles and a 300px
/// content height, the parent in an outer block (the root establishes a formatting context, and
/// the parent must not). Answers the child's height.
fn stretched_child_height(parent: Style, sizes: (Dimension, Dimension, Dimension)) -> f32 {
    let mut tree = TaffyTree::new();
    let content = wrap(&mut tree);
    let child = tree
        .new_with_children(
            block(Style {
                margin: Rect { left: zero(), right: zero(), top: length(10.0), bottom: length(10.0) },
                size: Size { width: auto(), height: sizes.0 },
                min_size: Size { width: auto(), height: sizes.1 },
                max_size: Size { width: auto(), height: sizes.2 },
                ..Default::default()
            }),
            &[content],
        )
        .unwrap();
    let parent = tree
        .new_with_children(block(Style { size: Size { width: auto(), height: length(300.0) }, ..parent }), &[child]);
    let parent = parent.unwrap();
    let root = tree.new_with_children(block(Style::default()), &[parent]).unwrap();
    rect_of(&mut tree, root, child).3
}

fn min_stretch() -> (Dimension, Dimension, Dimension) {
    (auto(), Dimension::stretch(), auto())
}

/// Chrome 159: a child margin is not taken out of the stretch-fit height at an edge where it
/// collapses through the parent (the parent has no padding or border there and does not
/// establish a formatting context), whatever the parent's own height. It was always taken out,
/// so the child was 280.
#[test]
fn a_block_child_min_height_stretch_keeps_the_margins_that_collapse_through_its_parent() {
    assert_eq!(stretched_child_height(Style::default(), min_stretch()), 300.0, "both margins collapse through");
    assert_eq!(stretched_child_height(Style::default(), (Dimension::stretch(), auto(), auto())), 300.0, "height");
    assert_eq!(
        stretched_child_height(Style::default(), (length(500.0), auto(), Dimension::stretch())),
        300.0,
        "max-height under a taller height"
    );
    let padding_top =
        Style { padding: Rect { left: px(0.0), right: px(0.0), top: px(1.0), bottom: px(0.0) }, ..Default::default() };
    assert_eq!(stretched_child_height(padding_top, min_stretch()), 290.0, "padding stops the top one");
    let padding_bottom =
        Style { padding: Rect { left: px(0.0), right: px(0.0), top: px(0.0), bottom: px(1.0) }, ..Default::default() };
    assert_eq!(stretched_child_height(padding_bottom, min_stretch()), 290.0, "padding stops the bottom one");
    let border_top =
        Style { border: Rect { left: px(0.0), right: px(0.0), top: px(1.0), bottom: px(0.0) }, ..Default::default() };
    assert_eq!(stretched_child_height(border_top, min_stretch()), 290.0, "a border stops the top one");
}

/// Where neither margin collapses through, both come out (Chrome 159: 280), as they did.
#[test]
fn a_block_child_min_height_stretch_loses_the_margins_its_parent_contains() {
    let border =
        Style { border: Rect { left: px(0.0), right: px(0.0), top: px(1.0), bottom: px(1.0) }, ..Default::default() };
    assert_eq!(stretched_child_height(border.clone(), min_stretch()), 280.0, "borders");
    assert_eq!(stretched_child_height(border, (length(500.0), auto(), Dimension::stretch())), 280.0, "max, borders");
    let flow_root = Style {
        display: Display::Block,
        overflow: taffy::Point { x: taffy::Overflow::Hidden, y: taffy::Overflow::Hidden },
        ..Default::default()
    };
    assert_eq!(stretched_child_height(flow_root, min_stretch()), 280.0, "a formatting-context root");
}

// ---- an absolutely positioned box's room with both insets `auto` ----

/// An absolutely positioned box holding `wrap()` with `style`, in a relatively positioned
/// container 400x300 with `padding: 10px 20px` (a 440x320 padding box) and `container` styles,
/// after a block 50px tall when `after_block`. Answers the box's border box.
fn absolute_in(container: Style, after_block: bool, style: Style) -> (f32, f32, f32, f32) {
    let mut tree = TaffyTree::new();
    let content = wrap(&mut tree);
    let target = tree.new_with_children(block(Style { position: Position::Absolute, ..style }), &[content]).unwrap();
    let mut children = Vec::new();
    if after_block {
        children.push(
            tree.new_leaf(block(Style { size: Size { width: auto(), height: length(50.0) }, ..Default::default() }))
                .unwrap(),
        );
    }
    children.push(target);
    let container = tree
        .new_with_children(
            Style {
                box_sizing: BoxSizing::ContentBox,
                size: Size { width: length(400.0), height: length(300.0) },
                padding: Rect { left: px(20.0), right: px(20.0), top: px(10.0), bottom: px(10.0) },
                ..container
            },
            &children,
        )
        .unwrap();
    rect_of(&mut tree, container, target)
}

fn stretch_size() -> Style {
    Style { size: Size { width: Dimension::stretch(), height: Dimension::stretch() }, ..Default::default() }
}

fn min_stretch_size() -> Style {
    Style { min_size: Size { width: Dimension::stretch(), height: Dimension::stretch() }, ..Default::default() }
}

fn max_stretch_size() -> Style {
    Style {
        size: Size { width: length(1000.0), height: length(1000.0) },
        max_size: Size { width: Dimension::stretch(), height: Dimension::stretch() },
        ..Default::default()
    }
}

/// In a block container the box fills from its static position to the containing block's end
/// edges (Chrome 159: 420x260 at 20,60 after a 50px block); with `direction: rtl` from the
/// containing block's left edge to its static position. It filled the whole padding box.
#[test]
fn an_absolute_box_in_a_block_stretches_from_its_static_position() {
    let block_container = || Style { display: Display::Block, ..Default::default() };
    for (label, style) in [("size", stretch_size()), ("min", min_stretch_size()), ("max", max_stretch_size())] {
        assert_eq!(absolute_in(block_container(), true, style), (20.0, 60.0, 420.0, 260.0), "{label}");
    }
    let rtl = Style { direction: taffy::Direction::Rtl, ..block_container() };
    assert_eq!(absolute_in(rtl, true, stretch_size()), (0.0, 60.0, 420.0, 260.0), "rtl");
    let fit = Style { min_size: Size { width: Dimension::fit_content(), height: auto() }, ..Default::default() };
    assert_eq!(absolute_in(block_container(), true, fit), (20.0, 60.0, 200.0, 20.0), "fit-content");
}

/// In a flex container the box fills from the edge its alignment puts it at to the containing
/// block's far edge, or the widest span centred where it is centred (Chrome 159).
#[test]
fn an_absolute_box_in_a_flex_container_stretches_from_its_alignment_edge() {
    let flex = |justify, align| Style {
        display: Display::Flex,
        justify_content: Some(justify),
        align_items: Some(align),
        ..Default::default()
    };
    for (label, style) in [("size", stretch_size()), ("min", min_stretch_size()), ("max", max_stretch_size())] {
        let start = flex(JustifyContent::FLEX_START, AlignItems::FLEX_START);
        assert_eq!(absolute_in(start, false, style.clone()), (20.0, 10.0, 420.0, 310.0), "start, {label}");
        let end = flex(JustifyContent::FLEX_END, AlignItems::FLEX_END);
        assert_eq!(absolute_in(end, false, style.clone()), (0.0, 0.0, 420.0, 310.0), "end, {label}");
        let center = flex(JustifyContent::CENTER, AlignItems::CENTER);
        assert_eq!(absolute_in(center, false, style), (0.0, 0.0, 440.0, 320.0), "center, {label}");
    }
    let column =
        Style { flex_direction: FlexDirection::Column, ..flex(JustifyContent::FLEX_END, AlignItems::FLEX_START) };
    assert_eq!(absolute_in(column, false, stretch_size()), (20.0, 0.0, 420.0, 310.0), "column, flex-end");
    let row_reverse =
        Style { flex_direction: FlexDirection::RowReverse, ..flex(JustifyContent::FLEX_START, AlignItems::FLEX_START) };
    assert_eq!(absolute_in(row_reverse, false, stretch_size()), (0.0, 10.0, 420.0, 310.0), "row-reverse");
    // A set inset is the box's, and the other axis is still the static position's
    let top =
        Style { inset: Rect { left: auto(), right: auto(), top: length(30.0), bottom: auto() }, ..stretch_size() };
    assert_eq!(
        absolute_in(flex(JustifyContent::FLEX_START, AlignItems::FLEX_START), false, top),
        (20.0, 30.0, 420.0, 290.0),
        "top"
    );
    let fit = Style { min_size: Size { width: Dimension::fit_content(), height: auto() }, ..Default::default() };
    let center = flex(JustifyContent::CENTER, AlignItems::CENTER);
    assert_eq!(absolute_in(center, false, fit), (120.0, 150.0, 200.0, 20.0), "fit-content, centred");
}

/// Centred off the containing block's centre, the span is the widest that stays inside it
/// (Chrome 159: `padding-left: 100px; width: 320px`, `max-width: stretch` under `width:
/// 1000px` is 360 at 80).
#[test]
fn an_absolute_box_centred_off_centre_stretches_symmetrically() {
    let flex = Style {
        display: Display::Flex,
        justify_content: Some(JustifyContent::CENTER),
        align_items: Some(AlignItems::CENTER),
        size: Size { width: length(320.0), height: length(300.0) },
        padding: Rect { left: px(100.0), right: px(20.0), top: px(10.0), bottom: px(10.0) },
        box_sizing: BoxSizing::ContentBox,
        ..Default::default()
    };
    let mut tree = TaffyTree::new();
    let content = wrap(&mut tree);
    let target = tree
        .new_with_children(block(Style { position: Position::Absolute, ..max_stretch_size() }), &[content])
        .unwrap();
    let container = tree.new_with_children(flex, &[target]).unwrap();
    assert_eq!(rect_of(&mut tree, container, target), (80.0, 0.0, 360.0, 320.0));
}

/// A grid's static-position rectangle is its padding box (Chrome 159: 440x320), as it was.
#[test]
fn an_absolute_box_in_a_grid_stretches_over_the_padding_box() {
    let grid = || Style { display: Display::Grid, ..Default::default() };
    assert_eq!(absolute_in(grid(), false, stretch_size()), (0.0, 0.0, 440.0, 320.0), "size");
    assert_eq!(absolute_in(grid(), false, min_stretch_size()), (0.0, 0.0, 440.0, 320.0), "min");
}

// ---- a grid item's definite size clamped by its max size ----

/// A grid item's minimum contribution from a definite preferred size is that size clamped by
/// its min and max sizes (css-grid-1 §6.6, Chrome 159): `height: 100px; max-height: 40px` makes
/// an `auto` row 40, not 100.
#[test]
fn a_grid_items_definite_size_is_clamped_in_its_minimum_contribution() {
    let mut tree = TaffyTree::new();
    let item = tree
        .new_leaf(Style {
            size: Size { width: auto(), height: length(100.0) },
            max_size: Size { width: auto(), height: length(40.0) },
            ..Default::default()
        })
        .unwrap();
    let grid = tree
        .new_with_children(
            Style { display: Display::Grid, grid_template_rows: vec![auto()], ..Default::default() },
            &[item],
        )
        .unwrap();
    let root = tree.new_with_children(block(Style::default()), &[grid]).unwrap();
    assert_eq!(rect_of(&mut tree, root, grid).3, 40.0, "the grid");
    assert_eq!(rect_of(&mut tree, root, item).3, 40.0, "the item");

    // And in the inline axis, in a grid sized to its content
    let mut tree = TaffyTree::new();
    let item = tree
        .new_leaf(Style {
            size: Size { width: length(100.0), height: length(10.0) },
            max_size: Size { width: length(40.0), height: auto() },
            ..Default::default()
        })
        .unwrap();
    let grid = tree.new_with_children(Style { display: Display::Grid, ..Default::default() }, &[item]).unwrap();
    let row = tree
        .new_with_children(
            Style { display: Display::Flex, align_items: Some(AlignItems::FLEX_START), ..Default::default() },
            &[grid],
        )
        .unwrap();
    assert_eq!(rect_of(&mut tree, row, grid).2, 40.0, "a shrink-to-fit grid");
}
