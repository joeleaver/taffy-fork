//! Computes the CSS block layout algorithm in the case that the block container being laid out contains only block-level boxes
use crate::geometry::{Point, Rect, Size};
use crate::style::{CompactLength, CoreStyle, LengthPercentageAuto, Overflow, Position};
use crate::tree::{Baselines, Layout, LayoutInput, LayoutOutput, RunMode};
use crate::tree::{LayoutPartialTreeExt, NodeId};
use crate::util::debug::debug_log;
use crate::util::sys::f32_max;
use crate::util::sys::Vec;
use crate::util::MaybeMath;
use crate::util::{MaybeResolve, ResolveOrZero};
use crate::{
    BlockContainerStyle, BlockItemStyle, BoxGenerationMode, BoxSizing, Contain, Dimension, Direction,
    LayoutBlockContainer,
};

mod absolute;
mod container;
mod context;
#[cfg(feature = "float_layout")]
mod float_items;
mod in_flow;
mod intrinsic;
mod min_max_keywords;

use absolute::perform_absolute_layout_on_absolute_children;
use intrinsic::determine_content_based_container_width;

#[cfg(feature = "float_layout")]
use crate::{Clear, Float};
#[cfg(feature = "float_layout")]
pub use context::PendingFloat;
pub use context::{BlockContext, BlockFormattingContext};

use super::common::sizing_keyword::{has_min_max_keyword, resolve_sizing_keyword, SizingKeywordResolution};

/// Per-child data that is accumulated and modified over the course of the layout algorithm
struct BlockItem {
    /// The identifier for the associated node
    node_id: NodeId,

    /// The "source order" of the item. This is the index of the item within the children iterator,
    /// and controls the order in which the nodes are placed
    order: u32,

    /// Items that are tables don't have stretch sizing applied to them
    is_table: bool,

    /// RINCH: a table that resolves its own height (`BlockItemStyle::resolves_own_height`) is
    /// handed no height: its `height` is a minimum, and it grows to its rows
    resolves_own_height: bool,
    /// RINCH: an automatic-layout table (`BlockItemStyle::resolves_own_width`): never narrower
    /// than its columns' minimum, so its intrinsic contribution is at least that, whatever its
    /// `width` (rinch #2328).
    resolves_own_width: bool,

    /// Items that are replaced elements resolve an auto width to their intrinsic size
    /// rather than being stretch-sized
    /// <https://www.w3.org/TR/CSS22/visudet.html#block-replaced-width>
    is_replaced: bool,

    /// RINCH: a replaced element whose `width` or `max-width` is a percentage: compressible
    /// (css-sizing-3 §5.2.2), so its min-content contribution is computed with those
    /// percentages resolved against zero, a length `width` included. The measure answers it.
    is_compressible: bool,

    /// Whether the child is a non-independent block or inline node
    is_in_same_bfc: bool,

    #[cfg(feature = "float_layout")]
    /// The `float` style of the node
    float: Float,
    #[cfg(feature = "float_layout")]
    /// The `clear` style of the node
    clear: Clear,

    /// The size style of this item. Used to detect and resolve sizing keywords
    /// (`min-content`, `max-content`, `fit-content`, `fit-content(...)`, and `stretch`).
    /// In the height (block) axis only `stretch` requires resolution: the intrinsic sizing
    /// keywords are all equal to the content size, which is what an auto height already
    /// resolves to.
    size_style: Size<Dimension>,

    /// The base size of this item
    size: Size<Option<f32>>,
    /// RINCH (rinch #1275): whether a `min-*` or `max-*` of the item is a sizing keyword, which
    /// `min_size` and `max_size` hold as no constraint; it is resolved where the item is sized
    /// ([`min_max_keywords::with_min_max_keywords`])
    min_max_keywords: bool,
    /// The minimum allowable size of this item
    min_size: Size<Option<f32>>,
    /// The maximum allowable size of this item
    max_size: Size<Option<f32>>,

    /// The overflow style of the item
    overflow: Point<Overflow>,
    /// The contain style of the item
    contain: Contain,
    /// The width of the item's scrollbars (if it has scrollbars)
    scrollbar_width: f32,

    /// The position style of the item
    position: Position,
    /// The final offset of this item
    inset: Rect<LengthPercentageAuto>,
    /// The margin of this item
    margin: Rect<LengthPercentageAuto>,
    /// The margin of this item
    padding: Rect<f32>,
    /// The margin of this item
    border: Rect<f32>,
    /// The sum of padding and border for this item
    padding_border_sum: Size<f32>,

    /// The computed border box size of this item
    computed_size: Size<f32>,
    /// The computed "static position" of this item. The static position is the position
    /// taking into account padding, border, margins, and scrollbar_gutters but not inset
    static_position: Point<f32>,
    /// Whether margins can be collapsed through this item
    can_be_collapsed_through: bool,

    /// Pending layout for in-flow non-floated items. Held back from `set_unrounded_layout` so the
    /// post-loop `align-content` pass in `compute_inner` can shift `location.y` before commit.
    final_layout: Option<Layout>,

    /// RINCH: where `justify-self` (or the container's `justify-items`) puts the item in the free
    /// inline space ([`BlockJustify`]); `None` is `normal` / `stretch` (the item starts, and an
    /// auto width stretches).
    justify: Option<BlockJustify>,
    /// RINCH (rinch #2541): an absolutely positioned item's `justify-self` (else the container's
    /// `justify-items`), which aligns it in its static-position rectangle when both its inline
    /// insets are `auto` (css-position-3 §4.1). `None` for every other item.
    static_justify: Option<BlockJustify>,
    /// RINCH (rinch #2541): an absolutely positioned item's static-position rectangle on the
    /// inline axis, the container's content box: its physical left and right edges, from the
    /// container's border-box left.
    static_inline_span: (f32, f32),
}

/// RINCH: a block-level box's `justify-self` in block layout (css-align-3 §6.1): the part of the
/// free inline space put before it on the container's inline-start side (`0` start, `0.5`
/// centre, `1` end) and whether it is `safe` (an item wider than its room then starts). An
/// auto width is `fit-content` under any of these, not stretched.
#[derive(Debug, Clone, Copy, PartialEq)]
struct BlockJustify {
    /// The part of the free space before the item, from the inline-start edge.
    fraction: f32,
    /// `safe`: an item that overflows starts.
    safe: bool,
}

impl BlockJustify {
    /// Resolve a `justify-self` value for an item whose own direction is `item_direction` in a
    /// container whose direction is `container_direction`. `normal` / `stretch` (and `None`,
    /// `auto` with no `justify-items`) is `None`; a baseline value has no meaning on a block
    /// container's inline axis and starts the box, as Chrome does.
    fn resolve(
        justify: Option<crate::style::AlignSelf>,
        item_direction: Direction,
        container_direction: Direction,
    ) -> Option<Self> {
        use crate::style::AlignItemsKeyword as K;
        let justify = justify?;
        let same = item_direction == container_direction;
        let fraction = match justify.keyword {
            K::Start | K::FlexStart | K::Baseline => 0.0,
            K::End | K::FlexEnd => 1.0,
            K::SelfStart => {
                if same {
                    0.0
                } else {
                    1.0
                }
            }
            K::SelfEnd => {
                if same {
                    1.0
                } else {
                    0.0
                }
            }
            K::Center => 0.5,
            K::Stretch => return None,
        };
        Some(Self { fraction, safe: justify.is_safe() })
    }

    /// The offset, towards the container's inline end, of an item with `free_space` (negative
    /// when it overflows) beside it.
    fn offset(self, free_space: f32) -> f32 {
        if free_space < 0.0 && self.safe {
            0.0
        } else {
            free_space * self.fraction
        }
    }
}

/// Computes the layout of [`LayoutPartialTree`] according to the block layout algorithm
///
/// RINCH (#3177): this and [`compute_inner`] are on the recursion path, so they are thin spines
/// over the helpers in `container`, which return before the recursive calls.
#[inline(never)]
pub fn compute_block_layout(
    tree: &mut impl LayoutBlockContainer,
    node_id: NodeId,
    inputs: LayoutInput,
    block_ctx: Option<&mut BlockContext<'_>>,
) -> LayoutOutput {
    let sizing = match container::resolve_block_sizing(tree, node_id, &inputs) {
        Ok(sizing) => sizing,
        Err(output) => return output,
    };
    let inputs = LayoutInput { known_dimensions: sizing.known_dimensions, ..inputs };

    // Unwrap the block formatting context if one was passed, or else create a new one
    debug_log!("BLOCK");
    let mut output = match block_ctx {
        Some(inherited_bfc) if !sizing.establishes_new_bfc => compute_inner(tree, node_id, &inputs, inherited_bfc),
        _ => {
            let mut root_bfc = BlockFormattingContext::new();
            let mut root_ctx = root_bfc.root_block_context();
            compute_inner(tree, node_id, &inputs, &mut root_ctx)
        }
    };

    // Layout containment suppresses the box's baseline for baseline-alignment purposes
    if sizing.contain.suppresses_baseline() {
        output.baselines = Baselines::NONE;
    }

    output
}

/// Computes the layout of [`LayoutBlockContainer`] according to the block layout algorithm
fn compute_inner(
    tree: &mut impl LayoutBlockContainer,
    node_id: NodeId,
    inputs: &LayoutInput,
    block_ctx: &mut BlockContext<'_>,
) -> LayoutOutput {
    // 1. Generate items
    let mut setup = container::inner_setup(tree, node_id, inputs, block_ctx);

    // 2. Compute container width
    let container_outer_width = match setup.known_dimensions.width {
        Some(width) => width,
        None => container::content_based_outer_width(tree, &setup, inputs.available_space.width),
    };

    // 3. Perform final item layout and return content height
    // (Matched by reference: in a debug build, moving the flow container out of the result would
    // give this frame, which is on the recursion path, a second copy of it.)
    let flow_container = container::flow_container(tree, node_id, inputs, &mut setup, container_outer_width);
    let flow_container = match &flow_container {
        Ok(flow_container) => flow_container,
        Err(output) => return *output,
    };
    let flow = in_flow::perform_final_layout_on_in_flow_children(tree, &mut setup.items, flow_container, block_ctx);
    #[cfg_attr(not(feature = "content_size"), allow(unused_mut, unused_variables))]
    let (mut output, inflow_overflow_rect) =
        container::inner_output(tree, inputs.parent_size, &mut setup, flow_container, flow, block_ctx);

    // Short-circuit if computing size.
    //
    // Note: it is important that we return the margin-collapsing related outputs here as Parent block containers
    // rely on the `top_margin`/`bottom_margin` of their children to compute their own intrinsic height.
    if inputs.run_mode == RunMode::ComputeSize {
        return output;
    }

    container::commit_item_layouts(tree, &setup.items);

    // 4. Layout absolutely positioned children
    #[cfg_attr(not(feature = "content_size"), allow(unused_variables))]
    let absolute_overflow_rect = container::lay_out_absolute_children(tree, &setup, output.size);

    #[cfg(feature = "content_size")]
    {
        output.scrollable_overflow_rect =
            container::scrollable_overflow(&setup, inflow_overflow_rect, absolute_overflow_rect);
    }

    // 5. Perform hidden layout on hidden children
    container::perform_hidden_layout_on_hidden_children(tree, node_id);

    output
}

/// RINCH: how far `justify-self` moves an in-flow block-level `item` of border-box `width` with
/// `stretch_width` of room beside its non-auto margins, as a physical x offset (towards the left
/// in a right-to-left container). No offset when it has an auto inline margin: auto margins
/// absorb the free space before alignment does (css-align-3 §6.1).
fn justify_shift(
    item: &BlockItem,
    item_margin: &Rect<Option<f32>>,
    stretch_width: f32,
    width: f32,
    direction: Direction,
) -> f32 {
    let Some(justify) = item.justify else { return 0.0 };
    if item_margin.left.is_none() || item_margin.right.is_none() {
        return 0.0;
    }
    let offset = justify.offset(stretch_width - width);
    match direction {
        Direction::Ltr => offset,
        Direction::Rtl => -offset,
    }
}

/// RINCH (rinch #2541): the inset-modified containing block an absolutely positioned box with
/// both inline insets `auto` is aligned in by `justify` (see [`static_aligned_x`]), as lengths
/// from the containing block's inline-start edge: `span` is the static-position rectangle and
/// `cb` the containing block, physical left and right.
fn static_inline_room(justify: BlockJustify, span: (f32, f32), cb: (f32, f32), direction: Direction) -> (f32, f32) {
    let cb_width = cb.1 - cb.0;
    let (start, end) = match direction {
        Direction::Ltr => (span.0 - cb.0, span.1 - cb.0),
        Direction::Rtl => (cb.1 - span.1, cb.1 - span.0),
    };
    if justify.fraction == 0.0 {
        (start, cb_width)
    } else if justify.fraction == 1.0 {
        (0.0, end)
    } else {
        let centre = (start + end) / 2.0;
        let half = f32_max(0.0, centre.min(cb_width - centre));
        (centre - half, centre + half)
    }
}

/// RINCH (rinch #2541): the border-box left of an absolutely positioned box with both inline
/// insets `auto`, aligned by `justify` in its static-position rectangle `span` (the container's
/// content box, physical left and right). css-position-3 §4.1 turns the rectangle into the
/// inset-modified containing block the box is aligned in: from the rectangle's start edge to the
/// containing block's end (`cb`, physical left and right) for a start-aligned box, from the
/// containing block's start to the rectangle's end for an end-aligned one, and for a centred one
/// the widest span centred on the rectangle's centre that stays inside the containing block — so
/// an overflowing box spills, or under `safe` starts, from those edges (Chrome 157). `width` is
/// the border box's, `margin` the resolved left and right margins.
fn static_aligned_x(
    justify: BlockJustify,
    span: (f32, f32),
    cb: (f32, f32),
    width: f32,
    margin: (f32, f32),
    direction: Direction,
) -> f32 {
    let (margin_start, margin_end) = match direction {
        Direction::Ltr => (margin.0, margin.1),
        Direction::Rtl => (margin.1, margin.0),
    };
    let (from, to) = static_inline_room(justify, span, cb, direction);
    let free_space = to - from - width - margin_start - margin_end;
    let box_start = from + justify.offset(free_space) + margin_start;
    match direction {
        Direction::Ltr => cb.0 + box_start,
        Direction::Rtl => cb.1 - box_start - width,
    }
}

/// Create a `Vec` of `BlockItem` structs where each item in the `Vec` represents a child of the current node
#[inline]
fn generate_item_list(
    tree: &impl LayoutBlockContainer,
    node: NodeId,
    node_inner_size: Size<Option<f32>>,
) -> Vec<BlockItem> {
    let (justify_items, container_direction) = {
        let style = tree.get_block_container_style(node);
        (style.justify_items(), style.direction())
    };
    tree.child_ids(node)
        .map(|child_node_id| (child_node_id, tree.get_block_child_style(child_node_id)))
        .filter(|(_, style)| style.box_generation_mode() != BoxGenerationMode::None)
        .enumerate()
        .map(|(order, (child_node_id, child_style))| {
            let aspect_ratio = child_style.aspect_ratio();
            let padding = child_style.padding().resolve_or_zero(node_inner_size, |val, basis| tree.calc(val, basis));
            let border = child_style.border().resolve_or_zero(node_inner_size, |val, basis| tree.calc(val, basis));
            let pb_sum = (padding + border).sum_axes();
            let box_sizing_adjustment =
                if child_style.box_sizing() == BoxSizing::ContentBox { pb_sum } else { Size::ZERO };

            let position = child_style.position();
            let overflow = child_style.overflow();

            #[cfg(feature = "float_layout")]
            let float = child_style.float();
            #[cfg(feature = "float_layout")]
            let is_not_floated = float == Float::None;

            #[cfg(not(feature = "float_layout"))]
            let is_not_floated = true;

            let is_block = child_style.is_block();
            let is_table = child_style.is_table();
            let is_replaced = child_style.is_compressible_replaced();
            let percent = |raw: CompactLength| raw.tag() == CompactLength::PERCENT_TAG;
            let is_compressible = is_replaced
                && (percent(child_style.size().width.into_raw()) || percent(child_style.max_size().width.into_raw()));
            let is_scroll_container = overflow.x.is_scroll_container() || overflow.y.is_scroll_container();
            let contain = child_style.contain();

            let is_in_same_bfc: bool = is_block
                && !is_table
                && position != Position::Absolute
                && is_not_floated
                && !is_scroll_container
                && !contain.establishes_independent_formatting_context();

            // RINCH: `justify-self` (else the container's `justify-items`) on a block-level box.
            // Floats and absolutely positioned boxes are placed by other rules.
            let justify = if position == Position::Absolute || !is_not_floated {
                None
            } else {
                BlockJustify::resolve(
                    child_style.justify_self().or(justify_items),
                    child_style.direction(),
                    container_direction,
                )
            };
            // RINCH (rinch #2541): an absolutely positioned box's own alignment, read only where
            // both its inline insets are `auto` (`perform_absolute_layout_on_absolute_children`).
            let static_justify = if position == Position::Absolute {
                BlockJustify::resolve(
                    child_style.justify_self().or(justify_items),
                    child_style.direction(),
                    container_direction,
                )
            } else {
                None
            };
            // An aligned box's auto width is `fit-content` (css-align-3 §6.1), as a table's is.
            let size_style = {
                let size = child_style.size();
                if justify.is_some() && size.width.is_auto() {
                    Size { width: Dimension::fit_content(), height: size.height }
                } else {
                    size
                }
            };

            BlockItem {
                node_id: child_node_id,
                order: order as u32,
                is_table,
                resolves_own_height: child_style.resolves_own_height(),
                resolves_own_width: child_style.resolves_own_width(),
                is_replaced,
                is_compressible,
                is_in_same_bfc,
                #[cfg(feature = "float_layout")]
                float,
                #[cfg(feature = "float_layout")]
                clear: child_style.clear(),
                size_style,
                size: child_style
                    .size()
                    .maybe_resolve(node_inner_size, |val, basis| tree.calc(val, basis))
                    .maybe_apply_aspect_ratio(aspect_ratio)
                    .maybe_add(box_sizing_adjustment),
                min_max_keywords: has_min_max_keyword(child_style.min_size(), child_style.max_size()),
                min_size: child_style
                    .min_size()
                    .maybe_resolve(node_inner_size, |val, basis| tree.calc(val, basis))
                    .maybe_transfer_aspect_ratio(
                        child_style.size().maybe_resolve(node_inner_size, |val, basis| tree.calc(val, basis)),
                        aspect_ratio,
                    )
                    .maybe_add(box_sizing_adjustment),
                max_size: child_style
                    .max_size()
                    .maybe_resolve(node_inner_size, |val, basis| tree.calc(val, basis))
                    .maybe_transfer_aspect_ratio(
                        child_style.size().maybe_resolve(node_inner_size, |val, basis| tree.calc(val, basis)),
                        aspect_ratio,
                    )
                    .maybe_add(box_sizing_adjustment),
                overflow,
                contain,
                scrollbar_width: child_style.scrollbar_width(),
                position,
                inset: child_style.inset(),
                margin: child_style.margin(),
                padding,
                border,
                padding_border_sum: pb_sum,

                // Fields to be computed later (for now we initialise with dummy values)
                computed_size: Size::zero(),
                static_position: Point::zero(),
                can_be_collapsed_through: false,
                final_layout: None,
                justify,
                static_justify,
                static_inline_span: (0.0, 0.0),
            }
        })
        .collect()
}

/// Resolve the `stretch` sizing keyword for an item's height style. In the block axis the
/// intrinsic sizing keywords (`min-content`, `max-content`, `fit-content`, `fit-content(...)`)
/// are all equal to the content size, which is what an auto height already resolves to, so
/// only `stretch` requires explicit resolution.
#[inline]
fn resolve_stretch_height(
    height_style: Dimension,
    container_inner_height: Option<f32>,
    item_y_margin_sum: f32,
) -> Option<f32> {
    match resolve_sizing_keyword(
        height_style,
        container_inner_height.maybe_sub(item_y_margin_sum),
        container_inner_height,
    ) {
        Some(SizingKeywordResolution::Exact(height)) => Some(height),
        _ => None,
    }
}

/// Whether the first in-flow item after `index` (floats aside) is a leaf in the same block
/// formatting context that places the floats right before it (`PendingFloat`), as the final
/// layout decides it.
#[cfg(feature = "float_layout")]
fn next_places_floats(tree: &impl LayoutBlockContainer, items: &[BlockItem], index: usize) -> bool {
    items[index + 1..]
        .iter()
        .filter(|item| item.position != Position::Absolute)
        .find(|item| item.float.float_direction().is_none())
        .is_some_and(|item| {
            item.is_in_same_bfc
                && tree.child_count(item.node_id) == 0
                && tree.leaf_places_preceding_floats(item.node_id)
        })
}
