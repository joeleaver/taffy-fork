//! The track sizing passes of the grid layout (step 6 of [`super::compute_grid_layout`]): the
//! columns, then the rows, then each again once if the first passes changed what they depend on.
//!
//! RINCH (#3177): each pass lays out the grid's items to measure them, so it is on the recursion
//! path. Each is its own function, holding only its own few locals, so that the others' are not
//! on the stack while it lays the items out.
use super::container::Grid;
use super::container_size::ContainerSize;
use super::height_dependence::any_item_width_depends_on_row;
use super::rescale_table_percent_columns;
use super::table_rows::{size_table_rows, TableHeight};
use super::track_sizing::track_sizing_algorithm;
use super::types::{GridItem, GridTrack};
use crate::geometry::{AbsoluteAxis, AbstractAxis, Line, Size};
use crate::tree::{LayoutInput, LayoutPartialTreeExt, NodeId};
use crate::util::sys::f32_max;
use crate::util::MaybeMath;
use crate::{AvailableSpace, CheapCloneStr, LayoutGridContainer};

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
    // RINCH: a table sizes its rows as a table does. Its height is the one its parent handed it
    // (its wrapper's, captions included, when [`Grid::height_holds_captions`]) or its own
    // `height`, unclamped: `size_table_rows` takes the captions out of a wrapper's height and of a
    // `stretch` min or max height, then clamps the table box by the limits (rinch #2596, #3857).
    let inset = grid.content_box_inset.vertical_axis_sum();
    let height = inputs
        .known_dimensions
        .height
        .or(grid.preferred_size.height)
        .map(|height| f32_max(height, grid.padding_border_size.height) - inset);
    TableHeight {
        height,
        height_holds_captions: grid.height_holds_captions,
        limits: (grid.inner_min_size.height, grid.inner_max_size.height),
        limits_hold_captions: grid.stretch_height_limits,
    }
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
            table_height,
        );
    } else {
        track_sizing_algorithm(
            tree,
            AbstractAxis::Block,
            grid.inner_min_size.get(AbstractAxis::Block),
            // RINCH (rinch #3944): a `max-height` holds the grid, not its rows. Flexible rows that need
            // more are sized again in it, once the grid's height is known (`size_rows_at_final_height`):
            // `auto 0.5fr` rows of 85 at `max-height: 80px` are 65 and 15 in 80, not in 65 (Chrome 159).
            None,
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
    if grid.table_rows.is_some() {
        grid.inner_node_size.height = grid.inner_node_size.height.or_else(|| initial_row_sum.into());
    }
    initial_row_sum
}

/// RINCH (rinch #3944): size the rows of a grid whose height comes from its content once more, now
/// that its height is known, where they depend on it. Its rows were sized with an indefinite height
/// so far, percentages as `auto` (css-grid-1 §7.2.1), which is final but for:
///   - percentage rows and row gaps, which resolve against the height now. The other rows then share
///     what those leave, so all of them are sized again, not the percentages alone.
///   - flexible rows in a grid whose `max-height` is less than its rows: css-grid-1 §11.7 has the
///     flex fraction found again in that height, and Chrome 159 every row (a `min-height: 0` item
///     of 120px in an `auto` row over 30px in a `1fr` one makes them 50 and 30 in 80px).
///     So with flex factors that sum to less than 1, which leave a part of the height unused.
///   - a height that is not the one its content gave (a flex item that grew or shrank).
///   - an item whose width depends on its row's height, in a grid whose `max-height` is less than its
///     rows ([`any_item_width_depends_on_row`]): a dialog's stretched `aspect-ratio: 16/9` box makes
///     Chrome 159 size the rows again in the height the dialog has, so that its body scrolls.
#[inline(never)]
pub(super) fn size_rows_at_final_height<Tree: LayoutGridContainer>(
    tree: &mut Tree,
    grid: &mut Grid<Tree::CustomIdent>,
    container: &ContainerSize,
    table_height: &TableHeight,
) {
    if grid.inner_node_size.height.is_some() || grid.table_rows.is_some() {
        return;
    }
    // Less than any visible difference, more than the rounding of a sum
    const TOLERANCE: f32 = 0.05;
    let row_sum = grid.rows.iter().map(|track| track.base_size).sum::<f32>();
    let unlimited_height = row_sum + grid.content_box_inset.vertical_axis_sum();
    let content_height =
        unlimited_height.maybe_clamp(grid.min_size.height, grid.max_size.height).max(grid.padding_border_size.height);
    let was_resized = (container.border_box.height - content_height).abs() > TOLERANCE;
    let was_limited = unlimited_height > content_height + TOLERANCE;
    let flex_factor_sum = grid.rows.iter().map(|track| track.flex_factor()).sum::<f32>();
    let flexible_rows_change = was_limited || flex_factor_sum < 1.0;
    let depends_on_height =
        |track: &GridTrack| track.uses_percentage() || (flexible_rows_change && track.is_flexible());
    if !was_resized
        && !grid.rows.iter().any(depends_on_height)
        && !(was_limited && any_item_width_depends_on_row(tree, grid, true))
    {
        return;
    }

    set_definite_height(grid, container);
    clear_height_contributions(grid);
    size_rows(tree, grid, table_height);
}

/// Have the grid's tracks sized against the height the container has by now
fn set_definite_height<S: CheapCloneStr>(grid: &mut Grid<S>, container: &ContainerSize) {
    grid.inner_node_size.height = Some(container.content_box.height);
    grid.available_grid_space.height = AvailableSpace::Definite(container.content_box.height);
}

/// Forget what the items were found to contribute to the rows
fn clear_height_contributions<S: CheapCloneStr>(grid: &mut Grid<S>) {
    grid.items.iter_mut().for_each(|item| {
        item.grid_area_size_cache = None;
        item.min_content_contribution_cache.height = None;
        item.max_content_contribution_cache.height = None;
        item.minimum_contribution_cache.height = None;
    });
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

/// RINCH (rinch #3998): whether the width a grid gives itself depends on the heights of its rows
#[inline(never)]
pub(super) fn width_depends_on_rows<Tree: LayoutGridContainer>(
    tree: &mut Tree,
    grid: &Grid<Tree::CustomIdent>,
) -> bool {
    grid.table_rows.is_none() && any_item_width_depends_on_row(tree, grid, false)
}

/// RINCH (rinch #3998): size the columns of a grid that is asked for its min- or max-content width once
/// more, now that its rows have heights, on which an item's width depends ([`width_depends_on_rows`]);
/// returns the sum of their sizes. Chrome 159 measures so, and its layout then finds the same: an
/// absolute `auto 1fr` grid of a stretched `aspect-ratio: 1` box beside 60px of text in a 20px row is 80
/// wide. At 60 the text would wrap, and the box and the row would grow with it.
#[inline(never)]
pub(super) fn size_columns_at_row_heights<Tree: LayoutGridContainer>(
    tree: &mut Tree,
    grid: &mut Grid<Tree::CustomIdent>,
) -> f32 {
    // The first pass left its own result here
    grid.inner_node_size.width = None;
    grid.items.iter_mut().for_each(clear_width_contributions);
    size_columns_again(tree, grid);
    grid.columns.iter().map(|track| track.base_size).sum()
}

/// RINCH (rinch #3998): the fit-content width in `room` of a grid whose width depends on its rows, from
/// its min- and max-content widths ([`size_columns_at_row_heights`]), each with its own row heights
#[inline(never)]
pub(super) fn fit_content_width<Tree: LayoutGridContainer>(
    tree: &mut Tree,
    node: NodeId,
    inputs: &LayoutInput,
    room: f32,
) -> f32 {
    let mut measure = |width: AvailableSpace| {
        tree.measure_child_size(
            node,
            inputs.known_dimensions,
            inputs.parent_size,
            Size { width, height: inputs.available_space.height },
            inputs.sizing_mode,
            AbsoluteAxis::Horizontal,
            Line::FALSE,
        )
    };
    let max_content = measure(AvailableSpace::MaxContent);
    if max_content <= room {
        return max_content;
    }
    f32_max(room, measure(AvailableSpace::MinContent)).min(max_content)
}

/// Run the track sizing algorithm for the inline axis again, the rows having their sizes
fn size_columns_again<Tree: LayoutGridContainer>(tree: &mut Tree, grid: &mut Grid<Tree::CustomIdent>) {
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
}

/// Forget what an item was found to contribute to the columns
fn clear_width_contributions(item: &mut GridItem) {
    item.grid_area_size_cache = None;
    item.min_content_contribution_cache.width = None;
    item.max_content_contribution_cache.width = None;
    item.minimum_contribution_cache.width = None;
}

/// Re-run the column sizing (and then the row sizing) once where the first pass changed what it
/// depends on
#[inline(never)]
pub(super) fn rerun_track_sizing<Tree: LayoutGridContainer>(
    tree: &mut Tree,
    grid: &mut Grid<Tree::CustomIdent>,
    inputs: &LayoutInput,
    container: &ContainerSize,
    table_height: &TableHeight,
) -> Reruns {
    // Column sizing must be re-run (once) if:
    //   - The grid container's width was initially indefinite and there are any columns with percentage track sizing functions
    //   - Any grid item crossing an intrinsically sized track's min content contribution width has changed
    // TODO: Only rerun sizing for tracks that actually require it rather than for all tracks if any need it.
    let mut rerun_column_sizing;
    let mut intrinsic_column_contribution_changed = false;
    let mut has_definite_height = false;

    let has_percentage_column = grid.columns.iter().any(|track| track.uses_percentage());
    let has_percentage_row = grid.rows.iter().any(|track| track.uses_percentage());
    let parent_width_indefinite = !inputs.available_space.width.is_definite();
    rerun_column_sizing = parent_width_indefinite && has_percentage_column;

    if !rerun_column_sizing {
        intrinsic_column_contribution_changed = column_contribution_changed(tree, grid);
        rerun_column_sizing = intrinsic_column_contribution_changed;
        // RINCH (rinch #3998): where the width that changed depends on the rows' height, Chrome 159
        // sizes all tracks again at the height the grid has by now, and the grid keeps it: a
        // `1fr` column of a stretched `aspect-ratio: 2` box beside text that wrapped to 120px grows
        // to the 240 that height gives the box, and the row stays 120 though the text fits in 50.
        if intrinsic_column_contribution_changed
            && grid.table_rows.is_none()
            && grid.inner_node_size.height.is_none()
            && any_item_width_depends_on_row(tree, grid, true)
        {
            set_definite_height(grid, container);
            has_definite_height = true;
        }
    } else {
        // Clear intrinsic width caches
        grid.items.iter_mut().for_each(clear_width_contributions);
    }

    let mut intrinsic_row_contribution_changed = false;

    if rerun_column_sizing {
        intrinsic_row_contribution_changed =
            rerun_column_and_row_sizing(tree, grid, inputs, table_height, has_percentage_row, has_definite_height);
    }

    Reruns {
        intrinsic_column_contribution_changed,
        intrinsic_row_contribution_changed,
        has_percentage_column,
        has_percentage_row,
    }
}

/// Whether the min-content contribution width of any item crossing an intrinsic column changed
/// since the first column sizing pass (re-measuring such items up to the first that did, and caching
/// what it finds; what the others contributed is then forgotten, as it may have changed too)
#[inline(never)]
fn column_contribution_changed<Tree: LayoutGridContainer>(tree: &mut Tree, grid: &mut Grid<Tree::CustomIdent>) -> bool {
    let Grid { items, columns, rows, inner_node_size, .. } = grid;
    let inner_node_size = *inner_node_size;
    let changed = items.iter_mut().filter(|item| item.crosses_intrinsic_column).position(|item| {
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
    });
    let Some(changed) = changed else { return false };
    items.iter_mut().filter(|item| item.crosses_intrinsic_column).skip(changed + 1).for_each(clear_width_contributions);
    true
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
/// item's min-content contribution height changed. `has_definite_height`: the grid's height was
/// just set, so its rows are sized again in it whatever changed, and it does not follow them.
#[inline(never)]
fn rerun_column_and_row_sizing<Tree: LayoutGridContainer>(
    tree: &mut Tree,
    grid: &mut Grid<Tree::CustomIdent>,
    inputs: &LayoutInput,
    table_height: &TableHeight,
    has_percentage_row: bool,
    has_definite_height: bool,
) -> bool {
    // RINCH: the width a table's percentage columns resolve against is known now (#2333).
    if grid.proportional_column_sizing && !grid.percent_columns_rescaled {
        if let Some(width) = grid.inner_node_size.width {
            rescale_table_percent_columns(&mut grid.columns, width, |val, basis| tree.calc(val, basis));
        }
    }
    // Re-run track sizing algorithm for Inline axis
    size_columns_again(tree, grid);

    // Row sizing must be re-run (once) if:
    //   - The container is a table whose height was initially indefinite and any row has a percentage track sizing function
    //     (a grid's are sized again once its height is known, `size_rows_at_final_height`)
    //   - Any grid item crossing an intrinsically sized track's min content contribution height has changed
    // TODO: Only rerun sizing for tracks that actually require it rather than for all tracks if any need it.
    let mut rerun_row_sizing;
    let mut intrinsic_row_contribution_changed = false;

    let parent_height_indefinite = !inputs.available_space.height.is_definite();
    rerun_row_sizing =
        has_definite_height || (grid.table_rows.is_some() && parent_height_indefinite && has_percentage_row);

    if !rerun_row_sizing {
        intrinsic_row_contribution_changed = row_contribution_changed(tree, grid);
        rerun_row_sizing = intrinsic_row_contribution_changed;
    } else {
        clear_height_contributions(grid);
    }

    if rerun_row_sizing {
        // Re-run track sizing algorithm for Block axis
        size_rows(tree, grid, table_height);
    }
    intrinsic_row_contribution_changed
}
