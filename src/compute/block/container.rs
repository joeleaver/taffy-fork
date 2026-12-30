//! The block container's own sizing, before and after its children are laid out.
//!
//! RINCH (#3177): `compute_block_layout` and `compute_inner` are on the recursion path, so they
//! are thin spines: what they find from the container's style before laying out its children,
//! and what they do with its children's layout after, are in these helpers, which return before
//! the recursive calls. Only what is live across the calls ([`InnerSetup`], [`FlowContainer`])
//! stays in the spines' frames.
mod output;

use super::in_flow::FlowContainer;
use super::{generate_item_list, BlockContext, BlockItem};
use crate::compute::common::sizing_keyword::with_own_stretch;
use crate::geometry::{Line, Rect, Size};
use crate::style::{
    AlignContent, AvailableSpace, CoreStyle, LengthPercentage, LengthPercentageAuto, Overflow, Position,
};
use crate::tree::{LayoutInput, LayoutOutput, RunMode, SizingMode};
use crate::tree::{LayoutPartialTreeExt, NodeId};
use crate::util::sys::Vec;
use crate::util::MaybeMath;
use crate::util::{MaybeResolve, ResolveOrZero};
use crate::{BlockContainerStyle, BoxSizing, Contain, Direction, LayoutBlockContainer, RequestedAxis, TextAlign};
#[cfg(feature = "content_size")]
pub(super) use output::scrollable_overflow;
pub(super) use output::{
    commit_item_layouts, inner_output, lay_out_absolute_children, perform_hidden_layout_on_hidden_children,
};

/// The container's known dimensions from its style, and what `compute_block_layout` needs
/// from its style after laying it out
pub(super) struct BlockSizing {
    /// The container's known dimensions, from the input and its style
    pub(super) known_dimensions: Size<Option<f32>>,
    /// Whether the container establishes a new block formatting context
    pub(super) establishes_new_bfc: bool,
    /// The container's `contain`
    pub(super) contain: Contain,
}

/// The container's known dimensions from its style (see [`BlockSizing`]), or its layout if the
/// question is answered from them
#[inline(never)]
pub(super) fn resolve_block_sizing(
    tree: &mut impl LayoutBlockContainer,
    node_id: NodeId,
    inputs: &LayoutInput,
) -> Result<BlockSizing, LayoutOutput> {
    let LayoutInput { known_dimensions, parent_size, run_mode, .. } = *inputs;
    let style = tree.get_block_container_style(node_id);

    // Pull these out earlier to avoid borrowing issues
    let overflow = style.overflow();
    let is_scroll_container = overflow.x.is_scroll_container() || overflow.y.is_scroll_container();
    let contain = style.contain();
    // css-align-3 §5.1.1: a non-`normal` `align-content` makes a block container establish an
    // independent formatting context. <https://drafts.csswg.org/css-align-3/#distribution-block>
    // Layout and paint containment also establish an independent formatting context.
    // <https://drafts.csswg.org/css-contain-2/#containment-layout>
    let establishes_new_bfc =
        is_scroll_container || style.align_content().is_some() || contain.establishes_independent_formatting_context();
    let aspect_ratio = style.aspect_ratio();
    let padding = style.padding().resolve_or_zero(parent_size.width, |val, basis| tree.calc(val, basis));
    let border = style.border().resolve_or_zero(parent_size.width, |val, basis| tree.calc(val, basis));
    let padding_border_size = (padding + border).sum_axes();
    let box_sizing_adjustment =
        if style.box_sizing() == BoxSizing::ContentBox { padding_border_size } else { Size::ZERO };

    let min_size = style
        .min_size()
        .maybe_resolve(parent_size, |val, basis| tree.calc(val, basis))
        .maybe_transfer_aspect_ratio(
            style.size().maybe_resolve(parent_size, |val, basis| tree.calc(val, basis)),
            aspect_ratio,
        )
        .maybe_add(box_sizing_adjustment);
    let max_size = style
        .max_size()
        .maybe_resolve(parent_size, |val, basis| tree.calc(val, basis))
        .maybe_transfer_aspect_ratio(
            style.size().maybe_resolve(parent_size, |val, basis| tree.calc(val, basis)),
            aspect_ratio,
        )
        .maybe_add(box_sizing_adjustment);
    // RINCH (rinch #1275): a `stretch` min or max size fills the containing block
    let (min_size, max_size) =
        with_own_stretch((min_size, max_size), &style, inputs, &|val, basis| tree.calc(val, basis));
    let style_ratio_floor = style.ratio_height_is_content_floor();
    let style_height_is_auto =
        style.size().height.maybe_resolve(parent_size.height, |val, basis| tree.calc(val, basis)).is_none();
    let clamped_style_size = if inputs.sizing_mode == SizingMode::InherentSize {
        style
            .size()
            .maybe_resolve(parent_size, |val, basis| tree.calc(val, basis))
            .maybe_apply_aspect_ratio_except_floor(aspect_ratio, style.ratio_height_is_content_floor())
            .maybe_add(box_sizing_adjustment)
            .maybe_clamp(min_size, max_size)
    } else {
        Size::NONE
    };

    drop(style);

    // If both min and max in a given axis are set and max <= min then this determines the size in that axis
    let min_max_definite_size = min_size.zip_map(max_size, |min, max| match (min, max) {
        (Some(min), Some(max)) if max <= min => Some(min),
        _ => None,
    });

    // RINCH (#1562): a known height that is the ratio's from the known width is definite, but
    // only a floor under the content of a box whose ratio height is one: it is laid out (in
    // `compute_inner`) rather than answered from the known size.
    let known_dimensions = if style_ratio_floor
        && style_height_is_auto
        && known_dimensions.height_is_ratio_of_width(aspect_ratio, box_sizing_adjustment)
    {
        Size { width: known_dimensions.width, height: None }
    } else {
        known_dimensions
    };
    let styled_based_known_dimensions =
        known_dimensions.or(min_max_definite_size).or(clamped_style_size).maybe_max(padding_border_size);

    // Short-circuit layout if the container's size is fully determined by the container's size and the run mode
    // is ComputeSize (and thus the container's size is all that we're interested in)
    if run_mode == RunMode::ComputeSize {
        if let Size { width: Some(width), height: Some(height) } = styled_based_known_dimensions {
            return Err(LayoutOutput::from_outer_size(Size { width, height }));
        }

        // We can also short-circuit if the width is known and only the width has been requested.
        if inputs.axis == RequestedAxis::Horizontal {
            if let Some(width) = styled_based_known_dimensions.width {
                return Err(LayoutOutput::from_outer_size(Size { width, height: 0.0 }));
            }
        }
    }

    Ok(BlockSizing { known_dimensions: styled_based_known_dimensions, establishes_new_bfc, contain })
}

/// What `compute_inner` finds from the container's style before laying out its children, and
/// keeps for after
pub(super) struct InnerSetup {
    /// The container's children
    pub(super) items: Vec<BlockItem>,
    /// The container's known dimensions, with a size transferred through its aspect ratio
    pub(super) known_dimensions: Size<Option<f32>>,
    /// The container's padding, border and scrollbar gutter
    pub(super) content_box_inset: Rect<f32>,
    /// The container's minimum size
    min_size: Size<Option<f32>>,
    /// The container's maximum size
    max_size: Size<Option<f32>>,
    /// The sum of the container's padding and border
    padding_border_size: Size<f32>,
    /// What `box-sizing` adds to the container's style sizes
    box_sizing_adjustment: Size<f32>,
    /// The container's aspect ratio
    aspect_ratio: Option<f32>,
    /// Whether a height from the container's aspect ratio is only a floor under its content
    ratio_height_is_content_floor: bool,
    /// The height from the container's aspect ratio that is only a floor under its content
    ratio_height_floor: Option<f32>,
    /// The height the children's percentages resolve against, as first found
    container_content_box_height: Option<f32>,
    /// The container's own definite height that its children's percentages resolve against
    percentage_basis_height: Option<f32>,
    /// The container's style height
    size_height: Option<f32>,
    /// The container's `padding`
    raw_padding: Rect<LengthPercentage>,
    /// The container's `border`
    raw_border: Rect<LengthPercentage>,
    /// The container's top margin
    raw_margin_top: LengthPercentageAuto,
    /// The container's bottom margin
    raw_margin_bottom: LengthPercentageAuto,
    /// The container's padding, resolved against the containing block's width
    #[cfg(feature = "content_size")]
    resolved_padding: Rect<f32>,
    /// The container's border, resolved against the containing block's width
    resolved_border: Rect<f32>,
    /// The container's scrollbar gutters
    scrollbar_gutter: Rect<f32>,
    /// The container's direction
    pub(super) direction: Direction,
    /// Whether the container is a scroll container
    #[cfg_attr(not(feature = "content_size"), allow(dead_code))]
    is_scroll_container: bool,
    /// Whether the container establishes a new block formatting context
    #[cfg_attr(not(feature = "float_layout"), allow(dead_code))]
    establishes_new_bfc: bool,
    /// Whether the container's own top and bottom margins collapse with its children's
    own_margins_collapse_with_children: Line<bool>,
    /// RINCH (rinch #3824): which of an in-flow child's top and bottom margins a `stretch`
    /// height, min or max height leaves out of its room (`FlowContainer`)
    stretch_ignores_child_margins: Line<bool>,
    /// Whether the container's style keeps margins from collapsing through it
    has_styles_preventing_being_collapsed_through: bool,
    /// The container's `text-align`
    text_align: TextAlign,
    /// The container's `align-content`
    align_content: Option<AlignContent>,
}

/// What `compute_inner` finds from the container's style before laying out its children
#[inline(never)]
pub(super) fn inner_setup(
    tree: &mut impl LayoutBlockContainer,
    node_id: NodeId,
    inputs: &LayoutInput,
    block_ctx: &mut BlockContext<'_>,
) -> InnerSetup {
    let LayoutInput { known_dimensions, parent_size, vertical_margins_are_collapsible, .. } = *inputs;

    let style = tree.get_block_container_style(node_id);
    let raw_padding = style.padding();
    let raw_border = style.border();
    let raw_margin = style.margin();
    let aspect_ratio = style.aspect_ratio();
    let padding = raw_padding.resolve_or_zero(parent_size.width, |val, basis| tree.calc(val, basis));
    let border = raw_border.resolve_or_zero(parent_size.width, |val, basis| tree.calc(val, basis));
    let direction = style.direction();

    // Scrollbar gutters are reserved when the `overflow` property is set to `Overflow::Scroll`.
    // However, the axis are switched (transposed) because a node that scrolls vertically needs
    // *horizontal* space to be reserved for a scrollbar
    let scrollbar_gutter = {
        let offsets = style.overflow().transpose().map(|overflow| match overflow {
            Overflow::Scroll => style.scrollbar_width(),
            _ => 0.0,
        });
        match direction {
            Direction::Ltr => Rect { top: 0.0, left: 0.0, right: offsets.x, bottom: offsets.y },
            Direction::Rtl => Rect { top: 0.0, left: offsets.x, right: 0.0, bottom: offsets.y },
        }
    };
    let padding_border = padding + border;
    let padding_border_size = padding_border.sum_axes();
    let content_box_inset = padding_border + scrollbar_gutter;

    // Apply content box inset
    #[cfg(feature = "float_layout")]
    block_ctx.apply_content_box_inset([content_box_inset.left, content_box_inset.right]);

    let box_sizing_adjustment =
        if style.box_sizing() == BoxSizing::ContentBox { padding_border_size } else { Size::ZERO };
    let size = style
        .size()
        .maybe_resolve(parent_size, |val, basis| tree.calc(val, basis))
        .maybe_apply_aspect_ratio(aspect_ratio)
        .maybe_add(box_sizing_adjustment);
    let min_size = style
        .min_size()
        .maybe_resolve(parent_size, |val, basis| tree.calc(val, basis))
        .maybe_transfer_aspect_ratio(
            style.size().maybe_resolve(parent_size, |val, basis| tree.calc(val, basis)),
            aspect_ratio,
        )
        .maybe_add(box_sizing_adjustment);
    let max_size = style
        .max_size()
        .maybe_resolve(parent_size, |val, basis| tree.calc(val, basis))
        .maybe_transfer_aspect_ratio(
            style.size().maybe_resolve(parent_size, |val, basis| tree.calc(val, basis)),
            aspect_ratio,
        )
        .maybe_add(box_sizing_adjustment);
    // RINCH (rinch #1275): a `stretch` min or max size fills the containing block
    let (min_size, max_size) =
        with_own_stretch((min_size, max_size), &style, inputs, &|val, basis| tree.calc(val, basis));

    // css-sizing-4: a definite size in one axis transfers through `aspect-ratio`
    // to make the other definite. Deriving it from `known_dimensions` self-gates
    // the transfer — a block parent fills an axis only when it's a real
    // constraint (e.g. the stretched width at final layout) and leaves it None
    // while probing intrinsic sizes, so measure passes stay content-based. Only a
    // newly-filled axis is adopted (and clamped); an incoming known size is left
    // as the parent resolved it (re-clamping would undo padding/border overrides).
    //
    // RINCH (#1562): a height that is only a floor under the content
    // (`ratio_height_is_content_floor`) is not adopted here; it is applied below, once the
    // content height is known.
    let ratio_height_is_content_floor = style.ratio_height_is_content_floor();
    let known_dimensions = if aspect_ratio.is_none() {
        known_dimensions
    } else {
        // RINCH (rinch #3944): the ratio is of the `box-sizing` box, and a known size is the
        // border box's
        let derived = known_dimensions
            .maybe_sub(box_sizing_adjustment)
            .maybe_max(Size::ZERO)
            .maybe_apply_aspect_ratio_except_floor(aspect_ratio, ratio_height_is_content_floor)
            .maybe_add(box_sizing_adjustment)
            .maybe_clamp(min_size, max_size);
        Size { width: known_dimensions.width.or(derived.width), height: known_dimensions.height.or(derived.height) }
    };
    // The floor from a known width is still the height children's percentages resolve against:
    // css-sizing-4 §5.1 treats the ratio-dependent size as definite.
    let floor_from_known_width = match (known_dimensions, aspect_ratio) {
        (Size { width: Some(width), height: None }, Some(ratio)) if ratio_height_is_content_floor => {
            Some((width - box_sizing_adjustment.width).max(0.0) / ratio + box_sizing_adjustment.height)
                .maybe_clamp(min_size.height, max_size.height)
        }
        _ => None,
    };
    let percentage_basis_dimensions = Size {
        width: known_dimensions.width,
        height: known_dimensions
            .height
            .filter(|_| inputs.known_dimensions_are_definite.height)
            .or(floor_from_known_width),
    };
    let container_content_box_size = percentage_basis_dimensions.maybe_sub(content_box_inset.sum_axes());

    let overflow = style.overflow();
    let is_scroll_container = overflow.x.is_scroll_container() || overflow.y.is_scroll_container();
    let establishes_new_bfc = is_scroll_container
        || style.align_content().is_some()
        || style.contain().establishes_independent_formatting_context();

    // Determine margin collapsing behaviour
    let own_margins_collapse_with_children = Line {
        start: vertical_margins_are_collapsible.start
            && !establishes_new_bfc
            && style.position() == Position::Relative
            && padding.top == 0.0
            && border.top == 0.0,
        end: vertical_margins_are_collapsible.end
            && !establishes_new_bfc
            && style.position() == Position::Relative
            && padding.bottom == 0.0
            && border.bottom == 0.0
            && size.height.is_none(),
    };
    // RINCH (rinch #3824): a child's margin at an edge where the container has no padding or
    // border, in a container that is not a formatting context root, is not taken out of the room
    // a block-axis `stretch` fills, whether or not it collapses there: Chrome 159 gives a
    // `margin: 10px 0; min-height: stretch` child of a 300px block 300, of a block with a top
    // border 290 and of a `flow-root` 280. The container's own height does not matter.
    let stretch_ignores_child_margins = Line {
        start: own_margins_collapse_with_children.start,
        end: vertical_margins_are_collapsible.end
            && !establishes_new_bfc
            && style.position() == Position::Relative
            && padding.bottom == 0.0
            && border.bottom == 0.0,
    };
    let has_styles_preventing_being_collapsed_through = !style.is_block()
        || block_ctx.is_bfc_root()
        || establishes_new_bfc
        || style.position() == Position::Absolute
        || padding.top > 0.0
        || padding.bottom > 0.0
        || border.top > 0.0
        || border.bottom > 0.0
        || matches!(size.height, Some(h) if h > 0.0)
        || matches!(min_size.height, Some(h) if h > 0.0);

    let text_align = style.text_align();
    let align_content = style.align_content();
    drop(style);

    // 1. Generate items
    let items = generate_item_list(tree, node_id, container_content_box_size);

    InnerSetup {
        items,
        known_dimensions,
        content_box_inset,
        min_size,
        max_size,
        padding_border_size,
        box_sizing_adjustment,
        aspect_ratio,
        ratio_height_is_content_floor,
        ratio_height_floor: None,
        container_content_box_height: container_content_box_size.height,
        percentage_basis_height: percentage_basis_dimensions.height,
        size_height: size.height,
        raw_padding,
        raw_border,
        raw_margin_top: raw_margin.top,
        raw_margin_bottom: raw_margin.bottom,
        #[cfg(feature = "content_size")]
        resolved_padding: Rect::ZERO,
        resolved_border: Rect::ZERO,
        scrollbar_gutter,
        direction,
        is_scroll_container,
        establishes_new_bfc,
        own_margins_collapse_with_children,
        stretch_ignores_child_margins,
        has_styles_preventing_being_collapsed_through,
        text_align,
        align_content,
    }
}

/// The container's content-based border-box width, clamped by its min and max widths
///
/// RINCH (rinch #3623): `#[inline(never)]`: it lays children out and has one caller, the spine,
/// which would carry its frame on every level if it were inlined (`compute`'s "stack per level").
#[inline(never)]
pub(super) fn content_based_outer_width(
    tree: &mut impl LayoutBlockContainer,
    setup: &InnerSetup,
    available_width: AvailableSpace,
) -> f32 {
    let inset = setup.content_box_inset.horizontal_axis_sum();
    let intrinsic_width =
        super::determine_content_based_container_width(tree, &setup.items, available_width.maybe_sub(inset)) + inset;
    intrinsic_width
        .maybe_clamp(setup.min_size.width, setup.max_size.width)
        .maybe_max(Some(setup.padding_border_size.width))
}

/// What the container's in-flow children are laid out against, once its width is known, or its
/// layout if the question is answered by then
#[inline(never)]
pub(super) fn flow_container(
    tree: &mut impl LayoutBlockContainer,
    node_id: NodeId,
    inputs: &LayoutInput,
    setup: &mut InnerSetup,
    container_outer_width: f32,
) -> Result<FlowContainer, LayoutOutput> {
    let LayoutInput { parent_size, run_mode, .. } = *inputs;
    let known_dimensions = setup.known_dimensions;
    let content_box_inset = setup.content_box_inset;
    let box_sizing_adjustment = setup.box_sizing_adjustment;

    // RINCH (#1570): a height not known by now, on a box with a ratio, comes through the ratio
    // from the width just resolved, which may have come from the content (an inline-block, an
    // absolutely positioned or floated box, any shrink-to-fit width); css-sizing-4 §2. It was
    // derived only from a known width above, so a shrink-to-fit box took its content's height.
    // The ratio is of the `box-sizing` box. It is the height outright, or (#1562) a floor under
    // the content's height, applied with the final height below.
    let ratio_height = match (known_dimensions.height, setup.aspect_ratio) {
        (None, Some(ratio)) => Some(
            ((container_outer_width - box_sizing_adjustment.width).max(0.0) / ratio + box_sizing_adjustment.height)
                .maybe_clamp(setup.min_size.height, setup.max_size.height),
        ),
        _ => None,
    };
    setup.known_dimensions = Size {
        width: known_dimensions.width,
        height: known_dimensions.height.or(ratio_height.filter(|_| !setup.ratio_height_is_content_floor)),
    };
    setup.ratio_height_floor = ratio_height.filter(|_| setup.ratio_height_is_content_floor);
    let known_dimensions = setup.known_dimensions;

    // Short-circuit if computing size and both dimensions known
    if let (RunMode::ComputeSize, Some(container_outer_height)) = (run_mode, known_dimensions.height) {
        return Err(LayoutOutput::from_outer_size(Size {
            width: container_outer_width,
            height: container_outer_height,
        }));
    }

    // We can also short-circuit if the width is known and only the width has been requested.
    if run_mode == RunMode::ComputeSize && inputs.axis == RequestedAxis::Horizontal {
        return Err(LayoutOutput::from_outer_size(Size { width: container_outer_width, height: 0.0 }));
    }

    // RINCH: a block whose width came from its content (a float or another fit-content box)
    // lays its children out against that width: their percentages resolve against it, as
    // they resolve against any containing block's width (CSS 2.2 §10.2). They were read with
    // no width to resolve against, as they must be while the content is measured; read again
    // with it. Without this a `width: 75%` child of an auto-width float stretched to the
    // float's whole width (Chrome 156: 75% of it).
    if known_dimensions.width.is_none() {
        let inner_width = (container_outer_width - content_box_inset.horizontal_axis_sum()).max(0.0);
        setup.items = generate_item_list(
            tree,
            node_id,
            Size { width: Some(inner_width), height: setup.container_content_box_height },
        );
    }

    let container_percentage_resolution_height =
        setup.percentage_basis_height.or(setup.size_height.maybe_max(setup.min_size.height));

    // 3. Perform final item layout and return content height
    //
    // Percentage padding and borders resolve against the *containing block's* width
    // (`parent_size`), not the box's own width. These only differ when the box has a
    // non-stretch width. Fall back to the box's own width when the parent size is
    // unknown (e.g. at the root of the layout tree).
    let percentage_resolution_width = parent_size.width.unwrap_or(container_outer_width);
    let resolved_padding =
        setup.raw_padding.resolve_or_zero(Some(percentage_resolution_width), |val, basis| tree.calc(val, basis));
    let resolved_border =
        setup.raw_border.resolve_or_zero(Some(percentage_resolution_width), |val, basis| tree.calc(val, basis));
    let resolved_content_box_inset = resolved_padding + resolved_border + setup.scrollbar_gutter;
    #[cfg(feature = "content_size")]
    {
        setup.resolved_padding = resolved_padding;
    }
    setup.resolved_border = resolved_border;

    // Resolve container_inner_width for sizing child nodes using initial content_box_inset
    let container_inner_width = container_outer_width - resolved_content_box_inset.horizontal_axis_sum();
    let container_percentage_resolution_height =
        container_percentage_resolution_height.maybe_sub(resolved_content_box_inset.vertical_axis_sum());
    let parent_size = Size { width: Some(container_inner_width), height: container_percentage_resolution_height };
    // Vertical available space in block flow is indefinite, NOT a min-content
    // constraint: MaxContent is taffy's representation of "indefinite".
    // Passing MinContent here made every descendant grid believe it was being
    // sized under a min-content constraint, in which the maximize-tracks step
    // has zero free space — so auto rows containing only scroll-container
    // items (overflow != visible, automatic minimum size = 0) collapsed to
    // zero height. Browsers size such rows to the item's content.
    let available_space =
        Size { width: AvailableSpace::Definite(container_inner_width), height: AvailableSpace::MaxContent };

    Ok(FlowContainer {
        run_mode,
        container_outer_width,
        container_inner_width,
        container_percentage_resolution_height,
        parent_size,
        available_space,
        content_box_inset,
        resolved_content_box_inset,
        #[cfg(feature = "content_size")]
        resolved_border,
        text_align: setup.text_align,
        direction: setup.direction,
        own_margins_collapse_with_children: setup.own_margins_collapse_with_children,
        stretch_ignores_child_margins: setup.stretch_ignores_child_margins,
        #[cfg(feature = "content_size")]
        is_scroll_container: setup.is_scroll_container,
    })
}
