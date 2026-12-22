#![no_std]

use allocator::{AllocError, AllocResult, BaseAllocator, ByteAllocator, PageAllocator};
use core::alloc::Layout;
use core::ptr::NonNull;

/// Early memory allocator
/// Use it before formal bytes-allocator and pages-allocator can work!
/// This is a double-end memory range:
/// - Alloc bytes forward
/// - Alloc pages backward
///
/// [ bytes-used | avail-area | pages-used ]
/// |            | -->    <-- |            |
/// start       b_pos        p_pos       end
///
/// For bytes area, 'count' records number of allocations.
/// When it goes down to ZERO, free bytes-used area.
/// For pages area, it will never be freed!
///
pub struct EarlyAllocator<const SIZE: usize> {
    /// The start address of the whole memory region.
    start: usize,
    /// The end address (exclusive) of the whole memory region.
    end: usize,
    /// Current position of the byte-allocation pointer, grows towards `end`.
    b_pos: usize,
    /// Current position of the page-allocation pointer, grows towards `start`.
    ///
    /// It is always aligned down to `SIZE`, and marks the *lowest* address of
    /// the pages area, i.e. pages occupy `[p_pos, end)`.
    p_pos: usize,
    /// Number of outstanding byte allocations. When it drops to zero, the whole
    /// bytes-used area is reclaimed by resetting `b_pos` back to `start`.
    count: usize,
}

impl<const SIZE: usize> EarlyAllocator<SIZE> {
    pub const fn new() -> Self {
        Self {
            start: 0,
            end: 0,
            b_pos: 0,
            p_pos: 0,
            count: 0,
        }
    }
}

impl<const SIZE: usize> Default for EarlyAllocator<SIZE> {
    fn default() -> Self {
        Self::new()
    }
}

/// Aligns `addr` up to the next multiple of `align`, which must be a power of 2.
const fn align_up(addr: usize, align: usize) -> usize {
    (addr + align - 1) & !(align - 1)
}

/// Aligns `addr` down to the previous multiple of `align`, which must be a
/// power of 2.
const fn align_down(addr: usize, align: usize) -> usize {
    addr & !(align - 1)
}

impl<const SIZE: usize> BaseAllocator for EarlyAllocator<SIZE> {
    fn init(&mut self, start: usize, size: usize) {
        let end = start + size;
        self.start = start;
        self.end = end;
        self.b_pos = start;
        // The pages area is initially empty and must stay page aligned.
        self.p_pos = align_down(end, SIZE);
        self.count = 0;
    }

    fn add_memory(&mut self, _start: usize, _size: usize) -> AllocResult {
        // A bump allocator cannot merge an arbitrary extra region without a
        // free list, so adding memory is not supported.
        Err(AllocError::InvalidParam)
    }
}

impl<const SIZE: usize> ByteAllocator for EarlyAllocator<SIZE> {
    fn alloc(&mut self, layout: Layout) -> AllocResult<NonNull<u8>> {
        // `Layout` guarantees a non-zero power-of-two alignment.
        let align = layout.align();
        let alloc_start = align_up(self.b_pos, align);
        let alloc_end = alloc_start
            .checked_add(layout.size())
            .ok_or(AllocError::NoMemory)?;

        // The bytes area may not grow into the pages area.
        if alloc_end > self.p_pos {
            return Err(AllocError::NoMemory);
        }

        self.b_pos = alloc_end;
        self.count += 1;
        // SAFETY: `alloc_start` lies inside the region and is non-null because
        // the allocator only ever covers real memory.
        Ok(unsafe { NonNull::new_unchecked(alloc_start as *mut u8) })
    }

    fn dealloc(&mut self, _pos: NonNull<u8>, _layout: Layout) {
        // Bump allocation cannot reclaim an individual block, so blocks are
        // freed all at once once the last one is released.
        if self.count == 0 {
            // Defensive: an unmatched dealloc must not wrap the counter around,
            // otherwise the bytes area could never be reclaimed again.
            debug_assert!(false, "unmatched dealloc in bump allocator");
            return;
        }
        self.count -= 1;
        if self.count == 0 {
            // No outstanding byte allocations: rewind the whole bytes area.
            // The memory is considered dead and will not be reused before that.
            self.b_pos = self.start;
        }
    }

    fn total_bytes(&self) -> usize {
        self.end.saturating_sub(self.start)
    }

    fn used_bytes(&self) -> usize {
        self.b_pos.saturating_sub(self.start)
    }

    fn available_bytes(&self) -> usize {
        self.p_pos.saturating_sub(self.b_pos)
    }
}

impl<const SIZE: usize> PageAllocator for EarlyAllocator<SIZE> {
    const PAGE_SIZE: usize = SIZE;

    fn alloc_pages(&mut self, num_pages: usize, align_pow2: usize) -> AllocResult<usize> {
        if align_pow2 == 0 || !align_pow2.is_power_of_two() || align_pow2 < SIZE {
            return Err(AllocError::InvalidParam);
        }
        let bytes = num_pages.checked_mul(SIZE).ok_or(AllocError::NoMemory)?;
        if bytes == 0 {
            return Err(AllocError::InvalidParam);
        }

        // Allocate downward: the new pages area is `[pos, self.p_pos)`.
        let pos = align_down(self.p_pos.checked_sub(bytes).ok_or(AllocError::NoMemory)?, align_pow2);
        if pos < self.b_pos {
            return Err(AllocError::NoMemory);
        }

        self.p_pos = pos;
        Ok(pos)
    }

    fn dealloc_pages(&mut self, _pos: usize, _num_pages: usize) {
        // Pages are never freed by design: the pages area only shrinks upward
        // when bytes grow, so reclaiming out of order is unsafe.
    }

    fn total_pages(&self) -> usize {
        self.total_bytes() / SIZE
    }

    fn used_pages(&self) -> usize {
        (self.end.saturating_sub(self.p_pos)) / SIZE
    }

    fn available_pages(&self) -> usize {
        (self.p_pos.saturating_sub(self.b_pos)) / SIZE
    }
}