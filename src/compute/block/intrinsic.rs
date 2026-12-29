//! A block container's content-based width, when its width is not known: the widest of its
//! children's intrinsic contributions and its floats'.
//!
//! RINCH (#3177): each child's measure is on the recursion path, so the loop is a thin spine:
//! what a child is measured with is found by a helper that returns first, each kind of measure
//! has its own small function, and the running result is a [`IntrinsicWidths`].
use super::min_max_keywords::with_min_max_keywords;
use super::BlockItem;
#[cfg(feature = "float_layout")]
use super::{next_places_floats, BlockFormattingContext, PendingFloat};
use crate::compute::common::sizing_keyword::{resolve_sizing_keyword, SizingKeywordResolution};
#[cfg(feature = "float_layout")]
use crate::compute::float::FloatIntrinsicWidthCalculator;
use crate::geometry::AbsoluteAxis;
use crate::geometry::{Line, Size};
use crate::style::{AvailableSpace, Position};
#[cfg(feature = "float_layout")]
use crate::tree::{LayoutInput, RunMode};
use crate::tree::{LayoutPartialTreeExt, NodeId, SizingMode};
use crate::util::sys::f32_max;
#[cfg(feature = "float_layout")]
use crate::util::sys::Vec;
use crate::util::{MaybeMath, ResolveOrZero};
use crate::LayoutBlockContainer;
#[cfg(feature = "float_layout")]
use crate::RequestedAxis;

/// Compute the content-based width in the case that the width of the container is not known
///
/// RINCH (rinch #3566): out of line, as its loop's locals are large, and a release build inlined
/// it into `compute_inner`, whose frame is on the recursion path of every nested block
/// (`compute_inner` held 1,088 bytes a level with it and 560 without).
#[inline(never)]
pub(super) fn determine_content_based_container_width(
    tree: &mut impl LayoutBlockContainer,
    items: &[BlockItem],
    available_width: AvailableSpace,
) -> f32 {
    let mut widths = IntrinsicWidths::new(items, available_width);
    for (index, item) in items.iter().enumerate().filter(|(_, item)| item.position != Position::Absolute) {
        #[cfg_attr(not(feature = "float_layout"), allow(unused_mut))]
        let mut query = intrinsic_width_query(tree, item, available_width, &mut widths);
        // RINCH: a table is never narrower than its columns' minimum, whatever its `width`: a
        // `width: 100px` table of a 300px column contributes 300 to a shrink-to-fit parent, as in
        // Chrome 156 (rinch #2328). Asked with its width known, it answers the wider of the two.
        if item.resolves_own_width && query.known_dimensions.width.is_some() {
            query.known_dimensions.width = Some(measure_width(tree, item.node_id, &query));
        }
        let width = match query.known_dimensions.width {
            Some(width) => width,
            None => measure_unknown_width(tree, item.node_id, &mut query),
        };
        let width = clamp_by_min_max_keywords(tree, item, available_width, &query, width);
        widths.add(tree, items, index, item, width, query.item_x_margin_sum);
    }
    widths.result()
}

/// RINCH (rinch #1275): an item's contribution `width` clamped by its `min-width`/`max-width`
/// sizing keywords, under the constraint the container is sized under. `stretch` is no
/// constraint here: in an intrinsic size contribution it is `auto` (css-sizing-4 §3.1; Chrome
/// 159 sizes a shrink-to-fit box around a `min-width: stretch` child at the child's content),
/// and `fit-content` is measured in the room the container is measured in.
fn clamp_by_min_max_keywords(
    tree: &mut impl LayoutBlockContainer,
    item: &BlockItem,
    available_width: AvailableSpace,
    query: &IntrinsicWidthQuery,
    width: f32,
) -> f32 {
    if !item.min_max_keywords {
        return width;
    }
    let room = available_width.maybe_sub(query.item_x_margin_sum);
    let (min_size, max_size) = with_min_max_keywords(
        tree,
        item,
        AbsoluteAxis::Horizontal,
        None,
        Size::NONE,
        Size { width: room, height: AvailableSpace::MinContent },
        None,
        true,
        (item.min_size, item.max_size),
    );
    width.maybe_clamp(min_size.width, max_size.width)
}

/// The running result of [`determine_content_based_container_width`]
struct IntrinsicWidths {
    /// The widest in-flow child's contribution so far
    max_child_width: f32,
    /// The floats' contribution
    #[cfg(feature = "float_layout")]
    float_contribution: FloatIntrinsicWidthCalculator,
    /// RINCH: the floats right before a leaf that places them (its inline formatting context's
    /// own, `PendingFloat`) share its lines: below min-content they are measured with it
    /// (`BlockContext::is_intrinsic`). Elsewhere, and at min-content, a float sits beside the
    /// others only.
    #[cfg(feature = "float_layout")]
    defers: bool,
    /// The floats waiting for the leaf after them (see `defers`)
    #[cfg(feature = "float_layout")]
    leaf_floats: Vec<PendingFloat>,
}

impl IntrinsicWidths {
    /// The result before any child is measured
    #[inline(never)]
    fn new(items: &[BlockItem], available_width: AvailableSpace) -> Self {
        #[cfg(not(feature = "float_layout"))]
        let _ = (items, available_width);
        Self {
            max_child_width: 0.0,
            #[cfg(feature = "float_layout")]
            float_contribution: FloatIntrinsicWidthCalculator::new(available_width),
            #[cfg(feature = "float_layout")]
            defers: available_width != AvailableSpace::MinContent
                && items.iter().any(|item| item.float.float_direction().is_some()),
            #[cfg(feature = "float_layout")]
            leaf_floats: Vec::new(),
        }
    }

    /// Add `item`'s border-box `width`, with its margins, to the result
    #[inline(never)]
    fn add(
        &mut self,
        tree: &impl LayoutBlockContainer,
        items: &[BlockItem],
        index: usize,
        item: &BlockItem,
        width: f32,
        item_x_margin_sum: f32,
    ) {
        #[cfg(not(feature = "float_layout"))]
        let _ = (tree, items, index);
        let width = f32_max(width, item.padding_border_sum.width) + item_x_margin_sum;

        #[cfg(feature = "float_layout")]
        if let Some(direction) = item.float.float_direction() {
            self.float_contribution.add_float(width, direction, item.clear);
            if self.defers && next_places_floats(tree, items, index) {
                self.leaf_floats.push(PendingFloat {
                    node_id: item.node_id,
                    size: Size { width, height: 0.0 },
                    direction,
                    clear: item.clear,
                    placed: None,
                });
            }
            return;
        }

        self.max_child_width = f32_max(self.max_child_width, width);
    }

    /// The container's content-based width
    fn result(self) -> f32 {
        #[cfg(feature = "float_layout")]
        {
            self.max_child_width.max(self.float_contribution.result())
        }
        #[cfg(not(feature = "float_layout"))]
        {
            self.max_child_width
        }
    }
}

/// What a child is measured with for its intrinsic contribution
struct IntrinsicWidthQuery {
    /// The child's known dimensions
    known_dimensions: Size<Option<f32>>,
    /// The sum of the child's horizontal margins
    item_x_margin_sum: f32,
    /// The space available to the child
    item_available_space: Size<AvailableSpace>,
    /// The floats right before the child, a leaf that places them
    #[cfg(feature = "float_layout")]
    floats_beside: Vec<PendingFloat>,
}

/// What `item` is measured with for its intrinsic contribution
#[inline(never)]
fn intrinsic_width_query(
    tree: &impl LayoutBlockContainer,
    item: &BlockItem,
    available_width: AvailableSpace,
    widths: &mut IntrinsicWidths,
) -> IntrinsicWidthQuery {
    #[cfg(not(feature = "float_layout"))]
    let _ = &widths;
    let available_space = Size { width: available_width, height: AvailableSpace::MinContent };

    let known_dimensions = item.size.maybe_clamp(item.min_size, item.max_size);
    // RINCH: a compressible replaced item's length `width` does not hold at min-content, or
    // in definite room (its shrink-to-fit contribution, `min(max-content, max(min-content,
    // room))`): its measure gives its contribution (rinch: Postrinch mail 033, a `width: 800px;
    // max-width: 100%` picture that widened a `max-width: 640px` table to 872; rinch #2424, a
    // float holding one in 300px that was 800 wide).
    let known_dimensions = if item.is_compressible && available_width != AvailableSpace::MaxContent {
        Size { width: None, height: known_dimensions.height }
    } else {
        known_dimensions
    };

    let item_x_margin_sum = item
        .margin
        .resolve_or_zero(available_space.width.into_option(), |val, basis| tree.calc(val, basis))
        .horizontal_axis_sum();
    let item_available_width = match resolve_sizing_keyword(item.size_style.width, None, None) {
        Some(SizingKeywordResolution::Measure(available_width)) => available_width,
        Some(SizingKeywordResolution::Exact(width)) => AvailableSpace::Definite(width),
        None => available_space.width.maybe_sub(item_x_margin_sum),
    };
    #[cfg(feature = "float_layout")]
    let floats_beside =
        if item.float.float_direction().is_none() { core::mem::take(&mut widths.leaf_floats) } else { Vec::new() };

    IntrinsicWidthQuery {
        known_dimensions,
        item_x_margin_sum,
        item_available_space: Size { width: item_available_width, height: available_space.height },
        #[cfg(feature = "float_layout")]
        floats_beside,
    }
}

/// A child's border-box width, measured with `query`
fn measure_width(tree: &mut impl LayoutBlockContainer, node_id: NodeId, query: &IntrinsicWidthQuery) -> f32 {
    tree.measure_child_size(
        node_id,
        query.known_dimensions,
        Size::NONE,
        query.item_available_space,
        SizingMode::InherentSize,
        crate::AbsoluteAxis::Horizontal,
        Line::TRUE,
    )
}

/// A child's border-box width when it is not known: measured, with the floats beside it if it
/// is a leaf that places them
fn measure_unknown_width(
    tree: &mut impl LayoutBlockContainer,
    node_id: NodeId,
    query: &mut IntrinsicWidthQuery,
) -> f32 {
    #[cfg(feature = "float_layout")]
    if !query.floats_beside.is_empty() {
        return width_beside_floats(tree, node_id, query);
    }
    measure_width(tree, node_id, query)
}

/// A leaf's border-box width, measured with the floats before it that it places
#[cfg(feature = "float_layout")]
fn width_beside_floats(tree: &mut impl LayoutBlockContainer, node_id: NodeId, query: &mut IntrinsicWidthQuery) -> f32 {
    let mut bfc = BlockFormattingContext::new();
    let mut ctx = bfc.intrinsic_block_context(core::mem::take(&mut query.floats_beside));
    tree.compute_block_child_layout(
        node_id,
        LayoutInput {
            run_mode: RunMode::ComputeSize,
            sizing_mode: SizingMode::InherentSize,
            axis: RequestedAxis::Horizontal,
            known_dimensions: query.known_dimensions,
            known_dimensions_are_definite: Size { width: true, height: true },
            parent_size: Size::NONE,
            available_space: query.item_available_space,
            vertical_margins_are_collapsible: Line::TRUE,
            known_height_is_outer: false,
            parent_applies_height_styles: false,
            block_stretch_ignores_margins: Line::FALSE,
        },
        Some(&mut ctx),
    )
    .size
    .width
}
