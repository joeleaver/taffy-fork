//! An absolutely positioned child's `stretch` min size in a grid (rinch #3844), and the room an
//! absolutely positioned flex child's `stretch` and `fit-content` sizes fill under `safe`
//! alignment (rinch #3845).
//!
//! Every number is Chrome 159's, measured on the same shapes (`body { margin: 0 }`, the
//! container `position: relative`, so the outermost box is at the origin).
#![cfg(all(feature = "block_layout", feature = "flexbox", feature = "grid"))]

use taffy::prelude::*;
use taffy::BoxSizing;

/// Lay `root` out in an 800x600 viewport and answer `target`'s border box, as x, y, width,
/// height from `root`'s border box.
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

fn px(v: f32) -> LengthPercentage {
    length(v)
}

// ---- rinch #3844: a grid's absolutely positioned child with a `stretch` min size ----

/// A 200x300 `display` container holding an absolutely positioned `top: 0; left: 0` flex box
/// 50px wide (row) or 50px tall (column) whose `min_size` is `stretch` in its main axis, with
/// one 20px box aligned to its main end. Answers the flex box's and the 20px box's rects.
fn stretched_min_abspos(
    display: Display,
    direction: FlexDirection,
    rows: Vec<GridTemplateComponent<String>>,
    row: Option<i16>,
) -> [(f32, f32, f32, f32); 2] {
    let mut tree = TaffyTree::new();
    let column = direction == FlexDirection::Column;
    let content = tree
        .new_leaf(Style {
            size: if column {
                Size { width: auto(), height: length(20.0) }
            } else {
                Size { width: length(20.0), height: auto() }
            },
            flex_shrink: 0.0,
            ..Default::default()
        })
        .unwrap();
    let child = tree
        .new_with_children(
            Style {
                display: Display::Flex,
                flex_direction: direction,
                justify_content: Some(JustifyContent::FLEX_END),
                position: Position::Absolute,
                inset: Rect { left: length(0.0), right: auto(), top: length(0.0), bottom: auto() },
                size: if column {
                    Size { width: length(50.0), height: auto() }
                } else {
                    Size { width: auto(), height: length(50.0) }
                },
                min_size: if column {
                    Size { width: auto(), height: Dimension::stretch() }
                } else {
                    Size { width: Dimension::stretch(), height: auto() }
                },
                grid_row: match row {
                    Some(n) => Line { start: line(n), end: auto() },
                    None => Line::default(),
                },
                ..Default::default()
            },
            &[content],
        )
        .unwrap();
    let root = tree
        .new_with_children(
            Style {
                display,
                box_sizing: BoxSizing::ContentBox,
                size: Size { width: length(200.0), height: length(300.0) },
                grid_template_rows: rows,
                ..Default::default()
            },
            &[child],
        )
        .unwrap();
    [rect_of(&mut tree, root, child), rect_of(&mut tree, root, content)]
}

/// Chrome 159: the box is 300 tall, and its content is laid out in all 300 of them, so a
/// `justify-content: flex-end` column puts its 20px box at 280, in a grid as in a block or a flex
/// container. A grid laid the box out at its 20px content height and clamped it to 300 after,
/// so the 20px box sat at 0.
#[test]
fn a_grid_abspos_child_lays_its_content_out_at_its_stretch_min_height() {
    for display in [Display::Grid, Display::Flex, Display::Block] {
        let [child, content] = stretched_min_abspos(display, FlexDirection::Column, vec![], None);
        assert_eq!(child, (0.0, 0.0, 50.0, 300.0), "{display:?}: the box");
        assert_eq!(content, (0.0, 280.0, 50.0, 20.0), "{display:?}: its content");
    }
}

/// The same in the inline axis: `min-width: stretch` is 200, its 20px box at 180 (Chrome 159).
#[test]
fn a_grid_abspos_child_lays_its_content_out_at_its_stretch_min_width() {
    let [child, content] = stretched_min_abspos(Display::Grid, FlexDirection::Row, vec![], None);
    assert_eq!(child, (0.0, 0.0, 200.0, 50.0), "the box");
    assert_eq!(content, (180.0, 0.0, 20.0, 50.0), "its content");
}

/// In a grid area (the second of rows `100px 200px`) the stretch is the area's: the box is at
/// 100 and 200 tall, its 20px box at 280 (Chrome 159).
#[test]
fn a_grid_abspos_childs_stretch_min_height_is_its_grid_areas() {
    let rows = vec![length(100.0), length(200.0)];
    let [child, content] = stretched_min_abspos(Display::Grid, FlexDirection::Column, rows, Some(2));
    assert_eq!(child, (0.0, 100.0, 50.0, 200.0), "the box");
    assert_eq!(content, (0.0, 280.0, 50.0, 20.0), "its content");
}

// ---- rinch #3845: the room under `safe` alignment ----

/// A flex column 100x50 with 60px of right padding (its content box 0..100 in a padding box
/// 0..160), holding an absolutely positioned 20px-tall child with both horizontal insets `auto`,
/// `align_self` and `sizes` (width, min width), whose content is two 110x10 boxes in a wrapping
/// row (min-content 110, max-content 220). Answers the child's rect.
fn aligned_child(align_self: AlignSelf, sizes: (Dimension, Dimension)) -> (f32, f32, f32, f32) {
    let mut tree = TaffyTree::new();
    let boxes: Vec<_> = (0..2)
        .map(|_| {
            let size = Size { width: length(110.0), height: length(10.0) };
            tree.new_leaf(Style { size, flex_shrink: 0.0, ..Default::default() }).unwrap()
        })
        .collect();
    let content = tree
        .new_with_children(Style { display: Display::Flex, flex_wrap: FlexWrap::Wrap, ..Default::default() }, &boxes)
        .unwrap();
    let child = tree
        .new_with_children(
            Style {
                position: Position::Absolute,
                align_self: Some(align_self),
                size: Size { width: sizes.0, height: length(20.0) },
                min_size: Size { width: sizes.1, height: auto() },
                ..Default::default()
            },
            &[content],
        )
        .unwrap();
    let root = tree
        .new_with_children(
            Style {
                display: Display::Flex,
                flex_direction: FlexDirection::Column,
                box_sizing: BoxSizing::ContentBox,
                size: Size { width: length(100.0), height: length(50.0) },
                padding: Rect { left: px(0.0), right: px(60.0), top: px(0.0), bottom: px(0.0) },
                ..Default::default()
            },
            &[child],
        )
        .unwrap();
    rect_of(&mut tree, root, child)
}

/// Chrome 159 sizes a `safe` aligned child in the room its keyword gives without the `safe`, and
/// only then, placing it, starts a box that overflows at the start edge: under `safe center` a
/// `fit-content` child is 110 (its min-content, over the centred room of 100) at 0, not the 160
/// a start-aligned one fills. `safe end` is the same, its room from the content box's end
/// back to the padding box's start.
#[test]
fn a_safe_aligned_abspos_flex_child_is_sized_in_its_keywords_room() {
    let fit = (Dimension::fit_content(), auto());
    let min_stretch = (length(120.0), Dimension::stretch());
    let stretch = (Dimension::stretch(), auto());
    let cases = [
        (AlignSelf::START, fit, (0.0, 160.0)),
        (AlignSelf::START, min_stretch, (0.0, 160.0)),
        (AlignSelf::START, stretch, (0.0, 160.0)),
        (AlignSelf::SAFE_CENTER, fit, (0.0, 110.0)),
        (AlignSelf::SAFE_CENTER, min_stretch, (0.0, 120.0)),
        (AlignSelf::SAFE_CENTER, stretch, (0.0, 100.0)),
        (AlignSelf::CENTER, fit, (-5.0, 110.0)),
        (AlignSelf::CENTER, min_stretch, (-10.0, 120.0)),
        (AlignSelf::CENTER, stretch, (0.0, 100.0)),
        (AlignSelf::SAFE_END, fit, (0.0, 110.0)),
        (AlignSelf::SAFE_END, min_stretch, (0.0, 120.0)),
        (AlignSelf::SAFE_END, stretch, (0.0, 100.0)),
        (AlignSelf::END, fit, (-10.0, 110.0)),
        (AlignSelf::END, min_stretch, (-20.0, 120.0)),
        (AlignSelf::END, stretch, (0.0, 100.0)),
    ];
    for (align_self, sizes, (x, width)) in cases {
        let (got_x, _, got_width, _) = aligned_child(align_self, sizes);
        assert_eq!((got_x, got_width), (x, width), "align-self {align_self:?}, sizes {sizes:?}");
    }
}
