//! The track sizing steps after the intrinsic sizes: 11.6 Maximise Tracks, 11.7 Expand Flexible
//! Tracks and 11.8 Stretch auto Tracks.
//!
//! RINCH (#3177): moved out of `track_sizing.rs` when it was split by responsibility.
use super::distribute::distribute_space_up_to_limits;
use super::measurer::IntrinsicSizeMeasurer;
use crate::compute::grid::types::{GridItem, GridTrack, GridTrackKind};
use crate::style::AvailableSpace;
use crate::tree::LayoutPartialTree;
use crate::util::sys::f32_max;

/// 11.6 Maximise Tracks
/// Distributes free space (if any) to tracks with FINITE growth limits, up to their limits.
///
/// In equal shares, or with `in_proportion` (a CSS table's columns,
/// [`crate::Style::proportional_column_sizing`]) in stages, as a table distributes its width
/// between the "guesses" of css-tables-3 (Blink's `DistributeInlineSizeToComputedInlineSizeAuto`):
/// first to the tracks whose max track sizing function is a percentage, then to those whose max is
/// a fixed length, then to every track; within a stage, in proportion to each track's room to
/// grow, so that the stage's tracks reach their limits at once.
#[inline(always)]
pub(super) fn maximise_tracks(
    axis_tracks: &mut [GridTrack],
    axis_inner_node_size: Option<f32>,
    axis_available_grid_space: AvailableSpace,
    in_proportion: bool,
) {
    let used_space: f32 = axis_tracks.iter().map(|track| track.base_size).sum();
    let free_space = axis_available_grid_space.compute_free_space(used_space);
    if free_space == f32::INFINITY {
        axis_tracks.iter_mut().for_each(|track| track.base_size = track.growth_limit);
    } else if free_space > 0.0 {
        let limit = move |track: &GridTrack| track.fit_content_limited_growth_limit(axis_inner_node_size);
        // A track that can grow without limit has no room to measure a share by: then all share
        // equally, as a grid's tracks do.
        let in_proportion = in_proportion
            && axis_tracks.iter().all(|track| track.base_size >= limit(track) || limit(track).is_finite());
        let percent = |track: &GridTrack| track.max_track_sizing_function.uses_percentage();
        let fixed = |track: &GridTrack| {
            let max = track.max_track_sizing_function;
            !max.is_intrinsic() && !max.is_fr() && !max.uses_percentage()
        };
        let stages: [&dyn Fn(&GridTrack) -> bool; 3] =
            if in_proportion { [&percent, &fixed, &|_| true] } else { [&|_| false, &|_| false, &|_| true] };
        let mut free_space = free_space;
        for affected in stages {
            if free_space <= 0.0 {
                break;
            }
            free_space = distribute_space_up_to_limits(
                free_space,
                axis_tracks,
                affected,
                move |track: &GridTrack| if in_proportion { limit(track) - track.base_size } else { 1.0 },
                |track| track.base_size,
                limit,
            );
            for track in axis_tracks.iter_mut() {
                track.base_size += track.item_incurred_increase;
                track.item_incurred_increase = 0.0;
            }
        }
    }
}

/// 11.7. Expand Flexible Tracks
/// This step sizes flexible tracks using the largest value it can assign to an fr without exceeding the available space.
#[allow(clippy::too_many_arguments)]
#[inline(always)]
pub(super) fn expand_flexible_tracks<Tree, EstimateFunction>(
    item_sizer: &mut IntrinsicSizeMeasurer<'_, '_, Tree, EstimateFunction>,
    axis_tracks: &mut [GridTrack],
    items: &mut [GridItem],
    axis_min_size: Option<f32>,
    axis_max_size: Option<f32>,
    axis_available_space_for_expansion: AvailableSpace,
) where
    Tree: LayoutPartialTree,
    EstimateFunction: Fn(&GridTrack, Option<f32>, &Tree) -> Option<f32>,
{
    let axis = item_sizer.axis;
    // First, find the grid’s used flex fraction:
    let flex_fraction = match axis_available_space_for_expansion {
        // If the free space is zero:
        //    The used flex fraction is zero.
        // Otherwise, if the free space is a definite length:
        //   The used flex fraction is the result of finding the size of an fr using all of the grid tracks and
        //   a space to fill of the available grid space.
        AvailableSpace::Definite(available_space) => {
            let used_space: f32 = axis_tracks.iter().map(|track| track.base_size).sum();
            let free_space = available_space - used_space;
            if free_space <= 0.0 {
                0.0
            } else {
                find_size_of_fr(axis_tracks, available_space)
            }
        }
        // If ... sizing the grid container under a min-content constraint the used flex fraction is zero.
        AvailableSpace::MinContent => 0.0,
        // Otherwise, if the free space is an indefinite length:
        AvailableSpace::MaxContent => {
            // The used flex fraction is the maximum of:
            let flex_fraction = f32_max(
                // For each flexible track, if the flexible track’s flex factor is greater than one,
                // the result of dividing the track’s base size by its flex factor; otherwise, the track’s base size.
                axis_tracks
                    .iter()
                    .filter(|track| track.max_track_sizing_function.is_fr())
                    .map(|track| {
                        let flex_factor = track.flex_factor();
                        if flex_factor > 1.0 {
                            track.base_size / flex_factor
                        } else {
                            track.base_size
                        }
                    })
                    .max_by(|a, b| a.total_cmp(b))
                    .unwrap_or(0.0),
                // For each grid item that crosses a flexible track, the result of finding the size of an fr using all the grid tracks
                // that the item crosses and a space to fill of the item’s max-content contribution.
                items
                    .iter_mut()
                    .filter(|item| item.crosses_flexible_track(axis))
                    .map(|item| {
                        // RINCH (rinch #3944): the outer contribution, its margins included, of the
                        // item in the other axis's tracks: for rows, wrapped at its columns' width
                        let max_content_contribution = item_sizer.max_content_contribution(item, axis_tracks);
                        let tracks = &axis_tracks[item.track_range_excluding_lines(axis)];
                        find_size_of_fr(tracks, max_content_contribution)
                    })
                    .max_by(|a, b| a.total_cmp(b))
                    .unwrap_or(0.0),
            );

            // If using this flex fraction would cause the grid to be smaller than the grid container’s min-width/height (or larger than the
            // grid container’s max-width/height), then redo this step, treating the free space as definite and the available grid space as equal
            // to the grid container’s inner size when it’s sized to its min-width/height (max-width/height).
            // (Note: min_size takes precedence over max_size)
            let hypothetical_grid_size: f32 = axis_tracks
                .iter()
                .map(|track| {
                    if track.max_track_sizing_function.is_fr() {
                        let track_flex_factor = track.max_track_sizing_function.0.value();
                        f32_max(track.base_size, track_flex_factor * flex_fraction)
                    } else {
                        track.base_size
                    }
                })
                .sum();
            let axis_min_size = axis_min_size.unwrap_or(0.0);
            let axis_max_size = axis_max_size.unwrap_or(f32::INFINITY);
            if hypothetical_grid_size < axis_min_size {
                find_size_of_fr(axis_tracks, axis_min_size)
            } else if hypothetical_grid_size > axis_max_size {
                find_size_of_fr(axis_tracks, axis_max_size)
            } else {
                flex_fraction
            }
        }
    };

    // For each flexible track, if the product of the used flex fraction and the track’s flex factor is greater
    // than the track’s base size, set its base size to that product.
    for track in axis_tracks.iter_mut().filter(|track| track.max_track_sizing_function.is_fr()) {
        let track_flex_factor = track.max_track_sizing_function.0.value();
        track.base_size = f32_max(track.base_size, track_flex_factor * flex_fraction);
    }
}

/// 11.7.1. Find the Size of an fr
/// This algorithm finds the largest size that an fr unit can be without exceeding the target size.
/// It must be called with a set of grid tracks and some quantity of space to fill.
#[inline(always)]
pub(super) fn find_size_of_fr(tracks: &[GridTrack], space_to_fill: f32) -> f32 {
    // Handle the trivial case where there is no space to fill
    // Do not remove as otherwise the loop below will loop infinitely
    if space_to_fill == 0.0 {
        return 0.0;
    }

    // If the product of the hypothetical fr size (computed below) and any flexible track’s flex factor
    // is less than the track’s base size, then we must restart this algorithm treating all such tracks as inflexible.
    // We therefore wrap the entire algorithm in a loop, with an hypothetical_fr_size of INFINITY such that the above
    // condition can never be true for the first iteration.
    let mut hypothetical_fr_size = f32::INFINITY;
    let mut previous_iter_hypothetical_fr_size;
    // Every restart of the algorithm treats at least one more flexible track as inflexible, so a valid
    // hypothetical fr size is always found within `tracks.len() + 1` iterations. Non-finite values (which
    // can arise from non-finite style inputs) break that invariant as comparisons against `NaN` are always
    // false, so we bound the iteration count to guarantee termination.
    let max_iterations = tracks.len() + 1;
    for _ in 0..max_iterations {
        // Let leftover space be the space to fill minus the base sizes of the non-flexible grid tracks.
        // Let flex factor sum be the sum of the flex factors of the flexible tracks. If this value is less than 1, set it to 1 instead.
        // We compute both of these in a single loop to avoid iterating over the data twice
        let mut used_space = 0.0;
        let mut naive_flex_factor_sum = 0.0;
        for track in tracks.iter() {
            // Tracks for which flex_factor * hypothetical_fr_size < track.base_size are treated as inflexible
            if track.max_track_sizing_function.is_fr()
                && track.max_track_sizing_function.0.value() * hypothetical_fr_size >= track.base_size
            {
                naive_flex_factor_sum += track.max_track_sizing_function.0.value();
            } else {
                used_space += track.base_size;
            };
        }
        let leftover_space = space_to_fill - used_space;
        let flex_factor = f32_max(naive_flex_factor_sum, 1.0);

        // Let the hypothetical fr size be the leftover space divided by the flex factor sum.
        previous_iter_hypothetical_fr_size = hypothetical_fr_size;
        hypothetical_fr_size = leftover_space / flex_factor;

        // If the product of the hypothetical fr size and a flexible track’s flex factor is less than the track’s base size,
        // restart this algorithm treating all such tracks as inflexible.
        // We keep track of the hypothetical_fr_size
        let hypothetical_fr_size_is_valid = tracks.iter().all(|track| {
            if track.max_track_sizing_function.is_fr() {
                let flex_factor = track.max_track_sizing_function.0.value();
                flex_factor * hypothetical_fr_size >= track.base_size
                    || flex_factor * previous_iter_hypothetical_fr_size < track.base_size
            } else {
                true
            }
        });
        if hypothetical_fr_size_is_valid {
            break;
        }
    }

    // Return the hypothetical fr size.
    hypothetical_fr_size
}

/// 11.8. Stretch auto Tracks
/// This step expands tracks that have an auto max track sizing function by dividing any remaining positive, definite free space equally amongst them.
#[inline(always)]
pub(super) fn stretch_auto_tracks(
    axis_tracks: &mut [GridTrack],
    axis_min_size: Option<f32>,
    axis_available_space_for_expansion: AvailableSpace,
) {
    let num_auto_tracks = axis_tracks.iter().filter(|track| track.max_track_sizing_function.is_auto()).count();
    if num_auto_tracks > 0 {
        let used_space: f32 = axis_tracks.iter().map(|track| track.base_size).sum();

        // If the free space is indefinite, but the grid container has a definite min-width/height
        // use that size to calculate the free space for this step instead.
        let free_space = if axis_available_space_for_expansion.is_definite() {
            axis_available_space_for_expansion.compute_free_space(used_space)
        } else {
            match axis_min_size {
                Some(size) => size - used_space,
                None => 0.0,
            }
        };
        if free_space > 0.0 {
            let extra_space_per_auto_track = free_space / num_auto_tracks as f32;
            axis_tracks
                .iter_mut()
                .filter(|track| track.max_track_sizing_function.is_auto())
                .for_each(|track| track.base_size += extra_space_per_auto_track);
        }
    }
}

/// RINCH: 11.8 for a CSS table's columns ([`crate::Style::proportional_column_sizing`]).
/// The width a table has past every column's maximum (its "max guess") goes, as Blink's
/// `DistributeInlineSizeToComputedInlineSizeAuto` distributes the excess: to the columns with an
/// `auto` (intrinsic) max track sizing function and a non-zero size, in proportion to their sizes
/// (each is at its max-content width here); when every `auto` column is empty (size 0), to those in
/// equal shares; with no `auto` column, to the columns with a fixed-length max
/// (a `<td width=N>` column) in proportion to theirs; with none, to the percentage columns in
/// proportion to theirs; with none of those either, in equal shares to every column. A grid
/// stretches only its `auto` tracks, in equal shares.
#[inline(always)]
pub(super) fn distribute_table_excess(
    axis_tracks: &mut [GridTrack],
    axis_min_size: Option<f32>,
    axis_available_space_for_expansion: AvailableSpace,
) {
    let used_space: f32 = axis_tracks.iter().map(|track| track.base_size).sum();
    let free_space = if axis_available_space_for_expansion.is_definite() {
        axis_available_space_for_expansion.compute_free_space(used_space)
    } else {
        match axis_min_size {
            Some(size) => size - used_space,
            None => 0.0,
        }
    };
    if free_space <= 0.0 {
        return;
    }
    let column = |track: &GridTrack| track.kind == GridTrackKind::Track && !track.is_collapsed;
    let auto = |track: &GridTrack| column(track) && track.max_track_sizing_function.is_intrinsic();
    let fixed = |track: &GridTrack| {
        let max = track.max_track_sizing_function;
        column(track) && !max.is_intrinsic() && !max.is_fr() && !max.uses_percentage()
    };
    let percent = |track: &GridTrack| column(track) && track.max_track_sizing_function.uses_percentage();
    // Auto columns that are all empty (no content, no padding: an email's
    // filler cell beside a logo) share it equally, before any declared column.
    let autos = axis_tracks.iter().filter(|t| auto(t)).count();
    if autos > 0 && axis_tracks.iter().filter(|t| auto(t)).all(|t| t.base_size <= 0.0) {
        let share = free_space / autos as f32;
        axis_tracks.iter_mut().filter(|t| auto(t)).for_each(|t| t.base_size += share);
        return;
    }
    let tiers: [&dyn Fn(&GridTrack) -> bool; 3] = [&auto, &fixed, &percent];
    for tier in tiers {
        let sum: f32 = axis_tracks.iter().filter(|t| tier(t)).map(|t| t.base_size).sum();
        if sum > 0.0 {
            for track in axis_tracks.iter_mut().filter(|t| tier(t)) {
                track.base_size += free_space * track.base_size / sum;
            }
            return;
        }
    }
    let count = axis_tracks.iter().filter(|t| column(t)).count();
    if count > 0 {
        let share = free_space / count as f32;
        axis_tracks.iter_mut().filter(|t| column(t)).for_each(|t| t.base_size += share);
    }
}
