//! RINCH (rinch #3944): which of a grid's items have a width that depends on their row's height.
//!
//! Such an item's contribution to its columns, taken while the rows had no height yet, is not
//! final. Chrome 159 then sizes the tracks of the grid again, at the grid's own height by now, so
//! that rows that are more than a `max-height` shrink to it. The rows of a grid without such an
//! item stay as its content made them, and overflow it.
//!
//! The rule was found by measuring Chrome. A width depends on the row's height where
//!   - the item, or a box in it, has an aspect ratio, or is a picture or the like;
//!   - its height comes from the row: it is stretched, or has a percentage or `stretch` height, min
//!     height or max height, and so has every box between it and the grid; and
//!   - its width does not come from a length of its own, or of one of those boxes (a picture's
//!     counts all the same), nor from columns that ask nothing of the item.
use super::container::{grid_setup, Grid};
use super::types::{GridItem, GridTrack};
use crate::geometry::{AbstractAxis, Line, Size};
use crate::style::{AlignSelf, ChildStretch, Dimension, Position};
use crate::style_helpers::TaffyMaxContent;
use crate::tree::{LayoutInput, LayoutPartialTreeExt, NodeId, RequestedAxis, RunMode, SizingMode};
use crate::{BoxGenerationMode, CompactLength, CoreStyle, GridContainerStyle, GridItemStyle, LayoutGridContainer};

/// Whether the width of any item, as measured for the grid's columns, depends on the height of its
/// row. `width_is_known`: whether the grid's width is, and not what is being measured, when a flexible
/// column is as wide as what is in it.
#[inline(never)]
pub(super) fn any_item_width_depends_on_row<Tree: LayoutGridContainer>(
    tree: &mut Tree,
    grid: &Grid<Tree::CustomIdent>,
    width_is_known: bool,
) -> bool {
    grid.items.iter().any(|item| {
        // The height of a row of a fixed size was known when the item was measured
        spans_unfixed_track(tree, item, &grid.rows, AbstractAxis::Block)
            && (columns_measure_item(item, &grid.columns) || (!width_is_known && item.crosses_flexible_column))
            && width_depends_on_height(tree, item.node, item.align_self == AlignSelf::STRETCH)
    })
}

/// Whether an item spans a track that is not of a length
fn spans_unfixed_track<Tree: LayoutGridContainer>(
    tree: &Tree,
    item: &GridItem,
    tracks: &[GridTrack],
    axis: AbstractAxis,
) -> bool {
    tracks[item.track_range_excluding_lines(axis)].iter().any(|track| {
        let min = track.min_track_sizing_function.definite_value(None, |val, basis| tree.calc(val, basis));
        let max = track.max_track_sizing_function.definite_value(None, |val, basis| tree.calc(val, basis));
        min.is_none() || max.is_none()
    })
}

/// Whether the columns of a grid of a known width are sized by what is in the item: not by its
/// `min-width` alone, as `1fr` ones are where it has one or is a scroll container
fn columns_measure_item(item: &GridItem, columns: &[GridTrack]) -> bool {
    let columns = &columns[item.track_range_excluding_lines(AbstractAxis::Inline)];
    let has_content_minimum = item.min_size.width.is_auto()
        && !item.overflow.x.is_scroll_container()
        && (columns.len() == 1 || !item.crosses_flexible_column);
    columns.iter().any(|column| {
        column.max_track_sizing_function.is_intrinsic()
            || column.min_track_sizing_function.is_min_or_max_content()
            || (column.min_track_sizing_function.is_auto() && has_content_minimum)
    })
}

/// Whether the width of a box depends on the height of its containing block, which comes from the
/// row. `is_stretched`: whether its parent stretches it to that height if its own is `auto`.
#[inline(never)]
fn width_depends_on_height<Tree: LayoutGridContainer>(tree: &mut Tree, node: NodeId, is_stretched: bool) -> bool {
    let style = tree.get_grid_child_style(node);
    // An image, canvas or video: its ratio is not in its style
    let is_replaced = style.normal_aligns_as_start();
    let (size, margin) = (style.size(), style.margin());
    let from_parent = |size: Dimension| size.into_raw().uses_percentage() || (size.is_stretch() && !is_replaced);
    let height_is_from_parent = from_parent(size.height)
        || from_parent(style.min_size().height)
        || from_parent(style.max_size().height)
        || (is_stretched && size.height.is_auto() && !margin.top.is_auto() && !margin.bottom.is_auto());
    if !height_is_from_parent {
        return false;
    }
    if is_replaced {
        return true;
    }
    if size.width.into_raw().tag() == CompactLength::LENGTH_TAG {
        return false;
    }
    if style.aspect_ratio().is_some() {
        return true;
    }
    let child_stretch = style.child_stretch();
    drop(style);
    // An inline box is on a line: not stretched, but its percentages are of this box
    if tree.inline_boxes(node).into_iter().any(|inline_box| width_depends_on_height(tree, inline_box, false)) {
        return true;
    }
    if tree.child_count(node) == 0 {
        return false;
    }
    match child_stretch {
        ChildStretch::Grid => grid_width_depends_on_height(tree, node),
        ChildStretch::Line => any_child_width_depends_on_height(tree, node, true),
        ChildStretch::None => any_child_width_depends_on_height(tree, node, false),
    }
}

/// [`width_depends_on_height`] for the children of a box that is not a grid. `stretches`: whether it
/// is a flex container that stretches them to its height.
fn any_child_width_depends_on_height<Tree: LayoutGridContainer>(
    tree: &mut Tree,
    node: NodeId,
    stretches: bool,
) -> bool {
    let align_items = tree.get_grid_container_style(node).align_items();
    (0..tree.child_count(node)).any(|index| {
        let child = tree.get_child_id(node, index);
        let style = tree.get_grid_child_style(child);
        if style.box_generation_mode() == BoxGenerationMode::None || style.position() == Position::Absolute {
            return false;
        }
        let is_stretched =
            stretches && style.align_self().or(align_items).unwrap_or(AlignSelf::STRETCH) == AlignSelf::STRETCH;
        drop(style);
        width_depends_on_height(tree, child, is_stretched)
    })
}

/// [`width_depends_on_height`] for the items of a grid that is itself an item, measured with no
/// width. The cells of a table do not count.
fn grid_width_depends_on_height<Tree: LayoutGridContainer>(tree: &mut Tree, node: NodeId) -> bool {
    if tree.get_grid_container_style(node).table_rows().is_some() {
        return false;
    }
    let inputs = LayoutInput {
        run_mode: RunMode::PerformLayout,
        sizing_mode: SizingMode::InherentSize,
        axis: RequestedAxis::Horizontal,
        known_dimensions: Size::NONE,
        known_dimensions_are_definite: Size { width: true, height: true },
        parent_size: Size::NONE,
        available_space: Size::MAX_CONTENT,
        vertical_margins_are_collapsible: Line::FALSE,
        known_height_is_outer: false,
        parent_applies_height_styles: false,
        block_stretch_ignores_margins: Line::FALSE,
    };
    // Only places the items: nothing is measured
    let Ok(grid) = grid_setup(tree, node, &inputs) else { return false };
    grid.items.iter().any(|item| {
        spans_unfixed_track(tree, item, &grid.columns, AbstractAxis::Inline)
            && width_depends_on_height(tree, item.node, item.align_self == AlignSelf::STRETCH)
    })
}
