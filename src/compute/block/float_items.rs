//! The floats among a block container's children: laying one out and placing it, and the floats
//! handed to (and placed by) the leaf right after them ([`PendingFloat`]).
//!
//! RINCH (#3177): split out of the in-flow loop (`in_flow`) so that a float's layout is a thin
//! spine over helpers that return before and run after its recursive call.
//!
//! The helpers that run once per item are `#[inline]` (rinch #3566): see `compute`'s "stack per
//! level" note.
use super::in_flow::{item_margins, item_scrollbar_size, FlowContainer, FlowState};
use super::min_max_keywords::with_min_max_keywords;
use super::{resolve_stretch_height, BlockContext, BlockItem, PendingFloat};
#[cfg(feature = "content_size")]
use crate::compute::common::scrollable_overflow::compute_scrollable_overflow_contribution;
use crate::compute::common::sizing_keyword::{resolve_sizing_keyword, SizingKeywordResolution};
use crate::geometry::{AbsoluteAxis, Line, Point, Rect, Size};
use crate::style::AvailableSpace;
use crate::tree::{Layout, LayoutInput, LayoutOutput, LayoutPartialTreeExt, SizingMode};
use crate::util::sys::Vec;
use crate::util::MaybeMath;
use crate::{FloatDirection, LayoutBlockContainer, RequestedAxis};

/// Lay out a floated child and place it (or leave it for the leaf right after it to place)
pub(super) fn lay_out_float_item(
    tree: &mut impl LayoutBlockContainer,
    item: &mut BlockItem,
    item_index: usize,
    float_direction: FloatDirection,
    c: &FlowContainer,
    s: &mut FlowState,
    block_ctx: &mut BlockContext<'_>,
) {
    s.has_active_floats = true;
    let (inputs, item_non_auto_margin) = float_item_input(tree, item, c);
    let item_layout = tree.compute_child_layout(item.node_id, inputs);
    place_float_item(item, item_index, float_direction, &item_layout, item_non_auto_margin, c, s, block_ctx);
}

/// A floated child's layout input, and its margins (auto margins as zero)
#[inline(never)]
fn float_item_input(
    tree: &mut impl LayoutBlockContainer,
    item: &BlockItem,
    c: &FlowContainer,
) -> (LayoutInput, Rect<f32>) {
    let (_, item_non_auto_margin) = item_margins(tree, item, c.container_inner_width);
    let item_non_auto_x_margin_sum = item_non_auto_margin.horizontal_axis_sum();

    // A float with `width: auto` is shrink-to-fit (fit-content) sized: the available
    // space clamped between its min-content and max-content sizes.
    let available_width = c.container_inner_width - item_non_auto_x_margin_sum;
    let (item_known_width, item_available_width) =
        match resolve_sizing_keyword(item.size_style.width, Some(available_width), Some(c.container_inner_width)) {
            Some(SizingKeywordResolution::Measure(available)) => (None, available),
            Some(SizingKeywordResolution::Exact(width)) => (Some(width), AvailableSpace::Definite(width)),
            None => (None, AvailableSpace::Definite(available_width)),
        };
    let item_stretch_height = resolve_stretch_height(
        item.size_style.height,
        c.container_percentage_resolution_height,
        item_non_auto_margin.vertical_axis_sum(),
    );
    let (item_known_width, item_known_height) = if item.min_max_keywords {
        float_size_with_min_max_keywords(
            tree,
            item,
            c,
            Size { width: item_known_width, height: item_stretch_height },
            available_width,
            item_available_width,
            item_non_auto_margin.vertical_axis_sum(),
        )
    } else {
        (item_known_width, item_stretch_height)
    };
    // RINCH: a table's `height: stretch` is the room it fills, its wrapper's, captions included. It
    // clamps its table box by its own min and max, as it does its own `height` (rinch #3857).
    let item_known_height = if item.resolves_own_height { item_stretch_height } else { item_known_height };
    // In the container's own run mode: a container asked only its size must not lay
    // its floats out, or it overwrites their descendants' layouts with ones made for
    // the room of that question (a min-content width), which a later final layout
    // answered from the float's cache never writes back.
    let inputs = LayoutInput {
        known_dimensions: Size { width: item_known_width, height: item_known_height },
        known_dimensions_are_definite: Size { width: true, height: true },
        parent_size: c.parent_size,
        available_space: Size { width: item_available_width, height: AvailableSpace::MaxContent },
        sizing_mode: SizingMode::InherentSize,
        axis: RequestedAxis::Both,
        run_mode: c.run_mode,
        // A float establishes a new block formatting context: its margins do not
        // collapse with the margins of its children
        vertical_margins_are_collapsible: Line::FALSE,
        known_height_is_outer: item.resolves_own_height && item_known_height.is_some(),
        parent_applies_height_styles: false,
        block_stretch_ignores_margins: Line::FALSE,
    };
    (inputs, item_non_auto_margin)
}

/// RINCH (rinch #1275): a float's known width and height when a `min-*`/`max-*` of it is a
/// sizing keyword, which its own layout would treat as no constraint: its width (`known`, else its
/// shrink-to-fit width measured in `item_available_width`) clamped by its width keywords resolved
/// in `room`, then its height (`known`, else its own `height`) by its height keywords at that
/// width. A height left to its content stays unknown, as a content keyword is that size anyway.
#[inline(never)]
fn float_size_with_min_max_keywords(
    tree: &mut impl LayoutBlockContainer,
    item: &BlockItem,
    c: &FlowContainer,
    known: Size<Option<f32>>,
    room: f32,
    item_available_width: AvailableSpace,
    vertical_margins: f32,
) -> (Option<f32>, Option<f32>) {
    let available = Size { width: AvailableSpace::Definite(room), height: AvailableSpace::MaxContent };
    let sizes = with_min_max_keywords(
        tree,
        item,
        AbsoluteAxis::Horizontal,
        None,
        c.parent_size,
        available,
        Some(room),
        true,
        (item.min_size, item.max_size),
    );
    let width = known.width.or(item.size.width).unwrap_or_else(|| {
        tree.measure_child_size(
            item.node_id,
            Size { width: None, height: known.height.or(item.size.height) },
            c.parent_size,
            Size { width: item_available_width, height: AvailableSpace::MaxContent },
            SizingMode::InherentSize,
            AbsoluteAxis::Horizontal,
            Line::FALSE,
        )
    });
    let width = width.maybe_clamp(sizes.0.width, sizes.1.width);
    let height = known.height.or(item.size.height);
    let (min_size, max_size) = with_min_max_keywords(
        tree,
        item,
        AbsoluteAxis::Vertical,
        Some(width),
        c.parent_size,
        Size { width: AvailableSpace::Definite(width), height: AvailableSpace::MaxContent },
        c.container_percentage_resolution_height.maybe_sub(vertical_margins),
        height.is_some(),
        sizes,
    );
    (Some(width), height.maybe_clamp(min_size.height, max_size.height))
}

/// Place a floated child once laid out, or leave it for the leaf right after it to place
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn place_float_item(
    item: &mut BlockItem,
    item_index: usize,
    float_direction: FloatDirection,
    item_layout: &LayoutOutput,
    item_non_auto_margin: Rect<f32>,
    c: &FlowContainer,
    s: &mut FlowState,
    block_ctx: &mut BlockContext<'_>,
) {
    let scrollbar_size = item_scrollbar_size(item);
    let margin_box = item_layout.size + item_non_auto_margin.sum_axes();

    // Floats that occur between collapsing margins are positioned as if they had an otherwise
    // empty anonymous block parent taking part in the flow, so the pending collapsible margins
    // contribute to the float's minimum y position (unless those margins collapse with the
    // container's own top margin, in which case they are applied outside the container).
    //
    // In the latter case the position of the float is not fully resolved: margins contributed
    // by later siblings can still collapse into the strut and move the container (and float).
    // Such floats force clearance on cleared elements whose margins adjoin the same strut.
    let adjoins_unresolved_strut = s.is_collapsing_with_first_margin_set && c.own_margins_collapse_with_children.start;
    let y_offset_for_float = if adjoins_unresolved_strut {
        s.committed_y_offset
    } else {
        s.committed_y_offset + s.active_collapsible_margin_set.resolve()
    };

    // Left for the leaf after it to place: sized now, positioned once the leaf
    // has placed it (or, if it does not, right after the leaf, where it stands).
    if s.defer_float.get(item_index).copied().unwrap_or(false) {
        s.waiting_floats.push((
            item_index,
            PendingFloat {
                node_id: item.node_id,
                size: margin_box,
                direction: float_direction,
                clear: item.clear,
                placed: None,
            },
            item_non_auto_margin,
            y_offset_for_float,
            adjoins_unresolved_strut,
        ));
        item.final_layout = Some(Layout {
            order: item.order,
            size: item_layout.size,
            #[cfg(feature = "content_size")]
            scrollable_overflow_rect: item_layout.scrollable_overflow_rect,
            scrollbar_size,
            location: Point::ZERO,
            padding: item.padding,
            border: item.border,
            margin: item_non_auto_margin,
        });
        return;
    }

    let mut location = block_ctx.place_floated_box(
        margin_box,
        y_offset_for_float,
        float_direction,
        item.clear,
        adjoins_unresolved_strut,
    );

    // Ensure that content that appears after a float does not get positioned before/above the float
    //
    // FIXME: this isn't quite right, because a second float at the same location
    // shouldn't cause content to push down to it's level
    // committed_y_offset = committed_y_offset.max(location.y);
    // y_offset_for_absolute = y_offset_for_absolute.max(location.y);

    // Convert the margin-box location returned by float placement into a border-box location
    // for the output Layout
    location.y += item_non_auto_margin.top;
    location.x += item_non_auto_margin.left;

    // println!("BLOCK FLOATED BOX ({:?}) {:?}", item.node_id, float_direction);
    // println!("w:{} h:{} x:{}, y:{}", margin_box.width, margin_box.height, location.x, location.y);

    // Deferred to the post-loop pass in `compute_inner` (like in-flow items) so that
    // `align-content` can shift `location.y` before the layout is committed.
    item.final_layout = Some(Layout {
        order: item.order,
        size: item_layout.size,
        #[cfg(feature = "content_size")]
        scrollable_overflow_rect: item_layout.scrollable_overflow_rect,
        scrollbar_size,
        location,
        padding: item.padding,
        border: item.border,
        margin: item_non_auto_margin,
    });

    #[cfg(feature = "content_size")]
    {
        // TODO: Should the overflow of floated boxes count as "inflow_overflow_rect"
        // or should it be counted separately?
        let contribution_location = if c.direction.is_rtl() {
            Point {
                x: c.container_outer_width - (location.x + item_layout.size.width) - c.resolved_border.right,
                y: location.y - c.resolved_border.top,
            }
        } else {
            Point { x: location.x - c.resolved_border.left, y: location.y - c.resolved_border.top }
        };
        s.inflow_overflow_rect = s.inflow_overflow_rect.union(compute_scrollable_overflow_contribution(
            contribution_location,
            item_layout.size,
            item_layout.scrollable_overflow_rect,
            item.overflow,
            item.contain,
            c.is_scroll_container,
        ));
    }
}

/// Hand the floats waiting for their leaf to the sub-context of the child after them, and
/// return them, for [`absorb_child_floats`] to place once the child is laid out
#[inline]
pub(super) fn hand_waiting_floats(
    child_block_ctx: &mut BlockContext<'_>,
    s: &mut FlowState,
) -> Vec<(usize, PendingFloat, Rect<f32>, f32, bool)> {
    let handed = core::mem::take(&mut s.waiting_floats);
    child_block_ctx.pending_floats = handed.iter().map(|waiting| waiting.1).collect();
    handed
}

/// What a laid-out child's block context says about floats, read before its parent's block
/// context is used again
pub(super) struct ChildFloats {
    /// Where the child placed the floats handed to it, in its coordinates
    placed: Vec<Option<Point<f32>>>,
    /// The height that floats take up in the child
    contribution: f32,
    /// The floats adjoining the child's top margin strut
    top_adjoining_floats: [bool; 2],
}

impl ChildFloats {
    /// Read what `child_block_ctx` says about floats
    #[inline]
    pub(super) fn read(child_block_ctx: &BlockContext<'_>) -> Self {
        Self {
            placed: child_block_ctx.pending_floats.iter().map(|float| float.placed).collect(),
            contribution: child_block_ctx.floated_content_height_contribution(),
            top_adjoining_floats: child_block_ctx.top_adjoining_floats(),
        }
    }
}

/// Take a laid-out child's floats into its container's block context: their height, the floats
/// adjoining the child's top strut, and the positions of the floats handed to it
#[inline]
pub(super) fn absorb_child_floats(
    child: ChildFloats,
    handed: Vec<(usize, PendingFloat, Rect<f32>, f32, bool)>,
    inset_left: f32,
    child_y: f32,
    s: &mut FlowState,
    block_ctx: &mut BlockContext<'_>,
) {
    // Extract float contribution from child block context
    block_ctx.add_child_floated_content_height_contribution(s.y_offset_for_absolute + child.contribution);
    // Floats placed while the position of the child's top margin strut was unresolved
    // also adjoin this block's current strut
    block_ctx.merge_adjoining_floats(child.top_adjoining_floats);

    // The floats handed to the child: where it placed them, in this container's
    // coordinates, or placed now where they stood if it did not.
    for ((index, float, margin, y_for_float, adjoins), at) in handed.into_iter().zip(child.placed) {
        let at = match at {
            Some(at) => Point { x: at.x + inset_left, y: at.y + child_y },
            None => block_ctx.place_floated_box(float.size, y_for_float, float.direction, float.clear, adjoins),
        };
        s.float_locations.push((index, Point { x: at.x + margin.left, y: at.y + margin.top }));
    }
}
