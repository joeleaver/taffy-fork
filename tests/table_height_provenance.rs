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
