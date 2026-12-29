//! The grid container's setup, before any of its items is laid out: its sizes from its style,
//! the explicit and implicit grid, item placement and the tracks (steps 1 to 5 of
//! [`super::compute_grid_layout`]), and its own size once its tracks are sized.
//!
//! RINCH (#3177): moved out of `compute_grid_layout`, which is on the recursion path, so that its
//! many locals are not in that frame while the items are laid out. Only what the rest of the
//! algorithm needs is kept, in a [`Grid`].
use super::alignment::align_tracks;
use super::explicit_grid::{compute_explicit_grid_size_in_axis, initialize_grid_tracks, AutoRepeatStrategy};
use super::implicit_grid::compute_grid_size_estimate;
use super::passes::Reruns;
use super::placement::place_grid_items;
use super::rescale_table_percent_columns;
use super::track_sizing::{determine_if_item_crosses_flexible_or_intrinsic_tracks, resolve_item_track_indexes};
#[cfg(feature = "detailed_layout_info")]
use super::types::GridLineNames;
use super::types::{CellOccupancyMatrix, GridItem, GridTrack, NamedLineResolver, TrackCounts};
use super::MAX_GRID_TRACKS;
use crate::compute::common::sizing_keyword::with_own_stretch;
use crate::geometry::{AbsoluteAxis, AbstractAxis, Line, Rect, Size};
use crate::style::{AvailableSpace, Overflow, Position};
use crate::tree::{LayoutInput, LayoutOutput, LayoutPartialTreeExt, NodeId, RunMode, SizingMode};
use crate::util::debug::debug_log;
use crate::util::sys::{f32_max, f32_min, GridTrackVec, Vec};
use crate::util::MaybeMath;
use crate::util::{MaybeResolve, ResolveOrZero};
use crate::{
    AlignContent, AlignItems, BoxGenerationMode, BoxSizing, CheapCloneStr, Contain, CoreStyle, Direction,
    GridContainerStyle, JustifyContent, JustifyItems, LayoutGridContainer, RequestedAxis, TableRows,
};

/// What the grid layout keeps of its container's setup for the rest of the algorithm: the sizes
/// resolved from its style, the placed items and the tracks
pub(super) struct Grid<S: CheapCloneStr> {
    /// The container's direction
    pub(super) direction: Direction,
    /// The container's `contain`
    pub(super) contain: Contain,
    /// The container's resolved padding
    pub(super) padding: Rect<f32>,
    /// The container's resolved border
    pub(super) border: Rect<f32>,
    /// The sum of the container's padding and border in each axis
    pub(super) padding_border_size: Size<f32>,
    /// The container's min size (border box)
    pub(super) min_size: Size<Option<f32>>,
    /// The container's max size (border box)
    pub(super) max_size: Size<Option<f32>>,
    /// The container's preferred size (border box)
    pub(super) preferred_size: Size<Option<f32>>,
    /// Whether a height the parent hands a table holds its captions
    pub(super) height_holds_captions: bool,
    /// Whether a table's min and max heights are `stretch`, its wrapper's (rinch #3857)
    pub(super) stretch_height_limits: (bool, bool),
    /// The space reserved for scrollbars in each axis
    pub(super) scrollbar_gutter: crate::geometry::Point<f32>,
    /// Whether the container is a scroll container
    #[cfg(feature = "content_size")]
    pub(super) is_scroll_container: bool,
    /// The container's padding, border and scrollbar gutters
    pub(super) content_box_inset: Rect<f32>,
    /// The container's `align-content`
    pub(super) align_content: AlignContent,
    /// The container's `justify-content`
    pub(super) justify_content: JustifyContent,
    /// The container's `align-items`
    pub(super) align_items: Option<AlignItems>,
    /// The container's `justify-items`
    pub(super) justify_items: Option<JustifyItems>,
    /// Whether the container sizes its columns as an automatic-layout table does
    pub(super) proportional_column_sizing: bool,
    /// A CSS table's rows
    pub(super) table_rows: Option<TableRows>,
    /// Whether the container is a table that grows to its rows
    pub(super) table_sized: bool,
    /// The available grid space
    pub(super) available_grid_space: Size<AvailableSpace>,
    /// The container's min size (content box)
    pub(super) inner_min_size: Size<Option<f32>>,
    /// The container's max size (content box)
    pub(super) inner_max_size: Size<Option<f32>>,
    /// The container's size (content box), where known
    pub(super) inner_node_size: Size<Option<f32>>,
    /// The resolver of the grid's line names
    pub(super) name_resolver: NamedLineResolver<S>,
    /// The names of the explicit grid's column lines
    #[cfg(feature = "detailed_layout_info")]
    pub(super) detailed_column_line_names: GridLineNames<S>,
    /// The names of the explicit grid's row lines
    #[cfg(feature = "detailed_layout_info")]
    pub(super) detailed_row_line_names: GridLineNames<S>,
    /// The final track counts of the columns
    pub(super) final_col_counts: TrackCounts,
    /// The final track counts of the rows
    pub(super) final_row_counts: TrackCounts,
    /// The columns (and their gutters)
    pub(super) columns: GridTrackVec<GridTrack>,
    /// The rows (and their gutters)
    pub(super) rows: GridTrackVec<GridTrack>,
    /// The in-flow items
    pub(super) items: Vec<GridItem>,
    /// Whether any item is baseline aligned
    pub(super) has_baseline_aligned_item: bool,
    /// Whether a table's percentage columns were rescaled to its gutters
    pub(super) percent_columns_rescaled: bool,
}

/// Steps 1 to 5 of the grid layout (and the item and track bookkeeping before track sizing), or
/// the container's output when it is all that was asked for and its size is already known
#[inline(never)]
pub(super) fn grid_setup<Tree: LayoutGridContainer>(
    tree: &mut Tree,
    node: NodeId,
    inputs: &LayoutInput,
) -> Result<Grid<Tree::CustomIdent>, LayoutOutput> {
    let LayoutInput { known_dimensions, parent_size, available_space, run_mode, .. } = *inputs;

    let style = tree.get_grid_container_style(node);
    let direction = style.direction();
    let contain = style.contain();

    // 1. Compute "available grid space"
    // https://www.w3.org/TR/css-grid-1/#available-grid-space
    let aspect_ratio = style.aspect_ratio();
    let padding = style.padding().resolve_or_zero(parent_size.width, |val, basis| tree.calc(val, basis));
    let border = style.border().resolve_or_zero(parent_size.width, |val, basis| tree.calc(val, basis));
    let padding_border = padding + border;
    let padding_border_size = padding_border.sum_axes();
    let box_sizing_adjustment =
        if style.box_sizing() == BoxSizing::ContentBox { padding_border_size } else { Size::ZERO };

    let min_size = style
        .min_size()
        .maybe_resolve(parent_size, |val, basis| tree.calc(val, basis))
        .maybe_transfer_aspect_ratio(
            style.size().maybe_resolve(parent_size, |val, basis| tree.calc(val, basis)),
            aspect_ratio,
        )
        .maybe_add(box_sizing_adjustment);
    let max_size = style
        .max_size()
        .maybe_resolve(parent_size, |val, basis| tree.calc(val, basis))
        .maybe_transfer_aspect_ratio(
            style.size().maybe_resolve(parent_size, |val, basis| tree.calc(val, basis)),
            aspect_ratio,
        )
        .maybe_add(box_sizing_adjustment);
    // RINCH (rinch #1275): a `stretch` min or max size fills the containing block
    let (mut min_size, mut max_size) =
        with_own_stretch((min_size, max_size), &style, inputs, &|val, basis| tree.calc(val, basis));
    // RINCH (rinch #3869): a column flex container holds a table's wrapper by its min and max
    // heights itself, and says so
    if inputs.parent_applies_height_styles {
        min_size.height = None;
        max_size.height = None;
    }
    let mut preferred_size = if inputs.sizing_mode == SizingMode::InherentSize {
        style
            .size()
            .maybe_resolve(parent_size, |val, basis| tree.calc(val, basis))
            .maybe_apply_aspect_ratio(style.aspect_ratio())
            .maybe_add(box_sizing_adjustment)
    } else {
        Size::NONE
    };

    // RINCH: a grid with `fill_max_content` whose width is a percentage with no basis (a size
    // request: its contribution to an auto table, a float, a shrink-to-fit box) answers a
    // max-content width of `FILL_MAX_CONTENT_WIDTH`, as Blink answers for a `table-layout:
    // fixed` table with a percentage width; asked with a definite available width (fit-content),
    // it takes that width when smaller. Its min-content width is its content's. The min and max
    // widths clamp it below, as they clamp any preferred width.
    if inputs.sizing_mode == SizingMode::InherentSize
        && style.fill_max_content()
        && preferred_size.width.is_none()
        && !style.size().width.is_auto()
    {
        preferred_size.width = match available_space.width {
            AvailableSpace::MaxContent => Some(crate::style::FILL_MAX_CONTENT_WIDTH),
            AvailableSpace::Definite(width) => Some(width.min(crate::style::FILL_MAX_CONTENT_WIDTH)),
            AvailableSpace::MinContent => None,
        };
    }

    // RINCH: whether a height the parent hands a table ([`crate::Style::table_rows`]) is its
    // wrapper's, captions included (a stretched or flexed item, an absolutely positioned table laid
    // out at the height it measured: Blink takes the captions out of such a size and then applies the
    // table's own min and max heights), rather than one resolved from the table's own `height`, min
    // or max height or flex basis, which are its table box's, the captions outside it (CSS 2.2 §17.4).
    // The parent says which ([`LayoutInput::known_height_is_outer`], rinch #2596).
    // RINCH: so is a `stretch` min or max height: it fills the room as the wrapper (Chrome 159,
    // rinch #3857), where a length or percentage is the table box's, unless the embedder resolved
    // it from a `stretch` ([`crate::TableRows::wrapper_heights`]).
    let wrapper_heights = style.table_rows().map(|table| table.wrapper_heights).unwrap_or_default();
    let height_holds_captions = (inputs.known_height_is_outer && known_dimensions.height.is_some())
        || (wrapper_heights.size && !inputs.parent_applies_height_styles);
    let stretch_height_limits = (
        wrapper_heights.min || style.min_size().height.is_stretch(),
        wrapper_heights.max || style.max_size().height.is_stretch(),
    );

    // Scrollbar gutters are reserved when the `overflow` property is set to `Overflow::Scroll`.
    // However, the axis are switched (transposed) because a node that scrolls vertically needs
    // *horizontal* space to be reserved for a scrollbar
    let scrollbar_gutter = style.overflow().transpose().map(|overflow| match overflow {
        Overflow::Scroll => style.scrollbar_width(),
        _ => 0.0,
    });
    #[cfg(feature = "content_size")]
    let is_scroll_container = {
        let overflow = style.overflow();
        overflow.x.is_scroll_container() || overflow.y.is_scroll_container()
    };
    let mut content_box_inset = padding_border;
    content_box_inset.bottom += scrollbar_gutter.y;

    match direction {
        Direction::Ltr => content_box_inset.right += scrollbar_gutter.x,
        Direction::Rtl => content_box_inset.left += scrollbar_gutter.x,
    };

    let align_content = style.align_content().unwrap_or(AlignContent::STRETCH);
    let justify_content = style.justify_content().unwrap_or(JustifyContent::STRETCH);
    let align_items = style.align_items();
    let justify_items = style.justify_items();
    let proportional_column_sizing = style.proportional_column_sizing();
    // RINCH: a CSS table's rows ([`crate::Style::table_rows`]).
    let table_rows = style.table_rows().cloned();
    let table_sized = table_rows.as_ref().is_some_and(|t| t.sized);

    // Note: we avoid accessing the grid rows/columns methods more than once as this can
    // cause an expensive-ish computation
    let grid_template_columns = style.grid_template_columns();
    let grid_template_rows = style.grid_template_rows();
    let grid_auto_columns = style.grid_auto_columns();
    let grid_auto_rows = style.grid_auto_rows();

    let constrained_available_space = known_dimensions
        .or(preferred_size)
        .map(|size| size.map(AvailableSpace::Definite))
        .unwrap_or(available_space)
        .maybe_clamp(min_size, max_size)
        .maybe_max(padding_border_size);

    // RINCH: the block axis (rows) of a grid whose height is not definite has
    // indefinite available space, whatever its parent offers. Browsers lay a
    // box's block size out from its content (there is no min-content
    // constraint in the block axis, and a parent's definite height is not the
    // grid's), so `auto` and `fr` rows are content-sized: Chrome 156 gives an
    // auto-height grid of `overflow: hidden` cards holding 100px rows of 100px
    // in a 300px-tall column flex container, grid parent or `align-items:
    // start` row flex container. Taffy used the parent's definite height (it
    // shared that height among the auto rows) and a min-content constraint (it
    // sized them from the items' minimum contributions, zero for a scroll
    // container), so a grid flex item's automatic minimum height came out at
    // its gaps and the grid was shrunk below its content (rinch #2139).
    // A height from `known_dimensions` (a stretched or flexed item) or the
    // grid's own `height` is still definite, and the free space is shared.
    let block_size_is_definite = known_dimensions.height.or(preferred_size.height).is_some();
    let available_grid_space = Size {
        width: constrained_available_space
            .width
            .map_definite_value(|space| space - content_box_inset.horizontal_axis_sum()),
        height: if block_size_is_definite {
            constrained_available_space.height.map_definite_value(|space| space - content_box_inset.vertical_axis_sum())
        } else {
            AvailableSpace::MaxContent
        },
    };

    let outer_node_size =
        known_dimensions.or(preferred_size).maybe_clamp(min_size, max_size).maybe_max(padding_border_size);

    // The track sizing algorithm operates on the grid container's content box, so the min/max sizes
    // (which are border-box sizes) need converting to content-box sizes before being passed to it
    let inner_min_size = min_size.maybe_sub(content_box_inset.sum_axes());
    let inner_max_size = max_size.maybe_sub(content_box_inset.sum_axes());
    let inner_node_size = Size {
        width: outer_node_size.width.map(|space| space - content_box_inset.horizontal_axis_sum()),
        height: outer_node_size.height.map(|space| space - content_box_inset.vertical_axis_sum()),
    };

    debug_log!("parent_size", dbg:parent_size);
    debug_log!("outer_node_size", dbg:outer_node_size);
    debug_log!("inner_node_size", dbg:inner_node_size);

    // Short-circuit layout if the container's size is fully determined by the container's size and the run mode
    // is ComputeSize (and thus the container's size is all that we're interested in)
    // (RINCH: not for a table that grows to its rows.)
    if run_mode == RunMode::ComputeSize && !table_sized {
        if let Size { width: Some(width), height: Some(height) } = outer_node_size {
            return Err(LayoutOutput::from_outer_size(Size { width, height }));
        }

        // We can also short-circuit if the width is known and only the width has been requested.
        if inputs.axis == RequestedAxis::Horizontal {
            if let Some(width) = outer_node_size.width {
                return Err(LayoutOutput::from_outer_size(Size { width, height: 0.0 }));
            }
        }
    }

    // Absolutely positioned children do not take part in grid placement and do not create
    // implicit tracks, so they are excluded from the grid size estimate.
    let get_child_styles_iter = |node| {
        tree.child_ids(node).map(|child_node: NodeId| tree.get_grid_child_style(child_node)).filter(|style| {
            style.box_generation_mode() != BoxGenerationMode::None && style.position() != Position::Absolute
        })
    };
    let child_styles_iter = get_child_styles_iter(node);

    // 2. Resolve the explicit grid

    // This is very similar to the inner_node_size except if the inner_node_size is not definite but the node
    // has a min- or max- size style then that will be used in it's place.
    let auto_fit_container_size = outer_node_size
        .or(max_size)
        .or(min_size)
        .maybe_clamp(min_size, max_size)
        .maybe_max(padding_border_size)
        .maybe_sub(content_box_inset.sum_axes());

    // If the grid container has a definite size or max size in the relevant axis:
    //   - then the number of repetitions is the largest possible positive integer that does not cause the grid to overflow the content
    //     box of its grid container.
    // Otherwise, if the grid container has a definite min size in the relevant axis:
    //   - then the number of repetitions is the smallest possible positive integer that fulfills that minimum requirement
    // Otherwise, the specified track list repeats only once.
    let auto_repeat_fit_strategy = outer_node_size.or(max_size).map(|val| match val {
        Some(_) => AutoRepeatStrategy::MaxRepetitionsThatDoNotOverflow,
        None => AutoRepeatStrategy::MinRepetitionsThatDoOverflow,
    });

    // Compute the number of rows and columns in the explicit grid *template*
    // (explicit tracks from grid_areas are computed separately below)
    let (col_auto_repetition_count, grid_template_col_count) = compute_explicit_grid_size_in_axis(
        &style,
        auto_fit_container_size.width,
        auto_repeat_fit_strategy.width,
        |val, basis| tree.calc(val, basis),
        AbsoluteAxis::Horizontal,
    );
    let (row_auto_repetition_count, grid_template_row_count) = compute_explicit_grid_size_in_axis(
        &style,
        auto_fit_container_size.height,
        auto_repeat_fit_strategy.height,
        |val, basis| tree.calc(val, basis),
        AbsoluteAxis::Vertical,
    );

    // type CustomIdent<'a> = <<Tree as LayoutPartialTree>::CoreContainerStyle<'_> as CoreStyle>::CustomIdent;
    let mut name_resolver = NamedLineResolver::new(&style, col_auto_repetition_count, row_auto_repetition_count);

    // Clamp the explicit grid to MAX_GRID_TRACKS tracks in each axis
    // https://www.w3.org/TR/css-grid-1/#overlarge-grids
    let explicit_col_count = grid_template_col_count.max(name_resolver.area_column_count()).min(MAX_GRID_TRACKS);
    let explicit_row_count = grid_template_row_count.max(name_resolver.area_row_count()).min(MAX_GRID_TRACKS);

    name_resolver.set_explicit_column_count(explicit_col_count);
    name_resolver.set_explicit_row_count(explicit_row_count);

    // Build the per-line names of the explicit grid from the name resolver's collected pairs
    #[cfg(feature = "detailed_layout_info")]
    let detailed_column_line_names = name_resolver.detailed_line_names(AbsoluteAxis::Horizontal);
    #[cfg(feature = "detailed_layout_info")]
    let detailed_row_line_names = name_resolver.detailed_line_names(AbsoluteAxis::Vertical);

    // 3. Implicit Grid: Estimate Track Counts
    // Estimate the number of rows and columns in the implicit grid (= the entire grid)
    // This is necessary as part of placement. Doing it early here is a perf optimisation to reduce allocations.
    let (est_col_counts, est_row_counts) =
        compute_grid_size_estimate(explicit_col_count, explicit_row_count, child_styles_iter, Some(&name_resolver));

    // 4. Grid Item Placement
    // Match items (children) to a definite grid position (row start/end and column start/end position)
    let mut items = Vec::with_capacity(tree.child_count(node));
    let mut cell_occupancy_matrix = CellOccupancyMatrix::with_track_counts(est_col_counts, est_row_counts);
    let in_flow_children_iter = || {
        tree.child_ids(node)
            .enumerate()
            .map(|(index, child_node)| (index, child_node, tree.get_grid_child_style(child_node)))
            .filter(|(_, _, style)| {
                style.box_generation_mode() != BoxGenerationMode::None && style.position() != Position::Absolute
            })
    };
    place_grid_items(
        &mut cell_occupancy_matrix,
        &mut items,
        in_flow_children_iter,
        style.grid_auto_flow(),
        align_items,
        justify_items,
        &name_resolver,
    );

    // Extract track counts from previous step (auto-placement can expand the number of tracks)
    let final_col_counts = *cell_occupancy_matrix.track_counts(AbsoluteAxis::Horizontal);
    let final_row_counts = *cell_occupancy_matrix.track_counts(AbsoluteAxis::Vertical);

    // 5. Initialize Tracks
    // Initialize (explicit and implicit) grid tracks (and gutters)
    // This resolves the min and max track sizing functions for all tracks and gutters
    let mut columns = GridTrackVec::new();
    let mut rows = GridTrackVec::new();
    initialize_grid_tracks(
        &mut columns,
        final_col_counts,
        &style,
        AbsoluteAxis::Horizontal,
        col_auto_repetition_count,
        |column_index| cell_occupancy_matrix.column_is_occupied(column_index),
    );
    initialize_grid_tracks(
        &mut rows,
        final_row_counts,
        &style,
        AbsoluteAxis::Vertical,
        row_auto_repetition_count,
        |row_index| cell_occupancy_matrix.row_is_occupied(row_index),
    );

    drop(grid_template_rows);
    drop(grid_template_columns);
    drop(grid_auto_rows);
    drop(grid_auto_columns);
    drop(style);

    // 6. Track Sizing

    // Convert grid placements in origin-zero coordinates to indexes into the GridTrack (rows and columns) vectors
    // This computation is relatively trivial, but it requires the final number of negative (implicit) tracks in
    // each axis, and doing it up-front here means we don't have to keep repeating that calculation
    resolve_item_track_indexes(&mut items, final_col_counts, final_row_counts);
    // For each item, and in each axis, determine whether the item crosses any flexible (fr) tracks
    // Record this as a boolean (per-axis) on each item for later use in the track-sizing algorithm
    determine_if_item_crosses_flexible_or_intrinsic_tracks(&mut items, &columns, &rows);

    // Determine if the grid has any baseline aligned items
    let has_baseline_aligned_item = items.iter().any(|item| item.participates_in_baseline_alignment());

    // RINCH: an automatic-layout CSS table's percentage column
    // ([`crate::Style::proportional_column_sizing`]) resolves against the table's width less every
    // border-spacing (Blink: the table's content width less `(n + 1)` spacings), where a grid's
    // resolves against its content box, gaps included. The outer spacing is the table's padding,
    // so the gutters between the columns are what is left to take out (rinch #2333).
    let mut percent_columns_rescaled = false;
    if proportional_column_sizing {
        if let Some(width) = inner_node_size.width {
            percent_columns_rescaled =
                rescale_table_percent_columns(&mut columns, width, |val, basis| tree.calc(val, basis));
        }
    }

    Ok(Grid {
        direction,
        contain,
        padding,
        border,
        padding_border_size,
        min_size,
        max_size,
        preferred_size,
        height_holds_captions,
        stretch_height_limits,
        scrollbar_gutter,
        #[cfg(feature = "content_size")]
        is_scroll_container,
        content_box_inset,
        align_content,
        justify_content,
        align_items,
        justify_items,
        proportional_column_sizing,
        table_rows,
        table_sized,
        available_grid_space,
        inner_min_size,
        inner_max_size,
        inner_node_size,
        name_resolver,
        #[cfg(feature = "detailed_layout_info")]
        detailed_column_line_names,
        #[cfg(feature = "detailed_layout_info")]
        detailed_row_line_names,
        final_col_counts,
        final_row_counts,
        columns,
        rows,
        items,
        has_baseline_aligned_item,
        percent_columns_rescaled,
    })
}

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
    if !grid.available_grid_space.height.is_definite() {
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
