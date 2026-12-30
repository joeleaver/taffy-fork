//! The grid container's own size once its tracks are sized, and the alignment of the tracks in it
//! (steps 6 to 8 of [`super::compute_grid_layout`]).
use super::alignment::align_tracks;
use super::container::Grid;
use super::passes::Reruns;
use crate::geometry::{AbstractAxis, Line, Size};
use crate::tree::{LayoutInput, LayoutPartialTreeExt};
use crate::util::debug::debug_log;
#[cfg(feature = "debug")]
use crate::util::sys::Vec;
use crate::util::sys::{f32_max, f32_min};
use crate::util::MaybeMath;
use crate::{CheapCloneStr, LayoutGridContainer};

/// The grid container's size once its tracks are sized
pub(super) struct ContainerSize {
    /// The container's size from its style or its parent, where it has one
    resolved_style_size: Size<Option<f32>>,
    /// The container's border box
    pub(super) border_box: Size<f32>,
    /// The container's content box
    pub(super) content_box: Size<f32>,
}

/// Step 6: the container's size from its style, or from the sums of its tracks' base sizes
#[inline(never)]
pub(super) fn container_size<S: CheapCloneStr>(
    grid: &Grid<S>,
    inputs: &LayoutInput,
    initial_column_sum: f32,
    initial_row_sum: f32,
) -> ContainerSize {
    let Grid {
        preferred_size,
        content_box_inset,
        min_size,
        max_size,
        padding_border_size,
        proportional_column_sizing,
        table_sized,
        ..
    } = *grid;
    let known_dimensions = inputs.known_dimensions;

    debug_log!("initial_column_sum", dbg:initial_column_sum);
    debug_log!(dbg: grid.columns.iter().map(|track| track.base_size).collect::<Vec<_>>());
    debug_log!("initial_row_sum", dbg:initial_row_sum);
    debug_log!(dbg: grid.rows.iter().map(|track| track.base_size).collect::<Vec<_>>());

    // 6. Compute container size
    let resolved_style_size = known_dimensions.or(preferred_size);
    let mut container_border_box = Size {
        width: resolved_style_size
            .get(AbstractAxis::Inline)
            .unwrap_or_else(|| initial_column_sum + content_box_inset.horizontal_axis_sum())
            .maybe_clamp(min_size.width, max_size.width)
            .max(padding_border_size.width),
        height: resolved_style_size
            .get(AbstractAxis::Block)
            .unwrap_or_else(|| initial_row_sum + content_box_inset.vertical_axis_sum())
            .maybe_clamp(min_size.height, max_size.height)
            .max(padding_border_size.height),
    };
    // RINCH: a CSS table that resolves its own width ([`crate::Style::proportional_column_sizing`])
    // is never narrower than its columns' minimum: CSS 2.1 §17.5.2.2 makes the used width of an
    // automatic-layout table the greater of its `width` and the width its columns need. A grid's
    // tracks overflow it instead. A table ([`crate::Style::table_rows`]) does so also when its
    // parent hands it a width (a flex or grid item, an absolutely positioned table: Chrome 156,
    // rinch #2328, #2395), and the parent lays it out at the width it returns; a block standing
    // for an anonymous table keeps a width it is handed.
    if proportional_column_sizing && (known_dimensions.width.is_none() || table_sized) {
        container_border_box.width =
            f32_max(container_border_box.width, initial_column_sum + content_box_inset.horizontal_axis_sum());
    }
    // RINCH: a table is never shorter than its rows and captions (CSS 2.2 §17.5.3), whether its
    // height is its own or its parent's (a flex item, a grid item, an absolutely positioned table:
    // Chrome 156 grows each, rinch #2358). The parent lays it out at the height it returns.
    if table_sized {
        container_border_box.height =
            f32_max(container_border_box.height, initial_row_sum + content_box_inset.vertical_axis_sum());
    }
    let container_content_box = Size {
        width: f32_max(0.0, container_border_box.width - content_box_inset.horizontal_axis_sum()),
        height: f32_max(0.0, container_border_box.height - content_box_inset.vertical_axis_sum()),
    };
    ContainerSize { resolved_style_size, border_box: container_border_box, content_box: container_content_box }
}

/// Step 7: resolve percentage track base sizes
#[inline(never)]
pub(super) fn resolve_percentage_track_base_sizes<Tree: LayoutGridContainer>(
    tree: &Tree,
    grid: &mut Grid<Tree::CustomIdent>,
    container: &ContainerSize,
) {
    let container_content_box = container.content_box;
    // 7. Resolve percentage track base sizes
    // In the case of an indefinitely sized container these resolve to zero during the "Initialise Tracks" step
    // and therefore need to be re-resolved here based on the content-sized content box of the container
    if !grid.available_grid_space.width.is_definite() {
        for column in &mut grid.columns {
            let min: Option<f32> = column
                .min_track_sizing_function
                .resolved_percentage_size(container_content_box.width, |val, basis| tree.calc(val, basis));
            let max: Option<f32> = column
                .max_track_sizing_function
                .resolved_percentage_size(container_content_box.width, |val, basis| tree.calc(val, basis));
            column.base_size = column.base_size.maybe_clamp(min, max);
        }
    }
    // RINCH: a grid sizes its rows again at its height ([`super::passes::size_rows_at_final_height`])
    if grid.table_rows.is_some() && !grid.available_grid_space.height.is_definite() {
        for row in &mut grid.rows {
            let min: Option<f32> = row
                .min_track_sizing_function
                .resolved_percentage_size(container_content_box.height, |val, basis| tree.calc(val, basis));
            let max: Option<f32> = row
                .max_track_sizing_function
                .resolved_percentage_size(container_content_box.height, |val, basis| tree.calc(val, basis));
            row.base_size = row.base_size.maybe_clamp(min, max);
        }
    }
}

/// The container's size again, in each axis whose tracks the second sizing pass changed
#[inline(never)]
pub(super) fn update_container_size<S: CheapCloneStr>(grid: &Grid<S>, container: &mut ContainerSize, reruns: &Reruns) {
    let Grid { content_box_inset, min_size, max_size, padding_border_size, table_sized, .. } = *grid;
    let Reruns {
        intrinsic_column_contribution_changed,
        intrinsic_row_contribution_changed,
        has_percentage_column,
        has_percentage_row,
    } = *reruns;
    // The rows of a grid, but not of a table, were sized again with their percentages still `auto`
    let has_percentage_row = has_percentage_row && grid.table_rows.is_some();
    let ContainerSize { resolved_style_size, border_box: container_border_box, content_box: container_content_box } =
        container;
    if (intrinsic_column_contribution_changed && !has_percentage_column)
        || (intrinsic_row_contribution_changed && !has_percentage_row)
    {
        let final_column_sum = grid.columns.iter().map(|track| track.base_size).sum::<f32>();
        let final_row_sum = grid.rows.iter().map(|track| track.base_size).sum::<f32>();

        if intrinsic_column_contribution_changed && !has_percentage_column {
            container_border_box.width = resolved_style_size
                .get(AbstractAxis::Inline)
                .unwrap_or_else(|| final_column_sum + content_box_inset.horizontal_axis_sum())
                .maybe_clamp(min_size.width, max_size.width)
                .max(padding_border_size.width);
            container_content_box.width =
                f32_max(0.0, container_border_box.width - content_box_inset.horizontal_axis_sum());
        }

        if intrinsic_row_contribution_changed && !has_percentage_row {
            container_border_box.height = resolved_style_size
                .get(AbstractAxis::Block)
                .unwrap_or_else(|| final_row_sum + content_box_inset.vertical_axis_sum())
                .maybe_clamp(min_size.height, max_size.height)
                .max(padding_border_size.height);
            if table_sized {
                container_border_box.height =
                    f32_max(container_border_box.height, final_row_sum + content_box_inset.vertical_axis_sum());
            }
            container_content_box.height =
                f32_max(0.0, container_border_box.height - content_box_inset.vertical_axis_sum());
        }
    }
}

/// Step 8: align the tracks within the container
#[inline(never)]
pub(super) fn align_grid_tracks<S: CheapCloneStr>(grid: &mut Grid<S>, container: &ContainerSize) {
    let Grid {
        padding,
        border,
        padding_border_size,
        scrollbar_gutter,
        direction,
        justify_content,
        align_content,
        ref mut columns,
        ref mut rows,
        ..
    } = *grid;
    let container_border_box = container.border_box;
    let container_content_box = container.content_box;
    // 8. Track Alignment

    // Align columns
    let inline_size_without_scrollbar = f32_max(container_border_box.width - padding_border_size.width, 0.0);
    let inline_scrollbar_gutter_for_alignment = f32_min(scrollbar_gutter.x, inline_size_without_scrollbar);
    align_tracks(
        container_content_box.get(AbstractAxis::Inline),
        Line {
            start: padding.left + if direction.is_rtl() { inline_scrollbar_gutter_for_alignment } else { 0.0 },
            end: padding.right + if direction.is_rtl() { 0.0 } else { inline_scrollbar_gutter_for_alignment },
        },
        Line { start: border.left, end: border.right },
        columns,
        justify_content,
        direction.is_rtl(),
    );
    // Align rows
    align_tracks(
        container_content_box.get(AbstractAxis::Block),
        Line { start: padding.top, end: padding.bottom },
        Line { start: border.top, end: border.bottom },
        rows,
        align_content,
        false,
    );
}
