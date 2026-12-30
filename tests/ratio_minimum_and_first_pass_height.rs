//! A min cross size through an item's ratio, the height a grid keeps from its first pass
//! (rinch #3998), and a `min-height: stretch` in a row without a height (rinch #3970).
//!
//! Every number is Chrome 159's for the same boxes.
#![cfg(all(feature = "block_layout", feature = "flexbox", feature = "grid"))]

use taffy::prelude::*;

fn px(width: f32, height: f32) -> Size<Dimension> {
    Size { width: length(width), height: length(height) }
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.01
}

/// An empty `aspect-ratio: 16/9; min-height: 50px` item is 88.9 wide by its content, which is what
/// it shrinks from and its automatic minimum.
#[test]
fn a_min_height_gives_a_ratio_item_a_width() {
    let width = |position: Position, item: Style, beside: Option<f32>| {
        let mut tree: TaffyTree<()> = TaffyTree::new();
        let ratio = Style { aspect_ratio: Some(16.0 / 9.0), ..item };
        let min_size = Size { height: length(50.0), ..ratio.min_size };
        let item = tree.new_leaf(Style { min_size, ..ratio }).unwrap();
        let mut children = vec![item];
        if let Some(flex_shrink) = beside {
            children.push(tree.new_leaf(Style { size: px(290.0, 10.0), flex_shrink, ..Default::default() }).unwrap());
        }
        let size = Size { width: length(300.0), height: auto() };
        let row =
            tree.new_with_children(Style { display: Display::Flex, position, size, ..Default::default() }, &children);
        let block = Style { display: Display::Block, size: px(800.0, 600.0), ..Default::default() };
        let root = tree.new_with_children(block, &[row.unwrap()]).unwrap();
        tree.disable_rounding();
        tree.compute_layout(root, Size::MAX_CONTENT).unwrap();
        let size = tree.layout(item).unwrap().size;
        assert!(close(size.height, 50.0));
        size.width
    };
    let zero_min = || Style { min_size: Size { width: zero(), height: auto() }, ..Default::default() };
    for position in [Position::Relative, Position::Absolute] {
        assert!(close(width(position, Style::default(), None), 88.888));
        assert!(close(width(position, Style::default(), Some(1.0)), 88.888), "its automatic minimum");
        assert!(close(width(position, zero_min(), Some(1.0)), 70.38), "shrunk from its content width");
        let grows = Style { flex_grow: 1.0, flex_basis: length(0.0), ..Default::default() };
        assert!(close(width(position, grows, Some(0.0)), 88.888), "its automatic minimum over a basis of 0");
        let max = Style { max_size: Size { width: length(60.0), height: auto() }, ..Default::default() };
        assert!(close(width(position, max, Some(1.0)), 60.0));
    }
}

/// A card in `1fr` columns with a stretched ratio item beside text: the text wraps in the first pass
/// to 120, which gives the item 240 and its column 285. The row keeps the 120.
#[test]
fn a_grid_keeps_the_height_its_columns_were_sized_again_for() {
    let mut tree: TaffyTree<()> = TaffyTree::new();
    let mut wrapping = |width: f32, count: usize, style: Style| {
        let word = Style { size: px(width, 20.0), flex_shrink: 0.0, ..Default::default() };
        let words: Vec<_> = (0..count).map(|_| tree.new_leaf(word.clone()).unwrap()).collect();
        let align_content = Some(AlignContent::START);
        let style = Style { display: Display::Flex, flex_wrap: FlexWrap::Wrap, align_content, ..style };
        tree.new_with_children(style, &words).unwrap()
    };
    let min_size = Size { width: zero(), height: auto() };
    let text = wrapping(45.0, 6, Style { flex_grow: 1.0, flex_basis: length(0.0), min_size, ..Default::default() });
    let other = wrapping(40.0, 2, Style::default());
    let style = Style { aspect_ratio: Some(2.0), flex_basis: length(100.0), flex_shrink: 0.0, ..Default::default() };
    let ratio = tree.new_leaf(style).unwrap();
    let card = tree.new_with_children(Style { display: Display::Flex, ..Default::default() }, &[ratio, text]).unwrap();
    let grid = Style {
        display: Display::Grid,
        size: Size { width: length(420.0), height: auto() },
        grid_template_columns: vec![fr(1.0), fr(1.0), fr(1.0)],
        ..Default::default()
    };
    let grid = tree.new_with_children(grid, &[card, other]).unwrap();
    tree.compute_layout(grid, Size::MAX_CONTENT).unwrap();
    let size = |node| tree.layout(node).unwrap().size;
    assert_eq!(size(grid), Size { width: 420.0, height: 120.0 });
    assert_eq!(size(card), Size { width: 285.0, height: 120.0 });
    assert_eq!(size(ratio), Size { width: 240.0, height: 120.0 });
}

/// In a row without a height, `min-height: stretch` is the line's height less the margins.
#[test]
fn a_stretched_min_height_is_the_lines() {
    let item = |style: Style| {
        let mut tree: TaffyTree<()> = TaffyTree::new();
        let line = tree.new_leaf(Style { size: px(20.0, 44.0), ..Default::default() }).unwrap();
        let min_size = Size { width: auto(), height: Dimension::stretch() };
        let item = tree.new_leaf(Style { min_size, ..style }).unwrap();
        let align_items = Some(AlignItems::CENTER);
        let row = Style { display: Display::Flex, align_items, ..Default::default() };
        let row = tree.new_with_children(row, &[line, item]).unwrap();
        tree.compute_layout(row, Size::MAX_CONTENT).unwrap();
        assert_eq!(tree.layout(row).unwrap().size.height, 44.0);
        let layout = tree.layout(item).unwrap();
        (layout.location.y, layout.size.height)
    };
    assert_eq!(item(Style::default()), (0.0, 44.0));
    assert_eq!(
        item(Style { max_size: Size { width: auto(), height: length(20.0) }, ..Default::default() }),
        (0.0, 44.0)
    );
    let margin = Rect { left: zero(), right: zero(), top: length(4.0), bottom: length(6.0) };
    assert_eq!(
        item(Style { margin, size: Size { width: auto(), height: length(20.0) }, ..Default::default() }),
        (4.0, 34.0)
    );
}

/// An absolute row without a height is laid out at the one it measured, which its items' percentages
/// do not resolve against: `min-height: 50%` gives an empty ratio item no width.
#[test]
fn a_percentage_min_height_is_not_of_the_rows_content_height() {
    let mut tree: TaffyTree<()> = TaffyTree::new();
    let min_size = Size { width: auto(), height: percent(0.5) };
    let item = tree.new_leaf(Style { aspect_ratio: Some(16.0 / 9.0), min_size, ..Default::default() }).unwrap();
    let beside = tree.new_leaf(Style { size: px(50.0, 24.0), ..Default::default() }).unwrap();
    let size = Size { width: length(300.0), height: auto() };
    let row = Style { display: Display::Flex, position: Position::Absolute, size, ..Default::default() };
    let row = tree.new_with_children(row, &[item, beside]).unwrap();
    let block = Style { display: Display::Block, size: px(500.0, 400.0), ..Default::default() };
    let root = tree.new_with_children(block, &[row]).unwrap();
    tree.compute_layout(root, Size::MAX_CONTENT).unwrap();
    assert_eq!(tree.layout(row).unwrap().size, Size { width: 300.0, height: 24.0 });
    assert_eq!(tree.layout(item).unwrap().size, Size { width: 0.0, height: 24.0 });
}
