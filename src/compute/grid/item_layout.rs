//! The final layout of the grid's items (step 9 of [`super::compute_grid_layout`]): each in-flow
//! item laid out in its grid area, then the hidden and absolutely positioned children, and the
//! container's output.
//!
//! RINCH (#3177): the item layouts are on the recursion path, so what is found before each (an
//! absolutely positioned child's grid area) and after them all (the baseline, the overflow) is in
//! helpers that return before the recursive calls.
use super::container::Grid;
use super::container_size::ContainerSize;
use super::item_alignment::align_and_position_item;
use super::types::{GridItem, GridTrack};
use super::OriginZeroLine;
#[cfg(feature = "detailed_layout_info")]
use super::{DetailedGridInfo, DetailedGridItemsInfo, DetailedGridTracksInfo};
use crate::geometry::{InBothAbsAxis, Line, Rect, Size};
use crate::style::{Position, TableRows};
use crate::style_helpers::TaffyMaxContent;
use crate::tree::{Baselines, Layout, LayoutOutput, LayoutPartialTreeExt, NodeId, SizingMode};
use crate::util::sys::{f32_max, f32_min};
use crate::{BoxGenerationMode, CoreStyle, GridItemStyle, LayoutGridContainer};

/// Step 9: size, align and position the grid's items, and its hidden and absolutely positioned
/// children; returns the container's output
#[inline(never)]
pub(super) fn position_children<Tree: LayoutGridContainer>(
    tree: &mut Tree,
    node: NodeId,
    grid: &mut Grid<Tree::CustomIdent>,
    container: &ContainerSize,
) -> LayoutOutput {
    // 9. Size, Align, and Position Grid Items

    #[cfg_attr(not(feature = "content_size"), allow(unused_mut))]
    let mut item_overflow_rect = Rect::ZERO;
    #[cfg_attr(not(feature = "content_size"), allow(unused_mut, unused))]
    let mut absolute_overflow_rect = Rect::ZERO;

    // Sort items back into original order to allow them to be matched up with styles
    grid.items.sort_by_key(|item| item.source_order);

    let container_alignment_styles = InBothAbsAxis { horizontal: grid.justify_items, vertical: grid.align_items };
    let Grid { direction, border, ref columns, ref rows, ref mut items, .. } = *grid;
    let container_border_box = container.border_box;
    #[cfg(feature = "content_size")]
    let is_scroll_container = grid.is_scroll_container;

    // Position in-flow children (stored in items vector)
    for (index, item) in items.iter_mut().enumerate() {
        // Tracks are stored in logical order. In RTL the physical offsets are assigned
        // right-to-left, so an item's physical left edge is derived from its logical end
        // line and its physical right edge from its logical start line.
        let grid_area = Rect {
            top: rows[item.row_indexes.start as usize + 1].offset,
            bottom: rows[item.row_indexes.end as usize].offset,
            left: if direction.is_rtl() {
                columns[item.column_indexes.end as usize - 1].offset
            } else {
                columns[item.column_indexes.start as usize + 1].offset
            },
            right: if direction.is_rtl() {
                columns[item.column_indexes.start as usize].offset
            } else {
                columns[item.column_indexes.end as usize].offset
            },
        };
        let placed = align_and_position_item(
            tree,
            item.node,
            index as u32,
            grid_area,
            container_alignment_styles,
            item.baseline_shim,
            direction,
            container_border_box.width,
            border,
            #[cfg(feature = "content_size")]
            is_scroll_container,
        );
        item.y_position = placed.y;
        item.height = placed.height;
        if item.table_row_baseline {
            item.baseline = placed.first_baseline;
        }
        item.bottom_inset = placed.bottom_inset;

        #[cfg(feature = "content_size")]
        {
            item_overflow_rect = item_overflow_rect.union(placed.overflow);
        }
    }

    // Position hidden and absolutely positioned children
    let mut order = items.len() as u32;
    (0..tree.child_count(node)).for_each(|index| {
        let child = tree.get_child_id(node, index);
        match out_of_flow_child(tree, child, grid, container) {
            OutOfFlowChild::InFlow => {}
            // Position hidden child
            OutOfFlowChild::Hidden => {
                tree.set_unrounded_layout(child, &Layout::with_order(order));
                tree.perform_child_layout(
                    child,
                    Size::NONE,
                    Size::NONE,
                    Size::MAX_CONTENT,
                    SizingMode::InherentSize,
                    Line::FALSE,
                );
                order += 1;
            }
            // Position absolutely positioned child
            OutOfFlowChild::Absolute(grid_area) => {
                // TODO: Baseline alignment support for absolutely positioned items (should check if is actually specified)
                #[cfg_attr(not(feature = "content_size"), allow(unused_variables))]
                let placed = align_and_position_item(
                    tree,
                    child,
                    order,
                    grid_area,
                    container_alignment_styles,
                    0.0,
                    grid.direction,
                    container.border_box.width,
                    grid.border,
                    #[cfg(feature = "content_size")]
                    grid.is_scroll_container,
                );
                #[cfg(feature = "content_size")]
                {
                    absolute_overflow_rect = absolute_overflow_rect.union(placed.overflow);
                }

                order += 1;
            }
        }
    });

    grid_output(tree, node, grid, container, item_overflow_rect, absolute_overflow_rect)
}

/// What kind of child a child of the grid is, for [`position_children`]: an absolutely
/// positioned child carries its grid area
enum OutOfFlowChild {
    /// An in-flow item (positioned with the items)
    InFlow,
    /// A child that generates no box
    Hidden,
    /// An absolutely positioned child, and its grid area
    Absolute(Rect<f32>),
}

/// Whether a child is hidden, absolutely positioned (and then its grid area) or in flow
#[inline(never)]
fn out_of_flow_child<Tree: LayoutGridContainer>(
    tree: &Tree,
    child: NodeId,
    grid: &Grid<Tree::CustomIdent>,
    container: &ContainerSize,
) -> OutOfFlowChild {
    let child_style = tree.get_grid_child_style(child);

    if child_style.box_generation_mode() == BoxGenerationMode::None {
        return OutOfFlowChild::Hidden;
    }
    if child_style.position() != Position::Absolute {
        return OutOfFlowChild::InFlow;
    }
    let Grid {
        ref name_resolver,
        final_col_counts,
        final_row_counts,
        direction,
        border,
        scrollbar_gutter,
        ref columns,
        ref rows,
        ..
    } = *grid;
    let container_border_box = container.border_box;
    // Convert grid-col-{start/end} into Option's of indexes into the columns vector
    // The Option is None if the style property is Auto and an unresolvable Span
    let maybe_col_indexes = name_resolver
        .resolve_column_names(&child_style.grid_column())
        .into_origin_zero(final_col_counts.explicit)
        .resolve_absolutely_positioned_grid_tracks()
        .map(|maybe_grid_line| {
            maybe_grid_line.and_then(|line: OriginZeroLine| line.try_into_track_vec_index(final_col_counts))
        });
    // Convert grid-row-{start/end} into Option's of indexes into the row vector
    // The Option is None if the style property is Auto and an unresolvable Span
    let maybe_row_indexes = name_resolver
        .resolve_row_names(&child_style.grid_row())
        .into_origin_zero(final_row_counts.explicit)
        .resolve_absolutely_positioned_grid_tracks()
        .map(|maybe_grid_line| {
            maybe_grid_line.and_then(|line: OriginZeroLine| line.try_into_track_vec_index(final_row_counts))
        });

    // Content alignment (align-content/justify-content) may distribute free space before, between,
    // or after tracks. Grid lines used by absolutely positioned items resolve to the edges of the
    // tracks adjacent to the line rather than to the raw gutter offset:
    //   - As a start edge, a line resolves to the start of the track that follows it
    //   - As an end edge, a line resolves to the end of the track that precedes it
    /// Resolve a grid line (by track vector index) used as a start edge to a position
    fn line_as_start_edge(tracks: &[GridTrack], index: usize) -> f32 {
        tracks.get(index + 1).unwrap_or(&tracks[index]).offset
    }
    /// Resolve a grid line (by track vector index) used as an end edge to a position
    fn line_as_end_edge(tracks: &[GridTrack], index: usize) -> f32 {
        if index == 0 {
            tracks.get(1).unwrap_or(&tracks[0]).offset
        } else {
            tracks[index].offset
        }
    }
    // In RTL, tracks remain in logical order but physical offsets are assigned
    // right-to-left: a line used as an inline-start edge resolves to the physical
    // *right* edge of the track that follows it (its gutter's offset), and a line
    // used as an inline-end edge resolves to the physical *left* edge (offset) of
    // the track that precedes it.
    /// Resolve a grid line used as an inline-start edge to a physical right x-position (RTL)
    fn rtl_line_as_start_edge(tracks: &[GridTrack], index: usize) -> f32 {
        if tracks.len() > index + 1 {
            // The gutter's offset is the physical right edge of the track that follows the line
            tracks[index].offset
        } else if index == 0 {
            tracks[0].offset
        } else {
            // No track follows the line: resolve to the line itself, which is the physical
            // left edge of the track that precedes it (the trailing gutter is assigned its
            // offset before any alignment offset is applied, so it cannot be used here)
            tracks[index - 1].offset
        }
    }
    /// Resolve a grid line used as an inline-end edge to a physical left x-position (RTL)
    fn rtl_line_as_end_edge(tracks: &[GridTrack], index: usize) -> f32 {
        if index == 0 {
            tracks[0].offset
        } else {
            tracks[index - 1].offset
        }
    }

    // In RTL the item's physical left edge derives from its logical end line and its
    // physical right edge from its logical start line.
    let (grid_area_left, grid_area_right) = if direction.is_rtl() {
        (
            maybe_col_indexes
                .end
                .map(|index| rtl_line_as_end_edge(columns, index))
                .unwrap_or(border.left + scrollbar_gutter.x),
            maybe_col_indexes
                .start
                .map(|index| rtl_line_as_start_edge(columns, index))
                .unwrap_or(container_border_box.width - border.right),
        )
    } else {
        (
            maybe_col_indexes.start.map(|index| line_as_start_edge(columns, index)).unwrap_or(border.left),
            maybe_col_indexes
                .end
                .map(|index| line_as_end_edge(columns, index))
                .unwrap_or(container_border_box.width - border.right - scrollbar_gutter.x),
        )
    };

    let grid_area = Rect {
        top: maybe_row_indexes.start.map(|index| line_as_start_edge(rows, index)).unwrap_or(border.top),
        bottom: maybe_row_indexes
            .end
            .map(|index| line_as_end_edge(rows, index))
            .unwrap_or(container_border_box.height - border.bottom - scrollbar_gutter.y),
        left: grid_area_left,
        right: grid_area_right,
    };
    OutOfFlowChild::Absolute(grid_area)
}

/// The container's output once its children are laid out: its size, its first baseline and its
/// scrollable overflow (and, with `detailed_layout_info`, the grid's details)
#[inline(never)]
fn grid_output<Tree: LayoutGridContainer>(
    tree: &mut Tree,
    node: NodeId,
    grid: &mut Grid<Tree::CustomIdent>,
    container: &ContainerSize,
    item_overflow_rect: Rect<f32>,
    absolute_overflow_rect: Rect<f32>,
) -> LayoutOutput {
    let container_border_box = container.border_box;
    #[cfg(feature = "content_size")]
    let Grid { direction, padding, is_scroll_container, .. } = *grid;
    let contain = grid.contain;
    let table_baseline = grid.table_rows.as_ref().and_then(|table| {
        table_first_baseline(table, &grid.items, &grid.rows, grid.final_row_counts.negative_implicit as usize)
    });

    #[cfg(feature = "detailed_layout_info")]
    {
        let Grid {
            ref mut name_resolver,
            ref mut detailed_row_line_names,
            ref mut detailed_column_line_names,
            final_row_counts,
            final_col_counts,
            ref mut rows,
            ref mut columns,
            ref items,
            ..
        } = *grid;
        name_resolver.populate_detailed_line_resolvers(detailed_row_line_names, detailed_column_line_names);

        // Set detailed grid information
        tree.set_detailed_grid_info(
            node,
            DetailedGridInfo {
                rows: DetailedGridTracksInfo::from_grid_tracks_and_track_count(
                    final_row_counts,
                    core::mem::take(rows),
                    core::mem::take(detailed_row_line_names),
                ),
                columns: DetailedGridTracksInfo::from_grid_tracks_and_track_count(
                    final_col_counts,
                    core::mem::take(columns),
                    core::mem::take(detailed_column_line_names),
                ),
                items: items.iter().map(DetailedGridItemsInfo::from_grid_item).collect(),
            },
        );
    }
    let items = &mut grid.items;

    // If there are no in-flow items then return the container size and the overflow
    // contributed by absolutely positioned children (no baseline)
    if items.is_empty() {
        #[cfg(feature = "content_size")]
        {
            let mut overflow_rect = item_overflow_rect;
            if is_scroll_container {
                overflow_rect.right += if direction.is_rtl() { padding.left } else { padding.right };
                overflow_rect.bottom += padding.bottom;
            }
            return LayoutOutput::from_sizes(container_border_box, overflow_rect.union(absolute_overflow_rect));
        }
        #[cfg(not(feature = "content_size"))]
        return LayoutOutput::from_outer_size(container_border_box);
    }

    // Determine the grid container baseline(s) (currently we only compute the first baseline)
    // Layout containment suppresses the box's baseline for baseline-alignment purposes
    let grid_container_baseline: Option<f32> = if contain.suppresses_baseline() {
        None
    } else if grid.table_rows.is_some() {
        table_baseline
    } else {
        // Sort items by row start position so that we can iterate items in groups which are in the same row
        items.sort_by_key(|item| item.row_indexes.start);

        // Get the row index of the first row containing items
        let first_row = items[0].row_indexes.start;

        // Create a slice of all of the items start in this row (taking advantage of the fact that we have just sorted the array)
        let first_row_items = &items[0..].split(|item| item.row_indexes.start != first_row).next().unwrap();

        // Check if any items in *this row* participate in baseline alignment
        // (items with an auto block-axis margin do not participate: https://www.w3.org/TR/css-align-3/#baseline-align-self)
        let item = first_row_items
            .iter()
            .find(|item| item.participates_in_baseline_alignment())
            .unwrap_or(&first_row_items[0]);

        Some(item.y_position + item.baseline.unwrap_or(item.height))
    };

    // A scroll container's own padding at the end of the content is part of its scrollable
    // overflow region, so it is included in the in-flow overflow rect. Boxes that are not
    // scroll containers do not extend their overflow region by their own padding.
    #[cfg(feature = "content_size")]
    let scrollable_overflow_rect = {
        let mut overflow_rect = item_overflow_rect;
        if is_scroll_container {
            overflow_rect.right += if direction.is_rtl() { padding.left } else { padding.right };
            overflow_rect.bottom += padding.bottom;
        }
        overflow_rect.union(absolute_overflow_rect)
    };
    #[cfg(not(feature = "content_size"))]
    let scrollable_overflow_rect = item_overflow_rect;

    LayoutOutput::from_sizes_and_baselines(
        container_border_box,
        scrollable_overflow_rect,
        Baselines::from_first(grid_container_baseline),
    )
}

/// RINCH (rinch #3857): a table's first baseline: its first row's, its captions, above or below its
/// table box, passed over. A row has the baseline its cells are aligned on, the lowest of theirs
/// ([`crate::Style::table_row_baseline`]), or else the bottom of its cells' content: the row's own less
/// the smallest bottom padding and border of its cells. One without a cell has its top, whatever its
/// height (rinch #3970): under a 20px caption it is at 20. A table of captions alone has none, and takes its wrapper's bottom (all Chrome 159's).
///
/// `negative_implicit` is the number of row tracks before the first grid line.
#[inline(never)]
fn table_first_baseline(
    table: &TableRows,
    items: &[GridItem],
    rows: &[GridTrack],
    negative_implicit: usize,
) -> Option<f32> {
    // Track `2k + 1` is row `k`
    let (first_row, track) = rows
        .iter()
        .skip(1)
        .step_by(2)
        .enumerate()
        .map(|(k, track)| (k as i16 - negative_implicit as i16, track))
        .find(|(row, _)| !table.is_caption(*row))?;
    let cells = || items.iter().filter(|item| item.row.start.0 == first_row);
    let Some(bottom_inset) = cells().map(|item| item.bottom_inset).reduce(f32_min) else {
        return Some(track.offset);
    };
    cells()
        .filter(|item| item.table_row_baseline)
        .filter_map(|item| Some(item.y_position + item.baseline?))
        .reduce(f32_max)
        .or(Some(track.offset + f32_max(track.base_size - bottom_inset, 0.0)))
}
