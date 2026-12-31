//! This module is a partial implementation of the CSS Grid Level 1 specification
//! <https://www.w3.org/TR/css-grid-1>
use crate::geometry::{Line, Point, Rect, Size};
use crate::style::AvailableSpace;
use crate::tree::{LayoutInput, LayoutOutput, NodeId, RequestedAxis, RunMode};
use crate::util::sys::{f32_max, f32_min, Vec};
use crate::{Direction, LayoutGridContainer};
use types::{GridTrack, NamedLineResolver};

#[cfg(feature = "detailed_layout_info")]
use crate::sys::{DefaultCheapStr, String};
#[cfg(feature = "detailed_layout_info")]
use crate::{CheapCloneStr, GridPlacement, OriginZeroGridPlacement};
#[cfg(feature = "detailed_layout_info")]
use types::{GridItem, GridTrackKind, TrackCounts};

pub(crate) use types::{GridCoordinate, GridLine, OriginZeroLine, MAX_GRID_TRACKS, MAX_OZ_LINE, MIN_OZ_LINE};

#[cfg(feature = "detailed_layout_info")]
pub use types::{GridLineNames, GridLineNamesIter};

mod alignment;
mod container;
mod container_size;
mod explicit_grid;
mod height_dependence;
mod implicit_grid;
mod item_alignment;
mod item_layout;
mod passes;
mod placement;
mod table_rows;
mod track_sizing;
mod types;
mod util;

/// Grid layout algorithm
/// This consists of a few phases:
///   - Resolving the explicit grid
///   - Placing items (which also resolves the implicit grid)
///   - Track (row/column) sizing
///   - Alignment & Final item placement
#[inline(never)]
pub fn compute_grid_layout<Tree: LayoutGridContainer>(
    tree: &mut Tree,
    node: NodeId,
    inputs: LayoutInput,
) -> LayoutOutput {
    // RINCH (#3177): this is on the recursion path (the track sizing passes and the final layout
    // of the items lay the items out), so it is a thin spine over the steps, each in its own
    // function: only the [`Grid`](container::Grid) and the container's size stay in this frame.
    // (Matched by reference: in a debug build, moving the grid out of the result would give this
    // frame a second copy of it.)
    let mut inputs = inputs;
    let mut setup = container::grid_setup(tree, node, &inputs);
    let (grid, table_height, mut container) = loop {
        let grid = match &mut setup {
            Ok(grid) => grid,
            Err(output) => return *output,
        };

        // 6. Track Sizing
        // (Also where only the height is asked for: that is the height at the width measured here. rinch #3998)
        let measures_width = grid.inner_node_size.width.is_none();
        let mut column_sum = passes::size_columns_initially(tree, grid);
        let table_height = passes::table_height(grid, &inputs);
        let row_sum = passes::size_rows_initially(tree, grid, &table_height);
        let width_is_of_the_rows = measures_width && passes::width_depends_on_rows(tree, grid);
        if width_is_of_the_rows && !inputs.available_space.width.is_definite() {
            column_sum = passes::size_columns_at_row_heights(tree, grid);
        }

        // 6. Compute container size
        let mut container = container_size::container_size(grid, &inputs, column_sum, row_sum);
        if width_is_of_the_rows {
            if let AvailableSpace::Definite(room) = inputs.available_space.width {
                container.border_box.width = passes::fit_content_width(tree, node, &inputs, room);
            }
        }

        // If only the container's size has been requested. (Where its height has, alone or with its
        // width, that is the one at the width found.)
        let is_sized_again = width_is_of_the_rows && inputs.axis != RequestedAxis::Horizontal;
        if inputs.run_mode == RunMode::ComputeSize && !is_sized_again {
            return LayoutOutput::from_outer_size(container.border_box);
        }

        if width_is_of_the_rows {
            // RINCH (rinch #3998): that was the measurement of the grid's width (a float's, a centred
            // item's); it is laid out from the start in it, as one that is given its width is.
            inputs.known_dimensions.width = Some(container.border_box.width);
            setup = container::grid_setup(tree, node, &inputs);
            continue;
        }
        break (grid, table_height, container);
    };

    // 7. Resolve percentage track base sizes
    container_size::resolve_percentage_track_base_sizes(tree, grid, &container);

    let reruns = passes::rerun_track_sizing(tree, grid, &inputs, &container, &table_height);
    container_size::update_container_size(grid, &mut container, &reruns);
    passes::size_rows_at_final_height(tree, grid, &container, &table_height);

    // 8. Track Alignment
    container_size::align_grid_tracks(grid, &container);

    // 9. Size, Align, and Position Grid Items
    item_layout::position_children(tree, node, grid, &container)
}

/// Information from the computation of grid
#[derive(Debug, Clone, PartialEq)]
#[cfg(feature = "detailed_layout_info")]
pub struct DetailedGridInfo<S: CheapCloneStr = DefaultCheapStr> {
    /// <https://drafts.csswg.org/css-grid-1/#grid-row>
    pub rows: DetailedGridTracksInfo<S>,
    /// <https://drafts.csswg.org/css-grid-1/#grid-column>
    pub columns: DetailedGridTracksInfo<S>,
    /// <https://drafts.csswg.org/css-grid-1/#grid-items>
    pub items: Vec<DetailedGridItemsInfo>,
}

#[cfg(feature = "detailed_layout_info")]
impl<S: CheapCloneStr> DetailedGridTracksInfo<S> {
    /// Resolve an absolute placement in this axis to physical start and end coordinates
    fn resolve_absolute_grid_axis(
        &self,
        placement: Line<GridPlacement<S>>,
        padding_start: f32,
        padding_end: f32,
        is_reversed: bool,
    ) -> Line<f32> {
        let track_counts = TrackCounts {
            negative_implicit: self.negative_implicit_tracks,
            explicit: self.explicit_tracks,
            positive_implicit: self.positive_implicit_tracks,
        };
        let min_line = -(track_counts.negative_implicit as i16);
        let max_line = (track_counts.explicit + track_counts.positive_implicit) as i16;
        let placement = self
            .line_names
            .resolve_line_names(&placement, self.explicit_tracks)
            .into_origin_zero(self.explicit_tracks)
            .map(|placement| match placement {
                OriginZeroGridPlacement::Line(line) if line.0 < min_line || line.0 > max_line => {
                    OriginZeroGridPlacement::Auto
                }
                placement => placement,
            })
            .resolve_absolutely_positioned_grid_tracks()
            .map(|line| line.and_then(|line| line.try_into_track_vec_index(track_counts).map(|index| index / 2)));
        let start_position = placement
            .start
            .and_then(|line| {
                self.positions
                    .get(line)
                    .map(|track| if is_reversed { track.end } else { track.start })
                    .or_else(|| self.positions.last().map(|track| if is_reversed { track.start } else { track.end }))
            })
            .unwrap_or(if is_reversed { padding_end } else { padding_start });
        let end_position = placement
            .end
            .and_then(|line| {
                line.checked_sub(1)
                    .and_then(|line| self.positions.get(line))
                    .map(|track| if is_reversed { track.start } else { track.end })
                    .or_else(|| self.positions.first().map(|track| if is_reversed { track.end } else { track.start }))
            })
            .unwrap_or(if is_reversed { padding_start } else { padding_end });

        Line { start: f32_min(start_position, end_position), end: f32_max(start_position, end_position) }
    }
}

#[cfg(feature = "detailed_layout_info")]
impl<S: CheapCloneStr> DetailedGridInfo<S> {
    /// Write the used row track sizes and line names to the passed writer in the resolved value
    /// format of the `grid-template-rows` property
    /// (see <https://www.w3.org/TR/css-grid-1/#resolved-track-list>)
    pub fn write_grid_template_rows(&self, out: &mut impl core::fmt::Write) -> core::fmt::Result {
        self.rows.write_track_list(out)
    }

    /// Write the used column track sizes and line names to the passed writer in the resolved value
    /// format of the `grid-template-columns` property
    /// (see <https://www.w3.org/TR/css-grid-1/#resolved-track-list>)
    pub fn write_grid_template_columns(&self, out: &mut impl core::fmt::Write) -> core::fmt::Result {
        self.columns.write_track_list(out)
    }

    /// Serialize the used row track sizes and line names in the resolved value format of the
    /// `grid-template-rows` property (see <https://www.w3.org/TR/css-grid-1/#resolved-track-list>)
    pub fn grid_template_rows(&self) -> String {
        self.rows.to_track_list_string()
    }

    /// Serialize the used column track sizes and line names in the resolved value format of the
    /// `grid-template-columns` property (see <https://www.w3.org/TR/css-grid-1/#resolved-track-list>)
    pub fn grid_template_columns(&self) -> String {
        self.columns.to_track_list_string()
    }

    /// Resolve the physical grid area for an absolutely positioned box from its grid placement.
    /// The padding box and returned area use coordinates relative to the grid container's border box.
    pub fn resolve_absolute_grid_area(
        &self,
        grid_row: Line<GridPlacement<S>>,
        grid_column: Line<GridPlacement<S>>,
        direction: Direction,
        padding_box: Rect<f32>,
    ) -> Rect<f32> {
        let columns = self.columns.resolve_absolute_grid_axis(
            grid_column,
            padding_box.left,
            padding_box.right,
            direction.is_rtl(),
        );
        let rows = self.rows.resolve_absolute_grid_axis(grid_row, padding_box.top, padding_box.bottom, false);
        Rect { left: columns.start, right: columns.end, top: rows.start, bottom: rows.end }
    }

    /// Compute the location and size of the grid area occupied by the item at `item_index` (an
    /// index into [`DetailedGridInfo::items`]), relative to the grid container's border box.
    ///
    /// The edges resolve to the edges of the tracks bounding the item's grid area (a start line
    /// resolves to the start of the track that follows it and an end line to the end of the track
    /// that precedes it), so the area excludes any gutter or content-alignment spacing around it.
    ///
    /// Returns `None` if `item_index` is out of bounds.
    pub fn item_grid_area(&self, item_index: usize) -> Option<(Point<f32>, Size<f32>)> {
        let item = self.items.get(item_index)?;
        let start_col = self.columns.positions[item.column_start as usize - 1];
        let end_col = self.columns.positions[item.column_end as usize - 2];
        let left = f32_min(start_col.start, end_col.start);
        let right = f32_max(start_col.end, end_col.end);
        let top = self.rows.positions[item.row_start as usize - 1].start;
        let bottom = self.rows.positions[item.row_end as usize - 2].end;
        Some((Point { x: left, y: top }, Size { width: right - left, height: bottom - top }))
    }
}

/// Information from the computation of grids tracks
#[derive(Debug, Clone, PartialEq)]
#[cfg(feature = "detailed_layout_info")]
pub struct DetailedGridTracksInfo<S: CheapCloneStr = DefaultCheapStr> {
    /// Number of leading implicit grid tracks
    pub negative_implicit_tracks: u16,
    /// Number of explicit grid tracks
    pub explicit_tracks: u16,
    /// Number of trailing implicit grid tracks
    pub positive_implicit_tracks: u16,

    /// The start and end position of each track relative to the grid container's border box.
    /// These positions account for the container's border and padding, the `gap` property,
    /// content alignment (`align-content`/`justify-content`), and collapsed tracks.
    pub positions: Vec<Line<f32>>,

    /// The names of each *explicit* grid line. Stored line `i` (0-indexed) bounds the start of
    /// explicit track `i`; use [`DetailedGridTracksInfo::names_for_line`] or
    /// [`DetailedGridTracksInfo::iter_line_names`] for indices relative to the full grid
    /// (including implicit tracks). Empty if the grid has no named lines.
    pub line_names: GridLineNames<S>,
}

#[cfg(feature = "detailed_layout_info")]
impl<S: CheapCloneStr> DetailedGridTracksInfo<S> {
    /// Get the start and end position of each track relative to the grid container's border box
    fn positions_from_grid_track_layout(grid_tracks: &[GridTrack]) -> Vec<Line<f32>> {
        grid_tracks
            .iter()
            .filter(|track| track.kind == GridTrackKind::Track)
            .map(|track| Line { start: track.offset, end: track.offset + track.base_size })
            .collect()
    }

    /// Construct DetailedGridTracksInfo from TrackCounts and GridTracks
    fn from_grid_tracks_and_track_count(
        track_count: TrackCounts,
        grid_tracks: Vec<GridTrack>,
        line_names: GridLineNames<S>,
    ) -> Self {
        DetailedGridTracksInfo {
            negative_implicit_tracks: track_count.negative_implicit,
            explicit_tracks: track_count.explicit,
            positive_implicit_tracks: track_count.positive_implicit,
            positions: DetailedGridTracksInfo::<S>::positions_from_grid_track_layout(&grid_tracks),
            line_names,
        }
    }

    /// The names of the grid line with the passed 0-indexed line index, where line `i` bounds
    /// the start of track `i` of the full grid (including implicit tracks).
    /// Returns an empty slice if the line has no names or the index is out of range.
    pub fn names_for_line(&self, line_index: usize) -> &[S] {
        match line_index.checked_sub(self.negative_implicit_tracks as usize) {
            Some(stored_index) => self.line_names.line(stored_index),
            None => &[],
        }
    }

    /// Iterate over the name group (`&[S]`) of each grid line of the full grid (including
    /// implicit tracks) in line order, yielding empty groups for unnamed (implicit) lines.
    /// Yields nothing if the grid has no named lines.
    pub fn iter_line_names(&self) -> GridLineNamesIter<'_, S> {
        if self.line_names.is_empty() {
            return self.line_names.iter();
        }
        let total_line_count = self.positions.len() + 1;
        let leading_empty = self.negative_implicit_tracks as usize;
        let trailing_empty = total_line_count.saturating_sub(leading_empty + self.line_names.line_count());
        self.line_names.iter_padded(leading_empty, trailing_empty)
    }

    /// Write the used track sizes and line names of this axis to the passed writer in the
    /// resolved value format of the `grid-template-rows`/`grid-template-columns` properties
    /// (see <https://www.w3.org/TR/css-grid-1/#resolved-track-list>)
    pub fn write_track_list(&self, out: &mut impl core::fmt::Write) -> core::fmt::Result {
        /// Write a bracketed line name group (e.g. `[foo bar]`)
        fn write_line_names<S: CheapCloneStr>(out: &mut impl core::fmt::Write, names: &[S]) -> core::fmt::Result {
            out.write_char('[')?;
            for (i, name) in names.iter().enumerate() {
                if i != 0 {
                    out.write_char(' ')?;
                }
                out.write_str(name.as_ref())?;
            }
            out.write_char(']')
        }

        if self.positions.is_empty() {
            return out.write_str("none");
        }

        let mut needs_space = false;
        for (track_index, position) in self.positions.iter().enumerate() {
            let names = self.names_for_line(track_index);
            if !names.is_empty() {
                if needs_space {
                    out.write_char(' ')?;
                }
                write_line_names(out, names)?;
                needs_space = true;
            }
            if needs_space {
                out.write_char(' ')?;
            }
            write!(out, "{}px", position.end - position.start)?;
            needs_space = true;
        }
        let trailing_names = self.names_for_line(self.positions.len());
        if !trailing_names.is_empty() {
            out.write_char(' ')?;
            write_line_names(out, trailing_names)?;
        }
        Ok(())
    }

    /// Serialize the used track sizes and line names of this axis in the resolved value format of
    /// the `grid-template-rows`/`grid-template-columns` properties
    /// (see <https://www.w3.org/TR/css-grid-1/#resolved-track-list>)
    pub fn to_track_list_string(&self) -> String {
        let mut out = String::new();
        self.write_track_list(&mut out).expect("writing to a String cannot fail");
        out
    }
}

/// Grid area information from the placement algorithm
///
/// The values is 1-indexed grid line numbers bounding the area.
/// This matches the Chrome and Firefox's format as of 2nd Jan 2024.
#[derive(Debug, Clone, PartialEq)]
#[cfg(feature = "detailed_layout_info")]
pub struct DetailedGridItemsInfo {
    /// row-start with 1-indexed grid line numbers
    pub row_start: u16,
    /// row-end with 1-indexed grid line numbers
    pub row_end: u16,
    /// column-start with 1-indexed grid line numbers
    pub column_start: u16,
    /// column-end with 1-indexed grid line numbers
    pub column_end: u16,
}

/// Grid area information from the placement algorithm
#[cfg(feature = "detailed_layout_info")]
impl DetailedGridItemsInfo {
    /// Construct from GridItems
    #[inline(always)]
    fn from_grid_item(grid_item: &GridItem) -> Self {
        /// Conversion from the indexes of Vec<GridTrack> into 1-indexed grid line numbers. See [`GridItem::row_indexes`] or [`GridItem::column_indexes`]
        #[inline(always)]
        fn to_one_indexed_grid_line(grid_track_index: u16) -> u16 {
            grid_track_index / 2 + 1
        }

        DetailedGridItemsInfo {
            row_start: to_one_indexed_grid_line(grid_item.row_indexes.start),
            row_end: to_one_indexed_grid_line(grid_item.row_indexes.end),
            column_start: to_one_indexed_grid_line(grid_item.column_indexes.start),
            column_end: to_one_indexed_grid_line(grid_item.column_indexes.end),
        }
    }
}

/// RINCH: scale a CSS table's percentage columns so that, resolved against the grid's content
/// width `width` as every grid track is, each comes out as its percentage of `width` less the
/// gutters between the columns: the basis a table's percentage column has (rinch #2333; Blink
/// leaves every border-spacing out of it). Returns whether there were gutters to take out.
fn rescale_table_percent_columns(columns: &mut [GridTrack], width: f32, calc: impl Fn(*const (), f32) -> f32) -> bool {
    use crate::CompactLength;
    let gutters: f32 = columns
        .iter()
        .filter(|t| t.kind == types::GridTrackKind::Gutter && !t.is_collapsed)
        .filter_map(|t| t.max_track_sizing_function.definite_value(Some(width), &calc))
        .sum();
    if gutters <= 0.0 || width <= 0.0 {
        return false;
    }
    let scale = f32_max(0.0, width - gutters) / width;
    for track in columns.iter_mut().filter(|t| t.kind == types::GridTrackKind::Track) {
        let max = track.max_track_sizing_function.into_raw();
        if max.tag() == CompactLength::PERCENT_TAG {
            track.max_track_sizing_function = crate::MaxTrackSizingFunction::percent(max.value() * scale);
        }
        let min = track.min_track_sizing_function.into_raw();
        if min.tag() == CompactLength::PERCENT_TAG {
            track.min_track_sizing_function = crate::MinTrackSizingFunction::percent(min.value() * scale);
        }
    }
    true
}
