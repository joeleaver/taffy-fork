//! Computes size using styles and measure functions

use crate::compute::common::sizing_keyword::with_own_stretch;
#[cfg(feature = "content_size")]
use crate::geometry::Rect;
use crate::geometry::Size;
use crate::style::{AvailableSpace, Dimension, Overflow, Position};
use crate::tree::{Baselines, CollapsibleMarginSet, RunMode};
use crate::tree::{LayoutInput, LayoutOutput, SizingMode};
use crate::util::debug::debug_log;
use crate::util::sys::f32_max;
use crate::util::MaybeMath;
use crate::util::{MaybeResolve, ResolveOrZero};
use crate::{BoxSizing, CoreStyle};
use core::unreachable;

/// Compute the size of a leaf node (node with no children)
pub fn compute_leaf_layout<MeasureFunction>(
    inputs: LayoutInput,
    style: &impl CoreStyle,
    resolve_calc_value: impl Fn(*const (), f32) -> f32,
    measure_function: MeasureFunction,
) -> LayoutOutput
where
    MeasureFunction: FnOnce(Size<Option<f32>>, Size<AvailableSpace>) -> Size<f32>,
{
    let LayoutInput { mut known_dimensions, parent_size, available_space, sizing_mode, run_mode, .. } = inputs;

    // Note: both horizontal and vertical percentage padding/borders are resolved against the container's inline size (i.e. width).
    // This is not a bug, but is how CSS is specified (see: https://developer.mozilla.org/en-US/docs/Web/CSS/padding#values)
    let margin = style.margin().resolve_or_zero(parent_size.width, &resolve_calc_value);
    let padding = style.padding().resolve_or_zero(parent_size.width, &resolve_calc_value);
    let border = style.border().resolve_or_zero(parent_size.width, &resolve_calc_value);
    let padding_border = padding + border;
    let pb_sum = padding_border.sum_axes();
    let box_sizing_adjustment = if style.box_sizing() == BoxSizing::ContentBox { pb_sum } else { Size::ZERO };

    // RINCH (rinch #3857): an empty table is a leaf, and its parent leaves its min and max heights to it
    // as to any other table: whatever the sizing mode and whether its height is known, as in
    // `compute_grid_layout`, so that it measures as tall as it is laid out. A flex row measures it with
    // no known height: without them a `min-height: 150px` one made the row 0 tall and overflowed it. A
    // column holds it itself.
    let own_height_limits = style.applies_own_height_limits().then(|| {
        if inputs.parent_applies_height_styles {
            return (None, None);
        }
        let size = style.size().maybe_resolve(parent_size, &resolve_calc_value);
        let limit = |limit: Size<Dimension>| {
            limit
                .maybe_resolve(parent_size, &resolve_calc_value)
                .maybe_transfer_aspect_ratio(size, style.aspect_ratio())
                .maybe_add(box_sizing_adjustment)
        };
        let limits = (limit(style.min_size()), limit(style.max_size()));
        let (min, max) = with_own_stretch(limits, style, &inputs, &resolve_calc_value);
        (min.height, max.height)
    });
    if let Some((min_height, max_height)) = own_height_limits {
        known_dimensions.height = known_dimensions.height.maybe_clamp(min_height, max_height);
    }

    // Resolve node's preferred/min/max sizes (width/heights) against the available space (percentages resolve to pixel values)
    // For ContentSize mode, we pretend that the node has no size styles as these should be ignored.
    let mut ratio_height_is_content_floor = false;
    let (node_size, mut node_min_size, mut node_max_size, aspect_ratio) = match sizing_mode {
        SizingMode::ContentSize => {
            let node_size = known_dimensions;
            let node_min_size = Size::NONE;
            let node_max_size = Size::NONE;
            (node_size, node_min_size, node_max_size, None)
        }
        SizingMode::InherentSize => {
            let aspect_ratio = style.aspect_ratio();
            ratio_height_is_content_floor = style.ratio_height_is_content_floor();
            let style_size = style
                .size()
                .maybe_resolve(parent_size, &resolve_calc_value)
                .maybe_apply_aspect_ratio_except_floor(aspect_ratio, style.ratio_height_is_content_floor())
                .maybe_add(box_sizing_adjustment);
            let style_min_size = style
                .min_size()
                .maybe_resolve(parent_size, &resolve_calc_value)
                .maybe_transfer_aspect_ratio(style.size().maybe_resolve(parent_size, &resolve_calc_value), aspect_ratio)
                .maybe_add(box_sizing_adjustment);
            let style_max_size =
                style.max_size().maybe_resolve(parent_size, &resolve_calc_value).maybe_add(box_sizing_adjustment);
            // RINCH (rinch #1275): a `stretch` min or max size fills the containing block
            let (style_min_size, style_max_size) =
                with_own_stretch((style_min_size, style_max_size), &style, &inputs, &resolve_calc_value);

            // RINCH (#1562): a known height that is the ratio's from the known width is only a
            // floor under the content here (see `Size::height_is_ratio_of_width`).
            if ratio_height_is_content_floor
                && style_size.height.is_none()
                && known_dimensions.height_is_ratio_of_width(aspect_ratio, box_sizing_adjustment)
            {
                known_dimensions.height = None;
            }
            let node_size = known_dimensions.or(style_size);
            (node_size, style_min_size, style_max_size, aspect_ratio)
        }
    };
    if let Some((min_height, max_height)) = own_height_limits {
        node_min_size.height = min_height;
        node_max_size.height = max_height;
    }

    // Scrollbar gutters are reserved when the `overflow` property is set to `Overflow::Scroll`.
    // However, the axis are switched (transposed) because a node that scrolls vertically needs
    // *horizontal* space to be reserved for a scrollbar
    let scrollbar_gutter = style.overflow().transpose().map(|overflow| match overflow {
        Overflow::Scroll => style.scrollbar_width(),
        _ => 0.0,
    });
    // TODO: make side configurable based on the `direction` property
    let mut content_box_inset = padding_border;
    content_box_inset.right += scrollbar_gutter.x;
    content_box_inset.bottom += scrollbar_gutter.y;

    let has_styles_preventing_being_collapsed_through = !style.is_block()
        || style.overflow().x.is_scroll_container()
        || style.overflow().y.is_scroll_container()
        || style.position() == Position::Absolute
        || style.contain().establishes_independent_formatting_context()
        || padding.top > 0.0
        || padding.bottom > 0.0
        || border.top > 0.0
        || border.bottom > 0.0
        || matches!(node_size.height, Some(h) if h > 0.0)
        || matches!(node_min_size.height, Some(h) if h > 0.0);

    debug_log!("LEAF");
    debug_log!("node_size", dbg:node_size);
    debug_log!("min_size ", dbg:node_min_size);
    debug_log!("max_size ", dbg:node_max_size);

    // Return early if both width and height are known
    if run_mode == RunMode::ComputeSize && has_styles_preventing_being_collapsed_through {
        if let Size { width: Some(width), height: Some(height) } = node_size {
            let size = known_dimensions
                .unwrap_or(Size { width, height }.maybe_clamp(node_min_size, node_max_size))
                .maybe_max(padding_border.sum_axes().map(Some));
            return LayoutOutput {
                size,
                #[cfg(feature = "content_size")]
                scrollable_overflow_rect: Rect::ZERO,
                baselines: Baselines::NONE,
                top_margin: CollapsibleMarginSet::ZERO,
                bottom_margin: CollapsibleMarginSet::ZERO,
                margins_can_collapse_through: false,
            };
        };
    }

    // Compute available space. A known dimension is the parent's to decide and is not clamped
    // again here, as the block algorithm does not: a table cell's grid passes a width past the
    // cell's max width (`GridItemStyle::stretch_past_max_width`), and its text wraps at it.
    let node_min_size = Size {
        width: node_min_size.width.filter(|_| known_dimensions.width.is_none()),
        height: node_min_size.height.filter(|_| known_dimensions.height.is_none()),
    };
    let node_max_size = Size {
        width: node_max_size.width.filter(|_| known_dimensions.width.is_none()),
        height: node_max_size.height.filter(|_| known_dimensions.height.is_none()),
    };
    // RINCH: the available width a leaf is handed is the room for its border box: the parent has
    // taken the leaf's horizontal margins out of it already, as it does for a block container
    // child (a float, a `fit-content` width, a grid area, a flex item's cross size in a column).
    // Taking them out here too gave a shrink-to-fit leaf its room less its margins twice (rinch
    // #2361: a float of wrapping text with `margin: 0 20px` in 300px was 220 wide, Chrome 260).
    // The vertical margins are still the leaf's to subtract.
    let available_space = Size {
        width: known_dimensions
            .width
            .map(AvailableSpace::from)
            .unwrap_or(available_space.width)
            .maybe_set(known_dimensions.width)
            .maybe_set(node_size.width)
            .map_definite_value(|size| {
                size.maybe_clamp(node_min_size.width, node_max_size.width) - content_box_inset.horizontal_axis_sum()
            }),
        height: known_dimensions
            .height
            .map(AvailableSpace::from)
            .unwrap_or(available_space.height)
            .maybe_sub(margin.vertical_axis_sum())
            .maybe_set(known_dimensions.height)
            .maybe_set(node_size.height)
            .map_definite_value(|size| {
                size.maybe_clamp(node_min_size.height, node_max_size.height) - content_box_inset.vertical_axis_sum()
            }),
    };

    // Measure node
    let measured_size = measure_function(
        match run_mode {
            RunMode::ComputeSize => known_dimensions,
            RunMode::PerformLayout => Size::NONE,
            RunMode::PerformHiddenLayout => unreachable!(),
        },
        available_space,
    );
    let clamped_size = known_dimensions
        .or(node_size)
        .unwrap_or(measured_size + content_box_inset.sum_axes())
        .maybe_clamp(node_min_size, node_max_size);
    // RINCH (#1561, #1562): a height neither known nor styled comes through the ratio from the
    // width, as a floor under the measured content (`ratio_height_is_content_floor`) or outright,
    // and is then clamped. It used to be a floor taken after the clamp and even over a known
    // height, so `width: 100px; aspect-ratio: 2; max-height: 30px` stayed 50 tall.
    let ratio_height = match aspect_ratio {
        Some(ratio) if known_dimensions.height.is_none() && node_size.height.is_none() => {
            let width = (clamped_size.width - box_sizing_adjustment.width).max(0.0);
            Some(width / ratio + box_sizing_adjustment.height)
        }
        _ => None,
    };
    let size = Size {
        width: clamped_size.width,
        height: match ratio_height {
            Some(ratio_height) if ratio_height_is_content_floor => {
                f32_max(clamped_size.height, ratio_height).maybe_clamp(node_min_size.height, node_max_size.height)
            }
            Some(ratio_height) => ratio_height.maybe_clamp(node_min_size.height, node_max_size.height),
            None => clamped_size.height,
        },
    };
    let size = size.maybe_max(padding_border.sum_axes().map(Some));

    // A scroll container's own padding at the end of the content is part of its scrollable
    // overflow region, so it is included in the overflow rect. Boxes that are not scroll
    // containers do not extend their overflow region by their own padding.
    #[cfg(feature = "content_size")]
    let scrollable_overflow_rect = {
        let is_scroll_container = style.overflow().x.is_scroll_container() || style.overflow().y.is_scroll_container();
        let is_rtl = style.direction().is_rtl();
        let start_padding = if is_rtl { padding.right } else { padding.left };
        let end_padding = if is_rtl { padding.left } else { padding.right };
        Rect {
            left: 0.0,
            right: start_padding + measured_size.width + if is_scroll_container { end_padding } else { 0.0 },
            top: 0.0,
            bottom: padding.top + measured_size.height + if is_scroll_container { padding.bottom } else { 0.0 },
        }
    };

    LayoutOutput {
        size,
        #[cfg(feature = "content_size")]
        scrollable_overflow_rect,
        baselines: Baselines::NONE,
        top_margin: CollapsibleMarginSet::ZERO,
        bottom_margin: CollapsibleMarginSet::ZERO,
        margins_can_collapse_through: !has_styles_preventing_being_collapsed_through
            && size.height == 0.0
            && measured_size.height == 0.0,
    }
}
