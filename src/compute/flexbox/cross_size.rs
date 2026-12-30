//! Cross size determination (css-flexbox-1 §9.4): the hypothetical cross size of each item
//! (step 7), the baselines of the items that take part in baseline alignment, the cross size of
//! each line (step 8), `align-content: stretch` (step 9) and each item's used cross size
//! (step 11). Steps 8 to 11 were split out of `flexbox.rs` unchanged (rinch #3595).
//!
//! RINCH (#3177): both lay out items, so they are on the recursion path of nested flex
//! containers. Each is a thin spine that keeps only what is live across an item's layout; the
//! rest is in helpers that return before it (in a debug build every local of a function has its
//! own stack slot).
//!
//! The helpers that run once per item are `#[inline]` (rinch #3566): see `compute`'s "stack per
//! level" note.
use super::base_size::is_column_table;
use super::sum_axis_gaps;
use super::{horizontal_cross_less_margins, item_known_dimension_definiteness, AlgoConstants, FlexItem, FlexLine};
use crate::geometry::{Line, Size};
use crate::style::CoreStyle;
use crate::style::{AlignContent, AlignSelf, AvailableSpace};
use crate::tree::{LayoutFlexboxContainer, LayoutPartialTreeExt};
use crate::tree::{LayoutInput, LayoutOutput, RunMode, SizingMode};
use crate::util::sys::f32_max;
use crate::util::MaybeMath;
use crate::util::{MaybeResolve, ResolveOrZero};
use crate::{AbsoluteAxis, BoxSizing, RequestedAxis};

use super::super::common::sizing_keyword::{resolve_min_max_keyword, resolve_sizing_keyword, SizingKeywordResolution};

/// What an item's hypothetical cross size is found from, worked out by
/// [`hypothetical_cross_inputs`]
struct HypotheticalCrossInputs {
    /// The item's padding and border in the cross axis
    padding_border_sum: f32,
    /// The available space in the main axis: the container's main size
    known_main: AvailableSpace,
    /// The item's min cross size, with a size transferred through its aspect ratio
    transferred_min_cross: Option<f32>,
    /// The item's max cross size, with a size transferred through its aspect ratio
    transferred_max_cross: Option<f32>,
    /// The item's own cross size, if it has one; if not it is measured
    cross: Option<f32>,
    /// The available space in the cross axis the item is measured in
    available_cross: AvailableSpace,
}

/// Determine the hypothetical cross size of each item.
///
/// # [9.4. Cross Size Determination](https://www.w3.org/TR/css-flexbox-1/#cross-sizing)
///
/// - [**Determine the hypothetical cross size of each item**](https://www.w3.org/TR/css-flexbox-1/#algo-cross-item)
///   by performing layout with the used main size and the available space, treating auto as fit-content.
///
/// RINCH (rinch #3623): `#[inline(never)]`: it lays children out and has one caller, the spine,
/// which would carry its frame on every level if it were inlined (`compute`'s "stack per level").
#[inline(never)]
pub(super) fn determine_hypothetical_cross_size(
    tree: &mut impl LayoutFlexboxContainer,
    line: &mut FlexLine,
    constants: &AlgoConstants,
    available_space: Size<AvailableSpace>,
) {
    for child in line.items.iter_mut() {
        if constants.is_row && child.min_max_keywords {
            resolve_cross_min_max_keywords(tree, constants, available_space, child);
        }
        let inputs = hypothetical_cross_inputs(constants, available_space, child);

        // RINCH: measured from the content is imposed from outside
        // ([`LayoutInput::known_height_is_outer`]); a size of its own is not.
        let measures_table = table_measures_itself(constants, child);
        child.cross_is_outer = inputs.cross.is_none() || measures_table;
        let child_inner_cross = match inputs.cross {
            Some(cross) if !measures_table => cross,
            _ => {
                let measured = tree
                    .compute_child_layout(child.node, hypothetical_cross_layout_input(constants, child, &inputs))
                    .size
                    .get_abs(constants.dir.cross_axis());
                measured_hypothetical_cross(constants, child, &inputs, measured)
            }
        };

        // RINCH: a table in a column is never narrower than its columns' minimum, whatever its
        // `width` (Chrome 156, rinch #2328): the item lays out wider, and the line is as wide.
        let child_inner_cross = if !constants.is_row && child.resolves_own_width {
            f32_max(child_inner_cross, columns_minimum_width(tree, constants, child, inputs.known_main))
        } else {
            child_inner_cross
        };
        let child_outer_cross = child_inner_cross + child.margin.cross_axis_sum(constants.dir);

        child.hypothetical_inner_size.set_cross(constants.dir, child_inner_cross);
        child.hypothetical_outer_size.set_cross(constants.dir, child_outer_cross);
    }
}

/// RINCH (rinch #1275): resolve a row item's `min-height`/`max-height` sizing keywords into its
/// `min_size` and `max_size`, with the main size it was flexed to: a content keyword is its
/// content's height at that width, and `stretch` the container's inner height less the item's
/// margins. A column item's cross axis is its width, resolved before its flex base size
/// (`base_size::resolve_min_max_keywords`).
#[inline(never)]
fn resolve_cross_min_max_keywords(
    tree: &mut impl LayoutFlexboxContainer,
    constants: &AlgoConstants,
    available_space: Size<AvailableSpace>,
    child: &mut FlexItem,
) {
    let style = tree.get_flexbox_child_style(child.node);
    let (min_style, max_style) = (style.min_size().height, style.max_size().height);
    drop(style);
    let stretch = constants
        .node_inner_size
        .height
        .map(|val| constants.divided_cross_space(val))
        .maybe_sub(child.margin.vertical_axis_sum());
    let known_dimensions = Size { width: Some(child.target_size.width), height: None };
    let available_space = Size {
        width: AvailableSpace::Definite(child.target_size.width),
        height: available_space.height.map_definite_value(|val| constants.divided_cross_space(val)),
    };
    let (node, parent_size) = (child.node, constants.parent_size_of(child));
    let resolve = |tree: &mut _, style| {
        resolve_min_max_keyword(
            tree,
            node,
            style,
            AbsoluteAxis::Vertical,
            known_dimensions,
            parent_size,
            available_space,
            stretch,
        )
    };
    if min_style.is_sizing_keyword() {
        child.min_size.height = resolve(tree, min_style);
    }
    if max_style.is_sizing_keyword() {
        child.max_size.height = resolve(tree, max_style);
    }
}

/// RINCH (rinch #3857): whether `child` is a table in a row, whose hypothetical height is always
/// measured: it is its wrapper's, captions included, its table box's own `height` (the measure's
/// known height) clamped by its own min and max.
#[inline]
fn table_measures_itself(constants: &AlgoConstants, child: &FlexItem) -> bool {
    constants.is_row && child.resolves_own_height
}

/// The sizes and available space `child`'s hypothetical cross size is found from.
#[inline]
fn hypothetical_cross_inputs(
    constants: &AlgoConstants,
    available_space: Size<AvailableSpace>,
    child: &FlexItem,
) -> HypotheticalCrossInputs {
    let padding_border_sum = (child.padding + child.border).cross_axis_sum(constants.dir);

    let child_known_main = constants.container_size.main(constants.dir).into();

    // Sizes transferred through the aspect ratio clamp the hypothetical cross size
    // https://github.com/w3c/csswg-drafts/issues/10997
    let (transferred_min_size, transferred_max_size) = child.limits_through_ratio();
    let transferred_min_cross = transferred_min_size.cross(constants.dir);
    let transferred_max_cross = transferred_max_size.cross(constants.dir);

    let child_cross = child
        .size
        .cross(constants.dir)
        .maybe_clamp(transferred_min_cross, transferred_max_cross)
        .maybe_max(padding_border_sum);

    let child_available_cross = horizontal_cross_less_margins(
        constants,
        available_space.cross(constants.dir).map_definite_value(|val| constants.divided_cross_space(val)),
        child.margin,
    )
    .maybe_clamp(transferred_min_cross, transferred_max_cross)
    .maybe_max(padding_border_sum);

    // A cross size that is a sizing keyword (min-content, max-content, fit-content,
    // fit-content(...)) determines the available space constraint the item is measured under.
    // The `stretch` keyword is not resolved here: it stretches to the flex line, which is
    // handled in `determine_used_cross_size`
    let cross_stretch_size = constants
        .node_inner_size
        .cross(constants.dir)
        .map(|val| constants.divided_cross_space(val))
        .maybe_sub(child.margin.cross_axis_sum(constants.dir));
    let child_available_cross = match resolve_sizing_keyword(
        child.size_style.cross(constants.dir),
        cross_stretch_size,
        constants.parent_size_of(child).cross(constants.dir),
    ) {
        Some(SizingKeywordResolution::Measure(available)) => available,
        _ => child_available_cross,
    };

    // RINCH (#1562): in a row, a height the item has only from its ratio is a floor under its
    // content (`ratio_height_is_content_floor`): it is measured, and floored below.
    let ratio_cross_is_floor = constants.is_row
        && child.ratio_height_is_content_floor
        && child.aspect_ratio.is_some()
        && child.preferred_size.height.is_none();
    // RINCH: a table in a row resolves its own height from its `height`, min and max, its table
    // box's (rinch #3857): it is measured at its `height`, unclamped, for its wrapper's
    // (`measures_table`). Clamped here, a 100px one under `min-height: stretch` came out at the
    // room, as its table box's, its captions on top.
    let child_cross = if table_measures_itself(constants, child) {
        child.size.cross(constants.dir).maybe_max(padding_border_sum)
    } else if ratio_cross_is_floor {
        None
    } else {
        child_cross
    };

    HypotheticalCrossInputs {
        padding_border_sum,
        known_main: child_known_main,
        transferred_min_cross,
        transferred_max_cross,
        cross: child_cross,
        available_cross: child_available_cross,
    }
}

/// The inputs `child` is measured with when it has no cross size of its own
#[inline]
fn hypothetical_cross_layout_input(
    constants: &AlgoConstants,
    child: &FlexItem,
    inputs: &HypotheticalCrossInputs,
) -> LayoutInput {
    let child_cross = inputs.cross;
    LayoutInput {
        run_mode: RunMode::ComputeSize,
        sizing_mode: SizingMode::ContentSize,
        axis: constants.dir.cross_axis().into(),
        known_dimensions: Size {
            width: if constants.is_row { child.target_size.width.into() } else { child_cross },
            height: if constants.is_row { child_cross } else { child.target_size.height.into() },
        },
        known_dimensions_are_definite: item_known_dimension_definiteness(constants, child),
        parent_size: constants.parent_size_of(child),
        available_space: Size {
            width: if constants.is_row { inputs.known_main } else { inputs.available_cross },
            height: if constants.is_row { inputs.available_cross } else { inputs.known_main },
        },
        vertical_margins_are_collapsible: Line::FALSE,
        known_height_is_outer: is_column_table(constants.dir, child),
        parent_applies_height_styles: is_column_table(constants.dir, child),
        block_stretch_ignores_margins: Line::FALSE,
    }
}

/// `child`'s inner hypothetical cross size from the cross size it `measured`
#[inline]
fn measured_hypothetical_cross(
    constants: &AlgoConstants,
    child: &FlexItem,
    inputs: &HypotheticalCrossInputs,
    measured: f32,
) -> f32 {
    // RINCH (#1571): a cross size with no size of its own comes through the ratio from
    // the main size after flexing (css-flexbox-1 §9.4 step 7 lays the item out with
    // its used main size), outright or, for a height, as a floor under the content's
    // height. A leaf measured in `ContentSize` mode does not apply the ratio itself, so
    // `flex: 1; aspect-ratio: 4` grown from a 0 basis was 0 tall.
    let measured = match child.cross_through_ratio(constants.dir, child.target_size.main(constants.dir)) {
        Some(ratio_cross) => {
            if constants.is_row && child.ratio_height_is_content_floor {
                measured.max(ratio_cross)
            } else {
                ratio_cross
            }
        }
        None => measured,
    };
    // RINCH: measured from the content is imposed from outside. A table measures its own
    // min and max on its table box, so it is not clamped again here (rinch #2596).
    if constants.is_row && child.resolves_own_height {
        measured.max(inputs.padding_border_sum)
    } else {
        measured.maybe_clamp(inputs.transferred_min_cross, inputs.transferred_max_cross).max(inputs.padding_border_sum)
    }
}

/// The minimum width of a table's columns, for a table in a column (rinch #2328)
fn columns_minimum_width(
    tree: &mut impl LayoutFlexboxContainer,
    constants: &AlgoConstants,
    child: &FlexItem,
    known_main: AvailableSpace,
) -> f32 {
    tree.measure_child_size(
        child.node,
        Size::NONE,
        constants.parent_size_of(child),
        Size { width: AvailableSpace::MinContent, height: known_main },
        SizingMode::ContentSize,
        crate::AbsoluteAxis::Horizontal,
        Line::FALSE,
    )
}

/// Calculate the base lines of the children.
///
/// RINCH (rinch #3623): `#[inline(never)]`: it lays children out and has one caller, the spine,
/// which would carry its frame on every level if it were inlined (`compute`'s "stack per level").
#[inline(never)]
pub(super) fn calculate_children_base_lines(
    tree: &mut impl LayoutFlexboxContainer,
    node_size: Size<Option<f32>>,
    available_space: Size<AvailableSpace>,
    flex_lines: &mut [FlexLine],
    constants: &AlgoConstants,
) {
    // Only compute baselines for flex rows because we only support baseline alignment in the cross axis
    // where that axis is also the inline axis
    // TODO: this may need revisiting if/when we support vertical writing modes
    if !constants.is_row {
        return;
    }

    for line in flex_lines {
        // If a flex line has one or zero items participating in baseline alignment then baseline alignment is a no-op so we skip
        if !line_has_baseline_alignment(line, constants) {
            continue;
        }

        for child in line.items.iter_mut() {
            // Only calculate baselines for children participating in baseline alignment
            if !child.participates_in_baseline_alignment(constants.dir) {
                continue;
            }

            let measured_size_and_baselines = tree
                .compute_child_layout(child.node, baseline_layout_input(constants, child, node_size, available_space));
            set_item_baseline(child, &measured_size_and_baselines);
        }
    }
}

/// Whether more than one of `line`'s items participates in baseline alignment
#[inline]
fn line_has_baseline_alignment(line: &FlexLine, constants: &AlgoConstants) -> bool {
    let line_baseline_child_count =
        line.items.iter().filter(|child| child.participates_in_baseline_alignment(constants.dir)).count();
    line_baseline_child_count > 1
}

/// The inputs an item is laid out with to find its baseline
#[inline]
fn baseline_layout_input(
    constants: &AlgoConstants,
    child: &FlexItem,
    node_size: Size<Option<f32>>,
    available_space: Size<AvailableSpace>,
) -> LayoutInput {
    LayoutInput {
        run_mode: RunMode::PerformLayout,
        sizing_mode: SizingMode::ContentSize,
        axis: RequestedAxis::Both,
        known_dimensions: Size {
            width: if constants.is_row {
                child.target_size.width.into()
            } else {
                child.hypothetical_inner_size.width.into()
            },
            height: if constants.is_row {
                child.hypothetical_inner_size.height.into()
            } else {
                child.target_size.height.into()
            },
        },
        known_dimensions_are_definite: item_known_dimension_definiteness(constants, child),
        parent_size: constants.parent_size_of(child),
        available_space: Size {
            width: if constants.is_row {
                constants.container_size.width.into()
            } else {
                available_space.width.maybe_set(node_size.width)
            },
            height: if constants.is_row {
                available_space.height.maybe_set(node_size.height)
            } else {
                constants.container_size.height.into()
            },
        },
        vertical_margins_are_collapsible: Line::FALSE,
        // RINCH: as the item is laid out in the end: a table's hypothetical height is its wrapper's,
        // captions included. As its table box's, a bottom caption put the baseline of a table with no
        // line in its cells one caption too low (rinch #3857).
        known_height_is_outer: child.resolves_own_height && (!constants.is_row || child.cross_is_outer),
        parent_applies_height_styles: is_column_table(constants.dir, child),
        block_stretch_ignores_margins: Line::FALSE,
    }
}

/// Sets `child`'s baseline from its layout output
#[inline]
fn set_item_baseline(child: &mut FlexItem, measured_size_and_baselines: &LayoutOutput) {
    let baseline = measured_size_and_baselines.baselines.first;
    let height = measured_size_and_baselines.size.height;

    // Scroll containers' baselines are determined from their content as if scrolled to the
    // initial position, but are additionally clamped to their border box.
    // See https://github.com/w3c/csswg-drafts/issues/7660
    let baseline = if child.overflow.y.is_scroll_container() {
        baseline.unwrap_or(height).min(height).max(0.0)
    } else {
        baseline.unwrap_or(height)
    };

    child.baseline = baseline + child.margin.top;
}

/// Calculate the cross size of each flex line.
///
/// # [9.4. Cross Size Determination](https://www.w3.org/TR/css-flexbox-1/#cross-sizing)
///
/// - [**Calculate the cross size of each flex line**](https://www.w3.org/TR/css-flexbox-1/#algo-cross-line).
#[inline]
pub(super) fn calculate_cross_size(
    flex_lines: &mut [FlexLine],
    node_size: Size<Option<f32>>,
    constants: &AlgoConstants,
) {
    // If the flex container is single-line and has a definite cross size,
    // the cross size of the flex line is the flex container’s inner cross size.
    if !constants.is_wrap && node_size.cross(constants.dir).is_some() {
        let cross_axis_padding_border = constants.content_box_inset.cross_axis_sum(constants.dir);
        let cross_min_size = constants.min_size.cross(constants.dir);
        let cross_max_size = constants.max_size.cross(constants.dir);
        flex_lines[0].cross_size = node_size
            .cross(constants.dir)
            .maybe_clamp(cross_min_size, cross_max_size)
            .maybe_sub(cross_axis_padding_border)
            .maybe_max(0.0)
            .unwrap_or(0.0);
    } else {
        // Otherwise, for each flex line:
        //
        //    1. Collect all the flex items whose inline-axis is parallel to the main-axis, whose
        //       align-self is baseline, and whose cross-axis margins are both non-auto. Find the
        //       largest of the distances between each item’s baseline and its hypothetical outer
        //       cross-start edge, and the largest of the distances between each item’s baseline
        //       and its hypothetical outer cross-end edge, and sum these two values.

        //    2. Among all the items not collected by the previous step, find the largest
        //       outer hypothetical cross size.

        //    3. The used cross-size of the flex line is the largest of the numbers found in the
        //       previous two steps and zero.
        for line in flex_lines.iter_mut() {
            let max_baseline: f32 = line.items.iter().map(|child| child.baseline).fold(0.0, |acc, x| acc.max(x));
            line.cross_size = line
                .items
                .iter()
                .map(|child| {
                    if child.participates_in_baseline_alignment(constants.dir) {
                        max_baseline - child.baseline + child.hypothetical_outer_size.cross(constants.dir)
                    } else {
                        child.hypothetical_outer_size.cross(constants.dir)
                    }
                })
                .fold(0.0, |acc, x| acc.max(x));
        }

        // If the flex container is single-line, then clamp the line’s cross-size to be within the container’s computed min and max cross sizes.
        // Note that if CSS 2.1’s definition of min/max-width/height applied more generally, this behavior would fall out automatically.
        if !constants.is_wrap {
            let cross_axis_padding_border = constants.content_box_inset.cross_axis_sum(constants.dir);
            let cross_min_size = constants.min_size.cross(constants.dir);
            let cross_max_size = constants.max_size.cross(constants.dir);
            flex_lines[0].cross_size = flex_lines[0].cross_size.maybe_clamp(
                cross_min_size.maybe_sub(cross_axis_padding_border),
                cross_max_size.maybe_sub(cross_axis_padding_border),
            );
        }
    }
}

/// Handle 'align-content: stretch'.
///
/// # [9.4. Cross Size Determination](https://www.w3.org/TR/css-flexbox-1/#cross-sizing)
///
/// - [**Handle 'align-content: stretch'**](https://www.w3.org/TR/css-flexbox-1/#algo-line-stretch). If the flex container has a definite cross size, align-content is stretch,
///   and the sum of the flex lines' cross sizes is less than the flex container’s inner cross size,
///   increase the cross size of each flex line by equal amounts such that the sum of their cross sizes exactly equals the flex container’s inner cross size.
#[inline]
pub(super) fn handle_align_content_stretch(
    flex_lines: &mut [FlexLine],
    node_size: Size<Option<f32>>,
    constants: &AlgoConstants,
) {
    if constants.align_content == AlignContent::STRETCH {
        let cross_axis_padding_border = constants.content_box_inset.cross_axis_sum(constants.dir);
        let cross_min_size = constants.min_size.cross(constants.dir);
        let cross_max_size = constants.max_size.cross(constants.dir);
        let container_min_inner_cross = node_size
            .cross(constants.dir)
            .or(cross_min_size)
            .maybe_clamp(cross_min_size, cross_max_size)
            .maybe_sub(cross_axis_padding_border)
            .maybe_max(0.0)
            .unwrap_or(0.0);

        let total_cross_axis_gap = sum_axis_gaps(constants.gap.cross(constants.dir), flex_lines.len());
        let lines_total_cross: f32 = flex_lines.iter().map(|line| line.cross_size).sum::<f32>() + total_cross_axis_gap;

        if lines_total_cross < container_min_inner_cross {
            let remaining = container_min_inner_cross - lines_total_cross;
            let addition = remaining / flex_lines.len() as f32;
            flex_lines.iter_mut().for_each(|line| line.cross_size += addition);
        }
    }
}

/// Determine the used cross size of each flex item.
///
/// # [9.4. Cross Size Determination](https://www.w3.org/TR/css-flexbox-1/#cross-sizing)
///
/// - [**Determine the used cross size of each flex item**](https://www.w3.org/TR/css-flexbox-1/#algo-stretch). If a flex item has align-self: stretch, its computed cross size property is auto,
///   and neither of its cross-axis margins are auto, the used outer cross size is the used cross size of its flex line, clamped according to the item’s used min and max cross sizes.
///   Otherwise, the used cross size is the item’s hypothetical cross size.
///
///   If the flex item has align-self: stretch, redo layout for its contents, treating this used size as its definite cross size so that percentage-sized children can be resolved.
///
///   **Note that this step does not affect the main size of the flex item, even if it has an intrinsic aspect ratio**.
#[inline]
pub(super) fn determine_used_cross_size(
    tree: &mut impl LayoutFlexboxContainer,
    flex_lines: &mut [FlexLine],
    constants: &AlgoConstants,
) {
    for line in flex_lines {
        let line_cross_size = line.cross_size;

        for child in line.items.iter_mut() {
            let child_style = tree.get_flexbox_child_style(child.node);
            // A cross size of `stretch` stretches to the flex line like align-self: stretch
            // (but regardless of the alignment style)
            let cross_is_stretch = child.size_style.cross(constants.dir).is_stretch();
            child.target_size.set_cross(
                constants.dir,
                if !child.margin_is_auto.cross_start(constants.dir)
                    && !child.margin_is_auto.cross_end(constants.dir)
                    && (cross_is_stretch
                        || (child.align_self == AlignSelf::STRETCH
                            && child_style.size().cross(constants.dir).is_auto()))
                {
                    // For some reason this particular usage of max_width is an exception to the rule that max_width's transfer
                    // using the aspect_ratio (if set). Both Chrome and Firefox agree on this. And reading the spec, it seems like
                    // a reasonable interpretation. Although it seems to me that the spec *should* apply aspect_ratio here.
                    let padding = child_style
                        .padding()
                        .resolve_or_zero(constants.node_inner_size, |val, basis| tree.calc(val, basis));
                    let border = child_style
                        .border()
                        .resolve_or_zero(constants.node_inner_size, |val, basis| tree.calc(val, basis));
                    let pb_sum = (padding + border).sum_axes();
                    let box_sizing_adjustment =
                        if child_style.box_sizing() == BoxSizing::ContentBox { pb_sum } else { Size::ZERO };

                    let max_style = child_style.max_size();
                    let mut max_size_ignoring_aspect_ratio = max_style
                        .maybe_resolve(constants.node_inner_size, |val, basis| tree.calc(val, basis))
                        .maybe_add(box_sizing_adjustment);
                    // RINCH (rinch #1275): a sizing keyword was resolved into the item's max size
                    // by [`resolve_cross_min_max_keywords`] (or, in a column, in `base_size`).
                    if max_style.cross(constants.dir).is_sizing_keyword() {
                        max_size_ignoring_aspect_ratio.set_cross(constants.dir, child.max_size.cross(constants.dir));
                    }

                    let stretched = line_cross_size - child.margin.cross_axis_sum(constants.dir);
                    let clamped = stretched.maybe_clamp(
                        child.min_size.cross(constants.dir),
                        max_size_ignoring_aspect_ratio.cross(constants.dir),
                    );
                    // RINCH: a stretch is imposed from outside ([`LayoutInput::known_height_is_outer`],
                    // rinch #2596). A table takes it whole: its own min and max hold its table box,
                    // what is left of the stretch after its captions (Chrome 156).
                    child.cross_is_outer = true;
                    if constants.is_row && child.resolves_own_height {
                        drop(child_style);
                        // It is as tall as it lays itself out in that stretch, which its alignment
                        // (not a stretch, under `height: stretch`) places: a `max-height: 200px`
                        // one in a 300px line under `align-items: center` starts 50 down in Chrome
                        // 159 (rinch #3857).
                        if child.align_self == AlignSelf::STRETCH {
                            stretched
                        } else {
                            measure_stretched_table(tree, constants, child, stretched)
                        }
                    } else {
                        clamped
                    }
                } else {
                    child.hypothetical_inner_size.cross(constants.dir)
                },
            );

            if child.min_max_keywords && constants.is_row && constants.node_inner_size.height.is_none() {
                floor_by_stretched_line(tree, child, line_cross_size);
            }

            child.outer_target_size.set_cross(
                constants.dir,
                child.target_size.cross(constants.dir) + child.margin.cross_axis_sum(constants.dir),
            );
        }
    }
}

/// RINCH (rinch #3970): in a row with no height of its own a `min-height: stretch` has nothing to
/// resolve against until its line has a height. It is then the line's, less the item's margins,
/// whatever the item's `height`, `max-height` and alignment (Chrome 159). The line does not grow for it.
#[inline(never)]
fn floor_by_stretched_line(tree: &impl LayoutFlexboxContainer, child: &mut FlexItem, line_cross_size: f32) {
    if !tree.get_flexbox_child_style(child.node).min_size().height.is_stretch() {
        return;
    }
    let stretched = line_cross_size - child.margin.vertical_axis_sum();
    if child.target_size.height < stretched {
        child.target_size.height = stretched;
        // A table takes it as its wrapper's height, captions included
        child.cross_is_outer = true;
    }
}

/// RINCH (rinch #3857): the height a table in a row, `child`, lays itself out at when stretched to
/// `height`: its min and max heights hold its table box, and it grows to its rows
#[inline(never)]
fn measure_stretched_table(
    tree: &mut impl LayoutFlexboxContainer,
    constants: &AlgoConstants,
    child: &FlexItem,
    height: f32,
) -> f32 {
    let known_dimensions = Size { width: child.target_size.width, height };
    let layout_input = LayoutInput {
        run_mode: RunMode::ComputeSize,
        sizing_mode: SizingMode::ContentSize,
        axis: RequestedAxis::Vertical,
        known_dimensions: known_dimensions.map(Some),
        known_dimensions_are_definite: item_known_dimension_definiteness(constants, child),
        parent_size: constants.parent_size_of(child),
        available_space: known_dimensions.map(AvailableSpace::Definite),
        vertical_margins_are_collapsible: Line::FALSE,
        known_height_is_outer: true,
        parent_applies_height_styles: false,
        block_stretch_ignores_margins: Line::FALSE,
    };
    tree.compute_child_layout(child.node, layout_input).size.height
}
