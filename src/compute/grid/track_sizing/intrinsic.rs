//! 11.5 Resolve Intrinsic Track Sizes: sizing the tracks to their items' contributions.
//!
//! RINCH (#3177): moved out of `track_sizing.rs` when it was split by responsibility. Each item's
//! contributions are measured by laying it out, so this is on the recursion path: each step of
//! the algorithm is its own function, so that only one step's locals are on the stack while it
//! measures an item.
use super::cmp_by_cross_flex_then_span_then_start;
use super::distribute::{
    distribute_item_space_to_base_size, distribute_item_space_to_growth_limit, flush_planned_base_size_increases,
    flush_planned_growth_limit_increases, IntrinsicContributionType,
};
use super::measurer::IntrinsicSizeMeasurer;
use crate::compute::grid::types::{GridItem, GridTrack};
use crate::geometry::{AbstractAxis, Size};
use crate::tree::LayoutPartialTree;
use crate::util::sys::{f32_max, f32_min};
use crate::CompactLength;

/// Takes an axis, and a list of grid items sorted firstly by whether they cross a flex track
/// in the specified axis (items that don't cross a flex track first) and then by the number
/// of tracks they cross in specified axis (ascending order).
pub(super) struct ItemBatcher {
    /// The axis in which the ItemBatcher is operating. Used when querying properties from items.
    axis: AbstractAxis,
    /// The starting index of the current batch
    index_offset: usize,
    /// The span of the items in the current batch
    current_span: u16,
    /// Whether the current batch of items cross a flexible track
    current_is_flex: bool,
}

impl ItemBatcher {
    /// Create a new ItemBatcher for the specified axis
    #[inline(always)]
    fn new(axis: AbstractAxis) -> Self {
        ItemBatcher { index_offset: 0, axis, current_span: 1, current_is_flex: false }
    }

    /// This is basically a manual version of Iterator::next which passes `items`
    /// in as a parameter on each iteration to work around borrow checker rules
    #[inline]
    fn next<'items>(&mut self, items: &'items mut [GridItem]) -> Option<(&'items mut [GridItem], bool)> {
        if self.current_is_flex || self.index_offset >= items.len() {
            return None;
        }

        let item = &items[self.index_offset];
        self.current_span = item.span(self.axis);
        self.current_is_flex = item.crosses_flexible_track(self.axis);

        let next_index_offset = if self.current_is_flex {
            items.len()
        } else {
            items
                .iter()
                .position(|item: &GridItem| {
                    item.crosses_flexible_track(self.axis) || item.span(self.axis) > self.current_span
                })
                .unwrap_or(items.len())
        };

        let batch_range = self.index_offset..next_index_offset;
        self.index_offset = next_index_offset;

        let batch = &mut items[batch_range];
        Some((batch, self.current_is_flex))
    }
}

/// 11.5 Resolve Intrinsic Track Sizes
#[allow(clippy::too_many_arguments)]
pub(super) fn resolve_intrinsic_track_sizes<Tree: LayoutPartialTree>(
    tree: &mut Tree,
    axis: AbstractAxis,
    axis_tracks: &mut [GridTrack],
    other_axis_tracks: &[GridTrack],
    items: &mut [GridItem],
    inner_node_size: Size<Option<f32>>,
    get_track_size_estimate: impl Fn(&GridTrack, Option<f32>, &Tree) -> Option<f32>,
    in_proportion: bool,
) {
    // Step 1. Shim baseline-aligned items so their intrinsic size contributions reflect their baseline alignment.

    // Already done at this point. See resolve_item_baselines function.

    // Step 2.

    // The track sizing algorithm requires us to iterate through the items in ascending order of the number of
    // tracks they span (first items that span 1 track, then items that span 2 tracks, etc).
    // To avoid having to do multiple iterations of the items, we pre-sort them into this order.
    items.sort_by(cmp_by_cross_flex_then_span_then_start(axis));

    // Step 2, Step 3 and Step 4
    // 2 & 3. Iterate over items that don't cross a flex track. Items should have already been sorted in ascending order
    // of the number of tracks they span. Step 2 is the 1 track case and has an optimised implementation
    // 4. Next, repeat the previous step instead considering (together, rather than grouped by span size) all items
    // that do span a track with a flexible sizing function while

    // Compute item's intrinsic (content-based) sizes
    // Note: For items with a specified minimum size of auto (the initial value), the minimum contribution is usually equivalent
    // to the min-content contribution—but can differ in some cases, see §6.6 Automatic Minimum Size of Grid Items.
    // Also, minimum contribution <= min-content contribution <= max-content contribution.
    //
    // RINCH (rinch #3944): the spec has a grid sized under a min- or max-content constraint use its items' "limited"
    // min- and max-content contributions for `auto` minimums. Chrome 159 does not: a `width: min-content` grid is 0
    // wide around a `min-width: 0` item of 100px, whatever it spans, and a `width: max-content` one gives it no more
    // than its tracks' growth limits (`fit-content(40px)` around it is 40).

    let axis_inner_node_size = inner_node_size.get(axis);
    let mut item_sizer =
        IntrinsicSizeMeasurer { tree, other_axis_tracks, axis, inner_node_size, get_track_size_estimate };

    let mut batched_item_iterator = ItemBatcher::new(axis);
    while let Some((batch, is_flex)) = batched_item_iterator.next(items) {
        let params = StepParams { axis, axis_inner_node_size, inner_node_size, in_proportion, is_flex };
        // 2. Size tracks to fit non-spanning items: For each track with an intrinsic track sizing function and not a flexible sizing function,
        // consider the items in it with a span of 1:
        let batch_span = batch[0].placement(axis).span();
        if !is_flex && batch_span == 1 {
            size_tracks_to_fit_non_spanning_items(&mut item_sizer, axis_tracks, batch, &params);
            continue;
        }

        increase_sizes_for_intrinsic_minimums(&mut item_sizer, axis_tracks, batch, &params);
        increase_sizes_for_content_based_minimums(&mut item_sizer, axis_tracks, batch, &params);
        increase_sizes_for_max_content_minimums(&mut item_sizer, axis_tracks, batch, &params);

        // 4. If at this point any track’s growth limit is now less than its base size, increase its growth limit to match its base size.
        for track in axis_tracks.iter_mut() {
            if track.growth_limit < track.base_size {
                track.growth_limit = track.base_size;
            }
        }

        // If a track is a flexible track, then it has flexible max track sizing function

        // If a track is a flexible track, then it has flexible max track sizing function
        // It cannot also have an intrinsic max track sizing function, so these steps do not apply.
        if !is_flex {
            increase_growth_limits_for_intrinsic_maximums(&mut item_sizer, axis_tracks, batch, &params);
            increase_growth_limits_for_max_content_maximums(&mut item_sizer, axis_tracks, batch, &params);
        }
    }

    // Step 5. If any track still has an infinite growth limit (because, for example, it had no items placed
    // in it or it is a flexible track), set its growth limit to its base size.
    // NOTE: this step is super-important to ensure that the "Maximise Tracks" step doesn't affect flexible tracks
    axis_tracks
        .iter_mut()
        .filter(|track| track.growth_limit == f32::INFINITY)
        .for_each(|track| track.growth_limit = track.base_size);
}

/// What every step of [`resolve_intrinsic_track_sizes`] reads besides the item measurer, the
/// tracks and the batch of items
#[derive(Clone, Copy)]
struct StepParams {
    /// The axis being sized
    axis: AbstractAxis,
    /// The container's inner size in that axis
    axis_inner_node_size: Option<f32>,
    /// The container's inner size
    inner_node_size: Size<Option<f32>>,
    /// Whether the space is distributed in proportion to the tracks' sizes (a table's columns)
    in_proportion: bool,
    /// Whether the batch's items cross a flexible track
    is_flex: bool,
}

/// Step 2 for one item of span 1: size its track's base size and plan its growth limit
#[inline(never)]
fn size_track_to_fit_non_spanning_item<Tree, EstimateFunction>(
    item_sizer: &mut IntrinsicSizeMeasurer<'_, '_, Tree, EstimateFunction>,
    axis_tracks: &mut [GridTrack],
    item: &mut GridItem,
    params: &StepParams,
) where
    Tree: LayoutPartialTree,
    EstimateFunction: Fn(&GridTrack, Option<f32>, &Tree) -> Option<f32>,
{
    let StepParams { axis, axis_inner_node_size, in_proportion, .. } = *params;
    let track_index = item.placement_indexes(axis).start + 1;
    let track = &axis_tracks[track_index as usize];

    // Handle base sizes
    let new_base_size = match track.min_track_sizing_function.0.tag() {
        CompactLength::MIN_CONTENT_TAG => {
            f32_max(track.base_size, item_sizer.min_content_contribution(item, axis_tracks))
        }
        // If the container size is indefinite and has not yet been resolved then percentage sized
        // tracks should be treated as min-content (this matches Chrome's behaviour and seems sensible)
        CompactLength::PERCENT_TAG => {
            if axis_inner_node_size.is_none() {
                f32_max(track.base_size, item_sizer.min_content_contribution(item, axis_tracks))
            } else {
                track.base_size
            }
        }
        CompactLength::MAX_CONTENT_TAG => {
            f32_max(track.base_size, item_sizer.max_content_contribution(item, axis_tracks))
        }
        CompactLength::AUTO_TAG => f32_max(track.base_size, item_sizer.minimum_contribution(item, axis_tracks)),
        CompactLength::LENGTH_TAG => {
            // Do nothing as it's not an intrinsic track sizing function
            track.base_size
        }
        // Handle calc() like percentage
        #[cfg(feature = "calc")]
        _ if track.min_track_sizing_function.0.is_calc() => {
            if axis_inner_node_size.is_none() {
                f32_max(track.base_size, item_sizer.min_content_contribution(item, axis_tracks))
            } else {
                track.base_size
            }
        }
        _ => unreachable!(),
    };
    let growth_limit_max_content_contribution = item_sizer.max_content_contribution(item, axis_tracks);
    let growth_limit_intrinsic_min_content_contribution = item_sizer.min_content_contribution(item, axis_tracks);
    let track = &mut axis_tracks[track_index as usize];
    track.base_size = new_base_size;

    // Handle growth limits
    if track.max_track_sizing_function.is_fit_content() {
        // Increase the growth limit to at least the size of the *fit-content limited* max-content
        // contribution.
        //
        // RINCH (rinch #3944): the item's minimum contribution floors it, by the base size, and not
        // its min-content contribution: Chrome 159 makes a `fit-content(40px)` track 40 around a
        // `min-width: 0` item of 220px content, and 220 where the minimum is `auto`.
        let fit_content_limit = track.fit_content_limit(axis_inner_node_size);
        let max_content_contribution = f32_min(growth_limit_max_content_contribution, fit_content_limit);
        track.plan_growth_limit_increase(max_content_contribution, in_proportion);
    } else if track.max_track_sizing_function.is_max_content_alike()
        || track.max_track_sizing_function.uses_percentage() && axis_inner_node_size.is_none()
    {
        // If the container size is indefinite and has not yet been resolved then percentage sized
        // tracks should be treated as auto (this matches Chrome's behaviour and seems sensible)
        track.plan_growth_limit_increase(growth_limit_max_content_contribution, in_proportion);
    } else if track.max_track_sizing_function.is_intrinsic() {
        track.plan_growth_limit_increase(growth_limit_intrinsic_min_content_contribution, in_proportion);
    }
}

/// Step 2: size tracks to fit non-spanning items (a batch of items of span 1 that cross no flexible track)
#[inline(never)]
fn size_tracks_to_fit_non_spanning_items<Tree, EstimateFunction>(
    item_sizer: &mut IntrinsicSizeMeasurer<'_, '_, Tree, EstimateFunction>,
    axis_tracks: &mut [GridTrack],
    batch: &mut [GridItem],
    params: &StepParams,
) where
    Tree: LayoutPartialTree,
    EstimateFunction: Fn(&GridTrack, Option<f32>, &Tree) -> Option<f32>,
{
    for item in batch.iter_mut() {
        size_track_to_fit_non_spanning_item(item_sizer, axis_tracks, item, params);
    }

    for track in axis_tracks.iter_mut() {
        // RINCH (rinch #3944): also where every item contributes nothing: the limit of a row whose
        // items are all 0 tall is 0, not infinite, or it took a share of the height of an item that
        // spans it and a row with room to grow (Chrome 159 leaves it 0 tall).
        if track.growth_limit_is_planned {
            track.growth_limit = if track.growth_limit == f32::INFINITY {
                track.growth_limit_planned_increase
            } else {
                f32_max(track.growth_limit, track.growth_limit_planned_increase)
            };
        }
        track.infinitely_growable = false;
        track.growth_limit_planned_increase = 0.0;
        track.growth_limit_is_planned = false;
        if track.growth_limit < track.base_size {
            track.growth_limit = track.base_size;
        }
    }
}

/// Step 3.1 (and 4): increase the base sizes of tracks with an intrinsic min track sizing function
#[inline(never)]
fn increase_sizes_for_intrinsic_minimums<Tree, EstimateFunction>(
    item_sizer: &mut IntrinsicSizeMeasurer<'_, '_, Tree, EstimateFunction>,
    axis_tracks: &mut [GridTrack],
    batch: &mut [GridItem],
    params: &StepParams,
) where
    Tree: LayoutPartialTree,
    EstimateFunction: Fn(&GridTrack, Option<f32>, &Tree) -> Option<f32>,
{
    let StepParams { axis, axis_inner_node_size, in_proportion, is_flex, .. } = *params;
    // 1. For intrinsic minimums:
    // First increase the base size of tracks with an intrinsic min track sizing function
    for item in batch.iter_mut().filter(|item| item.crosses_intrinsic_track(axis)) {
        // ...by distributing extra space as needed to accommodate these items’ minimum contributions.
        let space = item_sizer.minimum_contribution(item, axis_tracks);
        let tracks = &mut axis_tracks[item.track_range_excluding_lines(axis)];
        if space > 0.0 {
            let has_intrinsic_min_track_sizing_function = |track: &GridTrack| {
                track
                    .min_track_sizing_function
                    .definite_value(axis_inner_node_size, |val, basis| item_sizer.calc(val, basis))
                    .is_none()
            };
            distribute_item_space_to_base_size(
                is_flex,
                space,
                tracks,
                has_intrinsic_min_track_sizing_function,
                |track| track.growth_limit,
                IntrinsicContributionType::Minimum,
                axis_inner_node_size,
                in_proportion,
            );
        }
    }
    flush_planned_base_size_increases(axis_tracks);
}

/// Step 3.2 (and 4): increase the base sizes of tracks with a min-content or max-content min track sizing function
#[inline(never)]
fn increase_sizes_for_content_based_minimums<Tree, EstimateFunction>(
    item_sizer: &mut IntrinsicSizeMeasurer<'_, '_, Tree, EstimateFunction>,
    axis_tracks: &mut [GridTrack],
    batch: &mut [GridItem],
    params: &StepParams,
) where
    Tree: LayoutPartialTree,
    EstimateFunction: Fn(&GridTrack, Option<f32>, &Tree) -> Option<f32>,
{
    let StepParams { axis, axis_inner_node_size, in_proportion, is_flex, .. } = *params;
    // 2. For content-based minimums:
    // Next continue to increase the base size of tracks with a min track sizing function of min-content or max-content
    // by distributing extra space as needed to account for these items' min-content contributions.
    let has_min_or_max_content_min_track_sizing_function =
        move |track: &GridTrack| track.min_track_sizing_function.is_min_or_max_content();
    for item in batch.iter_mut() {
        let space = item_sizer.min_content_contribution(item, axis_tracks);
        let tracks = &mut axis_tracks[item.track_range_excluding_lines(axis)];
        if space > 0.0 {
            distribute_item_space_to_base_size(
                is_flex,
                space,
                tracks,
                has_min_or_max_content_min_track_sizing_function,
                |track| track.growth_limit,
                IntrinsicContributionType::Minimum,
                axis_inner_node_size,
                in_proportion,
            );
        }
    }
    flush_planned_base_size_increases(axis_tracks);
}

/// Step 3.3 (and 4), in all cases: increase the base sizes of tracks with a max-content min track sizing function
#[inline(never)]
fn increase_sizes_for_max_content_minimums<Tree, EstimateFunction>(
    item_sizer: &mut IntrinsicSizeMeasurer<'_, '_, Tree, EstimateFunction>,
    axis_tracks: &mut [GridTrack],
    batch: &mut [GridItem],
    params: &StepParams,
) where
    Tree: LayoutPartialTree,
    EstimateFunction: Fn(&GridTrack, Option<f32>, &Tree) -> Option<f32>,
{
    let StepParams { axis, axis_inner_node_size, in_proportion, is_flex, .. } = *params;
    // In all cases, continue to increase the base size of tracks with a min track sizing function of max-content by distributing
    // extra space as needed to account for these items' max-content contributions.
    let has_max_content_min_track_sizing_function =
        move |track: &GridTrack| track.min_track_sizing_function.is_max_content();
    for item in batch.iter_mut() {
        let axis_max_content_size = item_sizer.max_content_contribution(item, axis_tracks);
        let space = axis_max_content_size;
        let tracks = &mut axis_tracks[item.track_range_excluding_lines(axis)];
        if space > 0.0 {
            distribute_item_space_to_base_size(
                is_flex,
                space,
                tracks,
                has_max_content_min_track_sizing_function,
                |track| track.growth_limit,
                IntrinsicContributionType::Maximum,
                axis_inner_node_size,
                in_proportion,
            );
        }
    }
    flush_planned_base_size_increases(axis_tracks);
}

/// Step 3.5: increase the growth limits of tracks with an intrinsic max track sizing function
#[inline(never)]
fn increase_growth_limits_for_intrinsic_maximums<Tree, EstimateFunction>(
    item_sizer: &mut IntrinsicSizeMeasurer<'_, '_, Tree, EstimateFunction>,
    axis_tracks: &mut [GridTrack],
    batch: &mut [GridItem],
    params: &StepParams,
) where
    Tree: LayoutPartialTree,
    EstimateFunction: Fn(&GridTrack, Option<f32>, &Tree) -> Option<f32>,
{
    let StepParams { axis, axis_inner_node_size, inner_node_size, in_proportion, .. } = *params;
    // 5. For intrinsic maximums: Next increase the growth limit of tracks with an intrinsic max track sizing function by
    // distributing extra space as needed to account for these items' min-content contributions.
    let has_intrinsic_max_track_sizing_function =
        move |track: &GridTrack| !track.max_track_sizing_function.has_definite_value(axis_inner_node_size);
    for item in batch.iter_mut() {
        let axis_min_content_size = item_sizer.min_content_contribution(item, axis_tracks);
        distribute_item_space_to_growth_limit(
            axis_min_content_size,
            &mut axis_tracks[item.track_range_excluding_lines(axis)],
            has_intrinsic_max_track_sizing_function,
            inner_node_size.get(axis),
            in_proportion,
        );
    }
    // Mark any tracks whose growth limit changed from infinite to finite in this step as infinitely growable for the next step.
    flush_planned_growth_limit_increases(axis_tracks, true);
}

/// Step 3.6: increase the growth limits of tracks with a max-content max track sizing function
#[inline(never)]
fn increase_growth_limits_for_max_content_maximums<Tree, EstimateFunction>(
    item_sizer: &mut IntrinsicSizeMeasurer<'_, '_, Tree, EstimateFunction>,
    axis_tracks: &mut [GridTrack],
    batch: &mut [GridItem],
    params: &StepParams,
) where
    Tree: LayoutPartialTree,
    EstimateFunction: Fn(&GridTrack, Option<f32>, &Tree) -> Option<f32>,
{
    let StepParams { axis, axis_inner_node_size, inner_node_size, in_proportion, .. } = *params;
    // 6. For max-content maximums: Lastly continue to increase the growth limit of tracks with a max track sizing function of max-content
    // by distributing extra space as needed to account for these items' max-content contributions. However, limit the growth of any
    // fit-content() tracks by their fit-content() argument.
    let has_max_content_max_track_sizing_function = |track: &GridTrack| {
        track.max_track_sizing_function.is_max_content_alike()
            || (track.max_track_sizing_function.uses_percentage() && axis_inner_node_size.is_none())
    };
    for item in batch.iter_mut() {
        let axis_max_content_size = item_sizer.max_content_contribution(item, axis_tracks);
        distribute_item_space_to_growth_limit(
            axis_max_content_size,
            &mut axis_tracks[item.track_range_excluding_lines(axis)],
            has_max_content_max_track_sizing_function,
            inner_node_size.get(axis),
            in_proportion,
        );
    }
    flush_planned_growth_limit_increases(axis_tracks, false);
}
