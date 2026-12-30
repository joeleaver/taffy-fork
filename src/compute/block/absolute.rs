//! The layout of a block container's absolutely positioned children.
//!
//! RINCH (#3177): each child's measure and layout are on the recursion path, so the loop is a
//! thin spine: the child's sizes from its style are an [`AbsoluteChild`], found by a helper that
//! returns first; its measure and layout are each in a small function of their own; and its
//! placement is a helper that runs after its layout.
use super::{static_aligned_x, static_inline_room, BlockItem};
#[cfg(feature = "content_size")]
use crate::compute::common::scrollable_overflow::compute_scrollable_overflow_contribution;
use crate::compute::common::sizing_keyword::{
    absolute_height_is_definite, has_min_max_keyword, resolve_absolute_min_max_keywords,
    resolve_absolute_sizing_keywords, stretch_height_limits,
};
use crate::geometry::{AbsoluteAxis, Line, Point, Rect, Size};
use crate::style::{AvailableSpace, CoreStyle, Overflow, Position};
use crate::tree::{Layout, LayoutOutput, LayoutPartialTreeExt, NodeId, SizingMode};
use crate::util::sys::f32_max;
use crate::util::MaybeMath;
use crate::util::{MaybeResolve, ResolveOrZero};
use crate::{BlockItemStyle, BoxGenerationMode, BoxSizing, Dimension, Direction, LayoutBlockContainer};

/// Perform absolute layout on all absolutely positioned children.
pub(super) fn perform_absolute_layout_on_absolute_children(
    tree: &mut impl LayoutBlockContainer,
    items: &[BlockItem],
    area_size: Size<f32>,
    area_offset: Point<f32>,
    direction: Direction,
    #[cfg(feature = "content_size")] is_scroll_container: bool,
) -> Rect<f32> {
    #[cfg_attr(not(feature = "content_size"), allow(unused_mut))]
    let mut absolute_overflow_rect = Rect::ZERO;

    for item in items.iter().filter(|item| item.position == Position::Absolute) {
        let Some(mut child) = resolve_absolute_child(tree, item.node_id, area_size) else { continue };
        child.stretch_inset = stretch_insets(item, child.inset, area_size, area_offset, direction);
        // RINCH (rinch #1275): `min-width`/`max-width` sizing keywords, before anything is clamped
        if let Some(styles) = child.min_max_style {
            resolve_min_max_keywords(tree, item.node_id, &mut child, styles, AbsoluteAxis::Horizontal, None, area_size);
        }

        // Resolve any sizing keywords (min-content, max-content, fit-content, fit-content(...),
        // stretch) in the size styles. An explicitly sized axis takes precedence over the
        // inset-derived size below.
        if child.size_style.width.is_sizing_keyword() || child.size_style.height.is_sizing_keyword() {
            resolve_child_sizing_keywords(tree, item.node_id, &mut child, area_size);
        }
        fill_size_from_insets(&mut child, area_size);

        let unclamped_size = match (child.known_dimensions.width, child.known_dimensions.height) {
            (Some(width), Some(height)) if !child.table_height_is_box => Size { width, height },
            _ => measure_absolute_child(tree, item.node_id, &child, area_size),
        };
        // RINCH (rinch #1275): `min-height`/`max-height` sizing keywords, at the child's width
        if let Some(styles) = child.min_max_style {
            let width = unclamped_size.width.maybe_clamp(child.min_size.width, child.max_size.width);
            let axis = AbsoluteAxis::Vertical;
            resolve_min_max_keywords(tree, item.node_id, &mut child, styles, axis, Some(width), area_size);
        }
        let (final_size, height_is_outer) = clamp_absolute_child_size(&child, unclamped_size);
        let layout_output = lay_out_absolute_child(tree, item.node_id, &child, final_size, area_size, height_is_outer);
        place_absolute_child(
            tree,
            item,
            &child,
            final_size,
            &layout_output,
            area_size,
            area_offset,
            direction,
            #[cfg(feature = "content_size")]
            &mut absolute_overflow_rect,
            #[cfg(feature = "content_size")]
            is_scroll_container,
        );
    }

    absolute_overflow_rect
}

/// An absolutely positioned child's sizes from its style
struct AbsoluteChild {
    /// The child's aspect ratio
    aspect_ratio: Option<f32>,
    /// Whether a height from the child's aspect ratio is only a floor under its content
    ratio_height_is_content_floor: bool,
    /// The child's margins (`None` for an auto margin)
    margin: Rect<Option<f32>>,
    /// The child's padding
    padding: Rect<f32>,
    /// The child's border
    border: Rect<f32>,
    /// What `box-sizing` adds to the child's style sizes
    box_sizing_adjustment: Size<f32>,
    /// The child's resolved insets
    inset: Rect<Option<f32>>,
    /// RINCH (rinch #3824): the insets the room a `stretch` or `fit-content` size fills is the
    /// containing block less ([`stretch_insets`])
    stretch_inset: Rect<Option<f32>>,
    /// The child's `width` and `height`
    size_style: Size<Dimension>,
    /// RINCH (rinch #1275): the child's `min_size` and `max_size` styles, where one of them is a
    /// sizing keyword, which `min_size` and `max_size` hold as no constraint until it is resolved
    min_max_style: Option<(Size<Dimension>, Size<Dimension>)>,
    /// The child's minimum size
    min_size: Size<Option<f32>>,
    /// The child's maximum size
    max_size: Size<Option<f32>>,
    /// The child's known dimensions, as found so far
    known_dimensions: Size<Option<f32>>,
    /// Whether the child resolves its own height (a table)
    resolves_own_height: bool,
    /// RINCH (rinch #3857): whether the child is a table whose known height is its own `height`,
    /// its table box's: it is measured for its wrapper's
    table_height_is_box: bool,
    /// Whether the child resolves its own width (a table)
    resolves_own_width: bool,
    /// The room for the child's border box, its horizontal margins out
    area_width_less_margins: f32,
}

/// An absolutely positioned child's sizes from its style, or `None` if it is not laid out here
#[inline(never)]
fn resolve_absolute_child(
    tree: &impl LayoutBlockContainer,
    node_id: NodeId,
    area_size: Size<f32>,
) -> Option<AbsoluteChild> {
    let area_width = area_size.width;
    let area_height = area_size.height;
    let child_style = tree.get_block_child_style(node_id);

    // Skip items that are display:none or are not position:absolute
    if child_style.box_generation_mode() == BoxGenerationMode::None || child_style.position() != Position::Absolute {
        return None;
    }

    let aspect_ratio = child_style.aspect_ratio();
    let ratio_height_is_content_floor = child_style.ratio_height_is_content_floor();
    let margin =
        child_style.margin().map(|margin| margin.resolve_to_option(area_width, |val, basis| tree.calc(val, basis)));
    let padding = child_style.padding().resolve_or_zero(Some(area_width), |val, basis| tree.calc(val, basis));
    let border = child_style.border().resolve_or_zero(Some(area_width), |val, basis| tree.calc(val, basis));
    let padding_border_sum = (padding + border).sum_axes();
    let box_sizing_adjustment =
        if child_style.box_sizing() == BoxSizing::ContentBox { padding_border_sum } else { Size::ZERO };

    // Resolve inset
    let left = child_style.inset().left.maybe_resolve(area_width, |val, basis| tree.calc(val, basis));
    let right = child_style.inset().right.maybe_resolve(area_width, |val, basis| tree.calc(val, basis));
    let top = child_style.inset().top.maybe_resolve(area_height, |val, basis| tree.calc(val, basis));
    let bottom = child_style.inset().bottom.maybe_resolve(area_height, |val, basis| tree.calc(val, basis));

    // Compute known dimensions from min/max/inherent size styles
    let size_style = child_style.size();
    let style_size = size_style
        .maybe_resolve(area_size, |val, basis| tree.calc(val, basis))
        .maybe_apply_aspect_ratio_except_floor(aspect_ratio, ratio_height_is_content_floor)
        .maybe_add(box_sizing_adjustment);
    let min_size = child_style
        .min_size()
        .maybe_resolve(area_size, |val, basis| tree.calc(val, basis))
        .maybe_transfer_aspect_ratio(
            child_style.size().maybe_resolve(area_size, |val, basis| tree.calc(val, basis)),
            aspect_ratio,
        )
        .maybe_add(box_sizing_adjustment)
        .or(padding_border_sum.map(Some))
        .maybe_max(padding_border_sum);
    let max_size = child_style
        .max_size()
        .maybe_resolve(area_size, |val, basis| tree.calc(val, basis))
        .maybe_transfer_aspect_ratio(
            child_style.size().maybe_resolve(area_size, |val, basis| tree.calc(val, basis)),
            aspect_ratio,
        )
        .maybe_add(box_sizing_adjustment);
    // RINCH: a table's `height` is its table box's, which it clamps by its own min and max: it is
    // not clamped here, and the table is measured at it for its wrapper's, captions included
    // (`table_height_is_box`, rinch #3857). Clamped here, a 100px `height` under `min-height:
    // stretch` came out at the room, as its table box's, its captions on top.
    let mut known_dimensions = style_size.maybe_clamp(min_size, max_size);
    let table_height_is_box = child_style.resolves_own_height() && style_size.height.is_some();
    if child_style.resolves_own_height() {
        known_dimensions.height = style_size.height;
    }
    let min_max_style = has_min_max_keyword(child_style.min_size(), child_style.max_size())
        .then(|| (child_style.min_size(), child_style.max_size()));
    let resolves_own_height = child_style.resolves_own_height();
    let resolves_own_width = child_style.resolves_own_width();

    drop(child_style);

    Some(AbsoluteChild {
        aspect_ratio,
        ratio_height_is_content_floor,
        margin,
        padding,
        border,
        box_sizing_adjustment,
        inset: Rect { left, right, top, bottom },
        stretch_inset: Rect { left, right, top, bottom },
        size_style,
        min_max_style,
        min_size,
        max_size,
        known_dimensions,
        resolves_own_height,
        table_height_is_box,
        resolves_own_width,
        area_width_less_margins: 0.0,
    })
}

/// RINCH (rinch #1275): resolve `child`'s min and max size keywords in `axis`
/// ([`resolve_absolute_min_max_keywords`]), and clamp its known size by them. A height known
/// only once measured is its content's, which a content keyword is anyway.
fn resolve_min_max_keywords(
    tree: &mut impl LayoutBlockContainer,
    node_id: NodeId,
    child: &mut AbsoluteChild,
    styles: (Size<Dimension>, Size<Dimension>),
    axis: AbsoluteAxis,
    known_width: Option<f32>,
    area_size: Size<f32>,
) {
    (child.min_size, child.max_size) = resolve_absolute_min_max_keywords(
        tree,
        node_id,
        styles,
        axis,
        known_width,
        area_size,
        (child.stretch_inset, child.margin),
        child.known_dimensions.get_abs(axis).is_some() || axis == AbsoluteAxis::Horizontal,
        (child.padding + child.border).sum_axes(),
        (child.min_size, child.max_size),
    );
    // A table's height from a sizing keyword is its wrapper's: it clamps its table box itself
    let height = child.known_dimensions.height;
    child.known_dimensions = child.known_dimensions.maybe_clamp(child.min_size, child.max_size);
    if child.resolves_own_height {
        child.known_dimensions.height = height;
    }
}

/// Resolve the sizing keywords in an absolutely positioned child's size styles into its known
/// dimensions
fn resolve_child_sizing_keywords(
    tree: &mut impl LayoutBlockContainer,
    node_id: NodeId,
    child: &mut AbsoluteChild,
    area_size: Size<f32>,
) {
    resolve_absolute_sizing_keywords(
        tree,
        node_id,
        &mut child.known_dimensions,
        child.size_style,
        area_size,
        child.stretch_inset,
        child.margin,
        SizingMode::ContentSize,
    );
    // A table's keyword height is its wrapper's, the room it fills or the height it measured:
    // it clamps its table box itself (rinch #3857)
    let keyword_height = child.known_dimensions.height;
    child.known_dimensions = child
        .known_dimensions
        .maybe_apply_aspect_ratio_except_floor(child.aspect_ratio, child.ratio_height_is_content_floor)
        .maybe_clamp(child.min_size, child.max_size);
    if child.resolves_own_height {
        child.known_dimensions.height = keyword_height;
    }
}

/// RINCH (rinch #3824): `inset`, an absolutely positioned child's insets, with an axis whose
/// insets are both `auto` given the ones its static position stands for (css-position-3 §4.1):
/// the room a `stretch` or `fit-content` size fills runs from its static position to the far
/// edge of the containing block (`area_size`, at `area_offset` in the container), or for a box
/// aligned in its static-position rectangle (`BlockItem::static_justify`) the inset-modified
/// containing block it is aligned in. Chrome 159 gives a `width: stretch; height: stretch` box
/// after a 50px block in a 440x320 padding box with 20px and 10px padding 420x260.
fn stretch_insets(
    item: &BlockItem,
    inset: Rect<Option<f32>>,
    area_size: Size<f32>,
    area_offset: Point<f32>,
    direction: Direction,
) -> Rect<Option<f32>> {
    let mut stretch = inset;
    if inset.left.is_none() && inset.right.is_none() {
        let cb = (area_offset.x, area_offset.x + area_size.width);
        let (start, end) = match item.static_justify {
            Some(justify) => {
                let (from, to) = static_inline_room(justify, item.static_inline_span, cb, direction);
                (from, area_size.width - to)
            }
            None if direction.is_rtl() => (cb.1 - item.static_position.x, 0.0),
            None => (item.static_position.x - cb.0, 0.0),
        };
        (stretch.left, stretch.right) =
            if direction.is_rtl() { (Some(end), Some(start)) } else { (Some(start), Some(end)) };
    }
    if inset.top.is_none() && inset.bottom.is_none() {
        stretch.top = Some(item.static_position.y - area_offset.y);
    }
    stretch
}

/// Fill in an absolutely positioned child's known dimensions from its insets, and find the room
/// for its border box
#[inline(never)]
fn fill_size_from_insets(child: &mut AbsoluteChild, area_size: Size<f32>) {
    let area_width = area_size.width;
    let area_height = area_size.height;
    let margin = child.margin;
    let Rect { left, right, top, bottom } = child.inset;
    let aspect_ratio = child.aspect_ratio;
    let ratio_height_is_content_floor = child.ratio_height_is_content_floor;
    let resolves_own_height = child.resolves_own_height;

    // Fill in width from left/right and reapply aspect ratio if:
    //   - Width is not already known
    //   - Item has both left and right inset properties set
    //   - RINCH: and the item is not a table: a table is as wide as its columns (or its
    //     `width`) and as tall as its rows (or its `height`), and its insets place it only
    //     (Chrome 156, rinch #2403)
    if let (None, Some(left), Some(right), false) = (child.known_dimensions.width, left, right, resolves_own_height) {
        let new_width_raw = area_width.maybe_sub(margin.left).maybe_sub(margin.right) - left - right;
        child.known_dimensions.width = Some(f32_max(new_width_raw, 0.0));
        child.known_dimensions = child
            .known_dimensions
            .maybe_apply_aspect_ratio_except_floor(aspect_ratio, ratio_height_is_content_floor)
            .maybe_clamp(child.min_size, child.max_size);
    }

    // Fill in height from top/bottom and reapply aspect ratio if:
    //   - Height is not already known
    //   - Item has both top and bottom inset properties set
    //   - RINCH (#1562): and the height is not the ratio's from a known width, kept unknown
    //     as a floor under the content (the ratio wins over the insets)
    let height_from_ratio_floor =
        ratio_height_is_content_floor && child.known_dimensions.width.is_some() && child.size_style.height.is_auto();
    if let (None, Some(top), Some(bottom), false) =
        (child.known_dimensions.height, top, bottom, height_from_ratio_floor || resolves_own_height)
    {
        let new_height_raw = area_height.maybe_sub(margin.top).maybe_sub(margin.bottom) - top - bottom;
        child.known_dimensions.height = Some(f32_max(new_height_raw, 0.0));
        child.known_dimensions = child
            .known_dimensions
            .maybe_apply_aspect_ratio_except_floor(aspect_ratio, ratio_height_is_content_floor)
            .maybe_clamp(child.min_size, child.max_size);
    }

    // RINCH: the room for the box's border box, its horizontal margins out (rinch #2361), as
    // for every other child.
    let area_width_less_margins = area_width - margin.left.unwrap_or(0.0) - margin.right.unwrap_or(0.0);
    // RINCH: a table between `left` and `right` is not sized by them but shrinks to fit the
    // room they leave (rinch #2403): a long paragraph in it wraps there.
    child.area_width_less_margins = if resolves_own_height {
        f32_max(area_width_less_margins - left.unwrap_or(0.0) - right.unwrap_or(0.0), 0.0)
    } else {
        area_width_less_margins
    };
}

/// The space available to an absolutely positioned child
fn absolute_child_available_space(child: &AbsoluteChild, area_size: Size<f32>) -> Size<AvailableSpace> {
    Size {
        width: AvailableSpace::Definite(
            child.area_width_less_margins.maybe_clamp(child.min_size.width, child.max_size.width),
        ),
        height: AvailableSpace::Definite(area_size.height.maybe_clamp(child.min_size.height, child.max_size.height)),
    }
}

/// An absolutely positioned child's size when its known dimensions do not give it: measured,
/// and a height still unknown through its aspect ratio
fn measure_absolute_child(
    tree: &mut impl LayoutBlockContainer,
    node_id: NodeId,
    child: &AbsoluteChild,
    area_size: Size<f32>,
) -> Size<f32> {
    let measured_size = tree.measure_child_size_both(
        node_id,
        child.known_dimensions,
        area_size.map(Some),
        absolute_child_available_space(child, area_size),
        SizingMode::ContentSize,
        Line::FALSE,
    );
    measured_absolute_child_size(child, measured_size)
}

/// An absolutely positioned child's size from its measured size (see [`measure_absolute_child`])
#[inline(never)]
fn measured_absolute_child_size(child: &AbsoluteChild, measured_size: Size<f32>) -> Size<f32> {
    let known_dimensions = child.known_dimensions;
    let mut size = known_dimensions.unwrap_or(measured_size);
    if child.table_height_is_box {
        // A table measured at its own `height`: its wrapper's, captions included (rinch #3857)
        size.height = measured_size.height;
    }
    // RINCH (#1562, #1570): a height still unknown comes through the ratio from the
    // width (declared, from the insets or from the content), outright or as a floor
    // under the content's height. A leaf measured in `ContentSize` mode does not
    // apply the ratio itself.
    match (known_dimensions.height, absolute_child_ratio_height(child, size.width)) {
        (None, Some(ratio_height)) => {
            let height =
                if child.ratio_height_is_content_floor { f32_max(size.height, ratio_height) } else { ratio_height };
            Size { width: size.width, height }
        }
        _ => size,
    }
}

/// The height an absolutely positioned child's aspect ratio gives it from its `width`, not clamped
fn absolute_child_ratio_height(child: &AbsoluteChild, width: f32) -> Option<f32> {
    let width = width.maybe_clamp(child.min_size.width, child.max_size.width);
    let Size { width: extra_width, height: extra_height } = child.box_sizing_adjustment;
    child.aspect_ratio.map(|ratio| (width - extra_width).max(0.0) / ratio + extra_height)
}

/// An absolutely positioned child's final size, clamped, and whether its height is imposed from
/// outside it
fn clamp_absolute_child_size(child: &AbsoluteChild, unclamped_size: Size<f32>) -> (Size<f32>, bool) {
    // RINCH: a height measured from the box, not resolved from its own sizes, is imposed from
    // outside it ([`LayoutInput::known_height_is_outer`]; a table's wrapper, rinch #2596).
    // A table's height here is always its wrapper's: measured, or a sizing keyword's (rinch
    // #3857). It applies its own min and max to its table box, so only a `stretch` one, its
    // wrapper's, clamps it here: the room is found here when its insets are `auto`.
    let mut final_size = unclamped_size.maybe_clamp(child.min_size, child.max_size);
    let height_is_outer = child.resolves_own_height;
    if height_is_outer {
        let (min, max) = stretch_height_limits(child.min_max_style, (child.min_size.height, child.max_size.height));
        final_size.height = unclamped_size.height.maybe_clamp(min, max);
    }
    (final_size, height_is_outer)
}

/// Lay out an absolutely positioned child at its final size
fn lay_out_absolute_child(
    tree: &mut impl LayoutBlockContainer,
    node_id: NodeId,
    child: &AbsoluteChild,
    final_size: Size<f32>,
    area_size: Size<f32>,
    height_is_outer: bool,
) -> LayoutOutput {
    // The ratio's height is definite, but not one that the content outgrew
    let ratio_height = absolute_child_ratio_height(child, final_size.width);
    let is_ratio_height =
        ratio_height.maybe_clamp(child.min_size.height, child.max_size.height) == Some(final_size.height);
    tree.perform_child_layout_with_outer_height(
        node_id,
        final_size.map(Some),
        area_size.map(Some),
        absolute_child_available_space(child, area_size),
        SizingMode::ContentSize,
        Line::FALSE,
        height_is_outer,
        absolute_height_is_definite(child.known_dimensions.height, child.size_style.height, child.resolves_own_height)
            || is_ratio_height,
    )
}

/// Place an absolutely positioned child once laid out: its margins and location, its layout,
/// and its scrollable overflow
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn place_absolute_child(
    tree: &mut impl LayoutBlockContainer,
    item: &BlockItem,
    child: &AbsoluteChild,
    final_size: Size<f32>,
    layout_output: &LayoutOutput,
    area_size: Size<f32>,
    area_offset: Point<f32>,
    direction: Direction,
    #[cfg(feature = "content_size")] absolute_overflow_rect: &mut Rect<f32>,
    #[cfg(feature = "content_size")] is_scroll_container: bool,
) {
    let margin = child.margin;
    let Rect { left, right, top, bottom } = child.inset;
    // RINCH: an absolutely positioned table is never narrower than its columns' minimum, whatever
    // its `width` (rinch #2328). It is as tall as it laid itself out: never shorter than its rows
    // (Chrome 156, rinch #2358), and its table box clamped by its own min and max under the
    // wrapper's height it was handed (rinch #3857). Its insets do not size it (above, rinch #2403).
    let final_size = Size {
        width: if child.resolves_own_width {
            f32_max(final_size.width, layout_output.size.width)
        } else {
            final_size.width
        },
        height: if child.resolves_own_height { layout_output.size.height } else { final_size.height },
    };

    let non_auto_margin = Rect {
        left: if left.is_some() { margin.left.unwrap_or(0.0) } else { 0.0 },
        right: if right.is_some() { margin.right.unwrap_or(0.0) } else { 0.0 },
        top: if top.is_some() { margin.top.unwrap_or(0.0) } else { 0.0 },
        bottom: if bottom.is_some() { margin.bottom.unwrap_or(0.0) } else { 0.0 },
    };

    // Expand auto margins to fill available space
    // https://www.w3.org/TR/CSS21/visudet.html#abs-non-replaced-width
    let auto_margin = {
        // Auto margins for absolutely positioned elements in block containers only resolve
        // if inset is set. Otherwise they resolve to 0.
        let absolute_auto_margin_space = Point {
            x: right.map(|right| area_size.width - right - left.unwrap_or(0.0)).unwrap_or(final_size.width),
            y: bottom.map(|bottom| area_size.height - bottom - top.unwrap_or(0.0)).unwrap_or(final_size.height),
        };
        let free_space = Size {
            width: absolute_auto_margin_space.x - final_size.width - non_auto_margin.horizontal_axis_sum(),
            height: absolute_auto_margin_space.y - final_size.height - non_auto_margin.vertical_axis_sum(),
        };

        let auto_margin_size = Size {
            // If all three of 'left', 'width', and 'right' are 'auto': First set any 'auto' values for 'margin-left' and 'margin-right' to 0.
            // Then, if the 'direction' property of the element establishing the static-position containing block is 'ltr' set 'left' to the
            // static position and apply rule number three below; otherwise, set 'right' to the static position and apply rule number one below.
            //
            // If none of the three is 'auto': If both 'margin-left' and 'margin-right' are 'auto', solve the equation under the extra constraint
            // that the two margins get equal values, unless this would make them negative, in which case when direction of the containing block is
            // 'ltr' ('rtl'), set 'margin-left' ('margin-right') to zero and solve for 'margin-right' ('margin-left'). If one of 'margin-left' or
            // 'margin-right' is 'auto', solve the equation for that value. If the values are over-constrained, ignore the value for 'left' (in case
            // the 'direction' property of the containing block is 'rtl') or 'right' (in case 'direction' is 'ltr') and solve for that value.
            width: {
                let auto_margin_count = margin.left.is_none() as u8 + margin.right.is_none() as u8;
                if auto_margin_count == 2 && free_space.width <= 0.0 {
                    0.0
                } else if auto_margin_count > 0 {
                    free_space.width / auto_margin_count as f32
                } else {
                    0.0
                }
            },
            height: {
                let auto_margin_count = margin.top.is_none() as u8 + margin.bottom.is_none() as u8;
                if auto_margin_count == 2 && free_space.height <= 0.0 {
                    0.0
                } else if auto_margin_count > 0 {
                    free_space.height / auto_margin_count as f32
                } else {
                    0.0
                }
            },
        };

        Rect {
            left: margin.left.map(|_| 0.0).unwrap_or(auto_margin_size.width),
            right: margin.right.map(|_| 0.0).unwrap_or(auto_margin_size.width),
            top: margin.top.map(|_| 0.0).unwrap_or(auto_margin_size.height),
            bottom: margin.bottom.map(|_| 0.0).unwrap_or(auto_margin_size.height),
        }
    };

    let resolved_margin = Rect {
        left: margin.left.unwrap_or(auto_margin.left),
        right: margin.right.unwrap_or(auto_margin.right),
        top: margin.top.unwrap_or(auto_margin.top),
        bottom: margin.bottom.unwrap_or(auto_margin.bottom),
    };

    let x_offset = match (left, right) {
        (Some(left), Some(right)) => {
            if direction.is_rtl() {
                area_size.width - final_size.width - right - resolved_margin.right
            } else {
                left + resolved_margin.left
            }
        }
        (Some(left), None) => left + resolved_margin.left,
        (None, Some(right)) => area_size.width - final_size.width - right - resolved_margin.right,
        (None, None) => match item.static_justify {
            Some(justify) => {
                static_aligned_x(
                    justify,
                    item.static_inline_span,
                    (area_offset.x, area_offset.x + area_size.width),
                    final_size.width,
                    (resolved_margin.left, resolved_margin.right),
                    direction,
                ) - area_offset.x
            }
            None if direction.is_rtl() => {
                item.static_position.x - final_size.width - resolved_margin.right - area_offset.x
            }
            None => item.static_position.x + resolved_margin.left - area_offset.x,
        },
    };
    let location = Point {
        x: x_offset + area_offset.x,
        y: top
            .map(|top| top + resolved_margin.top)
            .or(bottom.map(|bottom| area_size.height - final_size.height - bottom - resolved_margin.bottom))
            .maybe_add(area_offset.y)
            .unwrap_or(item.static_position.y + resolved_margin.top),
    };
    // Note: axis intentionally switched here as scrollbars take up space in the opposite axis
    // to the axis in which scrolling is enabled.
    let scrollbar_size = Size {
        width: if item.overflow.y == Overflow::Scroll { item.scrollbar_width } else { 0.0 },
        height: if item.overflow.x == Overflow::Scroll { item.scrollbar_width } else { 0.0 },
    };

    tree.set_unrounded_layout(
        item.node_id,
        &Layout {
            order: item.order,
            size: final_size,
            #[cfg(feature = "content_size")]
            scrollable_overflow_rect: layout_output.scrollable_overflow_rect,
            scrollbar_size,
            location,
            padding: child.padding,
            border: child.border,
            margin: resolved_margin,
        },
    );

    #[cfg(feature = "content_size")]
    {
        // Location is measured from the scroll origin (the inline-start edge: right side in RTL)
        let relative_location = if direction.is_rtl() {
            Point {
                x: area_size.width - (location.x - area_offset.x) - final_size.width,
                y: location.y - area_offset.y,
            }
        } else {
            Point { x: location.x - area_offset.x, y: location.y - area_offset.y }
        };
        *absolute_overflow_rect = absolute_overflow_rect.union(compute_scrollable_overflow_contribution(
            relative_location,
            final_size,
            layout_output.scrollable_overflow_rect,
            item.overflow,
            item.contain,
            is_scroll_container,
        ));
    }
}
