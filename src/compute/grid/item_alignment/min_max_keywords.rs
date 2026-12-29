//! RINCH (rinch #1275): a grid item's `min-*`/`max-*` sizing keywords (`min-content`,
//! `max-content`, `fit-content`, `stretch`), resolved where the grid sizes the item into its area.
use super::GridItemSizing;
use crate::compute::common::sizing_keyword::resolve_min_max_keyword;
use crate::geometry::Size;
use crate::style::AvailableSpace;
use crate::tree::NodeId;
use crate::{AbsoluteAxis, Dimension, LayoutGridContainer};

/// An item's `min-width`/`max-width` sizing keywords, resolved into its min and max size: the
/// item measured under that constraint, or its room (its grid area less its margins) for
/// `fit-content` and `stretch`. A min size is never under the item's padding and border.
#[inline(never)]
pub(super) fn resolve_width_keywords(
    tree: &mut impl LayoutGridContainer,
    node: NodeId,
    (min_style, max_style): (Size<Dimension>, Size<Dimension>),
    (grid_area_size, item_room): (Size<f32>, Size<f32>),
    padding_border_width: f32,
    (mut min_size, mut max_size): (Size<Option<f32>>, Size<Option<f32>>),
) -> (Size<Option<f32>>, Size<Option<f32>>) {
    let resolve = |tree: &mut _, style| {
        resolve_min_max_keyword(
            tree,
            node,
            style,
            AbsoluteAxis::Horizontal,
            Size::NONE,
            grid_area_size.map(Some),
            item_room.map(AvailableSpace::Definite),
            Some(item_room.width),
        )
    };
    if min_style.width.is_sizing_keyword() {
        min_size.width = Some(resolve(tree, min_style.width).unwrap_or(0.0).max(padding_border_width));
    }
    if max_style.width.is_sizing_keyword() {
        max_size.width = resolve(tree, max_style.width);
    }
    (min_size, max_size)
}

/// RINCH (rinch #1275): an item's `min-height`/`max-height` sizing keywords, resolved into its
/// min and max size once its `width` is known: a content keyword is its content's height at that
/// width, `stretch` its area less its margins. Where the item has no height of its own or from
/// a stretch, it is laid out at its content's height, which a content keyword is anyway, so it is
/// not measured for one, unless its max height can hold it under that (rinch #3857).
#[inline(never)]
pub(super) fn resolve_height_keywords(
    tree: &mut impl LayoutGridContainer,
    node: NodeId,
    item: &GridItemSizing,
    width: Option<f32>,
    height: Option<f32>,
    (min_style, max_style): (Size<Dimension>, Size<Dimension>),
    (mut min_size, mut max_size): (Size<Option<f32>>, Size<Option<f32>>),
) -> (Size<Option<f32>>, Size<Option<f32>>) {
    let resolve = |tree: &mut _, style: Dimension| {
        if height.is_none() && !style.is_stretch() && item.max_size.height.is_none() {
            return None;
        }
        resolve_min_max_keyword(
            tree,
            node,
            style,
            AbsoluteAxis::Vertical,
            Size { width, height: None },
            item.grid_area_size.map(Some),
            item.item_room.map(AvailableSpace::Definite),
            Some(item.item_room.height),
        )
    };
    if min_style.height.is_sizing_keyword() {
        let padding_border = item.padding.vertical_axis_sum() + item.border.vertical_axis_sum();
        min_size.height = Some(resolve(tree, min_style.height).unwrap_or(0.0).max(padding_border));
    }
    if max_style.height.is_sizing_keyword() {
        max_size.height = resolve(tree, max_style.height);
    }
    (min_size, max_size)
}
