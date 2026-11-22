//! Pure computations for loading a user image.
//!
//! Both parts of this module are plain arithmetic on the numbers of a
//! validated image. They live in the library, so the host can check them
//! without a kernel, and the kernel uses exactly the same code.
//!
//! The startup block describes what a user program finds on its stack when it
//! starts, and the page range describes which pages a loadable segment
//! occupies.

use crate::elf::Segment;

/// The page size of the user mapping.
pub const PAGE_SIZE: u64 = 4096;
/// Alignment of the stack pointer a user program starts with.
pub const STACK_ALIGNMENT: usize = 16;
/// Number of words of the startup block: the argument count, one program name
/// pointer, the end of the argument vector and the end of the environment
/// vector.
pub const BLOCK_WORDS: usize = 4;

/// The addresses of the startup block inside the user stack.
///
/// Every address is an absolute user virtual address, not an offset into a
/// page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StartupLayout {
    /// User virtual address of the first character of the program name.
    pub name: usize,
    /// Length of the program name without its terminator.
    pub name_len: usize,
    /// User virtual address of the argument block.
    pub block: usize,
}

impl StartupLayout {
    /// User virtual address of the terminator of the program name.
    pub fn terminator(&self) -> usize {
        self.name + self.name_len
    }

    /// User virtual address of the stack pointer the program starts with.
    pub fn stack_pointer(&self) -> usize {
        self.block
    }
}

/// Compute the layout of the startup block inside one stack page.
///
/// The addresses are absolute user virtual addresses. The program name ends at
/// the top of the page and its terminator is the last byte of the page. The
/// argument block sits below the name on a 16 byte boundary. The result is
/// `None` when the name does not fit next to the argument block.
pub fn startup_layout(page: usize, page_size: usize, name_len: usize) -> Option<StartupLayout> {
    startup_block_layout(page, page_size, name_len, BLOCK_WORDS, 0)
}

/// The normal Linux-style entry block includes an AT_NULL pair even if no
/// auxiliary properties are supplied. No environment strings are invented.
pub fn startup_layout_aux(
    page: usize,
    page_size: usize,
    name_len: usize,
    auxiliary_pairs: usize,
) -> Option<StartupLayout> {
    startup_layout_aux_data(page, page_size, name_len, auxiliary_pairs, 0)
}

/// Reserve immutable entry data between the vectors and argv[0], above SP
/// so early interpreter stack frames cannot overwrite AT_RANDOM's buffer.
pub fn startup_layout_aux_data(
    page: usize,
    page_size: usize,
    name_len: usize,
    auxiliary_pairs: usize,
    data_bytes: usize,
) -> Option<StartupLayout> {
    let words = BLOCK_WORDS.checked_add(auxiliary_pairs.checked_add(1)?.checked_mul(2)?)?;
    startup_block_layout(page, page_size, name_len, words, data_bytes)
}

fn startup_block_layout(
    page: usize,
    page_size: usize,
    name_len: usize,
    words: usize,
    data_bytes: usize,
) -> Option<StartupLayout> {
    if page % STACK_ALIGNMENT != 0 || page_size % STACK_ALIGNMENT != 0 {
        return None;
    }
    // The name and the byte that terminates it.
    let name_bytes = name_len.checked_add(1)?;
    let block_bytes = words.checked_mul(8)?;
    let page_end = page.checked_add(page_size)?;
    let name = page_end.checked_sub(name_bytes)?;
    if name < page {
        return None;
    }
    let data = name.checked_sub(data_bytes)?;
    let block = (data.checked_sub(block_bytes)?) & !(STACK_ALIGNMENT - 1);
    if block < page {
        return None;
    }
    if block.checked_add(block_bytes)? > data {
        return None;
    }
    Some(StartupLayout {
        name,
        name_len,
        block,
    })
}

/// The first page that holds the address.
pub fn page_floor(address: u64) -> u64 {
    address & !(PAGE_SIZE - 1)
}

/// The page behind the address.
///
/// An address that already starts a page is the end of the page that holds
/// it, so the result is the address itself. The result is `None` when the
/// computation would overflow.
pub fn page_ceil(address: u64) -> Option<u64> {
    let floor = page_floor(address);
    if address == floor {
        Some(floor)
    } else {
        floor.checked_add(PAGE_SIZE)
    }
}

/// The pages a loadable segment occupies, as an exclusive range of page
/// addresses.
///
/// A segment without memory bytes occupies no page at all.
pub fn segment_page_range(segment: &Segment) -> Option<(u64, u64)> {
    let end = segment.vaddr.checked_add(segment.memsz)?;
    let first = page_floor(segment.vaddr);
    if segment.memsz == 0 {
        return Some((first, first));
    }
    Some((first, page_ceil(end)?))
}

/// The number of pages a loadable segment occupies.
pub fn segment_page_count(segment: &Segment) -> Option<usize> {
    let (first, last) = segment_page_range(segment)?;
    Some(((last - first) / PAGE_SIZE) as usize)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elf::{PF_R, PF_X, PT_LOAD};

    const PAGE: usize = 4096;

    #[test]
    fn auxiliary_layout_includes_terminator_and_aligns_across_a_large_stack() {
        let area = 16 * PAGE;
        let layout = startup_layout_aux(0x3fff0000, area, 40, 14).unwrap();
        assert_eq!(layout.terminator(), 0x3fffffff);
        assert_eq!(layout.block % 16, 0);
        assert!(layout.block + (4 + 2 * (14 + 1)) * 8 <= layout.name);
        assert!(startup_layout_aux(0x3fff0000, area, area, 14).is_none());
        assert!(startup_layout_aux(0x3fff0000, area, 4, usize::MAX).is_none());
        let with_data = startup_layout_aux_data(0x3fff0000, area, 40, 15, 16).unwrap();
        assert!(with_data.block + (4 + 2 * (15 + 1)) * 8 <= with_data.name - 16);
        assert_eq!(with_data.block % 16, 0);
    }

    fn segment(vaddr: u64, filesz: u64, memsz: u64) -> Segment {
        Segment {
            kind: PT_LOAD,
            flags: PF_R | PF_X,
            offset: vaddr,
            vaddr,
            filesz,
            memsz,
            align: PAGE_SIZE,
        }
    }

    #[test]
    fn a_page_ends_where_the_next_one_starts() {
        assert_eq!(page_floor(0x1000), 0x1000);
        assert_eq!(page_floor(0x1fff), 0x1000);
        assert_eq!(page_ceil(0x1000), Some(0x1000));
        assert_eq!(page_ceil(0x1001), Some(0x2000));
        assert_eq!(page_ceil(0x2000), Some(0x2000));
    }

    #[test]
    fn a_segment_on_a_page_boundary_occupies_one_page() {
        let range = segment_page_range(&segment(0x1000, 0x100, 0x1000)).expect("range");
        assert_eq!(range, (0x1000, 0x2000));
        assert_eq!(segment_page_count(&segment(0x1000, 0x100, 0x1000)), Some(1));
    }

    #[test]
    fn a_segment_that_ends_inside_a_page_occupies_two_pages() {
        // The segment reaches one byte into the second page.
        let range = segment_page_range(&segment(0x1000, 0x100, 0x1001)).expect("range");
        assert_eq!(range, (0x1000, 0x3000));
        assert_eq!(segment_page_count(&segment(0x1000, 0x100, 0x1001)), Some(2));
        // The same holds when the segment does not start on a page boundary.
        let range = segment_page_range(&segment(0x1001, 0x100, 0x1001)).expect("range");
        assert_eq!(range, (0x1000, 0x3000));
        assert_eq!(segment_page_count(&segment(0x1001, 0x100, 0x1001)), Some(2));
    }

    #[test]
    fn a_segment_without_memory_occupies_no_page() {
        let range = segment_page_range(&segment(0x1000, 0, 0)).expect("range");
        assert_eq!(range, (0x1000, 0x1000));
        assert_eq!(segment_page_count(&segment(0x1000, 0, 0)), Some(0));
    }

    #[test]
    fn the_startup_block_of_a_short_name_stays_inside_the_page() {
        let layout = startup_layout(0x3fff_f000, PAGE, 4).expect("layout");
        assert_eq!(layout.name, 0x3fff_fffb);
        assert_eq!(layout.terminator(), 0x3fff_ffff);
        assert_eq!(layout.block % STACK_ALIGNMENT, 0);
        assert!(layout.block >= 0x3fff_f000);
        assert!(layout.block + BLOCK_WORDS * 8 <= layout.name);
    }

    #[test]
    fn the_startup_block_of_an_empty_name_stays_inside_the_page() {
        let layout = startup_layout(0x3fff_f000, PAGE, 0).expect("layout");
        assert_eq!(layout.name, 0x3fff_ffff);
        assert_eq!(layout.terminator(), 0x3fff_ffff);
        assert_eq!(layout.block % STACK_ALIGNMENT, 0);
        assert!(layout.block >= 0x3fff_f000);
    }

    #[test]
    fn the_startup_block_of_a_long_name_stays_inside_the_page() {
        let name_len = 40;
        let layout = startup_layout(0x3fff_f000, PAGE, name_len).expect("layout");
        assert_eq!(layout.terminator(), 0x3fff_ffff);
        assert!(layout.name >= 0x3fff_f000);
        assert_eq!(layout.block % STACK_ALIGNMENT, 0);
        assert!(layout.block >= 0x3fff_f000);
        assert!(layout.block + BLOCK_WORDS * 8 <= layout.name);
    }

    #[test]
    fn the_longest_possible_name_is_accepted_and_a_longer_one_is_not() {
        // The name needs its own bytes plus the terminator, and the argument
        // block needs four words below it.
        let longest = PAGE - 33;
        let layout = startup_layout(0x3fff_f000, PAGE, longest).expect("layout");
        assert!(layout.block >= 0x3fff_f000);
        assert_eq!(layout.terminator(), 0x3fff_ffff);
        assert!(startup_layout(0x3fff_f000, PAGE, longest + 1).is_none());
    }

    #[test]
    fn a_name_that_does_not_fit_is_rejected() {
        assert!(startup_layout(0x3fff_f000, PAGE, PAGE).is_none());
        assert!(startup_layout(0x3fff_f000, PAGE, PAGE - 1).is_none());
    }
}
