//! A cache for storing the results of layout computation

#![allow(clippy::unusual_byte_groupings)]

use crate::geometry::Size;
use crate::style::AvailableSpace;
use crate::tree::{CollapsibleMarginSet, LayoutInput, LayoutOutput, RunMode};
use crate::RequestedAxis;

/// The number of cache entries for each node in the tree.
///
/// Sixteen, the width of the `recently_used_entries` bitmask. With the clock
/// eviction below, a node asked for more distinct sizes per layout than it has
/// entries misses on **every** one of them on every layout, however many
/// times each is asked in it: the cycle evicts each entry just before it is
/// asked again. A grid item under a few intrinsic probes reaches ten — its
/// min- and max-content widths, then its height under a min- and a
/// max-content constraint at each of four column widths — and nine entries
/// made a grid of 430 such items re-measure all of them whenever any one
/// changed (rinch #2136).
const CACHE_SIZE: usize = 16;

/// RINCH: a node's measure entries, grown as they are filled (see `Cache::measure_entries`)
#[cfg(any(feature = "std", feature = "alloc"))]
type MeasureEntries = crate::util::sys::Vec<CacheEntry<Size<f32>>>;
/// RINCH: a node's measure entries, in place where there is no allocator
#[cfg(not(any(feature = "std", feature = "alloc")))]
type MeasureEntries = arrayvec::ArrayVec<CacheEntry<Size<f32>>, CACHE_SIZE>;

/// An empty [`MeasureEntries`], which allocates nothing
#[cfg(any(feature = "std", feature = "alloc"))]
const fn new_measure_entries() -> MeasureEntries {
    crate::util::sys::Vec::new()
}
/// An empty [`MeasureEntries`]
#[cfg(not(any(feature = "std", feature = "alloc")))]
const fn new_measure_entries() -> MeasureEntries {
    arrayvec::ArrayVec::new_const()
}

// Manually written-out results of float to u32 bit casts because
// `f32::to_bits` is not yet const at our MSRV.

/// `f32::INFINITY` as a u32
const INFINITY_BITS: u32 = 0b_0_11111111_00000000000000000000000_u32;
/// `f32::NEG_INFINITY` as a u32
const NEG_INFINITY_BITS: u32 = 0b_1_11111111_00000000000000000000000_u32;

// The `CacheKey` encodes two f32s as a u64. We know that the f32s will always be
// non-negative, so we pack two extra bits encoding the `RequestedAxis` into the
// sign bits of the f32s. These constants help to encode and decode those bits.

/// The sign bit of the first f32
const SIGN_BIT_1: u64 = 1u64 << 63;
/// The sign bit of the second f32
const SIGN_BIT_2: u64 = 1u64 << 31;
/// Mask of both sign bits (used to compute NON_SIGN_BITS_MASK)
const BOTH_SIGN_BITS_MASK: u64 = SIGN_BIT_1 | SIGN_BIT_2;
/// Mask of excluding the sign bits (used when setting/getting the size excluding the packed bits)
const NON_SIGN_BITS_MASK: u64 = !BOTH_SIGN_BITS_MASK;

/// Mask which includes only the bits which encode the x-axis value that we can use to ignore the
/// y-axis value when comparing a cache key.
const X_AXIS_VALUE_MASK: u64 = (u32::MAX as u64) << 32;

/// Pack `Option<f32>` into `u32`
#[inline(always)]
fn option_cache_key(input: Option<f32>) -> u32 {
    match input {
        Some(value) => value.to_bits(),
        None => INFINITY_BITS,
    }
}

/// Pack `Size<Option<f32>>` into `u64`
#[inline(always)]
fn size_option_cache_key(input: Size<Option<f32>>) -> u64 {
    (option_cache_key(input.width) as u64) << 32 | option_cache_key(input.height) as u64
}

/// Pack `AvailableSpace` into `u32`
#[inline(always)]
fn available_space_cache_key(input: AvailableSpace) -> u32 {
    match input {
        AvailableSpace::Definite(value) => (-value).to_bits(),
        AvailableSpace::MinContent => NEG_INFINITY_BITS,
        AvailableSpace::MaxContent => INFINITY_BITS,
    }
}

/// Pack `Size<AvailableSpace>` into `u64`
#[inline(always)]
#[allow(dead_code)]
fn size_available_space_cache_key(input: Size<AvailableSpace>) -> u64 {
    (available_space_cache_key(input.width) as u64) << 32 | available_space_cache_key(input.height) as u64
}

/// Encodes combination of a `known_dimension` (Option<f32>) and `AvailableSpace` in
/// a single dimension into a cache key in a single dimension.
#[inline(always)]
fn mixed_cache_key(kd: Option<f32>, avs: AvailableSpace) -> u32 {
    kd.map(|kd| kd.to_bits()).unwrap_or_else(|| available_space_cache_key(avs))
}

/// Encodes combination of a `known_dimension` (Option<f32>) and `AvailableSpace` in
/// two dimensions into a cache key in a single dimension.
#[inline(always)]
fn size_mixed_cache_key(kd: Size<Option<f32>>, avs: Size<AvailableSpace>) -> u64 {
    (mixed_cache_key(kd.width, avs.width) as u64) << 32 | mixed_cache_key(kd.height, avs.height) as u64
}

/// A `u64` stored as two `u32`s, so that a [`CacheKey`] is 4-byte aligned
///
/// RINCH: with `u64` fields the key was 8-byte aligned and its three `bool`s padded it from 19
/// bytes to 24. Every cache entry holds a key, so this makes a measure entry 28 bytes, not 32,
/// and the final layout entry 80, not 88.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize))]
struct PackedU64 {
    /// The high 32 bits
    high: u32,
    /// The low 32 bits
    low: u32,
}

impl PackedU64 {
    /// Split `value` into its two halves
    #[inline(always)]
    const fn new(value: u64) -> Self {
        Self { high: (value >> 32) as u32, low: value as u32 }
    }

    /// The `u64` this holds
    #[inline(always)]
    const fn get(self) -> u64 {
        (self.high as u64) << 32 | self.low as u64
    }
}

/// RINCH (rinch #3857): the bit of a measure entry's [`CacheKey::flags`] that says the node read its
/// parent's height ([`crate::compute::reads_parent_height`]); never set in a key looked up
const READS_PARENT_HEIGHT: u8 = 1 << 6;

/// Space-optimised cache key that packs bits into as small a size as possible
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize))]
struct CacheKey {
    /// The initial cached size of the node itself
    kd_available_space: PackedU64,
    /// The initial cached size of the parent's node
    parent_size: PackedU64,
    /// The input's flags, one bit each ([`CacheKey::flags`]): whether each known dimension is
    /// definite (normalized such that an axis without a known dimension is always `true`),
    /// RINCH: [`LayoutInput::known_height_is_outer`] (`false` when the height is not known), and
    /// RINCH (rinch #3824): [`LayoutInput::block_stretch_ignores_margins`], and RINCH (rinch #3857):
    /// [`LayoutInput::parent_applies_height_styles`]. A measure entry's also say whether its size came
    /// from the parent's height ([`READS_PARENT_HEIGHT`]). One byte, so that the key stays 20 bytes.
    flags: u8,
}

impl CacheKey {
    /// The bits of [`CacheKey::flags`] for `input`
    #[inline(always)]
    fn flags(input: &LayoutInput) -> u8 {
        let definite = input
            .known_dimensions_are_definite
            .zip_map(input.known_dimensions, |is_definite, kd| is_definite || kd.is_none());
        let outer = input.known_height_is_outer && input.known_dimensions.height.is_some();
        let stretch = input.block_stretch_ignores_margins;
        (definite.width as u8)
            | (definite.height as u8) << 1
            | (outer as u8) << 2
            | (stretch.start as u8) << 3
            | (stretch.end as u8) << 4
            | (input.parent_applies_height_styles as u8) << 5
    }

    #[inline(always)]
    #[allow(dead_code)]
    /// Return the parent size with the extra bits that encode the requested axis masked out
    fn parent_size(&self) -> u64 {
        self.parent_size.get() & NON_SIGN_BITS_MASK
    }

    /// Return the parent size with the extra bits that encode the requested axis masked out
    /// And the y-axis value masked out
    fn x_axis_parent_size(&self) -> u64 {
        self.parent_size.get() & (X_AXIS_VALUE_MASK & NON_SIGN_BITS_MASK)
    }

    /// Whether an entry with this key was measured in a parent of the size `other` gives: of its width
    /// alone, but for a node that resolved its own height from the parent's
    /// ([`READS_PARENT_HEIGHT`]), of its height too.
    #[inline(always)]
    fn parent_size_matches(&self, other: &CacheKey) -> bool {
        if self.flags & READS_PARENT_HEIGHT != 0 {
            self.parent_size() == other.parent_size()
        } else {
            self.x_axis_parent_size() == other.x_axis_parent_size()
        }
    }

    /// Return the bits that encode the requested axis
    fn requested_axis_bits(&self) -> u64 {
        self.parent_size.get() & BOTH_SIGN_BITS_MASK
    }

    /// Whether a cached entry with this key contains a valid size for the axis requested by `other`.
    /// Sizes computed for a single axis may contain garbage values in the other axis, so an entry
    /// is only usable if it was computed for the same axis (or for both axes).
    fn size_is_valid_for(&self, other: &CacheKey) -> bool {
        let entry_axis = self.requested_axis_bits();
        entry_axis == BOTH_SIGN_BITS_MASK || entry_axis == other.requested_axis_bits()
    }
}

impl From<&LayoutInput> for CacheKey {
    fn from(input: &LayoutInput) -> Self {
        // Pack axis enum into spare bits in the known_dimensions and available_space values
        let extra_bits = match input.axis {
            RequestedAxis::Horizontal => SIGN_BIT_1,
            RequestedAxis::Vertical => SIGN_BIT_2,
            RequestedAxis::Both => SIGN_BIT_1 | SIGN_BIT_2,
        };

        Self {
            kd_available_space: PackedU64::new(size_mixed_cache_key(input.known_dimensions, input.available_space)),
            parent_size: PackedU64::new((size_option_cache_key(input.parent_size) & NON_SIGN_BITS_MASK) | extra_bits),
            flags: Self::flags(input),
        }
    }
}

/// Cached intermediate layout results
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize))]
pub(crate) struct CacheEntry<T> {
    /// The key for the cache entry
    key: CacheKey,
    /// The cached size and baselines of the item
    content: T,
}

/// A cache for caching the results of a sizing a Grid Item or Flexbox Item
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize))]
pub struct Cache {
    /// The cache entry for the node's final layout
    final_layout_entry: Option<CacheEntry<LayoutOutput>>,
    /// The cache entries for the node's preliminary size measurements, at most [`CACHE_SIZE`]
    ///
    /// RINCH: grown as they are filled, where it was a `[Option<_>; CACHE_SIZE]` of 512 bytes in
    /// every node. Most nodes never fill more than a few (and a node no algorithm measures, such
    /// as an inline box laid out by its parent's own text layout, none), so this holds only what
    /// a node was measured with. Entries are only ever filled at `next_measure_entry`, which
    /// walks the slots in order from the first, and none is emptied but by [`Cache::clear`], so
    /// until all `CACHE_SIZE` are full the filled ones are exactly the first `len` and the next
    /// is at `len`: pushing fills the same slot the array did, and the hits, misses and
    /// evictions are those of the array. [`Cache::clear`] keeps the capacity, so a node measured
    /// again after a change does not allocate again.
    measure_entries: MeasureEntries,
    /// Tracks which measure entries have been used since the eviction cursor last passed them
    recently_used_entries: u16,
    /// The next measure entry to consider replacing
    next_measure_entry: u8,
    /// RINCH: a table cell's height and first baseline measured for its row's baseline
    /// (`LayoutPartialTree::table_baseline_cache_get`)
    table_baseline_entry: Option<CacheEntry<(f32, Option<f32>)>>,
    /// Tracks if all cache entries are empty
    is_empty: bool,
    /// RINCH: whether the node's last compute in a block formatting context placed floats in
    /// it (#3339 in rinch): see [`Self::places_floats`]
    places_floats: bool,
}

impl Default for Cache {
    fn default() -> Self {
        Self::new()
    }
}

impl Cache {
    /// Create a new empty cache
    pub const fn new() -> Self {
        Self {
            final_layout_entry: None,
            measure_entries: new_measure_entries(),
            recently_used_entries: 0,
            next_measure_entry: 0,
            table_baseline_entry: None,
            is_empty: true,
            places_floats: false,
        }
    }

    /// RINCH: whether the node's last compute in a block formatting context placed floats in
    /// that context (a block in normal flow holding a float that is not in a formatting context
    /// of its own, or a block holding such a block). Its entries cannot stand for it there: they
    /// hold its size but not the floats, so a node answered from them leaves its floats out and
    /// the blocks after it are placed as if they were not there. A tree lays such a node out
    /// afresh in a block context, as it does a node beside floats, and records the answer again
    /// with [`Self::set_places_floats`] after each compute in one. [`Self::clear`] forgets it:
    /// the next compute is uncached and records it again.
    #[inline]
    pub fn places_floats(&self) -> bool {
        self.places_floats
    }

    /// RINCH: record whether the compute that just ran in a block formatting context placed
    /// floats in it ([`Self::places_floats`]).
    #[inline]
    pub fn set_places_floats(&mut self, places_floats: bool) {
        self.places_floats = places_floats;
    }

    /// RINCH: a table cell's cached baseline measure for `input`, if any
    #[inline]
    pub fn get_table_baseline(&self, input: &LayoutInput) -> Option<(f32, Option<f32>)> {
        let key = CacheKey::from(input);
        self.table_baseline_entry.filter(|entry| entry.key == key).map(|entry| entry.content)
    }

    /// RINCH: keep a table cell's baseline measure for `input`
    #[inline]
    pub fn store_table_baseline(&mut self, input: &LayoutInput, value: (f32, Option<f32>)) {
        self.is_empty = false;
        self.table_baseline_entry = Some(CacheEntry { key: CacheKey::from(input), content: value });
    }

    /// Try to retrieve a cached result from the cache
    #[inline]
    pub fn get(&mut self, input: &LayoutInput) -> Option<LayoutOutput> {
        let key = CacheKey::from(input);
        match input.run_mode {
            RunMode::PerformLayout => self.final_layout_entry.filter(|entry| entry.key == key).map(|e| e.content),
            RunMode::ComputeSize => {
                for (index, entry) in self.measure_entries.iter().enumerate() {
                    if entry.key.kd_available_space == key.kd_available_space
                        && entry.key.flags & !READS_PARENT_HEIGHT == key.flags
                        && entry.key.parent_size_matches(&key)
                        && entry.key.size_is_valid_for(&key)
                    {
                        self.recently_used_entries |= 1 << index;
                        return Some(LayoutOutput::from_outer_size(entry.content));
                    }
                }

                None
            }
            RunMode::PerformHiddenLayout => None,
        }
    }

    /// Store a computed size in the cache
    ///
    /// RINCH (rinch #3857): `reads_parent_height` says whether the node resolved a size of its own
    /// from its parent's height ([`crate::compute::reads_parent_height`], from its style). A measure
    /// is otherwise looked up by the parent's width alone: the parent resolves most children's
    /// heights itself and hands them over as known ones, which are in the key, and a measure is
    /// asked with and without the parent's height in one layout. A node that resolves its own, such
    /// as a table's `max-height: 50%`, would keep the size it had under the parent's old height.
    pub fn store(&mut self, input: &LayoutInput, layout_output: LayoutOutput, reads_parent_height: bool) {
        let mut key = CacheKey::from(input);
        match input.run_mode {
            RunMode::PerformLayout => {
                self.is_empty = false;
                self.final_layout_entry = Some(CacheEntry { key, content: layout_output })
            }
            RunMode::ComputeSize => {
                // Measure entries only store the size, and cache hits are reconstructed with
                // `LayoutOutput::from_outer_size`, which resets the margin-collapse metadata
                // (`top_margin`, `bottom_margin`, `margins_can_collapse_through`). Results that
                // carry such metadata cannot be reconstructed from their size, so don't cache them.
                if layout_output.margins_can_collapse_through
                    || layout_output.top_margin != CollapsibleMarginSet::ZERO
                    || layout_output.bottom_margin != CollapsibleMarginSet::ZERO
                {
                    return;
                }
                self.is_empty = false;
                if reads_parent_height {
                    key.flags |= READS_PARENT_HEIGHT;
                }
                if let Some(index) = self.measure_entries.iter().position(|entry| entry.key == key) {
                    self.measure_entries[index].content = layout_output.size;
                    self.recently_used_entries |= 1 << index;
                    return;
                }
                let entry = CacheEntry { key, content: layout_output.size };
                if self.measure_entries.len() < CACHE_SIZE {
                    // Not yet full: the cursor is at the first empty slot, and no slot from it
                    // on has been used (see `measure_entries`), so the clock walk below would
                    // stop where it starts.
                    debug_assert_eq!(self.next_measure_entry as usize, self.measure_entries.len());
                    let entry_index = self.measure_entries.len();
                    self.measure_entries.push(entry);
                    self.recently_used_entries |= 1 << entry_index;
                    self.next_measure_entry = (entry_index + 1) as u8;
                    if self.next_measure_entry == CACHE_SIZE as u8 {
                        self.next_measure_entry = 0;
                    }
                    return;
                }
                while self.recently_used_entries & (1 << self.next_measure_entry) != 0 {
                    self.recently_used_entries &= !(1 << self.next_measure_entry);
                    self.next_measure_entry += 1;
                    if self.next_measure_entry == CACHE_SIZE as u8 {
                        self.next_measure_entry = 0;
                    }
                }
                let entry_index = self.next_measure_entry as usize;
                self.measure_entries[entry_index] = entry;
                self.recently_used_entries |= 1 << entry_index;
                self.next_measure_entry += 1;
                if self.next_measure_entry == CACHE_SIZE as u8 {
                    self.next_measure_entry = 0;
                }
            }
            RunMode::PerformHiddenLayout => {}
        }
    }

    /// Clear all cache entries and reports clear operation outcome ([`ClearState`])
    pub fn clear(&mut self) -> ClearState {
        self.places_floats = false;
        if self.is_empty {
            return ClearState::AlreadyEmpty;
        }
        self.is_empty = true;
        self.final_layout_entry = None;
        self.measure_entries.clear();
        self.recently_used_entries = 0;
        self.next_measure_entry = 0;
        self.table_baseline_entry = None;
        ClearState::Cleared
    }

    /// Drop every entry, but count the node as computed: a node laid out without the cache
    /// (one beside the floats of its block formatting context, whose layout the cache key does
    /// not describe) keeps no entry, yet a later [`Self::clear`] must still report it
    /// [`ClearState::Cleared`], or marking a descendant dirty stops at it and its ancestors
    /// keep serving layouts computed before. Its old entries go too: one stored before the
    /// floats came would be served again once they have gone, though the node's children have
    /// been laid out since.
    pub fn clear_for_uncached_compute(&mut self) {
        self.clear();
        self.is_empty = false;
    }

    /// Returns true if all cache entries are None, else false
    pub fn is_empty(&self) -> bool {
        self.final_layout_entry.is_none() && self.table_baseline_entry.is_none() && self.measure_entries.is_empty()
    }
}

/// Clear operation outcome. See [`Cache::clear`]
pub enum ClearState {
    /// Cleared some values
    Cleared,
    /// Everything was already cleared
    AlreadyEmpty,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::Line;
    use crate::tree::SizingMode;

    /// RINCH: a clear forgets that the node placed floats, whether or not it held an entry
    /// (a node laid out uncached holds none).
    #[test]
    fn clear_forgets_placed_floats() {
        let mut cache = Cache::new();
        cache.clear_for_uncached_compute();
        cache.set_places_floats(true);
        assert!(cache.places_floats());
        assert!(matches!(cache.clear(), ClearState::Cleared));
        assert!(!cache.places_floats());
        cache.set_places_floats(true);
        assert!(matches!(cache.clear(), ClearState::AlreadyEmpty));
        assert!(!cache.places_floats());
    }

    fn input(width: f32) -> LayoutInput {
        LayoutInput {
            run_mode: RunMode::ComputeSize,
            sizing_mode: SizingMode::InherentSize,
            axis: RequestedAxis::Both,
            known_dimensions: Size { width: Some(width), height: None },
            known_dimensions_are_definite: Size { width: true, height: true },
            parent_size: Size::NONE,
            available_space: Size { width: AvailableSpace::MaxContent, height: AvailableSpace::MaxContent },
            vertical_margins_are_collapsible: Line::FALSE,
            known_height_is_outer: false,
            parent_applies_height_styles: false,
            block_stretch_ignores_margins: Line::FALSE,
        }
    }

    fn output(width: f32) -> LayoutOutput {
        LayoutOutput::from_outer_size(Size { width, height: width })
    }

    #[test]
    fn recently_used_measure_entries_get_a_second_chance() {
        let mut cache = Cache::new();
        for width in 0..CACHE_SIZE {
            cache.store(&input(width as f32), output(width as f32), false);
        }
        cache.store(&input(CACHE_SIZE as f32), output(CACHE_SIZE as f32), false);

        assert_eq!(cache.get(&input(1.0)), Some(output(1.0)));
        cache.store(&input((CACHE_SIZE + 1) as f32), output((CACHE_SIZE + 1) as f32), false);

        assert_eq!(cache.get(&input(1.0)), Some(output(1.0)));
        assert_eq!(cache.get(&input(2.0)), None);
    }

    /// A node asked the same ten sizes in a cycle, layout after layout (rinch
    /// #2136): from the second cycle on, every one is answered.
    #[test]
    fn ten_sizes_asked_in_a_cycle_all_stay_cached() {
        let mut cache = Cache::new();
        for width in 0..10 {
            cache.store(&input(width as f32), output(width as f32), false);
        }
        for _ in 0..3 {
            for width in 0..10 {
                assert_eq!(cache.get(&input(width as f32)), Some(output(width as f32)), "width {width}");
            }
        }
    }

    #[test]
    fn storing_an_existing_measurement_updates_it_in_place() {
        let mut cache = Cache::new();
        cache.store(&input(1.0), output(1.0), false);
        cache.store(&input(2.0), output(2.0), false);
        cache.store(&input(1.0), output(3.0), false);

        assert_eq!(cache.measure_entries.len(), 2);
        assert_eq!(cache.get(&input(1.0)), Some(output(3.0)));
    }

    #[test]
    fn measurements_with_margin_collapse_metadata_are_not_cached() {
        let mut cache = Cache::new();

        let mut collapse_through = output(1.0);
        collapse_through.margins_can_collapse_through = true;
        cache.store(&input(1.0), collapse_through, false);
        assert_eq!(cache.get(&input(1.0)), None);

        let mut carried_margin = output(2.0);
        carried_margin.top_margin = CollapsibleMarginSet::from_margin(10.0);
        cache.store(&input(2.0), carried_margin, false);
        assert_eq!(cache.get(&input(2.0)), None);
    }

    #[test]
    fn retrieving_a_measurement_only_marks_its_slot_as_used() {
        let mut cache = Cache::new();
        cache.store(&input(1.0), output(1.0), false);
        cache.store(&input(2.0), output(2.0), false);
        cache.recently_used_entries = 0;
        let entries = cache.measure_entries.clone();

        assert_eq!(cache.get(&input(1.0)), Some(output(1.0)));
        assert_eq!(cache.measure_entries, entries);
        assert_ne!(cache.recently_used_entries, 0);
    }

    /// RINCH: the measure entries cost a node nothing until it is measured, the key is 4-byte
    /// aligned, and the whole cache is 144 bytes (it was 648, a `[Option<_>; 16]` of 32-byte
    /// entries inline in every node).
    #[cfg(any(feature = "std", feature = "alloc"))]
    #[test]
    fn the_cache_holds_its_measure_entries_out_of_line() {
        assert_eq!(core::mem::size_of::<CacheKey>(), 20);
        assert_eq!(core::mem::size_of::<CacheEntry<Size<f32>>>(), 28);
        assert_eq!(core::mem::size_of::<Option<CacheEntry<LayoutOutput>>>(), 80);
        assert_eq!(core::mem::size_of::<Cache>(), 144);
        assert_eq!(Cache::new().measure_entries.capacity(), 0);
    }

    /// RINCH: clearing a cache keeps its entries' allocation, so a node measured again after a
    /// change does not allocate again.
    #[cfg(any(feature = "std", feature = "alloc"))]
    #[test]
    fn clearing_keeps_the_measure_entries_allocation() {
        let mut cache = Cache::new();
        for width in 0..3 {
            cache.store(&input(width as f32), output(width as f32), false);
        }
        let capacity = cache.measure_entries.capacity();
        assert!(capacity >= 3);
        assert!(matches!(cache.clear(), ClearState::Cleared));
        assert!(cache.is_empty());
        assert_eq!(cache.measure_entries.capacity(), capacity);
        assert_eq!(cache.get(&input(1.0)), None);
    }

    /// The measure cache as it was before its entries were grown on demand: a fixed array of
    /// optional entries with the same clock eviction. The growable cache must answer exactly as
    /// this one does, so moving to it changed no hit, miss or eviction.
    struct ArrayMeasureCache {
        entries: [Option<CacheEntry<Size<f32>>>; CACHE_SIZE],
        recently_used: u16,
        next: u8,
    }

    impl ArrayMeasureCache {
        fn new() -> Self {
            Self { entries: [None; CACHE_SIZE], recently_used: 0, next: 0 }
        }

        fn get(&mut self, input: &LayoutInput) -> Option<LayoutOutput> {
            let key = CacheKey::from(input);
            for (index, entry) in self.entries.iter().enumerate() {
                let Some(entry) = entry else { continue };
                if entry.key.kd_available_space == key.kd_available_space
                    && entry.key.flags == key.flags
                    && (entry.key.x_axis_parent_size() == key.x_axis_parent_size())
                    && entry.key.size_is_valid_for(&key)
                {
                    self.recently_used |= 1 << index;
                    return Some(LayoutOutput::from_outer_size(entry.content));
                }
            }
            None
        }

        fn store(&mut self, input: &LayoutInput, layout_output: LayoutOutput) {
            let key = CacheKey::from(input);
            if let Some(index) = self.entries.iter().position(|entry| entry.is_some_and(|entry| entry.key == key)) {
                self.entries[index].as_mut().unwrap().content = layout_output.size;
                self.recently_used |= 1 << index;
                return;
            }
            while self.recently_used & (1 << self.next) != 0 {
                self.recently_used &= !(1 << self.next);
                self.next += 1;
                if self.next == CACHE_SIZE as u8 {
                    self.next = 0;
                }
            }
            let entry_index = self.next as usize;
            self.entries[entry_index] = Some(CacheEntry { key, content: layout_output.size });
            self.recently_used |= 1 << entry_index;
            self.next += 1;
            if self.next == CACHE_SIZE as u8 {
                self.next = 0;
            }
        }
    }

    /// A long pseudo-random run of measures, lookups and clears over more distinct sizes than
    /// the cache has entries, answered alike by the growable cache and the array it replaced,
    /// slot for slot.
    #[cfg(any(feature = "std", feature = "alloc"))]
    #[test]
    fn measure_entries_answer_as_the_fixed_array_did() {
        use crate::util::sys::Vec;
        let mut cache = Cache::new();
        let mut reference = ArrayMeasureCache::new();
        let mut state: u32 = 0x9e37_79b9;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state
        };
        let (mut hits, mut evictions) = (0, 0);
        for step in 0..20_000 {
            let roll = next() % 100;
            // Up to 24 distinct sizes, more than CACHE_SIZE, so the clock has to evict.
            let width = (next() % 24) as f32;
            if roll < 2 {
                cache.clear();
                reference = ArrayMeasureCache::new();
            } else if roll < 55 {
                let answer = cache.get(&input(width));
                assert_eq!(answer, reference.get(&input(width)), "lookup at step {step}");
                hits += usize::from(answer.is_some());
            } else {
                let full = cache.measure_entries.len() == CACHE_SIZE;
                let had = cache.get(&input(width)).is_some();
                reference.get(&input(width));
                cache.store(&input(width), output(width + step as f32), false);
                reference.store(&input(width), output(width + step as f32));
                evictions += usize::from(full && !had);
            }
            let filled: Vec<_> = reference.entries.iter().flatten().copied().collect();
            assert_eq!(filled.as_slice(), cache.measure_entries.as_slice(), "entries at step {step}");
            assert_eq!(reference.entries.iter().position(Option::is_none).unwrap_or(CACHE_SIZE), filled.len());
            assert_eq!(cache.recently_used_entries, reference.recently_used, "used bits at step {step}");
            assert_eq!(cache.next_measure_entry, reference.next, "cursor at step {step}");
        }
        // The run exercised both answers and the eviction path, not only an empty cache.
        assert!(hits > 1000 && evictions > 100, "hits {hits}, evictions {evictions}");
    }

    /// RINCH (rinch #3857): a measure of a node that reads its parent's height holds under that
    /// height only, any other one's under any height
    #[test]
    fn a_measure_that_read_the_parents_height_is_keyed_on_it() {
        let under =
            |height| LayoutInput { parent_size: Size { width: Some(200.0), height: Some(height) }, ..input(1.0) };
        for reads in [false, true] {
            let mut cache = Cache::new();
            cache.store(&under(300.0), output(7.0), reads);
            assert_eq!(cache.get(&under(300.0)), Some(output(7.0)));
            assert_eq!(cache.get(&under(180.0)).is_some(), !reads);
        }
    }
}
