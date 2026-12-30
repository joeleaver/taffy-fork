//! Shared resolution logic for sizing keywords (`min-content`, `max-content`, `fit-content`,
//! `fit-content(...)`, and `stretch`) on the `width`/`height` style properties
use crate::geometry::{AbsoluteAxis, Line, Rect, Size};
use crate::style::{AvailableSpace, CoreStyle, Position};
use crate::tree::{LayoutInput, LayoutPartialTree, LayoutPartialTreeExt, NodeId, SizingMode};
use crate::util::sys::f32_max;
use crate::util::ResolveOrZero;
use crate::{CompactLength, Dimension};

/// How a sizing keyword resolves to a used size
#[derive(Clone, Copy)]
pub(crate) enum SizingKeywordResolution {
    /// The size is the result of measuring the item under the given available space constraint
    Measure(AvailableSpace),
    /// The size resolves to an exact value without measuring the item
    Exact(f32),
}

/// Resolve an item's size style in one axis if it is a sizing keyword (`min-content`,
/// `max-content`, `fit-content`, `fit-content(...)`, or `stretch`).
///
/// - `stretch_size` is the size the item would take if stretched to fill the available space
///   (available space minus margins). Used by `fit-content` and `stretch`.
/// - `percent_resolution_basis` is the size that percentages resolve against in this axis.
///   Used by `fit-content(<percentage>)`.
///
/// Returns `None` if the size style is not a sizing keyword, or if it cannot
/// be resolved in the current context (in which case it behaves as `auto`).
#[inline]
pub(crate) fn resolve_sizing_keyword(
    style: Dimension,
    stretch_size: Option<f32>,
    percent_resolution_basis: Option<f32>,
) -> Option<SizingKeywordResolution> {
    match style.tag() {
        CompactLength::MIN_CONTENT_TAG => Some(SizingKeywordResolution::Measure(AvailableSpace::MinContent)),
        CompactLength::MAX_CONTENT_TAG => Some(SizingKeywordResolution::Measure(AvailableSpace::MaxContent)),
        CompactLength::FIT_CONTENT_PX_TAG => {
            Some(SizingKeywordResolution::Measure(AvailableSpace::Definite(style.value())))
        }
        CompactLength::FIT_CONTENT_PERCENT_TAG => percent_resolution_basis
            .map(|basis| SizingKeywordResolution::Measure(AvailableSpace::Definite(basis * style.value()))),
        CompactLength::FIT_CONTENT_KEYWORD_TAG => {
            stretch_size.map(|size| SizingKeywordResolution::Measure(AvailableSpace::Definite(size)))
        }
        CompactLength::STRETCH_TAG => stretch_size.map(SizingKeywordResolution::Exact),
        _ => None,
    }
}

/// RINCH (rinch #1275): resolve an item's `min-width`/`max-width`/`min-height`/`max-height` in
/// `axis` when it is a sizing keyword, to the border-box size it stands for (css-sizing-3 §3.1,
/// css-sizing-4 §4):
///
/// - `min-content` and `max-content` are the item measured under that constraint. In the block
///   axis both are the item's content height at its width (`known_dimensions` in the other axis).
/// - `fit-content` is the item measured in `stretch_size`, or, where that is indefinite, under
///   the constraint `available_space` puts it under (an intrinsic sizing pass).
///   `fit-content(<length-percentage>)` is measured in that length.
/// - `stretch` is `stretch_size`; where that is indefinite it is no constraint, as `auto`/`none`.
///
/// The item is measured in [`SizingMode::ContentSize`], so its own `width`/`height` does not
/// stand in for the size of its content: a `height: 10px; min-height: min-content` box holding
/// 40px of content is 40 tall, in Chrome 159 too. In the block axis it is measured without the
/// parent's height, which its content's height does not depend on: its own `max-height: 40%`,
/// resolved against that, held the content it measures, and a `min-height: min-content` with it,
/// where a min height wins over a max (rinch #3857).
///
/// Returns `None` when `style` is not a sizing keyword, which the caller resolves as a length,
/// percentage or `auto` as before.
#[allow(clippy::too_many_arguments)]
pub(crate) fn resolve_min_max_keyword(
    tree: &mut impl LayoutPartialTree,
    node: NodeId,
    style: Dimension,
    axis: AbsoluteAxis,
    known_dimensions: Size<Option<f32>>,
    parent_size: Size<Option<f32>>,
    available_space: Size<AvailableSpace>,
    stretch_size: Option<f32>,
) -> Option<f32> {
    let available = match style.tag() {
        CompactLength::MIN_CONTENT_TAG => AvailableSpace::MinContent,
        CompactLength::MAX_CONTENT_TAG => AvailableSpace::MaxContent,
        CompactLength::FIT_CONTENT_KEYWORD_TAG => {
            stretch_size.map(AvailableSpace::Definite).unwrap_or(available_space.get_abs(axis))
        }
        CompactLength::FIT_CONTENT_PX_TAG => AvailableSpace::Definite(style.value()),
        CompactLength::FIT_CONTENT_PERCENT_TAG => AvailableSpace::Definite(parent_size.get_abs(axis)? * style.value()),
        CompactLength::STRETCH_TAG => return stretch_size.map(|size| f32_max(size, 0.0)),
        _ => return None,
    };
    let (known_dimensions, parent_size, available_space) = match axis {
        AbsoluteAxis::Horizontal => (
            Size { width: None, height: known_dimensions.height },
            parent_size,
            Size { width: available, height: available_space.height },
        ),
        AbsoluteAxis::Vertical => (
            Size { width: known_dimensions.width, height: None },
            Size { width: parent_size.width, height: None },
            Size {
                width: known_dimensions.width.map(AvailableSpace::Definite).unwrap_or(available_space.width),
                height: available,
            },
        ),
    };
    Some(tree.measure_child_size(
        node,
        known_dimensions,
        parent_size,
        available_space,
        SizingMode::ContentSize,
        axis,
        Line::FALSE,
    ))
}

/// RINCH (rinch #1275): whether any of `min` and `max` is a sizing keyword, which
/// [`resolve_min_max_keyword`] resolves. A layout algorithm asks this once per item, so that an
/// item without one (nearly every item) is not measured or looked at again.
#[inline]
pub(crate) fn has_min_max_keyword(min: Size<Dimension>, max: Size<Dimension>) -> bool {
    min.width.is_sizing_keyword()
        || min.height.is_sizing_keyword()
        || max.width.is_sizing_keyword()
        || max.height.is_sizing_keyword()
}

/// RINCH (rinch #1275): `sizes`, a child's min and max size, with its `min-*`/`max-*` sizing
/// keywords (`styles`) in `axis` resolved into them by [`resolve_min_max_keyword`], at
/// `known_width` in the block axis. Where `measure_content` is false only a `stretch` is
/// resolved: the child's size in that axis is its content's, which a content keyword is anyway.
#[allow(clippy::too_many_arguments)]
#[inline(never)]
pub(crate) fn resolve_min_max_keywords_in_axis(
    tree: &mut impl LayoutPartialTree,
    node: NodeId,
    (min_style, max_style): (Size<Dimension>, Size<Dimension>),
    axis: AbsoluteAxis,
    known_width: Option<f32>,
    parent_size: Size<Option<f32>>,
    available_space: Size<AvailableSpace>,
    stretch: Option<f32>,
    measure_content: bool,
    (mut min_size, mut max_size): (Size<Option<f32>>, Size<Option<f32>>),
) -> (Size<Option<f32>>, Size<Option<f32>>) {
    let (min_style, max_style) = (min_style.get_abs(axis), max_style.get_abs(axis));
    let mut resolve = |style: Dimension| {
        if !measure_content && !style.is_stretch() {
            return None;
        }
        let known = Size { width: known_width, height: None };
        resolve_min_max_keyword(tree, node, style, axis, known, parent_size, available_space, stretch)
    };
    if min_style.is_sizing_keyword() {
        min_size.set_abs(axis, resolve(min_style));
    }
    if max_style.is_sizing_keyword() {
        max_size.set_abs(axis, resolve(max_style));
    }
    (min_size, max_size)
}

/// RINCH (rinch #1275): an absolutely positioned child's min and max size (`sizes`) with its
/// sizing keywords in `axis` resolved ([`resolve_min_max_keywords_in_axis`]) against its
/// containing block `area_size` less its insets and margins, its min size never under its
/// padding and border.
#[allow(clippy::too_many_arguments)]
pub(crate) fn resolve_absolute_min_max_keywords(
    tree: &mut impl LayoutPartialTree,
    node: NodeId,
    styles: (Size<Dimension>, Size<Dimension>),
    axis: AbsoluteAxis,
    known_width: Option<f32>,
    area_size: Size<f32>,
    (inset, margin): (Rect<Option<f32>>, Rect<Option<f32>>),
    measure_content: bool,
    padding_border: Size<f32>,
    sizes: (Size<Option<f32>>, Size<Option<f32>>),
) -> (Size<Option<f32>>, Size<Option<f32>>) {
    let room = |size: f32, a: Option<f32>, b: Option<f32>, c: Option<f32>, d: Option<f32>| {
        f32_max(size - a.unwrap_or(0.0) - b.unwrap_or(0.0) - c.unwrap_or(0.0) - d.unwrap_or(0.0), 0.0)
    };
    let stretch = Size {
        width: room(area_size.width, inset.left, inset.right, margin.left, margin.right),
        height: room(area_size.height, inset.top, inset.bottom, margin.top, margin.bottom),
    };
    let (mut min_size, max_size) = resolve_min_max_keywords_in_axis(
        tree,
        node,
        styles,
        axis,
        known_width,
        area_size.map(Some),
        stretch.map(AvailableSpace::Definite),
        Some(stretch.get_abs(axis)),
        measure_content,
        sizes,
    );
    min_size.set_abs(axis, Some(min_size.get_abs(axis).unwrap_or(0.0).max(padding_border.get_abs(axis))));
    (min_size, max_size)
}

/// RINCH (rinch #1275): a node's own resolved `min_size` and `max_size` with a `stretch` in them
/// resolved: its containing block's size (`parent_size`) less its own margins, and for an
/// absolutely positioned node its insets too (an `auto` inset is 0), its border box filling what
/// is left in the axis. A layout algorithm resolves the node's other sizing keywords where it
/// sizes the node; `stretch` needs no measuring, and a node whose own content sets its size (an
/// `auto` height in a block container) is held by it only here. A node with no `stretch` min or
/// max (nearly every node) resolves nothing.
///
/// RINCH (rinch #3824): an absolutely positioned node's axis whose insets are both `auto` is
/// left to its parent, which resolves its min and max keywords from its static position
/// (`resolve_absolute_min_max_keywords`, and the grid's `item_alignment`): the room runs from
/// there, which only the parent knows, and taking the whole containing block here made a
/// measured box too wide (Chrome 159: `min-width: stretch` after a static position 20px in is
/// 20px narrower than the containing block). The parent clamps the measured size by them and
/// lays the node out at the size it found.
#[inline]
pub(crate) fn with_own_stretch(
    (mut min_size, mut max_size): (Size<Option<f32>>, Size<Option<f32>>),
    style: &impl CoreStyle,
    inputs: &LayoutInput,
    calc: &dyn Fn(*const (), f32) -> f32,
) -> (Size<Option<f32>>, Size<Option<f32>>) {
    let (min_style, max_style) = (style.min_size(), style.max_size());
    let any = |s: Size<Dimension>| s.width.is_stretch() || s.height.is_stretch();
    if !any(min_style) && !any(max_style) {
        return (min_size, max_size);
    }
    let parent_size = inputs.parent_size;
    let mut margin = style.margin().resolve_or_zero(parent_size.width, calc);
    // RINCH (rinch #3824): the margins the block container leaves out of the room
    let ignored = inputs.block_stretch_ignores_margins;
    if ignored.start {
        margin.top = 0.0;
    }
    if ignored.end {
        margin.bottom = 0.0;
    }
    let mut taken = margin.sum_axes();
    let absolute = style.position() == Position::Absolute;
    let inset = style.inset();
    if absolute {
        taken = taken + inset.resolve_or_zero(parent_size, calc).sum_axes();
    }
    let static_axis = Size {
        width: absolute && inset.left.is_auto() && inset.right.is_auto(),
        height: absolute && inset.top.is_auto() && inset.bottom.is_auto(),
    };
    for axis in [AbsoluteAxis::Horizontal, AbsoluteAxis::Vertical] {
        if static_axis.get_abs(axis) {
            continue;
        }
        let stretch = || parent_size.get_abs(axis).map(|size| (size - taken.get_abs(axis)).max(0.0));
        if min_style.get_abs(axis).is_stretch() {
            min_size.set_abs(axis, stretch());
        }
        if max_style.get_abs(axis).is_stretch() {
            max_size.set_abs(axis, stretch());
        }
    }
    (min_size, max_size)
}

/// RINCH (rinch #3857): which of a table's resolved min and max heights are its wrapper's: a
/// `stretch` one, the room it fills, captions included (Chrome 159). A length or percentage is its
/// table box's, which the table applies itself, so a parent clamps the wrapper's height it hands a
/// table by these only.
pub(crate) fn stretch_height_limits(
    min_max_style: Option<(Size<Dimension>, Size<Dimension>)>,
    (min, max): (Option<f32>, Option<f32>),
) -> (Option<f32>, Option<f32>) {
    match min_max_style {
        Some((min_style, max_style)) => {
            (min.filter(|_| min_style.height.is_stretch()), max.filter(|_| max_style.height.is_stretch()))
        }
        None => (None, None),
    }
}

/// Resolve the sizing keywords (`min-content`, `max-content`, `fit-content`, `fit-content(...)`,
/// and `stretch`) on the size styles of an absolutely positioned item, filling in the
/// corresponding `known_dimensions` axes.
///
/// - `area_size` is the size of the item's containing block (which insets and percentages
///   resolve against).
/// - The stretch size in each axis is the containing block minus the item's insets and margins
///   in that axis.
#[allow(clippy::too_many_arguments)]
pub(crate) fn resolve_absolute_sizing_keywords(
    tree: &mut impl LayoutPartialTree,
    node: NodeId,
    known_dimensions: &mut Size<Option<f32>>,
    size_style: Size<Dimension>,
    area_size: Size<f32>,
    inset: Rect<Option<f32>>,
    margin: Rect<Option<f32>>,
    sizing_mode: SizingMode,
) {
    let stretch_size = Size {
        width: f32_max(
            area_size.width
                - inset.left.unwrap_or(0.0)
                - inset.right.unwrap_or(0.0)
                - margin.left.unwrap_or(0.0)
                - margin.right.unwrap_or(0.0),
            0.0,
        ),
        height: f32_max(
            area_size.height
                - inset.top.unwrap_or(0.0)
                - inset.bottom.unwrap_or(0.0)
                - margin.top.unwrap_or(0.0)
                - margin.bottom.unwrap_or(0.0),
            0.0,
        ),
    };

    let keyword_width = if known_dimensions.width.is_none() {
        resolve_sizing_keyword(size_style.width, Some(stretch_size.width), Some(area_size.width))
    } else {
        None
    };
    let keyword_height = if known_dimensions.height.is_none() {
        resolve_sizing_keyword(size_style.height, Some(stretch_size.height), Some(area_size.height))
    } else {
        None
    };

    match (keyword_width, keyword_height) {
        // If both axes need to be measured then resolve them with a single measure call
        (
            Some(SizingKeywordResolution::Measure(available_width)),
            Some(SizingKeywordResolution::Measure(available_height)),
        ) => {
            let measured_size = tree.measure_child_size_both(
                node,
                Size::NONE,
                area_size.map(Some),
                Size { width: available_width, height: available_height },
                sizing_mode,
                Line::FALSE,
            );
            *known_dimensions = measured_size.map(Some);
        }
        (keyword_width, keyword_height) => {
            if let Some(resolution) = keyword_width {
                known_dimensions.width = Some(match resolution {
                    SizingKeywordResolution::Exact(width) => width,
                    SizingKeywordResolution::Measure(available_width) => tree.measure_child_size(
                        node,
                        *known_dimensions,
                        area_size.map(Some),
                        Size { width: available_width, height: AvailableSpace::Definite(stretch_size.height) },
                        sizing_mode,
                        AbsoluteAxis::Horizontal,
                        Line::FALSE,
                    ),
                });
            }
            if let Some(resolution) = keyword_height {
                known_dimensions.height = Some(match resolution {
                    SizingKeywordResolution::Exact(height) => height,
                    SizingKeywordResolution::Measure(available_height) => tree.measure_child_size(
                        node,
                        *known_dimensions,
                        area_size.map(Some),
                        Size {
                            width: known_dimensions
                                .width
                                .map(AvailableSpace::Definite)
                                .unwrap_or(AvailableSpace::Definite(stretch_size.width)),
                            height: available_height,
                        },
                        sizing_mode,
                        AbsoluteAxis::Vertical,
                        Line::FALSE,
                    ),
                });
            }
        }
    }
}

/// RINCH (rinch #3944): whether an absolutely positioned box's height is definite: found from its
/// `height`, its insets or its aspect ratio before it was measured (`known_height`), and not its
/// content's, which a `min-content`, `max-content` or `fit-content` height is. A percentage inside
/// a box whose height is its content's is `auto`, and a grid's rows are not sized to fit it, even
/// where a `max-height` holds it (Chrome 159). A table sizes its own rows
/// ([`crate::CoreStyle::resolves_own_height`]).
pub(crate) fn absolute_height_is_definite(
    known_height: Option<f32>,
    height_style: Dimension,
    resolves_own_height: bool,
) -> bool {
    let is_content = height_style.is_sizing_keyword() && !height_style.is_stretch();
    resolves_own_height || (known_height.is_some() && !is_content)
}
