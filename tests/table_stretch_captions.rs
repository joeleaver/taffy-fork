//! A table's `stretch` height, min height and max height are its wrapper's,
//! captions included; a length or percentage one is its table box's
//! (rinch #3857). The numbers are Chrome 159's for a table with a 20px caption
//! on top, a 15px one at the bottom and one 30px row, `border-spacing: 0`, in a
//! 200x300 parent (`align-items: start` where it is a flex container), as
//! the table's outer height and its row's.
//!
//! The room a `stretch` fills is 300 in every parent. Before #3857 a `stretch`
//! height was given to the table box, so the table came out 335, its captions
//! on top, and in a block container it was not resolved at all (65).
#![cfg(all(feature = "block_layout", feature = "grid", feature = "flexbox"))]

use taffy::prelude::*;
use taffy::{TableRow, TableRows};

const BODY: TableRow = TableRow { caption: false, section: 0, body: true };
const CAPTION: TableRow = TableRow { caption: true, section: 0, body: false };

/// A cell at row line `row`, stretched in its row, holding a 40px-wide box `h` tall.
fn cell(tree: &mut TaffyTree<()>, row: i16, h: f32) -> NodeId {
    let content =
        tree.new_leaf(Style { size: Size { width: length(40.0), height: length(h) }, ..Default::default() }).unwrap();
    tree.new_with_children(
        Style {
            display: Display::Block,
            grid_row: Line { start: line(row), end: span(1) },
            grid_column: Line { start: line(1), end: span(1) },
            ..Default::default()
        },
        &[content],
    )
    .unwrap()
}

/// How the table is placed in its parent.
#[derive(Clone, Copy, Debug)]
enum Place {
    /// In flow
    Flow,
    /// `position: absolute; top: 0; left: 0`
    Abs,
    /// `position: absolute` with its insets `auto`: the static position
    Static,
}

/// The table's outer height and its row's, in a 200x300 `display` parent.
fn lay_out(display: Display, place: Place, sizes: (Dimension, Dimension, Dimension)) -> (f32, f32) {
    let mut tree: TaffyTree<()> = TaffyTree::new();
    let caption = cell(&mut tree, 1, 20.0);
    let row = cell(&mut tree, 2, 30.0);
    let bottom = cell(&mut tree, 3, 15.0);
    let (height, min_height, max_height) = sizes;
    let (position, inset) = match place {
        Place::Flow => (Position::Relative, Rect::auto()),
        Place::Abs => (Position::Absolute, Rect { left: length(0.0), top: length(0.0), right: auto(), bottom: auto() }),
        Place::Static => (Position::Absolute, Rect::auto()),
    };
    let table = tree
        .new_with_children(
            Style {
                display: Display::Grid,
                item_is_table: true,
                proportional_column_sizing: true,
                position,
                inset,
                size: Size { width: auto(), height },
                min_size: Size { width: auto(), height: min_height },
                max_size: Size { width: auto(), height: max_height },
                grid_template_columns: vec![GridTemplateComponent::Single(auto())],
                table_rows: Some(TableRows { rows: vec![CAPTION, BODY, CAPTION], sized: true }),
                ..Default::default()
            },
            &[caption, row, bottom],
        )
        .unwrap();
    let parent = tree
        .new_with_children(
            Style {
                display,
                position: Position::Relative,
                align_items: Some(AlignItems::START),
                size: Size { width: length(200.0), height: length(300.0) },
                ..Default::default()
            },
            &[table],
        )
        .unwrap();
    tree.compute_layout(parent, Size::MAX_CONTENT).unwrap();
    (tree.unrounded_layout(table).size.height, tree.unrounded_layout(row).size.height)
}

/// Every parent, at each of `places`, gives the table (and its row) `expected`.
fn check(name: &str, places: &[Place], sizes: (Dimension, Dimension, Dimension), expected: (f32, f32)) {
    let mut wrong = Vec::new();
    for display in [Display::Grid, Display::Block, Display::Flex] {
        for &place in places {
            let got = lay_out(display, place, sizes);
            if (got.0 - expected.0).abs() > 0.01 || (got.1 - expected.1).abs() > 0.01 {
                wrong.push(format!("{display:?} {place:?}: {got:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{name}: Chrome {expected:?}, taffy {wrong:?}");
}

const ALL: &[Place] = &[Place::Flow, Place::Abs, Place::Static];
const PLACED: &[Place] = &[Place::Flow, Place::Abs];

#[test]
fn a_stretch_height_is_the_wrappers() {
    // `height: stretch`: the wrapper fills the 300, the row 265 (was 335 and 300).
    check("height: stretch", ALL, (Dimension::stretch(), auto(), auto()), (300.0, 265.0));
    // `min-height: stretch`
    check("min-height: stretch", ALL, (auto(), Dimension::stretch(), auto()), (300.0, 265.0));
    // `min-height: stretch; height: 100px`: the min wins, as the wrapper's
    check("min-height: stretch; height: 100px", ALL, (length(100.0), Dimension::stretch(), auto()), (300.0, 265.0));
    // `height: 100px; max-height: stretch`: the max is out of reach
    check("height: 100px; max-height: stretch", PLACED, (length(100.0), auto(), Dimension::stretch()), (135.0, 100.0));
    // `min-height: 200px; max-height: stretch`
    check(
        "min-height: 200px; max-height: stretch",
        PLACED,
        (auto(), length(200.0), Dimension::stretch()),
        (235.0, 200.0),
    );
}

#[test]
fn a_stretch_max_height_caps_the_wrapper() {
    // `height: 400px; max-height: stretch`: 300 with the captions (was 335)
    let sizes = (length(400.0), auto(), Dimension::stretch());
    check("height: 400px; max-height: stretch", &[Place::Abs, Place::Static], sizes, (300.0, 265.0));
    for display in [Display::Block, Display::Flex] {
        assert_eq!(lay_out(display, Place::Flow, sizes), (300.0, 265.0), "{display:?}");
    }
    // A grid area grows to the table first, 435, and the max is that area
    assert_eq!(lay_out(Display::Grid, Place::Flow, sizes), (435.0, 400.0));
}

#[test]
fn a_length_limit_is_the_table_boxs() {
    // `height: stretch; max-height: 200px`: the box 200, the captions on top
    check("height: stretch; max-height: 200px", ALL, (Dimension::stretch(), auto(), length(200.0)), (235.0, 200.0));
    // `height: stretch; min-height: 290px`: the box 290 (the wrapper 325, past the room)
    check("height: stretch; min-height: 290px", PLACED, (Dimension::stretch(), length(290.0), auto()), (325.0, 290.0));
    // `min-height: 100%`: the box 300
    check("min-height: 100%", PLACED, (auto(), percent(1.0), auto()), (335.0, 300.0));
}
