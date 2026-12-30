//! The setup steps of the flex layout algorithm (css-flexbox-1 §9.1 and §9.2): the constants
//! reused through the algorithm, the flex items generated from the container's children, the
//! available space for them, and the cross size an item is measured in.
//!
//! RINCH (rinch #3595): split out of `flexbox.rs`, unchanged.
use super::{AlgoConstants, FlexItem};
use crate::compute::common::sizing_keyword::{has_min_max_keyword, with_own_stretch};
use crate::geometry::{Rect, Size};
use crate::style::{AlignContent, AlignItems, AvailableSpace, LengthPercentageAuto, Overflow, Position};
use crate::style::{CoreStyle, FlexboxContainerStyle, FlexboxItemStyle};
use crate::tree::{LayoutFlexboxContainer, LayoutInput, LayoutPartialTreeExt, NodeId};
use crate::util::sys::Vec;
use crate::util::MaybeMath;
use crate::util::{MaybeResolve, ResolveOrZero};
use crate::{BoxGenerationMode, BoxSizing, Direction};

/// Compute constants that can be reused during the flexbox algorithm.
#[inline(never)]
pub(super) fn compute_constants(
    tree: &impl LayoutFlexboxContainer,
    node: NodeId,
    inputs: &LayoutInput,
) -> AlgoConstants {
    let LayoutInput { known_dimensions, known_dimensions_are_definite, parent_size, available_space, .. } = *inputs;
    let style = tree.get_flexbox_container_style(node);
    let dir = style.flex_direction();
    let is_row = dir.is_row();
    let is_column = dir.is_column();
    let flex_wrap = style.flex_wrap();
    let is_wrap = flex_wrap.is_multi_line();
    let is_wrap_reverse = flex_wrap.is_reverse();
    #[cfg(feature = "flexbox_balance")]
    let is_balance = flex_wrap.is_balance();
    #[cfg(feature = "flexbox_balance")]
    let line_count = if is_wrap { Some(style.flex_line_count().max(1)) } else { None };

    let aspect_ratio = style.aspect_ratio();
    let margin = style.margin().resolve_or_zero(parent_size.width, |val, basis| tree.calc(val, basis));
    let padding = style.padding().resolve_or_zero(parent_size.width, |val, basis| tree.calc(val, basis));
    let border = style.border().resolve_or_zero(parent_size.width, |val, basis| tree.calc(val, basis));
    let padding_border_sum = padding.sum_axes() + border.sum_axes();
    let box_sizing_adjustment =
        if style.box_sizing() == BoxSizing::ContentBox { padding_border_sum } else { Size::ZERO };

    let align_items = style.align_items().unwrap_or(AlignItems::STRETCH);
    let align_content = style.align_content().unwrap_or(AlignContent::STRETCH);
    let justify_content = style.justify_content();
    let layout_direction = style.direction();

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
    let mut content_box_inset = padding + border;
    content_box_inset.bottom += scrollbar_gutter.y;

    match layout_direction {
        Direction::Ltr => content_box_inset.right += scrollbar_gutter.x,
        Direction::Rtl => content_box_inset.left += scrollbar_gutter.x,
    };

    let node_outer_size = known_dimensions;
    let node_inner_size = node_outer_size.maybe_sub(content_box_inset.sum_axes());
    let known_main_size_is_definite = known_dimensions_are_definite.main(dir);
    let has_definite_main_size = known_main_size_is_definite && known_dimensions.main(dir).is_some();
    let has_definite_cross_size = known_dimensions_are_definite.cross(dir) && known_dimensions.cross(dir).is_some();
    let cross_axis_available_space_is_definite =
        has_definite_cross_size || matches!(available_space.cross(dir), AvailableSpace::Definite(_));
    let gap = style.gap().resolve_or_zero(node_inner_size.or(Size::zero()), |val, basis| tree.calc(val, basis));

    let style_size = style.size().maybe_resolve(parent_size, |val, basis| tree.calc(val, basis));
    let min_size = style
        .min_size()
        .maybe_resolve(parent_size, |val, basis| tree.calc(val, basis))
        .maybe_transfer_aspect_ratio(style_size, aspect_ratio)
        .maybe_add(box_sizing_adjustment);
    let max_size = style
        .max_size()
        .maybe_resolve(parent_size, |val, basis| tree.calc(val, basis))
        .maybe_transfer_aspect_ratio(style_size, aspect_ratio)
        .maybe_add(box_sizing_adjustment);
    // RINCH (rinch #3944): a `stretch` min or max size fills the containing block here too, where
    // it holds a size that comes from the items (an `auto` height), as a block or a grid
    // container's does. Not in an axis whose size is known: `resolve_container_sizing` or the
    // parent applied them to it, and the parent knows whether its own size is definite (a column's
    // height from its `min-height` is not, and its items' `min-height: stretch` is then nothing).
    // There a max size less than the `stretch` min one is dropped, or it would win over it below.
    let (filled_min, filled_max) =
        with_own_stretch((min_size, max_size), &style, inputs, &|val, basis| tree.calc(val, basis));
    let limits = |known: Option<f32>, own: [Option<f32>; 2], filled: [Option<f32>; 2]| match known {
        Some(_) => (own[0], own[1].filter(|max| filled[0].map_or(true, |min| min <= *max))),
        None => (filled[0], filled[1]),
    };
    let widths = limits(known_dimensions.width, [min_size.width, max_size.width], [filled_min.width, filled_max.width]);
    let heights =
        limits(known_dimensions.height, [min_size.height, max_size.height], [filled_min.height, filled_max.height]);
    let (min_size, max_size) =
        (Size { width: widths.0, height: heights.0 }, Size { width: widths.1, height: heights.1 });

    let container_size = Size::zero();
    let inner_container_size = Size::zero();

    AlgoConstants {
        dir,
        layout_direction,
        is_row,
        is_column,
        is_wrap,
        is_wrap_reverse,
        #[cfg(feature = "flexbox_balance")]
        is_balance,
        #[cfg(feature = "flexbox_balance")]
        line_count,
        min_size,
        max_size,
        margin,
        border,
        gap,
        content_box_inset,
        scrollbar_gutter,
        #[cfg(feature = "content_size")]
        is_scroll_container,
        align_items,
        align_content,
        justify_content,
        node_outer_size,
        node_inner_size,
        known_main_size_is_definite,
        has_definite_main_size,
        has_definite_cross_size,
        cross_axis_available_space_is_definite,
        container_size,
        inner_container_size,
    }
}

/// Generate anonymous flex items.
///
/// # [9.1. Initial Setup](https://www.w3.org/TR/css-flexbox-1/#box-manip)
///
/// - [**Generate anonymous flex items**](https://www.w3.org/TR/css-flexbox-1/#algo-anon-box) as described in [§4 Flex Items](https://www.w3.org/TR/css-flexbox-1/#flex-items).
#[inline(never)]
pub(super) fn generate_anonymous_flex_items(
    tree: &impl LayoutFlexboxContainer,
    node: NodeId,
    constants: &AlgoConstants,
) -> Vec<FlexItem> {
    // Percentage sizes of items resolve against the container's inner size, but only if that size
    // is definite. A known main size which is derived from the container's own content is treated
    // as indefinite here.
    let mut percent_resolution_size = if constants.known_main_size_is_definite {
        constants.node_inner_size
    } else {
        constants.node_inner_size.with_main(constants.dir, None)
    };
    // RINCH (rinch #3998): so is a row's known height: an `auto` height, absolutely positioned row
    // is laid out at the height it measured, against which its items' percentages stay `auto`.
    if constants.is_row && !constants.has_definite_cross_size {
        percent_resolution_size.height = None;
    }

    tree.child_ids(node)
        .enumerate()
        .map(|(index, child)| (index, child, tree.get_flexbox_child_style(child)))
        .filter(|(_, _, style)| style.position() != Position::Absolute)
        .filter(|(_, _, style)| style.box_generation_mode() != BoxGenerationMode::None)
        .map(|(index, child, child_style)| {
            let aspect_ratio = child_style.aspect_ratio();
            let padding = child_style
                .padding()
                .resolve_or_zero(constants.node_inner_size.width, |val, basis| tree.calc(val, basis));
            let border = child_style
                .border()
                .resolve_or_zero(constants.node_inner_size.width, |val, basis| tree.calc(val, basis));
            let pb_sum = (padding + border).sum_axes();
            let box_sizing_adjustment =
                if child_style.box_sizing() == BoxSizing::ContentBox { pb_sum } else { Size::ZERO };
            let preferred_size =
                child_style.size().maybe_resolve(percent_resolution_size, |val, basis| tree.calc(val, basis));
            let mut size = preferred_size.maybe_apply_aspect_ratio(aspect_ratio).maybe_add(box_sizing_adjustment);
            // RINCH (rinch #3944): under `flex-basis: content` the preferred main size is not the
            // item's main size (css-flexbox-1 §7.2.3), so an `auto` cross size is not that size
            // through the aspect ratio: it follows the used main size, as for any other basis.
            let basis_is_content = child_style.flex_basis().is_content();
            if basis_is_content && preferred_size.cross(constants.dir).is_none() {
                size.set_cross(constants.dir, None);
            }
            FlexItem {
                node: child,
                order: index as u32,
                size,
                preferred_size,
                basis_is_content,
                size_style: child_style.size(),
                is_replaced: child_style.is_compressible_replaced(),
                is_compressible: child_style.is_compressible_replaced() && {
                    let percent = |raw: crate::CompactLength| raw.tag() == crate::CompactLength::PERCENT_TAG;
                    percent(child_style.size().width.into_raw()) || percent(child_style.max_size().width.into_raw())
                },
                min_max_keywords: has_min_max_keyword(child_style.min_size(), child_style.max_size()),
                min_size: child_style
                    .min_size()
                    .maybe_resolve(percent_resolution_size, |val, basis| tree.calc(val, basis))
                    .maybe_add(box_sizing_adjustment),
                max_size: child_style
                    .max_size()
                    .maybe_resolve(percent_resolution_size, |val, basis| tree.calc(val, basis))
                    .maybe_add(box_sizing_adjustment),
                aspect_ratio,
                box_sizing_adjustment,
                ratio_height_is_content_floor: child_style.ratio_height_is_content_floor(),
                resolves_own_width: child_style.resolves_own_width(),
                cross_is_outer: false,
                resolves_own_height: child_style.resolves_own_height(),

                inset: child_style
                    .inset()
                    .zip_size(constants.node_inner_size, |p, s| p.maybe_resolve(s, |val, basis| tree.calc(val, basis))),
                margin: child_style
                    .margin()
                    .resolve_or_zero(constants.node_inner_size.width, |val, basis| tree.calc(val, basis)),
                margin_is_auto: child_style.margin().map(LengthPercentageAuto::is_auto),
                padding: child_style
                    .padding()
                    .resolve_or_zero(constants.node_inner_size.width, |val, basis| tree.calc(val, basis)),
                border: child_style
                    .border()
                    .resolve_or_zero(constants.node_inner_size.width, |val, basis| tree.calc(val, basis)),
                align_self: child_style.align_self().unwrap_or(constants.align_items).resolve_self_relative(
                    child_style.direction(),
                    constants.layout_direction,
                    constants.is_column,
                ),
                overflow: child_style.overflow(),
                contain: child_style.contain(),
                scrollbar_width: child_style.scrollbar_width(),
                flex_grow: child_style.flex_grow(),
                flex_shrink: child_style.flex_shrink(),
                flex_basis_is_definite: false,
                flex_basis: 0.0,
                inner_flex_basis: 0.0,
                violation: 0.0,
                frozen: false,

                resolved_minimum_main_size: 0.0,
                hypothetical_inner_size: Size::zero(),
                hypothetical_outer_size: Size::zero(),
                target_size: Size::zero(),
                outer_target_size: Size::zero(),
                content_flex_fraction: 0.0,

                baseline: 0.0,

                offset_main: 0.0,
                offset_cross: 0.0,
            }
        })
        .collect()
}

/// Determine the available main and cross space for the flex items.
///
/// # [9.2. Line Length Determination](https://www.w3.org/TR/css-flexbox-1/#line-sizing)
///
/// - [**Determine the available main and cross space for the flex items**](https://www.w3.org/TR/css-flexbox-1/#algo-available).
///
/// For each dimension, if that dimension of the flex container’s content box is a definite size, use that;
/// if that dimension of the flex container is being sized under a min or max-content constraint, the available space in that dimension is that constraint;
/// otherwise, subtract the flex container’s margin, border, and padding from the space available to the flex container in that dimension and use that value.
/// **This might result in an infinite value**.
#[inline]
#[must_use]
pub(super) fn determine_available_space(
    known_dimensions: Size<Option<f32>>,
    outer_available_space: Size<AvailableSpace>,
    constants: &AlgoConstants,
) -> Size<AvailableSpace> {
    // Note: min/max/preferred size styles have already been applied to known_dimensions in the `compute` function above
    let width = match known_dimensions.width {
        Some(node_width) => AvailableSpace::Definite(node_width - constants.content_box_inset.horizontal_axis_sum()),
        // RINCH: the parent has taken the container's horizontal margins out of the width it
        // hands it (rinch #2361), as it does for a block container or a leaf.
        None => outer_available_space.width.maybe_sub(constants.content_box_inset.horizontal_axis_sum()),
    };

    let height = match known_dimensions.height {
        Some(node_height) => AvailableSpace::Definite(node_height - constants.content_box_inset.vertical_axis_sum()),
        None => outer_available_space
            .height
            .maybe_sub(constants.margin.vertical_axis_sum())
            .maybe_sub(constants.content_box_inset.vertical_axis_sum()),
    };

    Size { width, height }
}

/// RINCH: `cross` less the item's cross-axis `margin` when the cross axis is horizontal (a
/// column): the width an item is measured in is the room for its border box, as a block container
/// hands its children (rinch #2361). A row's cross axis is vertical, whose margins the item still
/// takes out itself.
pub(super) fn horizontal_cross_less_margins(
    constants: &AlgoConstants,
    cross: AvailableSpace,
    margin: Rect<f32>,
) -> AvailableSpace {
    if constants.is_row {
        cross
    } else {
        cross.maybe_sub(margin.horizontal_axis_sum())
    }
}
