//! [`ElementBox`]: the box an [`AnyElement`] keeps its element in, whose
//! memory is reused for the next element of the same layout.
//!
//! A tree rebuilt every frame drops as many elements as it builds, mostly of a
//! few types. The allocator's malloc and free cost several hundred instructions
//! a pair; handing the memory of a dropped element to the next element of that
//! size costs a few dozen.

use super::Element;
use std::alloc::{Layout, alloc, dealloc, handle_alloc_error};
use std::cell::RefCell;
use std::ops::{Deref, DerefMut};
use std::ptr::NonNull;

/// Most bytes of larger (`> SLAB_MAX_ELEM_SIZE`) dropped elements one thread
/// keeps for reuse; past it, they are freed.
const MAX_LARGE_POOLED_BYTES: usize = 4 << 20;

/// 16 KiB slabs with standard 16-byte alignment for small (`<= 256` byte)
/// elements (`Text`, `StyledText`, `ViewElement`). Packing small elements into
/// 16 KiB blocks keeps them out of non-purging tiny/nano allocator zones so
/// empty slabs return to the OS immediately after transient spikes, without
/// paying over-alignment bloat.
const SLAB_SIZE: usize = 16 * 1024;
const SLAB_ALIGN: usize = 16;
const SLAB_HEADER_SIZE: usize = 64;
const SLOT_PREFIX: usize = 16;
const SLAB_MAX_ELEM_SIZE: usize = 256;
const SLAB_MAX_ELEM_ALIGN: usize = 16;
const SLAB_CLASSES: usize = SLAB_MAX_ELEM_SIZE / 16;
/// Keep up to 64 empty slabs (1 MiB) for zero-allocation steady-state rebuilds;
/// any spike beyond this is immediately deallocated back to the OS.
const MAX_EMPTY_SLABS: usize = 64;

const SLAB_LAYOUT: Layout = match Layout::from_size_align(SLAB_SIZE, SLAB_ALIGN) {
    Ok(layout) => layout,
    Err(_) => unreachable!(),
};

#[inline]
const fn is_slab_layout(layout: Layout) -> bool {
    layout.size() > 0
        && layout.size() <= SLAB_MAX_ELEM_SIZE
        && layout.align() <= SLAB_MAX_ELEM_ALIGN
}

#[inline]
const fn slab_class_and_stride(size: usize) -> (usize, usize) {
    let elem_stride = (size + 15) & !15;
    ((elem_stride >> 4) - 1, SLOT_PREFIX + elem_stride)
}

#[repr(C, align(16))]
struct SlabHeader {
    prev: Option<NonNull<SlabHeader>>,
    next: Option<NonNull<SlabHeader>>,
    free_head: Option<NonNull<u8>>,
    stride: u16,
    capacity: u16,
    bump: u16,
    live: u16,
    class_idx: u8,
    in_partial: bool,
}

const _: () = assert!(std::mem::size_of::<SlabHeader>() <= SLAB_HEADER_SIZE);

impl SlabHeader {
    #[inline]
    unsafe fn init(slab: NonNull<u8>, class_idx: usize, stride: usize) -> NonNull<SlabHeader> {
        let header = slab.cast::<SlabHeader>();
        let capacity = ((SLAB_SIZE - SLAB_HEADER_SIZE) / stride) as u16;
        debug_assert!(capacity >= 2);
        // SAFETY: `slab` is 16-byte aligned and large enough for `SlabHeader`.
        unsafe {
            header.as_ptr().write(SlabHeader {
                prev: None,
                next: None,
                free_head: None,
                stride: stride as u16,
                capacity,
                bump: 0,
                live: 0,
                class_idx: class_idx as u8,
                in_partial: false,
            });
        }
        header
    }

    #[inline]
    unsafe fn alloc_slot(mut header_ptr: NonNull<SlabHeader>) -> NonNull<u8> {
        // SAFETY: caller holds unique thread-local access to the slab header.
        let header = unsafe { header_ptr.as_mut() };
        debug_assert!(header.live < header.capacity);
        header.live += 1;
        if let Some(elem_ptr) = header.free_head {
            // SAFETY: free slots hold the next free element pointer in their first word
            // (every element stride is >= 16 bytes and 16-byte aligned), and still
            // retain their back-pointer to `header_ptr` at `elem_ptr - 8`.
            header.free_head = unsafe { elem_ptr.cast::<Option<NonNull<u8>>>().as_ptr().read() };
            return elem_ptr;
        }
        let idx = header.bump;
        header.bump = idx + 1;
        let slot_offset = SLAB_HEADER_SIZE + idx as usize * header.stride as usize;
        // SAFETY: `idx < capacity`, so `slot_offset + stride <= SLAB_SIZE`.
        unsafe {
            let slot_base = header_ptr.cast::<u8>().as_ptr().add(slot_offset);
            let elem_ptr = slot_base.add(SLOT_PREFIX);
            (elem_ptr as *mut NonNull<SlabHeader>)
                .sub(1)
                .write(header_ptr);
            NonNull::new_unchecked(elem_ptr)
        }
    }

    #[inline]
    unsafe fn from_elem_ptr(elem_ptr: NonNull<u8>) -> NonNull<SlabHeader> {
        // SAFETY: `alloc_slot` writes the owning `SlabHeader` pointer immediately
        // before every returned element pointer.
        unsafe { (elem_ptr.as_ptr() as *const NonNull<SlabHeader>).sub(1).read() }
    }
}

/// Thread-local slab allocator for small (`<= 256` byte) elements, plus a
/// size-class free list for larger elements.
struct Pool {
    partial: [Option<NonNull<SlabHeader>>; SLAB_CLASSES],
    empty_slabs: Vec<NonNull<u8>>,
    large_classes: Vec<(Layout, Vec<NonNull<u8>>)>,
    large_bytes: usize,
}

impl Pool {
    const fn new() -> Self {
        Self {
            partial: [None; SLAB_CLASSES],
            empty_slabs: Vec::new(),
            large_classes: Vec::new(),
            large_bytes: 0,
        }
    }

    #[inline]
    fn push_partial(&mut self, class_idx: usize, mut header_ptr: NonNull<SlabHeader>) {
        // SAFETY: thread-local pool owns the intrusive partial list links.
        let header = unsafe { header_ptr.as_mut() };
        debug_assert!(!header.in_partial);
        let old_head = self.partial[class_idx];
        header.prev = None;
        header.next = old_head;
        header.in_partial = true;
        if let Some(mut old) = old_head {
            unsafe { old.as_mut().prev = Some(header_ptr) };
        }
        self.partial[class_idx] = Some(header_ptr);
    }

    #[inline]
    fn unlink_partial(&mut self, class_idx: usize, mut header_ptr: NonNull<SlabHeader>) {
        // SAFETY: thread-local pool owns the intrusive partial list links.
        let header = unsafe { header_ptr.as_mut() };
        debug_assert!(header.in_partial);
        let prev = header.prev.take();
        let next = header.next.take();
        header.in_partial = false;
        match prev {
            Some(mut prev_ptr) => unsafe { prev_ptr.as_mut().next = next },
            None => self.partial[class_idx] = next,
        }
        if let Some(mut next_ptr) = next {
            unsafe { next_ptr.as_mut().prev = prev };
        }
    }

    #[inline]
    fn alloc_slab_slot(&mut self, size: usize) -> NonNull<u8> {
        let (class_idx, stride) = slab_class_and_stride(size);
        let header_ptr = match self.partial[class_idx] {
            Some(ptr) => ptr,
            None => {
                let raw = self.empty_slabs.pop().unwrap_or_else(|| {
                    // SAFETY: `SLAB_LAYOUT` has non-zero size and power-of-two alignment.
                    NonNull::new(unsafe { alloc(SLAB_LAYOUT) })
                        .unwrap_or_else(|| handle_alloc_error(SLAB_LAYOUT))
                });
                let ptr = unsafe { SlabHeader::init(raw, class_idx, stride) };
                self.push_partial(class_idx, ptr);
                ptr
            }
        };
        let slot = unsafe { SlabHeader::alloc_slot(header_ptr) };
        // SAFETY: header is live; unlink once full so `partial[class_idx]` always
        // points to a slab with at least one free slot.
        if unsafe { header_ptr.as_ref().live == header_ptr.as_ref().capacity } {
            self.unlink_partial(class_idx, header_ptr);
        }
        slot
    }

    #[inline]
    fn free_slab_slot(&mut self, slot: NonNull<u8>) {
        // SAFETY: `slot` came from `alloc_slab_slot` with its `SlabHeader` pointer at `slot - 8`.
        let mut header_ptr = unsafe { SlabHeader::from_elem_ptr(slot) };
        let header = unsafe { header_ptr.as_mut() };
        let class_idx = header.class_idx as usize;
        // SAFETY: `slot` is >= 16 bytes, 16-byte aligned, and just dropped.
        unsafe { slot.cast::<Option<NonNull<u8>>>().as_ptr().write(header.free_head) };
        header.free_head = Some(slot);
        let was_full = header.live == header.capacity;
        header.live -= 1;
        if header.live == 0 {
            if header.in_partial {
                self.unlink_partial(class_idx, header_ptr);
            }
            let raw = header_ptr.cast::<u8>();
            if self.empty_slabs.len() < MAX_EMPTY_SLABS {
                self.empty_slabs.push(raw);
            } else {
                // SAFETY: `raw` was allocated with `SLAB_LAYOUT` and has 0 live elements.
                unsafe { dealloc(raw.as_ptr(), SLAB_LAYOUT) };
            }
        } else if was_full && !header.in_partial {
            self.push_partial(class_idx, header_ptr);
        }
    }

    fn take_large(&mut self, layout: Layout) -> Option<NonNull<u8>> {
        let (_, blocks) = self
            .large_classes
            .iter_mut()
            .find(|(at, _)| *at == layout)?;
        let block = blocks.pop()?;
        self.large_bytes -= layout.size();
        Some(block)
    }

    /// Keeps `block`, or hands it back when the large pool is full.
    fn keep_large(&mut self, layout: Layout, block: NonNull<u8>) -> Result<(), NonNull<u8>> {
        if self.large_bytes + layout.size() > MAX_LARGE_POOLED_BYTES {
            return Err(block);
        }
        let index = match self.large_classes.iter().position(|(at, _)| *at == layout) {
            Some(index) => index,
            None => {
                self.large_classes.push((layout, Vec::new()));
                self.large_classes.len() - 1
            }
        };
        self.large_classes[index].1.push(block);
        self.large_bytes += layout.size();
        Ok(())
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        for raw in self.empty_slabs.drain(..) {
            // SAFETY: every empty slab was allocated with `SLAB_LAYOUT` and has 0 live elements.
            unsafe { dealloc(raw.as_ptr(), SLAB_LAYOUT) };
        }
        // Detach partial slabs that still have live elements; their last
        // `ElementBox::drop` will see TLS unavailable and deallocate the slab.
        for head in &mut self.partial {
            let mut cur = head.take();
            while let Some(mut ptr) = cur {
                let header = unsafe { ptr.as_mut() };
                cur = header.next.take();
                header.prev = None;
                header.in_partial = false;
            }
        }
        for (layout, blocks) in &self.large_classes {
            for block in blocks {
                // SAFETY: every block was allocated with `layout`; see `ElementBox::new_with_init`.
                unsafe { dealloc(block.as_ptr(), *layout) };
            }
        }
    }
}

thread_local! {
    static POOL: RefCell<Pool> = const { RefCell::new(Pool::new()) };
}

/// An owned `dyn Element` on the heap, as a `Box` would hold it.
pub(super) struct ElementBox(NonNull<dyn Element>);

impl ElementBox {
    #[inline]
    pub(super) fn new_with_init<E: Element, R>(element: E, init: impl FnOnce(&mut E) -> R) -> (Self, R) {
        let layout = Layout::new::<E>();
        if layout.size() == 0 {
            let mut element = element;
            let meta = init(&mut element);
            let boxed = Self(NonNull::from(Box::leak(
                Box::new(element) as Box<dyn Element>
            )));
            return (boxed, meta);
        }
        let block = if is_slab_layout(layout) {
            POOL.try_with(|pool| pool.borrow_mut().alloc_slab_slot(layout.size()))
                .unwrap_or_else(|_| {
                    let (class_idx, stride) = slab_class_and_stride(layout.size());
                    let raw = NonNull::new(unsafe { alloc(SLAB_LAYOUT) })
                        .unwrap_or_else(|| handle_alloc_error(SLAB_LAYOUT));
                    let header = unsafe { SlabHeader::init(raw, class_idx, stride) };
                    unsafe { SlabHeader::alloc_slot(header) }
                })
        } else {
            POOL.try_with(|pool| pool.borrow_mut().take_large(layout))
                .ok()
                .flatten()
                .unwrap_or_else(|| {
                    // SAFETY: `layout` has a non-zero size.
                    NonNull::new(unsafe { alloc(layout) })
                        .unwrap_or_else(|| handle_alloc_error(layout))
                })
        };
        let mut element_ptr = block.cast::<E>();
        // SAFETY: the block is fresh or freed memory of `E`'s layout.
        unsafe { element_ptr.as_ptr().write(element) };
        // SAFETY: `element_ptr` now owns a valid `E` uniquely accessed here.
        let meta = init(unsafe { element_ptr.as_mut() });
        (Self(element_ptr as NonNull<dyn Element>), meta)
    }

    /// Returns a shared reference to the boxed `E` without dynamic `TypeId` dispatch.
    ///
    /// # Safety
    /// The caller must guarantee this `ElementBox` was constructed with type `E`.
    #[inline]
    pub(super) unsafe fn downcast_ref_unchecked<E: Element>(&self) -> &E {
        debug_assert_eq!((**self).type_id(), std::any::TypeId::of::<E>());
        // SAFETY: caller guarantees the concrete type is `E` and `&self` borrows it.
        unsafe { self.0.cast::<E>().as_ref() }
    }

    /// Returns a mutable reference to the boxed `E` without dynamic `TypeId` dispatch.
    ///
    /// # Safety
    /// The caller must guarantee this `ElementBox` was constructed with type `E`.
    #[inline]
    pub(super) unsafe fn downcast_mut_unchecked<E: Element>(&mut self) -> &mut E {
        debug_assert_eq!((**self).type_id(), std::any::TypeId::of::<E>());
        // SAFETY: caller guarantees the concrete type is `E` and `&mut self` borrows it uniquely.
        unsafe { self.0.cast::<E>().as_mut() }
    }
}

impl Deref for ElementBox {
    type Target = dyn Element;

    fn deref(&self) -> &Self::Target {
        // SAFETY: the pointer owns a live element until `drop`.
        unsafe { self.0.as_ref() }
    }
}

impl DerefMut for ElementBox {
    fn deref_mut(&mut self) -> &mut Self::Target {
        // SAFETY: as in `deref`, and `&mut self` makes the access unique.
        unsafe { self.0.as_mut() }
    }
}

impl Drop for ElementBox {
    fn drop(&mut self) {
        let layout = Layout::for_value::<dyn Element>(&**self);
        // SAFETY: the element is live and dropped once; its memory stays
        // allocated with `layout` until freed below or reused.
        unsafe { self.0.as_ptr().drop_in_place() };
        if layout.size() == 0 {
            return;
        }
        let block = self.0.cast::<u8>();
        if is_slab_layout(layout) {
            if POOL
                .try_with(|pool| pool.borrow_mut().free_slab_slot(block))
                .is_err()
            {
                // SAFETY: thread TLS already exited; read back-pointer and
                // release the slab when its last element drops.
                let mut header_ptr = unsafe { SlabHeader::from_elem_ptr(block) };
                let header = unsafe { header_ptr.as_mut() };
                header.live -= 1;
                if header.live == 0 {
                    unsafe { dealloc(header_ptr.cast::<u8>().as_ptr(), SLAB_LAYOUT) };
                }
            }
            return;
        }
        // Dropping the element above may have used the pool; it is free again.
        let kept = POOL.try_with(|pool| pool.borrow_mut().keep_large(layout, block));
        if !matches!(kept, Ok(Ok(()))) {
            // SAFETY: allocated with `layout` and no longer used.
            unsafe { dealloc(block.as_ptr(), layout) };
        }
    }
}
