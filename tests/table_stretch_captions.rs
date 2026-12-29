//! A table's `stretch` height, min height and max height are its wrapper's,
//! captions included; a length or percentage one is its table box's
//! (rinch #3857). The numbers are Chrome 159's for a table with a 20px caption
//! on top, a 15px one at the bottom and one 30px row, `border-spacing: 0`, in a
//! 200x300 parent (`align-items: start` where it is a flex container), as
//! the table's outer height and its row's. A column flex container applies a
//! length max height to the wrapper, as Chrome does (rinch #2596).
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

/// The parent the table is in
#[derive(Clone, Copy, Debug, PartialEq)]
enum Parent {
    /// `display: grid`
    Grid,
    /// `display: block`
    Block,
    /// `display: flex`
    Row,
    /// `display: flex; flex-direction: column`
    Column,
}

/// The table's outer height and its row's, in a 200x300 `parent`.
fn lay_out(parent: Parent, place: Place, sizes: (Dimension, Dimension, Dimension)) -> (f32, f32) {
    lay_out_with(parent, place, sizes, true)
}

/// [`lay_out`], with the two captions or with none.
fn lay_out_with(parent: Parent, place: Place, sizes: (Dimension, Dimension, Dimension), captions: bool) -> (f32, f32) {
    let mut tree: TaffyTree<()> = TaffyTree::new();
    let row = cell(&mut tree, if captions { 2 } else { 1 }, 30.0);
    let (children, rows) = if captions {
        let caption = cell(&mut tree, 1, 20.0);
        let bottom = cell(&mut tree, 3, 15.0);
        (vec![caption, row, bottom], vec![CAPTION, BODY, CAPTION])
    } else {
        (vec![row], vec![BODY])
    };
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
                table_rows: Some(TableRows { rows, sized: true, ..Default::default() }),
                ..Default::default()
            },
            &children,
        )
        .unwrap();
    let parent = tree
        .new_with_children(
            Style {
                display: match parent {
                    Parent::Grid => Display::Grid,
                    Parent::Block => Display::Block,
                    Parent::Row | Parent::Column => Display::Flex,
                },
                flex_direction: if parent == Parent::Column { FlexDirection::Column } else { FlexDirection::Row },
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

/// Every parent but a column, at each of `places`, gives the table (and its row) `expected`.
fn check(name: &str, places: &[Place], sizes: (Dimension, Dimension, Dimension), expected: (f32, f32)) {
    check_in(name, &[Parent::Grid, Parent::Block, Parent::Row], places, sizes, expected);
}

/// Each of `parents`, at each of `places`, gives the table (and its row) `expected`.
fn check_in(
    name: &str,
    parents: &[Parent],
    places: &[Place],
    sizes: (Dimension, Dimension, Dimension),
    expected: (f32, f32),
) {
    let mut wrong = Vec::new();
    for &parent in parents {
        for &place in places {
            let got = lay_out(parent, place, sizes);
            if (got.0 - expected.0).abs() > 0.01 || (got.1 - expected.1).abs() > 0.01 {
                wrong.push(format!("{parent:?} {place:?}: {got:?}"));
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
    for parent in [Parent::Block, Parent::Row, Parent::Column] {
        assert_eq!(lay_out(parent, Place::Flow, sizes), (300.0, 265.0), "{parent:?}");
    }
    // A grid area grows to the table first, 435, and the max is that area
    assert_eq!(lay_out(Parent::Grid, Place::Flow, sizes), (435.0, 400.0));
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

#[test]
fn a_column_hands_a_stretch_to_the_wrapper() {
    let column = &[Parent::Column];
    let stretch = Dimension::stretch();
    check_in("height: stretch", column, ALL, (stretch, auto(), auto()), (300.0, 265.0));
    check_in("min-height: stretch", column, ALL, (auto(), stretch, auto()), (300.0, 265.0));
    check_in("min-height: stretch; height: 100px", column, ALL, (length(100.0), stretch, auto()), (300.0, 265.0));
    check_in("height: 100px; max-height: stretch", column, PLACED, (length(100.0), auto(), stretch), (135.0, 100.0));
    // In flow its length max height holds the wrapper, 200 (Chrome 159), the box elsewhere
    assert_eq!(lay_out(Parent::Column, Place::Flow, (stretch, auto(), length(200.0))), (200.0, 165.0));
    check_in(
        "height: stretch; max-height: 200px",
        column,
        &[Place::Abs],
        (stretch, auto(), length(200.0)),
        (235.0, 200.0),
    );
}

#[test]
fn without_captions_and_from_content() {
    let parents = [Parent::Grid, Parent::Block, Parent::Row, Parent::Column];
    for parent in parents {
        for place in ALL.iter().copied() {
            // No captions: the table box is the wrapper (a block ignored the stretch, 30)
            let got = lay_out_with(parent, place, (Dimension::stretch(), auto(), auto()), false);
            assert_eq!(got, (300.0, 300.0), "{parent:?} {place:?}");
            // `height: fit-content` is the content's
            assert_eq!(
                lay_out(parent, place, (Dimension::fit_content(), auto(), auto())),
                (65.0, 30.0),
                "{parent:?} {place:?}"
            );
        }
    }
}
