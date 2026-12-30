//! The final sizing and positioning of a grid item within its grid area.
//!
//! RINCH (#3177): moved out of `alignment.rs`, and split into a thin spine over helpers, as
//! laying the item out is on the recursion path.
mod min_max_keywords;

use super::alignment::align_item_within_area;
#[cfg(feature = "content_size")]
use crate::compute::common::scrollable_overflow::compute_scrollable_overflow_contribution;
use crate::compute::common::sizing_keyword::{
    absolute_height_is_definite, has_min_max_keyword, resolve_sizing_keyword, stretch_height_limits,
    SizingKeywordResolution,
};
use crate::geometry::{InBothAbsAxis, Line, Point, Rect, Size};
use crate::style::{AlignItems, AlignSelf, AvailableSpace, CoreStyle, GridItemStyle, Overflow, Position};
use crate::tree::{Layout, LayoutOutput, LayoutPartialTreeExt, NodeId, SizingMode};
use crate::util::sys::f32_max;
use crate::util::{MaybeMath, MaybeResolve, ResolveOrZero};
#[cfg(feature = "content_size")]
use crate::Contain;
use crate::{AbsoluteAxis, BoxSizing, Dimension, Direction, LayoutGridContainer};
use min_max_keywords::{resolve_height_keywords, resolve_width_keywords};

/// Where [`align_and_position_item`] put an item
pub(super) struct PlacedItem {
    /// What the item adds to the container's scrollable overflow
    #[cfg(feature = "content_size")]
    pub(super) overflow: Rect<f32>,
    /// The top of its border box
    pub(super) y: f32,
    /// The height of its border box
    pub(super) height: f32,
    /// RINCH (rinch #3970): its first baseline from its top, if it has one
    pub(super) first_baseline: Option<f32>,
    /// RINCH (rinch #3970): its bottom padding and border
    pub(super) bottom_inset: f32,
}

/// Align and size a grid item into it's final position
#[allow(clippy::too_many_arguments)]
pub(super) fn align_and_position_item(
    tree: &mut impl LayoutGridContainer,
    node: NodeId,
    order: u32,
    grid_area: Rect<f32>,
    container_alignment_styles: InBothAbsAxis<Option<AlignItems>>,
    baseline_shim: f32,
    direction: Direction,
    container_border_box_width: f32,
    container_border: Rect<f32>,
    #[cfg(feature = "content_size")] container_is_scroll_container: bool,
) -> PlacedItem {
    // RINCH (#3177): this lays the item out, so it is on the recursion path: what is found from
    // the item's style before is in [`resolve_grid_item`], and its placement after in
    // [`place_grid_item`], and each measurement of the item is in its own function.
    let item = resolve_grid_item(tree, node, grid_area, container_alignment_styles, baseline_shim, direction);

    // If both axes need to be measured then resolve them with a single measure call
    let keyword_measured_size: Size<Option<f32>> = match (&item.keyword_width, &item.keyword_height) {
        (
            Some(Some(SizingKeywordResolution::Measure(available_width))),
            Some(Some(SizingKeywordResolution::Measure(available_height))),
        ) if item.position != Position::Absolute => measure_item_size_both(
            tree,
            node,
            Size::NONE,
            item.grid_area_size.map(Option::Some),
            Size { width: *available_width, height: *available_height },
        )
        .map(Option::Some),
        _ => Size::NONE,
    };

    let width_is_keyword = matches!(item.keyword_width, Some(Some(_)));

    // If node is absolutely positioned and width is not set explicitly, then deduce it
    // from left, right and container_content_box if both are set.
    let width = item.inherent_size.width.or_else(|| {
        // Apply width derived from both the left and right properties of an absolutely
        // positioned element being set
        // RINCH: not a table, which its insets place only (rinch #2403).
        if item.position == Position::Absolute && !item.resolves_own_height {
            if let (Some(_), Some(_)) = (item.inset_horizontal.start, item.inset_horizontal.end) {
                return Some(item.item_room.width);
            }
        }

        if let Some(Some(resolution)) = item.keyword_width {
            return Some(match resolution {
                SizingKeywordResolution::Exact(width) => width,
                SizingKeywordResolution::Measure(available_width) => keyword_measured_size.width.unwrap_or_else(|| {
                    measure_item_size(
                        tree,
                        node,
                        Size::NONE,
                        item.grid_area_size.map(Option::Some),
                        Size { width: available_width, height: AvailableSpace::Definite(item.item_room.height) },
                        AbsoluteAxis::Horizontal,
                    )
                }),
            });
        }

        // Apply width based on stretch alignment if:
        //  - Alignment style is "stretch"
        //  - The node is not absolutely positioned
        //  - The node does not have auto margins in this axis.
        if item.margin.left.is_some()
            && item.margin.right.is_some()
            && item.alignment_styles.horizontal == AlignSelf::STRETCH
            && item.position != Position::Absolute
        {
            return Some(item.grid_area_minus_item_margins_size.width);
        }

        None
    });

    // Reapply aspect ratio after stretch and absolute position width adjustments
    let Size { width, height } = Size { width, height: item.inherent_size.height }
        .maybe_apply_box_sizing_aspect_ratio(item.aspect_ratio, item.box_sizing_adjustment);

    // RINCH: a table's height from anything but its own `height` is imposed from outside the box
    // ([`LayoutInput::known_height_is_outer`]; a table's wrapper, rinch #2596): the stretch
    // below, one measured for an absolutely positioned box, and a sizing keyword's, which is the
    // room it fills or the table measured, its captions included (Chrome 159, rinch #3857).
    let mut height_is_outer = item.resolves_own_height && height.is_none();
    let height = height.or_else(|| {
        if item.position == Position::Absolute && !item.resolves_own_height {
            if let (Some(_), Some(_)) = (item.inset_vertical.start, item.inset_vertical.end) {
                return Some(item.item_room.height);
            }
        }

        if let Some(Some(resolution)) = item.keyword_height {
            return Some(match resolution {
                SizingKeywordResolution::Exact(height) => height,
                SizingKeywordResolution::Measure(available_height) => {
                    keyword_measured_size.height.unwrap_or_else(|| {
                        measure_item_size(
                            tree,
                            node,
                            Size { width, height: None },
                            item.grid_area_size.map(Option::Some),
                            Size {
                                width: width
                                    .map(AvailableSpace::Definite)
                                    .unwrap_or(AvailableSpace::Definite(item.item_room.width)),
                                height: available_height,
                            },
                            AbsoluteAxis::Vertical,
                        )
                    })
                }
            });
        }

        // Apply height based on stretch alignment if:
        //  - Alignment style is "stretch"
        //  - The node is not absolutely positioned
        //  - The node does not have auto margins in this axis.
        if item.margin.top.is_some()
            && item.margin.bottom.is_some()
            && item.alignment_styles.vertical == AlignSelf::STRETCH
            && item.position != Position::Absolute
        {
            return Some(item.grid_area_minus_item_margins_size.height);
        }

        None
    });
    // Reapply aspect ratio after stretch and absolute position height adjustments
    let Size { width, height } =
        Size { width, height }.maybe_apply_box_sizing_aspect_ratio(item.aspect_ratio, item.box_sizing_adjustment);

    // Clamp size by min and max width/height. A table cell's stretched width passes its max
    // width, which capped only its contributions ([`GridItemStyle::stretch_past_max_width`]).
    let stretched_width = item.inherent_size.width.is_none()
        && !width_is_keyword
        && item.margin.left.is_some()
        && item.margin.right.is_some()
        && item.alignment_styles.horizontal == AlignSelf::STRETCH
        && item.position != Position::Absolute
        && item.aspect_ratio.is_none();
    let max_size = if item.stretch_past_max_width && stretched_width {
        Size { width: None, height: item.max_size.height }
    } else {
        item.max_size
    };
    let unclamped_height = height;
    let min_size = item.min_size;
    let (min_size, max_size) = match item.min_max_style {
        Some((min_style, max_style)) => {
            let width = width.maybe_clamp(min_size.width, max_size.width);
            resolve_height_keywords(tree, node, &item, width, height, (min_style, max_style), (min_size, max_size))
        }
        None => (min_size, max_size),
    };
    // A content keyword's min height over the max is the height, and the item is laid out at it: laid
    // out at its own, it is held by the max, which its style has and the keyword's height it has not.
    let height = height.or(match (item.min_max_style, min_size.height, max_size.height) {
        (Some(_), Some(min), Some(max)) if max <= min => Some(min),
        _ => None,
    });
    let Size { width, height } = Size { width, height }.maybe_clamp(min_size, max_size);
    // A table takes a stretch whole, and its own `height` as it is: it clamps its table box by its
    // own min and max, a `stretch` one with its captions taken out of it (Chrome 159, rinch #2596,
    // #3857). Clamped here, a 100px `height` under `min-height: stretch` came out at the room,
    // as its table box's.
    let height = if item.resolves_own_height { unclamped_height } else { height };

    // An absolutely positioned box (a table too, which its insets place only, rinch #2403) is
    // measured and laid out in the room its insets and margins leave in its area. Its measured
    // size is clamped by its min and max before it is laid out, so that its content is laid out
    // in the box it gets: a `min-height: stretch` box is laid out at its area's height, which
    // its own layout cannot find, not at its content's and grown after (rinch #3844). A table's
    // measured height is its wrapper's, captions included, and it applies its own min and max to
    // its table box, so that height is not clamped again (as in the block container).
    let size = if item.position == Position::Absolute && (width.is_none() || height.is_none()) {
        let measured = measure_item_size_both(
            tree,
            node,
            Size { width, height },
            item.grid_area_size.map(Option::Some),
            item.item_room.map(AvailableSpace::Definite),
        );
        let clamped = measured.maybe_clamp(min_size, max_size);
        // A table's height is its wrapper's: one it was handed, or the one it measured, clamped by
        // its `stretch` min and max only, which are its wrapper's too. It resolves those itself
        // but in an axis its insets leave static, whose room is found here (rinch #3857).
        let height = match height {
            Some(height) if height_is_outer => height,
            _ if item.resolves_own_height => {
                let (min, max) = stretch_height_limits(item.min_max_style, (min_size.height, max_size.height));
                measured.height.maybe_clamp(min, max)
            }
            _ => clamped.height,
        };
        height_is_outer |= item.resolves_own_height;
        Size { width: Some(clamped.width), height: Some(height) }
    } else {
        Size { width, height }
    };

    let height_is_definite = item.position != Position::Absolute
        || absolute_height_is_definite(height, item.height_style, item.resolves_own_height);
    let layout_output = lay_out_item(tree, node, size, &item, height_is_outer, height_is_definite);

    // Resolve final size
    let Size { mut width, mut height } = size.unwrap_or(layout_output.size).maybe_clamp(min_size, max_size);
    // RINCH: a table is as tall as it laid itself out: never shorter than its rows, whatever
    // height its area hands it (rinch #2358), and its table box clamped by its own min and max
    // under a wrapper's height it was handed (rinch #3857). It is never narrower than its columns'
    // minimum, whatever width (rinch #2328, #2395): it overflows a smaller track, as in Chrome 156.
    if item.resolves_own_height {
        height = layout_output.size.height;
    }
    if item.resolves_own_width {
        width = f32_max(width, layout_output.size.width);
    }

    place_grid_item(
        tree,
        node,
        order,
        grid_area,
        &item,
        Size { width, height },
        &layout_output,
        baseline_shim,
        direction,
        container_border_box_width,
        container_border,
        #[cfg(feature = "content_size")]
        container_is_scroll_container,
    )
}

/// What [`align_and_position_item`] finds from a grid item's style before laying it out
struct GridItemSizing {
    /// The size of the item's grid area
    grid_area_size: Size<f32>,
    /// The item's `overflow`
    overflow: Point<Overflow>,
    /// The item's `contain`
    #[cfg(feature = "content_size")]
    contain: Contain,
    /// The item's scrollbar width
    scrollbar_width: f32,
    /// The item's aspect ratio
    aspect_ratio: Option<f32>,
    /// The padding and border a `content-box` size leaves out
    box_sizing_adjustment: Size<f32>,
    /// The item's `justify-self`, resolved against its direction
    justify_self: Option<AlignSelf>,
    /// The item's `align-self`
    align_self: Option<AlignSelf>,
    /// The item's `position`
    position: Position,
    /// Whether a stretched width passes the item's max width
    stretch_past_max_width: bool,
    /// Whether the item resolves its own height (a table)
    resolves_own_height: bool,
    /// Whether the item resolves its own width (a table)
    resolves_own_width: bool,
    /// The item's horizontal insets
    inset_horizontal: Line<Option<f32>>,
    /// The item's vertical insets
    inset_vertical: Line<Option<f32>>,
    /// The item's resolved padding
    padding: Rect<f32>,
    /// The item's resolved border
    border: Rect<f32>,
    /// The item's size from its style
    inherent_size: Size<Option<f32>>,
    /// The item's `height`
    height_style: Dimension,
    /// The item's min size
    min_size: Size<Option<f32>>,
    /// The item's max size
    max_size: Size<Option<f32>>,
    /// The item's alignment in each axis
    alignment_styles: InBothAbsAxis<AlignSelf>,
    /// The item's margins (`None` where `auto`)
    margin: Rect<Option<f32>>,
    /// The grid area less the item's margins
    grid_area_minus_item_margins_size: Size<f32>,
    /// The room the item is sized in
    item_room: Size<f32>,
    /// RINCH (rinch #1275): the item's `min_size` and `max_size` styles, where one of them is a
    /// sizing keyword. Its width ones are resolved into `min_size` and `max_size` already; its
    /// height ones once its width is known ([`resolve_height_keywords`]).
    min_max_style: Option<(Size<Dimension>, Size<Dimension>)>,
    /// The item's width as a sizing keyword, where it has no definite width
    keyword_width: Option<Option<SizingKeywordResolution>>,
    /// The item's height as a sizing keyword, where it has no definite height
    keyword_height: Option<Option<SizingKeywordResolution>>,
}

/// Resolve a grid item's sizes, alignment and margins from its style, before it is laid out
#[inline(never)]
fn resolve_grid_item(
    tree: &mut impl LayoutGridContainer,
    node: NodeId,
    grid_area: Rect<f32>,
    container_alignment_styles: InBothAbsAxis<Option<AlignItems>>,
    baseline_shim: f32,
    direction: Direction,
) -> GridItemSizing {
    let grid_area_size = Size { width: grid_area.right - grid_area.left, height: grid_area.bottom - grid_area.top };

    let style = tree.get_grid_child_style(node);

    let overflow = style.overflow();
    #[cfg(feature = "content_size")]
    let contain = style.contain();
    let scrollbar_width = style.scrollbar_width();
    let aspect_ratio = style.aspect_ratio();
    // Resolve writing-mode-relative self-start/self-end keywords against the item's own
    // direction. The horizontal axis is the inline axis (Taffy only supports horizontal-tb);
    // the vertical (block) axis resolves them to plain start/end.
    let item_direction = style.direction();
    let justify_self = style.justify_self().map(|align| align.resolve_self_relative(item_direction, direction, true));
    let align_self = style.align_self().map(|align| align.resolve_self_relative(item_direction, direction, false));
    let container_alignment_styles = InBothAbsAxis {
        horizontal: container_alignment_styles
            .horizontal
            .map(|align| align.resolve_self_relative(item_direction, direction, true)),
        vertical: container_alignment_styles
            .vertical
            .map(|align| align.resolve_self_relative(item_direction, direction, false)),
    };

    let position = style.position();
    let stretch_past_max_width = style.stretch_past_max_width();
    // RINCH: a replaced element's `normal` is `start` ([`GridItemStyle::normal_aligns_as_start`]),
    // in flow only: an absolutely positioned item's `normal` is left as it was.
    let normal_aligns_as_start = style.normal_aligns_as_start() && style.position() != Position::Absolute;
    let resolves_own_height = style.resolves_own_height();
    let resolves_own_width = style.resolves_own_width();
    let inset_horizontal = style
        .inset()
        .horizontal_components()
        .map(|size| size.resolve_to_option(grid_area_size.width, |val, basis| tree.calc(val, basis)));
    let inset_vertical = style
        .inset()
        .vertical_components()
        .map(|size| size.resolve_to_option(grid_area_size.height, |val, basis| tree.calc(val, basis)));
    let padding =
        style.padding().map(|p| p.resolve_or_zero(Some(grid_area_size.width), |val, basis| tree.calc(val, basis)));
    let border =
        style.border().map(|p| p.resolve_or_zero(Some(grid_area_size.width), |val, basis| tree.calc(val, basis)));
    let padding_border_size = (padding + border).sum_axes();

    let box_sizing_adjustment =
        if style.box_sizing() == BoxSizing::ContentBox { padding_border_size } else { Size::ZERO };

    let size_style = style.size();
    let inherent_size = size_style
        .maybe_resolve(grid_area_size, |val, basis| tree.calc(val, basis))
        .maybe_apply_aspect_ratio(aspect_ratio)
        .maybe_add(box_sizing_adjustment);
    let min_max_style =
        has_min_max_keyword(style.min_size(), style.max_size()).then(|| (style.min_size(), style.max_size()));
    let mut min_size = style
        .min_size()
        .maybe_resolve(grid_area_size, |val, basis| tree.calc(val, basis))
        .maybe_add(box_sizing_adjustment)
        .or(padding_border_size.map(Some))
        .maybe_max(padding_border_size)
        .maybe_apply_aspect_ratio(aspect_ratio);
    let mut max_size = style
        .max_size()
        .maybe_resolve(grid_area_size, |val, basis| tree.calc(val, basis))
        .maybe_transfer_aspect_ratio(
            style.size().maybe_resolve(grid_area_size, |val, basis| tree.calc(val, basis)),
            aspect_ratio,
        )
        .maybe_add(box_sizing_adjustment);

    // Resolve default alignment styles if they are set on neither the parent or the node itself
    // Note: if the child has a preferred aspect ratio but neither width or height are set, then the width is stretched
    // and the then height is calculated from the width according the aspect ratio
    // See: https://www.w3.org/TR/css-grid-1/#grid-item-sizing
    let alignment_styles = InBothAbsAxis {
        horizontal: justify_self.or(container_alignment_styles.horizontal).unwrap_or_else(|| {
            if inherent_size.width.is_some() || size_style.width.is_sizing_keyword() || normal_aligns_as_start {
                AlignSelf::START
            } else {
                AlignSelf::STRETCH
            }
        }),
        vertical: align_self.or(container_alignment_styles.vertical).unwrap_or_else(|| {
            if inherent_size.height.is_some()
                || size_style.height.is_sizing_keyword()
                || aspect_ratio.is_some()
                || normal_aligns_as_start
            {
                AlignSelf::START
            } else {
                AlignSelf::STRETCH
            }
        }),
    };

    // Note: This is not a bug. It is part of the CSS spec that both horizontal and vertical margins
    // resolve against the WIDTH of the grid area.
    let margin =
        style.margin().map(|margin| margin.resolve_to_option(grid_area_size.width, |val, basis| tree.calc(val, basis)));

    drop(style);

    let grid_area_minus_item_margins_size = Size {
        width: grid_area_size.width.maybe_sub(margin.left).maybe_sub(margin.right),
        height: grid_area_size.height.maybe_sub(margin.top).maybe_sub(margin.bottom) - baseline_shim,
    };

    // RINCH: the room an absolutely positioned box is sized in is its grid area (its containing
    // block, css-grid-1 §9.1) less its margins **and its insets**, a missing inset counting as
    // zero (CSS 2.1 §10.3.7; rinch #2377). An `auto` width shrinks to fit in it, and a `stretch` or
    // `fit-content` width resolves against it. Chrome 153: `grid-column: 2; left: 5px` with
    // `margin: 0 17px 0 23px` in a 308px area wraps its text at 263, not at 268. An in-flow item has
    // no insets (they offset it after layout), so it keeps the area less its margins.
    let item_room = if position == Position::Absolute {
        Size {
            width: f32_max(
                grid_area_minus_item_margins_size.width
                    - inset_horizontal.start.unwrap_or(0.0)
                    - inset_horizontal.end.unwrap_or(0.0),
                0.0,
            ),
            height: f32_max(
                grid_area_minus_item_margins_size.height
                    - inset_vertical.start.unwrap_or(0.0)
                    - inset_vertical.end.unwrap_or(0.0),
                0.0,
            ),
        }
    } else {
        grid_area_minus_item_margins_size
    };

    // A size that is a sizing keyword (min-content, max-content, fit-content,
    // fit-content(...), stretch) either resolves to an exact size or is resolved
    // by measuring the item under the corresponding available space constraint
    let keyword_width = inherent_size
        .width
        .is_none()
        .then(|| resolve_sizing_keyword(size_style.width, Some(item_room.width), Some(grid_area_size.width)));
    let keyword_height = inherent_size
        .height
        .is_none()
        .then(|| resolve_sizing_keyword(size_style.height, Some(item_room.height), Some(grid_area_size.height)));

    // RINCH (rinch #1275): a `min-width`/`max-width` that is a sizing keyword
    if let Some(styles) = min_max_style {
        (min_size, max_size) = resolve_width_keywords(
            tree,
            node,
            styles,
            (grid_area_size, item_room),
            padding_border_size.width,
            (min_size, max_size),
        );
    }

    GridItemSizing {
        grid_area_size,
        overflow,
        #[cfg(feature = "content_size")]
        contain,
        scrollbar_width,
        aspect_ratio,
        box_sizing_adjustment,
        justify_self,
        align_self,
        position,
        stretch_past_max_width,
        resolves_own_height,
        resolves_own_width,
        inset_horizontal,
        inset_vertical,
        padding,
        border,
        inherent_size,
        height_style: size_style.height,
        min_size,
        max_size,
        min_max_style,
        alignment_styles,
        margin,
        grid_area_minus_item_margins_size,
        item_room,
        keyword_width,
        keyword_height,
    }
}

/// Align a laid out grid item within its grid area, and set its final layout; returns its
/// contribution to the container's scrollable overflow, its y position and its height
#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn place_grid_item(
    tree: &mut impl LayoutGridContainer,
    node: NodeId,
    order: u32,
    grid_area: Rect<f32>,
    item: &GridItemSizing,
    size: Size<f32>,
    layout_output: &LayoutOutput,
    baseline_shim: f32,
    direction: Direction,
    container_border_box_width: f32,
    container_border: Rect<f32>,
    #[cfg(feature = "content_size")] container_is_scroll_container: bool,
) -> PlacedItem {
    let GridItemSizing {
        overflow,
        #[cfg(feature = "content_size")]
        contain,
        scrollbar_width,
        justify_self,
        align_self,
        position,
        inset_horizontal,
        inset_vertical,
        padding,
        border,
        alignment_styles,
        margin,
        ..
    } = *item;
    let Size { width, height } = size;
    let (x, x_margin) = align_item_within_area(
        Line { start: grid_area.left, end: grid_area.right },
        justify_self.unwrap_or(alignment_styles.horizontal),
        width,
        position,
        inset_horizontal,
        margin.horizontal_components(),
        0.0,
        direction,
    );
    let (y, y_margin) = align_item_within_area(
        Line { start: grid_area.top, end: grid_area.bottom },
        align_self.unwrap_or(alignment_styles.vertical),
        height,
        position,
        inset_vertical,
        margin.vertical_components(),
        baseline_shim,
        Direction::Ltr,
    );

    let scrollbar_size = Size {
        width: if overflow.y == Overflow::Scroll { scrollbar_width } else { 0.0 },
        height: if overflow.x == Overflow::Scroll { scrollbar_width } else { 0.0 },
    };

    let resolved_margin = Rect { left: x_margin.start, right: x_margin.end, top: y_margin.start, bottom: y_margin.end };

    tree.set_unrounded_layout(
        node,
        &Layout {
            order,
            location: Point { x, y },
            size: Size { width, height },
            #[cfg(feature = "content_size")]
            scrollable_overflow_rect: layout_output.scrollable_overflow_rect,
            scrollbar_size,
            padding,
            border,
            margin: resolved_margin,
        },
    );

    #[cfg(feature = "content_size")]
    let contribution = {
        // Contributions to the container's scrollable overflow rect are measured from the
        // container's padding-box origin (mirrored for RTL), matching the scrollable overflow region.
        let contribution_location = if direction.is_rtl() {
            Point { x: container_border_box_width - (x + width) - container_border.right, y: y - container_border.top }
        } else {
            Point { x: x - container_border.left, y: y - container_border.top }
        };
        compute_scrollable_overflow_contribution(
            contribution_location,
            Size { width, height },
            layout_output.scrollable_overflow_rect,
            overflow,
            contain,
            container_is_scroll_container,
        )
    };
    PlacedItem {
        #[cfg(feature = "content_size")]
        overflow: contribution,
        y,
        height,
        first_baseline: layout_output.baselines.first,
        bottom_inset: padding.bottom + border.bottom,
    }
}

/// Measure a grid item in both axes (its own function, so that the tree's measuring code is on
/// the stack only while it measures)
#[inline(never)]
fn measure_item_size_both(
    tree: &mut impl LayoutGridContainer,
    node: NodeId,
    known_dimensions: Size<Option<f32>>,
    parent_size: Size<Option<f32>>,
    available_space: Size<AvailableSpace>,
) -> Size<f32> {
    tree.measure_child_size_both(
        node,
        known_dimensions,
        parent_size,
        available_space,
        SizingMode::InherentSize,
        Line::FALSE,
    )
}

/// Measure a grid item in one axis (see [`measure_item_size_both`])
#[inline(never)]
fn measure_item_size(
    tree: &mut impl LayoutGridContainer,
    node: NodeId,
    known_dimensions: Size<Option<f32>>,
    parent_size: Size<Option<f32>>,
    available_space: Size<AvailableSpace>,
    axis: AbsoluteAxis,
) -> f32 {
    tree.measure_child_size(
        node,
        known_dimensions,
        parent_size,
        available_space,
        SizingMode::InherentSize,
        axis,
        Line::FALSE,
    )
}

/// Lay a grid item out at its final size (see [`measure_item_size_both`])
#[inline(never)]
fn lay_out_item(
    tree: &mut impl LayoutGridContainer,
    node: NodeId,
    size: Size<Option<f32>>,
    item: &GridItemSizing,
    height_is_outer: bool,
    height_is_definite: bool,
) -> LayoutOutput {
    tree.perform_child_layout_with_outer_height(
        node,
        size,
        item.grid_area_size.map(Option::Some),
        item.item_room.map(AvailableSpace::Definite),
        SizingMode::InherentSize,
        Line::FALSE,
        height_is_outer,
        height_is_definite,
    )
}
