//! Whose a table's height is, by who applies it: its own `height`, min and max height hold its table
//! box, its captions outside, but for a `stretch` one and for all of them in a column flex container,
//! which hold its wrapper, captions included (rinch #3857, #3869). And what a relayout in a parent of
//! another height does with them: the same as a fresh layout. The numbers are Chrome 159's, for a
//! table with a 20px caption on top, a 15px one at the bottom and one 30px row, `border-spacing: 0`.
#![cfg(all(feature = "block_layout", feature = "grid", feature = "flexbox", feature = "float_layout"))]

use taffy::prelude::*;
use taffy::{Float, TableRow, TableRows, WrapperHeights};

const BODY: TableRow = TableRow { caption: false, section: 0, body: true };
const CAPTION: TableRow = TableRow { caption: true, section: 0, body: false };

/// What a case says of a style
type Restyle = fn(&mut Style);

/// A box `h` tall and 40px wide at row line `row`, stretched in its row.
fn cell(tree: &mut TaffyTree<()>, row: i16, h: f32) -> NodeId {
    let content =
        tree.new_leaf(Style { size: Size { width: length(40.0), height: length(h) }, ..Default::default() }).unwrap();
    let style = Style {
        display: Display::Block,
        grid_row: Line { start: line(row), end: span(1) },
        grid_column: Line { start: line(1), end: span(1) },
        ..Default::default()
    };
    tree.new_with_children(style, &[content]).unwrap()
}

/// A table with the two captions or none, with `extra` said of its style; and its row.
fn table(tree: &mut TaffyTree<()>, captions: bool, extra: impl FnOnce(&mut Style)) -> (NodeId, NodeId) {
    let row = cell(tree, if captions { 2 } else { 1 }, 30.0);
    let (children, rows) = if captions {
        (vec![cell(tree, 1, 20.0), row, cell(tree, 3, 15.0)], vec![CAPTION, BODY, CAPTION])
    } else {
        (vec![row], vec![BODY])
    };
    let mut style = Style {
        display: Display::Grid,
        item_is_table: true,
        proportional_column_sizing: true,
        grid_template_columns: vec![GridTemplateComponent::Single(auto())],
        table_rows: Some(TableRows { rows, sized: true, ..Default::default() }),
        ..Default::default()
    };
    extra(&mut style);
    (tree.new_with_children(style, &children).unwrap(), row)
}

/// A 200px-wide box of `display`, `height` tall, its items at their start.
fn parent(display: Display, height: Dimension) -> Style {
    Style {
        display,
        position: Position::Relative,
        align_items: Some(AlignItems::START),
        size: Size { width: length(200.0), height },
        ..Default::default()
    }
}

/// [`parent`] as a column flex container
fn column(height: Dimension) -> Style {
    Style { flex_direction: FlexDirection::Column, ..parent(Display::Flex, height) }
}

/// The outer height of `node` and the height of its row `row`, laid out from `root`
fn heights(tree: &mut TaffyTree<()>, root: NodeId, node: NodeId, row: NodeId) -> (f32, f32) {
    tree.compute_layout(root, Size::MAX_CONTENT).unwrap();
    let height = |node| (tree.unrounded_layout(node).size.height * 100.0).round() / 100.0;
    (height(node), height(row))
}

/// In a 300px column beside a compressible 100px box: the captioned table (and its row).
#[test]
fn a_column_sizes_the_wrapper() {
    let cases: [(&str, Restyle, (f32, f32)); 10] = [
        ("min-height: 200px", |s| s.min_size.height = length(200.0), (200.0, 165.0)),
        ("min-height: 80px", |s| s.min_size.height = length(80.0), (80.0, 45.0)),
        ("min-height: 40px", |s| s.min_size.height = length(40.0), (65.0, 30.0)),
        ("min-height: stretch", |s| s.min_size.height = Dimension::stretch(), (300.0, 265.0)),
        ("max-height: 50px", |s| s.max_size.height = length(50.0), (65.0, 30.0)),
        // Its `height` and flex basis are its box's, so its flex base size holds the captions too.
        ("height: 60px", |s| s.size.height = length(60.0), (95.0, 60.0)),
        ("flex-basis: 100px", |s| s.flex_basis = length(100.0), (135.0, 100.0)),
        // Shrunk from 435 beside 100, and no further than its min height.
        ("height: 400px", |s| s.size.height = length(400.0), (243.93, 208.93)),
        (
            "height: 400px; min-height: 250px",
            |s| {
                s.size.height = length(400.0);
                s.min_size.height = length(250.0);
            },
            (250.0, 215.0),
        ),
        (
            "flex-grow: 1; max-height: 150px",
            |s| {
                s.flex_grow = 1.0;
                s.max_size.height = length(150.0);
            },
            (150.0, 115.0),
        ),
    ];
    for (name, style, expected) in cases {
        let mut tree: TaffyTree<()> = TaffyTree::new();
        let (table, row) = table(&mut tree, true, style);
        let beside = tree
            .new_leaf(Style { size: Size { width: length(10.0), height: length(100.0) }, ..Default::default() })
            .unwrap();
        let root = tree.new_with_children(column(length(300.0)), &[table, beside]).unwrap();
        assert_eq!(heights(&mut tree, root, table, row), expected, "{name}");
    }
}

/// An `auto` column is as tall as the wrapper its table comes out with.
#[test]
fn an_auto_column_holds_the_wrapper() {
    let cases: [(Restyle, f32); 3] = [
        (|s| s.size.height = length(400.0), 435.0),
        (|s| s.flex_basis = length(100.0), 135.0),
        (|s| s.min_size.height = length(200.0), 200.0),
    ];
    for (style, expected) in cases {
        let mut tree: TaffyTree<()> = TaffyTree::new();
        let (table, row) = table(&mut tree, true, style);
        let root = tree.new_with_children(column(auto()), &[table]).unwrap();
        assert_eq!(heights(&mut tree, root, table, row), (expected, expected - 35.0));
        assert_eq!(tree.unrounded_layout(root).size.height, expected);
    }
}

/// A `stretch` the embedder resolved to a length is still the wrapper's, where it says so
/// ([`TableRows::wrapper_heights`]); a length is the table box's.
#[test]
fn a_resolved_stretch_is_the_wrappers() {
    let cases: [(WrapperHeights, Restyle); 3] = [
        (WrapperHeights { size: true, ..Default::default() }, |s| s.size.height = length(300.0)),
        (WrapperHeights { min: true, ..Default::default() }, |s| s.min_size.height = length(300.0)),
        (WrapperHeights { max: true, ..Default::default() }, |s| {
            s.size.height = length(400.0);
            s.max_size.height = length(300.0);
        }),
    ];
    for (wrapper_heights, style) in cases {
        for (said, expected) in [(wrapper_heights, (300.0, 265.0)), (WrapperHeights::default(), (335.0, 300.0))] {
            for position in [Position::Relative, Position::Absolute] {
                let mut tree: TaffyTree<()> = TaffyTree::new();
                let (table, row) = table(&mut tree, true, |s| {
                    style(s);
                    s.position = position;
                    s.table_rows.as_mut().unwrap().wrapper_heights = said;
                });
                let root = tree.new_with_children(parent(Display::Block, length(500.0)), &[table]).unwrap();
                assert_eq!(heights(&mut tree, root, table, row), expected, "{said:?} {position:?}");
            }
        }
    }
}

/// A float's `height: stretch` is its wrapper's too.
#[test]
fn a_floats_stretch_is_the_wrappers() {
    let mut tree: TaffyTree<()> = TaffyTree::new();
    let (table, row) = table(&mut tree, true, |s| {
        s.float = Float::Left;
        s.size.height = Dimension::stretch();
    });
    let root = tree.new_with_children(parent(Display::Block, length(300.0)), &[table]).unwrap();
    assert_eq!(heights(&mut tree, root, table, row), (300.0, 265.0));
}

/// In a 300px `120px 1fr` grid a table's `min-height` is its minimum contribution to the `1fr` row as
/// it stands, and its `height` its outer size, captions included.
#[test]
fn a_flexible_rows_minimum() {
    let cases: [(Restyle, f32); 2] =
        [(|s| s.min_size.height = length(200.0), 200.0), (|s| s.size.height = length(200.0), 235.0)];
    for (style, expected) in cases {
        let mut tree: TaffyTree<()> = TaffyTree::new();
        let (table, row) = table(&mut tree, true, |s| {
            style(s);
            s.grid_row = Line { start: line(2), end: span(1) };
        });
        let beside = Style {
            grid_row: Line { start: line(2), end: span(1) },
            align_self: Some(AlignSelf::STRETCH),
            ..Default::default()
        };
        let beside = tree.new_leaf(beside).unwrap();
        let grid = Style { grid_template_rows: vec![length(120.0), fr(1.0)], ..parent(Display::Grid, length(300.0)) };
        let root = tree.new_with_children(grid, &[table, beside]).unwrap();
        assert_eq!(heights(&mut tree, root, table, row), (235.0, 200.0));
        assert_eq!(tree.unrounded_layout(beside).size.height, expected);
    }
}

/// A fixed limit of the row does not cap a table's `height`, as it caps an automatic minimum.
#[test]
fn a_rows_fixed_limit_does_not_cap_a_tables_height() {
    for (captions, expected) in [(false, 200.0), (true, 235.0)] {
        let mut tree: TaffyTree<()> = TaffyTree::new();
        let (table, row) = table(&mut tree, captions, |s| s.size.height = length(200.0));
        let grid = Style { grid_template_rows: vec![minmax(auto(), length(40.0))], ..parent(Display::Grid, auto()) };
        let root = tree.new_with_children(grid, &[table]).unwrap();
        assert_eq!(heights(&mut tree, root, table, row), (expected, 200.0));
        assert_eq!(tree.unrounded_layout(root).size.height, expected);
    }
}

/// A table's rows are no part of its flex base size, only a floor under what it flexes to: a `flex:
/// 1 1 0` one shares a 300px column evenly with a `flex: 1` box, but for its captions.
#[test]
fn a_zero_basis_table_shares_a_column() {
    for (captions, expected) in [(false, (150.0, 150.0)), (true, (167.5, 132.5))] {
        let mut tree: TaffyTree<()> = TaffyTree::new();
        let flex = |s: &mut Style| {
            s.flex_grow = 1.0;
            s.flex_basis = length(0.0);
        };
        let (table, row) = table(&mut tree, captions, flex);
        let mut beside = Style::default();
        flex(&mut beside);
        let beside = tree.new_leaf(beside).unwrap();
        let root = tree.new_with_children(column(length(300.0)), &[table, beside]).unwrap();
        assert_eq!(heights(&mut tree, root, table, row), expected);
    }
}

/// A box that resolves its own height from its parent's is measured again under a parent of another
/// height, as a fresh layout measures it: a table with captions, one without, and any other box
/// whose percentage min or max height its measure applies.
#[test]
fn a_relayout_in_another_height_is_a_fresh_layout() {
    let styles: [(&str, Restyle); 6] = [
        ("max-height: 50%", |s| {
            s.size.height = length(400.0);
            s.max_size.height = percent(0.5);
        }),
        ("max-height: stretch", |s| {
            s.size.height = length(400.0);
            s.max_size.height = Dimension::stretch();
        }),
        ("min-height: 50%", |s| s.min_size.height = percent(0.5)),
        ("min-height: stretch", |s| s.min_size.height = Dimension::stretch()),
        ("height: 50%", |s| s.size.height = percent(0.5)),
        ("height: stretch", |s| s.size.height = Dimension::stretch()),
    ];
    let parents: [fn(Dimension) -> Style; 4] =
        [|h| parent(Display::Block, h), |h| parent(Display::Grid, h), |h| parent(Display::Flex, h), column];
    for (name, style) in styles {
        for (p, parent) in parents.iter().enumerate() {
            for position in [Position::Relative, Position::Absolute] {
                for kind in ["captions", "no captions", "block", "flex", "grid"] {
                    let build = |height: f32| {
                        let mut tree: TaffyTree<()> = TaffyTree::new();
                        let (item, row) = if kind.ends_with("captions") {
                            table(&mut tree, kind == "captions", |s| {
                                style(s);
                                s.position = position;
                            })
                        } else {
                            let row = cell(&mut tree, 1, 30.0);
                            let display = match kind {
                                "block" => Display::Block,
                                "flex" => Display::Flex,
                                _ => Display::Grid,
                            };
                            let mut s = Style { display, position, ..Default::default() };
                            style(&mut s);
                            (tree.new_with_children(s, &[row]).unwrap(), row)
                        };
                        let root = tree.new_with_children(parent(length(height)), &[item]).unwrap();
                        let size = heights(&mut tree, root, item, row);
                        (tree, root, item, row, size)
                    };
                    let (mut tree, root, item, row, _) = build(300.0);
                    for height in [180.0, 420.0, 300.0] {
                        tree.set_style(root, parent(length(height))).unwrap();
                        let fresh = build(height).4;
                        assert_eq!(
                            heights(&mut tree, root, item, row),
                            fresh,
                            "{name}, {kind}, {position:?}, parent {p}, {height} tall"
                        );
                    }
                }
            }
        }
    }
}

/// A table with `height: stretch` in a centring row is centred at the height its own max leaves it.
#[test]
fn a_row_aligns_a_stretched_table_at_its_own_height() {
    for (captions, max, expected) in [(false, 200.0, 50.0), (true, 200.0, 32.5), (true, 400.0, 0.0)] {
        let mut tree: TaffyTree<()> = TaffyTree::new();
        let (table, _) = table(&mut tree, captions, |s| {
            s.size.height = Dimension::stretch();
            s.max_size.height = length(max);
        });
        let row = Style { align_items: Some(AlignItems::CENTER), ..parent(Display::Flex, length(300.0)) };
        let root = tree.new_with_children(row, &[table]).unwrap();
        tree.compute_layout(root, Size::MAX_CONTENT).unwrap();
        assert_eq!(tree.unrounded_layout(table).location.y, expected, "{captions} {max}");
    }
}

/// A table is aligned by its first row's bottom, its captions passed over: beside an 8px box in a
/// `baseline` row or grid, one of `height: 150px` puts that box's bottom at 150, or at 170 under its
/// 20px caption, and one in a box of its own does too. With two rows it is the first one's bottom, a
/// cell spanning both or not. With captions alone it is the wrapper's.
#[test]
fn a_tables_baseline_is_its_first_rows() {
    let baseline = Some(AlignItems::BASELINE);
    let row = Style { align_items: baseline, ..parent(Display::Flex, length(300.0)) };
    let grid = Style {
        align_items: baseline,
        grid_template_columns: vec![auto(), auto()],
        ..parent(Display::Grid, length(300.0))
    };
    let below = [BODY, CAPTION];
    let cases: [(&str, &[TableRow], bool, f32); 7] = [
        ("no caption", &[BODY], false, 150.0),
        ("a caption on top", &[CAPTION, BODY], false, 170.0),
        ("a caption below", &below, false, 150.0),
        ("both", &[CAPTION, BODY, CAPTION], false, 170.0),
        ("two rows", &[CAPTION, BODY, BODY, CAPTION], false, 95.0),
        ("two rows, a cell spanning both", &[CAPTION, BODY, BODY, CAPTION], true, 95.0),
        ("no row", &[CAPTION, CAPTION], false, 40.0),
    ];
    for (name, rows, spanning, expected) in cases {
        for container in [&row, &grid] {
            for wrapped in [None, Some(parent(Display::Block, auto())), Some(column(auto()))] {
                let mut tree: TaffyTree<()> = TaffyTree::new();
                let mut children = Vec::new();
                if spanning {
                    let span = Style {
                        grid_row: Line { start: line(2), end: span(2) },
                        grid_column: Line { start: line(1), end: span(1) },
                        ..Default::default()
                    };
                    children.push(tree.new_leaf(span).unwrap());
                }
                for (i, row) in rows.iter().enumerate() {
                    let cell = cell(&mut tree, i as i16 + 1, if row.caption { 20.0 } else { 30.0 });
                    if spanning {
                        let mut style = tree.style(cell).unwrap().clone();
                        style.grid_column = Line { start: line(2), end: span(1) };
                        tree.set_style(cell, style).unwrap();
                    }
                    children.push(cell);
                }
                let has_row = rows.iter().any(|row| !row.caption);
                let style = Style {
                    display: Display::Grid,
                    item_is_table: true,
                    proportional_column_sizing: true,
                    grid_template_columns: vec![auto(); if spanning { 2 } else { 1 }],
                    table_rows: Some(TableRows { rows: rows.to_vec(), sized: true, ..Default::default() }),
                    size: Size { width: auto(), height: if has_row { length(150.0) } else { auto() } },
                    ..Default::default()
                };
                let table = tree.new_with_children(style, &children).unwrap();
                let context = format!("{name}, {:?}, {:?}", container.display, wrapped.as_ref().map(|w| w.display));
                let item = match wrapped {
                    Some(wrapper) => {
                        let wrapper = Style { size: Size::auto(), align_items: None, ..wrapper };
                        tree.new_with_children(wrapper, &[table]).unwrap()
                    }
                    None => table,
                };
                let beside = tree
                    .new_leaf(Style { size: Size { width: length(10.0), height: length(8.0) }, ..Default::default() })
                    .unwrap();
                let root = tree.new_with_children(container.clone(), &[beside, item]).unwrap();
                tree.compute_layout(root, Size::MAX_CONTENT).unwrap();
                assert_eq!(tree.unrounded_layout(item).location.y, 0.0, "{context}");
                assert_eq!(tree.unrounded_layout(beside).location.y + 8.0, expected, "{context}");
            }
        }
    }
}

/// A percentage or `stretch` min size is not `auto`: against a track with no size yet it is zero, and
/// a `1fr` row of a 300px grid is not grown to its content. That is a column flex container holding a
/// `height: 260px; max-height: 50%` table (295 tall with its captions, counted before its max height
/// has a height to resolve against), and any other box; in a column too.
#[test]
fn a_percentage_minimum_does_not_grow_a_flexible_track() {
    let mins: [(&str, Dimension, f32); 5] = [
        ("auto", auto(), 295.0),
        ("0", length(0.0), 292.0),
        ("100%", percent(1.0), 292.0),
        ("50%", percent(0.5), 292.0),
        ("stretch", Dimension::stretch(), 292.0),
    ];
    for (name, min, expected) in mins {
        for (kind, vertical) in [("table", true), ("row", true), ("column", false)] {
            let mut tree: TaffyTree<()> = TaffyTree::new();
            let content = if kind == "table" {
                let limit = |s: &mut Style| {
                    s.size.height = length(260.0);
                    s.max_size.height = percent(0.5);
                };
                table(&mut tree, true, limit).0
            } else {
                let size = Size { width: length(295.0), height: length(295.0) };
                tree.new_leaf(Style { size, ..Default::default() }).unwrap()
            };
            let mut item = if kind == "table" { column(auto()) } else { Style::default() };
            item.size = Size::auto();
            let tracks = vec![fr(1.0), auto()];
            let mut grid = Style { display: Display::Grid, ..Default::default() };
            if vertical {
                item.min_size.height = min;
                grid.size = Size { width: length(400.0), height: length(300.0) };
                grid.grid_template_rows = tracks;
            } else {
                item.min_size.width = min;
                grid.size = Size { width: length(300.0), height: length(400.0) };
                grid.grid_template_columns = tracks;
            }
            let item = tree.new_with_children(item, &[content]).unwrap();
            let size = Size { width: length(8.0), height: length(8.0) };
            let last = tree.new_leaf(Style { size, ..Default::default() }).unwrap();
            let root = tree.new_with_children(grid, &[item, last]).unwrap();
            tree.compute_layout(root, Size::MAX_CONTENT).unwrap();
            let at = tree.unrounded_layout(last).location;
            assert_eq!(if vertical { at.y } else { at.x }, expected, "min {name}, {kind}");
            if kind == "table" {
                assert_eq!(tree.unrounded_layout(content).size.height, expected / 2.0, "min {name}, {kind}");
            }
        }
    }
}

/// A grid item's `min-height: min-content` is its content's height whatever its own percentage max
/// height, stretched to its row or not: the min wins (Chrome 159). The item is measured again once its row has a height, and that measure, kept apart
/// from the one before it, was held by the max.
#[test]
fn a_content_minimum_wins_over_a_percentage_maximum() {
    let row = |height, align_items| Style {
        grid_template_rows: vec![fr(1.0), auto()],
        align_items,
        ..parent(Display::Grid, height)
    };
    let start = Some(AlignItems::START);
    let containers = [row(length(300.0), None), row(length(300.0), start), row(auto(), None), row(auto(), start)];
    for container in containers {
        for display in [Display::Block, Display::Flex, Display::Grid] {
            let mut tree: TaffyTree<()> = TaffyTree::new();
            let size = Size { width: length(10.0), height: length(120.0) };
            let content = tree.new_leaf(Style { size, ..Default::default() }).unwrap();
            let style = Style {
                display,
                min_size: Size { width: auto(), height: Dimension::min_content() },
                max_size: Size { width: auto(), height: percent(0.4) },
                ..Default::default()
            };
            let item = tree.new_with_children(style, &[content]).unwrap();
            let size = Size { width: length(12.0), height: length(8.0) };
            let last = tree.new_leaf(Style { size, ..Default::default() }).unwrap();
            let root = tree.new_with_children(container.clone(), &[item, last]).unwrap();
            tree.compute_layout(root, Size::MAX_CONTENT).unwrap();
            let height = tree.unrounded_layout(item).size.height;
            assert_eq!(height, 120.0, "{display:?}, {:?}, {:?}", container.size.height, container.align_items);
        }
    }
}

/// A table with no row and no caption, with `extra` said of its style
fn empty_table(tree: &mut TaffyTree<()>, extra: impl Fn(&mut Style)) -> NodeId {
    let mut style = Style {
        display: Display::Grid,
        item_is_table: true,
        proportional_column_sizing: true,
        table_rows: Some(TableRows { sized: true, ..Default::default() }),
        ..Default::default()
    };
    extra(&mut style);
    tree.new_leaf(style).unwrap()
}

/// A table with nothing in it, a leaf, holds the height its parent hands it by its own min and max
/// heights as any table does: beside an 8px box in a 120px container. A grid's `50%` is of its row,
/// 150px tall for the table's `height`. With no `height` a row measures it with none, and is to find
/// it as tall as it lays it out: the row grows to it and aligns it at that height.
#[test]
fn an_empty_table_clamps_its_height() {
    let limited = |height, min, max| {
        move |s: &mut Style| (s.size.height, s.min_size.height, s.max_size.height) = (height, min, max)
    };
    let cases = [
        ("max 80", limited(length(150.0), auto(), length(80.0)), [80.0, 80.0, 80.0, 80.0]),
        ("max 50%", limited(length(150.0), auto(), percent(0.5)), [60.0, 75.0, 60.0, 60.0]),
        ("min 60", limited(length(20.0), length(60.0), auto()), [60.0, 60.0, 60.0, 60.0]),
    ];
    for (name, limits, expected) in cases {
        for align_items in [None, Some(AlignItems::CENTER)] {
            let containers = [
                ("row", parent(Display::Flex, length(120.0))),
                ("grid", parent(Display::Grid, length(120.0))),
                ("column", column(length(120.0))),
                ("block", parent(Display::Block, length(120.0))),
            ];
            for ((container, style), expected) in containers.into_iter().zip(expected) {
                let mut tree: TaffyTree<()> = TaffyTree::new();
                let table = empty_table(&mut tree, limits);
                let size = Size { width: length(10.0), height: length(8.0) };
                let beside = tree.new_leaf(Style { size, ..Default::default() }).unwrap();
                let root = tree.new_with_children(Style { align_items, ..style }, &[beside, table]).unwrap();
                tree.compute_layout(root, Size::MAX_CONTENT).unwrap();
                let height = tree.unrounded_layout(table).size.height;
                assert_eq!(height, expected, "{name}, {container}, {align_items:?}");
            }
        }
    }

    let (start, center, end) = (AlignItems::START, AlignItems::CENTER, AlignItems::END);
    let padded = |s: &mut Style| {
        s.min_size.height = length(60.0);
        (s.padding, s.border) = (Rect::length(5.0), Rect::length(3.0));
        s.box_sizing = BoxSizing::ContentBox;
    };
    // The row's height, `align-items`, the table's limits; the heights of the row and the table, and
    // the table's top
    let rows: [(Dimension, AlignItems, &dyn Fn(&mut Style), [f32; 3]); 11] = [
        (auto(), AlignItems::STRETCH, &limited(auto(), length(150.0), auto()), [150.0, 150.0, 0.0]),
        (auto(), center, &limited(auto(), length(150.0), auto()), [150.0, 150.0, 0.0]),
        (auto(), center, &limited(auto(), length(60.0), length(30.0)), [60.0, 60.0, 0.0]),
        (auto(), center, &limited(auto(), auto(), length(20.0)), [8.0, 0.0, 4.0]),
        (auto(), center, &limited(auto(), percent(0.5), auto()), [8.0, 0.0, 4.0]),
        (auto(), center, &padded, [76.0, 76.0, 0.0]),
        (length(120.0), start, &limited(auto(), length(60.0), auto()), [120.0, 60.0, 0.0]),
        (length(120.0), center, &limited(auto(), length(60.0), auto()), [120.0, 60.0, 30.0]),
        (length(120.0), end, &limited(auto(), length(60.0), auto()), [120.0, 60.0, 60.0]),
        (length(120.0), center, &limited(auto(), percent(0.5), auto()), [120.0, 60.0, 30.0]),
        (length(120.0), center, &padded, [120.0, 76.0, 22.0]),
    ];
    for (i, (height, align_items, limits, expected)) in rows.into_iter().enumerate() {
        let mut tree: TaffyTree<()> = TaffyTree::new();
        let size = Size { width: length(10.0), height: length(8.0) };
        let beside = tree.new_leaf(Style { size, ..Default::default() }).unwrap();
        let table = empty_table(&mut tree, limits);
        let style = Style { align_items: Some(align_items), ..parent(Display::Flex, height) };
        let root = tree.new_with_children(style, &[beside, table]).unwrap();
        tree.compute_layout(root, Size::MAX_CONTENT).unwrap();
        let (row, table) = (tree.unrounded_layout(root), tree.unrounded_layout(table));
        assert_eq!([row.size.height, table.size.height, table.location.y], expected, "row case {i}");
    }
}
