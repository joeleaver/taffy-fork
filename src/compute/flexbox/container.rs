//! The flex container's own sizing, before its items are laid out: its known dimensions from its
//! styles, the short cuts that answer a size question without laying anything out, and the width
//! a container whose items' percentages resolve against it takes from its content.
//!
//! RINCH (#3177): split out of [`compute_flexbox_layout`](super::compute_flexbox_layout) so that
//! the locals of this work are not part of that function's frame, which is on the stack for every
//! nesting level while the items are laid out.
use crate::compute::common::sizing_keyword::with_own_stretch;
use crate::geometry::Size;
use crate::style::{AvailableSpace, Contain, CoreStyle, FlexboxContainerStyle, FlexboxItemStyle, Position};
use crate::tree::{
    LayoutFlexboxContainer, LayoutInput, LayoutOutput, LayoutPartialTreeExt, NodeId, RunMode, SizingMode,
};
use crate::util::debug::debug_log;
use crate::util::sys::{f32_max, f32_min};
use crate::util::MaybeMath;
use crate::util::{MaybeResolve, ResolveOrZero};
use crate::{BoxGenerationMode, BoxSizing, RequestedAxis};

/// The container's known dimensions and the facts about it that its layout needs, found from
/// its styles by [`resolve_container_sizing`]
pub(super) struct ContainerSizing {
    /// The container's known dimensions: those it was handed, or else those its own styles give
    pub(super) known_dimensions: Size<Option<f32>>,
    /// Whether each known dimension is definite
    pub(super) known_dimensions_are_definite: Size<bool>,
    /// The container's `contain` style
    pub(super) contain: Contain,
    /// Whether the container's width is to be found from its content first
    /// ([`width_from_content`])
    pub(super) width_from_content: bool,
}

/// The container's known dimensions from the inputs and its own styles, or its layout output if
/// that answers the question asked without laying out its items.
#[inline(never)]
pub(super) fn resolve_container_sizing(
    tree: &impl LayoutFlexboxContainer,
    node: NodeId,
    inputs: LayoutInput,
) -> Result<ContainerSizing, LayoutOutput> {
    let LayoutInput { known_dimensions, parent_size, run_mode, .. } = inputs;
    let style = tree.get_flexbox_container_style(node);

    // Pull these out earlier to avoid borrowing issues
    let contain = style.contain();
    let aspect_ratio = style.aspect_ratio();
    let padding = style.padding().resolve_or_zero(parent_size.width, |val, basis| tree.calc(val, basis));
    let border = style.border().resolve_or_zero(parent_size.width, |val, basis| tree.calc(val, basis));
    let padding_border_sum = padding.sum_axes() + border.sum_axes();
    let box_sizing_adjustment =
        if style.box_sizing() == BoxSizing::ContentBox { padding_border_sum } else { Size::ZERO };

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
    let (min_size, max_size) = with_own_stretch(
        (min_size, max_size),
        (style.min_size(), style.max_size()),
        parent_size,
        style.margin().resolve_or_zero(parent_size.width, |val, basis| tree.calc(val, basis)).sum_axes(),
    );
    let clamped_style_size = if inputs.sizing_mode == SizingMode::InherentSize {
        style
            .size()
            .maybe_resolve(parent_size, |val, basis| tree.calc(val, basis))
            .maybe_apply_aspect_ratio(aspect_ratio)
            .maybe_add(box_sizing_adjustment)
            .maybe_clamp(min_size, max_size)
    } else {
        Size::NONE
    };

    // If both min and max in a given axis are set and max <= min then this determines the size in that axis
    let min_max_definite_size = min_size.zip_map(max_size, |min, max| match (min, max) {
        (Some(min), Some(max)) if max <= min => Some(min),
        _ => None,
    });

    // The size of the container should be floored by the padding and border
    let styled_based_known_dimensions =
        known_dimensions.or(min_max_definite_size.or(clamped_style_size).maybe_max(padding_border_sum));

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

    // Short-circuit layout if the container's size is fully determined by the container's size and the run mode
    // is ComputeSize (and thus the container's size is all that we're interested in)
    if run_mode == RunMode::ComputeSize {
        if let Size { width: Some(width), height: Some(height) } = styled_based_known_dimensions {
            return Err(LayoutOutput::from_outer_size(Size { width, height }));
        }
    }

    debug_log!("FLEX:", dbg:style.flex_direction());
    drop(style);

    // Normalize the definiteness flags: they only apply to dimensions which were passed in as known
    // by the parent. Dimensions resolved from the node's own style are always definite.
    let known_dimensions_are_definite = inputs
        .known_dimensions_are_definite
        .zip_map(known_dimensions, |is_definite, known_dimension| is_definite || known_dimension.is_none());

    // RINCH (#2392): a container whose width comes from its content (a float, a grid item
    // aligned to its start, ...) sizes itself with its items' percentages behaving as `auto`
    // (css-sizing-3 §5.2.1 "cyclic percentage contribution"), and then lays them out with those
    // percentages resolved against that width, which is definite (css-sizing-3 §4.2: a size
    // resolved by fit-content sizing against definite room). The items saw no width at all, so
    // a `width: 50%` took its content's width. Size the width first, then lay out at it; only
    // when something depends on it, and not for a question about the width alone. (Its flag
    // above is already definite: the parent handed it no width.)
    let width_from_content = styled_based_known_dimensions.width.is_none()
        && !(run_mode == RunMode::ComputeSize && inputs.axis == RequestedAxis::Horizontal)
        && percentages_resolve_against_width(tree, node);

    Ok(ContainerSizing {
        known_dimensions: styled_based_known_dimensions,
        known_dimensions_are_definite,
        contain,
        width_from_content,
    })
}

/// The width of a container that sizes its width from its content, for laying out its items with
/// their percentages resolved against it (RINCH #2392, see [`resolve_container_sizing`]).
#[inline(never)]
pub(super) fn width_from_content(tree: &mut impl LayoutFlexboxContainer, node: NodeId, inputs: LayoutInput) -> f32 {
    // The width from the container's min- and max-content widths, asked through the cache
    // (a width-only question skips this branch, so it does not recurse): each is one entry
    // whatever the room, where a full flex pass at the room laid every item out again at
    // each nesting level, and nested floats grew threefold per level (review of rinch #2611).
    let mut intrinsic = |space: AvailableSpace| {
        tree.compute_child_layout(
            node,
            LayoutInput {
                run_mode: RunMode::ComputeSize,
                axis: RequestedAxis::Horizontal,
                available_space: Size { width: space, ..inputs.available_space },
                ..inputs
            },
        )
        .size
        .width
    };
    match inputs.available_space.width {
        AvailableSpace::MinContent => intrinsic(AvailableSpace::MinContent),
        AvailableSpace::MaxContent => intrinsic(AvailableSpace::MaxContent),
        // `min(max-content, max(min-content, room))` (css-sizing-3 §5.2), as
        // `fit_content_main_size` gives a row and the items' fit give a column.
        AvailableSpace::Definite(room) => {
            let max_content = intrinsic(AvailableSpace::MaxContent);
            if max_content <= room {
                max_content
            } else {
                f32_min(max_content, f32_max(intrinsic(AvailableSpace::MinContent), room))
            }
        }
    }
}

/// Whether laying out `node`'s in-flow items depends on its content-box width through a
/// percentage the flex algorithm resolves itself: an item's width, min or max width, flex basis (a
/// row's) or margin (any side resolves against the width, css-box-4 §3), or the container's own
/// column gap. Not an item's percentage padding: the item resolves that against the size it is
/// handed, and its cache, keyed without that size, answers the second layout with the first's
/// (padding 0).
fn percentages_resolve_against_width(tree: &impl LayoutFlexboxContainer, node: NodeId) -> bool {
    let (is_row, gap) = {
        let style = tree.get_flexbox_container_style(node);
        (style.flex_direction().is_row(), style.gap().width)
    };
    if gap.into_raw().uses_percentage() {
        return true;
    }
    tree.child_ids(node).any(|child| {
        let style = tree.get_flexbox_child_style(child);
        if style.position() == Position::Absolute || style.box_generation_mode() == BoxGenerationMode::None {
            return false;
        }
        let margin = style.margin();
        style.size().width.into_raw().uses_percentage()
            || style.min_size().width.into_raw().uses_percentage()
            || style.max_size().width.into_raw().uses_percentage()
            || (is_row && style.flex_basis().into_raw().uses_percentage())
            || [margin.left, margin.right, margin.top, margin.bottom].iter().any(|m| m.into_raw().uses_percentage())
    })
}
