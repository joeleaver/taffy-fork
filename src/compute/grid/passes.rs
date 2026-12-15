//! The track sizing passes of the grid layout (step 6 of [`super::compute_grid_layout`]): the
//! columns, then the rows, then each again once if the first passes changed what they depend on.
//!
//! RINCH (#3177): each pass lays out the grid's items to measure them, so it is on the recursion
//! path. Each is its own function, holding only its own few locals, so that the others' are not
//! on the stack while it lays the items out.
use super::container::Grid;
use super::rescale_table_percent_columns;
use super::table_rows::size_table_rows;
use super::track_sizing::track_sizing_algorithm;
use super::types::GridTrack;
use crate::geometry::AbstractAxis;
use crate::tree::{LayoutInput, LayoutPartialTreeExt};
use crate::{CheapCloneStr, LayoutGridContainer};

/// The height a table shares among its rows, and the limits its own min and max heights put on
/// what is left of a height handed to its wrapper
pub(super) struct TableHeight {
    /// The height a table shares among its rows
    height: Option<f32>,
    /// The table's own min and max heights (content box)
    limits: (Option<f32>, Option<f32>),
}

/// Run the track sizing algorithm for the inline axis, the first time; returns the sum of the
/// columns' base sizes
#[inline(never)]
pub(super) fn size_columns_initially<Tree: LayoutGridContainer>(
    tree: &mut Tree,
    grid: &mut Grid<Tree::CustomIdent>,
) -> f32 {
    // Run track sizing algorithm for Inline axis
    track_sizing_algorithm(
        tree,
        AbstractAxis::Inline,
        grid.inner_min_size.get(AbstractAxis::Inline),
        grid.inner_max_size.get(AbstractAxis::Inline),
        grid.justify_content,
        grid.align_content,
        grid.available_grid_space,
        grid.inner_node_size,
        &mut grid.columns,
        &mut grid.rows,
        &mut grid.items,
        |track: &GridTrack, parent_size: Option<f32>, tree: &Tree| {
            track.max_track_sizing_function.definite_value(parent_size, |val, basis| tree.calc(val, basis))
        },
        grid.has_baseline_aligned_item,
        grid.proportional_column_sizing,
    );
    let initial_column_sum = grid.columns.iter().map(|track| track.base_size).sum::<f32>();
    grid.inner_node_size.width = grid.inner_node_size.width.or_else(|| initial_column_sum.into());

    grid.items.iter_mut().for_each(|item| item.grid_area_size_cache = None);
    initial_column_sum
}

/// The height a table's rows are sized against (see [`size_rows`])
#[inline(never)]
pub(super) fn table_height<S: CheapCloneStr>(grid: &Grid<S>, inputs: &LayoutInput) -> TableHeight {
    // RINCH: a table sizes its rows as a table does.
    // A height handed to the wrapper is shared as it was handed (the caption rows come out of it in
    // `size_table_rows`, then the table's own min and max heights clamp what is left); the
    // container's own clamp below is the wrapper's.
    let table_height = if grid.height_holds_captions {
        inputs.known_dimensions.height.map(|height| height - grid.content_box_inset.vertical_axis_sum())
    } else {
        grid.inner_node_size.height.or(grid.inner_min_size.height)
    };
    let table_height_limits = (grid.inner_min_size.height, grid.inner_max_size.height);
    TableHeight { height: table_height, limits: table_height_limits }
}

/// Run the track sizing algorithm for the block axis (or, for a table, size its rows as a
/// table does)
#[inline(never)]
pub(super) fn size_rows<Tree: LayoutGridContainer>(
    tree: &mut Tree,
    grid: &mut Grid<Tree::CustomIdent>,
    table_height: &TableHeight,
) {
    if let Some(table) = &grid.table_rows {
        size_table_rows(
            tree,
            table,
            &mut grid.rows,
            &grid.columns,
            &mut grid.items,
            grid.inner_node_size,
            grid.final_row_counts.negative_implicit as usize,
            table_height.height,
            grid.height_holds_captions.then_some(table_height.limits),
        );
    } else {
        track_sizing_algorithm(
            tree,
            AbstractAxis::Block,
            grid.inner_min_size.get(AbstractAxis::Block),
            grid.inner_max_size.get(AbstractAxis::Block),
            grid.align_content,
            grid.justify_content,
            grid.available_grid_space,
            grid.inner_node_size,
            &mut grid.rows,
            &mut grid.columns,
            &mut grid.items,
            |track: &GridTrack, _, _| Some(track.base_size),
            false, // TODO: Support baseline alignment in the vertical axis
            false,
        );
    }
}

/// Run the track sizing algorithm for the block axis the first time; returns the sum of the
/// rows' base sizes
#[inline(never)]
pub(super) fn size_rows_initially<Tree: LayoutGridContainer>(
    tree: &mut Tree,
    grid: &mut Grid<Tree::CustomIdent>,
    table_height: &TableHeight,
) -> f32 {
    // Run track sizing algorithm for Block axis
    size_rows(tree, grid, table_height);
    let initial_row_sum = grid.rows.iter().map(|track| track.base_size).sum::<f32>();
    grid.inner_node_size.height = grid.inner_node_size.height.or_else(|| initial_row_sum.into());
    initial_row_sum
}

/// Which of the second track sizing passes changed the items' contributions, and whether the
/// grid has percentage tracks (see [`rerun_track_sizing`])
pub(super) struct Reruns {
    /// Whether an item's min-content contribution width changed
    pub(super) intrinsic_column_contribution_changed: bool,
    /// Whether an item's min-content contribution height changed
    pub(super) intrinsic_row_contribution_changed: bool,
    /// Whether any column has a percentage sizing function
    pub(super) has_percentage_column: bool,
    /// Whether any row has a percentage sizing function
    pub(super) has_percentage_row: bool,
}

/// Re-run the column sizing (and then the row sizing) once where the first pass changed what it
/// depends on
#[inline(never)]
pub(super) fn rerun_track_sizing<Tree: LayoutGridContainer>(
    tree: &mut Tree,
    grid: &mut Grid<Tree::CustomIdent>,
    inputs: &LayoutInput,
    table_height: &TableHeight,
) -> Reruns {
    // Column sizing must be re-run (once) if:
    //   - The grid container's width was initially indefinite and there are any columns with percentage track sizing functions
    //   - Any grid item crossing an intrinsically sized track's min content contribution width has changed
    // TODO: Only rerun sizing for tracks that actually require it rather than for all tracks if any need it.
    let mut rerun_column_sizing;
    let mut intrinsic_column_contribution_changed = false;

    let has_percentage_column = grid.columns.iter().any(|track| track.uses_percentage());
    let has_percentage_row = grid.rows.iter().any(|track| track.uses_percentage());
    let parent_width_indefinite = !inputs.available_space.width.is_definite();
    rerun_column_sizing = parent_width_indefinite && has_percentage_column;

    if !rerun_column_sizing {
        intrinsic_column_contribution_changed = column_contribution_changed(tree, grid);
        rerun_column_sizing = intrinsic_column_contribution_changed;
    } else {
        // Clear intrinsic width caches
        grid.items.iter_mut().for_each(|item| {
            item.grid_area_size_cache = None;
            item.min_content_contribution_cache.width = None;
            item.max_content_contribution_cache.width = None;
            item.minimum_contribution_cache.width = None;
        });
    }

    let mut intrinsic_row_contribution_changed = false;

    if rerun_column_sizing {
        intrinsic_row_contribution_changed =
            rerun_column_and_row_sizing(tree, grid, inputs, table_height, has_percentage_row);
    }

    Reruns {
        intrinsic_column_contribution_changed,
        intrinsic_row_contribution_changed,
        has_percentage_column,
        has_percentage_row,
    }
}

/// Whether the min-content contribution width of any item crossing an intrinsic column changed
/// since the first column sizing pass (re-measuring each such item, and caching what it finds)
#[inline(never)]
fn column_contribution_changed<Tree: LayoutGridContainer>(tree: &mut Tree, grid: &mut Grid<Tree::CustomIdent>) -> bool {
    let Grid { items, columns, rows, inner_node_size, .. } = grid;
    let inner_node_size = *inner_node_size;
    items.iter_mut().filter(|item| item.crosses_intrinsic_column).any(|item| {
        let grid_area_size = item.grid_area_size(
            AbstractAxis::Inline,
            columns,
            rows,
            inner_node_size,
            |track: &GridTrack, _| Some(track.base_size),
            &|val, basis| tree.calc(val, basis),
        );
        let available_space = grid_area_size.with(AbstractAxis::Inline, None);
        let new_min_content_contribution =
            item.min_content_contribution(AbstractAxis::Inline, tree, grid_area_size, available_space);

        let has_changed = Some(new_min_content_contribution) != item.min_content_contribution_cache.width;

        item.grid_area_size_cache = Some(grid_area_size);
        item.min_content_contribution_cache.width = Some(new_min_content_contribution);
        item.max_content_contribution_cache.width = None;
        item.minimum_contribution_cache.width = None;

        has_changed
    })
}

/// Whether the min-content contribution height of any item crossing an intrinsic column changed
/// since the first row sizing pass (re-measuring each such item, and caching what it finds)
#[inline(never)]
fn row_contribution_changed<Tree: LayoutGridContainer>(tree: &mut Tree, grid: &mut Grid<Tree::CustomIdent>) -> bool {
    let Grid { items, columns, rows, inner_node_size, .. } = grid;
    let inner_node_size = *inner_node_size;
    items.iter_mut().filter(|item| item.crosses_intrinsic_column).any(|item| {
        let grid_area_size = item.grid_area_size(
            AbstractAxis::Block,
            rows,
            columns,
            inner_node_size,
            |track: &GridTrack, _| Some(track.base_size),
            &|val, basis| tree.calc(val, basis),
        );
        let available_space = grid_area_size.with(AbstractAxis::Block, None);
        let new_min_content_contribution =
            item.min_content_contribution(AbstractAxis::Block, tree, grid_area_size, available_space);

        let has_changed = Some(new_min_content_contribution) != item.min_content_contribution_cache.height;

        item.grid_area_size_cache = Some(grid_area_size);
        item.min_content_contribution_cache.height = Some(new_min_content_contribution);
        item.max_content_contribution_cache.height = None;
        item.minimum_contribution_cache.height = None;

        has_changed
    })
}

/// Re-run the column sizing, then the row sizing if it must be re-run too; returns whether an
/// item's min-content contribution height changed
#[inline(never)]
fn rerun_column_and_row_sizing<Tree: LayoutGridContainer>(
    tree: &mut Tree,
    grid: &mut Grid<Tree::CustomIdent>,
    inputs: &LayoutInput,
    table_height: &TableHeight,
    has_percentage_row: bool,
) -> bool {
    // RINCH: the width a table's percentage columns resolve against is known now (#2333).
    if grid.proportional_column_sizing && !grid.percent_columns_rescaled {
        if let Some(width) = grid.inner_node_size.width {
            rescale_table_percent_columns(&mut grid.columns, width, |val, basis| tree.calc(val, basis));
        }
    }
    // Re-run track sizing algorithm for Inline axis
    track_sizing_algorithm(
        tree,
        AbstractAxis::Inline,
        grid.inner_min_size.get(AbstractAxis::Inline),
        grid.inner_max_size.get(AbstractAxis::Inline),
        grid.justify_content,
        grid.align_content,
        grid.available_grid_space,
        grid.inner_node_size,
        &mut grid.columns,
        &mut grid.rows,
        &mut grid.items,
        |track: &GridTrack, _, _| Some(track.base_size),
        grid.has_baseline_aligned_item,
        grid.proportional_column_sizing,
    );

    // Row sizing must be re-run (once) if:
    //   - The grid container's height was initially indefinite and there are any rows with percentage track sizing functions
    //   - Any grid item crossing an intrinsically sized track's min content contribution height has changed
    // TODO: Only rerun sizing for tracks that actually require it rather than for all tracks if any need it.
    let mut rerun_row_sizing;
    let mut intrinsic_row_contribution_changed = false;

    let parent_height_indefinite = !inputs.available_space.height.is_definite();
    rerun_row_sizing = parent_height_indefinite && has_percentage_row;

    if !rerun_row_sizing {
        intrinsic_row_contribution_changed = row_contribution_changed(tree, grid);
        rerun_row_sizing = intrinsic_row_contribution_changed;
    } else {
        grid.items.iter_mut().for_each(|item| {
            // Clear intrinsic height caches
            item.grid_area_size_cache = None;
            item.min_content_contribution_cache.height = None;
            item.max_content_contribution_cache.height = None;
            item.minimum_contribution_cache.height = None;
        });
    }

    if rerun_row_sizing {
        // Re-run track sizing algorithm for Block axis
        size_rows(tree, grid, table_height);
    }
    intrinsic_row_contribution_changed
}
