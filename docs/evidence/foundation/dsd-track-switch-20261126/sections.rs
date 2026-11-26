// ABOUTME: Count disjoint production regions within the existing renderer-thread allocation measurement.
// ABOUTME: Keep probe storage inline so reading a section cannot alter its measured heap traffic.
pub const DSD_SECTIONS: usize = 7;
thread_local! {
    static DSD_MARKS: Cell<[(usize, AllocationCounts); DSD_SECTIONS]> = const {
        Cell::new([(0, AllocationCounts { allocations: 0, frees: 0 }); DSD_SECTIONS])
    };
}
pub fn section<T>(index: usize, operation: impl FnOnce() -> T) -> T {
    if !TRACKING.with(Cell::get) {
        return operation();
    }
    let before = COUNTS.with(Cell::get);
    let result = operation();
    let after = COUNTS.with(Cell::get);
    DSD_MARKS.with(|marks| {
        let mut set = marks.get();
        let (calls, measured) = &mut set[index];
        *calls += 1;
        measured.allocations += after.allocations - before.allocations;
        measured.frees += after.frees - before.frees;
        marks.set(set);
    });
    result
}
pub fn take_sections() -> [(usize, AllocationCounts); DSD_SECTIONS] {
    DSD_MARKS.with(|s| s.replace([(0, AllocationCounts::default()); DSD_SECTIONS]))
}
