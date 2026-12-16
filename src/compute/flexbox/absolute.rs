//! Absolutely positioned children of a flex container (css-flexbox-1 §4.1).
//!
//! RINCH (#3177): [`perform_absolute_layout_on_absolute_children`] lays the children out, so it
//! is on the recursion path of nested containers whose children are absolutely positioned. It is
//! a thin spine that keeps only what is live across a child's layout; resolving the child's
//! styles before it and placing it after are in helpers (in a debug build every local of a
//! function has its own stack slot).
//!
//! The helpers that run once per item are `#[inline]` (rinch #3566): see `compute`'s "stack per
//! level" note.
use super::AlgoConstants;
use crate::compute::common::alignment::resolve_self_alignment_safety;
#[cfg(feature = "content_size")]
use crate::compute::common::scrollable_overflow::compute_scrollable_overflow_contribution;
use crate::compute::common::sizing_keyword::{
    has_min_max_keyword, resolve_absolute_min_max_keywords, resolve_absolute_sizing_keywords,
};
use crate::geometry::{AbsoluteAxis, Line, Point, Rect, Size};
use crate::style::{
    AlignContentKeyword, AlignItemsKeyword, AlignSelf, AvailableSpace, Contain, CoreStyle, FlexboxItemStyle,
    JustifyContent, Overflow, Position,
};
use crate::style_helpers::TaffyMaxContent;
use crate::tree::{Layout, LayoutFlexboxContainer, LayoutOutput, LayoutPartialTreeExt, NodeId, SizingMode};
use crate::util::sys::f32_max;
use crate::util::MaybeMath;
use crate::util::{MaybeResolve, ResolveOrZero};
use crate::{BoxGenerationMode, BoxSizing, Dimension};

/// An absolutely positioned child, its styles resolved by [`resolve_absolute_child`]
struct AbsoluteChild {
    /// The child's node
    node: NodeId,
    /// The child's index among its siblings
    order: usize,
    /// The child's overflow style
    overflow: Point<Overflow>,
    /// The child's contain style
    contain: Contain,
    /// The width of the child's scrollbars (if it has any)
    scrollbar_width: f32,
    /// The child's aspect ratio
    aspect_ratio: Option<f32>,
    /// The child's cross-axis alignment
    align_self: AlignSelf,
    /// The child's margins (`None` for an `auto` margin)
    margin: Rect<Option<f32>>,
    /// The child's padding
    padding: Rect<f32>,
    /// The child's border
    border: Rect<f32>,
    /// The child's left inset
    left: Option<f32>,
    /// The child's right inset
    right: Option<f32>,
    /// The child's top inset
    top: Option<f32>,
    /// The child's bottom inset
    bottom: Option<f32>,
    /// The child's raw size style
    size_style: Size<Dimension>,
    /// RINCH (rinch #1275): the child's `min_size` and `max_size` styles, where one of them is a
    /// sizing keyword, which `min_size` and `max_size` hold as no constraint until it is resolved
    min_max_style: Option<(Size<Dimension>, Size<Dimension>)>,
    /// The child's min size
    min_size: Size<Option<f32>>,
    /// The child's max size
    max_size: Size<Option<f32>>,
    /// The child's known dimensions
    known_dimensions: Size<Option<f32>>,
    /// `FlexboxItemStyle::resolves_own_width` of the child (a table)
    resolves_own_width: bool,
    /// `FlexboxItemStyle::resolves_own_height` of the child (a table)
    resolves_own_height: bool,
    /// The space the child is measured and laid out in (set by [`fill_size_from_insets`])
    available_space: Size<AvailableSpace>,
}

/// Perform absolute layout on all absolutely positioned children.
///
/// RINCH (rinch #3623): `#[inline(never)]`. It has one caller, the spine `compute_preliminary`,
/// so the optimizer may inline it, and then its 920-byte frame is part of every flex level's
/// frame, whether or not the level has an absolutely positioned child: a level of nested flex
/// boxes took 1,775 to 1,919 bytes instead of 1,087, depending only on unrelated code elsewhere
/// in the binary.
#[inline(never)]
pub(super) fn perform_absolute_layout_on_absolute_children(
    tree: &mut impl LayoutFlexboxContainer,
    node: NodeId,
    constants: &AlgoConstants,
) -> Rect<f32> {
    let inset_relative_size =
        constants.container_size - constants.border.sum_axes() - constants.scrollbar_gutter.into();

    #[cfg_attr(not(feature = "content_size"), allow(unused_mut))]
    let mut overflow_rect = Rect::ZERO;

    for order in 0..tree.child_count(node) {
        let Some(mut item) = resolve_absolute_child(tree, node, order, constants, inset_relative_size) else {
            continue;
        };
        // RINCH (rinch #1275): `min-width`/`max-width` sizing keywords, before anything is clamped
        if let Some(styles) = item.min_max_style {
            resolve_min_max_keywords(tree, &mut item, styles, AbsoluteAxis::Horizontal, None, inset_relative_size);
        }

        // Resolve any sizing keywords (min-content, max-content, fit-content, fit-content(...),
        // stretch) in the size styles. An explicitly sized axis takes precedence over the
        // inset-derived size below.
        if item.size_style.width.is_sizing_keyword() || item.size_style.height.is_sizing_keyword() {
            resolve_child_sizing_keywords(tree, &mut item, inset_relative_size);
        }

        fill_size_from_insets(&mut item, constants, inset_relative_size);

        let unclamped_size = match (item.known_dimensions.width, item.known_dimensions.height) {
            (Some(width), Some(height)) => Size { width, height },
            _ => measure_absolute_child(tree, &item, constants),
        };
        // RINCH (rinch #1275): `min-height`/`max-height` sizing keywords, at the child's width
        if let Some(styles) = item.min_max_style {
            let width = Some(unclamped_size.width.maybe_clamp(item.min_size.width, item.max_size.width));
            resolve_min_max_keywords(tree, &mut item, styles, AbsoluteAxis::Vertical, width, inset_relative_size);
        }
        let (final_size, height_is_outer) = clamp_absolute_child_size(&item, unclamped_size);

        let layout_output = tree.perform_child_layout_with_outer_height(
            item.node,
            final_size.map(Some),
            constants.node_inner_size,
            item.available_space,
            SizingMode::ContentSize,
            Line::FALSE,
            height_is_outer,
        );

        place_absolute_child(
            tree,
            &item,
            final_size,
            &layout_output,
            constants,
            #[cfg(feature = "content_size")]
            inset_relative_size,
            #[cfg(feature = "content_size")]
            &mut overflow_rect,
        );
    }

    overflow_rect
}

/// The child at `order` with its styles resolved, if it is absolutely positioned and generates a
/// box
#[inline]
fn resolve_absolute_child(
    tree: &impl LayoutFlexboxContainer,
    node: NodeId,
    order: usize,
    constants: &AlgoConstants,
    inset_relative_size: Size<f32>,
) -> Option<AbsoluteChild> {
    let child = tree.get_child_id(node, order);
    let child_style = tree.get_flexbox_child_style(child);

    // Skip items that are display:none or are not position:absolute
    if child_style.box_generation_mode() == BoxGenerationMode::None || child_style.position() != Position::Absolute {
        return None;
    }

    let overflow = child_style.overflow();
    let contain = child_style.contain();
    let scrollbar_width = child_style.scrollbar_width();
    let aspect_ratio = child_style.aspect_ratio();
    let align_self = child_style.align_self().unwrap_or(constants.align_items).resolve_self_relative(
        child_style.direction(),
        constants.layout_direction,
        constants.is_column,
    );
    let margin = child_style
        .margin()
        .map(|margin| margin.resolve_to_option(inset_relative_size.width, |val, basis| tree.calc(val, basis)));
    let padding =
        child_style.padding().resolve_or_zero(Some(inset_relative_size.width), |val, basis| tree.calc(val, basis));
    let border =
        child_style.border().resolve_or_zero(Some(inset_relative_size.width), |val, basis| tree.calc(val, basis));
    let padding_border_sum = (padding + border).sum_axes();
    let box_sizing_adjustment =
        if child_style.box_sizing() == BoxSizing::ContentBox { padding_border_sum } else { Size::ZERO };

    // Resolve inset
    // Insets are resolved against the container size minus border
    let left = child_style.inset().left.maybe_resolve(inset_relative_size.width, |val, basis| tree.calc(val, basis));
    let right = child_style.inset().right.maybe_resolve(inset_relative_size.width, |val, basis| tree.calc(val, basis));
    let top = child_style.inset().top.maybe_resolve(inset_relative_size.height, |val, basis| tree.calc(val, basis));
    let bottom =
        child_style.inset().bottom.maybe_resolve(inset_relative_size.height, |val, basis| tree.calc(val, basis));

    // Compute known dimensions from min/max/inherent size styles
    let size_style = child_style.size();
    let style_size = size_style
        .maybe_resolve(inset_relative_size, |val, basis| tree.calc(val, basis))
        .maybe_apply_aspect_ratio(aspect_ratio)
        .maybe_add(box_sizing_adjustment);
    let min_size = child_style
        .min_size()
        .maybe_resolve(inset_relative_size, |val, basis| tree.calc(val, basis))
        .maybe_transfer_aspect_ratio(
            child_style.size().maybe_resolve(inset_relative_size, |val, basis| tree.calc(val, basis)),
            aspect_ratio,
        )
        .maybe_add(box_sizing_adjustment)
        .or(padding_border_sum.map(Some))
        .maybe_max(padding_border_sum);
    let max_size = child_style
        .max_size()
        .maybe_resolve(inset_relative_size, |val, basis| tree.calc(val, basis))
        .maybe_transfer_aspect_ratio(
            child_style.size().maybe_resolve(inset_relative_size, |val, basis| tree.calc(val, basis)),
            aspect_ratio,
        )
        .maybe_add(box_sizing_adjustment);
    let known_dimensions = style_size.maybe_clamp(min_size, max_size);
    let min_max_style = has_min_max_keyword(child_style.min_size(), child_style.max_size())
        .then(|| (child_style.min_size(), child_style.max_size()));
    let resolves_own_width = child_style.resolves_own_width();
    let resolves_own_height = child_style.resolves_own_height();
    drop(child_style);

    Some(AbsoluteChild {
        node: child,
        order,
        overflow,
        contain,
        scrollbar_width,
        aspect_ratio,
        align_self,
        margin,
        padding,
        border,
        left,
        right,
        top,
        bottom,
        size_style,
        min_max_style,
        min_size,
        max_size,
        known_dimensions,
        resolves_own_width,
        resolves_own_height,
        available_space: Size::MAX_CONTENT,
    })
}

/// RINCH (rinch #1275): resolve `item`'s min and max size keywords in `axis`
/// ([`resolve_absolute_min_max_keywords`]), and clamp its known size by them. A height known
/// only once measured is its content's, which a content keyword is anyway.
fn resolve_min_max_keywords(
    tree: &mut impl LayoutFlexboxContainer,
    item: &mut AbsoluteChild,
    styles: (Size<Dimension>, Size<Dimension>),
    axis: AbsoluteAxis,
    known_width: Option<f32>,
    inset_relative_size: Size<f32>,
) {
    let inset = Rect { left: item.left, right: item.right, top: item.top, bottom: item.bottom };
    (item.min_size, item.max_size) = resolve_absolute_min_max_keywords(
        tree,
        item.node,
        styles,
        axis,
        known_width,
        inset_relative_size,
        (inset, item.margin),
        item.known_dimensions.get_abs(axis).is_some() || axis == AbsoluteAxis::Horizontal,
        (item.padding + item.border).sum_axes(),
        (item.min_size, item.max_size),
    );
    item.known_dimensions = item.known_dimensions.maybe_clamp(item.min_size, item.max_size);
}

/// Resolves the sizing keywords in `item`'s size styles into its known dimensions
fn resolve_child_sizing_keywords(
    tree: &mut impl LayoutFlexboxContainer,
    item: &mut AbsoluteChild,
    inset_relative_size: Size<f32>,
) {
    let AbsoluteChild {
        node: child,
        size_style,
        margin,
        left,
        right,
        top,
        bottom,
        aspect_ratio,
        min_size,
        max_size,
        ..
    } = *item;
    let mut known_dimensions = item.known_dimensions;
    resolve_absolute_sizing_keywords(
        tree,
        child,
        &mut known_dimensions,
        size_style,
        inset_relative_size,
        Rect { left, right, top, bottom },
        margin,
        SizingMode::ContentSize,
    );
    item.known_dimensions = known_dimensions.maybe_apply_aspect_ratio(aspect_ratio).maybe_clamp(min_size, max_size);
}

/// Fills in `item`'s width and height from its insets where they size it, and sets the space it
/// is measured and laid out in.
#[inline]
fn fill_size_from_insets(item: &mut AbsoluteChild, constants: &AlgoConstants, inset_relative_size: Size<f32>) {
    let container_width = constants.container_size.width;
    let container_height = constants.container_size.height;
    let AbsoluteChild {
        margin, left, right, top, bottom, aspect_ratio, min_size, max_size, resolves_own_height, ..
    } = *item;
    let mut known_dimensions = item.known_dimensions;

    // Fill in width from left/right and reapply aspect ratio if:
    //   - Width is not already known
    //   - Item has both left and right inset properties set
    //   - RINCH: and the item is not a table, which its insets place only (rinch #2403)
    if let (None, Some(left), Some(right), false) = (known_dimensions.width, left, right, resolves_own_height) {
        let new_width_raw = inset_relative_size.width.maybe_sub(margin.left).maybe_sub(margin.right) - left - right;
        known_dimensions.width = Some(f32_max(new_width_raw, 0.0));
        known_dimensions = known_dimensions.maybe_apply_aspect_ratio(aspect_ratio).maybe_clamp(min_size, max_size);
    }

    // Fill in height from top/bottom and reapply aspect ratio if:
    //   - Height is not already known
    //   - Item has both top and bottom inset properties set
    //   - RINCH: and the item is not a table (rinch #2403)
    if let (None, Some(top), Some(bottom), false) = (known_dimensions.height, top, bottom, resolves_own_height) {
        let new_height_raw = inset_relative_size.height.maybe_sub(margin.top).maybe_sub(margin.bottom) - top - bottom;
        known_dimensions.height = Some(f32_max(new_height_raw, 0.0));
        known_dimensions = known_dimensions.maybe_apply_aspect_ratio(aspect_ratio).maybe_clamp(min_size, max_size);
    }
    // RINCH: the room for the box's border box, its horizontal margins out (rinch #2361), as
    // for every other child.
    let container_width_less_margins = container_width - margin.left.unwrap_or(0.0) - margin.right.unwrap_or(0.0);
    // RINCH: a table between `left` and `right` is not sized by them but shrinks to fit the
    // room they leave (rinch #2403): a long paragraph in it wraps there.
    let container_width_less_margins = if resolves_own_height {
        f32_max(container_width_less_margins - left.unwrap_or(0.0) - right.unwrap_or(0.0), 0.0)
    } else {
        container_width_less_margins
    };

    item.known_dimensions = known_dimensions;
    item.available_space = Size {
        width: AvailableSpace::Definite(container_width_less_margins.maybe_clamp(min_size.width, max_size.width)),
        height: AvailableSpace::Definite(container_height.maybe_clamp(min_size.height, max_size.height)),
    };
}

/// `item`'s size measured, where its known dimensions leave it unknown
fn measure_absolute_child(
    tree: &mut impl LayoutFlexboxContainer,
    item: &AbsoluteChild,
    constants: &AlgoConstants,
) -> Size<f32> {
    let measured_size = tree.measure_child_size_both(
        item.node,
        item.known_dimensions,
        constants.node_inner_size,
        item.available_space,
        SizingMode::ContentSize,
        Line::FALSE,
    );
    item.known_dimensions.unwrap_or(measured_size)
}

/// `item`'s size clamped by its min and max sizes, and whether its height is imposed from outside
/// it
#[inline]
fn clamp_absolute_child_size(item: &AbsoluteChild, unclamped_size: Size<f32>) -> (Size<f32>, bool) {
    let AbsoluteChild { min_size, max_size, resolves_own_height, known_dimensions, .. } = *item;
    let mut final_size = unclamped_size.maybe_clamp(min_size, max_size);
    // RINCH: a height measured from the box, not resolved from its own sizes, is imposed from
    // outside it ([`LayoutInput::known_height_is_outer`]; a table's wrapper, rinch #2596).
    let height_is_outer = resolves_own_height && known_dimensions.height.is_none();
    if height_is_outer {
        // A table measures its own min and max on its table box: not clamped again.
        final_size.height = unclamped_size.height;
    }
    (final_size, height_is_outer)
}

/// Sets the layout of `item`, laid out at `final_size` with `layout_output`: its margins and
/// position, and adds its overflow to `overflow_rect`.
#[allow(clippy::too_many_arguments)]
#[inline]
fn place_absolute_child(
    tree: &mut impl LayoutFlexboxContainer,
    item: &AbsoluteChild,
    final_size: Size<f32>,
    layout_output: &LayoutOutput,
    constants: &AlgoConstants,
    #[cfg(feature = "content_size")] inset_relative_size: Size<f32>,
    #[cfg(feature = "content_size")] overflow_rect: &mut Rect<f32>,
) {
    let AbsoluteChild {
        node: child,
        order,
        overflow,
        #[cfg(feature = "content_size")]
        contain,
        scrollbar_width,
        align_self,
        margin,
        padding,
        border,
        left,
        right,
        top,
        bottom,
        resolves_own_width,
        resolves_own_height,
        ..
    } = *item;

    // RINCH: an absolutely positioned table is never shorter than its rows, whatever height
    // its `height` gives it (Chrome 156, rinch #2358), nor narrower than its columns' minimum,
    // whatever its `width` (rinch #2328). Its insets do not size it (above, rinch #2403).
    let final_size = Size {
        width: if resolves_own_width { f32_max(final_size.width, layout_output.size.width) } else { final_size.width },
        height: if resolves_own_height {
            f32_max(final_size.height, layout_output.size.height)
        } else {
            final_size.height
        },
    };

    let non_auto_margin = margin.map(|m| m.unwrap_or(0.0));

    let free_space = Size {
        width: constants.container_size.width - final_size.width - non_auto_margin.horizontal_axis_sum(),
        height: constants.container_size.height - final_size.height - non_auto_margin.vertical_axis_sum(),
    }
    .f32_max(Size::ZERO);

    // Expand auto margins to fill available space. Auto margins only absorb free space
    // when the box is inset-constrained in that axis (both insets set); otherwise they
    // resolve to zero and the box is statically positioned (CSS2 §10.3.7 / §10.6.4).
    let resolved_margin = {
        let auto_margin_size = Size {
            width: {
                let auto_margin_count = margin.left.is_none() as u8 + margin.right.is_none() as u8;
                if auto_margin_count > 0 && left.is_some() && right.is_some() {
                    free_space.width / auto_margin_count as f32
                } else {
                    0.0
                }
            },
            height: {
                let auto_margin_count = margin.top.is_none() as u8 + margin.bottom.is_none() as u8;
                if auto_margin_count > 0 && top.is_some() && bottom.is_some() {
                    free_space.height / auto_margin_count as f32
                } else {
                    0.0
                }
            },
        };

        Rect {
            left: margin.left.unwrap_or(auto_margin_size.width),
            right: margin.right.unwrap_or(auto_margin_size.width),
            top: margin.top.unwrap_or(auto_margin_size.height),
            bottom: margin.bottom.unwrap_or(auto_margin_size.height),
        }
    };

    // Determine flex-relative insets
    let (start_main, end_main) = if constants.is_row { (left, right) } else { (top, bottom) };
    let (start_cross, end_cross) = if constants.is_row { (top, bottom) } else { (left, right) };
    let main_axis_is_horizontal = constants.is_row;
    let cross_axis_is_horizontal = !constants.is_row;
    let main_is_rtl = main_axis_is_horizontal && constants.layout_direction.is_rtl();
    let cross_is_rtl = cross_axis_is_horizontal && constants.layout_direction.is_rtl();
    let main_axis_flex_start_reversed = constants.dir.is_reverse() ^ main_is_rtl;
    let cross_axis_flex_start_reversed = constants.is_wrap_reverse ^ cross_is_rtl;
    let main_start_scrollbar_offset = if main_is_rtl { constants.scrollbar_gutter.main(constants.dir) } else { 0.0 };
    let cross_start_scrollbar_offset = if cross_is_rtl { constants.scrollbar_gutter.cross(constants.dir) } else { 0.0 };
    let main_end_scrollbar_offset = if main_is_rtl { 0.0 } else { constants.scrollbar_gutter.main(constants.dir) };
    let cross_end_scrollbar_offset = if cross_is_rtl { 0.0 } else { constants.scrollbar_gutter.cross(constants.dir) };

    // Apply main-axis alignment
    // let free_main_space = free_space.main(constants.dir) - resolved_margin.main_axis_sum(constants.dir);
    let offset_main = if start_main.is_some() || end_main.is_some() {
        if main_is_rtl && end_main.is_some() {
            constants.container_size.main(constants.dir)
                - constants.border.main_end(constants.dir)
                - main_end_scrollbar_offset
                - final_size.main(constants.dir)
                - end_main.unwrap_or(0.0)
                - resolved_margin.main_end(constants.dir)
        } else if let Some(start) = start_main {
            start
                + constants.border.main_start(constants.dir)
                + main_start_scrollbar_offset
                + resolved_margin.main_start(constants.dir)
        } else {
            constants.container_size.main(constants.dir)
                - constants.border.main_end(constants.dir)
                - main_end_scrollbar_offset
                - final_size.main(constants.dir)
                - end_main.unwrap_or(0.0)
                - resolved_margin.main_end(constants.dir)
        }
    } else {
        // Stretch is an invalid value for justify_content in the flexbox algorithm, so we
        // treat it as if it wasn't set (and thus we default to FlexStart behaviour).
        //
        // The `safe` overflow-position keyword is intentionally NOT applied here, even when
        // the abs-positioned item would overflow the main axis: Chrome does not apply safe
        // fallback to `justify-content` on absolutely-positioned flex items (only the
        // cross-axis `align-self` does so). Matching the layout authority over a strict
        // spec read keeps gentest fixtures green; reconsider if Chromium changes behavior.
        // `start`/`end` are writing-mode relative (they flip for RTL but not for
        // reversed flex-directions), whereas `flex-start`/`flex-end` and the
        // distributed keywords' fallbacks are flex-relative.
        let start_position = match constants.justify_content.unwrap_or(JustifyContent::FLEX_START).keyword() {
            AlignContentKeyword::Start => !main_is_rtl,
            AlignContentKeyword::End => main_is_rtl,
            _ => true,
        };
        match (constants.justify_content.unwrap_or(JustifyContent::FLEX_START).keyword(), main_axis_flex_start_reversed)
        {
            (AlignContentKeyword::SpaceBetween, false)
            | (AlignContentKeyword::Stretch, false)
            | (AlignContentKeyword::FlexStart, false)
            | (AlignContentKeyword::FlexEnd, true) => {
                constants.content_box_inset.main_start(constants.dir) + resolved_margin.main_start(constants.dir)
            }
            (AlignContentKeyword::Start | AlignContentKeyword::End, _) => {
                if start_position {
                    constants.content_box_inset.main_start(constants.dir) + resolved_margin.main_start(constants.dir)
                } else {
                    constants.container_size.main(constants.dir)
                        - constants.content_box_inset.main_end(constants.dir)
                        - final_size.main(constants.dir)
                        - resolved_margin.main_end(constants.dir)
                }
            }
            (AlignContentKeyword::FlexEnd, false)
            | (AlignContentKeyword::FlexStart, true)
            | (AlignContentKeyword::Stretch, true)
            | (AlignContentKeyword::SpaceBetween, true) => {
                constants.container_size.main(constants.dir)
                    - constants.content_box_inset.main_end(constants.dir)
                    - final_size.main(constants.dir)
                    - resolved_margin.main_end(constants.dir)
            }
            (AlignContentKeyword::SpaceEvenly, _)
            | (AlignContentKeyword::SpaceAround, _)
            | (AlignContentKeyword::Center, _) => {
                (constants.container_size.main(constants.dir) + constants.content_box_inset.main_start(constants.dir)
                    - constants.content_box_inset.main_end(constants.dir)
                    - final_size.main(constants.dir)
                    + resolved_margin.main_start(constants.dir)
                    - resolved_margin.main_end(constants.dir))
                    / 2.0
            }
        }
    };

    // Apply cross-axis alignment
    // let free_cross_space = free_space.cross(constants.dir) - resolved_margin.cross_axis_sum(constants.dir);
    let offset_cross = if start_cross.is_some() || end_cross.is_some() {
        if cross_is_rtl && end_cross.is_some() {
            constants.container_size.cross(constants.dir)
                - constants.border.cross_end(constants.dir)
                - cross_end_scrollbar_offset
                - final_size.cross(constants.dir)
                - end_cross.unwrap_or(0.0)
                - resolved_margin.cross_end(constants.dir)
        } else if let Some(start) = start_cross {
            start
                + constants.border.cross_start(constants.dir)
                + cross_start_scrollbar_offset
                + resolved_margin.cross_start(constants.dir)
        } else {
            constants.container_size.cross(constants.dir)
                - constants.border.cross_end(constants.dir)
                - cross_end_scrollbar_offset
                - final_size.cross(constants.dir)
                - end_cross.unwrap_or(0.0)
                - resolved_margin.cross_end(constants.dir)
        }
    } else {
        let cross_overflows = final_size.cross(constants.dir) + resolved_margin.cross_axis_sum(constants.dir)
            > constants.container_size.cross(constants.dir) - constants.content_box_inset.cross_axis_sum(constants.dir);
        let cross_keyword = resolve_self_alignment_safety(align_self, cross_overflows);
        // `start`/`end` (and `baseline`, whose static-position fallback is `start`) are
        // writing-mode relative: they flip for RTL but not for `wrap-reverse`.
        // `flex-start`/`flex-end` and the `stretch` fallback are flex-relative.
        let start_position = match cross_keyword {
            AlignItemsKeyword::Start | AlignItemsKeyword::Baseline => !cross_is_rtl,
            AlignItemsKeyword::End => cross_is_rtl,
            _ => true,
        };
        match (cross_keyword, cross_axis_flex_start_reversed) {
            // Stretch alignment does not apply to absolutely positioned items
            // See "Example 3" at https://www.w3.org/TR/css-flexbox-1/#abspos-items
            // Note: Stretch should be FlexStart not Start when we support both
            (AlignItemsKeyword::Start | AlignItemsKeyword::End | AlignItemsKeyword::Baseline, _) => {
                if start_position {
                    constants.content_box_inset.cross_start(constants.dir) + resolved_margin.cross_start(constants.dir)
                } else {
                    constants.container_size.cross(constants.dir)
                        - constants.content_box_inset.cross_end(constants.dir)
                        - final_size.cross(constants.dir)
                        - resolved_margin.cross_end(constants.dir)
                }
            }
            (AlignItemsKeyword::Stretch | AlignItemsKeyword::FlexStart, false) | (AlignItemsKeyword::FlexEnd, true) => {
                constants.content_box_inset.cross_start(constants.dir) + resolved_margin.cross_start(constants.dir)
            }
            (AlignItemsKeyword::Stretch | AlignItemsKeyword::FlexStart, true) | (AlignItemsKeyword::FlexEnd, false) => {
                constants.container_size.cross(constants.dir)
                    - constants.content_box_inset.cross_end(constants.dir)
                    - final_size.cross(constants.dir)
                    - resolved_margin.cross_end(constants.dir)
            }
            (AlignItemsKeyword::Center, _) => {
                (constants.container_size.cross(constants.dir) + constants.content_box_inset.cross_start(constants.dir)
                    - constants.content_box_inset.cross_end(constants.dir)
                    - final_size.cross(constants.dir)
                    + resolved_margin.cross_start(constants.dir)
                    - resolved_margin.cross_end(constants.dir))
                    / 2.0
            }
            // SelfStart/SelfEnd are resolved to Start/End against the item's own direction
            // where `align_self` is read above.
            (AlignItemsKeyword::SelfStart | AlignItemsKeyword::SelfEnd, _) => unreachable!(),
        }
    };

    let location = match constants.is_row {
        true => Point { x: offset_main, y: offset_cross },
        false => Point { x: offset_cross, y: offset_main },
    };
    let scrollbar_size = Size {
        width: if overflow.y == Overflow::Scroll { scrollbar_width } else { 0.0 },
        height: if overflow.x == Overflow::Scroll { scrollbar_width } else { 0.0 },
    };
    tree.set_unrounded_layout(
        child,
        &Layout {
            order: order as u32,
            size: final_size,
            #[cfg(feature = "content_size")]
            scrollable_overflow_rect: layout_output.scrollable_overflow_rect,
            scrollbar_size,
            location,
            padding,
            border,
            margin: resolved_margin,
        },
    );

    #[cfg(feature = "content_size")]
    {
        // Location is measured from the scroll origin (the inline-start edge: right side in RTL)
        let absolute_area_offset = Point {
            x: constants.border.left
                + if constants.layout_direction.is_rtl() { constants.scrollbar_gutter.x } else { 0.0 },
            y: constants.border.top,
        };
        let relative_location =
            Point { x: location.x - absolute_area_offset.x, y: location.y - absolute_area_offset.y };
        let contribution_location = if constants.layout_direction.is_rtl() {
            Point { x: inset_relative_size.width - relative_location.x - final_size.width, y: relative_location.y }
        } else {
            relative_location
        };
        *overflow_rect = overflow_rect.union(compute_scrollable_overflow_contribution(
            contribution_location,
            final_size,
            layout_output.scrollable_overflow_rect,
            overflow,
            contain,
            constants.is_scroll_container,
        ));
    }
}
