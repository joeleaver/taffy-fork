//! `flex-basis: content`, grid items over a flexible track, and `stretch` min and max sizes on a
//! flex container (rinch #3944).
//!
//! Every number is Chrome 159's for the same boxes.
#![cfg(all(feature = "block_layout", feature = "flexbox", feature = "grid"))]

use taffy::prelude::*;
use taffy::{BoxSizing, Overflow, Point};

fn px(width: f32, height: f32) -> Size<Dimension> {
    Size { width: length(width), height: length(height) }
}

/// Lay `item` out around a `content` box in `container`, in an 800x600 viewport. Answers the
/// container's and the item's sizes.
fn sizes(container: Style, item: Style, content: Size<Dimension>) -> [(f32, f32); 2] {
    let mut tree: TaffyTree<()> = TaffyTree::new();
    let content = tree.new_leaf(Style { size: content, flex_shrink: 0.0, ..Default::default() }).unwrap();
    let item = tree.new_with_children(item, &[content]).unwrap();
    let container = tree.new_with_children(container, &[item]).unwrap();
    let block = Style { display: Display::Block, size: px(800.0, 600.0), ..Default::default() };
    let root = tree.new_with_children(block, &[container]).unwrap();
    tree.compute_layout(root, Size { width: length(800.0), height: length(600.0) }).unwrap();
    [container, item].map(|node| {
        let size = tree.layout(node).unwrap().size;
        (size.width, size.height)
    })
}

/// A `flex: 0 0 content` item around 70x30 is sized by its content, whatever its main size: in a
/// row and in a column, whose height it also makes.
#[test]
fn a_content_basis_is_not_the_main_size() {
    let case = |flex_direction, item: Style| {
        let column = flex_direction == FlexDirection::Column;
        let container = Style {
            display: Display::Flex,
            flex_direction,
            align_items: Some(AlignItems::FLEX_START),
            size: Size { width: length(if column { 300.0 } else { 400.0 }), height: auto() },
            ..Default::default()
        };
        let item = Style {
            display: Display::Block,
            box_sizing: BoxSizing::ContentBox,
            flex_basis: Dimension::content(),
            flex_shrink: 0.0,
            ..item
        };
        sizes(container, item, px(70.0, 30.0))
    };
    let padding = Rect { left: length(7.0), right: length(7.0), top: length(5.0), bottom: length(5.0) };
    let ratio = Some(2.0);

    let column = |item| case(FlexDirection::Column, item);
    let tall = Size { width: auto(), height: length(100.0) };
    assert_eq!(column(Style { size: tall, ..Default::default() }), [(300.0, 30.0), (70.0, 30.0)]);
    assert_eq!(column(Style { size: tall, padding, ..Default::default() }), [(300.0, 40.0), (84.0, 40.0)]);
    let max = Size { width: auto(), height: length(20.0) };
    assert_eq!(column(Style { size: tall, max_size: max, ..Default::default() }), [(300.0, 20.0), (70.0, 20.0)]);
    let min = Size { width: auto(), height: length(60.0) };
    assert_eq!(column(Style { size: tall, min_size: min, ..Default::default() }), [(300.0, 60.0), (70.0, 60.0)]);
    let both = px(80.0, 100.0);
    assert_eq!(column(Style { size: both, aspect_ratio: ratio, ..Default::default() }), [(300.0, 40.0), (80.0, 40.0)]);
    // The width is the content's, not the declared height through the ratio.
    assert_eq!(column(Style { size: tall, aspect_ratio: ratio, ..Default::default() }), [(300.0, 35.0), (70.0, 35.0)]);

    let row = |item| case(FlexDirection::Row, item);
    let wide = Size { width: length(200.0), height: auto() };
    assert_eq!(row(Style { size: wide, ..Default::default() }), [(400.0, 30.0), (70.0, 30.0)]);
    let both = px(200.0, 80.0);
    assert_eq!(row(Style { size: both, aspect_ratio: ratio, ..Default::default() }), [(400.0, 80.0), (160.0, 80.0)]);
    // The ratio is of the content box here: 80 * 2 + 14.
    assert_eq!(
        row(Style { size: both, aspect_ratio: ratio, padding, ..Default::default() }),
        [(400.0, 90.0), (174.0, 90.0)]
    );
}

/// The ratio of a `content-box` item is of its content box for an `auto` basis too, and of its
/// border box for `border-box`.
#[test]
fn a_basis_through_the_ratio_is_of_the_box_sizing_box() {
    let case = |box_sizing| {
        let container = Style {
            display: Display::Flex,
            align_items: Some(AlignItems::FLEX_START),
            size: Size { width: length(400.0), height: auto() },
            ..Default::default()
        };
        let item = Style {
            display: Display::Block,
            box_sizing,
            flex_shrink: 0.0,
            size: Size { width: auto(), height: length(80.0) },
            aspect_ratio: Some(2.0),
            padding: Rect { left: length(7.0), right: length(7.0), top: length(5.0), bottom: length(5.0) },
            ..Default::default()
        };
        sizes(container, item, px(70.0, 30.0))[1]
    };
    assert_eq!(case(BoxSizing::ContentBox), (174.0, 90.0));
    assert_eq!(case(BoxSizing::BorderBox), (160.0, 80.0));
}

/// An item of 100px content over a `1fr` and a `40px` track does not hold the `1fr` one at its
/// content: its automatic minimum size is 0. The grid's max size, or a min-content width, shows it.
#[test]
fn an_item_over_a_flexible_track_has_no_automatic_minimum() {
    let rows = |size: Dimension, max: Dimension| {
        let grid = Style {
            display: Display::Grid,
            max_size: Size { width: auto(), height: max },
            grid_template_rows: vec![fr(1.0), length(40.0)],
            ..Default::default()
        };
        let item = Style {
            display: Display::Block,
            size: Size { width: auto(), height: size },
            grid_row: Line { start: line(1), end: line(3) },
            ..Default::default()
        };
        sizes(grid, item, px(30.0, 100.0)).map(|size| size.1)
    };
    assert_eq!(rows(auto(), auto()), [100.0, 100.0]);
    assert_eq!(rows(auto(), length(80.0)), [80.0, 80.0]);
    // A keyword size is no automatic one: its minimum contribution is the content's.
    assert_eq!(rows(Dimension::max_content(), length(80.0)), [80.0, 100.0]);
    assert_eq!(rows(Dimension::min_content(), length(80.0)), [80.0, 100.0]);

    let columns = |width: Dimension, tracks: Vec<GridTemplateComponent<String>>, item: Style| {
        let grid = Style {
            display: Display::Grid,
            size: Size { width, height: auto() },
            grid_template_columns: tracks,
            ..Default::default()
        };
        let item = Style { display: Display::Block, grid_column: Line { start: line(1), end: line(3) }, ..item };
        sizes(grid, item, px(100.0, 30.0))[0].0
    };
    let (min, max) = (Dimension::min_content, Dimension::max_content);
    let min_width =
        |width: f32| Style { min_size: Size { width: length(width), height: auto() }, ..Default::default() };
    assert_eq!(columns(min(), vec![fr(1.0), length(40.0)], Style::default()), 40.0);
    assert_eq!(columns(min(), vec![fr(1.0), fr(1.0)], Style::default()), 0.0);
    assert_eq!(columns(min(), vec![fr(1.0), length(40.0)], min_width(50.0)), 50.0);
    assert_eq!(columns(min(), vec![auto(), length(40.0)], Style::default()), 100.0);
    assert_eq!(columns(max(), vec![fr(1.0), length(40.0)], Style::default()), 100.0);
    assert_eq!(columns(max(), vec![fr(1.0), minmax(length(40.0), fr(1.0))], Style::default()), 100.0);
    let hidden = Point { x: Overflow::Hidden, y: Overflow::Hidden };
    assert_eq!(columns(max(), vec![fr(1.0), length(40.0)], Style { overflow: hidden, ..Default::default() }), 100.0);
}

/// `min-height: stretch` and `max-height: stretch` on a flex container that is a block child, and
/// `min-width: stretch`; nothing where the parent's height is not definite, a column flex
/// container's from its `min-height` included.
#[test]
fn a_flex_container_fills_its_containing_block() {
    let case = |parent: Style, flex: Style| {
        sizes(parent, Style { display: Display::Flex, box_sizing: BoxSizing::ContentBox, ..flex }, px(40.0, 20.0))[1]
    };
    let block = |height: Dimension| Style {
        display: Display::Block,
        size: Size { width: auto(), height },
        ..Default::default()
    };
    let min = Size { width: auto(), height: Dimension::stretch() };
    let stretch = || Style { min_size: min, ..Default::default() };
    assert_eq!(case(block(length(300.0)), stretch()), (800.0, 300.0));
    assert_eq!(case(block(auto()), stretch()), (800.0, 20.0));
    let column = Style { flex_direction: FlexDirection::Column, ..stretch() };
    assert_eq!(case(block(length(300.0)), column), (800.0, 300.0));
    let padded = Style { padding: Rect::length(5.0), ..stretch() };
    assert_eq!(case(block(length(300.0)), padded), (800.0, 300.0));
    let size = Size { width: auto(), height: length(500.0) };
    let max = Style { size, max_size: min, ..Default::default() };
    assert_eq!(case(block(length(300.0)), max), (800.0, 300.0));
    let margin = Rect { left: length(10.0), right: length(10.0), top: zero(), bottom: zero() };
    let min_size = Size { width: Dimension::stretch(), height: auto() };
    let size = Size { width: length(50.0), height: auto() };
    let wide = Style { size, min_size, margin, ..Default::default() };
    assert_eq!(case(block(auto()), wide), (780.0, 20.0));

    let column = |size: Dimension, min: Dimension| Style {
        display: Display::Flex,
        flex_direction: FlexDirection::Column,
        size: Size { width: auto(), height: size },
        min_size: Size { width: auto(), height: min },
        ..Default::default()
    };
    assert_eq!(case(column(length(300.0), auto()), stretch()), (800.0, 300.0));
    assert_eq!(case(column(auto(), length(300.0)), stretch()), (800.0, 20.0));
}

/// A row sized to fit its content counts an item's `width` under `flex-basis: content` too: the
/// width is its contribution (css-flexbox-1 §9.9.1), whatever its content and its basis.
#[test]
fn a_row_fits_the_width_of_an_item_with_a_content_basis() {
    let case = |width: Dimension, flex_wrap, item: Style, content: f32| {
        let row = Style {
            display: Display::Flex,
            flex_wrap,
            justify_self: Some(AlignItems::START),
            size: Size { width, height: auto() },
            ..Default::default()
        };
        let size = Size { width: length(150.0), height: auto() };
        let item = Style { display: Display::Block, flex_basis: Dimension::content(), size, ..item };
        // A grid item aligned to its start is sized to fit its content.
        let mut tree: TaffyTree<()> = TaffyTree::new();
        let content = tree
            .new_leaf(Style { size: px(content, 20.0), min_size: px(content, 20.0), ..Default::default() })
            .unwrap();
        let item = tree.new_with_children(item, &[content]).unwrap();
        let row = tree.new_with_children(row, &[item]).unwrap();
        let grid = Style { display: Display::Grid, size: px(600.0, 100.0), ..Default::default() };
        let root = tree.new_with_children(grid, &[row]).unwrap();
        tree.compute_layout(root, Size { width: length(600.0), height: length(100.0) }).unwrap();
        tree.layout(row).unwrap().size.width
    };
    let hidden = Point { x: Overflow::Hidden, y: Overflow::Hidden };
    for width in [auto(), Dimension::min_content(), Dimension::max_content()] {
        for wrap in [FlexWrap::NoWrap, FlexWrap::Wrap] {
            for content in [480.0, 40.0] {
                for flex_shrink in [0.0, 1.0] {
                    let item = || Style { flex_shrink, ..Default::default() };
                    let what = format!("{width:?} {wrap:?}, {content} of content, shrink {flex_shrink}");
                    assert_eq!(case(width, wrap, item(), content), 150.0, "{what}");
                    assert_eq!(
                        case(width, wrap, Style { overflow: hidden, ..item() }, content),
                        150.0,
                        "hidden, {what}"
                    );
                    let max_size = Size { width: length(90.0), height: auto() };
                    assert_eq!(case(width, wrap, Style { max_size, ..item() }, content), 90.0, "max, {what}");
                }
            }
        }
    }
}

/// The space of an item over two tracks (css-grid-1 §11.5.1): a track whose items are all empty has
/// a limit of 0, and takes none while the other one has room.
#[test]
fn a_track_of_empty_items_has_a_limit_of_zero() {
    // The sizes of two tracks: one item over both, and one in each of them.
    let case = |rows: bool,
                tracks: Vec<GridTemplateComponent<String>>,
                spanning: (f32, Dimension),
                first: Dimension| {
        let mut tree: TaffyTree<()> = TaffyTree::new();
        let turned = |along, across| {
            if rows {
                Size { width: across, height: along }
            } else {
                Size { width: along, height: across }
            }
        };
        let mut item = |content: f32, min: Dimension, along: Line<GridPlacement>, across| {
            let content = tree
                .new_leaf(Style { size: turned(length(content), length(10.0)), flex_shrink: 0.0, ..Default::default() })
                .unwrap();
            let (grid_row, grid_column) = if rows { (along, across) } else { (across, along) };
            let min_size = turned(min, auto());
            let style = Style { display: Display::Block, grid_row, grid_column, min_size, ..Default::default() };
            tree.new_with_children(style, &[content]).unwrap()
        };
        let cell = |index| Line { start: line(index), end: line(index + 1) };
        let children = [
            item(spanning.0, spanning.1, Line { start: line(1), end: line(3) }, cell(1)),
            item(220.0, first, cell(1), cell(2)),
            item(0.0, auto(), cell(2), cell(2)),
        ];
        let (grid_template_rows, grid_template_columns) = if rows { (tracks, vec![]) } else { (vec![], tracks) };
        let size = Size { width: length(600.0), height: auto() };
        let grid =
            Style { display: Display::Grid, size, grid_template_rows, grid_template_columns, ..Default::default() };
        let grid =
            Style { justify_content: Some(AlignContent::START), align_content: Some(AlignContent::START), ..grid };
        let grid = tree.new_with_children(grid, &children).unwrap();
        tree.compute_layout(grid, Size::MAX_CONTENT).unwrap();
        [children[1], children[2]].map(|node| {
            let size = tree.layout(node).unwrap().size;
            if rows {
                size.height
            } else {
                size.width
            }
        })
    };
    for rows in [true, false] {
        for min in [zero(), length(60.0), auto()] {
            let sizes = case(rows, vec![auto(), auto()], (100.0, auto()), min);
            assert_eq!(sizes, [220.0, 0.0], "rows: {rows}, min: {min:?}");
        }
    }
    // Space the first track has no room for is shared, up to the argument of a `fit-content()`
    // track, which holds the item's growth and not its minimum.
    let limited = || vec![fit_content(length(40.0)), auto()];
    for rows in [true, false] {
        assert_eq!(case(rows, vec![auto(), auto()], (300.0, auto()), zero()), [260.0, 40.0], "rows: {rows}");
        assert_eq!(case(rows, limited(), (150.0, zero()), zero()), [40.0, 110.0], "rows: {rows}");
        assert_eq!(case(rows, limited(), (100.0, auto()), zero()), [70.0, 30.0], "rows: {rows}");
    }
}

/// A `min-height` sizing keyword is no minimum contribution: the row is as tall as the grid says.
#[test]
fn a_min_height_keyword_does_not_size_the_row() {
    let row = |min: Dimension| {
        let grid = Style { display: Display::Grid, size: px(100.0, 50.0), ..Default::default() };
        let grid = Style { grid_template_rows: vec![auto()], align_content: Some(AlignContent::END), ..grid };
        let item =
            Style { display: Display::Block, min_size: Size { width: auto(), height: min }, ..Default::default() };
        let mut tree: TaffyTree<()> = TaffyTree::new();
        let content = tree.new_leaf(Style { size: px(9.0, 100.0), ..Default::default() }).unwrap();
        let item = tree.new_with_children(item, &[content]).unwrap();
        let grid = tree.new_with_children(grid, &[item]).unwrap();
        tree.compute_layout(grid, Size::MAX_CONTENT).unwrap();
        let layout = tree.layout(item).unwrap();
        (layout.location.y, layout.size.height)
    };
    // `align-content: end` starts a row of 50 at 0 and one of 100 at -50.
    assert_eq!(row(auto()), (-50.0, 100.0));
    assert_eq!(row(Dimension::min_content()), (0.0, 100.0));
}

/// The tops of `rows` of 40px content in a grid of `grid` in `parent`, each with the minimum `min`.
fn row_tops(parent: Style, grid: Style, min: Dimension, rows: usize) -> (f32, Vec<f32>) {
    let mut tree: TaffyTree<()> = TaffyTree::new();
    let items: Vec<NodeId> = (0..rows)
        .map(|_| {
            let content = tree.new_leaf(Style { size: px(9.0, 40.0), ..Default::default() }).unwrap();
            let min_size = Size { width: auto(), height: min };
            tree.new_with_children(Style { display: Display::Block, min_size, ..Default::default() }, &[content])
                .unwrap()
        })
        .collect();
    let grid = tree.new_with_children(Style { display: Display::Grid, ..grid }, &items).unwrap();
    let parent = tree.new_with_children(parent, &[grid]).unwrap();
    tree.compute_layout(parent, Size::MAX_CONTENT).unwrap();
    let tops = items.iter().map(|item| tree.layout(*item).unwrap().location.y).collect();
    (tree.layout(grid).unwrap().size.height, tops)
}

/// A height that is the grid's own content's, held by a `max-height`, is not one its rows are
/// sized to fit: they overflow it. One from outside the grid is, and so is any where an item's width
/// depends on its row's height.
#[test]
fn rows_are_not_sized_to_fit_a_height_from_their_content() {
    let max_size = Size { width: auto(), height: length(80.0) };
    let parent = |display| Style { display, size: px(300.0, 500.0), ..Default::default() };
    let centred = Style { align_items: Some(AlignItems::CENTER), ..parent(Display::Flex) };
    let absolute = Style { position: Position::Absolute, max_size, ..Default::default() };
    let sized =
        Style { size: Size { width: auto(), height: length(80.0) }, max_size: Size::auto(), ..absolute.clone() };
    let filled = Style { inset: Rect { top: length(0.0), bottom: length(420.0), ..Rect::auto() }, ..absolute.clone() };
    for min in [Dimension::fit_content(), zero(), percent(0.2)] {
        for display in [Display::Block, Display::Flex, Display::Grid] {
            let case = |grid: &Style| row_tops(parent(display), grid.clone(), min, 4);
            assert_eq!(case(&absolute), (80.0, vec![0.0, 40.0, 80.0, 120.0]), "{display:?}, min {min:?}");
            assert_eq!(case(&sized), (80.0, vec![0.0, 20.0, 40.0, 60.0]), "{display:?}, min {min:?}");
            assert_eq!(case(&filled), (80.0, vec![0.0, 20.0, 40.0, 60.0]), "{display:?}, min {min:?}");
        }
        let item = Style { max_size, ..Default::default() };
        assert_eq!(row_tops(centred.clone(), item, min, 4), (80.0, vec![0.0, 40.0, 80.0, 120.0]), "min {min:?}");
    }

    // Nor where a box in the first item has a ratio, unless its width depends on its row's height
    let ratio = || Style { display: Display::Block, aspect_ratio: Some(2.0), ..Default::default() };
    let auto_width = |height| Size { width: auto(), height };
    let dialog = |item: Style, inner: Option<Style>| {
        let mut tree: TaffyTree<()> = TaffyTree::new();
        let inner: Vec<_> = inner.into_iter().map(|style| tree.new_leaf(style).unwrap()).collect();
        let media = tree.new_with_children(item, &inner).unwrap();
        let long = tree.new_leaf(Style { size: auto_width(length(700.0)), ..Default::default() }).unwrap();
        let body = Style { display: Display::Block, min_size: auto_width(zero()), ..Default::default() };
        let body = tree.new_with_children(body, &[long]).unwrap();
        let grid = Style {
            display: Display::Grid,
            flex_shrink: 0.0,
            size: Size { width: length(400.0), height: auto() },
            max_size: auto_width(length(480.0)),
            ..Default::default()
        };
        let grid = tree.new_with_children(grid, &[media, body]).unwrap();
        let parent = tree.new_with_children(centred.clone(), &[grid]).unwrap();
        tree.compute_layout(parent, Size::MAX_CONTENT).unwrap();
        (tree.layout(grid).unwrap().size.height, tree.layout(body).unwrap().size.height)
    };
    let (fits, overflows) = ((480.0, 280.0), (480.0, 700.0));
    let block = || Style { display: Display::Block, ..Default::default() };
    let sized = |size| Style { size, ..ratio() };
    assert_eq!(dialog(ratio(), None), fits);
    assert_eq!(dialog(Style { align_self: Some(AlignSelf::START), ..ratio() }, None), overflows);
    assert_eq!(dialog(sized(Size { width: length(400.0), height: auto() }), None), overflows);
    assert_eq!(dialog(block(), Some(ratio())), overflows);
    assert_eq!(dialog(block(), Some(sized(auto_width(percent(1.0))))), fits);
    let row = Style { display: Display::Flex, ..Default::default() };
    assert_eq!(dialog(row, Some(Style { flex_grow: 1.0, ..ratio() })), fits);
}

/// Rows are sized with percentages as `auto` until the grid has a height, then all of them again.
#[test]
fn auto_rows_fill_what_percentage_rows_leave() {
    let rows = |rows: Vec<GridTemplateComponent<String>>, height: f32| {
        let min_size = Size { width: auto(), height: length(height) };
        let grid = Style { min_size, grid_template_rows: rows, ..Default::default() };
        row_tops(Style { display: Display::Block, ..Default::default() }, grid, zero(), 3)
    };
    assert_eq!(rows(vec![percent(0.1), auto(), percent(0.1)], 600.0), (600.0, vec![0.0, 60.0, 540.0]));
    assert_eq!(rows(vec![percent(0.1), fr(1.0), percent(0.1)], 600.0), (600.0, vec![0.0, 60.0, 540.0]));
    assert_eq!(rows(vec![percent(0.1), auto(), percent(0.1)], 0.0), (120.0, vec![0.0, 12.0, 108.0]));
}

/// `fr` rows are sized again at the grid's final height where that changes them: under a
/// `max-height` less than the rows, and where the flex factors sum to less than 1.
#[test]
fn flexible_rows_fit_the_final_height() {
    let rows = |rows: Vec<GridTemplateComponent<String>>, max: Dimension, first: f32| {
        let mut tree: TaffyTree<()> = TaffyTree::new();
        let mut item = |rows: Line<GridPlacement>, column: i16, height: f32| {
            let content = tree.new_leaf(Style { size: px(9.0, height), ..Default::default() }).unwrap();
            let min_size = Size { width: auto(), height: zero() };
            let style = Style { display: Display::Block, min_size, grid_row: rows, ..Default::default() };
            tree.new_with_children(Style { grid_column: line(column), ..style }, &[content]).unwrap()
        };
        let sidebar = Line { start: line(1), end: line(3) };
        let items = [item(sidebar, 1, 120.0), item(line(1), 2, first), item(line(2), 2, 0.0)];
        let max_size = Size { width: auto(), height: max };
        let grid = Style { display: Display::Grid, max_size, grid_template_rows: rows, ..Default::default() };
        let grid = tree.new_with_children(grid, &items).unwrap();
        let parent = Style { display: Display::Block, size: px(300.0, 500.0), ..Default::default() };
        let parent = tree.new_with_children(parent, &[grid]).unwrap();
        tree.compute_layout(parent, Size::MAX_CONTENT).unwrap();
        [items[1], items[2]].map(|item| tree.unrounded_layout(item).size.height)
    };
    let eighty = || Dimension::from_length(80.0);
    assert_eq!(rows(vec![auto(), fr(1.0)], eighty(), 50.0), [50.0, 30.0]);
    assert_eq!(rows(vec![length(30.0), fr(1.0)], eighty(), 0.0), [30.0, 50.0]);
    assert_eq!(rows(vec![auto(), fr(1.0)], auto(), 50.0), [50.0, 70.0]);
    assert_eq!(rows(vec![auto(), fr(0.5)], auto(), 50.0), [67.5, 17.5]);
    assert_eq!(rows(vec![auto(), fr(0.5)], eighty(), 50.0), [65.0, 15.0]);
}

/// The height an absolute box has through its `aspect-ratio` is one its children's percentages
/// resolve against, its `max-height` and `min-height` in it.
#[test]
fn an_absolute_boxs_ratio_height_is_definite() {
    let case = |min: Dimension, max: Dimension| {
        let mut tree: TaffyTree<()> = TaffyTree::new();
        let half = Style { size: Size { width: auto(), height: percent(0.5) }, ..Default::default() };
        let half = tree.new_leaf(Style { display: Display::Block, ..half }).unwrap();
        let style = Style { position: Position::Absolute, aspect_ratio: Some(2.0), ..Default::default() };
        let style = Style { display: Display::Block, size: Size { width: length(200.0), height: auto() }, ..style };
        let min_size = Size { width: auto(), height: min };
        let max_size = Size { width: auto(), height: max };
        let absolute = tree.new_with_children(Style { min_size, max_size, ..style }, &[half]).unwrap();
        let parent = Style { display: Display::Block, size: px(400.0, 400.0), ..Default::default() };
        let parent = tree.new_with_children(parent, &[absolute]).unwrap();
        tree.compute_layout(parent, Size::MAX_CONTENT).unwrap();
        (tree.layout(absolute).unwrap().size.height, tree.layout(half).unwrap().size.height)
    };
    assert_eq!(case(auto(), auto()), (100.0, 50.0));
    assert_eq!(case(auto(), length(60.0)), (60.0, 30.0));
    assert_eq!(case(length(160.0), auto()), (160.0, 80.0));
}

/// An item with an `aspect-ratio` takes no width through it from the room around a row that has
/// no height yet, and is no narrower than its content where the row has one.
#[test]
fn a_ratio_items_width_is_not_from_the_room_around_the_row() {
    let absolute = Style { display: Display::Flex, position: Position::Absolute, ..Default::default() };
    let item = |width: Dimension| Style {
        display: Display::Block,
        aspect_ratio: Some(2.0),
        flex_basis: Dimension::content(),
        size: Size { width, height: auto() },
        ..Default::default()
    };
    let low = Style { size: Size { width: auto(), height: length(40.0) }, ..absolute.clone() };
    let content = || px(90.0, 20.0);
    assert_eq!(sizes(absolute.clone(), item(auto()), content()), [(90.0, 45.0), (90.0, 45.0)]);
    assert_eq!(sizes(absolute.clone(), item(length(100.0)), content()), [(100.0, 45.0), (90.0, 45.0)]);
    assert_eq!(sizes(low.clone(), item(auto()), content()), [(90.0, 40.0), (90.0, 40.0)]);
    assert_eq!(sizes(low, item(length(100.0)), content()), [(100.0, 40.0), (90.0, 40.0)]);

    // Its `min-height` and `max-height` hold its width through the ratio, empty or not
    let limited = |min: Dimension, max: Dimension| Style {
        flex_basis: auto(),
        min_size: Size { width: auto(), height: min },
        max_size: Size { width: auto(), height: max },
        ..item(auto())
    };
    assert_eq!(sizes(absolute.clone(), limited(length(50.0), auto()), px(0.0, 0.0)), [(100.0, 50.0), (100.0, 50.0)]);
    assert_eq!(sizes(absolute.clone(), limited(auto(), length(30.0)), content()), [(60.0, 30.0), (60.0, 30.0)]);
    let padding = Rect { left: length(4.0), right: length(4.0), top: length(4.0), bottom: length(4.0) };
    let padded = Style { box_sizing: BoxSizing::ContentBox, padding, ..limited(length(50.0), auto()) };
    assert_eq!(sizes(absolute, padded, px(0.0, 0.0)), [(108.0, 58.0), (108.0, 58.0)]);
}

/// An item of a column whose `width` is a content keyword is as tall as at that width.
#[test]
fn a_column_measures_an_items_height_at_its_keyword_width() {
    let height = |width: Dimension| {
        let mut tree: TaffyTree<()> = TaffyTree::new();
        let box_ = Style { size: px(150.0, 20.0), flex_shrink: 0.0, ..Default::default() };
        let boxes = [0; 3].map(|_| tree.new_leaf(box_.clone()).unwrap());
        let size = Size { width, height: auto() };
        let item = Style { display: Display::Flex, flex_wrap: FlexWrap::Wrap, size, ..Default::default() };
        let item = tree.new_with_children(item, &boxes).unwrap();
        let size = Size { width: length(400.0), height: auto() };
        let column =
            Style { display: Display::Flex, flex_direction: FlexDirection::Column, size, ..Default::default() };
        let column = tree.new_with_children(column, &[item]).unwrap();
        tree.compute_layout(column, Size::MAX_CONTENT).unwrap();
        let size = tree.layout(item).unwrap().size;
        (size.width, size.height)
    };
    assert_eq!(height(Dimension::max_content()), (450.0, 20.0));
    assert_eq!(height(Dimension::min_content()), (150.0, 60.0));
    assert_eq!(height(Dimension::fit_content()), (400.0, 40.0));
    assert_eq!(height(auto()), (400.0, 40.0));
}

/// The tracks of a grid at its min- or max-content width take an item's minimum contribution, and
/// at its max-content width grow to their limits: Chrome 159 has no "limited" contributions there.
#[test]
fn a_min_width_of_zero_holds_no_track_of_a_content_sized_grid() {
    let widths = |width: Dimension, columns: Vec<GridTemplateComponent<String>>, span: u16, min: Dimension| {
        let mut tree: TaffyTree<()> = TaffyTree::new();
        let content = tree.new_leaf(Style { size: px(100.0, 30.0), ..Default::default() }).unwrap();
        let min_size = Size { width: min, height: auto() };
        let grid_column = Line { start: line(1), end: taffy::prelude::span(span) };
        let item = Style { display: Display::Block, min_size, grid_column, ..Default::default() };
        let item = tree.new_with_children(item, &[content]).unwrap();
        let marks = [1, 2].map(|column| {
            let style = Style { grid_row: line(2), grid_column: line(column), ..Default::default() };
            tree.new_leaf(style).unwrap()
        });
        let size = Size { width, height: auto() };
        let grid = Style { display: Display::Grid, size, grid_template_columns: columns, ..Default::default() };
        let grid = tree.new_with_children(grid, &[item, marks[0], marks[1]]).unwrap();
        let parent = Style { display: Display::Block, size: px(600.0, 500.0), ..Default::default() };
        let parent = tree.new_with_children(parent, &[grid]).unwrap();
        tree.compute_layout(parent, Size::MAX_CONTENT).unwrap();
        marks.map(|mark| tree.layout(mark).unwrap().size.width)
    };
    let twenty = || length(20.0);
    let sixty = || minmax(length(20.0), length(60.0));
    for span in [1, 2] {
        let min = Dimension::min_content();
        assert_eq!(widths(min, vec![auto(), twenty()], span, zero()), [0.0, 20.0], "span {span}");
        let max = Dimension::max_content();
        assert_eq!(widths(max, vec![fit_content(length(40.0)), twenty()], span, zero()), [40.0, 20.0], "span {span}");
    }
    let min = Dimension::min_content();
    assert_eq!(widths(min, vec![auto(), twenty()], 2, length(30.0)), [10.0, 20.0]);
    assert_eq!(widths(min, vec![auto(), twenty()], 2, auto()), [80.0, 20.0]);
    let max = Dimension::max_content();
    assert_eq!(widths(max, vec![auto(), twenty()], 2, zero()), [80.0, 20.0]);
    assert_eq!(widths(max, vec![fit_content(length(40.0)), sixty()], 2, zero()), [40.0, 60.0]);
    assert_eq!(widths(max, vec![fit_content(length(40.0)), sixty()], 2, auto()), [80.0, 60.0]);
}
