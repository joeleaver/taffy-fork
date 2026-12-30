//! Step 5 of the flex layout algorithm's main size determination: the container's main size
//! when it is not known (css-flexbox-1 §9.3), from its items' hypothetical main sizes or their
//! intrinsic contributions (§9.9.1).
//!
//! RINCH (#3177): split out of `flexbox.rs` with [`item_intrinsic_main_contribution`], which
//! measures items and so is on the recursion path; it is a thin spine over helpers.
//!
//! The helpers that run once per item are `#[inline]` (rinch #3566): see `compute`'s "stack per
//! level" note.
use super::base_size::{content_cross_space, is_column_table, stretched_cross_size};
use super::{horizontal_cross_less_margins, sum_axis_gaps, AlgoConstants, FlexItem, FlexLine};
use crate::compute::common::sizing_keyword::{resolve_sizing_keyword, SizingKeywordResolution};
use crate::geometry::{Line, Size};
use crate::style::{AlignSelf, AvailableSpace, FlexDirection};
use crate::tree::{LayoutFlexboxContainer, LayoutPartialTreeExt, SizingMode};
use crate::util::debug::debug_log;
use crate::util::sys::{f32_max, f32_min};
#[cfg(feature = "flexbox_balance")]
use crate::util::sys::{new_vec_with_capacity, Vec};
use crate::util::MaybeMath;

/// Determine the container's main size (if not already known)
///
/// RINCH (rinch #3623): `#[inline(never)]`: it lays children out and has one caller, the spine,
/// which would carry its frame on every level if it were inlined (`compute`'s "stack per level").
#[inline(never)]
pub(super) fn determine_container_main_size(
    tree: &mut impl LayoutFlexboxContainer,
    available_space: Size<AvailableSpace>,
    lines: &mut [FlexLine<'_>],
    constants: &mut AlgoConstants,
) {
    let dir = constants.dir;
    let main_content_box_inset = constants.content_box_inset.main_axis_sum(constants.dir);

    let outer_main_size: f32 = constants.node_outer_size.main(constants.dir).unwrap_or_else(|| {
        match available_space.main(dir) {
            AvailableSpace::Definite(main_axis_available_space) => {
                let main_axis_gap = constants.gap.main(constants.dir);
                let item_main_length = |child: &FlexItem| hypothetical_outer_main_length(child, constants);
                let longest_line_length: f32 = lines
                    .iter()
                    .map(|line| {
                        let line_main_axis_gap = sum_axis_gaps(main_axis_gap, line.items.len());
                        let total_target_size = line.items.iter().map(item_main_length).sum::<f32>();
                        total_target_size + line_main_axis_gap
                    })
                    .max_by(|a, b| a.total_cmp(b))
                    .unwrap_or(0.0);
                let size = longest_line_length + main_content_box_inset;

                // A balanced container can produce multiple lines that all fit within the
                // available space (via `flex-line-count`), in which case fit-content sizing
                // uses its max-content size: the longest line when items are balanced across
                // the minimum line count without a size limit.
                #[cfg(feature = "flexbox_balance")]
                if constants.is_balance {
                    let min_line_count = constants.line_count.unwrap_or(1);
                    let item_count = lines.iter().map(|line| line.items.len()).sum::<usize>();
                    if item_count == 0 {
                        return size;
                    }
                    let mut item_lengths: Vec<f32> = new_vec_with_capacity(item_count);
                    for line in lines.iter() {
                        for child in line.items.iter() {
                            item_lengths.push(item_main_length(child));
                        }
                    }
                    let item_counts = super::balance::balanced_line_item_counts(
                        item_lengths.iter().copied(),
                        f32::INFINITY,
                        main_axis_gap,
                        min_line_count.max(1) as usize,
                    );
                    let mut widest_line_length: f32 = 0.0;
                    let mut index = 0;
                    for count in item_counts {
                        let line_length: f32 = item_lengths[index..index + count].iter().sum::<f32>()
                            + sum_axis_gaps(main_axis_gap, count);
                        widest_line_length = widest_line_length.max(line_length);
                        index += count;
                    }
                    let max_content_size = widest_line_length + main_content_box_inset;
                    return f32_max(size, f32_min(max_content_size, main_axis_available_space));
                }

                // A row container sized to fit its content (a float, an absolutely positioned
                // box, `width: fit-content`, a start-aligned grid item, a row in a column aligned
                // to its start, ...) takes `min(max-content, max(min-content, room))` (CSS Sizing
                // 3 §5.2; rinch #2370). It took its longest line, the max-content size, whatever
                // the room. A column's main size is its height, which is its max-content size
                // (CSS Flexbox 1 §9.8 "the automatic block size"), so this is for rows only.
                if constants.is_row {
                    return fit_content_main_size(
                        tree,
                        lines,
                        available_space,
                        constants,
                        size,
                        main_axis_available_space,
                    );
                }

                if lines.len() > 1 {
                    f32_max(size, main_axis_available_space)
                } else {
                    size
                }
            }
            AvailableSpace::MinContent if constants.is_wrap => {
                let longest_line_length: f32 = lines
                    .iter()
                    .map(|line| {
                        let line_main_axis_gap = sum_axis_gaps(constants.gap.main(constants.dir), line.items.len());
                        let total_target_size = line
                            .items
                            .iter()
                            .map(|child| {
                                // RINCH (rinch #3944): an unused `width` is part of the item's
                                // contribution, which its basis then is not
                                if child.basis_ignores_width(dir) {
                                    return item_intrinsic_main_contribution(
                                        tree,
                                        child,
                                        available_space,
                                        constants,
                                        true,
                                    );
                                }
                                let padding_border_sum = (child.padding + child.border).main_axis_sum(constants.dir);
                                let (min, max) = (child.min_size.main(dir), child.max_size.main(dir));
                                (child.flex_basis.maybe_min(max).maybe_max(min)
                                    + child.margin.main_axis_sum(constants.dir))
                                .max(padding_border_sum)
                            })
                            .sum::<f32>();
                        total_target_size + line_main_axis_gap
                    })
                    .max_by(|a, b| a.total_cmp(b))
                    .unwrap_or(0.0);
                longest_line_length + main_content_box_inset
            }
            AvailableSpace::MinContent | AvailableSpace::MaxContent => {
                // Define a base main_size variable. This is mutated once for iteration over the outer
                // loop over the flex lines as:
                //   "The flex container’s max-content size is the largest sum of the afore-calculated sizes of all items within a single line."
                let mut main_size = 0.0;

                for line in lines.iter_mut() {
                    for item in line.items.iter_mut() {
                        let content_contribution =
                            item_intrinsic_main_contribution(tree, item, available_space, constants, true);
                        item.content_flex_fraction = {
                            let diff = content_contribution - item.flex_basis;
                            if diff > 0.0 {
                                diff / f32_max(1.0, item.flex_grow)
                            } else if diff < 0.0 {
                                let scaled_shrink_factor = f32_max(1.0, item.flex_shrink) * item.inner_flex_basis;
                                diff / scaled_shrink_factor
                            } else {
                                // We are assuming that diff is 0.0 here and that we haven't accidentally introduced a NaN
                                0.0
                            }
                        };
                    }

                    // TODO Spec says to scale everything by the line's max flex fraction. But neither Chrome nor firefox implement this
                    // so we don't either. But if we did want to, we'd need this computation here (and to use it below):
                    //
                    // Within each line, find the largest max-content flex fraction among all the flex items.
                    // let line_flex_fraction = line
                    //     .items
                    //     .iter()
                    //     .map(|item| item.content_flex_fraction)
                    //     .max_by(|a, b| a.total_cmp(b))
                    //     .unwrap_or(0.0); // Unwrap case never gets hit because there is always at least one item a line

                    // Add each item’s flex base size to the product of:
                    //   - its flex grow factor (or scaled flex shrink factor,if the chosen max-content flex fraction was negative)
                    //   - the chosen max-content flex fraction
                    // then clamp that result by the max main size floored by the min main size.
                    //
                    // The flex container’s max-content size is the largest sum of the afore-calculated sizes of all items within a single line.
                    let item_main_size_sum = line
                        .items
                        .iter_mut()
                        .map(|item| {
                            let flex_fraction = item.content_flex_fraction;
                            // let flex_fraction = line_flex_fraction;

                            let flex_contribution = if item.content_flex_fraction > 0.0 {
                                f32_max(1.0, item.flex_grow) * flex_fraction
                            } else if item.content_flex_fraction < 0.0 {
                                let scaled_shrink_factor = f32_max(1.0, item.flex_shrink) * item.inner_flex_basis;
                                if scaled_shrink_factor == 0.0 {
                                    0.0
                                } else {
                                    scaled_shrink_factor * flex_fraction
                                }
                            } else {
                                0.0
                            };
                            let size = item.flex_basis + flex_contribution;
                            item.outer_target_size.set_main(constants.dir, size);
                            item.target_size.set_main(constants.dir, size);
                            size
                        })
                        .sum::<f32>();

                    let gap_sum = sum_axis_gaps(constants.gap.main(constants.dir), line.items.len());
                    main_size = f32_max(main_size, item_main_size_sum + gap_sum)
                }

                main_size + main_content_box_inset
            }
        }
    });

    let outer_main_size = outer_main_size
        .maybe_clamp(constants.min_size.main(constants.dir), constants.max_size.main(constants.dir))
        .max(main_content_box_inset - constants.scrollbar_gutter.main(constants.dir));

    // let outer_main_size = inner_main_size + constants.padding_border.main_axis_sum(constants.dir);
    let inner_main_size = f32_max(outer_main_size - main_content_box_inset, 0.0);
    constants.container_size.set_main(constants.dir, outer_main_size);
    constants.inner_container_size.set_main(constants.dir, inner_main_size);
    constants.node_inner_size.set_main(constants.dir, Some(inner_main_size));
}

/// The outer min- or max-content contribution of `item` to its container's main size: the item
/// sized under the main-axis constraint of `available_space` (min- or max-content), clamped by
/// its flex base size and its min and max main sizes (CSS Flexbox 1 §9.9.3).
///
/// `basis_measured_alike` says the item's flex base size was found under the same constraint, as
/// it is when the container itself is sized under it: the basis then clamps the contribution (it
/// is a floor for an item that does not shrink and a ceiling for one that does not grow), and a
/// scroll container contributes its basis without being measured again. A container fitting
/// definite room (rinch #2370) asks for its items' min-content contributions with their bases
/// found at max-content: the basis plays no part then, as in Chrome 156, where an item that does
/// not shrink overflows a float rather than widening it.
///
/// RINCH (#3177): on the recursion path when the container's main size is found from its items:
/// what is found without measuring the item, and what is done with its measure, are in helpers
/// that return first.
fn item_intrinsic_main_contribution(
    tree: &mut impl LayoutFlexboxContainer,
    item: &FlexItem,
    available_space: Size<AvailableSpace>,
    constants: &AlgoConstants,
    basis_measured_alike: bool,
) -> f32 {
    match intrinsic_main_contribution_inputs(item, available_space, constants, basis_measured_alike) {
        Contribution::Known(contribution) => contribution,
        Contribution::Measure { known_dimensions, available_space } => {
            // Either the min- or max- content size depending on which constraint we are sizing under.
            // TODO: Optimise by using already computed values where available
            debug_log!("COMPUTE CHILD BASE SIZE (for intrinsic main size):");
            let measured_main_size = tree.measure_child_size(
                item.node,
                known_dimensions,
                constants.parent_size_of(item),
                available_space,
                SizingMode::ContentSize,
                constants.dir.main_axis(),
                Line::FALSE,
            );
            measured_intrinsic_main_contribution(item, constants, known_dimensions, measured_main_size)
        }
    }
}

/// An item's intrinsic main-size contribution, if it is found without measuring the item, or
/// else what to measure it with
enum Contribution {
    /// The item's contribution
    Known(f32),
    /// The item is measured with these known dimensions in this available space
    Measure {
        /// The known dimensions to measure the item with
        known_dimensions: Size<Option<f32>>,
        /// The available space to measure the item in
        available_space: Size<AvailableSpace>,
    },
}

/// `item`'s contribution to its container's main size (see [`item_intrinsic_main_contribution`])
/// where it is found without measuring the item, or else the known dimensions and available space
/// to measure it with.
#[inline]
fn intrinsic_main_contribution_inputs(
    item: &FlexItem,
    available_space: Size<AvailableSpace>,
    constants: &AlgoConstants,
    basis_measured_alike: bool,
) -> Contribution {
    let dir = constants.dir;
    // RINCH: a table in a column takes the main size it was found to have, its wrapper's: its
    // `height`, min and max below are not all its wrapper's (Chrome 159, rinch #3869: a `height:
    // 100px` table under 35px of captions makes an `auto` column 135)
    if is_column_table(dir, item) {
        return Contribution::Known(item.hypothetical_outer_size.main(dir));
    }
    // RINCH (rinch #3944): a column's content height is the sum of its items' hypothetical main
    // sizes (css-flexbox-1 §9.3 and §9.8), so an item of `flex-basis: content` counts its
    // content's height there and not its `height`: Chrome 159 makes the `auto` column around a
    // `flex: none; flex-basis: content; height: 100px` item of 30px content 30 tall.
    if item.basis_is_content && !constants.is_row {
        return Contribution::Known(item.hypothetical_outer_size.main(dir));
    }
    // RINCH: a compressible replaced item's min-content contribution in a row is computed with its
    // percentages resolved against zero (css-sizing-3 §5.2.2): its length `min-width`, or nothing,
    // floored by its padding and border. Its length `width` or flex basis gives way (rinch #2431,
    // a `width: 800px; max-width: 100%` picture that gave a row 800 at min-content).
    if constants.is_row && item.is_compressible && available_space.main(dir) == AvailableSpace::MinContent {
        let padding_border_sum = (item.padding + item.border).main_axis_sum(dir);
        return Contribution::Known(
            item.min_size.main(dir).unwrap_or(0.0).max(padding_border_sum) + item.margin.main_axis_sum(dir),
        );
    }
    // RINCH (rinch #3944): a basis of `content` beside a `width` is no measure of the item's
    // contribution either: it neither clamps it nor stands for it.
    let basis_measured_alike = basis_measured_alike && !item.basis_ignores_width(dir);
    let (style_min, style_max) = item.main_limits(dir);
    let style_preferred = item.size.main(constants.dir);

    // The spec seems a bit unclear on this point (my initial reading was that the `.maybe_max(style_preferred)` should
    // not be included here), however this matches both Chrome and Firefox as of 9th March 2023.
    //
    // Spec: https://www.w3.org/TR/css-flexbox-1/#intrinsic-item-contributions
    // Spec modification: https://www.w3.org/TR/css-flexbox-1/#change-2016-max-contribution
    // Issue: https://github.com/w3c/csswg-drafts/issues/1435
    // Gentest: padding_border_overrides_size_flex_basis_0.html
    let clamping_basis = Some(item.flex_basis).maybe_max(style_preferred);
    let clamping_basis = clamping_basis.filter(|_| basis_measured_alike);
    // The max main size holds that floor too (rinch #3998): a `flex: none; max-width: 60px` thumbnail
    // that is 89 wide by its content or its `width` counts 60 (Chrome 159). Not a
    // max height through its ratio, which does not hold a `flex-basis`.
    let flex_basis_min = clamping_basis.filter(|_| item.flex_shrink == 0.0).maybe_min(item.max_size.main(dir));
    let flex_basis_max = clamping_basis.filter(|_| item.flex_grow == 0.0);

    let min_main_size = style_min
        .maybe_max(flex_basis_min)
        .or(flex_basis_min)
        .unwrap_or(item.resolved_minimum_main_size)
        .max(item.resolved_minimum_main_size);
    let max_main_size = style_max.maybe_min(flex_basis_max).or(flex_basis_max).unwrap_or(f32::INFINITY);

    match (min_main_size, style_preferred, max_main_size) {
        // If the clamping values are such that max <= min, then we can avoid the expensive step of computing the content size
        // as we know that the clamping values will override it anyway
        (min, Some(pref), max) if max <= min || max <= pref => {
            Contribution::Known(pref.min(max).max(min) + item.margin.main_axis_sum(constants.dir))
        }
        (min, _, max) if max <= min => Contribution::Known(min + item.margin.main_axis_sum(constants.dir)),

        // Else compute the min- or -max content size and apply the full formula for computing the
        // min- or max- content contribution
        _ if item.is_scroll_container() && basis_measured_alike => {
            Contribution::Known(item.flex_basis + item.margin.main_axis_sum(constants.dir))
        }

        // If the item has a definite preferred main size then that is its content
        // contribution (an inherent-size measure of the item would return it), floored
        // by the item's main-axis padding+border, so measuring the item can be skipped.
        // Min/max clamping is applied in the same way as for measured contributions.
        (_, Some(pref), _) => {
            let item_pb_main = item.padding.main_axis_sum(constants.dir) + item.border.main_axis_sum(constants.dir);
            let content_main_size = pref.max(item_pb_main) + item.margin.main_axis_sum(constants.dir);
            Contribution::Known(if constants.is_row {
                content_main_size.maybe_clamp(style_min, style_max)
            } else {
                content_main_size.max(item.flex_basis).maybe_clamp(style_min, style_max)
            })
        }

        _ => {
            // Parent size for child sizing
            let cross_axis_parent_size = constants.node_inner_size.cross(dir);

            // Available space for child sizing
            let cross_axis_margin_sum = constants.margin.cross_axis_sum(dir);
            let child_min_cross = item.min_size.cross(dir).maybe_add(cross_axis_margin_sum);
            let child_max_cross = item.max_size.cross(dir).maybe_add(cross_axis_margin_sum);
            let cross_axis_available_space: AvailableSpace = available_space
                .cross(dir)
                .map_definite_value(|val| constants.divided_cross_space(cross_axis_parent_size.unwrap_or(val)))
                .maybe_clamp(child_min_cross, child_max_cross);

            let mut child_available_space = available_space
                .with_cross(dir, horizontal_cross_less_margins(constants, cross_axis_available_space, item.margin));
            if let Some(space) = content_cross_space(constants, child_available_space.cross(dir), item) {
                child_available_space.set_cross(dir, space);
            }
            // RINCH (rinch #3944): a `width` that is a content keyword is the item's contribution
            // under either constraint, where a basis of `content` does not hold it to that size.
            if item.basis_ignores_width(dir) {
                if let Some(SizingKeywordResolution::Measure(available)) =
                    resolve_sizing_keyword(item.size_style.main(dir), None, None)
                {
                    child_available_space.set_main(dir, available);
                }
            }

            // Known dimensions for child sizing
            let child_known_dimensions = {
                let mut ckd = item.size.with_main(dir, None);
                if item.align_self == AlignSelf::STRETCH && ckd.cross(dir).is_none() {
                    ckd.set_cross(dir, stretched_cross_size(constants, cross_axis_available_space, item));
                }
                ckd
            };

            Contribution::Measure { known_dimensions: child_known_dimensions, available_space: child_available_space }
        }
    }
}

/// `item`'s contribution to its container's main size from its main size measured with
/// `child_known_dimensions` (see [`item_intrinsic_main_contribution`])
#[inline]
fn measured_intrinsic_main_contribution(
    item: &FlexItem,
    constants: &AlgoConstants,
    child_known_dimensions: Size<Option<f32>>,
    measured_main_size: f32,
) -> f32 {
    let dir = constants.dir;
    let (style_min, style_max) = item.main_limits(dir);

    // A known cross size is transferred through the item's aspect-ratio
    // and floors the measured content size
    let transferred_main_size = child_known_dimensions.cross(dir).and_then(|cross| item.main_through_ratio(dir, cross));

    let content_main_size =
        measured_main_size.maybe_max(transferred_main_size) + item.margin.main_axis_sum(constants.dir);

    // This is somewhat bizarre in that it's asymmetrical depending whether the flex container is a column or a row.
    //
    // I *think* this might relate to https://drafts.csswg.org/css-flexbox-1/#algo-main-container:
    //
    //    "The automatic block size of a block-level flex container is its max-content size."
    //
    // Which could suggest that flex-basis defining a vertical size does not shrink because it is in the block axis, and the automatic size
    // in the block axis is a MAX content size. Whereas a flex-basis defining a horizontal size does shrink because the automatic size in
    // inline axis is MIN content size (although I don't have a reference for that).
    //
    // Ultimately, this was not found by reading the spec, but by trial and error fixing tests to align with Webkit/Firefox output.
    // (see the `flex_basis_unconstraint_row` and `flex_basis_uncontraint_column` generated tests which demonstrate this)
    if constants.is_row {
        // RINCH (rinch #3944): its automatic minimum is in the contribution too: an `aspect-ratio: 2`
        // item of 90px content is 80 wide through the ratio in a row 40 tall, and holds the row at 90.
        let minimum = item.resolved_minimum_main_size + item.margin.main_axis_sum(constants.dir);
        content_main_size.maybe_clamp(style_min, style_max).max(minimum)
    } else {
        content_main_size.max(item.flex_basis).maybe_clamp(style_min, style_max)
    }
}

/// The main size of a row flex container that is sized to fit its content in definite room:
/// `min(max-content, max(min-content, room))` (CSS Sizing 3 §5.2; rinch #2370), its padding and
/// border included. `longest_line` is the outer length of its longest line, the items at their
/// hypothetical main sizes, as the lines were collected in `inner_room`, the room for its
/// content box.
///
/// The max-content size is the sum of the items' max-content contributions. An item's flex base
/// size, from a max-content measure, is that contribution, except where a `flex-basis` set it:
/// `flex: 1 1 0` makes a basis of 0 whatever the content, and such an item is measured, and
/// `flex-basis: content` leaves out a `width`, which is then the contribution (§9.9.3). The
/// min-content size is the sum of the items' min-content contributions in a single-line
/// container and the largest of them in a multi-line one (CSS Flexbox 1 §9.9.1). Each is found
/// only when the answer needs it, so a container whose content fits its room measures nothing
/// more than it did.
fn fit_content_main_size(
    tree: &mut impl LayoutFlexboxContainer,
    lines: &[FlexLine<'_>],
    available_space: Size<AvailableSpace>,
    constants: &AlgoConstants,
    longest_line: f32,
    inner_room: f32,
) -> f32 {
    let dir = constants.dir;
    let inset = constants.content_box_inset.main_axis_sum(dir);
    // The available space was handed on less the container's padding and border.
    let room = inner_room + inset;
    let gap = constants.gap.main(dir);
    let items = || lines.iter().flat_map(|line| line.items.iter());
    let item_count = items().count();
    // A basis that a `flex-basis` set, not the content or the preferred size, or that is the
    // content's where the preferred size is the contribution.
    let basis_is_not_contribution = |item: &FlexItem| {
        (item.flex_basis_is_definite && item.size.main(dir).is_none() && item.aspect_ratio.is_none())
            || item.basis_ignores_width(dir)
    };

    // An item with a max size contributes its basis capped by it, which its hypothetical size in
    // `longest_line` is not (rinch #2389 review).
    let has_max_size = |item: &FlexItem| item.max_size.main(dir).is_some();
    let max_content = if !constants.is_wrap && !items().any(basis_is_not_contribution) && !items().any(has_max_size) {
        // One line, every item at its max-content basis.
        longest_line
    } else {
        let max_content_space = available_space.with_main(dir, AvailableSpace::MaxContent);
        let mut sum = 0.0;
        for item in items() {
            sum += if basis_is_not_contribution(item) {
                item_intrinsic_main_contribution(tree, item, max_content_space, constants, false)
            } else {
                max_content_outer_length(item, constants)
            };
        }
        sum + sum_axis_gaps(gap, item_count) + inset
    };
    if max_content <= room {
        return max_content;
    }
    if constants.is_wrap && longest_line <= room && !items().any(basis_is_not_contribution) {
        // Lines that each fit the room: no item's min-content contribution, at most its basis,
        // passes the room either.
        return room;
    }

    let min_content_space = available_space.with_main(dir, AvailableSpace::MinContent);
    let mut min_content: f32 = 0.0;
    for item in items() {
        let contribution = item_intrinsic_main_contribution(tree, item, min_content_space, constants, false);
        min_content = if constants.is_wrap { min_content.max(contribution) } else { min_content + contribution };
    }
    if !constants.is_wrap {
        min_content += sum_axis_gaps(gap, item_count);
    }
    f32_min(max_content, f32_max(min_content + inset, room))
}

/// The outer max-content contribution of an item whose basis is its max-content size (or its
/// preferred size): the basis clamped by its max and then its min main size (a min size above
/// the max wins), its margins added, and never less than its padding and border.
fn max_content_outer_length(item: &FlexItem, constants: &AlgoConstants) -> f32 {
    let dir = constants.dir;
    let padding_border_sum = (item.padding + item.border).main_axis_sum(dir);
    (item.flex_basis.maybe_min(item.main_limits(dir).1).maybe_max(line_minimum(item, dir))
        + item.margin.main_axis_sum(dir))
    .max(padding_border_sum)
}

/// The outer length of `item` at its hypothetical main size, as a line holds it.
fn hypothetical_outer_main_length(item: &FlexItem, constants: &AlgoConstants) -> f32 {
    let padding_border_sum = (item.padding + item.border).main_axis_sum(constants.dir);
    (item.flex_basis.maybe_max(line_minimum(item, constants.dir)) + item.margin.main_axis_sum(constants.dir))
        .max(padding_border_sum)
}

/// The minimum main size a line holds `item` to. RINCH (rinch #3944): in a row, with an aspect
/// ratio, its automatic minimum too, which can be more than a basis that is its height through the
/// ratio.
fn line_minimum(item: &FlexItem, dir: FlexDirection) -> Option<f32> {
    let minimum = item.main_limits(dir).0;
    if dir.is_row() && item.aspect_ratio.is_some() {
        Some(item.resolved_minimum_main_size.maybe_max(minimum))
    } else {
        minimum
    }
}
