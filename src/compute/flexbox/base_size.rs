//! Step 3 of the flex layout algorithm: the flex base size and hypothetical main size of each
//! item (css-flexbox-1 §9.2).
//!
//! RINCH (#3177): [`determine_flex_base_size`] is on the recursion path of every nested flex
//! container, since it measures each item, and so its frame is paid once per nesting level. It is
//! a thin spine that keeps only what is live across those measures; the rest of each item's work
//! is in the helpers below, which return before the item is measured. In a debug build every local
//! of a function has its own stack slot, so this is what keeps a deep tree within a thread's stack.
//!
//! The helpers that run once per item are `#[inline]` (rinch #3566): see `compute`'s "stack per
//! level" note.
use super::{horizontal_cross_less_margins, AlgoConstants, FlexItem};
use crate::geometry::{Line, Size};
use crate::style::{AlignSelf, AvailableSpace, CoreStyle, FlexDirection, FlexboxItemStyle, Overflow};
use crate::style_helpers::{TaffyMaxContent, TaffyMinContent};
use crate::tree::{LayoutFlexboxContainer, LayoutInput, LayoutPartialTreeExt, RunMode, SizingMode};
use crate::util::debug::debug_log;
use crate::util::MaybeMath;
use crate::util::{MaybeResolve, ResolveOrZero};
use crate::{AbsoluteAxis, BoxSizing};

use super::super::common::sizing_keyword::{resolve_min_max_keyword, resolve_sizing_keyword, SizingKeywordResolution};

/// What an item is measured with to find its flex base size and its automatic minimum size,
/// worked out by [`item_measure_inputs`] before it is measured.
struct ItemMeasureInputs {
    /// The size the item's percentages resolve against
    parent_size: Size<Option<f32>>,
    /// The cross-axis available space the item is measured in (its horizontal margins taken out
    /// in a column)
    measure_cross: AvailableSpace,
    /// The item's known dimensions: its cross size, if it has one or is stretched
    known_dimensions: Size<Option<f32>>,
    /// Whether that cross size is definite
    cross_size_is_definite: bool,
    /// The item's min size, with sizes transferred through its aspect ratio
    transferred_min_size: Size<Option<f32>>,
    /// The item's max size, with sizes transferred through its aspect ratio
    transferred_max_size: Size<Option<f32>>,
}

/// An item's flex base size, if found without measuring the item, or else the available space to
/// measure it in
enum FlexBasis {
    /// The flex base size
    Resolved(f32),
    /// The available space the item is measured in to find its flex base size
    Measure(Size<AvailableSpace>),
}

/// Determine the flex base size and hypothetical main size of each item.
///
/// # [9.2. Line Length Determination](https://www.w3.org/TR/css-flexbox-1/#line-sizing)
///
/// - [**Determine the flex base size and hypothetical main size of each item:**](https://www.w3.org/TR/css-flexbox-1/#algo-main-item)
///
///     - A. If the item has a definite used flex basis, that’s the flex base size.
///
///     - B. If the flex item has ...
///
///         - an intrinsic aspect ratio,
///         - a used flex basis of content, and
///         - a definite cross size,
///
///       then the flex base size is calculated from its inner cross size and the flex item’s intrinsic aspect ratio.
///
///     - C. If the used flex basis is content or depends on its available space, and the flex container is being sized under a min-content
///       or max-content constraint (e.g. when performing automatic table layout \[CSS21\]), size the item under that constraint.
///       The flex base size is the item’s resulting main size.
///
///     - E. Otherwise, size the item into the available space using its used flex basis in place of its main size, treating a value of content as max-content.
///       If a cross size is needed to determine the main size (e.g. when the flex item’s main size is in its block axis) and the flex item’s cross size is auto and not definite,
///       in this calculation use fit-content as the flex item’s cross size. The flex base size is the item’s resulting main size.
///
///   When determining the flex base size, the item’s min and max main sizes are ignored (no clamping occurs).
///   Furthermore, the sizing calculations that floor the content box size at zero when applying box-sizing are also ignored.
///   (For example, an item with a specified size of zero, positive padding, and box-sizing: border-box will have an outer flex base size of zero—and hence a negative inner flex base size.)
///
/// RINCH (rinch #3623): `#[inline(never)]`: it lays children out and has one caller, the spine,
/// which would carry its frame on every level if it were inlined (`compute`'s "stack per level").
#[inline(never)]
pub(super) fn determine_flex_base_size(
    tree: &mut impl LayoutFlexboxContainer,
    constants: &AlgoConstants,
    available_space: Size<AvailableSpace>,
    flex_items: &mut [FlexItem],
) {
    let dir = constants.dir;

    for child in flex_items.iter_mut() {
        if child.min_max_keywords {
            resolve_min_max_keywords(tree, constants, available_space, child, AbsoluteAxis::Horizontal, None);
        }
        let mut inputs = item_measure_inputs(tree, constants, available_space, child);
        if child.min_max_keywords && !dir.is_row() {
            resolve_min_max_keywords(tree, constants, available_space, child, AbsoluteAxis::Vertical, Some(&inputs));
            // The main sizes transferred through the item's aspect ratio are of the resolved ones
            inputs = item_measure_inputs(tree, constants, available_space, child);
        }

        child.flex_basis = match flex_basis(tree, constants, available_space, child, &inputs) {
            // RINCH: a table's `height` or flex basis is its table box's, and its flex base size its
            // wrapper's, its captions included (Chrome 159, rinch #3869)
            FlexBasis::Resolved(flex_basis) if is_column_table(dir, child) => {
                flex_basis + captions_height(tree, child, &inputs, flex_basis, dir)
            }
            FlexBasis::Resolved(flex_basis) => flex_basis,
            FlexBasis::Measure(child_available_space) => {
                debug_log!("COMPUTE CHILD BASE SIZE:");
                let content =
                    measure_main_size(tree, child, inputs.known_dimensions, &inputs, child_available_space, dir);
                child.hold_content_through_ratio(dir, content)
            }
        };

        let has_style_minimum = floor_flex_basis_and_style_minimum(constants, child);
        if is_column_table(dir, child) {
            // RINCH: a table is never shorter than its rows and captions, whatever its `height`, flex
            // basis, min or max height (CSS 2.2 §17.5.3): they are a floor under its main size, as
            // its columns are under its width below (Chrome 159, rinch #3869)
            let content = table_content_height(tree, child, &inputs, dir);
            let style_minimum = if has_style_minimum { child.resolved_minimum_main_size } else { 0.0 };
            child.resolved_minimum_main_size = style_minimum.max(content);
        } else if !has_style_minimum {
            // Note that it is important that the `parent_size` parameter in the main axis is not set for this
            // function call as it used for resolving percentages, and percentage size in an axis should not contribute
            // to a min-content contribution in that same axis. However the `parent_size` and `available_space` *should*
            // be set to their usual values in the cross axis so that wrapping content can wrap correctly.
            //
            // See https://drafts.csswg.org/css-sizing-3/#min-percentage-contribution
            let child_available_space = Size::MIN_CONTENT.with_cross(dir, inputs.measure_cross);

            // RINCH (rinch #3944): the content size suggestion (css-flexbox-1 §4.5) of a box with an
            // aspect ratio is its content's width, and not the one a height gives it through the
            // ratio: Chrome 159 makes an `aspect-ratio: 2` item of 330px content in a 40px row 330
            // wide, or its `width: 100px`. A replaced item has no other content than its picture. A
            // `width` that is a content keyword is itself the one through the ratio, 80, and so is
            // the specified size that the minimum does not exceed.
            let mut known_dimensions = inputs.known_dimensions;
            let is_width_through_ratio = child.is_replaced || child.size_style.width.is_sizing_keyword();
            if dir.is_row() && child.aspect_ratio.is_some() && !is_width_through_ratio {
                known_dimensions.height = None;
            }

            debug_log!("COMPUTE CHILD MIN SIZE:");
            let min_content_main_size =
                measure_main_size(tree, child, known_dimensions, &inputs, child_available_space, dir);
            child.resolved_minimum_main_size = automatic_minimum_main_size(dir, child, &inputs, min_content_main_size);
        }

        // RINCH: a table's columns' minimum is a floor under its width that no `width`,
        // `flex-basis` or `min-width` lowers (CSS 2.1 §17.5.2.2): Chrome 156 lays a `width: 100px`
        // table of a 300px column out 300 wide in a row, also with `min-width: 0` (rinch #2328).
        // Its border box: a table measured in `ContentSize` mode is its columns, spacing,
        // padding and border.
        if child.resolves_own_width && dir.is_row() {
            let columns_minimum = measure_main_size(
                tree,
                child,
                inputs.known_dimensions.with_main(dir, None),
                &inputs,
                Size::MIN_CONTENT.with_cross(dir, inputs.measure_cross),
                dir,
            );
            child.resolved_minimum_main_size = child.resolved_minimum_main_size.max(columns_minimum);
        }

        hypothetical_main_size(constants, child, &inputs);
    }
}

/// RINCH (rinch #1275): resolve the item's `min-*`/`max-*` sizing keywords in `axis` into its
/// `min_size` and `max_size`, before its flex base size is found, so that the flexible lengths
/// are clamped by them (css-flexbox-1 §9.7) and a min main size keyword stands in for the
/// automatic minimum size (§4.5). Its width first (a row's main size, a column's cross size),
/// which no other size changes; then a column's height, at the cross size `inputs` measure it
/// with. A row's height is resolved once its main size is known (`cross_size`).
///
/// `stretch` is the container's inner size less the item's margins, where that is definite.
#[inline(never)]
fn resolve_min_max_keywords(
    tree: &mut impl LayoutFlexboxContainer,
    constants: &AlgoConstants,
    available_space: Size<AvailableSpace>,
    child: &mut FlexItem,
    axis: AbsoluteAxis,
    inputs: Option<&ItemMeasureInputs>,
) {
    let style = tree.get_flexbox_child_style(child.node);
    let (min_style, max_style) = (style.min_size().get_abs(axis), style.max_size().get_abs(axis));
    drop(style);
    if !min_style.is_sizing_keyword() && !max_style.is_sizing_keyword() {
        return;
    }
    let margin_sum = match axis {
        AbsoluteAxis::Horizontal => child.margin.horizontal_axis_sum(),
        AbsoluteAxis::Vertical => child.margin.vertical_axis_sum(),
    };
    let stretch = constants.node_inner_size.get_abs(axis).maybe_sub(margin_sum);
    let (known_dimensions, parent_size, available_space) = match inputs {
        Some(inputs) => (
            inputs.known_dimensions,
            inputs.parent_size,
            Size { width: inputs.measure_cross, height: available_space.height },
        ),
        None => (Size::NONE, constants.node_inner_size, available_space),
    };
    let resolve = |tree: &mut _, style| {
        resolve_min_max_keyword(tree, child.node, style, axis, known_dimensions, parent_size, available_space, stretch)
    };
    let (min, max) = (resolve(tree, min_style), resolve(tree, max_style));
    if min_style.is_sizing_keyword() {
        child.min_size.set_abs(axis, min);
    }
    if max_style.is_sizing_keyword() {
        child.max_size.set_abs(axis, max);
    }
}

/// The item's main size, measured in `available_space` with `known_dimensions` (its flex base
/// size, its min-content size or its columns' minimum)
fn measure_main_size(
    tree: &mut impl LayoutFlexboxContainer,
    child: &FlexItem,
    known_dimensions: Size<Option<f32>>,
    inputs: &ItemMeasureInputs,
    available_space: Size<AvailableSpace>,
    dir: FlexDirection,
) -> f32 {
    let layout_input = LayoutInput {
        run_mode: RunMode::ComputeSize,
        sizing_mode: SizingMode::ContentSize,
        axis: dir.main_axis().into(),
        known_dimensions,
        known_dimensions_are_definite: Size { width: true, height: true },
        parent_size: inputs.parent_size,
        available_space,
        vertical_margins_are_collapsible: Line::FALSE,
        known_height_is_outer: false,
        parent_applies_height_styles: is_column_table(dir, child),
        block_stretch_ignores_margins: Line::FALSE,
    };
    tree.compute_child_layout(child.node, layout_input).size.main(dir)
}

/// RINCH (rinch #3869): the least height of the wrapper of `child`, a table in a column: its rows,
/// spacing, padding, border and captions
fn table_content_height(
    tree: &mut impl LayoutFlexboxContainer,
    child: &FlexItem,
    inputs: &ItemMeasureInputs,
    dir: FlexDirection,
) -> f32 {
    let available_space = Size::MIN_CONTENT.with_cross(dir, inputs.measure_cross);
    measure_main_size(tree, child, inputs.known_dimensions, inputs, available_space, dir)
}

/// RINCH (rinch #3869): what the captions of `child`, a table in a column, add to its table box.
///
/// It is what the table measures past a table box no shorter than its rows. One shorter grows to
/// them, which is no part of its flex base size: a `flex: 1 1 0` table beside a `flex: 1` box shares
/// a 300px column evenly with it, 150 each, its row 30 tall or not (Chrome 159).
fn captions_height(
    tree: &mut impl LayoutFlexboxContainer,
    child: &FlexItem,
    inputs: &ItemMeasureInputs,
    table_box: f32,
    dir: FlexDirection,
) -> f32 {
    let table_box = table_box.max(table_content_height(tree, child, inputs, dir));
    let known_dimensions = inputs.known_dimensions.with_main(dir, Some(table_box));
    let available_space = Size::MIN_CONTENT.with_cross(dir, inputs.measure_cross);
    measure_main_size(tree, child, known_dimensions, inputs, available_space, dir) - table_box
}

/// RINCH (rinch #3869): whether `child` is a table in a column, where its main size is its wrapper's
/// height, its captions included: this container applies its min and max heights to that, as Chrome
/// 159 does, and the table is told not to apply them to its table box
/// ([`LayoutInput::parent_applies_height_styles`]).
#[inline(always)]
pub(super) fn is_column_table(dir: FlexDirection, child: &FlexItem) -> bool {
    !dir.is_row() && child.resolves_own_height
}

/// RINCH (rinch #3944): the cross size a stretched item with no cross size of its own is measured
/// at, before its line has one. In a column that is the width it has room for. In a row it is the
/// container's height and never the room around the container, which an `auto` height does not
/// fill: an item with an aspect ratio took its width from that room, and so nothing in an absolute
/// row in a block that is empty but for it. An item sized by a content keyword is not stretched
/// (css-flexbox-1 §9.4 step 11 stretches an `auto` cross size).
#[inline]
pub(super) fn stretched_cross_size(
    constants: &AlgoConstants,
    cross_axis_available_space: AvailableSpace,
    child: &FlexItem,
) -> Option<f32> {
    cross_axis_available_space
        .into_option()
        .filter(|_| !constants.is_row || constants.node_inner_size.height.is_some())
        .filter(|_| content_cross_space(constants, cross_axis_available_space, child).is_none())
        .maybe_sub(child.margin.cross_axis_sum(constants.dir))
}

/// RINCH (rinch #3944): the space an item of a column whose `width` is a content keyword is measured
/// in, for it is as tall as at that width: a `width: max-content` grid of 430px content in a 400px
/// column has the rows it has at 430px. `cross_axis_available_space` is its room.
#[inline]
pub(super) fn content_cross_space(
    constants: &AlgoConstants,
    cross_axis_available_space: AvailableSpace,
    child: &FlexItem,
) -> Option<AvailableSpace> {
    if constants.is_row || !child.size_style.width.is_sizing_keyword() {
        return None;
    }
    let room = cross_axis_available_space.into_option();
    match resolve_sizing_keyword(child.size_style.width, room, constants.node_inner_size.width) {
        Some(SizingKeywordResolution::Measure(available)) => Some(available),
        _ => None,
    }
}

/// The size, available space and known dimensions `child` is measured with, and its sizes
/// transferred through its aspect ratio.
#[inline]
fn item_measure_inputs(
    tree: &impl LayoutFlexboxContainer,
    constants: &AlgoConstants,
    available_space: Size<AvailableSpace>,
    child: &FlexItem,
) -> ItemMeasureInputs {
    let dir = constants.dir;
    let child_style = tree.get_flexbox_child_style(child.node);

    // Parent size for child sizing
    let cross_axis_parent_size = constants.node_inner_size.cross(dir);
    // RINCH (#2700): a replaced item is measured with the container's main size too, when it
    // is definite. Its own percentages are of that size (its `max-width: 100%` and its
    // padding, which resolves against the container's width in either direction), and its
    // measure answers its natural size through them, with its ratio: in a 317px row, Chrome
    // 157 gives a `max-width: 100%; padding: 7%` picture a content box of 317 and does not
    // shrink it below that (its automatic minimum size, css-flexbox-1 §4.5, is its
    // min-content size clamped by its max main size). Left unset, the padding counted 0 and
    // the measure compressed the picture to nothing. Any other item keeps an unset main axis,
    // so that a percentage of it is not part of its intrinsic contributions, and so does a
    // replaced item none of whose sizes, padding or border is a percentage (or, with the `calc`
    // feature, a `calc()`, which `uses_percentage` counts): the main size is
    // in the measure cache's key, and a picture of length sizes would be measured again for
    // nothing whenever its row's width changed.
    let percent_of_parent = child_style.is_compressible_replaced() && constants.known_main_size_is_definite && {
        let percent = |v: crate::CompactLength| v.uses_percentage();
        let (padding, border) = (child_style.padding(), child_style.border());
        let (size, min, max) = (child_style.size(), child_style.min_size(), child_style.max_size());
        [padding.left, padding.right, padding.top, padding.bottom, border.left, border.right, border.top, border.bottom]
            .into_iter()
            .any(|v| percent(v.into_raw()))
            || [size.width, size.height].into_iter().any(|v| percent(v.into_raw()))
            || [min.width, min.height, max.width, max.height].into_iter().any(|v| percent(v.into_raw()))
    };
    drop(child_style);
    let child_parent_size = if percent_of_parent {
        Size::from_cross(dir, cross_axis_parent_size).with_main(dir, constants.node_inner_size.main(dir))
    } else {
        Size::from_cross(dir, cross_axis_parent_size)
    };

    // Available space for child sizing
    // Min/max sizes transferred through the aspect ratio are taken into account here
    // https://github.com/w3c/csswg-drafts/issues/10997
    let cross_axis_margin_sum = constants.margin.cross_axis_sum(dir);
    let (transferred_min_size, transferred_max_size) = child.limits_through_ratio();
    let child_min_cross = transferred_min_size.cross(dir).maybe_add(cross_axis_margin_sum);
    let child_max_cross = transferred_max_size.cross(dir).maybe_add(cross_axis_margin_sum);

    // RINCH (rinch #3944): a row of `auto` height does not fill the room around it, so its items are
    // not measured in that room either (nor stretched to it: `stretched_cross_size`)
    let container_cross_space = if dir.is_row() && constants.node_inner_size.height.is_none() {
        available_space.height.into_option().map_or(available_space.height, |_| AvailableSpace::MaxContent)
    } else {
        available_space.cross(dir)
    };

    // Clamp available space by min- and max- size
    let cross_axis_available_space: AvailableSpace = match container_cross_space {
        AvailableSpace::Definite(val) => AvailableSpace::Definite(
            constants
                .divided_cross_space(cross_axis_parent_size.unwrap_or(val))
                .maybe_clamp(child_min_cross, child_max_cross),
        ),
        AvailableSpace::MinContent => match child_min_cross {
            Some(min) => AvailableSpace::Definite(min),
            None => AvailableSpace::MinContent,
        },
        AvailableSpace::MaxContent => match child_max_cross {
            Some(max) => AvailableSpace::Definite(max),
            None => AvailableSpace::MaxContent,
        },
    };

    // RINCH: the width an item of a column is measured in is the room for its border box: its
    // horizontal margins come out of it here, not in the item (rinch #2361).
    let child_measure_cross = horizontal_cross_less_margins(constants, cross_axis_available_space, child.margin);
    let child_measure_cross = content_cross_space(constants, child_measure_cross, child).unwrap_or(child_measure_cross);

    // Known dimensions for child sizing
    let mut child_cross_size_is_definite = child.size.cross(dir).is_some();
    let child_known_dimensions = {
        let mut ckd = child.size.with_main(dir, None);
        // Clamp the definite cross size by the cross min/max sizes so that sizes
        // transferred through an intrinsic aspect ratio (e.g. for replaced elements)
        // are based on the used cross size.
        ckd.set_cross(
            dir,
            ckd.cross(dir).maybe_clamp(transferred_min_size.cross(dir), transferred_max_size.cross(dir)),
        );
        if child.align_self == AlignSelf::STRETCH
            && !child.margin_is_auto.cross_start(constants.dir)
            && !child.margin_is_auto.cross_end(constants.dir)
            && ckd.cross(dir).is_none()
        {
            ckd.set_cross(dir, stretched_cross_size(constants, cross_axis_available_space, child));
            // The cross size of a stretched item is definite if the container has a definite
            // cross size (https://www.w3.org/TR/css-flexbox-1/#definite-sizes)
            child_cross_size_is_definite =
                !constants.is_wrap && constants.has_definite_cross_size && cross_axis_parent_size.is_some();
        }
        ckd
    };

    ItemMeasureInputs {
        parent_size: child_parent_size,
        measure_cross: child_measure_cross,
        known_dimensions: child_known_dimensions,
        cross_size_is_definite: child_cross_size_is_definite,
        transferred_min_size,
        transferred_max_size,
    }
}

/// The flex base size of `child` when it is found without measuring it (setting
/// `flex_basis_is_definite` when it is definite), or else the available space to measure it in.
#[inline]
fn flex_basis(
    tree: &impl LayoutFlexboxContainer,
    constants: &AlgoConstants,
    available_space: Size<AvailableSpace>,
    child: &mut FlexItem,
    inputs: &ItemMeasureInputs,
) -> FlexBasis {
    let dir = constants.dir;
    let child_style = tree.get_flexbox_child_style(child.node);

    let container_width = constants.node_inner_size.main(dir);
    let box_sizing_adjustment = if child_style.box_sizing() == BoxSizing::ContentBox {
        let padding = child_style.padding().resolve_or_zero(container_width, |val, basis| tree.calc(val, basis));
        let border = child_style.border().resolve_or_zero(container_width, |val, basis| tree.calc(val, basis));
        (padding + border).sum_axes()
    } else {
        Size::ZERO
    }
    .main(dir);
    // Percentage flex basis values resolve against the container's inner main size, but only
    // if that size is definite. A known main size which is derived from the container's own
    // content is treated as indefinite here.
    let percent_resolution_main_size =
        if constants.known_main_size_is_definite { constants.node_inner_size.main(dir) } else { None };
    let flex_basis_style = child_style.flex_basis();
    let flex_basis = flex_basis_style
        .maybe_resolve(percent_resolution_main_size, |val, basis| tree.calc(val, basis))
        .maybe_add(box_sizing_adjustment);

    drop(child_style);

    // A. If the item has a definite used flex basis, that’s the flex base size.

    // B. If the flex item has an intrinsic aspect ratio,
    //    a used flex basis of content, and a definite cross size,
    //    then the flex base size is calculated from its inner
    //    cross size and the flex item’s intrinsic aspect ratio.

    // Note: `child.size` has already been resolved against aspect_ratio in generate_anonymous_flex_items
    // So B will just work here by using main_size without special handling for aspect_ratio
    let main_size = child.size.main(dir);
    let main_stretch_size = percent_resolution_main_size.maybe_sub(child.margin.main_axis_sum(dir));

    // A flex basis that is a sizing keyword (min-content, max-content, fit-content,
    // fit-content(...), stretch) is used in place of the main size property: `stretch`
    // resolves to an exact (definite) size while the other keywords determine the
    // available space constraint the item is measured under. A keyword that cannot be
    // resolved in the current context behaves as `content`.
    let keyword_main_available_space = if flex_basis_style.is_content() {
        // A flex basis of `content` indicates an automatic size based on the item's
        // content: the item is measured (ignoring its main size property) under the
        // default constraint below
        None
    } else if flex_basis_style.is_sizing_keyword() {
        match resolve_sizing_keyword(flex_basis_style, main_stretch_size, percent_resolution_main_size) {
            Some(SizingKeywordResolution::Exact(size)) => {
                child.flex_basis_is_definite = true;
                return FlexBasis::Resolved(size);
            }
            Some(SizingKeywordResolution::Measure(available)) => Some(available),
            None => None,
        }
    } else {
        if let Some(flex_basis) = flex_basis.or(main_size) {
            child.flex_basis_is_definite = true;
            return FlexBasis::Resolved(flex_basis);
        };

        // A main size that is a sizing keyword either resolves to an exact size or
        // determines the available space constraint the item is measured under
        match resolve_sizing_keyword(child.size_style.main(dir), main_stretch_size, percent_resolution_main_size) {
            Some(SizingKeywordResolution::Exact(size)) => {
                child.flex_basis_is_definite = true;
                return FlexBasis::Resolved(size);
            }
            Some(SizingKeywordResolution::Measure(available)) => Some(available),
            None => None,
        }
    };

    // C. If the used flex basis is content or depends on its available space,
    //    and the flex container is being sized under a min-content or max-content
    //    constraint (e.g. when performing automatic table layout [CSS21]),
    //    size the item under that constraint. The flex base size is the item’s
    //    resulting main size.

    // This is covered by the implementation of E below, which passes the available_space constraint
    // through to the child size computation. It may need a separate implementation if/when D is implemented.

    // D. Otherwise, if the used flex basis is content or depends on its
    //    available space, the available main size is infinite, and the flex item’s
    //    inline axis is parallel to the main axis, lay the item out using the rules
    //    for a box in an orthogonal flow [CSS3-WRITING-MODES]. The flex base size
    //    is the item’s max-content main size.

    // TODO if/when vertical writing modes are supported

    // If the item has an aspect ratio and a definite cross size then the flex base size
    // is calculated by transferring that cross size through the aspect ratio (case B
    // above), and is therefore definite.
    if inputs.cross_size_is_definite {
        let transferred = inputs.known_dimensions.cross(dir).and_then(|cross| child.main_through_ratio(dir, cross));
        if let Some(main) = transferred {
            child.flex_basis_is_definite = true;
            return FlexBasis::Resolved(main);
        }
    }

    // E. Otherwise, size the item into the available space using its used flex basis
    //    in place of its main size, treating a value of content as max-content.
    //    If a cross size is needed to determine the main size (e.g. when the
    //    flex item’s main size is in its block axis) and the flex item’s cross size
    //    is auto and not definite, in this calculation use fit-content as the
    //    flex item’s cross size. The flex base size is the item’s resulting main size.

    let child_available_space = Size::MAX_CONTENT
        .with_main(
            dir,
            keyword_main_available_space.unwrap_or(
                // Map AvailableSpace::Definite to AvailableSpace::MaxContent
                if available_space.main(dir) == AvailableSpace::MinContent {
                    AvailableSpace::MinContent
                } else {
                    AvailableSpace::MaxContent
                },
            ),
        )
        .with_cross(dir, inputs.measure_cross);

    FlexBasis::Measure(child_available_space)
}

/// Floors `child`'s flex base size by its padding and border and sets its inner flex base size;
/// then sets its resolved minimum main size from its min main size style, if it has one (or its
/// overflow makes its automatic minimum size 0), and says whether it did. If not, the minimum is
/// the item's automatic minimum size, which needs its min-content size measured.
#[inline]
fn floor_flex_basis_and_style_minimum(constants: &AlgoConstants, child: &mut FlexItem) -> bool {
    let dir = constants.dir;
    // Floor flex-basis by the padding_border_sum (floors inner_flex_basis at zero)
    // This seems to be in violation of the spec which explicitly states that the content box should not be floored at zero
    // (like it usually is) when calculating the flex-basis. But including this matches both Chrome and Firefox's behaviour.
    //
    // TODO: resolve spec violation
    // Spec: https://www.w3.org/TR/css-flexbox-1/#intrinsic-item-contributions
    // Spec: https://www.w3.org/TR/css-flexbox-1/#change-2016-max-contribution
    let padding_border_sum = child.padding.main_axis_sum(constants.dir) + child.border.main_axis_sum(constants.dir);
    child.flex_basis = child.flex_basis.max(padding_border_sum);

    // The hypothetical main size is the item’s flex base size clamped according to its
    // used min and max main sizes (and flooring the content box size at zero).

    child.inner_flex_basis =
        child.flex_basis - child.padding.main_axis_sum(constants.dir) - child.border.main_axis_sum(constants.dir);

    let style_min_main_size =
        child.min_size.or(child.overflow.map(Overflow::maybe_into_automatic_min_size).into()).main(dir);

    match style_min_main_size {
        Some(min_main_size) => {
            child.resolved_minimum_main_size = min_main_size;
            true
        }
        None => false,
    }
}

/// `child`'s automatic minimum main size (css-flexbox-1 §4.5) from its min-content main size,
/// as measured with `inputs`
#[inline]
fn automatic_minimum_main_size(
    dir: FlexDirection,
    child: &FlexItem,
    inputs: &ItemMeasureInputs,
    min_content_main_size: f32,
) -> f32 {
    let padding_border_axes_sums = (child.padding + child.border).sum_axes().map(Some);

    // RINCH (#1562): the min-content main size of a box with a ratio and a definite cross
    // size is at least that cross size through the ratio (css-sizing-4 §5.1): a
    // stretched `aspect-ratio: 2` item 300 tall has a min-content width of 600, so it
    // does not shrink below it (Chrome). A leaf measured in `ContentSize` mode does not
    // apply the ratio itself.
    let definite_cross = inputs.known_dimensions.cross(dir).filter(|_| inputs.cross_size_is_definite);
    let min_content_main_size =
        min_content_main_size.maybe_max(definite_cross.and_then(|cross| child.main_through_ratio(dir, cross)));
    // RINCH (rinch #3998): the content size suggestion is held by the min and max cross sizes
    // through the ratio, then by the item's own max main size
    let min_content_main_size = child.hold_content_through_ratio(dir, min_content_main_size);

    // 4.5. Automatic Minimum Size of Flex Items
    // https://www.w3.org/TR/css-flexbox-1/#min-size-auto
    let clamped_min_content_size =
        min_content_main_size.maybe_min(child.size.main(dir)).maybe_min(child.max_size.main(dir));
    clamped_min_content_size.maybe_max(padding_border_axes_sums.main(dir))
}

/// Sets `child`'s hypothetical inner and outer main sizes from its flex base size and its
/// resolved minimum main size, and whether its main size is imposed from outside it.
#[inline]
fn hypothetical_main_size(constants: &AlgoConstants, child: &mut FlexItem, inputs: &ItemMeasureInputs) {
    let padding_border_axes_sums = (child.padding + child.border).sum_axes().map(Some);

    // Sizes transferred through the aspect ratio clamp the hypothetical main size,
    // but do not participate in resolving flexible lengths or clamping the final size.
    // https://github.com/w3c/csswg-drafts/issues/10997
    let hypothetical_inner_min_main = child
        .resolved_minimum_main_size
        .maybe_max(inputs.transferred_min_size.main(constants.dir))
        .maybe_max(padding_border_axes_sums.main(constants.dir));
    let hypothetical_inner_size = child
        .flex_basis
        .maybe_clamp(Some(hypothetical_inner_min_main), inputs.transferred_max_size.main(constants.dir));
    let hypothetical_outer_size = hypothetical_inner_size + child.margin.main_axis_sum(constants.dir);

    child.hypothetical_inner_size.set_main(constants.dir, hypothetical_inner_size);
    child.hypothetical_outer_size.set_main(constants.dir, hypothetical_outer_size);
}
