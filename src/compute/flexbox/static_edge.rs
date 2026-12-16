//! RINCH (rinch #3824): where an absolutely positioned child of a flex container with both
//! insets `auto` in an axis sits in its static-position rectangle, the container's content box
//! (css-flexbox-1 §4.1): at its physical start edge (left or top), its end edge, or centred.
//! The child is placed from it, and the room a `stretch` or `fit-content` size fills there is
//! the inset-modified containing block that alignment gives (css-position-3 §4.1).
use super::AlgoConstants;
use crate::compute::common::alignment::resolve_self_alignment_safety;
use crate::geometry::{Rect, Size};
use crate::style::{AlignContentKeyword, AlignItemsKeyword, AlignSelf, JustifyContent};
use crate::util::sys::f32_max;

/// The edge of the static-position rectangle a child is aligned to, in one axis
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum StaticEdge {
    /// The physical start edge (left or top)
    Start,
    /// The physical end edge (right or bottom)
    End,
    /// Centred
    Center,
}

/// The child's main-axis edge, from the container's `justify-content`. `start`/`end` are
/// writing-mode relative (they flip for RTL but not for reversed flex directions), whereas
/// `flex-start`/`flex-end` and the distributed keywords' fallbacks are flex-relative. `stretch`
/// is invalid for `justify-content` in flexbox and is `flex-start`.
pub(super) fn main_static_edge(constants: &AlgoConstants, main_is_rtl: bool, flex_start_reversed: bool) -> StaticEdge {
    let keyword = constants.justify_content.unwrap_or(JustifyContent::FLEX_START).keyword();
    match (keyword, flex_start_reversed) {
        (AlignContentKeyword::SpaceBetween, false)
        | (AlignContentKeyword::Stretch, false)
        | (AlignContentKeyword::FlexStart, false)
        | (AlignContentKeyword::FlexEnd, true) => StaticEdge::Start,
        (AlignContentKeyword::Start, _) if !main_is_rtl => StaticEdge::Start,
        (AlignContentKeyword::End, _) if main_is_rtl => StaticEdge::Start,
        (AlignContentKeyword::Start | AlignContentKeyword::End, _) => StaticEdge::End,
        (AlignContentKeyword::FlexEnd, false)
        | (AlignContentKeyword::FlexStart, true)
        | (AlignContentKeyword::Stretch, true)
        | (AlignContentKeyword::SpaceBetween, true) => StaticEdge::End,
        (AlignContentKeyword::SpaceEvenly | AlignContentKeyword::SpaceAround | AlignContentKeyword::Center, _) => {
            StaticEdge::Center
        }
    }
}

/// The child's cross-axis edge, from its `align-self` (`keyword`, its overflow safety already
/// applied). `start`/`end` (and `baseline`, whose static-position fallback is `start`) are
/// writing-mode relative: they flip for RTL but not for `wrap-reverse`. `flex-start`/`flex-end`
/// and the `stretch` fallback are flex-relative; stretch alignment does not apply to an
/// absolutely positioned child (css-flexbox-1 §4.1, example 3).
pub(super) fn cross_static_edge(
    keyword: AlignItemsKeyword,
    cross_is_rtl: bool,
    flex_start_reversed: bool,
) -> StaticEdge {
    match (keyword, flex_start_reversed) {
        (AlignItemsKeyword::Start | AlignItemsKeyword::Baseline, _) if !cross_is_rtl => StaticEdge::Start,
        (AlignItemsKeyword::End, _) if cross_is_rtl => StaticEdge::Start,
        (AlignItemsKeyword::Start | AlignItemsKeyword::End | AlignItemsKeyword::Baseline, _) => StaticEdge::End,
        (AlignItemsKeyword::Stretch | AlignItemsKeyword::FlexStart, false) | (AlignItemsKeyword::FlexEnd, true) => {
            StaticEdge::Start
        }
        (AlignItemsKeyword::Stretch | AlignItemsKeyword::FlexStart, true) | (AlignItemsKeyword::FlexEnd, false) => {
            StaticEdge::End
        }
        (AlignItemsKeyword::Center, _) => StaticEdge::Center,
        // SelfStart/SelfEnd are resolved to Start/End against the item's own direction where
        // `align_self` is read.
        (AlignItemsKeyword::SelfStart | AlignItemsKeyword::SelfEnd, _) => unreachable!(),
    }
}

/// The child's border-box offset in one axis from the container's border-box start: `container`
/// is the container's border-box size, `inset` its content-box inset at the start and end,
/// `size` the child's border-box size and `margin` its margins at the start and end.
pub(super) fn static_offset(edge: StaticEdge, container: f32, inset: (f32, f32), size: f32, margin: (f32, f32)) -> f32 {
    match edge {
        StaticEdge::Start => inset.0 + margin.0,
        StaticEdge::End => container - inset.1 - size - margin.1,
        StaticEdge::Center => (container + inset.0 - inset.1 - size + margin.0 - margin.1) / 2.0,
    }
}

/// The insets, at the start and end of one axis, that the room a `stretch` or `fit-content`
/// size fills leaves out of the containing block (the container's padding box, `area` long):
/// `content` is how far the content box's start and end edges are in from the padding box's.
/// A start-aligned child has from the content box's start to the containing block's end, an
/// end-aligned one from the containing block's start to the content box's end, and a centred
/// one the widest span centred on the content box that stays inside the containing block.
/// Chrome 159 gives a `width: stretch; height: stretch` child of a 400x300 flex container with
/// 20px and 10px padding 420x310, and 440x320 under `justify-content: center; align-items:
/// center`.
pub(super) fn static_stretch_insets(edge: StaticEdge, area: f32, content: (f32, f32)) -> (f32, f32) {
    match edge {
        StaticEdge::Start => (content.0, 0.0),
        StaticEdge::End => (0.0, content.1),
        StaticEdge::Center => {
            let centre = (content.0 + area - content.1) / 2.0;
            let half = f32_max(0.0, centre.min(area - centre));
            (centre - half, area - centre - half)
        }
    }
}

/// `inset`, an absolutely positioned child's insets, with an axis whose insets are both `auto`
/// given the ones its static position stands for ([`static_stretch_insets`]), for the room a
/// `stretch` or `fit-content` size fills: `align_self` is the child's, `area` the containing
/// block (the container's padding box).
pub(super) fn stretch_insets(
    constants: &AlgoConstants,
    inset: Rect<Option<f32>>,
    align_self: AlignSelf,
    area: Size<f32>,
) -> Rect<Option<f32>> {
    let mut stretch = inset;
    let rtl = constants.layout_direction.is_rtl();
    let (inset_box, border, gutter) = (constants.content_box_inset, constants.border, constants.scrollbar_gutter);
    // How far the content box's edges are in from the padding box's: the vertical scrollbar's
    // gutter is at the inline end, the horizontal one's at the bottom
    let horizontal = (
        inset_box.left - border.left - if rtl { gutter.x } else { 0.0 },
        inset_box.right - border.right - if rtl { 0.0 } else { gutter.x },
    );
    let vertical = (inset_box.top - border.top, inset_box.bottom - border.bottom - gutter.y);
    let main_is_rtl = constants.is_row && rtl;
    let cross_is_rtl = !constants.is_row && rtl;
    let main = main_static_edge(constants, main_is_rtl, constants.dir.is_reverse() ^ main_is_rtl);
    // The room is the bare keyword's, `safe` or not: Chrome 159 sizes a `safe center` child in
    // the centred room and only then, placing it, starts one that overflows at the start edge
    // (rinch #3845, `tests/abspos_stretch_room.rs`).
    let cross_keyword = resolve_self_alignment_safety(align_self, false);
    let cross = cross_static_edge(cross_keyword, cross_is_rtl, constants.is_wrap_reverse ^ cross_is_rtl);
    let (horizontal_edge, vertical_edge) = if constants.is_row { (main, cross) } else { (cross, main) };
    if inset.left.is_none() && inset.right.is_none() {
        let (left, right) = static_stretch_insets(horizontal_edge, area.width, horizontal);
        (stretch.left, stretch.right) = (Some(left), Some(right));
    }
    if inset.top.is_none() && inset.bottom.is_none() {
        let (top, bottom) = static_stretch_insets(vertical_edge, area.height, vertical);
        (stretch.top, stretch.bottom) = (Some(top), Some(bottom));
    }
    stretch
}
