//! The intrinsic size contributions of a grid item, which measure it.
//!
//! RINCH (#3177): moved out of `grid_item.rs`, as these are on the recursion path, and the
//! functions that measure the item were made thin over helpers.
use super::GridItem;
use crate::compute::common::sizing_keyword::{
    has_min_max_keyword, resolve_min_max_keyword, resolve_sizing_keyword, SizingKeywordResolution,
};
use crate::compute::grid::types::GridTrack;
use crate::geometry::{AbstractAxis, Line, Size};
use crate::style::{AlignSelf, AvailableSpace};
use crate::tree::{LayoutInput, LayoutPartialTree, LayoutPartialTreeExt, RequestedAxis, RunMode, SizingMode};
use crate::util::{MaybeMath, MaybeResolve, ResolveOrZero};
use crate::{BoxSizing, LengthPercentage};

impl GridItem {
    /// Compute the known_dimensions to be passed to the child sizing functions
    /// The key thing that is being done here is applying stretch alignment, which is necessary to
    /// allow percentage sizes further down the tree to resolve properly in some cases
    fn known_dimensions(
        &self,
        tree: &mut impl LayoutPartialTree,
        grid_area_size: Size<Option<f32>>,
    ) -> Size<Option<f32>> {
        let margins = self.margins_axis_sums_with_baseline_shims(grid_area_size.width, tree);

        let aspect_ratio = self.aspect_ratio;
        // CSS resolves percentage padding and border against the inline size of the containing
        // block. For a grid item under intrinsic measurement, that inline-size basis is the grid
        // area's width when it is definite.
        // Spec:
        // https://www.w3.org/TR/css-grid-1/#item-margins
        // https://www.w3.org/TR/CSS22/box.html#padding-properties
        let padding = self.padding.resolve_or_zero(grid_area_size.width, |val, basis| tree.calc(val, basis));
        let border = self.border.resolve_or_zero(grid_area_size.width, |val, basis| tree.calc(val, basis));
        let padding_border_size = (padding + border).sum_axes();
        let box_sizing_adjustment =
            if self.box_sizing == BoxSizing::ContentBox { padding_border_size } else { Size::ZERO };
        let inherent_size = self
            .size
            .maybe_resolve(grid_area_size, |val, basis| tree.calc(val, basis))
            .maybe_apply_aspect_ratio(aspect_ratio)
            .maybe_add(box_sizing_adjustment);
        let min_size = self
            .min_size
            .maybe_resolve(grid_area_size, |val, basis| tree.calc(val, basis))
            .maybe_apply_aspect_ratio(aspect_ratio)
            .maybe_add(box_sizing_adjustment);
        let max_size = self
            .max_size
            .maybe_resolve(grid_area_size, |val, basis| tree.calc(val, basis))
            .maybe_apply_aspect_ratio(aspect_ratio)
            .maybe_add(box_sizing_adjustment);

        let grid_area_minus_item_margins_size = grid_area_size.maybe_sub(margins);

        // If node is absolutely positioned and width is not set explicitly, then deduce it
        // from left, right and container_content_box if both are set.
        let width = inherent_size.width.or_else(|| {
            // A width that is a sizing keyword is not auto, so it does not stretch. The stretch
            // keyword resolves to an exact width; the others resolve during content measurement.
            if self.size.width.is_sizing_keyword() {
                return match resolve_sizing_keyword(
                    self.size.width,
                    grid_area_minus_item_margins_size.width,
                    grid_area_size.width,
                ) {
                    Some(SizingKeywordResolution::Exact(width)) => Some(width),
                    _ => None,
                };
            }

            // Apply width based on stretch alignment if:
            //  - Alignment style is "stretch"
            //  - The node is not absolutely positioned
            //  - The node does not have auto margins in this axis.
            if !self.margin.left.is_auto() && !self.margin.right.is_auto() && self.justify_self == AlignSelf::STRETCH {
                return grid_area_minus_item_margins_size.width;
            }

            None
        });
        // Reapply aspect ratio after stretch and absolute position width adjustments
        let Size { width, height } = Size { width, height: inherent_size.height }
            .maybe_apply_box_sizing_aspect_ratio(aspect_ratio, box_sizing_adjustment);

        let height = height.or_else(|| {
            // A height that is a sizing keyword is not auto, so it does not stretch. The stretch
            // keyword resolves to an exact height; the others resolve during content measurement.
            if self.size.height.is_sizing_keyword() {
                return match resolve_sizing_keyword(
                    self.size.height,
                    grid_area_minus_item_margins_size.height,
                    grid_area_size.height,
                ) {
                    Some(SizingKeywordResolution::Exact(height)) => Some(height),
                    _ => None,
                };
            }

            // Apply height based on stretch alignment if:
            //  - Alignment style is "stretch"
            //  - The node is not absolutely positioned
            //  - The node does not have auto margins in this axis.
            if !self.margin.top.is_auto() && !self.margin.bottom.is_auto() && self.align_self == AlignSelf::STRETCH {
                return grid_area_minus_item_margins_size.height;
            }

            None
        });
        // Reapply aspect ratio after stretch and absolute position height adjustments
        let Size { width, height } =
            Size { width, height }.maybe_apply_box_sizing_aspect_ratio(aspect_ratio, box_sizing_adjustment);

        // RINCH (rinch #1275): a `min-width`/`max-width` sizing keyword clamps the width the item
        // is measured at, so that its contribution in the other axis is at that width
        let (min_size, max_size) = if self.has_min_max_keyword() {
            let (min, max) =
                self.min_max_keywords(tree, AbstractAxis::Inline, grid_area_size, None, AvailableSpace::MinContent);
            (Size { width: min.or(min_size.width), ..min_size }, Size { width: max.or(max_size.width), ..max_size })
        } else {
            (min_size, max_size)
        };

        // Clamp size by min and max width/height
        let clamped = Size { width, height }.maybe_clamp(min_size, max_size);

        // A table cell stretches past its max width ([`GridItemStyle::stretch_past_max_width`])
        let width = if self.stretch_past_max_width
            && aspect_ratio.is_none()
            && inherent_size.width.is_none()
            && !self.size.width.is_sizing_keyword()
            && !self.margin.left.is_auto()
            && !self.margin.right.is_auto()
            && self.justify_self == AlignSelf::STRETCH
        {
            width.maybe_max(min_size.width)
        } else {
            clamped.width
        };

        Size { width, height: clamped.height }
    }

    /// RINCH (rinch #1275): whether a `min-*` or `max-*` of the item is a sizing keyword
    #[inline(always)]
    fn has_min_max_keyword(&self) -> bool {
        has_min_max_keyword(self.min_size, self.max_size)
    }

    /// RINCH (rinch #1275): the item's min and max size in `axis` where they are sizing keywords
    /// (`None` where not), as [`resolve_min_max_keyword`] resolves them: `stretch` and
    /// `fit-content` against its grid area less its margins (or, where that is indefinite, under
    /// the `indefinite` constraint the contribution is measured under), a block-axis content
    /// keyword at `known_width`.
    #[inline(never)]
    fn min_max_keywords(
        &self,
        tree: &mut impl LayoutPartialTree,
        axis: AbstractAxis,
        grid_area_size: Size<Option<f32>>,
        known_width: Option<f32>,
        indefinite: AvailableSpace,
    ) -> (Option<f32>, Option<f32>) {
        let margins = self.margins_axis_sums_with_baseline_shims(grid_area_size.width, tree);
        let room = grid_area_size.maybe_sub(margins);
        let available_space = room.map(|room| room.map(AvailableSpace::Definite).unwrap_or(indefinite));
        let mut resolve = |style: crate::Dimension| {
            resolve_min_max_keyword(
                tree,
                self.node,
                style,
                axis.as_abs_naive(),
                Size { width: known_width, height: None },
                grid_area_size,
                available_space,
                room.get(axis),
            )
        };
        let min = resolve(self.min_size.get(axis));
        let max = resolve(self.max_size.get(axis));
        (min, max)
    }

    /// RINCH (rinch #1275): `contribution` (the item's border box measured in `axis`) clamped by
    /// the item's sizing keyword min and max size in that axis, for a contribution measured
    /// with them treated as `auto`
    fn clamp_by_min_max_keywords(
        &self,
        tree: &mut impl LayoutPartialTree,
        axis: AbstractAxis,
        grid_area_size: Size<Option<f32>>,
        known_dimensions: Size<Option<f32>>,
        indefinite: AvailableSpace,
        contribution: f32,
    ) -> f32 {
        if !self.has_min_max_keyword() || (axis == AbstractAxis::Inline && known_dimensions.width.is_some()) {
            return contribution;
        }
        let (min, max) = self.min_max_keywords(tree, axis, grid_area_size, known_dimensions.width, indefinite);
        contribution.maybe_min(max).maybe_max(min)
    }

    /// RINCH: the min-content contribution of a compressible replaced item in the inline axis (a
    /// replaced element whose `width` or `max-width` is a percentage), or `None` for any other item
    /// or axis. It is computed with its percentages resolved against zero (css-sizing-3 §5.2.2):
    /// its length `min-width`, or nothing, floored by its padding and border, its length `width`
    /// giving way (rinch #2431, a `width: 800px; max-width: 100%` picture that gave a
    /// `min-content` track 800).
    fn compressed_min_content_contribution(
        &self,
        axis: AbstractAxis,
        tree: &mut impl LayoutPartialTree,
        grid_area_size: Size<Option<f32>>,
    ) -> Option<f32> {
        let percent = |raw: crate::CompactLength| raw.tag() == crate::CompactLength::PERCENT_TAG;
        if axis != AbstractAxis::Inline
            || !self.is_compressible_replaced
            || !(percent(self.size.width.into_raw()) || percent(self.max_size.width.into_raw()))
        {
            return None;
        }
        let padding = self.padding.resolve_or_zero(grid_area_size.width, |val, basis| tree.calc(val, basis));
        let border = self.border.resolve_or_zero(grid_area_size.width, |val, basis| tree.calc(val, basis));
        let padding_border = padding.horizontal_axis_sum() + border.horizontal_axis_sum();
        let adjustment = if self.box_sizing == BoxSizing::ContentBox { padding_border } else { 0.0 };
        let min = self.min_size.width.maybe_resolve(Some(0.0), |val, basis| tree.calc(val, basis));
        Some(min.map_or(0.0, |min| min + adjustment).max(padding_border))
    }

    /// Compute the item's min content contribution from the provided parameters
    pub fn min_content_contribution(
        &self,
        axis: AbstractAxis,
        tree: &mut impl LayoutPartialTree,
        grid_area_size: Size<Option<f32>>,
        available_space: Size<Option<f32>>,
    ) -> f32 {
        if let Some(contribution) = self.compressed_min_content_contribution(axis, tree, grid_area_size) {
            return contribution;
        }
        let (known_dimensions, available_space) =
            self.measurement_constraints(tree, grid_area_size, available_space, AvailableSpace::MinContent);
        // The child sees the grid area as its containing block during intrinsic measurement, so
        // percentage box properties resolve against the grid area when that size is definite.
        // Spec:
        // https://www.w3.org/TR/css-grid-1/#grid-item-sizing
        // https://www.w3.org/TR/css-grid-1/#algo-overview
        let contribution = tree.measure_child_size(
            self.node,
            known_dimensions,
            grid_area_size,
            available_space,
            SizingMode::InherentSize,
            axis.as_abs_naive(),
            Line::FALSE,
        );
        self.clamp_by_min_max_keywords(
            tree,
            axis,
            grid_area_size,
            known_dimensions,
            AvailableSpace::MinContent,
            contribution,
        )
    }

    /// Retrieve the item's min content contribution from the cache or compute it using the provided parameters
    #[inline(always)]
    pub fn min_content_contribution_cached(
        &mut self,
        axis: AbstractAxis,
        tree: &mut impl LayoutPartialTree,
        grid_area_size: Size<Option<f32>>,
        available_space: Size<Option<f32>>,
    ) -> f32 {
        self.min_content_contribution_cache.get(axis).unwrap_or_else(|| {
            let size = self.min_content_contribution(axis, tree, grid_area_size, available_space);
            self.min_content_contribution_cache.set(axis, Some(size));
            size
        })
    }

    /// RINCH: for a table cell aligned by its row's baseline ([`GridItemStyle::table_row_baseline`]),
    /// its first baseline from the top of its grid area and how far its margin box reaches below
    /// that baseline, as it lays out in its column with no height (Blink's
    /// `RowBaselineTabulator`). `None` for a cell with nothing in it, which takes no part.
    ///
    /// A cell (stretched in its row) is measured from its content: its `min_size` (a cell's
    /// `height`) is a minimum on the row, not a size that moves its baseline or deepens it
    /// (Chrome 156: a `height: 40px` cell of 55px of content). With no line its baseline is the
    /// bottom of its content box. A box that is not stretched stands in an anonymous cell, whose
    /// content is its margin box: its own size counts, and with no line its baseline is its
    /// bottom margin edge.
    pub fn table_row_baseline_extent(
        &self,
        tree: &mut impl LayoutPartialTree,
        grid_area_size: Size<Option<f32>>,
    ) -> Option<(f32, f32)> {
        let cell = self.align_self == AlignSelf::STRETCH;
        let mut known_dimensions = self.known_dimensions(tree, grid_area_size);
        known_dimensions.height = None;
        let available_space =
            Size { width: known_dimensions.width.or(grid_area_size.width).into(), height: AvailableSpace::MaxContent };
        let input = LayoutInput {
            run_mode: RunMode::PerformLayout,
            sizing_mode: if cell { SizingMode::ContentSize } else { SizingMode::InherentSize },
            axis: RequestedAxis::Both,
            known_dimensions,
            known_dimensions_are_definite: Size { width: true, height: true },
            parent_size: grid_area_size,
            available_space,
            vertical_margins_are_collapsible: Line::FALSE,
            known_height_is_outer: false,
            parent_applies_height_styles: false,
            block_stretch_ignores_margins: Line::FALSE,
        };
        // Kept apart from the cell's final layout, which this layout would otherwise evict on
        // every compute of its table (rinch #2598 review: a nested table paid twice per level).
        let (height, first_baseline) = match tree.table_baseline_cache_get(self.node, &input) {
            Some(cached) => cached,
            None => {
                let output = tree.compute_child_layout(self.node, input);
                let value = (output.size.height, output.baselines.first);
                tree.table_baseline_cache_store(self.node, &input, value);
                value
            }
        };
        let width = grid_area_size.width;
        let margin_top = self.margin.top.resolve_or_zero(width, |val, basis| tree.calc(val, basis));
        let margin_bottom = self.margin.bottom.resolve_or_zero(width, |val, basis| tree.calc(val, basis));
        let baseline = match first_baseline {
            Some(baseline) => baseline,
            None if tree.child_count(self.node) == 0 => return None,
            None if cell => {
                let inset = |p: LengthPercentage, b: LengthPercentage| {
                    p.resolve_or_zero(width, |val, basis| tree.calc(val, basis))
                        + b.resolve_or_zero(width, |val, basis| tree.calc(val, basis))
                };
                height - inset(self.padding.bottom, self.border.bottom)
            }
            None => height + margin_bottom,
        };
        Some((margin_top + baseline, height + margin_bottom - baseline))
    }

    /// Compute the item's max content contribution from the provided parameters
    pub fn max_content_contribution(
        &self,
        axis: AbstractAxis,
        tree: &mut impl LayoutPartialTree,
        grid_area_size: Size<Option<f32>>,
        available_space: Size<Option<f32>>,
    ) -> f32 {
        let (known_dimensions, available_space) =
            self.measurement_constraints(tree, grid_area_size, available_space, AvailableSpace::MaxContent);
        // See the min-content path above. Max-content measurement uses the same containing-block
        // basis so percentage-dependent item geometry is measured from the grid area rather than
        // from the container.
        let contribution = tree.measure_child_size(
            self.node,
            known_dimensions,
            grid_area_size,
            available_space,
            SizingMode::InherentSize,
            axis.as_abs_naive(),
            Line::FALSE,
        );
        self.clamp_by_min_max_keywords(
            tree,
            axis,
            grid_area_size,
            known_dimensions,
            AvailableSpace::MaxContent,
            contribution,
        )
    }

    /// The known dimensions and available space an item's content contribution is measured with:
    /// `indefinite` stands for the available space in an axis with no definite size.
    ///
    /// RINCH (#3177): its own function, so that its locals are not in the frames of the
    /// contribution functions, which measure the item.
    #[inline(never)]
    fn measurement_constraints(
        &self,
        tree: &mut impl LayoutPartialTree,
        grid_area_size: Size<Option<f32>>,
        available_space: Size<Option<f32>>,
        indefinite: AvailableSpace,
    ) -> (Size<Option<f32>>, Size<AvailableSpace>) {
        let known_dimensions = self.known_dimensions(tree, grid_area_size);
        let available_space = self.keyword_adjusted_available_space(
            grid_area_size,
            available_space.map(|opt| match opt {
                Some(size) => AvailableSpace::Definite(size),
                None => indefinite,
            }),
            tree,
        );
        (known_dimensions, available_space)
    }

    /// Override the available space in each axis whose size style is a sizing keyword that
    /// measures the item under a specific available space constraint
    /// (min-content, max-content, fit-content, fit-content(...))
    fn keyword_adjusted_available_space(
        &self,
        grid_area_size: Size<Option<f32>>,
        available_space: Size<AvailableSpace>,
        tree: &impl LayoutPartialTree,
    ) -> Size<AvailableSpace> {
        if !self.size.width.is_sizing_keyword() && !self.size.height.is_sizing_keyword() {
            return available_space;
        }
        let margins = self.margins_axis_sums_with_baseline_shims(grid_area_size.width, tree);
        let mut adjusted = available_space;
        for axis in [AbstractAxis::Inline, AbstractAxis::Block] {
            let size_style = self.size.get(axis);
            if !size_style.is_sizing_keyword() {
                continue;
            }
            let stretch_size = grid_area_size.get(axis).maybe_sub(margins.get(axis));
            if let Some(SizingKeywordResolution::Measure(available)) =
                resolve_sizing_keyword(size_style, stretch_size, grid_area_size.get(axis))
            {
                adjusted.set(axis, available);
            }
        }
        adjusted
    }

    /// Retrieve the item's max content contribution from the cache or compute it using the provided parameters
    #[inline(always)]
    pub fn max_content_contribution_cached(
        &mut self,
        axis: AbstractAxis,
        tree: &mut impl LayoutPartialTree,
        grid_area_size: Size<Option<f32>>,
        available_space: Size<Option<f32>>,
    ) -> f32 {
        self.max_content_contribution_cache.get(axis).unwrap_or_else(|| {
            let size = self.max_content_contribution(axis, tree, grid_area_size, available_space);
            self.max_content_contribution_cache.set(axis, Some(size));
            size
        })
    }

    /// The minimum contribution of an item is the smallest outer size it can have.
    /// Specifically:
    ///   - If the item’s computed preferred size behaves as auto or depends on the size of its containing block in the relevant axis:
    ///     Its minimum contribution is the outer size that would result from assuming the item’s used minimum size as its preferred size;
    ///   - Else the item’s minimum contribution is its min-content contribution.
    ///
    /// Because the minimum contribution often depends on the size of the item’s content, it is considered a type of intrinsic size contribution.
    /// See: https://www.w3.org/TR/css-grid-1/#min-size-auto
    pub fn minimum_contribution(
        &mut self,
        tree: &mut impl LayoutPartialTree,
        axis: AbstractAxis,
        axis_tracks: &[GridTrack],
        grid_area_size: Size<Option<f32>>,
        inner_node_size: Size<Option<f32>>,
    ) -> f32 {
        // RINCH (#3177): an item whose minimum contribution is not its content's has it found
        // in [`Self::minimum_contribution_without_content`], and the clamps of a content-based
        // minimum are in [`Self::clamp_content_based_minimum`], so that their locals are not in
        // this frame, which measures the item.
        // RINCH: a table with a definite `height` contributes its min-content contribution, its outer
        // size, captions included, which is measured: its `height` is its table box's (rinch #3857).
        // As the box's, a `height: 400px; max-height: stretch` table under 35px of captions sized its
        // `auto` row 400, and its max height, that row, cut it to 400 where Chrome 159 makes both
        // 435. With no definite `height` its `min-height` is the minimum as it stands, captions left
        // out: a `min-height: 200px` one makes a `1fr` row 200 and overflows it at 235, in Chrome too.
        if axis == AbstractAxis::Block
            && self.resolves_own_height
            && self.size.height.maybe_resolve(grid_area_size.height, |val, basis| tree.calc(val, basis)).is_some()
        {
            return self.min_content_contribution_cached(axis, tree, grid_area_size, grid_area_size);
        }
        // RINCH (rinch #3944): a `min-content` or `max-content` size is neither `auto` nor of the
        // containing block, so the item's minimum contribution is its min-content contribution
        // (css-grid-1 §11.5), whatever tracks it spans. Chrome 159: in a grid at its
        // `max-height: 80px`, an item of 100px content over a `1fr` and a `40px` row makes the first
        // 60 tall with `height: max-content` and 40 with `height: auto`.
        let size = self.size.get(axis);
        if size.into_raw().is_min_content() || size.into_raw().is_max_content() {
            return self.min_content_contribution_cached(axis, tree, grid_area_size, grid_area_size);
        }
        if let Some(contribution) = self.minimum_contribution_without_content(
            tree,
            axis,
            axis_tracks,
            grid_area_size,
            inner_node_size.get(axis),
        ) {
            return contribution;
        }
        let minimum_contribution = self.min_content_contribution_cached(axis, tree, grid_area_size, grid_area_size);
        self.clamp_content_based_minimum(tree, axis, axis_tracks, inner_node_size, minimum_contribution)
    }

    /// The item's minimum contribution (see [`Self::minimum_contribution`]) where it is not the
    /// content-based minimum size, or `None` where it is
    #[inline(never)]
    fn minimum_contribution_without_content(
        &self,
        tree: &mut impl LayoutPartialTree,
        axis: AbstractAxis,
        axis_tracks: &[GridTrack],
        grid_area_size: Size<Option<f32>>,
        axis_inner_size: Option<f32>,
    ) -> Option<f32> {
        // RINCH: a compressible replaced item's preferred length is not its minimum contribution:
        // its min-content contribution is (rinch #2431).
        if let Some(contribution) = self.compressed_min_content_contribution(axis, tree, grid_area_size) {
            return Some(contribution);
        }
        let padding = self.padding.resolve_or_zero(grid_area_size.width, |val, basis| tree.calc(val, basis));
        let border = self.border.resolve_or_zero(grid_area_size.width, |val, basis| tree.calc(val, basis));
        let padding_border_size = (padding + border).sum_axes();
        let box_sizing_adjustment =
            if self.box_sizing == BoxSizing::ContentBox { padding_border_size } else { Size::ZERO };
        let own_min_size = self.min_size.maybe_resolve(grid_area_size, |val, basis| tree.calc(val, basis));
        let min_size =
            own_min_size.maybe_apply_aspect_ratio(self.aspect_ratio).maybe_add(box_sizing_adjustment).get(axis);
        // RINCH (rinch #3824): a definite preferred size is clamped by the item's min and max
        // sizes, as its min-content contribution is (css-grid-1 §6.6): a `height: 100px;
        // max-height: 40px` item in an `auto` row is 40 tall, and so is the row (Chrome 159).
        let max_size = self
            .max_size
            .maybe_resolve(grid_area_size, |val, basis| tree.calc(val, basis))
            .maybe_apply_aspect_ratio(self.aspect_ratio)
            .maybe_add(box_sizing_adjustment)
            .get(axis);
        let explicit = self
            .size
            .maybe_resolve(grid_area_size, |val, basis| tree.calc(val, basis))
            .maybe_apply_aspect_ratio(self.aspect_ratio)
            .maybe_add(box_sizing_adjustment)
            .get(axis)
            .map(|size| size.maybe_min(max_size).maybe_max(min_size))
            // RINCH (rinch #3998): a minimum that comes from the other axis through the ratio does not
            // replace the automatic one: an `aspect-ratio: 2; min-height: 50px` box stretched in a 200px
            // row asks for 400 of its `1fr` column, not 100 (Chrome 159). It holds the content below.
            .or(min_size.filter(|_| own_min_size.get(axis).is_some()))
            .or_else(|| {
                // RINCH (rinch #1275): a `min-width` sizing keyword is the item's used minimum
                // width, which grows the flexible tracks it spans as a length would. A
                // `min-height` one is not (see below). In both axes a `stretch` is no minimum
                // while the tracks are sized.
                if axis != AbstractAxis::Inline || !self.min_size.width.is_sizing_keyword() {
                    return None;
                }
                self.min_max_keywords(tree, axis, grid_area_size, None, AvailableSpace::MinContent).0
            })
            .or_else(|| {
                // RINCH (rinch #3857): a percentage or `stretch` min size of an area with no size yet
                // is not `auto`: it is zero while the tracks are sized, and the item's padding and
                // border are left (css-sizing-3 §5.2.1). Taken as `auto`, a `min-height: 100%` item
                // grew a `1fr` row to its content, past a 300px grid, where Chrome 159 does not.
                //
                // RINCH (rinch #3944): so is a `min-height` sizing keyword in Chrome 159. It holds the
                // item's own box (its min-content contribution, and its final height), but in a 50px
                // grid a `min-height: min-content` item of 100px content leaves its `auto` row 50 tall,
                // where `min-height: auto` makes it 100. A `min-width` one was found above.
                let min_size = self.min_size.get(axis);
                (min_size.into_raw().uses_percentage() || min_size.is_sizing_keyword())
                    .then(|| padding_border_size.get(axis))
            })
            .or_else(|| self.overflow.get(axis).maybe_into_automatic_min_size());
        // RINCH (rinch #3944): whatever its minimum is, a box is never smaller than its padding and
        // border: an empty `overflow: hidden` item with 8px of padding makes its `auto` row 16.
        let padding_border = padding_border_size.get(axis);
        if explicit.is_some() {
            return explicit.maybe_max(padding_border);
        }

        // Automatic minimum size. See https://www.w3.org/TR/css-grid-1/#min-size-auto

        // To provide a more reasonable default minimum size for grid items, the used value of its automatic minimum size
        // in a given axis is the content-based minimum size if all of the following are true:
        let item_axis_tracks = &axis_tracks[self.track_range_excluding_lines(axis)];

        // it is not a scroll container
        // TODO: support overflow property

        // it spans at least one track in that axis whose min track sizing function is auto
        // RINCH (rinch #3944): a percentage of a grid with no size yet behaves as `auto`
        let spans_auto_min_track = item_axis_tracks.iter().any(|track| {
            let min_track = track.min_track_sizing_function;
            min_track.is_auto() || (min_track.uses_percentage() && axis_inner_size.is_none())
        });

        // if it spans more than one track in that axis, none of those tracks are flexible
        let only_span_one_track = item_axis_tracks.len() == 1;
        let spans_a_flexible_track = item_axis_tracks.iter().any(|track| track.max_track_sizing_function.is_fr());

        let use_content_based_minimum = spans_auto_min_track && (only_span_one_track || !spans_a_flexible_track);

        // Otherwise, the automatic minimum size is zero, as usual.
        if use_content_based_minimum {
            None
        } else {
            Some(padding_border).maybe_max(min_size)
        }
    }

    /// Clamp an item's content-based minimum size (see [`Self::minimum_contribution`])
    #[inline(never)]
    fn clamp_content_based_minimum(
        &mut self,
        tree: &mut impl LayoutPartialTree,
        axis: AbstractAxis,
        axis_tracks: &[GridTrack],
        inner_node_size: Size<Option<f32>>,
        mut minimum_contribution: f32,
    ) -> f32 {
        // If the item is a compressible replaced element, and has a definite preferred size or maximum size in the
        // relevant axis, the size suggestion is capped by those sizes; for this purpose, any indefinite percentages
        // in these sizes are resolved against zero (and considered definite).
        // RINCH (rinch #3944): in the inline axis only, as Chrome 159: a `height: 100%` picture holds its
        // row at its height where the rows are sized again under a `max-height`.
        if self.is_compressible_replaced && axis == AbstractAxis::Inline {
            let size = self.size.get(axis).maybe_resolve(Some(0.0), |val, basis| tree.calc(val, basis));
            let max_size = self.max_size.get(axis).maybe_resolve(Some(0.0), |val, basis| tree.calc(val, basis));
            minimum_contribution = minimum_contribution.maybe_min(size).maybe_min(max_size);
        }

        // The content-based minimum size is additionally clamped by the sum of any fixed max track sizing
        // functions of the tracks the item spans. Note that this clamp does not apply to explicitly specified
        // preferred or minimum sizes, and that the argument to fit-content() does not clamp the content-based
        // minimum size in the same way as a fixed max track sizing function.
        let limit = self.spanned_fixed_track_limit(axis, axis_tracks, inner_node_size.get(axis), &|val, basis| {
            tree.resolve_calc_value(val, basis)
        });
        minimum_contribution.maybe_min(limit)
    }

    /// Retrieve the item's minimum contribution from the cache or compute it using the provided parameters
    #[inline(always)]
    pub fn minimum_contribution_cached(
        &mut self,
        tree: &mut impl LayoutPartialTree,
        axis: AbstractAxis,
        axis_tracks: &[GridTrack],
        grid_area_size: Size<Option<f32>>,
        inner_node_size: Size<Option<f32>>,
    ) -> f32 {
        self.minimum_contribution_cache.get(axis).unwrap_or_else(|| {
            let size = self.minimum_contribution(tree, axis, axis_tracks, grid_area_size, inner_node_size);
            self.minimum_contribution_cache.set(axis, Some(size));
            size
        })
    }
}
