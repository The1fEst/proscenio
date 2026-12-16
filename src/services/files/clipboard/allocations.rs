use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

thread_local! {
    static ALLOCATED_BYTES: Cell<isize> = const { Cell::new(0) };
    static PEAK_BYTES: Cell<isize> = const { Cell::new(0) };
}

struct MeasuringAllocator;

#[global_allocator]
static ALLOCATOR: MeasuringAllocator = MeasuringAllocator;

fn record(byte_count: isize) {
    let _ = ALLOCATED_BYTES.try_with(|allocated_bytes| {
        allocated_bytes.set(allocated_bytes.get() + byte_count);
        PEAK_BYTES.with(|peak_bytes| peak_bytes.set(peak_bytes.get().max(allocated_bytes.get())));
    });
}

unsafe impl GlobalAlloc for MeasuringAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        record(layout.size() as isize);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        record(-(layout.size() as isize));
        unsafe { System.dealloc(pointer, layout) }
    }
}

pub fn measure_peak_bytes(action: impl FnOnce()) -> usize {
    let start_bytes = ALLOCATED_BYTES.get();
    PEAK_BYTES.set(start_bytes);
    action();
    (PEAK_BYTES.get() - start_bytes) as usize
}
