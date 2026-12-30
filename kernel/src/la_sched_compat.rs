//! Minimal, standards-compliant LoongArch64 `LD_PRELOAD` shared library for
//! POSIX `sched_{get,set}{param,scheduler}` syscall forwarding.
//!
//! Upstream musl intentionally stubs `sched_getparam`, `sched_getscheduler`,
//! `sched_setparam`, and `sched_setscheduler` to return `-ENOSYS` without
//! invoking the kernel. On LoongArch64, the release disk's `/musl/cyclictest`
//! binary is dynamically linked against `/musl/lib/libc.so`, so it fails with
//! `ENOSYS` before entering its RT measurement loop unless these four POSIX
//! entry points forward to Linux's real syscalls (`118..=121`).
//!
//! This module constructs a self-contained, deterministic 2-page LoongArch64
//! `ET_DYN` ELF64 shared object in pure Rust (zero external toolchain build
//! dependencies). Provisioned in the boot-owned RAMFS overlay (never modifying
//! the read-only release disk image), it binds `__errno_location` via standard
//! `R_LARCH_64` dynamic relocation and forwards the four functions directly to
//! the kernel's genuine `SYS_sched_*` syscalls without altering clocks,
//! priorities, or measurements.

use alloc::vec;
use alloc::vec::Vec;

const ELF_SIZE: usize = 0x1100;
/// Page-aligned RAMFS byte charge occupied by `/etc/la-sched-compat.so`.
pub const SEEDED_CAPACITY: usize = ELF_SIZE.div_ceil(crate::mm::FRAME_SIZE) * crate::mm::FRAME_SIZE;
const TEXT_OFFSET: usize = 0x0100;
const DYNSYM_OFFSET: usize = 0x0200;
const DYNSTR_OFFSET: usize = 0x0300;
const HASH_OFFSET: usize = 0x0400;
const RELA_OFFSET: usize = 0x0480;
const GOT_OFFSET: usize = 0x1000;
const DYNAMIC_OFFSET: usize = 0x1010;

/// Verified LoongArch64 LP64D machine code for the four `sched_*` syscall
/// wrappers plus shared `-errno` conversion through GOT slot `0x1000`.
///
/// Cross-checked against `rustc --target loongarch64-unknown-none-softfloat`
/// and `llvm-objdump -d`:
/// - `+0x00` `sched_setparam`:     `addi.w $a7, $zero, 118; b +24`
/// - `+0x08` `sched_setscheduler`: `addi.w $a7, $zero, 119; b +16`
/// - `+0x10` `sched_getscheduler`: `addi.w $a7, $zero, 120; b +8`
/// - `+0x18` `sched_getparam`:     `addi.w $a7, $zero, 121`
/// - `+0x1c` `.Lcommon_syscall`:   `syscall 0`; if `$a0 <u -4095`, sign-extend
///   `int` return via `slli.w $a0, $a0, 0; ret`; otherwise save `$ra` and
///   `-$a0`, load `&__errno_location` via `pcalau12i $t1, 1; ld.d $t1, $t1, 0`,
///   call it, store `errno`, and return `-1`.
const TEXT_WORDS: [u32; 26] = [
    0x0281_d80b, // 0x00: addi.w    $a7, $zero, 118   (SYS_sched_setparam)
    0x5000_1800, // 0x04: b         +24               (-> 0x1c)
    0x0281_dc0b, // 0x08: addi.w    $a7, $zero, 119   (SYS_sched_setscheduler)
    0x5000_1000, // 0x0c: b         +16               (-> 0x1c)
    0x0281_e00b, // 0x10: addi.w    $a7, $zero, 120   (SYS_sched_getscheduler)
    0x5000_0800, // 0x14: b         +8                (-> 0x1c)
    0x0281_e40b, // 0x18: addi.w    $a7, $zero, 121   (SYS_sched_getparam)
    0x002b_0000, // 0x1c: syscall   0
    0x15ff_ffec, // 0x20: lu12i.w   $t0, -1           (0xffff_ffff_ffff_f000)
    0x02c0_058c, // 0x24: addi.d    $t0, $t0, 1       (0xffff_ffff_ffff_f001 = -4095)
    0x6800_388c, // 0x28: bltu      $a0, $t0, +56     (-> 0x60 .Lok)
    0x02ff_c063, // 0x2c: addi.d    $sp, $sp, -16
    0x29c0_2061, // 0x30: st.d      $ra, $sp, 8
    0x0011_100c, // 0x34: sub.w     $t0, $zero, $a0
    0x2980_006c, // 0x38: st.w      $t0, $sp, 0
    0x1a00_002d, // 0x3c: pcalau12i $t1, 1            (page_base + 0x1000 = GOT)
    0x28c0_01ad, // 0x40: ld.d      $t1, $t1, 0
    0x4c00_01a1, // 0x44: jirl      $ra, $t1, 0       (__errno_location())
    0x2880_006c, // 0x48: ld.w      $t0, $sp, 0
    0x2980_008c, // 0x4c: st.w      $t0, $a0, 0       (*errno = -ret)
    0x02bf_fc04, // 0x50: addi.w    $a0, $zero, -1
    0x28c0_2061, // 0x54: ld.d      $ra, $sp, 8
    0x02c0_4063, // 0x58: addi.d    $sp, $sp, 16
    0x4c00_0020, // 0x5c: ret
    0x0040_8084, // 0x60: slli.w    $a0, $a0, 0       (.Lok)
    0x4c00_0020, // 0x64: ret
];

fn write_u16(buf: &mut [u8], off: usize, v: u16) {
    buf[off..off + 2].copy_from_slice(&v.to_le_bytes());
}

fn write_u32(buf: &mut [u8], off: usize, v: u32) {
    buf[off..off + 4].copy_from_slice(&v.to_le_bytes());
}

fn write_u64(buf: &mut [u8], off: usize, v: u64) {
    buf[off..off + 8].copy_from_slice(&v.to_le_bytes());
}

fn sysv_elf_hash(name: &[u8]) -> u32 {
    let mut h = 0u32;
    for &b in name {
        h = (h << 4).wrapping_add(u32::from(b));
        let g = h & 0xf000_0000;
        if g != 0 {
            h ^= g >> 24;
        }
        h &= !g;
    }
    h
}

/// Build the complete 4352-byte LoongArch64 ELF64 `ET_DYN` shared object.
pub fn build_elf() -> Vec<u8> {
    let mut buf = vec![0u8; ELF_SIZE];

    // --- ELF64 Header (64 bytes at 0x000) ---
    buf[0..16].copy_from_slice(&[
        0x7f, b'E', b'L', b'F', // magic
        2,    // ELFCLASS64
        1,    // ELFDATA2LSB
        1,    // EV_CURRENT
        0,    // ELFOSABI_NONE
        0, 0, 0, 0, 0, 0, 0, 0,
    ]);
    write_u16(&mut buf, 16, 3); // e_type = ET_DYN
    write_u16(&mut buf, 18, 258); // e_machine = EM_LOONGARCH
    write_u32(&mut buf, 20, 1); // e_version = EV_CURRENT
    write_u64(&mut buf, 24, 0); // e_entry = 0
    write_u64(&mut buf, 32, 64); // e_phoff = 64
    write_u64(&mut buf, 40, 0); // e_shoff = 0
    write_u32(&mut buf, 48, 0x43); // e_flags = EF_LARCH_ABI_DOUBLE_FLOAT | EF_LARCH_OBJABI_V1
    write_u16(&mut buf, 52, 64); // e_ehsize
    write_u16(&mut buf, 54, 56); // e_phentsize
    write_u16(&mut buf, 56, 3); // e_phnum = 3 (PT_LOAD RX, PT_LOAD RW, PT_DYNAMIC)

    // --- Program Headers (3 * 56 bytes at 0x040) ---
    let write_phdr = |buf: &mut [u8],
                      idx: usize,
                      p_type: u32,
                      p_flags: u32,
                      p_offset: u64,
                      p_vaddr: u64,
                      p_filesz: u64,
                      p_memsz: u64,
                      p_align: u64| {
        let base = 64 + idx * 56;
        write_u32(buf, base, p_type);
        write_u32(buf, base + 4, p_flags);
        write_u64(buf, base + 8, p_offset);
        write_u64(buf, base + 16, p_vaddr);
        write_u64(buf, base + 24, p_vaddr);
        write_u64(buf, base + 32, p_filesz);
        write_u64(buf, base + 40, p_memsz);
        write_u64(buf, base + 48, p_align);
    };
    // PT_LOAD #0: RX code + dynamic metadata (page 0)
    write_phdr(&mut buf, 0, 1, 5, 0, 0, 0x500, 0x500, 0x1000);
    // PT_LOAD #1: RW GOT + .dynamic (page 1)
    write_phdr(&mut buf, 1, 1, 6, 0x1000, 0x1000, 0x100, 0x100, 0x1000);
    // PT_DYNAMIC: points to .dynamic inside page 1
    write_phdr(
        &mut buf,
        2,
        2,
        6,
        DYNAMIC_OFFSET as u64,
        DYNAMIC_OFFSET as u64,
        160,
        160,
        8,
    );

    // --- .text (at 0x0100) ---
    for (i, &word) in TEXT_WORDS.iter().enumerate() {
        write_u32(&mut buf, TEXT_OFFSET + i * 4, word);
    }

    // --- .dynstr (at 0x0300) ---
    let mut str_pos = 1usize; // index 0 is ""
    let mut push_str = |buf: &mut [u8], s: &[u8]| -> u32 {
        let off = str_pos as u32;
        buf[DYNSTR_OFFSET + str_pos..DYNSTR_OFFSET + str_pos + s.len()].copy_from_slice(s);
        str_pos += s.len() + 1;
        off
    };
    let s_setparam = push_str(&mut buf, b"sched_setparam");
    let s_setsched = push_str(&mut buf, b"sched_setscheduler");
    let s_getsched = push_str(&mut buf, b"sched_getscheduler");
    let s_getparam = push_str(&mut buf, b"sched_getparam");
    let s_errno = push_str(&mut buf, b"__errno_location");
    let s_libc = push_str(&mut buf, b"libc.so");
    let strtab_len = str_pos as u64;

    // --- .dynsym (6 * 24 bytes at 0x0200) ---
    let write_sym = |buf: &mut [u8],
                     idx: usize,
                     st_name: u32,
                     st_info: u8,
                     st_shndx: u16,
                     st_value: u64,
                     st_size: u64| {
        let base = DYNSYM_OFFSET + idx * 24;
        write_u32(buf, base, st_name);
        buf[base + 4] = st_info;
        buf[base + 5] = 0; // STV_DEFAULT
        write_u16(buf, base + 6, st_shndx);
        write_u64(buf, base + 8, st_value);
        write_u64(buf, base + 16, st_size);
    };
    // Symbol 0 is STN_UNDEF (already zero).
    // STB_GLOBAL (1 << 4) | STT_FUNC (2) == 0x12.
    write_sym(&mut buf, 1, s_setparam, 0x12, 1, TEXT_OFFSET as u64, 8);
    write_sym(
        &mut buf,
        2,
        s_setsched,
        0x12,
        1,
        (TEXT_OFFSET + 8) as u64,
        8,
    );
    write_sym(
        &mut buf,
        3,
        s_getsched,
        0x12,
        1,
        (TEXT_OFFSET + 16) as u64,
        8,
    );
    write_sym(
        &mut buf,
        4,
        s_getparam,
        0x12,
        1,
        (TEXT_OFFSET + 24) as u64,
        80,
    );
    write_sym(&mut buf, 5, s_errno, 0x12, 0, 0, 0);

    // --- SysV .hash (nbucket = 8, nchain = 6 at 0x0400) ---
    const NBUCKET: usize = 8;
    const NCHAIN: usize = 6;
    let mut buckets = [0u32; NBUCKET];
    let mut chains = [0u32; NCHAIN];
    let exported: [(u32, &[u8]); 4] = [
        (1, b"sched_setparam"),
        (2, b"sched_setscheduler"),
        (3, b"sched_getscheduler"),
        (4, b"sched_getparam"),
    ];
    for &(sym_idx, name) in &exported {
        let b = (sysv_elf_hash(name) as usize) % NBUCKET;
        chains[sym_idx as usize] = buckets[b];
        buckets[b] = sym_idx;
    }
    write_u32(&mut buf, HASH_OFFSET, NBUCKET as u32);
    write_u32(&mut buf, HASH_OFFSET + 4, NCHAIN as u32);
    for (i, &val) in buckets.iter().enumerate() {
        write_u32(&mut buf, HASH_OFFSET + 8 + i * 4, val);
    }
    for (i, &val) in chains.iter().enumerate() {
        write_u32(&mut buf, HASH_OFFSET + 8 + NBUCKET * 4 + i * 4, val);
    }

    // --- .rela.dyn (1 * 24 bytes at 0x0480): R_LARCH_64 (type = 2) for __errno_location ---
    write_u64(&mut buf, RELA_OFFSET, GOT_OFFSET as u64);
    write_u64(&mut buf, RELA_OFFSET + 8, (5u64 << 32) | 2u64);
    write_u64(&mut buf, RELA_OFFSET + 16, 0);

    // --- .dynamic (10 * 16 bytes at 0x1010) ---
    let dynamic_entries: [(u64, u64); 10] = [
        (1, u64::from(s_libc)),    // DT_NEEDED ("libc.so")
        (4, HASH_OFFSET as u64),   // DT_HASH
        (5, DYNSTR_OFFSET as u64), // DT_STRTAB
        (6, DYNSYM_OFFSET as u64), // DT_SYMTAB
        (7, RELA_OFFSET as u64),   // DT_RELA
        (8, 24),                   // DT_RELASZ
        (9, 24),                   // DT_RELAENT
        (10, strtab_len),          // DT_STRSZ
        (11, 24),                  // DT_SYMENT
        (0, 0),                    // DT_NULL
    ];
    for (i, &(tag, val)) in dynamic_entries.iter().enumerate() {
        write_u64(&mut buf, DYNAMIC_OFFSET + i * 16, tag);
        write_u64(&mut buf, DYNAMIC_OFFSET + i * 16 + 8, val);
    }

    buf
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_u32(buf: &[u8], off: usize) -> u32 {
        u32::from_le_bytes(buf[off..off + 4].try_into().unwrap())
    }

    fn read_u64(buf: &[u8], off: usize) -> u64 {
        u64::from_le_bytes(buf[off..off + 8].try_into().unwrap())
    }

    #[test]
    fn elf_headers_and_sysv_symbol_lookup_are_valid() {
        let elf = build_elf();
        assert_eq!(elf.len(), ELF_SIZE);
        assert_eq!(&elf[0..4], b"\x7fELF");
        assert_eq!(u16::from_le_bytes([elf[16], elf[17]]), 3); // ET_DYN
        assert_eq!(u16::from_le_bytes([elf[18], elf[19]]), 258); // EM_LOONGARCH
        assert_eq!(read_u32(&elf, 48), 0x43); // LP64D

        let nbucket = read_u32(&elf, HASH_OFFSET) as usize;
        let nchain = read_u32(&elf, HASH_OFFSET + 4) as usize;
        assert_eq!((nbucket, nchain), (8, 6));

        let lookup = |target: &[u8]| -> Option<u64> {
            let bucket_idx = (sysv_elf_hash(target) as usize) % nbucket;
            let mut sym = read_u32(&elf, HASH_OFFSET + 8 + bucket_idx * 4) as usize;
            while sym != 0 {
                let sym_off = DYNSYM_OFFSET + sym * 24;
                let name_off = read_u32(&elf, sym_off) as usize;
                let start = DYNSTR_OFFSET + name_off;
                let end = elf[start..].iter().position(|&b| b == 0).unwrap() + start;
                if &elf[start..end] == target {
                    return Some(read_u64(&elf, sym_off + 8));
                }
                sym = read_u32(&elf, HASH_OFFSET + 8 + nbucket * 4 + sym * 4) as usize;
            }
            None
        };

        assert_eq!(lookup(b"sched_setparam"), Some(TEXT_OFFSET as u64));
        assert_eq!(
            lookup(b"sched_setscheduler"),
            Some((TEXT_OFFSET + 8) as u64)
        );
        assert_eq!(
            lookup(b"sched_getscheduler"),
            Some((TEXT_OFFSET + 16) as u64)
        );
        assert_eq!(lookup(b"sched_getparam"), Some((TEXT_OFFSET + 24) as u64));
        assert_eq!(lookup(b"__errno_location"), None);

        // Verify R_LARCH_64 relocation targets GOT slot 0x1000 for symbol 5.
        assert_eq!(read_u64(&elf, RELA_OFFSET), GOT_OFFSET as u64);
        assert_eq!(read_u64(&elf, RELA_OFFSET + 8), (5u64 << 32) | 2u64);
        assert_eq!(SEEDED_CAPACITY, 2 * crate::mm::FRAME_SIZE);
        assert!(elf.len() <= SEEDED_CAPACITY);
    }
}
