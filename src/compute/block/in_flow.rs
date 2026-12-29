//! The final layout of a block container's in-flow children (and its floats): each child's final
//! size and position, in order, with margin collapsing and clearance.
//!
//! RINCH (#3177): each child's layout is on the recursion path, so the loop is a thin spine: the
//! container's constants are a [`FlowContainer`], the running state a [`FlowState`], and each kind
//! of child has its own function that lays it out between helpers which return before and run
//! after the recursive call. Only what is live across the call stays in the calling frames.
//!
//! The helpers that run once per item are `#[inline]` (rinch #3566): see `compute`'s "stack per
//! level" note.
mod place;

#[cfg(feature = "float_layout")]
use super::float_items::lay_out_float_item;
use super::min_max_keywords::{has_block_stretch_min_max, stretch_block_margin_sum, with_min_max_keywords};
#[cfg(feature = "float_layout")]
use super::PendingFloat;
use super::{justify_shift, resolve_stretch_height, BlockContext, BlockItem};
use crate::compute::common::sizing_keyword::{resolve_sizing_keyword, SizingKeywordResolution};
use crate::geometry::{AbsoluteAxis, Line, Point, Rect, Size};
use crate::style::{AvailableSpace, Overflow, Position};
use crate::tree::{CollapsibleMarginSet, LayoutInput, LayoutOutput, LayoutPartialTreeExt, RunMode, SizingMode};
use crate::util::sys::f32_max;
#[cfg(feature = "float_layout")]
use crate::util::sys::Vec;
use crate::util::MaybeMath;
use crate::{Direction, LayoutBlockContainer, NodeId, RequestedAxis, TextAlign};
use place::place_in_flow_item;

/// What every in-flow child of a block container is laid out against: the container's
/// constants for [`perform_final_layout_on_in_flow_children`]
pub(super) struct FlowContainer {
    /// The container's run mode, which its children are laid out in
    pub(super) run_mode: RunMode,
    /// The container's border-box width
    pub(super) container_outer_width: f32,
    /// The container's content-box width
    pub(super) container_inner_width: f32,
    /// The height the children's percentages resolve against, if any
    pub(super) container_percentage_resolution_height: Option<f32>,
    /// The size the children's percentages resolve against
    pub(super) parent_size: Size<Option<f32>>,
    /// The space available to the children
    pub(super) available_space: Size<AvailableSpace>,
    /// The container's padding, border and scrollbar gutter, as first resolved
    pub(super) content_box_inset: Rect<f32>,
    /// The container's padding, border and scrollbar gutter, resolved against the containing
    /// block's width
    pub(super) resolved_content_box_inset: Rect<f32>,
    /// The container's border, resolved against the containing block's width
    #[cfg(feature = "content_size")]
    pub(super) resolved_border: Rect<f32>,
    /// The container's `text-align`
    pub(super) text_align: TextAlign,
    /// The container's direction
    pub(super) direction: Direction,
    /// Whether the container's own top and bottom margins collapse with its children's
    pub(super) own_margins_collapse_with_children: Line<bool>,
    /// RINCH (rinch #3824): which of an in-flow child's top and bottom margins a `stretch`
    /// height, min or max height leaves out of the room it fills: those at an edge where the
    /// container has no padding or border, in a container that is not a formatting context root
    /// (Chrome 159). Passed to the child as [`LayoutInput::block_stretch_ignores_margins`].
    pub(super) stretch_ignores_child_margins: Line<bool>,
    /// Whether the container is a scroll container
    #[cfg(feature = "content_size")]
    pub(super) is_scroll_container: bool,
}

/// The state of a block container's in-flow layout as it goes from one child to the next
pub(super) struct FlowState {
    /// The scrollable overflow of the children laid out so far
    pub(super) inflow_overflow_rect: Rect<f32>,
    /// The y offset below the in-flow content committed so far
    pub(super) committed_y_offset: f32,
    /// The y offset of the next absolutely positioned child's static position
    pub(super) y_offset_for_absolute: f32,
    /// The margins that collapse with the container's own top margin
    pub(super) first_child_top_margin_set: CollapsibleMarginSet,
    /// The margins collapsing at the current position
    pub(super) active_collapsible_margin_set: CollapsibleMarginSet,
    /// Whether the children's margins still collapse with the container's own top margin
    pub(super) is_collapsing_with_first_margin_set: bool,
    /// The container's first baseline, once a child gives it one
    pub(super) first_baseline: Option<f32>,
    /// Whether the active margin set contains the margins of a self-collapsing element with
    /// clearance. Such margins collapse with the margins of following siblings but the resulting
    /// margin does not collapse with the bottom margin of the parent block.
    pub(super) active_margin_set_has_clearance: bool,
    /// Whether floats may be beside the next child
    pub(super) has_active_floats: bool,
    /// Floats left for the leaf right after them to place (`PendingFloat`): which ones, the
    /// ones waiting for their leaf (with their margins, and where and how they would have been
    /// placed where they stand), and the positions to write back once placed.
    #[cfg(feature = "float_layout")]
    pub(super) defer_float: Vec<bool>,
    /// The floats waiting for their leaf (see `defer_float`)
    #[cfg(feature = "float_layout")]
    pub(super) waiting_floats: Vec<(usize, PendingFloat, Rect<f32>, f32, bool)>,
    /// The positions of deferred floats, to write back once placed (see `defer_float`)
    #[cfg(feature = "float_layout")]
    pub(super) float_locations: Vec<(usize, Point<f32>)>,
}

/// What the in-flow layout of a block container's children gives the container
pub(super) struct FlowOutput {
    /// The children's scrollable overflow
    pub(super) inflow_overflow_rect: Rect<f32>,
    /// The container's border-box height from its in-flow content
    pub(super) intrinsic_outer_height: f32,
    /// The margins that collapse with the container's own top margin
    pub(super) first_child_top_margin_set: CollapsibleMarginSet,
    /// The margins that collapse with the container's own bottom margin
    pub(super) last_child_bottom_margin_set: CollapsibleMarginSet,
    /// The container's first baseline
    pub(super) first_baseline: Option<f32>,
}

/// Compute each child's final size and position
///
/// RINCH (rinch #3595): `#[inline(never)]` because it is on the recursion path of in-flow
/// children but not of absolutely positioned or floated ones. Left to the optimizer, whether a
/// release build inlines it into `compute_inner` depended on how the crate's code fell into
/// codegen units: splitting `flexbox.rs` into modules was enough to inline it, which grew
/// `compute_inner`'s frame from 496 to 1,384 bytes and every level of nested absolutely
/// positioned boxes from 1,584 to 2,480 bytes (floats 2,320 to 2,527).
#[inline(never)]
pub(super) fn perform_final_layout_on_in_flow_children(
    tree: &mut impl LayoutBlockContainer,
    items: &mut [BlockItem],
    c: &FlowContainer,
    block_ctx: &mut BlockContext<'_>,
) -> FlowOutput {
    let mut state = begin_flow(tree, items, c, block_ctx);
    for (item_index, item) in items.iter_mut().enumerate() {
        #[cfg(not(feature = "float_layout"))]
        let _ = item_index;
        if item.position == Position::Absolute {
            set_absolute_static_position(item, c, &state);
            continue;
        }
        // Handle floated boxes
        #[cfg(feature = "float_layout")]
        if let Some(float_direction) = item.float.float_direction() {
            lay_out_float_item(tree, item, item_index, float_direction, c, &mut state, block_ctx);
            continue;
        }
        lay_out_in_flow_item(tree, item, c, &mut state, block_ctx);
    }
    end_flow(items, c, state, block_ctx)
}

/// The state the in-flow layout starts from, with the block context prepared for it
#[inline(never)]
fn begin_flow(
    tree: &impl LayoutBlockContainer,
    items: &[BlockItem],
    c: &FlowContainer,
    block_ctx: &mut BlockContext<'_>,
) -> FlowState {
    #[cfg(not(feature = "float_layout"))]
    let _ = (tree, items, &block_ctx);

    // TODO: handle nested blocks with different widths
    #[cfg(feature = "float_layout")]
    if block_ctx.is_bfc_root() {
        block_ctx.set_width(c.container_outer_width);
        block_ctx.apply_content_box_inset([c.resolved_content_box_inset.left, c.resolved_content_box_inset.right]);
    }

    // If this block's top margin does not collapse with its children's then the position of its
    // top margin strut is resolved relative to it, and floats adjoining ancestor struts do not
    // adjoin this block's strut.
    #[cfg(feature = "float_layout")]
    if !c.own_margins_collapse_with_children.start {
        block_ctx.commit_strut();
    }

    let committed_y_offset = c.resolved_content_box_inset.top;

    #[cfg(feature = "float_layout")]
    let has_active_floats = block_ctx.has_active_floats(committed_y_offset);
    #[cfg(not(feature = "float_layout"))]
    let has_active_floats = false;

    // Floats left for the leaf right after them to place (`PendingFloat`): which ones, the
    // ones waiting for their leaf (with their margins, and where and how they would have been
    // placed where they stand), and the positions to write back once placed.
    #[cfg(feature = "float_layout")]
    let defer_float: Vec<bool> = if items.iter().any(|item| item.float.float_direction().is_some()) {
        let mut defer = vec![false; items.len()];
        let mut next_places = false;
        for (index, item) in items.iter().enumerate().rev() {
            if item.position == Position::Absolute {
                continue;
            }
            if item.float.float_direction().is_some() {
                defer[index] = next_places;
                continue;
            }
            next_places = item.is_in_same_bfc
                && tree.child_count(item.node_id) == 0
                && tree.leaf_places_preceding_floats(item.node_id);
        }
        defer
    } else {
        Vec::new()
    };

    FlowState {
        inflow_overflow_rect: Rect::ZERO,
        committed_y_offset,
        y_offset_for_absolute: committed_y_offset,
        first_child_top_margin_set: CollapsibleMarginSet::ZERO,
        active_collapsible_margin_set: CollapsibleMarginSet::ZERO,
        is_collapsing_with_first_margin_set: true,
        first_baseline: None,
        active_margin_set_has_clearance: false,
        has_active_floats,
        #[cfg(feature = "float_layout")]
        defer_float,
        #[cfg(feature = "float_layout")]
        waiting_floats: Vec::new(),
        #[cfg(feature = "float_layout")]
        float_locations: Vec::new(),
    }
}

/// An absolutely positioned child's static position: where the next in-flow child would start
fn set_absolute_static_position(item: &mut BlockItem, c: &FlowContainer, s: &FlowState) {
    let x = match c.direction {
        Direction::Ltr => c.resolved_content_box_inset.left,
        Direction::Rtl => c.container_outer_width - c.resolved_content_box_inset.right,
    };
    item.static_position = Point { x, y: s.y_offset_for_absolute };
    item.static_inline_span =
        (c.resolved_content_box_inset.left, c.container_outer_width - c.resolved_content_box_inset.right);
}

/// An item's margins resolved against the container's inner width (`None` for an auto margin),
/// and with auto margins as zero
pub(super) fn item_margins(
    tree: &impl LayoutBlockContainer,
    item: &BlockItem,
    container_inner_width: f32,
) -> (Rect<Option<f32>>, Rect<f32>) {
    let item_margin =
        item.margin.map(|margin| margin.resolve_to_option(container_inner_width, |val, basis| tree.calc(val, basis)));
    let item_non_auto_margin = item_margin.map(|m| m.unwrap_or(0.0));
    (item_margin, item_non_auto_margin)
}

/// The size of an item's scrollbars
pub(super) fn item_scrollbar_size(item: &BlockItem) -> Size<f32> {
    Size {
        width: if item.overflow.y == Overflow::Scroll { item.scrollbar_width } else { 0.0 },
        height: if item.overflow.x == Overflow::Scroll { item.scrollbar_width } else { 0.0 },
    }
}

/// An item's border-box width, measured in `available` width
fn measure_item_width(
    tree: &mut impl LayoutBlockContainer,
    node_id: NodeId,
    parent_size: Size<Option<f32>>,
    available: AvailableSpace,
    vertical_margins_are_collapsible: Line<bool>,
) -> f32 {
    tree.measure_child_size(
        node_id,
        Size::NONE,
        parent_size,
        Size { width: available, height: AvailableSpace::MaxContent },
        SizingMode::InherentSize,
        crate::AbsoluteAxis::Horizontal,
        vertical_margins_are_collapsible,
    )
}

/// What an in-flow, non-floated child is laid out with, and what its placement needs from
/// before its layout
struct InFlowItem {
    /// The item's margins (`None` for an auto margin)
    item_margin: Rect<Option<f32>>,
    /// The item's margins, auto margins as zero
    item_non_auto_margin: Rect<f32>,
    /// The size of the item's scrollbars
    scrollbar_size: Size<f32>,
    /// The width the item stretches to
    stretch_width: f32,
    /// Where an item in another formatting context starts, beside any floats
    float_avoiding_position: Point<f32>,
    /// The room an item in another formatting context has beside any floats
    float_avoiding_width: f32,
    /// The item's top margin offset, as found so far
    y_margin_offset: f32,
    /// Whether the item avoids floats
    #[cfg(feature = "float_layout")]
    item_avoids_floats: bool,
    /// Whether the item had to move below a float
    #[cfg(feature = "float_layout")]
    item_pushed_below_float: bool,
    /// The item's layout input
    inputs: LayoutInput,
    /// The bottom of the floats the item clears, if any
    #[cfg(feature = "float_layout")]
    clear_threshold: Option<f32>,
    /// The bottom of the floats the item clears, or negative infinity
    clear_pos: f32,
}

/// Lay out an in-flow, non-floated child and place it
fn lay_out_in_flow_item(
    tree: &mut impl LayoutBlockContainer,
    item: &mut BlockItem,
    c: &FlowContainer,
    s: &mut FlowState,
    block_ctx: &mut BlockContext<'_>,
) {
    let prepared = in_flow_item_input(tree, item, c, s, block_ctx);
    let item_layout = if item.is_in_same_bfc {
        lay_out_same_bfc_item(tree, item, &prepared, c, s, block_ctx)
    } else {
        lay_out_other_bfc_item(tree, item.node_id, prepared.inputs)
    };
    place_in_flow_item(tree, item, &prepared, &item_layout, c, s, block_ctx);
}

/// Lay out an in-flow child that establishes its own formatting context
fn lay_out_other_bfc_item(tree: &mut impl LayoutBlockContainer, node_id: NodeId, inputs: LayoutInput) -> LayoutOutput {
    tree.compute_child_layout(node_id, inputs)
}

/// Where an in-flow child in another formatting context goes beside the floats: the width it
/// stretches to, its border-box position and room, its top margin offset, and whether it avoids
/// floats and had to move below one
#[inline(never)]
fn float_avoiding_placement(
    tree: &mut impl LayoutBlockContainer,
    item: &BlockItem,
    item_non_auto_margin: Rect<f32>,
    c: &FlowContainer,
    s: &mut FlowState,
    block_ctx: &mut BlockContext<'_>,
) -> (f32, Point<f32>, f32, f32, bool, bool) {
    #[cfg(not(feature = "float_layout"))]
    let _ = (&tree, &block_ctx);
    let item_non_auto_x_margin_sum = item_non_auto_margin.horizontal_axis_sum();
    let mut y_margin_offset: f32 = 0.0;

    // Set y_margin_offset (different bfc child)
    if !s.is_collapsing_with_first_margin_set || !c.own_margins_collapse_with_children.start {
        y_margin_offset = s.active_collapsible_margin_set.collapse_with_margin(item_non_auto_margin.top).resolve();
    };
    let min_y = s.committed_y_offset + y_margin_offset;

    // In addition to the running flag, check the float context directly:
    // floats placed by the subtree of a preceding in-flow sibling (in the same
    // BFC) are not reflected in the flag
    #[cfg(feature = "float_layout")]
    if s.has_active_floats || block_ctx.has_active_floats(min_y) {
        let x_margins = [item_non_auto_margin.left, item_non_auto_margin.right];
        // An auto width resolves to at least the negation of the margin sum
        // (so that the margin box width is non-negative, per CSS2 §10.3.3)
        let min_auto_width = -item_non_auto_x_margin_sum;
        let mut item_pushed_below_float = false;

        // Find the highest slot (at or below `min_y`) with enough horizontal space
        // for the item's border box, which must not overlap any float
        let mut slot_segment = None;
        let slot = loop {
            let slot = block_ctx.find_bfc_slot(min_y, x_margins, c.direction, item.clear, slot_segment);
            let Some(segment_id) = slot.segment_id else { break slot };
            let stretch_width = slot.stretch_width.max(min_auto_width);
            // RINCH (rinch #1275): a `min-width`/`max-width` sizing keyword, in this slot's room
            let (min_size, max_size) = with_min_max_keywords(
                tree,
                item,
                AbsoluteAxis::Horizontal,
                None,
                c.parent_size,
                c.available_space.map_width(|_| AvailableSpace::Definite(stretch_width)),
                Some(stretch_width),
                true,
                (item.min_size, item.max_size),
            );
            let (min_width, max_width) = (min_size.width, max_size.width);
            // The border box width the item will have in this slot, found as it
            // is laid out below. A table or a replaced element sizes itself in the
            // slot, declared width or not (a table to at least its min-content
            // width: rinch's `item_is_table` table has a declared width it widens
            // past, a `width: 50px` table holding a 100px box is 100), and so does a box
            // with a sizing keyword width (an auto table's is `fit-content`, from
            // rinch): either fits only if that size does. CSS 2.2 §9.5: the border
            // box must not overlap a float, so a table wider than the room beside
            // the floats moves down, as in Chrome.
            let width = match item.size.width {
                _ if item.is_table || item.is_replaced => measure_item_width(
                    tree,
                    item.node_id,
                    c.parent_size,
                    AvailableSpace::Definite(stretch_width),
                    Line::FALSE,
                ),
                Some(width) => width,
                None => match resolve_sizing_keyword(
                    item.size_style.width,
                    Some(stretch_width),
                    Some(c.container_inner_width),
                ) {
                    Some(SizingKeywordResolution::Exact(width)) => width,
                    Some(SizingKeywordResolution::Measure(available)) => {
                        measure_item_width(tree, item.node_id, c.parent_size, available, Line::FALSE)
                    }
                    None => stretch_width,
                },
            }
            .maybe_clamp(min_width, max_width);
            if width <= slot.border_width + 0.001 {
                break slot;
            }
            slot_segment = Some(segment_id);
        };

        // If the item had to move down to avoid floats then it "separates from the
        // float": similarly to clearance, its top margin no longer collapses with
        // the parent's margins.
        if slot.y > min_y {
            item_pushed_below_float = true;
        }

        s.has_active_floats = slot.segment_id.is_some();
        let stretch_width = slot.stretch_width.max(min_auto_width);
        return (
            stretch_width,
            Point { x: slot.x, y: slot.y },
            slot.border_width,
            y_margin_offset,
            true,
            item_pushed_below_float,
        );
    }

    if !s.has_active_floats {
        let stretch_width = c.container_inner_width - item_non_auto_x_margin_sum;
        return (
            stretch_width,
            Point { x: c.resolved_content_box_inset.left, y: min_y },
            c.container_inner_width,
            y_margin_offset,
            false,
            false,
        );
    }

    unreachable!("One of the above cases will always be hit");
}

/// An in-flow, non-floated child's layout input, and what its placement needs from before its
/// layout
#[inline]
fn in_flow_item_input(
    tree: &mut impl LayoutBlockContainer,
    item: &BlockItem,
    c: &FlowContainer,
    s: &mut FlowState,
    block_ctx: &mut BlockContext<'_>,
) -> InFlowItem {
    #[cfg(not(feature = "float_layout"))]
    let _ = &block_ctx;
    let (item_margin, item_non_auto_margin) = item_margins(tree, item, c.container_inner_width);
    let item_non_auto_x_margin_sum = item_non_auto_margin.horizontal_axis_sum();
    let scrollbar_size = item_scrollbar_size(item);

    // Handle non-floated boxes

    let (
        stretch_width,
        float_avoiding_position,
        float_avoiding_width,
        y_margin_offset,
        _item_avoids_floats,
        _item_pushed_below_float,
    ) = if item.is_in_same_bfc {
        let stretch_width = c.container_inner_width - item_non_auto_x_margin_sum;
        let position = Point { x: 0.0, y: 0.0 };
        let width = 0.0;

        (stretch_width, position, width, 0.0, false, false)
    } else {
        float_avoiding_placement(tree, item, item_non_auto_margin, c, s, block_ctx)
    };

    // RINCH (rinch #3824): the room a block-axis `stretch` fills leaves out only the margins
    // at the container's edges that have padding or border (`stretch_ignores_child_margins`)
    let stretch_y_margin_sum = stretch_block_margin_sum(item_non_auto_margin, c.stretch_ignores_child_margins);
    let keyword_height =
        resolve_stretch_height(item.size_style.height, c.container_percentage_resolution_height, stretch_y_margin_sum);
    // RINCH: a table resolves its own height, but a `height: stretch` is the room it fills, which
    // it cannot find: it is handed that, as its wrapper's, captions included, and clamps its table
    // box by its own min and max (Chrome 159 fills a 300px box, rinch #3857; it was ignored).
    let table_stretch_height = keyword_height.filter(|_| item.resolves_own_height);

    // Tables and replaced elements are not stretch-sized: they resolve their own
    // size (for replaced elements an auto width resolves to the intrinsic size
    // <https://www.w3.org/TR/CSS22/visudet.html#block-replaced-width>)
    let known_dimensions = if item.is_table || item.is_replaced {
        Size { width: None, height: table_stretch_height }
    } else {
        // Items with a sizing keyword width (min-content, max-content, fit-content,
        // fit-content(...), stretch) resolve their width either directly or by measuring
        // the item under the corresponding available space constraint
        let keyword_width =
            resolve_sizing_keyword(item.size_style.width, Some(stretch_width), Some(c.container_inner_width)).map(
                |resolution| match resolution {
                    SizingKeywordResolution::Exact(width) => width,
                    SizingKeywordResolution::Measure(item_available_width) => {
                        measure_item_width(tree, item.node_id, c.parent_size, item_available_width, Line::TRUE)
                    }
                },
            );

        // RINCH (rinch #1275): the item's `min-*`/`max-*` sizing keywords, its width ones in the
        // room it stretches to, then its height ones at the width they give it
        let sizes = with_min_max_keywords(
            tree,
            item,
            AbsoluteAxis::Horizontal,
            None,
            c.parent_size,
            c.available_space.map_width(|_| AvailableSpace::Definite(stretch_width)),
            Some(stretch_width),
            true,
            (item.min_size, item.max_size),
        );
        let width =
            item.size.width.or(keyword_width).unwrap_or(stretch_width).maybe_clamp(sizes.0.width, sizes.1.width);
        let height = item.size.height.or(keyword_height);
        let (min_size, max_size) = with_min_max_keywords(
            tree,
            item,
            AbsoluteAxis::Vertical,
            Some(width),
            c.parent_size,
            c.available_space.map_width(|_| AvailableSpace::Definite(width)),
            c.container_percentage_resolution_height.maybe_sub(stretch_y_margin_sum),
            height.is_some(),
            sizes,
        );

        Size { width: Some(width), height }.maybe_clamp(min_size, max_size).map_height(|height| {
            if item.resolves_own_height {
                table_stretch_height
            } else {
                height
            }
        })
    };

    //

    let inputs = LayoutInput {
        run_mode: c.run_mode,
        sizing_mode: SizingMode::InherentSize,
        axis: RequestedAxis::Both,
        known_dimensions,
        known_dimensions_are_definite: Size { width: true, height: true },
        parent_size: c.parent_size,
        available_space: c.available_space.map_width(|_| AvailableSpace::Definite(stretch_width)),
        vertical_margins_are_collapsible: if item.is_in_same_bfc { Line::TRUE } else { Line::FALSE },
        known_height_is_outer: table_stretch_height.is_some(),
        parent_applies_height_styles: false,
        // Only an item with a `stretch` min or max height reads it, so only such an item is
        // given it: every other item's cache key stays as it was
        block_stretch_ignores_margins: if item.min_max_keywords && has_block_stretch_min_max(tree, item) {
            c.stretch_ignores_child_margins
        } else {
            Line::FALSE
        },
    };

    #[cfg(feature = "float_layout")]
    let clear_threshold = block_ctx.cleared_threshold(item.clear);
    #[cfg(feature = "float_layout")]
    let clear_pos = clear_threshold.unwrap_or(f32::NEG_INFINITY);
    #[cfg(not(feature = "float_layout"))]
    let clear_pos = f32::NEG_INFINITY;

    InFlowItem {
        item_margin,
        item_non_auto_margin,
        scrollbar_size,
        stretch_width,
        float_avoiding_position,
        float_avoiding_width,
        y_margin_offset,
        #[cfg(feature = "float_layout")]
        item_avoids_floats: _item_avoids_floats,
        #[cfg(feature = "float_layout")]
        item_pushed_below_float: _item_pushed_below_float,
        inputs,
        #[cfg(feature = "float_layout")]
        clear_threshold,
        clear_pos,
    }
}

/// Lay out an in-flow child in the container's own block formatting context, in a sub-context
/// of the container's, handing it the floats that wait for it
fn lay_out_same_bfc_item(
    tree: &mut impl LayoutBlockContainer,
    item: &BlockItem,
    p: &InFlowItem,
    c: &FlowContainer,
    s: &mut FlowState,
    block_ctx: &mut BlockContext<'_>,
) -> LayoutOutput {
    #[cfg(not(feature = "float_layout"))]
    let _ = &s;
    let (insets, child_y) = same_bfc_item_insets(item, p, c, s);
    let mut child_block_ctx = block_ctx.sub_context(child_y, insets);
    #[cfg(feature = "float_layout")]
    let handed = super::float_items::hand_waiting_floats(&mut child_block_ctx, s);
    let output = tree.compute_block_child_layout(item.node_id, p.inputs, Some(&mut child_block_ctx));
    #[cfg(feature = "float_layout")]
    {
        let child_floats = super::float_items::ChildFloats::read(&child_block_ctx);
        super::float_items::absorb_child_floats(child_floats, handed, insets[0], child_y, s, block_ctx);
    }
    output
}

/// The insets of a child in the container's own block formatting context, and its y offset
#[inline]
fn same_bfc_item_insets(item: &BlockItem, p: &InFlowItem, c: &FlowContainer, s: &FlowState) -> ([f32; 2], f32) {
    // Replaced elements may not have a known width (they are sized by their
    // measure function rather than stretch-sized)
    let width = p.inputs.known_dimensions.width.unwrap_or(p.stretch_width);

    // TODO: account for auto margins
    // RINCH: an item moved by `justify-self` lays its floats out where it is.
    let justify_shift = justify_shift(item, &p.item_margin, p.stretch_width, width, c.direction);
    let inset_left = p.item_non_auto_margin.left + c.content_box_inset.left + justify_shift;
    let inset_right = c.container_outer_width - width - inset_left;
    let insets = [inset_left, inset_right];

    // Compute child layout
    let child_y = (s.y_offset_for_absolute + p.item_non_auto_margin.top).max(p.clear_pos);
    (insets, child_y)
}

/// What the in-flow layout gives the container, once every child is placed
#[inline(never)]
fn end_flow(
    items: &mut [BlockItem],
    c: &FlowContainer,
    mut s: FlowState,
    block_ctx: &mut BlockContext<'_>,
) -> FlowOutput {
    #[cfg(not(feature = "float_layout"))]
    let _ = (&items, &block_ctx);

    // Floats still waiting (no leaf took them, which the lookahead rules out) are placed where
    // they stood; then every deferred float gets its position.
    #[cfg(feature = "float_layout")]
    {
        for (index, float, margin, y_for_float, adjoins) in core::mem::take(&mut s.waiting_floats) {
            let at = block_ctx.place_floated_box(float.size, y_for_float, float.direction, float.clear, adjoins);
            s.float_locations.push((index, Point { x: at.x + margin.left, y: at.y + margin.top }));
        }
        for (index, at) in core::mem::take(&mut s.float_locations) {
            if let Some(layout) = items[index].final_layout.as_mut() {
                layout.location = at;
            }
        }
    }

    // The margins of a self-collapsing element with clearance do not collapse with the bottom
    // margin of the parent block: they extend the parent's content height instead of escaping it
    let last_child_bottom_margin_set =
        if s.active_margin_set_has_clearance { CollapsibleMarginSet::ZERO } else { s.active_collapsible_margin_set };
    let bottom_y_margin_offset = if s.active_margin_set_has_clearance {
        s.active_collapsible_margin_set.resolve()
    } else if c.own_margins_collapse_with_children.end {
        0.0
    } else {
        last_child_bottom_margin_set.resolve()
    };

    s.committed_y_offset += c.resolved_content_box_inset.bottom + bottom_y_margin_offset;
    let content_height = f32_max(0.0, s.committed_y_offset);
    FlowOutput {
        inflow_overflow_rect: s.inflow_overflow_rect,
        intrinsic_outer_height: content_height,
        first_child_top_margin_set: s.first_child_top_margin_set,
        last_child_bottom_margin_set,
        first_baseline: s.first_baseline,
    }
}
