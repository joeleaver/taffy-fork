//! The placement of an in-flow, non-floated child once it is laid out (see `in_flow`): its
//! margins, clearance, position, alignment and baseline, and the margin collapsing after it.
use super::{FlowContainer, FlowState, InFlowItem};
use crate::compute::block::{justify_shift, BlockContext, BlockItem};
#[cfg(feature = "content_size")]
use crate::compute::common::scrollable_overflow::compute_scrollable_overflow_contribution;
use crate::geometry::{Point, Rect, Size};
use crate::tree::{Layout, LayoutOutput, LayoutPartialTreeExt};
use crate::util::sys::f32_max;
use crate::util::MaybeResolve;
use crate::{Direction, LayoutBlockContainer, TextAlign};

/// Place an in-flow, non-floated child once laid out: its margins, clearance, position,
/// alignment and baseline, and the margin collapsing and offsets after it
#[inline(never)]
pub(super) fn place_in_flow_item(
    tree: &impl LayoutBlockContainer,
    item: &mut BlockItem,
    p: &InFlowItem,
    item_layout: &LayoutOutput,
    c: &FlowContainer,
    s: &mut FlowState,
    block_ctx: &mut BlockContext<'_>,
) {
    #[cfg(not(feature = "float_layout"))]
    let _ = &block_ctx;
    let item_margin = p.item_margin;
    let stretch_width = p.stretch_width;
    let float_avoiding_position = p.float_avoiding_position;
    let float_avoiding_width = p.float_avoiding_width;
    let mut y_margin_offset = p.y_margin_offset;
    let direction = c.direction;
    let container_outer_width = c.container_outer_width;
    let container_inner_width = c.container_inner_width;
    let resolved_content_box_inset = c.resolved_content_box_inset;

    let final_size = item_layout.size;

    let top_margin_set = item_layout.top_margin.collapse_with_margin(item_margin.top.unwrap_or(0.0));
    let bottom_margin_set = item_layout.bottom_margin.collapse_with_margin(item_margin.bottom.unwrap_or(0.0));

    // Expand auto margins to fill available space
    // Note: Vertical auto-margins for relatively positioned block items simply resolve to 0.
    // See: https://www.w3.org/TR/CSS21/visudet.html#abs-non-replaced-width
    let free_x_space = f32_max(0.0, stretch_width - final_size.width);
    let x_axis_auto_margin_size = {
        let auto_margin_count = item_margin.left.is_none() as u8 + item_margin.right.is_none() as u8;
        if auto_margin_count > 0 {
            free_x_space / auto_margin_count as f32
        } else {
            0.0
        }
    };
    let resolved_margin = Rect {
        left: item_margin.left.unwrap_or(x_axis_auto_margin_size),
        right: item_margin.right.unwrap_or(x_axis_auto_margin_size),
        top: top_margin_set.resolve(),
        bottom: bottom_margin_set.resolve(),
    };

    // Resolve item inset
    let inset_percentage_basis =
        Size { width: Some(container_inner_width), height: c.container_percentage_resolution_height };
    let inset = item.inset.zip_size(inset_percentage_basis, |inset, basis_size| {
        inset.maybe_resolve(basis_size, |val, basis| tree.calc(val, basis))
    });
    let inset_offset = Point {
        x: if direction.is_rtl() {
            inset.right.map(|x| -x).or(inset.left).unwrap_or(0.0)
        } else {
            inset.left.or(inset.right.map(|x| -x)).unwrap_or(0.0)
        },
        y: inset.top.or(inset.bottom.map(|x| -x)).unwrap_or(0.0),
    };

    // Set y_margin_offset (same bfc child)
    if item.is_in_same_bfc && (!s.is_collapsing_with_first_margin_set || !c.own_margins_collapse_with_children.start) {
        y_margin_offset = s.active_collapsible_margin_set.collapse_with_set(top_margin_set).resolve()
    };

    // Compute clearance (CSS2.2 9.5.2). Clearance is introduced if the hypothetical position of the
    // item's top border edge (the position it would have with normal margin collapsing) is not past
    // the bottom of the relevant floats. When clearance is introduced the item's border edge is
    // placed at `max(float bottom, hypothetical position)`.
    #[cfg(feature = "float_layout")]
    let mut has_clearance = false;
    #[cfg(not(feature = "float_layout"))]
    let has_clearance = false;
    #[cfg(feature = "float_layout")]
    if item.is_in_same_bfc {
        if let Some(threshold) = p.clear_threshold {
            // The hypothetical position always includes the item's collapsed top margin set, even
            // when those margins collapse with the container's own top margin (and are thus applied
            // outside the container): in that case they still move the container (and hence the item)
            // relative to the floats.
            let hypothetical_y =
                s.committed_y_offset + s.active_collapsible_margin_set.collapse_with_set(top_margin_set).resolve();
            // Clearance is forced (regardless of the hypothetical position) if a relevant float is
            // adjoining the margin-collapse strut that the item's top margin would collapse into:
            // if the margins were allowed to collapse they would pull the float down with the item,
            // so clearance is inserted to separate the two, placing the item just below the float.
            let forced_clearance = block_ctx.has_adjoining_float(item.clear);
            if forced_clearance || hypothetical_y < threshold {
                has_clearance = true;
                // Clearance stops the item's top margin collapsing with preceding margins. If those
                // preceding margins collapse with the container's own top margin they are applied
                // outside the container (moving it down), so the item's cleared position within the
                // container must be reduced by that amount to keep its absolute position correct.
                let escaped_margin =
                    if s.is_collapsing_with_first_margin_set && c.own_margins_collapse_with_children.start {
                        s.active_collapsible_margin_set.resolve()
                    } else {
                        0.0
                    };
                y_margin_offset = threshold - s.committed_y_offset - escaped_margin;
            }
        }
    }

    item.computed_size = item_layout.size;
    item.can_be_collapsed_through = item_layout.margins_can_collapse_through && !has_clearance;
    item.static_position = if item.is_in_same_bfc {
        let uncleared_y = s.committed_y_offset + s.active_collapsible_margin_set.resolve();
        Point {
            x: match direction {
                Direction::Ltr => resolved_content_box_inset.left,
                Direction::Rtl => container_outer_width - resolved_content_box_inset.right - final_size.width,
            },
            y: uncleared_y.max(p.clear_pos),
        }
    } else {
        // TODO: handle inset and margins
        Point {
            x: match direction {
                Direction::Ltr => float_avoiding_position.x,
                Direction::Rtl => float_avoiding_position.x + float_avoiding_width - final_size.width,
            },
            y: float_avoiding_position.y,
        }
    };
    let mut location = if item.is_in_same_bfc {
        Point {
            x: match direction {
                Direction::Ltr => resolved_content_box_inset.left + inset_offset.x + resolved_margin.left,
                Direction::Rtl => {
                    container_outer_width - resolved_content_box_inset.right - final_size.width - resolved_margin.right
                        + inset_offset.x
                }
            },
            y: s.committed_y_offset + y_margin_offset + inset_offset.y,
        }
    } else {
        // When the item avoids floats, its non-auto margins are already accounted for in the
        // slot's border-box position/width (margins may overlap floats), so only the auto
        // portion of the resolved margin is added here.
        #[cfg(feature = "float_layout")]
        let (extra_margin_left, extra_margin_right) = if p.item_avoids_floats {
            (resolved_margin.left - p.item_non_auto_margin.left, resolved_margin.right - p.item_non_auto_margin.right)
        } else {
            (resolved_margin.left, resolved_margin.right)
        };
        #[cfg(not(feature = "float_layout"))]
        let (extra_margin_left, extra_margin_right) = (resolved_margin.left, resolved_margin.right);

        // TODO: handle inset and margins
        Point {
            x: match direction {
                Direction::Ltr => float_avoiding_position.x + extra_margin_left + inset_offset.x,
                Direction::Rtl => {
                    float_avoiding_position.x + float_avoiding_width - final_size.width - extra_margin_right
                        + inset_offset.x
                }
            },
            y: float_avoiding_position.y + inset_offset.y,
        }
    };

    // RINCH: `justify-self` / `justify-items` (css-align-3 §6.1) put the box in the
    // inline space its margins leave it. Auto margins take that space first.
    let justified = item.justify.is_some();
    location.x += justify_shift(item, &item_margin, stretch_width, final_size.width, direction);

    // Apply alignment
    let item_outer_width = item_layout.size.width + resolved_margin.horizontal_axis_sum();
    if !justified && item_outer_width < container_inner_width {
        let free_x_space = container_inner_width - item_outer_width;
        match (c.text_align, direction) {
            (TextAlign::Auto, _) => {
                // Do nothing
            }
            (TextAlign::LegacyLeft, Direction::Ltr) => {
                // Do nothing. Left aligned by default.
            }
            (TextAlign::LegacyLeft, Direction::Rtl) => location.x -= free_x_space,
            (TextAlign::LegacyRight, Direction::Ltr) => location.x += free_x_space,
            (TextAlign::LegacyRight, Direction::Rtl) => {
                // Do nothing. Right aligned by default.
            }
            (TextAlign::LegacyCenter, Direction::Ltr) => location.x += free_x_space / 2.0,
            (TextAlign::LegacyCenter, Direction::Rtl) => location.x -= free_x_space / 2.0,
        }
    }

    // A block container's first baseline is the first baseline of its first in-flow child
    // that has one.
    //
    // Scroll containers' baselines are determined from their content as if scrolled to the
    // initial position, but are additionally clamped to their border box. A scroll container
    // with no baseline synthesizes one from its border-box bottom edge.
    // See https://github.com/w3c/csswg-drafts/issues/7660
    if s.first_baseline.is_none() {
        let child_baseline = if item.overflow.y.is_scroll_container() {
            Some(item_layout.baselines.first.unwrap_or(item_layout.size.height).min(item_layout.size.height).max(0.0))
        } else {
            item_layout.baselines.first
        };
        s.first_baseline = child_baseline.map(|baseline| location.y + baseline);
    }

    // Defer `set_unrounded_layout` to the post-loop pass in `compute_inner` so that
    // `align-content` can shift `location.y` before the layout is committed to the tree.
    item.final_layout = Some(Layout {
        order: item.order,
        size: item_layout.size,
        #[cfg(feature = "content_size")]
        scrollable_overflow_rect: item_layout.scrollable_overflow_rect,
        scrollbar_size: p.scrollbar_size,
        location,
        padding: item.padding,
        border: item.border,
        margin: resolved_margin,
    });

    #[cfg(feature = "content_size")]
    {
        let contribution_location = if direction.is_rtl() {
            Point {
                x: container_outer_width - (location.x + final_size.width) - c.resolved_border.right,
                y: location.y - c.resolved_border.top,
            }
        } else {
            Point { x: location.x - c.resolved_border.left, y: location.y - c.resolved_border.top }
        };
        s.inflow_overflow_rect = s.inflow_overflow_rect.union(compute_scrollable_overflow_contribution(
            contribution_location,
            final_size,
            item_layout.scrollable_overflow_rect,
            item.overflow,
            item.contain,
            c.is_scroll_container,
        ));
    }

    // Update first_child_top_margin_set
    //
    // The top margin of an item with clearance does not collapse with the container's top margin,
    // so clearance terminates collapsing without contributing the item's own margins.
    #[cfg(feature = "float_layout")]
    if s.is_collapsing_with_first_margin_set && p.item_pushed_below_float {
        // The item's top margin "separated from the float" and must not
        // propagate to the parent
        s.is_collapsing_with_first_margin_set = false;
    }
    if s.is_collapsing_with_first_margin_set && has_clearance {
        s.is_collapsing_with_first_margin_set = false;
    } else if s.is_collapsing_with_first_margin_set {
        if item.can_be_collapsed_through {
            s.first_child_top_margin_set =
                s.first_child_top_margin_set.collapse_with_set(top_margin_set).collapse_with_set(bottom_margin_set);
        } else {
            s.first_child_top_margin_set = s.first_child_top_margin_set.collapse_with_set(top_margin_set);
            s.is_collapsing_with_first_margin_set = false;
        }
    }

    // Update active_collapsible_margin_set
    if item.can_be_collapsed_through {
        s.active_collapsible_margin_set =
            s.active_collapsible_margin_set.collapse_with_set(top_margin_set).collapse_with_set(bottom_margin_set);
        s.y_offset_for_absolute = s.committed_y_offset + item_layout.size.height + y_margin_offset;
    } else {
        s.committed_y_offset = location.y - inset_offset.y + item_layout.size.height;
        // A self-collapsing item with clearance is not collapsed through (its margins do not collapse
        // with margins of preceding siblings), but its top and bottom margins still collapse with each
        // other and with the margins of following siblings.
        if has_clearance && item_layout.margins_can_collapse_through {
            // The element's border edge stays at the cleared position, but its collapsed margin
            // extends below it: the border edge sits `top margin` inside the collapsed margin, so
            // following content is offset by `collapsed margin - top margin` from the border edge.
            s.committed_y_offset -= top_margin_set.resolve();
            s.active_collapsible_margin_set = top_margin_set.collapse_with_set(bottom_margin_set);
            s.active_margin_set_has_clearance = true;
        } else {
            s.active_collapsible_margin_set = bottom_margin_set;
            s.active_margin_set_has_clearance = false;
        }
        s.y_offset_for_absolute = s.committed_y_offset + s.active_collapsible_margin_set.resolve();
        // Committing in-flow content resolves the position of the current margin-collapse strut,
        // so floats placed before this point no longer force clearance
        #[cfg(feature = "float_layout")]
        block_ctx.commit_strut();
    }
}
