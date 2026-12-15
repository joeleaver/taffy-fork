//! What the block container does with its children's layout after laying them out: its
//! output (height, `align-content`, margins), committing their layouts, its absolutely
//! positioned and hidden children, and its scrollable overflow.
use super::InnerSetup;
use crate::compute::block::in_flow::{FlowContainer, FlowOutput};
use crate::compute::block::{perform_absolute_layout_on_absolute_children, BlockContext, BlockItem};
use crate::compute::common::alignment::{apply_alignment_fallback, compute_alignment_offset};
#[cfg(feature = "content_size")]
use crate::compute::common::scrollable_overflow::compute_scrollable_overflow_contribution;
use crate::geometry::{Line, Point, Rect, Size};
use crate::style::{CoreStyle, Position};
use crate::style_helpers::TaffyMaxContent;
use crate::tree::{Baselines, CollapsibleMarginSet, Layout, LayoutOutput, SizingMode};
use crate::tree::{LayoutPartialTreeExt, NodeId};
use crate::util::{MaybeMath, ResolveOrZero};
use crate::{BoxGenerationMode, LayoutBlockContainer};

/// The container's layout output once its in-flow children are laid out, with its final size
/// and in-flow scrollable overflow: its height, `align-content`, and its margins
#[inline(never)]
pub(in crate::compute::block) fn inner_output(
    tree: &impl LayoutBlockContainer,
    parent_size: Size<Option<f32>>,
    setup: &mut InnerSetup,
    c: &FlowContainer,
    flow: FlowOutput,
    block_ctx: &mut BlockContext<'_>,
) -> (LayoutOutput, Rect<f32>) {
    #[cfg(not(feature = "float_layout"))]
    let _ = &block_ctx;
    #[cfg_attr(not(feature = "content_size"), allow(unused_mut))]
    let FlowOutput {
        mut inflow_overflow_rect,
        mut intrinsic_outer_height,
        first_child_top_margin_set,
        last_child_bottom_margin_set,
        mut first_baseline,
    } = flow;
    let container_outer_width = c.container_outer_width;
    let resolved_content_box_inset = c.resolved_content_box_inset;
    let own_margins_collapse_with_children = setup.own_margins_collapse_with_children;
    let min_size = setup.min_size;
    let max_size = setup.max_size;

    // Root BFCs contain floats: the content box grows to the bottom of their margin boxes, and
    // the bottom padding, border and scrollbar gutter go below that (CSS 2.2 §10.6.7)
    #[cfg(feature = "float_layout")]
    if block_ctx.is_bfc_root() || setup.establishes_new_bfc {
        intrinsic_outer_height = intrinsic_outer_height
            .max(block_ctx.floated_content_height_contribution() + resolved_content_box_inset.bottom);
    }

    let container_outer_height = setup
        .known_dimensions
        .height
        .unwrap_or(
            intrinsic_outer_height.maybe_max(setup.ratio_height_floor).maybe_clamp(min_size.height, max_size.height),
        )
        .maybe_max(Some(setup.padding_border_size.height));
    let final_outer_size = Size { width: container_outer_width, height: container_outer_height };

    // CSS2 §8.3.1: the bottom margin of a block with `height: auto` collapses with its last
    // in-flow child's bottom margin only if the box's `min-height` is less than the box's
    // used height. When `min-height` determines the used height, the last child's bottom
    // margin no longer adjoins the box's bottom edge, so it stays inside the box instead of
    // collapsing with the box's own bottom margin. (`max-height` has no such effect.)
    let height_constrained_by_min_height = matches!(min_size.height, Some(h) if h > 0.0 && h >= container_outer_height);
    let own_bottom_margin_collapses_with_children =
        own_margins_collapse_with_children.end && !height_constrained_by_min_height;

    // Apply `align-content` to in-flow non-floated items if requested. The per-item layouts were
    // held back in `item.final_layout` so that this step can shift `location.y` before tree commit.
    //
    // For block layout the entire stack of in-flow children is treated as a single alignment
    // subject. That means distribution keywords (`space-between`, `space-around`,
    // `space-evenly`, `stretch`) must invoke the single-subject fallback unconditionally —
    // which is what passing `num_items = 1` to `apply_alignment_fallback` does. The whole
    // group then shifts by one offset, with zero inter-item gap.
    if let Some(align_content) = setup.align_content {
        let container_inner_height = container_outer_height - resolved_content_box_inset.vertical_axis_sum();
        let inflow_content_height = intrinsic_outer_height - resolved_content_box_inset.vertical_axis_sum();
        let free_space = container_inner_height - inflow_content_height;
        let any_in_flow = setup.items.iter().any(|item| item.final_layout.is_some());
        if any_in_flow {
            let keyword = apply_alignment_fallback(free_space, 1, align_content);
            let group_offset = compute_alignment_offset(free_space, 1, 0.0, keyword, false, true);
            first_baseline = first_baseline.map(|baseline| baseline + group_offset);
            for item in setup.items.iter_mut() {
                if let Some(layout) = item.final_layout.as_mut() {
                    layout.location.y += group_offset;
                }
            }

            #[cfg(feature = "content_size")]
            {
                let direction = setup.direction;
                let resolved_border = setup.resolved_border;
                inflow_overflow_rect = Rect::ZERO;
                for item in setup.items.iter() {
                    if let Some(layout) = item.final_layout.as_ref() {
                        let contribution_location = if direction.is_rtl() {
                            Point {
                                x: container_outer_width
                                    - (layout.location.x + layout.size.width)
                                    - resolved_border.right,
                                y: layout.location.y - resolved_border.top,
                            }
                        } else {
                            Point {
                                x: layout.location.x - resolved_border.left,
                                y: layout.location.y - resolved_border.top,
                            }
                        };
                        inflow_overflow_rect = inflow_overflow_rect.union(compute_scrollable_overflow_contribution(
                            contribution_location,
                            layout.size,
                            layout.scrollable_overflow_rect,
                            item.overflow,
                            item.contain,
                            setup.is_scroll_container,
                        ));
                    }
                }
            }
        }
    }

    // Determine whether this node can be collapsed through
    let all_in_flow_children_can_be_collapsed_through = setup.items.iter().all(|item| {
        #[cfg(feature = "float_layout")]
        if item.float.is_floated() {
            return true;
        }
        item.position == Position::Absolute || item.can_be_collapsed_through
    });
    let can_be_collapsed_through =
        !setup.has_styles_preventing_being_collapsed_through && all_in_flow_children_can_be_collapsed_through;

    let output = LayoutOutput {
        size: final_outer_size,
        #[cfg(feature = "content_size")]
        scrollable_overflow_rect: Rect::ZERO,
        baselines: Baselines::from_first(first_baseline),
        top_margin: if own_margins_collapse_with_children.start {
            first_child_top_margin_set
        } else {
            let margin_top =
                setup.raw_margin_top.resolve_or_zero(parent_size.width, |val, basis| tree.calc(val, basis));
            CollapsibleMarginSet::from_margin(margin_top)
        },
        bottom_margin: if own_bottom_margin_collapses_with_children {
            last_child_bottom_margin_set
        } else {
            let margin_bottom =
                setup.raw_margin_bottom.resolve_or_zero(parent_size.width, |val, basis| tree.calc(val, basis));
            CollapsibleMarginSet::from_margin(margin_bottom)
        },
        margins_can_collapse_through: can_be_collapsed_through,
    };
    (output, inflow_overflow_rect)
}

/// Commit the children's deferred layouts to the tree
#[inline(never)]
pub(in crate::compute::block) fn commit_item_layouts(tree: &mut impl LayoutBlockContainer, items: &[BlockItem]) {
    // Commit deferred child layouts to the tree.
    for item in items.iter() {
        if let Some(layout) = item.final_layout.as_ref() {
            tree.set_unrounded_layout(item.node_id, layout);
        }
    }
}

/// 4. Layout absolutely positioned children, in the container's padding box
///
/// RINCH (rinch #3623): `#[inline(never)]`, like flexbox's absolutely positioned children: it has
/// one caller, the block spine, and inlined there its frame would be part of every block level's.
#[inline(never)]
pub(in crate::compute::block) fn lay_out_absolute_children(
    tree: &mut impl LayoutBlockContainer,
    setup: &InnerSetup,
    final_outer_size: Size<f32>,
) -> Rect<f32> {
    let absolute_position_inset = setup.resolved_border + setup.scrollbar_gutter;
    let absolute_position_area = final_outer_size - absolute_position_inset.sum_axes();
    let absolute_position_offset = Point { x: absolute_position_inset.left, y: absolute_position_inset.top };
    perform_absolute_layout_on_absolute_children(
        tree,
        &setup.items,
        absolute_position_area,
        absolute_position_offset,
        setup.direction,
        #[cfg(feature = "content_size")]
        setup.is_scroll_container,
    )
}

/// The container's scrollable overflow: its in-flow and absolutely positioned children's, and a
/// scroll container's own padding at the end of its content
#[cfg(feature = "content_size")]
pub(in crate::compute::block) fn scrollable_overflow(
    setup: &InnerSetup,
    mut inflow_overflow_rect: Rect<f32>,
    absolute_overflow_rect: Rect<f32>,
) -> Rect<f32> {
    // A scroll container's own padding at the end of the content is part of its scrollable
    // overflow region, so it is included in the in-flow overflow rect. Boxes that are not
    // scroll containers do not extend their overflow region by their own padding.
    if setup.is_scroll_container {
        inflow_overflow_rect.right +=
            if setup.direction.is_rtl() { setup.resolved_padding.left } else { setup.resolved_padding.right };
        inflow_overflow_rect.bottom += setup.resolved_padding.bottom;
    }
    inflow_overflow_rect.union(absolute_overflow_rect)
}

/// 5. Perform hidden layout on hidden children
///
/// RINCH (rinch #3566): out of line, so that a release build does not fold it into
/// `compute_inner`'s frame (as `intrinsic::determine_content_based_container_width`).
#[inline(never)]
pub(in crate::compute::block) fn perform_hidden_layout_on_hidden_children(
    tree: &mut impl LayoutBlockContainer,
    node_id: NodeId,
) {
    let len = tree.child_count(node_id);
    for order in 0..len {
        let child = tree.get_child_id(node_id, order);
        let child_style = tree.get_block_child_style(child);
        if child_style.box_generation_mode() == BoxGenerationMode::None {
            drop(child_style);
            tree.set_unrounded_layout(child, &Layout::with_order(order as u32));
            tree.perform_child_layout(
                child,
                Size::NONE,
                Size::NONE,
                Size::MAX_CONTENT,
                SizingMode::InherentSize,
                Line::FALSE,
            );
        }
    }
}
