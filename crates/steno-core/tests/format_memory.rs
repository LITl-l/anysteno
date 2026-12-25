//! What a formatter keeps in memory. Alone in its own test binary because
//! counting allocations takes over the global allocator.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use steno_core::Formatter;

thread_local! {
    // Per thread, so the test harness's own threads cannot disturb the count.
    static LIVE: Cell<isize> = const { Cell::new(0) };
}

struct Counting;

// SAFETY: every call is forwarded unchanged to `System`. `realloc` is left to
// its default, which goes through `alloc` and `dealloc`.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        LIVE.with(|n| n.set(n.get() + layout.size() as isize));
        System.alloc(layout)
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE.with(|n| n.set(n.get() - layout.size() as isize));
        System.dealloc(ptr, layout)
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Bytes a formatter holds after rendering `cycle` over and over.
fn held(spaces: bool, cycle: &[&str], translations: usize) -> isize {
    let before = LIVE.with(Cell::get);
    let mut f = Formatter::with_spaces(spaces);
    for t in cycle.iter().cycle().take(translations) {
        f.apply(t);
    }
    let held = LIVE.with(Cell::get) - before;
    drop(f);
    held
}

#[test]
fn memory_grows_in_proportion_to_what_was_typed() {
    // Without spaces the whole text is one word, so a retro operator that
    // changes one letter has the entire text in its reach.
    let cases: [(bool, &[&str]); 2] =
        [(true, &["word"]), (false, &["word", "{*-|}", "か", "{*>}"])];
    for (spaces, cycle) in cases {
        let (short, long) = (held(spaces, cycle, 500), held(spaces, cycle, 2_000));
        // Linear growth is 4x; the slack is for spare capacity in buffers
        // that grow by doubling. Quadratic growth would be 16x.
        assert!(
            long <= 8 * short,
            "{cycle:?}: {short} bytes after 500, {long} after 2000"
        );
    }
}
