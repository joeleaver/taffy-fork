//! RINCH: restyling a node whose style no other node shares does not allocate
//! (`src/tree/stored_style.rs`). An integration test because it needs a global
//! allocator, which the crate's `deny(unsafe_code)` rules out in a unit test.

use taffy::prelude::*;

fn block() -> Style {
    Style { display: Display::Block, ..Style::DEFAULT }
}

fn sized(width: f32) -> Style {
    Style { size: Size { width: length(width), height: auto() }, ..block() }
}

/// Counts the allocations made on the calling thread inside [`allocations::count`], through a
/// global allocator that otherwise forwards to the system's
mod allocations {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;

    std::thread_local! {
        static COUNTING: Cell<bool> = const { Cell::new(false) };
        static COUNT: Cell<usize> = const { Cell::new(0) };
    }

    struct Counting;

    fn note() {
        if COUNTING.try_with(Cell::get).unwrap_or(false) {
            let _ = COUNT.try_with(|n| n.set(n.get() + 1));
        }
    }

    // SAFETY: forwards every call to the system allocator unchanged; it only counts.
    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            note();
            unsafe { System.alloc(layout) }
        }
        unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
            note();
            unsafe { System.alloc_zeroed(layout) }
        }
        unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
            note();
            unsafe { System.realloc(ptr, layout, new_size) }
        }
        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            unsafe { System.dealloc(ptr, layout) }
        }
    }

    #[global_allocator]
    static GLOBAL: Counting = Counting;

    /// How many allocations `f` made on this thread
    pub(super) fn count(f: impl FnOnce()) -> usize {
        COUNT.with(|n| n.set(0));
        COUNTING.with(|c| c.set(true));
        f();
        COUNTING.with(|c| c.set(false));
        COUNT.with(Cell::get)
    }
}

#[test]
fn restyling_a_node_alone_in_its_style_does_not_allocate() {
    let mut taffy: TaffyTree<()> = TaffyTree::new();
    let _rows: Vec<_> = (0..50).map(|_| taffy.new_leaf(sized(10.0)).unwrap()).collect();
    // Shares every hashed field with the animated node's styles below but `flex_grow`, so the
    // `flex_grow` restyles land in a bucket of several styles.
    let _partner = taffy.new_leaf(Style { flex_grow: 100.0, ..sized(500.0) }).unwrap();
    let animated = taffy.new_leaf(sized(500.0)).unwrap();
    let restyle = |taffy: &mut TaffyTree<()>, i: usize| {
        // A hashed field (the width) and then a field the hash leaves out (`flex_grow`).
        taffy.set_style(animated, sized(1000.0 + i as f32)).unwrap();
        taffy.set_style(animated, Style { flex_grow: i as f32, ..sized(500.0) }).unwrap();
    };
    // The table's hash map grows to its working size once (measured: one allocation, at the
    // 101st restyle pair, as removals' tombstones fill it); after that it rehashes in place.
    for i in 0..200 {
        restyle(&mut taffy, i);
    }
    let made = allocations::count(|| {
        for i in 200..2200 {
            restyle(&mut taffy, i);
        }
    });
    assert_eq!(made, 0, "4,000 restyles of a node no other node shares a style with");
    assert_eq!(*taffy.style(animated).unwrap(), Style { flex_grow: 2199.0, ..sized(500.0) });
}
