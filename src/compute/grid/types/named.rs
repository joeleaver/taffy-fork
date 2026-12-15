//! Code for resolving name grid lines and areas

use crate::{
    CheapCloneStr, GenericGridTemplateComponent, GenericRepetition as _, GridAreaAxis, GridAreaEnd, GridContainerStyle,
    GridPlacement, GridTemplateArea, Line, NonNamedGridPlacement, RepetitionCount,
};
use core::{borrow::Borrow, cmp::Ordering, fmt::Debug};

use super::{GridLine, MAX_GRID_TRACKS};
#[cfg(feature = "detailed_layout_info")]
use crate::geometry::AbsoluteAxis;
// use alloc::fmt::format;
use crate::sys::{format, Map, Vec};
use smallvec::{smallvec, SmallVec};

/// Wrap an `AsRef<str>` type with a type which implements Hash by first
/// deferring to the underlying `&str`'s implementation of Hash.
#[derive(Debug, Clone)]
pub(crate) struct StrHasher<T: CheapCloneStr>(pub T);
impl<T: CheapCloneStr> PartialOrd for StrHasher<T> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl<T: CheapCloneStr> Ord for StrHasher<T> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0.as_ref().cmp(other.0.as_ref())
    }
}
impl<T: CheapCloneStr> PartialEq for StrHasher<T> {
    fn eq(&self, other: &Self) -> bool {
        other.0.as_ref() == self.0.as_ref()
    }
}
impl<T: CheapCloneStr> Eq for StrHasher<T> {}
#[cfg(feature = "std")]
impl<T: CheapCloneStr> std::hash::Hash for StrHasher<T> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.0.as_ref().hash(state)
    }
}
impl<T: CheapCloneStr> Borrow<str> for StrHasher<T> {
    fn borrow(&self) -> &str {
        self.0.as_ref()
    }
}

/// The one-indexed line positions of a single grid line name. Inline capacity of 4 keeps the
/// type the same size as `Vec<u32>` (24 bytes) while avoiding a heap allocation for names
/// mapping to at most 4 lines (the common case)
pub(crate) type LinePositions = SmallVec<[u32; 4]>;

/// Map from a grid line name to its one-indexed line positions
type NamedGridLinesMap<S> = Map<StrHasher<S>, LinePositions>;

/// Resolver for named placements in one grid axis
struct NamedLineResolverAxis<'a, S: CheapCloneStr> {
    /// Named lines and their one-indexed positions
    lines: &'a NamedGridLinesMap<S>,
    /// Number of explicit tracks in this axis
    explicit_track_count: u16,
}

/// Resolver that takes grid lines names and area names as input and can then be used to
/// resolve line names of grid placement properties into line numbers.
pub(crate) struct NamedLineResolver<S: CheapCloneStr> {
    /// Map of row line names to line numbers. Each line name may correspond to multiple lines
    /// so we store a `SmallVec`
    row_lines: NamedGridLinesMap<S>,
    /// Map of column line names to line numbers. Each line name may correspond to multiple lines
    /// so we store a `SmallVec`
    column_lines: NamedGridLinesMap<S>,
    /// Map of area names to area definitions (start and end lines numbers in each axis)
    areas: Map<StrHasher<S>, GridTemplateArea<S>>,
    /// Number of columns implied by grid area definitions
    area_column_count: u16,
    /// Number of rows implied by grid area definitions
    area_row_count: u16,
    /// The number of explicit columns in the grid. This is an *input* to the `NamedLineResolver` and is
    /// used when computing the fallback line when a non-existent named line is specified.
    explicit_column_count: u16,
    /// The number of explicit rows in the grid. This is an *input* to the `NamedLineResolver` and is
    /// used when computing the fallback line when a non-existent named line is specified.
    explicit_row_count: u16,
    /// The (1-indexed line number, name) pairs of every named column line, in source order
    /// (template names before `grid-template-areas`-generated names)
    #[cfg(feature = "detailed_layout_info")]
    column_line_name_pairs: Vec<(u32, S)>,
    /// The (1-indexed line number, name) pairs of every named row line, in source order
    /// (template names before `grid-template-areas`-generated names)
    #[cfg(feature = "detailed_layout_info")]
    row_line_name_pairs: Vec<(u32, S)>,
}

/// Utility function to create or update an entry in a line name map
fn upsert_line_name_map<S: CheapCloneStr>(map: &mut NamedGridLinesMap<S>, key: S, value: u32) {
    map.entry(StrHasher(key)).and_modify(|lines| lines.push(value)).or_insert_with(|| smallvec![value]);
}

impl<S: CheapCloneStr> NamedLineResolverAxis<'_, S> {
    /// Resolve named lines and spans into numeric placements
    fn resolve_line_names(&self, line: &Line<GridPlacement<S>>) -> Line<NonNamedGridPlacement> {
        let start_holder;
        let start_line_resolved = if let GridPlacement::NamedLine(name, idx) = &line.start {
            start_holder = GridPlacement::Line(self.find_line_index(name, *idx as i32, GridAreaEnd::Start));
            &start_holder
        } else {
            &line.start
        };

        let end_holder;
        let end_line_resolved = if let GridPlacement::NamedLine(name, idx) = &line.end {
            end_holder = GridPlacement::Line(self.find_line_index(name, *idx as i32, GridAreaEnd::End));
            &end_holder
        } else {
            &line.end
        };

        // If both the *-start and *-end values of its grid-placement properties specify a line, its grid span is implicit.
        // If it has an explicit span value, its grid span is explicit.
        // Otherwise, its grid span is automatic:
        //   - if it is subgridded in that axis, its grid span is determined from its <line-name-list>;
        //   - otherwise its grid span is 1.
        //
        // <https://drafts.csswg.org/css-grid-2/#grid-span>
        match (&start_line_resolved, &end_line_resolved) {
            // `<line> / span <name> N`: the Nth line with the name after the start line
            (GridPlacement::Line(start_line), GridPlacement::NamedSpan(name, idx)) => {
                let end_line = self.find_span_line(name, *idx, GridAreaEnd::End, *start_line);
                Line { start: NonNamedGridPlacement::Line(*start_line), end: NonNamedGridPlacement::Line(end_line) }
            }
            // `span <name> N / <line>`: the Nth line with the name before the end line, counting
            // back from it (the nearest is the first)
            (GridPlacement::NamedSpan(name, idx), GridPlacement::Line(end_line)) => {
                let start_line = self.find_span_line(name, *idx, GridAreaEnd::Start, *end_line);
                Line { start: NonNamedGridPlacement::Line(start_line), end: NonNamedGridPlacement::Line(*end_line) }
            }
            (start, end) => Line {
                start: match start {
                    GridPlacement::Auto => NonNamedGridPlacement::Auto,
                    GridPlacement::Line(grid_line) => NonNamedGridPlacement::Line(*grid_line),
                    GridPlacement::Span(span) => NonNamedGridPlacement::Span(*span),
                    GridPlacement::NamedSpan(_, _) => NonNamedGridPlacement::Span(1),
                    _ => unreachable!(),
                },
                end: match end {
                    GridPlacement::Auto => NonNamedGridPlacement::Auto,
                    GridPlacement::Line(grid_line) => NonNamedGridPlacement::Line(*grid_line),
                    GridPlacement::Span(span) => NonNamedGridPlacement::Span(*span),
                    GridPlacement::NamedSpan(_, _) => NonNamedGridPlacement::Span(1),
                    _ => unreachable!(),
                },
            },
        }
    }

    /// The sorted one-indexed lines that carry the passed name: the lines named so, or failing
    /// that the implicit `<name>-start` / `<name>-end` lines of an area. Empty if neither exists.
    fn lines_named(&self, name: &S, end: GridAreaEnd) -> &[u32] {
        let name = name.as_ref();
        if let Some(lines) = self.lines.get(name) {
            return lines;
        }
        // TODO: eliminate string allocations
        let implicit_name = match end {
            GridAreaEnd::Start => format!("{name}-start"),
            GridAreaEnd::End => format!("{name}-end"),
        };
        self.lines.get(&*implicit_name).map(|lines| &lines[..]).unwrap_or(&[])
    }

    /// The position of a grid line counted from the first explicit line (`1`), so that the
    /// implicit lines before the explicit grid are `0`, `-1`, ...
    fn line_position(&self, line: GridLine) -> i64 {
        let line = line.as_i16() as i64;
        if line < 0 {
            // `-1` is the last explicit line, `explicit_track_count + 1`
            self.explicit_track_count as i64 + 2 + line
        } else {
            line
        }
    }

    /// The grid line at a position counted as in [`Self::line_position`]: lines before the
    /// explicit grid (position `0` and below) are expressed as negative lines
    fn grid_line_at(&self, position: i64) -> GridLine {
        let line = if position >= 1 { position } else { position - (self.explicit_track_count as i64 + 2) };
        GridLine::from(line.clamp(i16::MIN as i64, i16::MAX as i64) as i16)
    }

    /// Resolve the grid line for `<name> N` (`<name>` alone is `<name> 1`).
    ///
    /// A positive N counts the lines with the name from the start of the explicit grid, a
    /// negative one counts them back from its end. If fewer lines carry the name, all implicit
    /// lines are assumed to carry it: the count goes on into the implicit lines after the
    /// explicit grid (N > 0) or before it (N < 0). A name no line carries is that case with no
    /// named lines at all.
    ///
    /// <https://drafts.csswg.org/css-grid-2/#line-placement>
    fn find_line_index(&self, name: &S, idx: i32, end: GridAreaEnd) -> GridLine {
        // An index of 0 is used to represent "no index specified".
        let idx = if idx == 0 { 1 } else { idx as i64 };
        let lines = self.lines_named(name, end);
        let count = lines.len() as i64;
        let explicit_line_count = self.explicit_track_count as i64 + 1;
        let position = if idx > 0 {
            match lines.get(idx as usize - 1) {
                Some(&line) => line as i64,
                None => explicit_line_count + (idx - count),
            }
        } else if -idx <= count {
            lines[(count + idx) as usize] as i64
        } else {
            1 - (-idx - count)
        };
        self.grid_line_at(position)
    }

    /// Resolve the grid line that `span <name> N` reaches from the passed line: the Nth line
    /// with the name after `from` (`end` is [`GridAreaEnd::End`]) or before it
    /// ([`GridAreaEnd::Start`]), counting outward from `from`.
    ///
    /// If fewer lines carry the name, the implicit lines on the side of the explicit grid the
    /// search goes towards are assumed to carry it (those beyond `from`, when `from` is itself
    /// already past the explicit grid).
    ///
    /// <https://drafts.csswg.org/css-grid-2/#grid-placement-span-int>
    fn find_span_line(&self, name: &S, idx: u16, end: GridAreaEnd, from: GridLine) -> GridLine {
        let idx = idx.max(1) as i64;
        let from = self.line_position(from);
        let lines = self.lines_named(name, end);
        let position = match end {
            GridAreaEnd::End => {
                let after = &lines[lines.partition_point(|&line| line as i64 <= from)..];
                match after.get(idx as usize - 1) {
                    Some(&line) => line as i64,
                    None => from.max(self.explicit_track_count as i64 + 1) + (idx - after.len() as i64),
                }
            }
            GridAreaEnd::Start => {
                let before = &lines[..lines.partition_point(|&line| (line as i64) < from)];
                match before.len().checked_sub(idx as usize) {
                    Some(i) => before[i] as i64,
                    None => from.min(1) - (idx - before.len() as i64),
                }
            }
        };
        self.grid_line_at(position)
    }
}

impl<S: CheapCloneStr> NamedLineResolver<S> {
    /// Create and initialise a new `NamedLineResolver`
    pub(crate) fn new(
        style: &impl GridContainerStyle<CustomIdent = S>,
        column_auto_repetitions: u16,
        row_auto_repetitions: u16,
    ) -> Self {
        let mut areas: Map<StrHasher<S>, GridTemplateArea<_>> = Map::new();
        let mut column_lines: NamedGridLinesMap<S> = Map::new();
        let mut row_lines: NamedGridLinesMap<S> = Map::new();

        #[cfg(feature = "detailed_layout_info")]
        let mut column_line_name_pairs: Vec<(u32, S)> = Vec::new();
        #[cfg(feature = "detailed_layout_info")]
        let mut row_line_name_pairs: Vec<(u32, S)> = Vec::new();

        let mut current_line = 0;
        if let Some(mut column_tracks) = style.grid_template_columns() {
            if let Some(column_line_names_iter) = style.grid_template_column_names() {
                for line_names in column_line_names_iter {
                    current_line += 1;
                    for line_name in line_names.into_iter() {
                        #[cfg(feature = "detailed_layout_info")]
                        column_line_name_pairs.push((current_line, line_name.clone()));
                        upsert_line_name_map(&mut column_lines, line_name.clone(), current_line);
                    }

                    if let Some(GenericGridTemplateComponent::Repeat(repeat)) = column_tracks.next() {
                        let repeat_count = match repeat.count() {
                            RepetitionCount::Count(count) => count,
                            RepetitionCount::AutoFill | RepetitionCount::AutoFit => column_auto_repetitions,
                        };

                        // Line name sets are positional: set `i` names the `i`th line of each
                        // repetition, and the final line name set of each repetition collapses
                        // with the first line name set of the following one. An empty list means
                        // the repetition's lines are unnamed; any other length must be exactly
                        // `track_count + 1` (one set per line, including both edge lines).
                        let line_name_set_count = repeat.lines_names().len() as u32;
                        let lines_per_repetition = repeat.track_count() as u32;
                        assert!(
                            line_name_set_count == 0 || line_name_set_count == lines_per_repetition + 1,
                            "grid template repetition must have no line name sets or exactly track count + 1 of them ({} tracks but {} line name sets)",
                            lines_per_repetition,
                            line_name_set_count,
                        );

                        for _ in 0..repeat_count {
                            for (line, line_name_set) in (current_line..).zip(repeat.lines_names()) {
                                for line_name in line_name_set {
                                    #[cfg(feature = "detailed_layout_info")]
                                    column_line_name_pairs.push((line, line_name.clone()));
                                    upsert_line_name_map(&mut column_lines, line_name.clone(), line);
                                }
                            }
                            current_line += lines_per_repetition;

                            // Names for lines beyond the maximum track limit are never resolvable:
                            // stop generating them (the explicit grid is clamped to MAX_GRID_TRACKS)
                            if current_line > MAX_GRID_TRACKS as u32 {
                                break;
                            }
                        }
                        // Last line name set collapses with following line name set
                        if repeat_count > 0 {
                            current_line = current_line.saturating_sub(1);
                        }
                    }
                }
            }
        }

        let mut current_line = 0;
        if let Some(mut row_tracks) = style.grid_template_rows() {
            if let Some(row_line_names_iter) = style.grid_template_row_names() {
                for line_names in row_line_names_iter {
                    current_line += 1;
                    for line_name in line_names.into_iter() {
                        #[cfg(feature = "detailed_layout_info")]
                        row_line_name_pairs.push((current_line, line_name.clone()));
                        upsert_line_name_map(&mut row_lines, line_name.clone(), current_line);
                    }

                    if let Some(GenericGridTemplateComponent::Repeat(repeat)) = row_tracks.next() {
                        let repeat_count = match repeat.count() {
                            RepetitionCount::Count(count) => count,
                            RepetitionCount::AutoFill | RepetitionCount::AutoFit => row_auto_repetitions,
                        };

                        // Line name sets are positional: set `i` names the `i`th line of each
                        // repetition, and the final line name set of each repetition collapses
                        // with the first line name set of the following one. An empty list means
                        // the repetition's lines are unnamed; any other length must be exactly
                        // `track_count + 1` (one set per line, including both edge lines).
                        let line_name_set_count = repeat.lines_names().len() as u32;
                        let lines_per_repetition = repeat.track_count() as u32;
                        assert!(
                            line_name_set_count == 0 || line_name_set_count == lines_per_repetition + 1,
                            "grid template repetition must have no line name sets or exactly track count + 1 of them ({} tracks but {} line name sets)",
                            lines_per_repetition,
                            line_name_set_count,
                        );

                        for _ in 0..repeat_count {
                            for (line, line_name_set) in (current_line..).zip(repeat.lines_names()) {
                                for line_name in line_name_set {
                                    #[cfg(feature = "detailed_layout_info")]
                                    row_line_name_pairs.push((line, line_name.clone()));
                                    upsert_line_name_map(&mut row_lines, line_name.clone(), line);
                                }
                            }
                            current_line += lines_per_repetition;

                            // Names for lines beyond the maximum track limit are never resolvable:
                            // stop generating them (the explicit grid is clamped to MAX_GRID_TRACKS)
                            if current_line > MAX_GRID_TRACKS as u32 {
                                break;
                            }
                        }
                        // Last line name set collapses with following line name set
                        if repeat_count > 0 {
                            current_line = current_line.saturating_sub(1);
                        }
                    }
                }
            }
        }
        // The size of the area template may be larger than the extents of the named areas
        // due to unnamed (`.`) cells, so it is taken from the style rather than being derived
        // from the areas themselves.
        let area_column_count = style.grid_template_area_column_count();
        let area_row_count = style.grid_template_area_row_count();
        if let Some(area_iter) = style.grid_template_areas() {
            for area in area_iter.into_iter() {
                // TODO: Investigate eliminating clones
                areas.insert(StrHasher(area.name.clone()), area.clone());

                let col_start_name = S::from(format!("{}-start", area.name.as_ref()));
                #[cfg(feature = "detailed_layout_info")]
                column_line_name_pairs.push((area.column_start as u32, col_start_name.clone()));
                upsert_line_name_map(&mut column_lines, col_start_name, area.column_start as u32);
                let col_end_name = S::from(format!("{}-end", area.name.as_ref()));
                #[cfg(feature = "detailed_layout_info")]
                column_line_name_pairs.push((area.column_end as u32, col_end_name.clone()));
                upsert_line_name_map(&mut column_lines, col_end_name, area.column_end as u32);
                let row_start_name = S::from(format!("{}-start", area.name.as_ref()));
                #[cfg(feature = "detailed_layout_info")]
                row_line_name_pairs.push((area.row_start as u32, row_start_name.clone()));
                upsert_line_name_map(&mut row_lines, row_start_name, area.row_start as u32);
                let row_end_name = S::from(format!("{}-end", area.name.as_ref()));
                #[cfg(feature = "detailed_layout_info")]
                row_line_name_pairs.push((area.row_end as u32, row_end_name.clone()));
                upsert_line_name_map(&mut row_lines, row_end_name, area.row_end as u32);
            }
        }

        // Sort and dedup lines for each column name
        for lines in column_lines.values_mut() {
            lines.sort_unstable();
            lines.dedup();
        }
        // Sort and dedup lines for each row name
        for lines in row_lines.values_mut() {
            lines.sort_unstable();
            lines.dedup();
        }

        Self {
            area_column_count,
            area_row_count,
            explicit_column_count: 0, // Overwritten later
            explicit_row_count: 0,    // Overwritten later
            areas,
            row_lines,
            column_lines,
            #[cfg(feature = "detailed_layout_info")]
            column_line_name_pairs,
            #[cfg(feature = "detailed_layout_info")]
            row_line_name_pairs,
        }
    }

    /// Build the per-line name groups of the explicit grid in the passed axis as a
    /// [`GridLineNames`], with `repeat()`s expanded and including the implicit
    /// `<name>-start`/`<name>-end` names generated by `grid-template-areas`.
    ///
    /// Line indices are relative to the explicit grid (line 0 = start of the first explicit track).
    #[cfg(feature = "detailed_layout_info")]
    pub(crate) fn detailed_line_names(&self, axis: AbsoluteAxis) -> GridLineNames<S> {
        let (pairs, explicit_track_count) = match axis {
            AbsoluteAxis::Horizontal => (&self.column_line_name_pairs, self.explicit_column_count),
            AbsoluteAxis::Vertical => (&self.row_line_name_pairs, self.explicit_row_count),
        };

        if pairs.is_empty() {
            return GridLineNames::default();
        }

        // Stable sort by line number preserves the source order of names within each line
        // (template names before area-generated names)
        let mut sorted_pairs: Vec<&(u32, S)> = pairs.iter().collect();
        sorted_pairs.sort_by_key(|(line, _)| *line);

        let line_count = explicit_track_count as usize + 1;
        let mut line_names = GridLineNames::with_capacity(sorted_pairs.len(), line_count + 1);
        let mut pair_iter = sorted_pairs.into_iter().peekable();
        for line in 1..=(line_count as u32) {
            line_names.start_line();
            while let Some(&&(pair_line, ref name)) = pair_iter.peek() {
                if pair_line != line {
                    break;
                }
                pair_iter.next();
                if !line_names.current_line_contains(name.as_ref()) {
                    line_names.push_name(name.clone());
                }
            }
        }
        line_names
    }

    /// Resolve named lines for both the `start` and `end` of a row-axis grid placement
    #[inline(always)]
    pub(crate) fn resolve_row_names(&self, line: &Line<GridPlacement<S>>) -> Line<NonNamedGridPlacement> {
        self.resolve_line_names(line, GridAreaAxis::Row)
    }

    /// Resolve named lines for both the `start` and `end` of a column-axis grid placement
    #[inline(always)]
    pub(crate) fn resolve_column_names(&self, line: &Line<GridPlacement<S>>) -> Line<NonNamedGridPlacement> {
        self.resolve_line_names(line, GridAreaAxis::Column)
    }

    /// Resolve named lines for both the `start` and `end` of a grid placement
    #[inline(always)]
    pub(crate) fn resolve_line_names(
        &self,
        line: &Line<GridPlacement<S>>,
        axis: GridAreaAxis,
    ) -> Line<NonNamedGridPlacement> {
        match axis {
            GridAreaAxis::Row => {
                NamedLineResolverAxis { lines: &self.row_lines, explicit_track_count: self.explicit_row_count }
            }
            GridAreaAxis::Column => {
                NamedLineResolverAxis { lines: &self.column_lines, explicit_track_count: self.explicit_column_count }
            }
        }
        .resolve_line_names(line)
    }

    /// Move the row and column line-name maps into the detailed grid information (leaving the
    /// resolver's own maps empty: it is done with once the grid is laid out)
    #[cfg(feature = "detailed_layout_info")]
    pub(crate) fn populate_detailed_line_resolvers(
        &mut self,
        rows: &mut GridLineNames<S>,
        columns: &mut GridLineNames<S>,
    ) {
        rows.resolver = core::mem::take(&mut self.row_lines);
        columns.resolver = core::mem::take(&mut self.column_lines);
    }

    /// Get the number of columns defined by the grid areas
    pub(crate) fn area_column_count(&self) -> u16 {
        self.area_column_count
    }

    /// Get the number of rows defined by the grid areas
    pub(crate) fn area_row_count(&self) -> u16 {
        self.area_row_count
    }

    /// Set the number of columns in the explicit grid
    pub(crate) fn set_explicit_column_count(&mut self, count: u16) {
        self.explicit_column_count = count;
    }

    /// Set the number of rows in the explicit grid
    pub(crate) fn set_explicit_row_count(&mut self, count: u16) {
        self.explicit_row_count = count;
    }
}

impl<S: CheapCloneStr> Debug for NamedLineResolver<S> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        writeln!(f, "Grid Areas:")?;
        for area in self.areas.values() {
            writeln!(
                f,
                "{}: row:{}/{} col: {}/{}",
                area.name.as_ref(),
                area.row_start,
                area.row_end,
                area.column_start,
                area.column_end
            )?;
        }

        writeln!(f, "Grid Rows:")?;
        for (name, lines) in self.row_lines.iter() {
            write!(f, "{}: ", name.0.as_ref())?;
            for line in lines {
                write!(f, "{line}  ")?;
            }
            writeln!(f)?;
        }

        writeln!(f, "Grid Columns:")?;
        for (name, lines) in self.column_lines.iter() {
            write!(f, "{}: ", name.0.as_ref())?;
            for line in lines {
                write!(f, "{line}  ")?;
            }
            writeln!(f)?;
        }

        Ok(())
    }
}

#[cfg(feature = "detailed_layout_info")]
mod line_names;
#[cfg(feature = "detailed_layout_info")]
pub use line_names::{GridLineNames, GridLineNamesIter};

#[cfg(test)]
mod tests;
