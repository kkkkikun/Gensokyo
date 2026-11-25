//! Validation of ELF64 images under explicit static/main/interpreter roles.
//!
//! The validator reads the image bytes and nothing else. It never touches a
//! physical address, never maps a page and never executes the program, so it
//! can decide whether an image may be loaded before any user mapping exists.
//!
//! A rejected image yields no partial result: the caller only receives a
//! [`Program`] when every check passed, so a loader can never act on a
//! half-validated image.
//!
//! `parse` preserves the legacy static-only contract. `parse_image` accepts
//! biased PIE and an actual interpreter chain; it never performs userspace
//! relocation itself. Dynamic main images without an interpreter remain
//! rejected until a separate static-PIE relocation contract is implemented.

use alloc::vec::Vec;

use crate::mm::user::{EXTRA_USER_WINDOW, USER_VA_END, USER_VA_START};

/// Magic bytes at the start of every ELF file.
pub const ELF_MAGIC: [u8; 4] = [0x7f, b'E', b'L', b'F'];
/// Object class of a 64-bit file.
pub const ELFCLASS64: u8 = 2;
/// Data encoding of a little endian file.
pub const ELFDATA2LSB: u8 = 1;
/// The only object version this validator accepts.
pub const EV_CURRENT: u8 = 1;
/// Object type of an executable.
pub const ET_EXEC: u16 = 2;
/// Object type of a shared/PIE object.
pub const ET_DYN: u16 = 3;
/// Machine type of RISC-V.
pub const EM_RISCV: u16 = 243;
/// Machine type of LoongArch.
pub const EM_LOONGARCH: u16 = 258;
/// Native machine type enforced by default kernel [`Limits`].
#[cfg(target_arch = "loongarch64")]
pub const TARGET_MACHINE: u16 = EM_LOONGARCH;
/// Native machine type enforced by default kernel [`Limits`].
#[cfg(not(target_arch = "loongarch64"))]
pub const TARGET_MACHINE: u16 = EM_RISCV;

/// A loadable segment.
pub const PT_LOAD: u32 = 1;
/// The dynamic linking information segment.
pub const PT_DYNAMIC: u32 = 2;
/// The program interpreter segment.
pub const PT_INTERP: u32 = 3;
pub const PT_PHDR: u32 = 6;

/// The segment is executable.
pub const PF_X: u32 = 0x1;
/// The segment is writable.
pub const PF_W: u32 = 0x2;
/// The segment is readable.
pub const PF_R: u32 = 0x4;

/// Size of the ELF64 file header.
pub const ELF64_HEADER_SIZE: usize = 64;
/// Size of one ELF64 program header.
pub const ELF64_PROGRAM_HEADER_SIZE: usize = 56;
/// Largest number of program headers this validator accepts.
pub const MAX_PROGRAM_HEADERS: usize = 32;
/// The page size of the mapping policy.
pub const PAGE_SIZE: u64 = 4096;
pub const USER_STACK_BYTES: u64 = 16 * PAGE_SIZE;

/// Why an image was rejected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ElfError {
    NoMemory,
    /// The source could not supply an exact read within its reported length.
    ReadFailed,
    BadInterpreter,
    ProgramHeadersNotMapped,
    /// The file is shorter than an ELF64 file header.
    TruncatedHeader,
    /// The file does not start with the ELF magic.
    BadMagic,
    /// The file is not a 64-bit little endian object of the current version.
    UnsupportedFormat,
    /// The object type is not an executable.
    NotExecutable,
    /// The machine type is not RISC-V.
    WrongArchitecture,
    /// The header sizes do not match the ELF64 layout.
    BadHeaderSize,
    /// The program header count is zero or beyond the accepted bound.
    BadProgramHeaderCount,
    /// The program header table does not fit into the file.
    ProgramHeadersOutOfFile,
    /// The image needs a program interpreter or dynamic linking.
    DynamicLinkingUnsupported,
    /// A segment declares more file bytes than memory bytes.
    FileSizeExceedsMemorySize,
    /// A segment reaches outside the file.
    SegmentOutOfFile,
    /// A segment leaves the user address window.
    SegmentOutsideUserWindow,
    /// A segment uses the memory reserved for the user stack.
    StackRegionConflict,
    /// An address computation overflowed.
    ArithmeticOverflow,
    /// The segment alignment is not a power of two or disagrees with the file.
    BadSegmentAlignment,
    /// Two loadable segments overlap in memory.
    OverlappingSegments,
    /// Two loadable segments share a page but disagree about its permissions.
    ConflictingPagePermissions,
    /// Two loadable segments put file content into the same page.
    ConflictingPageContent,
    /// The entry point is not inside an executable loadable segment.
    EntryNotExecutable,
    /// A loadable segment is both writable and executable.
    WritableExecutableSegment,
}

/// One program header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Segment {
    /// The segment type, for example [`PT_LOAD`].
    pub kind: u32,
    /// The segment permissions, a combination of [`PF_R`], [`PF_W`] and [`PF_X`].
    pub flags: u32,
    /// Offset of the segment content inside the file.
    pub offset: u64,
    /// Virtual address of the segment.
    pub vaddr: u64,
    /// Number of bytes the segment occupies in the file.
    pub filesz: u64,
    /// Number of bytes the segment occupies in memory.
    pub memsz: u64,
    /// Alignment requirement of the segment.
    pub align: u64,
}

impl Segment {
    /// The segment is executable.
    pub fn executable(&self) -> bool {
        self.flags & PF_X != 0
    }

    /// The segment is writable.
    pub fn writable(&self) -> bool {
        self.flags & PF_W != 0
    }

    /// The segment is readable.
    pub fn readable(&self) -> bool {
        self.flags & PF_R != 0
    }

    /// The half open memory range of the segment.
    pub fn memory_range(&self) -> (u64, u64) {
        (self.vaddr, self.vaddr + self.memsz)
    }
}

/// A validated image.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Program {
    /// The entry point of the program.
    pub entry: u64,
    /// Every program header of the image, in file order.
    pub segments: Vec<Segment>,
    pub object_type: u16,
    pub load_bias: u64,
    pub interpreter: Option<Vec<u8>>,
    pub phdr: Option<u64>,
    pub phnum: u16,
    pub phent: u16,
}

impl Program {
    /// The loadable segments of the image.
    pub fn loads(&self) -> impl Iterator<Item = &Segment> {
        self.segments
            .iter()
            .filter(|segment| segment.kind == PT_LOAD)
    }
}

/// The address policy an image must satisfy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Lowest user virtual address the image may use.
    pub window_start: u64,
    /// Highest user virtual address the image may use.
    pub window_end: u64,
    /// Optional disjoint window for fixed-address LoongArch binaries.
    pub extra_window: Option<(u64, u64)>,
    /// The memory reserved for the initial user stack; the image must not use it.
    pub reserved_stack: (u64, u64),
    /// Whether a loadable segment may be writable and executable at the same
    /// time.
    ///
    /// Write plus execute is a project policy, not a rule of the file format:
    /// Linux style user programs may ask for such a segment. The default
    /// policy of this kernel rejects it; an explicit user program loading
    /// policy allows it.
    pub allow_writable_executable: bool,
    /// Accepted ELF `e_machine` value (`EM_RISCV` or `EM_LOONGARCH`).
    pub machine: u16,
}

impl Limits {
    /// The strict policy of the current kernel: the user address window, the
    /// top page that the kernel reserves for the initial user stack, and no
    /// writable and executable segment.
    pub const fn kernel() -> Self {
        Limits {
            window_start: USER_VA_START as u64,
            window_end: USER_VA_END as u64,
            extra_window: match EXTRA_USER_WINDOW {
                Some((start, end)) => Some((start as u64, end as u64)),
                None => None,
            },
            reserved_stack: (USER_VA_END as u64 - USER_STACK_BYTES, USER_VA_END as u64),
            allow_writable_executable: false,
            machine: TARGET_MACHINE,
        }
    }

    /// The explicit policy for loading a user program into the user window.
    ///
    /// It is the strict policy with one difference: a loadable segment may be
    /// writable and executable, because the user programs of the competition
    /// ask for it. The caller's image role controls dynamic-format admission.
    pub const fn kernel_user_elf() -> Self {
        Limits {
            allow_writable_executable: true,
            ..Self::kernel()
        }
    }
}

/// Read a little endian `u16` at `offset`.
fn u16_at(bytes: &[u8], offset: usize) -> Option<u16> {
    let end = offset.checked_add(2)?;
    let slice = bytes.get(offset..end)?;
    Some(u16::from_le_bytes([slice[0], slice[1]]))
}

/// Read a little endian `u32` at `offset`.
fn u32_at(bytes: &[u8], offset: usize) -> Option<u32> {
    let end = offset.checked_add(4)?;
    let slice = bytes.get(offset..end)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

/// Read a little endian `u64` at `offset`.
fn u64_at(bytes: &[u8], offset: usize) -> Option<u64> {
    let end = offset.checked_add(8)?;
    let slice = bytes.get(offset..end)?;
    let mut value = [0u8; 8];
    value.copy_from_slice(slice);
    Some(u64::from_le_bytes(value))
}

/// Parse and validate a static RISC-V ELF64 image.
///
/// The image is checked against `limits`. Every segment is validated before
/// the function returns, so the caller never observes a partially accepted
/// image.
pub fn parse(bytes: &[u8], limits: &Limits) -> Result<Program, ElfError> {
    parse_image(bytes, limits, ImageRole::Static)
}

/// A loader role, not a request to rewrite an ELF. PIE biases are supplied
/// by the address-space planner; EXEC keeps its original fixed addresses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageRole {
    Static,
    Main { pie_bias: u64 },
    Interpreter { pie_bias: u64 },
}

pub fn parse_image(bytes: &[u8], limits: &Limits, role: ImageRole) -> Result<Program, ElfError> {
    parse_image_from(bytes.len() as u64, limits, role, |offset, out| {
        let offset = usize::try_from(offset).map_err(|_| ElfError::ReadFailed)?;
        let source = bytes
            .get(offset..offset.checked_add(out.len()).ok_or(ElfError::ReadFailed)?)
            .ok_or(ElfError::ReadFailed)?;
        out.copy_from_slice(source);
        Ok(())
    })
}

/// Validate metadata against the actual file length without reading payloads.
///
/// The caller must keep the same file and bytes available through mapping.
/// The reader fills the entire destination or reports an error. It is called
/// only for the ELF header, the bounded program-header table and, for a main
/// image, its optional interpreter pathname.
pub fn parse_image_from(
    file_len: u64,
    limits: &Limits,
    role: ImageRole,
    mut read_exact: impl FnMut(u64, &mut [u8]) -> Result<(), ElfError>,
) -> Result<Program, ElfError> {
    if file_len < ELF64_HEADER_SIZE as u64 {
        return Err(ElfError::TruncatedHeader);
    }
    let mut header = [0; ELF64_HEADER_SIZE];
    read_exact(0, &mut header)?;
    let bytes = &header;
    if bytes[..4] != ELF_MAGIC {
        return Err(ElfError::BadMagic);
    }
    if bytes[4] != ELFCLASS64 || bytes[5] != ELFDATA2LSB || bytes[6] != EV_CURRENT {
        return Err(ElfError::UnsupportedFormat);
    }
    let object_type = u16_at(bytes, 16).ok_or(ElfError::TruncatedHeader)?;
    let machine = u16_at(bytes, 18).ok_or(ElfError::TruncatedHeader)?;
    if object_type != ET_EXEC && (object_type != ET_DYN || role == ImageRole::Static) {
        return Err(ElfError::NotExecutable);
    }
    if machine != limits.machine {
        return Err(ElfError::WrongArchitecture);
    }
    let load_bias = if object_type == ET_DYN {
        match role {
            ImageRole::Main { pie_bias } | ImageRole::Interpreter { pie_bias } => pie_bias,
            ImageRole::Static => 0,
        }
    } else {
        0
    };
    let entry = u64_at(bytes, 24)
        .ok_or(ElfError::TruncatedHeader)?
        .checked_add(load_bias)
        .ok_or(ElfError::ArithmeticOverflow)?;
    let program_offset = u64_at(bytes, 32).ok_or(ElfError::TruncatedHeader)?;
    let header_size = u16_at(bytes, 52).ok_or(ElfError::TruncatedHeader)?;
    let entry_size = u16_at(bytes, 54).ok_or(ElfError::TruncatedHeader)?;
    let count = u16_at(bytes, 56).ok_or(ElfError::TruncatedHeader)?;
    if header_size != ELF64_HEADER_SIZE as u16 {
        return Err(ElfError::BadHeaderSize);
    }
    if entry_size != ELF64_PROGRAM_HEADER_SIZE as u16 {
        return Err(ElfError::BadHeaderSize);
    }
    if count == 0 || count as usize > MAX_PROGRAM_HEADERS {
        return Err(ElfError::BadProgramHeaderCount);
    }
    let table_bytes = usize::from(count) * ELF64_PROGRAM_HEADER_SIZE;
    let table_end = program_offset
        .checked_add(table_bytes as u64)
        .ok_or(ElfError::ArithmeticOverflow)?;
    if table_end > file_len {
        return Err(ElfError::ProgramHeadersOutOfFile);
    }
    let mut table = [0; MAX_PROGRAM_HEADERS * ELF64_PROGRAM_HEADER_SIZE];
    let bytes = &mut table[..table_bytes];
    read_exact(program_offset, bytes)?;

    let mut segments = Vec::new();
    segments
        .try_reserve_exact(count as usize)
        .map_err(|_| ElfError::NoMemory)?;
    let mut interpreter = None;
    let mut dynamic = false;
    for index in 0..count as usize {
        let base = index * ELF64_PROGRAM_HEADER_SIZE;
        let segment = Segment {
            kind: u32_at(bytes, base).ok_or(ElfError::TruncatedHeader)?,
            flags: u32_at(bytes, base + 4).ok_or(ElfError::TruncatedHeader)?,
            offset: u64_at(bytes, base + 8).ok_or(ElfError::TruncatedHeader)?,
            vaddr: u64_at(bytes, base + 16)
                .ok_or(ElfError::TruncatedHeader)?
                .checked_add(load_bias)
                .ok_or(ElfError::ArithmeticOverflow)?,
            filesz: u64_at(bytes, base + 32).ok_or(ElfError::TruncatedHeader)?,
            memsz: u64_at(bytes, base + 40).ok_or(ElfError::TruncatedHeader)?,
            align: u64_at(bytes, base + 48).ok_or(ElfError::TruncatedHeader)?,
        };
        match segment.kind {
            PT_INTERP => {
                if role == ImageRole::Static {
                    return Err(ElfError::DynamicLinkingUnsupported);
                }
                if matches!(role, ImageRole::Interpreter { .. }) || interpreter.is_some() {
                    return Err(ElfError::BadInterpreter);
                }
                let end = segment
                    .offset
                    .checked_add(segment.filesz)
                    .ok_or(ElfError::ArithmeticOverflow)?;
                if !(2..=4096).contains(&segment.filesz)
                    || end > file_len
                    || segment.filesz > segment.memsz
                {
                    return Err(ElfError::BadInterpreter);
                }
                let mut path = Vec::new();
                path.try_reserve_exact(segment.filesz as usize)
                    .map_err(|_| ElfError::NoMemory)?;
                path.resize(segment.filesz as usize, 0);
                read_exact(segment.offset, &mut path)?;
                if path[0] != b'/' || path.pop() != Some(0) || path.contains(&0) {
                    return Err(ElfError::BadInterpreter);
                }
                interpreter = Some(path);
            }
            PT_DYNAMIC => {
                if role == ImageRole::Static {
                    return Err(ElfError::DynamicLinkingUnsupported);
                }
                dynamic = true;
            }
            PT_LOAD => check_load(segment, file_len, limits)?,
            _ => {}
        }
        segments.push(segment);
    }

    check_overlaps(&segments)?;
    check_entry(entry, &segments)?;

    // An interpreter performs relocation. No-interpreter dynamic images need
    // a separate static-PIE relocation contract; do not silently jump past it.
    if dynamic && interpreter.is_none() && matches!(role, ImageRole::Main { .. }) {
        return Err(ElfError::DynamicLinkingUnsupported);
    }
    let mut phdr = None;
    let mut phdr_readable = false;
    for segment in segments.iter().filter(|s| s.kind == PT_LOAD) {
        let file_end = segment
            .offset
            .checked_add(segment.filesz)
            .ok_or(ElfError::ArithmeticOverflow)?;
        if program_offset >= segment.offset && table_end <= file_end {
            let address = segment
                .vaddr
                .checked_add(program_offset - segment.offset)
                .ok_or(ElfError::ArithmeticOverflow)?;
            if phdr.replace(address).is_some() {
                return Err(ElfError::ProgramHeadersNotMapped);
            }
            phdr_readable = segment.readable();
        }
    }
    for declared in segments.iter().filter(|s| s.kind == PT_PHDR) {
        if Some(declared.vaddr) != phdr
            || declared.filesz != table_bytes as u64
            || declared.memsz < declared.filesz
        {
            return Err(ElfError::ProgramHeadersNotMapped);
        }
    }
    if interpreter.is_some() && (phdr.is_none() || !phdr_readable) {
        return Err(ElfError::ProgramHeadersNotMapped);
    }
    Ok(Program {
        entry,
        segments,
        object_type,
        load_bias,
        interpreter,
        phdr,
        phnum: count,
        phent: entry_size,
    })
}

/// Check one loadable segment against the file and the address policy.
fn check_load(segment: Segment, file_len: u64, limits: &Limits) -> Result<(), ElfError> {
    if segment.filesz > segment.memsz {
        return Err(ElfError::FileSizeExceedsMemorySize);
    }
    let file_end = segment
        .offset
        .checked_add(segment.filesz)
        .ok_or(ElfError::ArithmeticOverflow)?;
    if file_end > file_len {
        return Err(ElfError::SegmentOutOfFile);
    }
    let memory_end = segment
        .vaddr
        .checked_add(segment.memsz)
        .ok_or(ElfError::ArithmeticOverflow)?;
    let fits = |start, end| segment.vaddr >= start && memory_end <= end;
    if !fits(limits.window_start, limits.window_end)
        && !limits
            .extra_window
            .is_some_and(|(start, end)| fits(start, end))
    {
        return Err(ElfError::SegmentOutsideUserWindow);
    }
    let (stack_low, stack_high) = limits.reserved_stack;
    if segment.vaddr < stack_high && memory_end > stack_low {
        return Err(ElfError::StackRegionConflict);
    }
    if segment.executable() && segment.writable() && !limits.allow_writable_executable {
        return Err(ElfError::WritableExecutableSegment);
    }
    if segment.align > 1 {
        if !segment.align.is_power_of_two() {
            return Err(ElfError::BadSegmentAlignment);
        }
        if segment.vaddr % segment.align != segment.offset % segment.align {
            return Err(ElfError::BadSegmentAlignment);
        }
    }
    // The loader copies whole pages, so the file page and the memory page of a
    // segment must agree.
    if segment.vaddr % PAGE_SIZE != segment.offset % PAGE_SIZE {
        return Err(ElfError::BadSegmentAlignment);
    }
    Ok(())
}

/// Check that no two loadable segments conflict.
///
/// Overlapping memory ranges are always rejected. Two segments may share a
/// page only when they agree about the permissions of that page and at most
/// one of them brings file content into it, so the order in which the loader
/// copies the file can never change the result.
fn check_overlaps(segments: &[Segment]) -> Result<(), ElfError> {
    for (index, first) in segments
        .iter()
        .enumerate()
        .filter(|(_, s)| s.kind == PT_LOAD && s.memsz != 0)
    {
        for second in segments
            .iter()
            .skip(index + 1)
            .filter(|s| s.kind == PT_LOAD && s.memsz != 0)
        {
            let (first_low, first_high) = first.memory_range();
            let (second_low, second_high) = second.memory_range();
            if first_low < second_high && second_low < first_high {
                return Err(ElfError::OverlappingSegments);
            }
            let first_pages = page_range(first_low, first_high);
            let second_pages = page_range(second_low, second_high);
            let shared_low = first_pages.0.max(second_pages.0);
            let shared_high = first_pages.1.min(second_pages.1);
            if shared_low >= shared_high {
                continue;
            }
            if first.flags != second.flags {
                return Err(ElfError::ConflictingPagePermissions);
            }
            if file_covers_page(first, shared_low) && file_covers_page(second, shared_low) {
                return Err(ElfError::ConflictingPageContent);
            }
        }
    }
    Ok(())
}

/// The half open range of page numbers that covers a memory range.
fn page_range(low: u64, high: u64) -> (u64, u64) {
    let first = low / PAGE_SIZE;
    let last = if high == 0 {
        0
    } else {
        (high - 1) / PAGE_SIZE + 1
    };
    (first, last)
}

/// Whether the file content of the segment reaches into the given page.
fn file_covers_page(segment: &Segment, page: u64) -> bool {
    if segment.filesz == 0 {
        return false;
    }
    let first = segment.vaddr / PAGE_SIZE;
    let last = (segment.vaddr + segment.filesz - 1) / PAGE_SIZE + 1;
    page >= first && page < last
}

/// Check that the entry point lies in the file part of an executable segment.
fn check_entry(entry: u64, segments: &[Segment]) -> Result<(), ElfError> {
    for segment in segments {
        if segment.kind != PT_LOAD || !segment.executable() {
            continue;
        }
        let (low, high) = segment.memory_range();
        if entry >= low && entry < high {
            // The instructions at the entry point must exist in the file.
            if entry < low + segment.filesz {
                return Ok(());
            }
            return Err(ElfError::EntryNotExecutable);
        }
    }
    Err(ElfError::EntryNotExecutable)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;
    use alloc::vec::Vec;

    fn pie_with_interpreter() -> Vec<u8> {
        let path = b"/system/loader\0";
        let segments = [
            TestSegment::load(0, 0x2000, 0x2000, PF_R | PF_X),
            TestSegment {
                kind: PT_INTERP,
                flags: PF_R,
                offset: 0x200,
                vaddr: 0x200,
                filesz: path.len() as u64,
                memsz: path.len() as u64,
                align: 1,
            },
        ];
        let mut bytes = build(0x1000, &segments, &[]);
        bytes[16..18].copy_from_slice(&ET_DYN.to_le_bytes());
        bytes[0x200..0x200 + path.len()].copy_from_slice(path);
        bytes
    }

    #[test]
    fn pie_role_biases_entry_segments_and_mapped_phdr_without_editing_image() {
        let bytes = pie_with_interpreter();
        assert_eq!(
            parse(&bytes, &Limits::kernel_user_elf()),
            Err(ElfError::NotExecutable)
        );
        let p = parse_image(
            &bytes,
            &Limits::kernel_user_elf(),
            ImageRole::Main {
                pie_bias: 0x1000000,
            },
        )
        .unwrap();
        assert_eq!(
            (p.entry, p.load_bias, p.loads().next().unwrap().vaddr),
            (0x1001000, 0x1000000, 0x1000000)
        );
        assert_eq!((p.phdr, p.phnum, p.phent), (Some(0x1000040), 2, 56));
        assert_eq!(p.interpreter, Some(b"/system/loader".to_vec()));
        assert_eq!(u64_at(&bytes, 24), Some(0x1000));
        assert_eq!(
            parse_image(
                &bytes,
                &Limits::kernel_user_elf(),
                ImageRole::Main { pie_bias: 0 }
            ),
            Err(ElfError::SegmentOutsideUserWindow)
        );
        assert_eq!(
            parse_image(
                &bytes,
                &Limits::kernel_user_elf(),
                ImageRole::Main { pie_bias: u64::MAX }
            ),
            Err(ElfError::ArithmeticOverflow)
        );
    }

    #[test]
    fn interpreters_are_bounded_unique_paths_and_cannot_chain() {
        let mut bytes = pie_with_interpreter();
        bytes[ELF64_HEADER_SIZE + 4..ELF64_HEADER_SIZE + 8].copy_from_slice(&PF_X.to_le_bytes());
        assert_eq!(
            parse_image(
                &bytes,
                &Limits::kernel_user_elf(),
                ImageRole::Main {
                    pie_bias: 0x1000000
                }
            ),
            Err(ElfError::ProgramHeadersNotMapped)
        );
        let mut bytes = pie_with_interpreter();
        assert_eq!(
            parse_image(
                &bytes,
                &Limits::kernel_user_elf(),
                ImageRole::Interpreter {
                    pie_bias: 0x20000000
                }
            ),
            Err(ElfError::BadInterpreter)
        );
        bytes[0x201] = 0;
        assert_eq!(
            parse_image(
                &bytes,
                &Limits::kernel_user_elf(),
                ImageRole::Main {
                    pie_bias: 0x1000000
                }
            ),
            Err(ElfError::BadInterpreter)
        );
        let mut bytes = pie_with_interpreter();
        bytes[0x200] = b'x';
        assert_eq!(
            parse_image(
                &bytes,
                &Limits::kernel_user_elf(),
                ImageRole::Main {
                    pie_bias: 0x1000000
                }
            ),
            Err(ElfError::BadInterpreter)
        );
    }

    #[test]
    fn dynamic_relocation_belongs_to_the_loaded_interpreter() {
        let mut bytes = build(
            0x1000,
            &[
                TestSegment::load(0, 0x2000, 0x2000, PF_R | PF_X),
                TestSegment {
                    kind: PT_DYNAMIC,
                    flags: PF_R,
                    offset: 0x200,
                    vaddr: 0x200,
                    filesz: 16,
                    memsz: 16,
                    align: 8,
                },
            ],
            &[],
        );
        bytes[16..18].copy_from_slice(&ET_DYN.to_le_bytes());
        assert_eq!(
            parse_image(
                &bytes,
                &Limits::kernel_user_elf(),
                ImageRole::Main {
                    pie_bias: 0x1000000
                }
            ),
            Err(ElfError::DynamicLinkingUnsupported)
        );
        assert!(parse_image(
            &bytes,
            &Limits::kernel_user_elf(),
            ImageRole::Interpreter {
                pie_bias: 0x20000000
            }
        )
        .is_ok());
    }

    #[test]
    fn interpreter_metadata_uses_bounded_reads_even_with_a_distant_table() {
        let mut bytes = build(
            0x1000,
            &[TestSegment::load(0, 0x2000, 0x2000, PF_R | PF_X)],
            &[],
        );
        bytes[16..18].copy_from_slice(&ET_DYN.to_le_bytes());
        let table_offset = 2 * 1024 * 1024u64;
        bytes[32..40].copy_from_slice(&table_offset.to_le_bytes());
        let mut reads = Vec::new();
        let program = parse_image_from(
            table_offset + ELF64_PROGRAM_HEADER_SIZE as u64,
            &Limits::kernel_user_elf(),
            ImageRole::Interpreter {
                pie_bias: 0x2000_0000,
            },
            |offset, out| {
                reads.push((offset, out.len()));
                match offset {
                    0 => out.copy_from_slice(&bytes[..ELF64_HEADER_SIZE]),
                    n if n == table_offset => out.copy_from_slice(
                        &bytes[ELF64_HEADER_SIZE..ELF64_HEADER_SIZE + ELF64_PROGRAM_HEADER_SIZE],
                    ),
                    _ => panic!("unexpected interpreter read"),
                }
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(
            reads,
            [
                (0, ELF64_HEADER_SIZE),
                (table_offset, ELF64_PROGRAM_HEADER_SIZE)
            ]
        );
        assert_eq!(program.entry, 0x2000_1000);
        assert_eq!(program.loads().next().unwrap().filesz, 0x2000);
    }

    #[test]
    fn interpreter_checks_file_bounds_and_propagates_read_failure() {
        let mut bytes = build(
            0x1000,
            &[TestSegment::load(0, 0x2000, 0x2000, PF_R | PF_X)],
            &[],
        );
        bytes[16..18].copy_from_slice(&ET_DYN.to_le_bytes());
        let role = ImageRole::Interpreter {
            pie_bias: 0x2000_0000,
        };
        let limits = Limits::kernel_user_elf();
        let metadata_len = ELF64_HEADER_SIZE + ELF64_PROGRAM_HEADER_SIZE;
        assert_eq!(
            parse_image(&bytes[..metadata_len], &limits, role),
            Err(ElfError::SegmentOutOfFile)
        );
        assert_eq!(
            parse_image_from(bytes.len() as u64, &limits, role, |offset, out| {
                if offset != 0 {
                    return Err(ElfError::ReadFailed);
                }
                out.copy_from_slice(&bytes[..ELF64_HEADER_SIZE]);
                Ok(())
            }),
            Err(ElfError::ReadFailed)
        );
        bytes[32..40].copy_from_slice(&u64::MAX.to_le_bytes());
        assert_eq!(
            parse_image_from(u64::MAX, &limits, role, |offset, out| {
                assert_eq!(offset, 0);
                out.copy_from_slice(&bytes[..ELF64_HEADER_SIZE]);
                Ok(())
            }),
            Err(ElfError::ArithmeticOverflow)
        );
    }

    /// A segment description used by the test builder.
    struct TestSegment {
        kind: u32,
        flags: u32,
        offset: u64,
        vaddr: u64,
        filesz: u64,
        memsz: u64,
        align: u64,
    }

    impl TestSegment {
        /// A loadable segment whose file offset matches its virtual address.
        fn load(vaddr: u64, filesz: u64, memsz: u64, flags: u32) -> Self {
            TestSegment {
                kind: PT_LOAD,
                flags,
                offset: vaddr,
                vaddr,
                filesz,
                memsz,
                align: PAGE_SIZE,
            }
        }
    }

    /// Build an image around the given segments.
    ///
    /// The file is as large as the segments require, so the file range checks
    /// of the validator see a consistent image.
    fn build(entry: u64, segments: &[TestSegment], payload: &[u8]) -> Vec<u8> {
        let table_start = ELF64_HEADER_SIZE;
        let table_end = table_start + segments.len() * ELF64_PROGRAM_HEADER_SIZE;
        let mut size = table_end;
        for segment in segments {
            let end = (segment.offset + segment.filesz) as usize;
            if end > size {
                size = end;
            }
        }
        let mut bytes = vec![0u8; size];
        bytes[..4].copy_from_slice(&ELF_MAGIC);
        bytes[4] = ELFCLASS64;
        bytes[5] = ELFDATA2LSB;
        bytes[6] = EV_CURRENT;
        bytes[16..18].copy_from_slice(&ET_EXEC.to_le_bytes());
        bytes[18..20].copy_from_slice(&EM_RISCV.to_le_bytes());
        bytes[20..24].copy_from_slice(&1u32.to_le_bytes());
        bytes[24..32].copy_from_slice(&entry.to_le_bytes());
        bytes[32..40].copy_from_slice(&(table_start as u64).to_le_bytes());
        bytes[52..54].copy_from_slice(&(ELF64_HEADER_SIZE as u16).to_le_bytes());
        bytes[54..56].copy_from_slice(&(ELF64_PROGRAM_HEADER_SIZE as u16).to_le_bytes());
        bytes[56..58].copy_from_slice(&(segments.len() as u16).to_le_bytes());
        for (index, segment) in segments.iter().enumerate() {
            let base = table_start + index * ELF64_PROGRAM_HEADER_SIZE;
            bytes[base..base + 4].copy_from_slice(&segment.kind.to_le_bytes());
            bytes[base + 4..base + 8].copy_from_slice(&segment.flags.to_le_bytes());
            bytes[base + 8..base + 16].copy_from_slice(&segment.offset.to_le_bytes());
            bytes[base + 16..base + 24].copy_from_slice(&segment.vaddr.to_le_bytes());
            bytes[base + 24..base + 32].copy_from_slice(&segment.vaddr.to_le_bytes());
            bytes[base + 32..base + 40].copy_from_slice(&segment.filesz.to_le_bytes());
            bytes[base + 40..base + 48].copy_from_slice(&segment.memsz.to_le_bytes());
            bytes[base + 48..base + 56].copy_from_slice(&segment.align.to_le_bytes());
        }
        // The payload holds the instructions of the first loadable segment.
        if let Some(first) = segments.iter().find(|segment| segment.kind == PT_LOAD) {
            let start = first.offset as usize;
            let end = start + payload.len().min(first.filesz as usize);
            bytes[start..end].copy_from_slice(&payload[..end - start]);
        }
        bytes
    }

    /// A valid image: one read and execute segment at the first user page.
    fn valid_image() -> Vec<u8> {
        build(
            0x1000,
            &[TestSegment::load(0x1000, 0x40, 0x40, PF_R | PF_X)],
            &[0x13; 0x40],
        )
    }

    /// The limits used by the synthetic tests.
    ///
    /// The window is small on purpose, so a test can place a segment outside
    /// of it without building a huge file.
    fn test_limits() -> Limits {
        Limits {
            window_start: 0x1000,
            window_end: 0x10000,
            extra_window: None,
            reserved_stack: (0xf000, 0x10000),
            allow_writable_executable: false,
            machine: EM_RISCV,
        }
    }

    #[test]
    fn accepts_loongarch64_elf_under_loongarch_limits_and_rejects_riscv() {
        let mut la_limits = test_limits();
        la_limits.machine = EM_LOONGARCH;
        let rv_image = valid_image();
        assert_eq!(
            parse(&rv_image, &la_limits),
            Err(ElfError::WrongArchitecture)
        );

        let mut la_image = rv_image;
        la_image[18..20].copy_from_slice(&EM_LOONGARCH.to_le_bytes());
        let parsed = parse(&la_image, &la_limits).expect("valid LoongArch64 static ELF");
        assert_eq!(parsed.entry, 0x1000);
        assert_eq!(
            parse(&la_image, &test_limits()),
            Err(ElfError::WrongArchitecture)
        );
    }

    #[test]
    fn fixed_high_elf_must_fit_one_window() {
        let high = 0x1_2000_0000u64;
        let mut bytes = valid_image();
        bytes[18..20].copy_from_slice(&EM_LOONGARCH.to_le_bytes());
        bytes[24..32].copy_from_slice(&high.to_le_bytes());
        bytes[ELF64_HEADER_SIZE + 16..ELF64_HEADER_SIZE + 24].copy_from_slice(&high.to_le_bytes());
        let mut limits = test_limits();
        limits.machine = EM_LOONGARCH;
        assert_eq!(
            parse(&bytes, &limits),
            Err(ElfError::SegmentOutsideUserWindow)
        );
        limits.extra_window = Some((high, high + 0x1000));
        assert_eq!(parse(&bytes, &limits).unwrap().entry, high);
        bytes[ELF64_HEADER_SIZE + 40..ELF64_HEADER_SIZE + 48]
            .copy_from_slice(&0x1001u64.to_le_bytes());
        assert_eq!(
            parse(&bytes, &limits),
            Err(ElfError::SegmentOutsideUserWindow)
        );
    }

    #[test]
    fn accepts_a_minimal_static_executable() {
        let program = parse(&valid_image(), &test_limits()).expect("valid image");
        assert_eq!(program.entry, 0x1000);
        assert_eq!(program.loads().count(), 1);
        let segment = program.loads().next().expect("load segment");
        assert!(segment.executable());
        assert!(!segment.writable());
        assert_eq!(segment.memory_range(), (0x1000, 0x1040));
    }

    #[test]
    fn accepts_a_writable_executable_segment_only_under_the_explicit_policy() {
        let image = build(
            0x1000,
            &[TestSegment::load(0x1000, 0x40, 0x40, PF_R | PF_W | PF_X)],
            &[0x13; 0x40],
        );
        assert_eq!(
            parse(&image, &test_limits()),
            Err(ElfError::WritableExecutableSegment)
        );
        let mut permissive = test_limits();
        permissive.allow_writable_executable = true;
        let program = parse(&image, &permissive).expect("the explicit policy allows it");
        let segment = program.loads().next().expect("load segment");
        assert!(segment.executable());
        assert!(segment.writable());
    }

    #[test]
    fn rejects_a_truncated_header() {
        let mut image = valid_image();
        image.truncate(ELF64_HEADER_SIZE - 1);
        assert_eq!(
            parse(&image, &test_limits()),
            Err(ElfError::TruncatedHeader)
        );
    }

    #[test]
    fn rejects_a_file_without_elf_magic() {
        let mut image = valid_image();
        image[1] = b'X';
        assert_eq!(parse(&image, &test_limits()), Err(ElfError::BadMagic));
    }

    #[test]
    fn rejects_a_thirty_two_bit_object() {
        let mut image = valid_image();
        image[4] = 1;
        assert_eq!(
            parse(&image, &test_limits()),
            Err(ElfError::UnsupportedFormat)
        );
    }

    #[test]
    fn rejects_a_wrong_architecture() {
        let mut image = valid_image();
        image[18..20].copy_from_slice(&183u16.to_le_bytes());
        assert_eq!(
            parse(&image, &test_limits()),
            Err(ElfError::WrongArchitecture)
        );
    }

    #[test]
    fn rejects_an_object_that_is_not_executable() {
        let mut image = valid_image();
        image[16..18].copy_from_slice(&1u16.to_le_bytes());
        assert_eq!(parse(&image, &test_limits()), Err(ElfError::NotExecutable));
    }

    #[test]
    fn rejects_a_program_header_table_outside_the_file() {
        let mut image = valid_image();
        image[32..40].copy_from_slice(&(1u64 << 40).to_le_bytes());
        assert_eq!(
            parse(&image, &test_limits()),
            Err(ElfError::ProgramHeadersOutOfFile)
        );
    }

    #[test]
    fn rejects_a_program_header_count_beyond_the_bound() {
        let mut image = valid_image();
        image[56..58].copy_from_slice(&(MAX_PROGRAM_HEADERS as u16 + 1).to_le_bytes());
        assert_eq!(
            parse(&image, &test_limits()),
            Err(ElfError::BadProgramHeaderCount)
        );
    }

    #[test]
    fn rejects_an_interpreter_segment() {
        let image = build(
            0x1000,
            &[
                TestSegment::load(0x1000, 0x40, 0x40, PF_R | PF_X),
                TestSegment {
                    kind: PT_INTERP,
                    flags: PF_R,
                    offset: 0x1040,
                    vaddr: 0x1040,
                    filesz: 0x10,
                    memsz: 0x10,
                    align: 1,
                },
            ],
            &[0x13; 0x40],
        );
        assert_eq!(
            parse(&image, &test_limits()),
            Err(ElfError::DynamicLinkingUnsupported)
        );
    }

    #[test]
    fn rejects_a_segment_with_more_file_than_memory_bytes() {
        let mut image = valid_image();
        let base = ELF64_HEADER_SIZE;
        image[base + 40..base + 48].copy_from_slice(&0x10u64.to_le_bytes());
        assert_eq!(
            parse(&image, &test_limits()),
            Err(ElfError::FileSizeExceedsMemorySize)
        );
    }

    #[test]
    fn rejects_a_segment_that_reaches_outside_the_file() {
        let mut image = valid_image();
        let base = ELF64_HEADER_SIZE;
        image[base + 32..base + 40].copy_from_slice(&0x1000u64.to_le_bytes());
        image[base + 40..base + 48].copy_from_slice(&0x1000u64.to_le_bytes());
        assert_eq!(
            parse(&image, &test_limits()),
            Err(ElfError::SegmentOutOfFile)
        );
    }

    #[test]
    fn rejects_a_segment_outside_the_user_window() {
        // The segment starts exactly at the end of the window.
        let image = build(
            0x1000,
            &[TestSegment::load(0x10000, 0x40, 0x40, PF_R | PF_X)],
            &[0x13; 0x40],
        );
        assert_eq!(
            parse(&image, &test_limits()),
            Err(ElfError::SegmentOutsideUserWindow)
        );
    }

    #[test]
    fn rejects_a_segment_in_the_reserved_stack_region() {
        // The segment starts in the page that the kernel reserves for the
        // initial user stack.
        let image = build(
            0x1000,
            &[TestSegment::load(0xf000, 0x40, 0x40, PF_R | PF_X)],
            &[0x13; 0x40],
        );
        assert_eq!(
            parse(&image, &test_limits()),
            Err(ElfError::StackRegionConflict)
        );
    }

    #[test]
    fn rejects_a_writable_and_executable_segment() {
        let mut image = valid_image();
        let base = ELF64_HEADER_SIZE;
        image[base + 4..base + 8].copy_from_slice(&(PF_R | PF_W | PF_X).to_le_bytes());
        assert_eq!(
            parse(&image, &test_limits()),
            Err(ElfError::WritableExecutableSegment)
        );
    }

    #[test]
    fn rejects_overlapping_segments() {
        let image = build(
            0x1000,
            &[
                TestSegment::load(0x1000, 0x40, 0x2000, PF_R | PF_X),
                TestSegment::load(0x2000, 0x40, 0x1000, PF_R),
            ],
            &[0x13; 0x40],
        );
        assert_eq!(
            parse(&image, &test_limits()),
            Err(ElfError::OverlappingSegments)
        );
    }

    #[test]
    fn rejects_shared_pages_with_different_permissions() {
        // Both segments live in the page at 0x1000, but only one of them is
        // executable, so the page cannot be mapped with one permission set.
        let image = build(
            0x1000,
            &[
                TestSegment::load(0x1000, 0x40, 0x800, PF_R | PF_X),
                TestSegment::load(0x1800, 0x40, 0x800, PF_R),
            ],
            &[0x13; 0x40],
        );
        assert_eq!(
            parse(&image, &test_limits()),
            Err(ElfError::ConflictingPagePermissions)
        );
    }

    #[test]
    fn rejects_two_segments_with_file_content_in_the_same_page() {
        // Same permissions, but both segments put file bytes into the shared
        // page, so the copy order would decide the result.
        let image = build(
            0x1000,
            &[
                TestSegment::load(0x1000, 0x40, 0x800, PF_R | PF_X),
                TestSegment::load(0x1800, 0x40, 0x800, PF_R | PF_X),
            ],
            &[0x13; 0x40],
        );
        assert_eq!(
            parse(&image, &test_limits()),
            Err(ElfError::ConflictingPageContent)
        );
    }

    #[test]
    fn rejects_an_entry_outside_the_executable_segment() {
        let mut image = valid_image();
        image[24..32].copy_from_slice(&0x9000u64.to_le_bytes());
        assert_eq!(
            parse(&image, &test_limits()),
            Err(ElfError::EntryNotExecutable)
        );
    }

    #[test]
    fn rejects_an_entry_without_file_content() {
        // The entry points into the zero filled part of the segment.
        let image = build(
            0x1040,
            &[TestSegment::load(0x1000, 0x40, 0x100, PF_R | PF_X)],
            &[0x13; 0x40],
        );
        assert_eq!(
            parse(&image, &test_limits()),
            Err(ElfError::EntryNotExecutable)
        );
    }

    #[test]
    fn rejects_a_misaligned_segment_offset() {
        // The file offset and the virtual address disagree inside the page.
        let image = build(
            0x1000,
            &[TestSegment {
                kind: PT_LOAD,
                flags: PF_R | PF_X,
                offset: 0x1008,
                vaddr: 0x1000,
                filesz: 0x40,
                memsz: 0x40,
                align: PAGE_SIZE,
            }],
            &[0x13; 0x40],
        );
        assert_eq!(
            parse(&image, &test_limits()),
            Err(ElfError::BadSegmentAlignment)
        );
    }

    /// The official image is checked by the same validator.
    ///
    /// The path comes from the environment, so the check runs where the image
    /// was built. The test reports the verdict of the validator instead of
    /// demanding a particular one: whether an image is acceptable is a policy
    /// decision, and the caller states it.
    #[test]
    fn real_official_elf_verdict() {
        let path = match std::env::var("GENSOKYO_ELF_UNDER_TEST") {
            Ok(path) => path,
            Err(_) => {
                std::println!(
                    "SKIP: GENSOKYO_ELF_UNDER_TEST is not set, no official image to check"
                );
                return;
            }
        };
        let bytes = std::fs::read(&path).expect("read the image under test");
        // Whatever the policy says, the artifact must be a RISC-V ELF64 file.
        assert_eq!(&bytes[..4], &ELF_MAGIC, "the artifact is not an ELF file");
        assert_eq!(
            bytes[4], ELFCLASS64,
            "the artifact is not a 64-bit ELF file"
        );
        assert_eq!(
            u16_at(&bytes, 18),
            Some(EM_RISCV),
            "the artifact is not a RISC-V object"
        );
        match parse(&bytes, &Limits::kernel()) {
            Ok(program) => {
                std::println!(
                    "VERDICT ok path={} entry={:#x} segments={} loads={}",
                    path,
                    program.entry,
                    program.segments.len(),
                    program.loads().count()
                );
                for segment in program.loads() {
                    std::println!(
                        "  load vaddr={:#x}..{:#x} filesz={:#x} memsz={:#x} offset={:#x} flags={:#x} align={:#x}",
                        segment.vaddr,
                        segment.vaddr + segment.memsz,
                        segment.filesz,
                        segment.memsz,
                        segment.offset,
                        segment.flags,
                        segment.align
                    );
                }
            }
            Err(error) => {
                std::println!("VERDICT rejected path={} error={:?}", path, error);
            }
        }
    }
}
