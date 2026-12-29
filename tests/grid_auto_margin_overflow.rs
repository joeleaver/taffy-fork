//! A grid item with an auto margin is not aligned in that margin's axis, with room left for the margin
//! or not: larger than its area, it starts at the area's start (css-grid-1 §10.2, Chrome 159). `center`
//! and `end` put it before the area, where a scroll container cannot scroll to (rinch #3857).
#![cfg(feature = "grid")]

use taffy::prelude::*;
use taffy::Direction;

/// A 300px by 240px item in a 260px by 200px grid, each min size its area's: where it is.
fn item_at(alignment: AlignItems, margin: Rect<LengthPercentageAuto>, direction: Direction) -> (f32, f32) {
    let mut tree: TaffyTree<()> = TaffyTree::new();
    let size = Size { width: length(300.0), height: length(240.0) };
    let content = tree.new_leaf(Style { size, ..Default::default() }).unwrap();
    let min_size = Size { width: percent(1.0), height: percent(1.0) };
    let item = tree.new_with_children(Style { min_size, margin, ..Default::default() }, &[content]).unwrap();
    let grid = Style {
        display: Display::Grid,
        direction,
        size: Size { width: length(260.0), height: length(200.0) },
        align_items: Some(alignment),
        justify_items: Some(alignment),
        ..Default::default()
    };
    let root = tree.new_with_children(grid, &[item]).unwrap();
    tree.compute_layout(root, Size::MAX_CONTENT).unwrap();
    let at = tree.unrounded_layout(item).location;
    (at.x, at.y)
}

#[test]
fn an_overflowing_item_with_auto_margins_starts_at_its_areas_start() {
    let across = Rect { left: auto(), right: auto(), top: zero(), bottom: zero() };
    let down = Rect { left: zero(), right: zero(), top: auto(), bottom: auto() };
    let before = Rect { left: auto(), right: zero(), top: auto(), bottom: zero() };
    for (alignment, x, y) in [(AlignItems::CENTER, -20.0, -20.0), (AlignItems::END, -40.0, -40.0)] {
        assert_eq!(item_at(alignment, Rect::auto(), Direction::Ltr), (0.0, 0.0), "{alignment:?}, all auto");
        assert_eq!(item_at(alignment, before, Direction::Ltr), (0.0, 0.0), "{alignment:?}, left and top auto");
        assert_eq!(item_at(alignment, across, Direction::Ltr), (0.0, y), "{alignment:?}, left and right auto");
        assert_eq!(item_at(alignment, down, Direction::Ltr), (x, 0.0), "{alignment:?}, top and bottom auto");
        // The start of a right-to-left grid is its right.
        assert_eq!(item_at(alignment, Rect::auto(), Direction::Rtl), (-40.0, 0.0), "{alignment:?}, right to left");
    }
}
