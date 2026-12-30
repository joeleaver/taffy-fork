//! Distributing an item's extra space among the tracks it spans (CSS Grid 1 §11.5.1).
//!
//! RINCH (#3177): moved out of `track_sizing.rs` when it was split by responsibility.
use crate::compute::grid::types::GridTrack;
use crate::util::sys::{f32_max, f32_min};

/// Whether it is a minimum or maximum size's space being distributed
/// This controls behaviour of the space distribution algorithm when distributing beyond limits
/// See "distributing space beyond limits" at https://www.w3.org/TR/css-grid-1/#extra-space
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum IntrinsicContributionType {
    /// It's a minimum size's space being distributed
    Minimum,
    /// It's a maximum size's space being distributed
    Maximum,
}

/// Add any planned base size increases to the base size after a round of distributing space to base sizes
/// Reset the planed base size increase to zero ready for the next round.
#[inline(always)]
pub(super) fn flush_planned_base_size_increases(tracks: &mut [GridTrack]) {
    for track in tracks {
        track.base_size += track.base_size_planned_increase;
        track.base_size_planned_increase = 0.0;
    }
}

/// Add any planned growth limit increases to the growth limit after a round of distributing space to growth limits
/// Reset the planed growth limit increase to zero ready for the next round.
///
/// With `mark_infinitely_growable`, the tracks whose growth limit changed from infinite to finite are marked as
/// infinitely growable for the next round.
///
/// RINCH (rinch #3944): an infinite limit becomes the base size where the planned increase is zero, too.
#[inline(always)]
pub(super) fn flush_planned_growth_limit_increases(tracks: &mut [GridTrack], mark_infinitely_growable: bool) {
    for track in tracks {
        let was_infinite = track.growth_limit == f32::INFINITY;
        if track.growth_limit_is_planned {
            track.growth_limit =
                growth_limit_or_base_size(track) + core::mem::take(&mut track.growth_limit_planned_increase);
        }
        track.infinitely_growable = mark_infinitely_growable && was_infinite && track.growth_limit_is_planned;
        track.growth_limit_is_planned = false;
    }
}

/// The size a track's growth limit grows from: the growth limit, or the base size if it is infinite
#[inline(always)]
fn growth_limit_or_base_size(track: &GridTrack) -> f32 {
    if track.growth_limit == f32::INFINITY {
        track.base_size
    } else {
        track.growth_limit
    }
}

/// 11.5.1. Distributing Extra Space Across Spanned Tracks
/// https://www.w3.org/TR/css-grid-1/#extra-space
#[inline(always)]
#[allow(clippy::too_many_arguments)]
pub(super) fn distribute_item_space_to_base_size(
    is_flex: bool,
    space: f32,
    tracks: &mut [GridTrack],
    track_is_affected: impl Fn(&GridTrack) -> bool,
    track_limit: impl Fn(&GridTrack) -> f32,
    intrinsic_contribution_type: IntrinsicContributionType,
    axis_inner_node_size: Option<f32>,
    in_proportion: bool,
) {
    if is_flex {
        let filter = |track: &GridTrack| track.is_flexible() && track_is_affected(track);

        // If the sum of the flex factors of the affected tracks is greater than zero, distribute
        // space according to the ratios of the tracks' flex factors. Otherwise distribute space equally.
        //
        // Note: the spec says to compute the sum over all flexible tracks spanned by the item, and to
        // blend flex-factor-proportional and equal distribution when the sum is below one. But Chrome
        // computes the sum over only the affected tracks and uses pure flex-factor ratios whenever
        // that sum is non-zero, so we do the same for compatibility.
        let flex_factor_sum: f32 = tracks.iter().filter(|track| filter(track)).map(|track| track.flex_factor()).sum();
        if flex_factor_sum > 0.0 {
            distribute_item_space_to_base_size_inner(
                space,
                tracks,
                filter,
                |track| track.flex_factor(),
                |track| track.flex_factor(),
                track_limit,
                intrinsic_contribution_type,
                axis_inner_node_size,
            )
        } else {
            distribute_item_space_to_base_size_inner(
                space,
                tracks,
                filter,
                |_| 1.0,
                |_| 1.0,
                track_limit,
                intrinsic_contribution_type,
                axis_inner_node_size,
            )
        }
    } else if in_proportion {
        // RINCH: a CSS table's columns ([`crate::Style::proportional_column_sizing`]) share a
        // spanning cell's contribution as Blink's `DistributeColspanCellToColumnsAuto` does: up to
        // their limits in proportion to each one's room to grow (so they reach them at once), and
        // past them in proportion to the limits themselves (their max-content widths). A track
        // with no finite limit has no room to measure: then all share equally, as a grid's do.
        let size =
            |track: &GridTrack| if track.growth_limit == f32::INFINITY { track.base_size } else { track.growth_limit };
        let affected_finite = tracks
            .iter()
            .filter(|t| track_is_affected(t))
            .all(|t| track_limit(t).is_finite() && t.growth_limit.is_finite());
        let beyond_by_size = tracks.iter().filter(|t| track_is_affected(t)).map(size).sum::<f32>() > 0.0;
        let track_limit = &track_limit;
        distribute_item_space_to_base_size_inner(
            space,
            tracks,
            &track_is_affected,
            move |track: &GridTrack| if affected_finite { track_limit(track) - track.base_size } else { 1.0 },
            move |track: &GridTrack| if beyond_by_size { size(track) } else { 1.0 },
            track_limit,
            intrinsic_contribution_type,
            axis_inner_node_size,
        )
    } else {
        distribute_item_space_to_base_size_inner(
            space,
            tracks,
            track_is_affected,
            |_| 1.0,
            |_| 1.0,
            track_limit,
            intrinsic_contribution_type,
            axis_inner_node_size,
        )
    }

    /// Inner function that doesn't account for differences due to distributing to flex items
    /// This difference is handled by the closure passed in above
    #[allow(clippy::too_many_arguments)]
    fn distribute_item_space_to_base_size_inner(
        space: f32,
        tracks: &mut [GridTrack],
        track_is_affected: impl Fn(&GridTrack) -> bool,
        track_distribution_proportion: impl Fn(&GridTrack) -> f32,
        beyond_limits_proportion: impl Fn(&GridTrack) -> f32,
        track_limit: impl Fn(&GridTrack) -> f32,
        intrinsic_contribution_type: IntrinsicContributionType,
        axis_inner_node_size: Option<f32>,
    ) {
        // Skip this distribution if there is either
        //   - no space to distribute
        //   - no affected tracks to distribute space to
        if space == 0.0 || !tracks.iter().any(&track_is_affected) {
            return;
        }

        // Define get_base_size function. This is passed to the distribute_space_up_to_limits helper function
        // to indicate that it is the base size that is being distributed to.
        let get_base_size = |track: &GridTrack| track.base_size;

        // 1. Find the space to distribute
        let track_sizes: f32 = tracks.iter().map(|track| track.base_size).sum();
        let extra_space: f32 = f32_max(0.0, space - track_sizes);

        // 2. Distribute space up to limits:
        // Note: there are two exit conditions to this loop:
        //   - We run out of space to distribute (extra_space falls below THRESHOLD)
        //   - We run out of growable tracks to distribute to

        /// Define a small constant to avoid infinite loops due to rounding errors. Rather than stopping distributing
        /// extra space when it gets to exactly zero, we will stop when it falls below this amount
        const THRESHOLD: f32 = 0.000001;

        let extra_space = distribute_space_up_to_limits(
            extra_space,
            tracks,
            &track_is_affected,
            &track_distribution_proportion,
            get_base_size,
            &track_limit,
        );

        // 3. Distribute remaining span beyond limits (if any)
        if extra_space > THRESHOLD {
            // When accommodating minimum contributions or accommodating min-content contributions:
            //   - any affected track that happens to also have an intrinsic max track sizing function;
            // When accommodating max-content contributions:
            //   - any affected track that happens to also have a max-content max track sizing function, as `auto` is
            //     (css-grid-1 §7.2)
            let mut filter = match intrinsic_contribution_type {
                IntrinsicContributionType::Minimum => {
                    (|track: &GridTrack| track.max_track_sizing_function.is_intrinsic()) as fn(&GridTrack) -> bool
                }
                IntrinsicContributionType::Maximum => {
                    (|track: &GridTrack| track.max_track_sizing_function.is_max_content_alike())
                        as fn(&GridTrack) -> bool
                }
            };

            // If there are no such tracks (matching filter above), then use all affected tracks.
            let number_of_tracks =
                tracks.iter().filter(|track| track_is_affected(track)).filter(|track| filter(track)).count();
            if number_of_tracks == 0 {
                filter = (|_| true) as fn(&GridTrack) -> bool;
            }

            // When distributing beyond limits, growth limits are ignored, but the argument to any
            // fit-content() max track sizing function still caps a max-content contribution.
            //
            // RINCH (rinch #3944): not a minimum or min-content one. Chrome 159 shares an item's
            // minimum of 100px over `fit-content(40px) auto` tracks as 50 and 50.
            distribute_space_up_to_limits(
                extra_space,
                tracks,
                |track| track_is_affected(track) && filter(track),
                &beyond_limits_proportion,
                get_base_size,
                |track| match intrinsic_contribution_type {
                    IntrinsicContributionType::Minimum => f32::INFINITY,
                    IntrinsicContributionType::Maximum => track.fit_content_limit(axis_inner_node_size),
                },
            );
        }

        // 4. For each affected track, if the track’s item-incurred increase is larger than the track’s planned increase
        // set the track’s planned increase to that value.
        for track in tracks.iter_mut() {
            if track.item_incurred_increase > track.base_size_planned_increase {
                track.base_size_planned_increase = track.item_incurred_increase;
            }

            // Reset the item_incurresed increase ready for the next space distribution
            track.item_incurred_increase = 0.0;
        }
    }
}

/// 11.5.1. Distributing Extra Space Across Spanned Tracks
/// This is simplified (and faster) version of the algorithm for growth limits
/// https://www.w3.org/TR/css-grid-1/#extra-space
pub(super) fn distribute_item_space_to_growth_limit(
    space: f32,
    tracks: &mut [GridTrack],
    track_is_affected: impl Fn(&GridTrack) -> bool,
    axis_inner_node_size: Option<f32>,
    is_table_column: bool,
) {
    // Skip this distribution if there are no affected tracks to distribute space to. An item that has
    // no space to distribute still makes their infinite growth limits finite.
    if !tracks.iter().any(&track_is_affected) {
        return;
    }

    // 1. Find the space to distribute
    let track_sizes: f32 = tracks.iter().map(growth_limit_or_base_size).sum();
    let extra_space: f32 = f32_max(0.0, space - track_sizes);

    // 2. Distribute space up to limits:
    // For growth limits the limit is infinity if the growth limit is, or if the track is marked as
    // infinitely growable, and else the growth limit itself: such a track does not grow in this step.
    //
    // RINCH (rinch #3944): the argument of a `fit-content()` track caps it here and is no reason to
    // leave it out: Chrome 159 shares 100px over `fit-content(40px) auto` rows as 40 and 60.
    let fit_content_limit = |track: &GridTrack| track.fit_content_limit(axis_inner_node_size);
    let extra_space = distribute_space_up_to_limits(
        extra_space,
        tracks,
        |track| track_is_affected(track) && (track.infinitely_growable || track.growth_limit == f32::INFINITY),
        |_| 1.0,
        growth_limit_or_base_size,
        fit_content_limit,
    );

    // 3. Distribute space beyond limits
    // If space remains after all tracks are frozen, unfreeze and continue to distribute space to the item-incurred increase
    // ...when handling any intrinsic growth limit: all affected tracks.
    let in_proportion = is_table_column
        && tracks.iter().filter(|track| track_is_affected(track)).map(growth_limit_or_base_size).sum::<f32>() > 0.0;
    distribute_space_up_to_limits(
        extra_space,
        tracks,
        &track_is_affected,
        move |track: &GridTrack| if in_proportion { growth_limit_or_base_size(track) } else { 1.0 },
        growth_limit_or_base_size,
        fit_content_limit,
    );

    // 4. For each affected track, if the track’s item-incurred increase is larger than the track’s planned increase
    // set the track’s planned increase to that value.
    for track in tracks.iter_mut().filter(|track| track_is_affected(track)) {
        track.plan_growth_limit_increase(track.item_incurred_increase, is_table_column);

        // Reset the item_incurresed increase ready for the next space distribution
        track.item_incurred_increase = 0.0;
    }
}

/// Helper function for distributing space to tracks evenly
/// Used by both distribute_item_space_to_base_size and maximise_tracks steps
#[inline(always)]
pub(super) fn distribute_space_up_to_limits(
    space_to_distribute: f32,
    tracks: &mut [GridTrack],
    track_is_affected: impl Fn(&GridTrack) -> bool,
    track_distribution_proportion: impl Fn(&GridTrack) -> f32,
    track_affected_property: impl Fn(&GridTrack) -> f32,
    track_limit: impl Fn(&GridTrack) -> f32,
) -> f32 {
    /// Define a small constant to avoid infinite loops due to rounding errors. Rather than stopping distributing
    /// extra space when it gets to exactly zero, we will stop when it falls below this amount
    const THRESHOLD: f32 = 0.01;

    // Each iteration freezes at least one track at its limit, so the loop always completes within
    // `tracks.len() + 1` iterations. Non-finite values (which can arise from non-finite style inputs) can
    // prevent any space from being distributed, so we bound the iteration count to guarantee termination.
    let max_iterations = tracks.len() + 1;

    let mut space_to_distribute = space_to_distribute;
    for _ in 0..max_iterations {
        if space_to_distribute <= THRESHOLD {
            break;
        }
        let track_distribution_proportion_sum: f32 = tracks
            .iter()
            .filter(|track| track_affected_property(track) + track.item_incurred_increase < track_limit(track))
            .filter(|track| track_is_affected(track))
            .map(&track_distribution_proportion)
            .sum();

        if track_distribution_proportion_sum == 0.0 {
            break;
        }

        // Compute item-incurred increase for this iteration
        let min_increase_limit = tracks
            .iter()
            .filter(|track| track_affected_property(track) + track.item_incurred_increase < track_limit(track))
            .filter(|track| track_is_affected(track))
            .map(|track| {
                (track_limit(track) - track_affected_property(track) - track.item_incurred_increase)
                    / track_distribution_proportion(track)
            })
            .min_by(|a, b| a.total_cmp(b))
            .unwrap(); // We will never pass an empty track list to this function
        let iteration_item_incurred_increase =
            f32_min(min_increase_limit, space_to_distribute / track_distribution_proportion_sum);

        for track in tracks.iter_mut().filter(|track| track_is_affected(track)) {
            let increase = iteration_item_incurred_increase * track_distribution_proportion(track);
            if increase > 0.0
                && track_affected_property(track) + track.item_incurred_increase + increase
                    <= track_limit(track) + THRESHOLD
            {
                track.item_incurred_increase += increase;
                space_to_distribute -= increase;
            }
        }
    }

    space_to_distribute
}
