//! A step allocates nothing once warm: every array the step uses is a
//! window's, a tile's own (kept with its capacity when the class changes)
//! or the set's per-tile work, all reused from step to step.
//!
//! A counting allocator counts the allocations made on the calling
//! thread. Each scene is stepped on one thread (`TileSet::step`) for a few
//! steps to warm up, then for 20 more, counting:
//!
//! - the throughput waves at 64 x 64 in tiles of 32 as the dense step, as
//!   Heat tiles, and with 2 and 4 components: zero allocations a step;
//! - gate 5's mixed scene (tiles change class, reservoirs, caves, fuel
//!   burning, vapour, smoke decaying): a step allocates only when a lane
//!   list grows, that is when a substance enters a tile or a process
//!   remainder appears in a segment for the first time; the test reports
//!   the count and checks that it falls to zero once the scene has run.

mod common;
use common::*;
use fluids_sim::{LevelConsts, TileSet};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

struct Counting;

thread_local! {
    static COUNT: Cell<u64> = const { Cell::new(0) };
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        COUNT.with(|c| c.set(c.get() + 1));
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        COUNT.with(|c| c.set(c.get() + 1));
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static A: Counting = Counting;

fn count() -> u64 {
    COUNT.with(|c| c.get())
}

/// Allocations of each of `steps` steps after `warm` steps.
fn per_step(c: &mut TileSet, warm: usize, steps: usize) -> Vec<u64> {
    for _ in 0..warm {
        c.step();
    }
    (0..steps)
        .map(|_| {
            let a = count();
            c.step();
            count() - a
        })
        .collect()
}

#[test]
fn a_warm_step_allocates_nothing() {
    for (name, lanes) in [("dense", 0), ("heat", 1), ("mixed 2", 2), ("mixed 4", 4)] {
        let mut c = throughput_waves(64, 32, lanes);
        let a = per_step(&mut c, 3, 20);
        let k = c.class_counts();
        eprintln!("allocations: {name} (classes {k:?}): {a:?}");
        assert!(a.iter().all(|&x| x == 0), "{name}: {a:?}");
    }
}

#[test]
fn a_changing_scene_allocates_only_while_lane_lists_grow() {
    let mut c = gate5_mixed(LevelConsts::new(2, 2), 16);
    let early = per_step(&mut c, 3, 20);
    let late = per_step(&mut c, 400, 20);
    eprintln!(
        "allocations: gate 5 mixed, steps 4 to 23: {early:?} (total {}); steps 424 to 443: {late:?}; classes at the end {:?}",
        early.iter().sum::<u64>(),
        c.class_counts()
    );
    assert!(late.iter().all(|&x| x == 0), "{late:?}");
}
