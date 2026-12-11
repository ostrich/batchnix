//! Estimate how much input Windows SORT can handle with an explicit /M limit.
//! A run is one batch of records that SORT can sort together in memory.

pub(super) const MIN_MEMORY_BYTES: usize = 160 * 1024;
const PAGE_BYTES: usize = 4096;
const MAX_IO_BUFFER_BYTES: usize = 256 * 1024;
const MERGE_RUN_BYTES: usize = 120;
const RECORD_POINTER_BYTES: usize = 8;

pub(super) struct WindowsRunBudget {
    bytes_per_character: usize,
    record_reserve_bytes: usize,
    run_bytes: usize,
    remaining_bytes: usize,
    runs_left: usize,
    raised_minimum: bool,
}

pub(super) enum RecordAdmission {
    Fits,
    NextRun,
    Exhausted,
}

impl WindowsRunBudget {
    pub(super) fn new(requested: usize, record_limit: usize, unique: bool, c_locale: bool) -> Self {
        let limit = requested
            .clamp(MIN_MEMORY_BYTES, (u32::MAX as usize) & !(PAGE_BYTES - 1))
            .next_multiple_of(PAGE_BYTES);
        let record_limit = record_limit.max(128);
        let bytes_per_character = if c_locale { 1 } else { 2 };
        let record_reserve_bytes = record_limit * bytes_per_character;
        // Windows rounds the I/O buffers and wide record buffers to pages.
        let io_buffer_bytes =
            ((limit / 40 / PAGE_BYTES) * PAGE_BYTES).clamp(PAGE_BYTES, MAX_IO_BUFFER_BYTES);
        let wide_record_buffer_bytes = (record_limit * 2).next_multiple_of(PAGE_BYTES);
        let merge_offset =
            2 * io_buffer_bytes + wide_record_buffer_bytes * (1 + usize::from(unique));
        let record_offset = merge_offset + 2 * io_buffer_bytes;
        // SORT needs room to read the first records before it decides how
        // to split the input into sorted runs.
        let initial_record_bytes = (4 * record_limit.max(4096) + 8000).next_multiple_of(PAGE_BYTES);
        let minimum = record_offset + initial_record_bytes;
        let raised_minimum = requested < MIN_MEMORY_BYTES || limit < minimum;
        let limit = limit.max(minimum);

        // During a merge, each run needs two pages for I/O, one record and
        // some tracking data. Reserve that tracking space even while sorting
        // so we can merge all the runs in one pass.
        let run_limit =
            (limit - merge_offset) / (2 * PAGE_BYTES + record_reserve_bytes + MERGE_RUN_BYTES);
        let run_bytes = limit - record_offset - run_limit * MERGE_RUN_BYTES;
        Self {
            bytes_per_character,
            record_reserve_bytes,
            run_bytes,
            remaining_bytes: run_bytes.max(initial_record_bytes),
            runs_left: run_limit - 1,
            raised_minimum,
        }
    }

    pub(super) fn raised_minimum(&self) -> bool {
        self.raised_minimum
    }

    pub(super) fn push_record(&mut self, bytes: usize) -> RecordAdmission {
        // Before reading a record, Windows SORT checks that the longest
        // allowed record would fit. Once it knows the length, it counts only
        // the actual text, its terminator and one pointer toward the limit.
        let next_run = self.remaining_bytes < self.record_reserve_bytes + 2 * RECORD_POINTER_BYTES;
        if next_run {
            if self.runs_left == 0 {
                return RecordAdmission::Exhausted;
            }
            self.runs_left -= 1;
            self.remaining_bytes = self.run_bytes;
        }
        self.remaining_bytes -= (bytes + 1) * self.bytes_per_character + RECORD_POINTER_BYTES;
        if next_run {
            RecordAdmission::NextRun
        } else {
            RecordAdmission::Fits
        }
    }
}
