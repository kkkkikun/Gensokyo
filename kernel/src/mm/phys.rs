//! Controlled physical-memory access for the transitional identity layout.
//!
//! The kernel currently identity-maps RAM, so a physical frame address is also
//! a valid kernel virtual address. Every dereference of a physical address goes
//! through this module, so the later high-address migration has exactly one
//! place to change: the identity base becomes the direct-map window here.
//!
//! These helpers are the only sanctioned way to touch a frame that a user
//! address space owns; user pointers never become Rust slices directly.

use super::PhysAddr;

/// Kernel direct-map virtual base for physical RAM access after paging turns on.
///
/// On LoongArch64, QEMU virt splits physical RAM below 256 MiB (`0x0..0x1000_0000`),
/// colliding with the low user window if identity-mapped in `PGDL`; mapping all RAM
/// into the `PGDH` direct-map window leaves `PGDL` free for user addresses while
/// retaining a single checked translation boundary here.
#[cfg(target_arch = "loongarch64")]
pub const DIRECT_MAP_BASE: usize = 0xffff_8000_0000_0000;
/// Kernel direct-map virtual base on RISC-V (identity-mapped RAM above `USER_VA_END`).
#[cfg(not(target_arch = "loongarch64"))]
pub const DIRECT_MAP_BASE: usize = 0;

/// Translate a physical RAM address to its active kernel virtual address.
pub const fn phys_to_virt(address: PhysAddr) -> usize {
    DIRECT_MAP_BASE + address.0
}

/// Translate an active kernel direct-map pointer address back to physical RAM.
pub fn virt_to_phys(address: usize) -> PhysAddr {
    PhysAddr(
        address
            .checked_sub(DIRECT_MAP_BASE)
            .expect("kernel direct-map address below DIRECT_MAP_BASE"),
    )
}

/// Marker for RAM that the kernel maps through its controlled physical view.
///
/// Creating the marker is the single place that asserts the physical-view
/// mapping, the ownership of the frames and the absence of concurrent writers.
/// Every later physical access is justified by this marker.
#[derive(Clone, Copy)]
pub struct IdentityRam {
    _private: (),
}

impl IdentityRam {
    /// # Safety
    /// The caller must guarantee that every frame the pool hands out is real
    /// RAM, that the kernel's current mapping exposes that RAM through
    /// `phys_to_virt`, and that no device or second CPU writes it concurrently.
    pub unsafe fn new() -> Self {
        Self { _private: () }
    }
}

/// Read one 64-bit slot from mapped physical RAM.
///
/// # Safety
/// `ram` must vouch for RAM that is mapped through `phys_to_virt`, and
/// `address` must be an 8-byte aligned slot inside that RAM.
pub unsafe fn read_u64(ram: &IdentityRam, address: PhysAddr) -> u64 {
    let _ = ram;
    // SAFETY: the caller guarantees an aligned, readable RAM slot.
    unsafe { (phys_to_virt(address) as *const u64).read_volatile() }
}

/// Write one 64-bit slot into mapped physical RAM.
///
/// # Safety
/// `ram` must vouch for RAM that is mapped through `phys_to_virt`, and
/// `address` must be an 8-byte aligned slot inside that RAM which the caller
/// exclusively owns.
pub unsafe fn write_u64(ram: &IdentityRam, address: PhysAddr, value: u64) {
    let _ = ram;
    // SAFETY: the caller guarantees an aligned, writable RAM slot.
    unsafe { (phys_to_virt(address) as *mut u64).write_volatile(value) };
}

/// Fast non-overlapping byte copy using 128-byte unrolled 64-bit loops on
/// RV64/LA64 for `len >= 64` to cut QEMU TCG loop/branch overhead by 16x vs
/// `compiler_builtins`'s 8-byte loop. Small copies (`< 64` bytes) stay inline
/// with zero prologue/spill overhead on 1-4 byte pipe/socket hot paths.
///
/// # Safety
/// `src` must be valid for reads of `len` bytes, `dst` must be valid for writes
/// of `len` bytes, and `[src, src + len)` must not overlap `[dst, dst + len)`.
#[inline(always)]
pub unsafe fn fast_copy_nonoverlapping(src: *const u8, dst: *mut u8, len: usize) {
    #[cfg(any(target_arch = "riscv64", target_arch = "loongarch64"))]
    if len >= 64 {
        // SAFETY: caller upholds copy_nonoverlapping preconditions for `len >= 64`.
        unsafe { fast_copy_large(src, dst, len) };
        return;
    }
    // SAFETY: caller upholds copy_nonoverlapping preconditions.
    unsafe { core::ptr::copy_nonoverlapping(src, dst, len) };
}

/// Fast overlapping left-shift (`dst < src`) for 8-byte-aligned buffers where
/// the gap `src - dst >= 32` bytes (e.g. `UserAddressSpace::unmap_region`
/// shifting remaining `UserPage` entries down without `compiler_builtins::memmove`).
///
/// Because `copy_aligned_256` and `copy_aligned_128` load and store strictly
/// ascending 32-byte blocks (`r0..r3`), every store at `dst + k` stays at least
/// 32 bytes behind subsequent loads at `src + k + 32`.
///
/// # Safety
/// `src` must be valid for reads of `len` bytes, `dst` valid for writes of
/// `len` bytes, both 8-byte aligned, `len % 8 == 0`, and `dst.add(32) <= src`.
#[inline(always)]
pub unsafe fn fast_shift_left_aligned(dst: *mut u8, src: *const u8, len: usize) {
    debug_assert!((dst as usize).is_multiple_of(8));
    debug_assert!((src as usize).is_multiple_of(8));
    debug_assert!(len.is_multiple_of(8));
    debug_assert!((src as usize) >= (dst as usize).saturating_add(32));
    #[cfg(any(target_arch = "riscv64", target_arch = "loongarch64"))]
    if len >= 64 {
        // SAFETY: both pointers are 8-byte aligned and `src - dst >= 32`;
        // `fast_copy_large` executes strictly ascending <=32-byte load/store
        // groups on both RV64 and LA64, so no unread source byte is overwritten.
        unsafe { fast_copy_large(src, dst, len) };
        return;
    }
    // SAFETY: caller guarantees valid source/destination ranges of `len` bytes.
    unsafe { core::ptr::copy(src, dst, len) };
}

#[cfg(target_arch = "loongarch64")]
#[inline(never)]
unsafe fn fast_copy_large(src: *const u8, dst: *mut u8, len: usize) {
    // LoongArch64 supports unaligned 64-bit ld.d/st.d natively in hardware,
    // so every copy (`len >= 64`, aligned or unaligned including UDP datagrams
    // and odd-offset musl readv) completes in this leaf without spilling.
    let mut s = src;
    let mut d = dst;
    let mut rem = len;
    let bulk256 = rem & !255;
    if bulk256 != 0 {
        // SAFETY: LA64 hardware handles unaligned ld.d/st.d; ranges are valid & disjoint.
        unsafe { copy_aligned_256(s, d, bulk256) };
        // SAFETY: `bulk256 <= rem`.
        s = unsafe { s.add(bulk256) };
        d = unsafe { d.add(bulk256) };
        rem -= bulk256;
    }
    if rem >= 128 {
        // SAFETY: LA64 hardware handles unaligned ld.d/st.d; 128B valid & disjoint.
        unsafe { copy_aligned_128(s, d, 128) };
        // SAFETY: `128 <= rem`.
        s = unsafe { s.add(128) };
        d = unsafe { d.add(128) };
        rem -= 128;
    }
    while rem >= 8 {
        // SAFETY: LA64 hardware handles unaligned ld.d/st.d with `rem >= 8`.
        unsafe {
            (d as *mut u64).write_unaligned((s as *const u64).read_unaligned());
            s = s.add(8);
            d = d.add(8);
        }
        rem -= 8;
    }
    while rem != 0 {
        // SAFETY: `rem > 0` within the original validated range.
        unsafe {
            *d = *s;
            s = s.add(1);
            d = d.add(1);
        }
        rem -= 1;
    }
}

#[cfg(target_arch = "riscv64")]
#[inline(never)]
unsafe fn fast_copy_large(src: *const u8, dst: *mut u8, len: usize) {
    // Leaf fast path for any 8B-aligned non-overlapping copy (`len >= 64`),
    // covering both 128B-multiple benchmarks and cross-page 4 KiB glibc stdio
    // chunks with zero callee-saved spills.
    if (((src as usize) | (dst as usize)) & 7) == 0 {
        let mut s = src;
        let mut d = dst;
        let mut rem = len;
        let bulk256 = rem & !255;
        if bulk256 != 0 {
            // SAFETY: 8-byte aligned, non-overlapping ranges of `bulk256` bytes.
            unsafe { copy_aligned_256(s, d, bulk256) };
            // SAFETY: `bulk256 <= rem`.
            s = unsafe { s.add(bulk256) };
            d = unsafe { d.add(bulk256) };
            rem -= bulk256;
        }
        if rem >= 128 {
            // SAFETY: 8-byte aligned, non-overlapping 128-byte chunk.
            unsafe { copy_aligned_128(s, d, 128) };
            // SAFETY: `128 <= rem`.
            s = unsafe { s.add(128) };
            d = unsafe { d.add(128) };
            rem -= 128;
        }
        while rem >= 8 {
            // SAFETY: 8-byte aligned with `rem >= 8` bytes remaining.
            unsafe {
                *(d as *mut u64) = *(s as *const u64);
                s = s.add(8);
                d = d.add(8);
            }
            rem -= 8;
        }
        while rem != 0 {
            // SAFETY: `rem > 0` within the original validated range.
            unsafe {
                *d = *s;
                s = s.add(1);
                d = d.add(1);
            }
            rem -= 1;
        }
        return;
    }
    // SAFETY: same non-overlapping preconditions forwarded to cold general helper.
    unsafe { fast_copy_general(src, dst, len) };
}

#[cfg(target_arch = "riscv64")]
#[inline(never)]
unsafe fn fast_copy_general(src: *const u8, dst: *mut u8, len: usize) {
    let mut s = src;
    let mut d = dst;
    let mut rem = len;
    let coalign = (s as usize) ^ (d as usize);
    if coalign & 7 == 0 {
        // Align both pointers to 8 bytes before wide unrolled loads/stores.
        let lead = (8usize.wrapping_sub(d as usize)) & 7;
        if lead != 0 {
            let mut i = 0;
            while i < lead {
                // SAFETY: caller guarantees valid disjoint range of `len >= 64 > lead`.
                unsafe { *d.add(i) = *s.add(i) };
                i += 1;
            }
            // SAFETY: `lead < 8 <= rem`.
            s = unsafe { s.add(lead) };
            d = unsafe { d.add(lead) };
            rem -= lead;
        }
        let bulk256 = rem & !255;
        if bulk256 != 0 {
            // SAFETY: `s` and `d` are 8-byte aligned, non-overlapping, and cover `bulk256` bytes.
            unsafe { copy_aligned_256(s, d, bulk256) };
            // SAFETY: `bulk256 <= rem`.
            s = unsafe { s.add(bulk256) };
            d = unsafe { d.add(bulk256) };
            rem -= bulk256;
        }
        let bulk = rem & !127;
        if bulk != 0 {
            // SAFETY: `s` and `d` are 8-byte aligned, non-overlapping, and cover `bulk` bytes.
            unsafe { copy_aligned_128(s, d, bulk) };
            // SAFETY: `bulk <= rem`.
            s = unsafe { s.add(bulk) };
            d = unsafe { d.add(bulk) };
            rem -= bulk;
        }
        while rem >= 8 {
            // SAFETY: `s` and `d` remain 8-byte aligned with `rem >= 8` bytes left.
            unsafe {
                *(d as *mut u64) = *(s as *const u64);
                s = s.add(8);
                d = d.add(8);
            }
            rem -= 8;
        }
        while rem != 0 {
            // SAFETY: `rem > 0` within the original validated range.
            unsafe {
                *d = *s;
                s = s.add(1);
                d = d.add(1);
            }
            rem -= 1;
        }
        return;
    }
    // RV64 uses a strictly 4-byte-aligned 64-byte lw/sw loop when coaligned
    // mod 4 (e.g. 1460-byte UDP datagrams) and shift-merged aligned 64-bit
    // loads/stores otherwise (e.g. musl stdio 1023-byte unaligned readv).
    if coalign & 3 == 0 {
        let lead = (4usize.wrapping_sub(d as usize)) & 3;
        if lead != 0 {
            let mut i = 0;
            while i < lead {
                // SAFETY: `lead < 4 <= rem`.
                unsafe { *d.add(i) = *s.add(i) };
                i += 1;
            }
            // SAFETY: `lead < 4 <= rem`.
            s = unsafe { s.add(lead) };
            d = unsafe { d.add(lead) };
            rem -= lead;
        }
        let bulk = rem & !63;
        if bulk != 0 {
            // SAFETY: `s` and `d` are 4-byte aligned, non-overlapping, and cover `bulk` bytes.
            unsafe { copy_aligned4_64(s, d, bulk) };
            // SAFETY: `bulk <= rem`.
            s = unsafe { s.add(bulk) };
            d = unsafe { d.add(bulk) };
            rem -= bulk;
        }
        while rem >= 4 {
            // SAFETY: 4-byte aligned with `rem >= 4`.
            unsafe {
                *(d as *mut u32) = *(s as *const u32);
                s = s.add(4);
                d = d.add(4);
            }
            rem -= 4;
        }
        while rem != 0 {
            // SAFETY: `rem > 0` within caller's disjoint range.
            unsafe {
                *d = *s;
                s = s.add(1);
                d = d.add(1);
            }
            rem -= 1;
        }
        return;
    }
    // SAFETY: `rem >= 64 >= 16`, non-overlapping, `coalign & 7 != 0`.
    unsafe { copy_unaligned_shift_64(s, d, rem) };
}

/// Copy `len >= 16` non-coaligned bytes on little-endian targets using strictly
/// 8-byte aligned loads/stores and bit-shift merging (64 bytes per iteration).
/// Never reads past the aligned 8-byte words covering `[s, s + rem)`.
#[cfg(any(test, target_arch = "riscv64"))]
#[inline(never)]
unsafe fn copy_unaligned_shift_64(mut s: *const u8, mut d: *mut u8, mut rem: usize) {
    let lead = (8usize.wrapping_sub(d as usize)) & 7;
    if lead != 0 {
        let mut i = 0;
        while i < lead {
            // SAFETY: `rem >= 16 > lead`; valid disjoint range.
            unsafe { *d.add(i) = *s.add(i) };
            i += 1;
        }
        // SAFETY: `lead < 8 < rem`.
        s = unsafe { s.add(lead) };
        d = unsafe { d.add(lead) };
        rem -= lead;
    }
    let s_off = (s as usize) & 7;
    debug_assert!(s_off != 0 && rem >= 8);
    let sh_r = s_off * 8;
    let sh_l = 64 - sh_r;
    // SAFETY: rounding `s` down to 8 bytes stays within the same 8B word (and
    // same 4 KiB page) as `*s`.
    let mut s_base = unsafe { s.sub(s_off) } as *const u64;
    let mut d64 = d as *mut u64;
    // SAFETY: aligned word containing `*s`.
    let mut prev = unsafe { *s_base };
    while rem >= 64 {
        // SAFETY: `rem >= 64` and `s_off in 1..=7` guarantees `s + 63` lies in
        // `s_base.add(8)` (`s_base + 64..=70`), so reading `s_base.add(1..=8)`
        // never crosses beyond the aligned word containing the last source byte.
        unsafe {
            let w1 = *s_base.add(1);
            *d64 = (prev >> sh_r) | (w1 << sh_l);
            let w2 = *s_base.add(2);
            *d64.add(1) = (w1 >> sh_r) | (w2 << sh_l);
            let w3 = *s_base.add(3);
            *d64.add(2) = (w2 >> sh_r) | (w3 << sh_l);
            let w4 = *s_base.add(4);
            *d64.add(3) = (w3 >> sh_r) | (w4 << sh_l);
            let w5 = *s_base.add(5);
            *d64.add(4) = (w4 >> sh_r) | (w5 << sh_l);
            let w6 = *s_base.add(6);
            *d64.add(5) = (w5 >> sh_r) | (w6 << sh_l);
            let w7 = *s_base.add(7);
            *d64.add(6) = (w6 >> sh_r) | (w7 << sh_l);
            let w8 = *s_base.add(8);
            *d64.add(7) = (w7 >> sh_r) | (w8 << sh_l);
            prev = w8;
            s_base = s_base.add(8);
            d64 = d64.add(8);
        }
        rem -= 64;
    }
    while rem >= 8 {
        // SAFETY: `rem >= 8` and `s_off in 1..=7` guarantees `s + 7` lies in `s_base.add(1)`.
        unsafe {
            let cur = *s_base.add(1);
            *d64 = (prev >> sh_r) | (cur << sh_l);
            prev = cur;
            s_base = s_base.add(1);
            d64 = d64.add(1);
        }
        rem -= 8;
    }
    if rem != 0 {
        // SAFETY: remaining `rem < 8` bytes lie inside caller's disjoint ranges.
        let mut s_tail = unsafe { (s_base as *const u8).add(s_off) };
        let mut d_tail = d64 as *mut u8;
        while rem != 0 {
            unsafe {
                *d_tail = *s_tail;
                s_tail = s_tail.add(1);
                d_tail = d_tail.add(1);
            }
            rem -= 1;
        }
    }
}

/// Safe slice wrapper around [`fast_copy_nonoverlapping`].
#[inline(always)]
pub fn fast_copy_slice(dst: &mut [u8], src: &[u8]) {
    assert_eq!(dst.len(), src.len());
    // SAFETY: Rust `&mut [u8]` and `&[u8]` are valid, equal-length, and disjoint.
    unsafe { fast_copy_nonoverlapping(src.as_ptr(), dst.as_mut_ptr(), src.len()) };
}

/// Fast byte zeroing using a 128-byte unrolled 64-bit zero-store loop on
/// RV64/LA64 (32 iterations for a 4 KiB page instead of 512).
///
/// # Safety
/// `dst` must be valid for writes of `len` bytes.
#[inline(always)]
pub unsafe fn fast_zero_bytes(dst: *mut u8, len: usize) {
    #[cfg(any(target_arch = "riscv64", target_arch = "loongarch64"))]
    if len >= 64 {
        // SAFETY: caller guarantees writable range of `len >= 64` bytes.
        unsafe { fast_zero_large(dst, len) };
        return;
    }
    // SAFETY: caller guarantees writable range of `len` bytes.
    unsafe { core::ptr::write_bytes(dst, 0, len) };
}

#[cfg(any(target_arch = "riscv64", target_arch = "loongarch64"))]
#[inline(never)]
unsafe fn fast_zero_large(dst: *mut u8, len: usize) {
    let mut d = dst;
    let mut rem = len;
    let lead = (8usize.wrapping_sub(d as usize)) & 7;
    if lead != 0 {
        let mut i = 0;
        while i < lead {
            // SAFETY: `lead < 8 <= rem`.
            unsafe { *d.add(i) = 0 };
            i += 1;
        }
        // SAFETY: `lead < 8 <= rem`.
        d = unsafe { d.add(lead) };
        rem -= lead;
    }
    let bulk256 = rem & !255;
    if bulk256 != 0 {
        // SAFETY: `d` is 8-byte aligned and valid for `bulk256` writable bytes.
        unsafe { zero_aligned_256(d, bulk256) };
        // SAFETY: `bulk256 <= rem`.
        d = unsafe { d.add(bulk256) };
        rem -= bulk256;
    }
    if rem >= 128 {
        // SAFETY: `d` is 8-byte aligned and valid for 128 writable bytes.
        unsafe { zero_aligned_128(d, 128) };
        // SAFETY: `128 <= rem`.
        d = unsafe { d.add(128) };
        rem -= 128;
    }
    while rem >= 8 {
        // SAFETY: `d` is 8-byte aligned with `rem >= 8`.
        unsafe {
            *(d as *mut u64) = 0;
            d = d.add(8);
        }
        rem -= 8;
    }
    while rem != 0 {
        // SAFETY: `rem > 0` within caller's writable range.
        unsafe {
            *d = 0;
            d = d.add(1);
        }
        rem -= 1;
    }
}

#[cfg(target_arch = "riscv64")]
#[inline(always)]
unsafe fn copy_aligned_256(src: *const u8, dst: *mut u8, bulk: usize) {
    debug_assert!(bulk != 0 && bulk % 256 == 0);
    // SAFETY: caller guarantees 8-byte aligned, non-overlapping ranges of `bulk` bytes.
    // 32 x 8B loads/stores per branch (4 iterations per 1 KiB). Do NOT emit
    // `.balign 256`/`.balign 512` before the loop label: inline padding `nop`s
    // execute on every call and waste up to ~120 instructions under `-icount`.
    let end = unsafe { dst.add(bulk) };
    unsafe {
        core::arch::asm!(
            "1:",
            "ld {r0}, 0({s})",
            "ld {r1}, 8({s})",
            "ld {r2}, 16({s})",
            "ld {r3}, 24({s})",
            "sd {r0}, 0({d})",
            "sd {r1}, 8({d})",
            "sd {r2}, 16({d})",
            "sd {r3}, 24({d})",
            "ld {r0}, 32({s})",
            "ld {r1}, 40({s})",
            "ld {r2}, 48({s})",
            "ld {r3}, 56({s})",
            "sd {r0}, 32({d})",
            "sd {r1}, 40({d})",
            "sd {r2}, 48({d})",
            "sd {r3}, 56({d})",
            "ld {r0}, 64({s})",
            "ld {r1}, 72({s})",
            "ld {r2}, 80({s})",
            "ld {r3}, 88({s})",
            "sd {r0}, 64({d})",
            "sd {r1}, 72({d})",
            "sd {r2}, 80({d})",
            "sd {r3}, 88({d})",
            "ld {r0}, 96({s})",
            "ld {r1}, 104({s})",
            "ld {r2}, 112({s})",
            "ld {r3}, 120({s})",
            "sd {r0}, 96({d})",
            "sd {r1}, 104({d})",
            "sd {r2}, 112({d})",
            "sd {r3}, 120({d})",
            "ld {r0}, 128({s})",
            "ld {r1}, 136({s})",
            "ld {r2}, 144({s})",
            "ld {r3}, 152({s})",
            "sd {r0}, 128({d})",
            "sd {r1}, 136({d})",
            "sd {r2}, 144({d})",
            "sd {r3}, 152({d})",
            "ld {r0}, 160({s})",
            "ld {r1}, 168({s})",
            "ld {r2}, 176({s})",
            "ld {r3}, 184({s})",
            "sd {r0}, 160({d})",
            "sd {r1}, 168({d})",
            "sd {r2}, 176({d})",
            "sd {r3}, 184({d})",
            "ld {r0}, 192({s})",
            "ld {r1}, 200({s})",
            "ld {r2}, 208({s})",
            "ld {r3}, 216({s})",
            "sd {r0}, 192({d})",
            "sd {r1}, 200({d})",
            "sd {r2}, 208({d})",
            "sd {r3}, 216({d})",
            "ld {r0}, 224({s})",
            "ld {r1}, 232({s})",
            "ld {r2}, 240({s})",
            "ld {r3}, 248({s})",
            "sd {r0}, 224({d})",
            "sd {r1}, 232({d})",
            "sd {r2}, 240({d})",
            "sd {r3}, 248({d})",
            "addi {s}, {s}, 256",
            "addi {d}, {d}, 256",
            "bltu {d}, {end}, 1b",
            s = inout(reg) src => _,
            d = inout(reg) dst => _,
            end = in(reg) end,
            r0 = out(reg) _,
            r1 = out(reg) _,
            r2 = out(reg) _,
            r3 = out(reg) _,
            options(nostack),
        );
    }
}

#[cfg(target_arch = "riscv64")]
#[inline(always)]
unsafe fn copy_aligned_128(src: *const u8, dst: *mut u8, bulk: usize) {
    debug_assert!(bulk != 0 && bulk % 128 == 0);
    // SAFETY: caller guarantees 8-byte aligned, non-overlapping ranges of `bulk` bytes.
    // 16 x 8B loads/stores per branch using 4 temp GPRs (no stack spills) prevents
    // LLVM LoopIdiomRecognize from reverting to compiler_builtins's 8B/iter loop.
    let end = unsafe { dst.add(bulk) };
    unsafe {
        core::arch::asm!(
            "1:",
            "ld {r0}, 0({s})",
            "ld {r1}, 8({s})",
            "ld {r2}, 16({s})",
            "ld {r3}, 24({s})",
            "sd {r0}, 0({d})",
            "sd {r1}, 8({d})",
            "sd {r2}, 16({d})",
            "sd {r3}, 24({d})",
            "ld {r0}, 32({s})",
            "ld {r1}, 40({s})",
            "ld {r2}, 48({s})",
            "ld {r3}, 56({s})",
            "sd {r0}, 32({d})",
            "sd {r1}, 40({d})",
            "sd {r2}, 48({d})",
            "sd {r3}, 56({d})",
            "ld {r0}, 64({s})",
            "ld {r1}, 72({s})",
            "ld {r2}, 80({s})",
            "ld {r3}, 88({s})",
            "sd {r0}, 64({d})",
            "sd {r1}, 72({d})",
            "sd {r2}, 80({d})",
            "sd {r3}, 88({d})",
            "ld {r0}, 96({s})",
            "ld {r1}, 104({s})",
            "ld {r2}, 112({s})",
            "ld {r3}, 120({s})",
            "sd {r0}, 96({d})",
            "sd {r1}, 104({d})",
            "sd {r2}, 112({d})",
            "sd {r3}, 120({d})",
            "addi {s}, {s}, 128",
            "addi {d}, {d}, 128",
            "bltu {d}, {end}, 1b",
            s = inout(reg) src => _,
            d = inout(reg) dst => _,
            end = in(reg) end,
            r0 = out(reg) _,
            r1 = out(reg) _,
            r2 = out(reg) _,
            r3 = out(reg) _,
            options(nostack),
        );
    }
}

#[cfg(target_arch = "riscv64")]
#[inline(never)]
unsafe fn copy_aligned4_64(src: *const u8, dst: *mut u8, bulk: usize) {
    debug_assert!(bulk != 0 && bulk % 64 == 0);
    // SAFETY: caller guarantees 4-byte aligned, non-overlapping ranges of `bulk` bytes.
    let end = unsafe { dst.add(bulk) };
    unsafe {
        core::arch::asm!(
            "1:",
            "lw {r0}, 0({s})",
            "lw {r1}, 4({s})",
            "lw {r2}, 8({s})",
            "lw {r3}, 12({s})",
            "sw {r0}, 0({d})",
            "sw {r1}, 4({d})",
            "sw {r2}, 8({d})",
            "sw {r3}, 12({d})",
            "lw {r0}, 16({s})",
            "lw {r1}, 20({s})",
            "lw {r2}, 24({s})",
            "lw {r3}, 28({s})",
            "sw {r0}, 16({d})",
            "sw {r1}, 20({d})",
            "sw {r2}, 24({d})",
            "sw {r3}, 28({d})",
            "lw {r0}, 32({s})",
            "lw {r1}, 36({s})",
            "lw {r2}, 40({s})",
            "lw {r3}, 44({s})",
            "sw {r0}, 32({d})",
            "sw {r1}, 36({d})",
            "sw {r2}, 40({d})",
            "sw {r3}, 44({d})",
            "lw {r0}, 48({s})",
            "lw {r1}, 52({s})",
            "lw {r2}, 56({s})",
            "lw {r3}, 60({s})",
            "sw {r0}, 48({d})",
            "sw {r1}, 52({d})",
            "sw {r2}, 56({d})",
            "sw {r3}, 60({d})",
            "addi {s}, {s}, 64",
            "addi {d}, {d}, 64",
            "bltu {d}, {end}, 1b",
            s = inout(reg) src => _,
            d = inout(reg) dst => _,
            end = in(reg) end,
            r0 = out(reg) _,
            r1 = out(reg) _,
            r2 = out(reg) _,
            r3 = out(reg) _,
            options(nostack),
        );
    }
}

#[cfg(target_arch = "riscv64")]
#[inline(always)]
unsafe fn zero_aligned_256(dst: *mut u8, bulk: usize) {
    debug_assert!(bulk != 0 && bulk % 256 == 0);
    // SAFETY: caller guarantees 8-byte aligned writable range of `bulk` bytes.
    let end = unsafe { dst.add(bulk) };
    unsafe {
        core::arch::asm!(
            "1:",
            "sd zero, 0({d})",
            "sd zero, 8({d})",
            "sd zero, 16({d})",
            "sd zero, 24({d})",
            "sd zero, 32({d})",
            "sd zero, 40({d})",
            "sd zero, 48({d})",
            "sd zero, 56({d})",
            "sd zero, 64({d})",
            "sd zero, 72({d})",
            "sd zero, 80({d})",
            "sd zero, 88({d})",
            "sd zero, 96({d})",
            "sd zero, 104({d})",
            "sd zero, 112({d})",
            "sd zero, 120({d})",
            "sd zero, 128({d})",
            "sd zero, 136({d})",
            "sd zero, 144({d})",
            "sd zero, 152({d})",
            "sd zero, 160({d})",
            "sd zero, 168({d})",
            "sd zero, 176({d})",
            "sd zero, 184({d})",
            "sd zero, 192({d})",
            "sd zero, 200({d})",
            "sd zero, 208({d})",
            "sd zero, 216({d})",
            "sd zero, 224({d})",
            "sd zero, 232({d})",
            "sd zero, 240({d})",
            "sd zero, 248({d})",
            "addi {d}, {d}, 256",
            "bltu {d}, {end}, 1b",
            d = inout(reg) dst => _,
            end = in(reg) end,
            options(nostack),
        );
    }
}

#[cfg(target_arch = "riscv64")]
#[inline(always)]
unsafe fn zero_aligned_128(dst: *mut u8, bulk: usize) {
    debug_assert!(bulk != 0 && bulk % 128 == 0);
    // SAFETY: caller guarantees 8-byte aligned writable range of `bulk` bytes.
    let end = unsafe { dst.add(bulk) };
    unsafe {
        core::arch::asm!(
            "1:",
            "sd zero, 0({d})",
            "sd zero, 8({d})",
            "sd zero, 16({d})",
            "sd zero, 24({d})",
            "sd zero, 32({d})",
            "sd zero, 40({d})",
            "sd zero, 48({d})",
            "sd zero, 56({d})",
            "sd zero, 64({d})",
            "sd zero, 72({d})",
            "sd zero, 80({d})",
            "sd zero, 88({d})",
            "sd zero, 96({d})",
            "sd zero, 104({d})",
            "sd zero, 112({d})",
            "sd zero, 120({d})",
            "addi {d}, {d}, 128",
            "bltu {d}, {end}, 1b",
            d = inout(reg) dst => _,
            end = in(reg) end,
            options(nostack),
        );
    }
}

#[cfg(target_arch = "loongarch64")]
#[inline(always)]
unsafe fn copy_aligned_256(src: *const u8, dst: *mut u8, bulk: usize) {
    debug_assert!(bulk != 0 && bulk % 256 == 0);
    // SAFETY: caller guarantees non-overlapping ranges of `bulk` bytes; LA64
    // natively supports both aligned and unaligned `ld.d`/`st.d`.
    let end = unsafe { dst.add(bulk) };
    unsafe {
        core::arch::asm!(
            "1:",
            "ld.d {r0}, {s}, 0",
            "ld.d {r1}, {s}, 8",
            "ld.d {r2}, {s}, 16",
            "ld.d {r3}, {s}, 24",
            "st.d {r0}, {d}, 0",
            "st.d {r1}, {d}, 8",
            "st.d {r2}, {d}, 16",
            "st.d {r3}, {d}, 24",
            "ld.d {r0}, {s}, 32",
            "ld.d {r1}, {s}, 40",
            "ld.d {r2}, {s}, 48",
            "ld.d {r3}, {s}, 56",
            "st.d {r0}, {d}, 32",
            "st.d {r1}, {d}, 40",
            "st.d {r2}, {d}, 48",
            "st.d {r3}, {d}, 56",
            "ld.d {r0}, {s}, 64",
            "ld.d {r1}, {s}, 72",
            "ld.d {r2}, {s}, 80",
            "ld.d {r3}, {s}, 88",
            "st.d {r0}, {d}, 64",
            "st.d {r1}, {d}, 72",
            "st.d {r2}, {d}, 80",
            "st.d {r3}, {d}, 88",
            "ld.d {r0}, {s}, 96",
            "ld.d {r1}, {s}, 104",
            "ld.d {r2}, {s}, 112",
            "ld.d {r3}, {s}, 120",
            "st.d {r0}, {d}, 96",
            "st.d {r1}, {d}, 104",
            "st.d {r2}, {d}, 112",
            "st.d {r3}, {d}, 120",
            "ld.d {r0}, {s}, 128",
            "ld.d {r1}, {s}, 136",
            "ld.d {r2}, {s}, 144",
            "ld.d {r3}, {s}, 152",
            "st.d {r0}, {d}, 128",
            "st.d {r1}, {d}, 136",
            "st.d {r2}, {d}, 144",
            "st.d {r3}, {d}, 152",
            "ld.d {r0}, {s}, 160",
            "ld.d {r1}, {s}, 168",
            "ld.d {r2}, {s}, 176",
            "ld.d {r3}, {s}, 184",
            "st.d {r0}, {d}, 160",
            "st.d {r1}, {d}, 168",
            "st.d {r2}, {d}, 176",
            "st.d {r3}, {d}, 184",
            "ld.d {r0}, {s}, 192",
            "ld.d {r1}, {s}, 200",
            "ld.d {r2}, {s}, 208",
            "ld.d {r3}, {s}, 216",
            "st.d {r0}, {d}, 192",
            "st.d {r1}, {d}, 200",
            "st.d {r2}, {d}, 208",
            "st.d {r3}, {d}, 216",
            "ld.d {r0}, {s}, 224",
            "ld.d {r1}, {s}, 232",
            "ld.d {r2}, {s}, 240",
            "ld.d {r3}, {s}, 248",
            "st.d {r0}, {d}, 224",
            "st.d {r1}, {d}, 232",
            "st.d {r2}, {d}, 240",
            "st.d {r3}, {d}, 248",
            "addi.d {s}, {s}, 256",
            "addi.d {d}, {d}, 256",
            "bltu {d}, {end}, 1b",
            s = inout(reg) src => _,
            d = inout(reg) dst => _,
            end = in(reg) end,
            r0 = out(reg) _,
            r1 = out(reg) _,
            r2 = out(reg) _,
            r3 = out(reg) _,
            options(nostack),
        );
    }
}

#[cfg(target_arch = "loongarch64")]
#[inline(always)]
unsafe fn copy_aligned_128(src: *const u8, dst: *mut u8, bulk: usize) {
    debug_assert!(bulk != 0 && bulk % 128 == 0);
    // SAFETY: caller guarantees non-overlapping ranges of `bulk` bytes; LA64
    // natively supports both aligned and unaligned `ld.d`/`st.d`.
    let end = unsafe { dst.add(bulk) };
    unsafe {
        core::arch::asm!(
            "1:",
            "ld.d {r0}, {s}, 0",
            "ld.d {r1}, {s}, 8",
            "ld.d {r2}, {s}, 16",
            "ld.d {r3}, {s}, 24",
            "st.d {r0}, {d}, 0",
            "st.d {r1}, {d}, 8",
            "st.d {r2}, {d}, 16",
            "st.d {r3}, {d}, 24",
            "ld.d {r0}, {s}, 32",
            "ld.d {r1}, {s}, 40",
            "ld.d {r2}, {s}, 48",
            "ld.d {r3}, {s}, 56",
            "st.d {r0}, {d}, 32",
            "st.d {r1}, {d}, 40",
            "st.d {r2}, {d}, 48",
            "st.d {r3}, {d}, 56",
            "ld.d {r0}, {s}, 64",
            "ld.d {r1}, {s}, 72",
            "ld.d {r2}, {s}, 80",
            "ld.d {r3}, {s}, 88",
            "st.d {r0}, {d}, 64",
            "st.d {r1}, {d}, 72",
            "st.d {r2}, {d}, 80",
            "st.d {r3}, {d}, 88",
            "ld.d {r0}, {s}, 96",
            "ld.d {r1}, {s}, 104",
            "ld.d {r2}, {s}, 112",
            "ld.d {r3}, {s}, 120",
            "st.d {r0}, {d}, 96",
            "st.d {r1}, {d}, 104",
            "st.d {r2}, {d}, 112",
            "st.d {r3}, {d}, 120",
            "addi.d {s}, {s}, 128",
            "addi.d {d}, {d}, 128",
            "bltu {d}, {end}, 1b",
            s = inout(reg) src => _,
            d = inout(reg) dst => _,
            end = in(reg) end,
            r0 = out(reg) _,
            r1 = out(reg) _,
            r2 = out(reg) _,
            r3 = out(reg) _,
            options(nostack),
        );
    }
}

#[cfg(target_arch = "loongarch64")]
#[inline(always)]
unsafe fn zero_aligned_256(dst: *mut u8, bulk: usize) {
    debug_assert!(bulk != 0 && bulk % 256 == 0);
    // SAFETY: caller guarantees 8-byte aligned writable range of `bulk` bytes.
    let end = unsafe { dst.add(bulk) };
    unsafe {
        core::arch::asm!(
            "1:",
            "st.d $zero, {d}, 0",
            "st.d $zero, {d}, 8",
            "st.d $zero, {d}, 16",
            "st.d $zero, {d}, 24",
            "st.d $zero, {d}, 32",
            "st.d $zero, {d}, 40",
            "st.d $zero, {d}, 48",
            "st.d $zero, {d}, 56",
            "st.d $zero, {d}, 64",
            "st.d $zero, {d}, 72",
            "st.d $zero, {d}, 80",
            "st.d $zero, {d}, 88",
            "st.d $zero, {d}, 96",
            "st.d $zero, {d}, 104",
            "st.d $zero, {d}, 112",
            "st.d $zero, {d}, 120",
            "st.d $zero, {d}, 128",
            "st.d $zero, {d}, 136",
            "st.d $zero, {d}, 144",
            "st.d $zero, {d}, 152",
            "st.d $zero, {d}, 160",
            "st.d $zero, {d}, 168",
            "st.d $zero, {d}, 176",
            "st.d $zero, {d}, 184",
            "st.d $zero, {d}, 192",
            "st.d $zero, {d}, 200",
            "st.d $zero, {d}, 208",
            "st.d $zero, {d}, 216",
            "st.d $zero, {d}, 224",
            "st.d $zero, {d}, 232",
            "st.d $zero, {d}, 240",
            "st.d $zero, {d}, 248",
            "addi.d {d}, {d}, 256",
            "bltu {d}, {end}, 1b",
            d = inout(reg) dst => _,
            end = in(reg) end,
            options(nostack),
        );
    }
}

#[cfg(target_arch = "loongarch64")]
#[inline(always)]
unsafe fn zero_aligned_128(dst: *mut u8, bulk: usize) {
    debug_assert!(bulk != 0 && bulk % 128 == 0);
    // SAFETY: caller guarantees 8-byte aligned writable range of `bulk` bytes.
    let end = unsafe { dst.add(bulk) };
    unsafe {
        core::arch::asm!(
            "1:",
            "st.d $zero, {d}, 0",
            "st.d $zero, {d}, 8",
            "st.d $zero, {d}, 16",
            "st.d $zero, {d}, 24",
            "st.d $zero, {d}, 32",
            "st.d $zero, {d}, 40",
            "st.d $zero, {d}, 48",
            "st.d $zero, {d}, 56",
            "st.d $zero, {d}, 64",
            "st.d $zero, {d}, 72",
            "st.d $zero, {d}, 80",
            "st.d $zero, {d}, 88",
            "st.d $zero, {d}, 96",
            "st.d $zero, {d}, 104",
            "st.d $zero, {d}, 112",
            "st.d $zero, {d}, 120",
            "addi.d {d}, {d}, 128",
            "bltu {d}, {end}, 1b",
            d = inout(reg) dst => _,
            end = in(reg) end,
            options(nostack),
        );
    }
}

/// Zero `count` bytes of mapped physical RAM.
///
/// # Safety
/// `ram` must vouch for RAM that is mapped through `phys_to_virt`,
/// `address` must address that RAM, and the caller must exclusively own the
/// whole range.
pub unsafe fn zero_identity(ram: &IdentityRam, address: PhysAddr, count: usize) {
    let _ = ram;
    // SAFETY: the caller guarantees writable, exclusively owned mapped RAM
    // for the whole range.
    unsafe { fast_zero_bytes(phys_to_virt(address) as *mut u8, count) };
}

/// Copy `source` into mapped physical RAM.
///
/// # Safety
/// `ram` must vouch for RAM that is mapped through `phys_to_virt`,
/// `destination` must address that RAM, the caller must exclusively own that
/// range, and the two ranges must not overlap.
pub unsafe fn copy_to_identity(ram: &IdentityRam, destination: PhysAddr, source: &[u8]) {
    let _ = ram;
    // SAFETY: the caller guarantees a writable, exclusively owned destination
    // that does not overlap the source.
    unsafe {
        fast_copy_nonoverlapping(
            source.as_ptr(),
            phys_to_virt(destination) as *mut u8,
            source.len(),
        )
    };
}

/// Copy `destination.len()` bytes out of mapped physical RAM.
///
/// # Safety
/// `ram` must vouch for RAM that is mapped through `phys_to_virt`, `source`
/// must address that RAM, and the range must not be modified concurrently by a
/// device or another CPU.
pub unsafe fn copy_from_identity(ram: &IdentityRam, source: PhysAddr, destination: &mut [u8]) {
    let _ = ram;
    // SAFETY: the caller guarantees readable mapped RAM for the whole range;
    // the copy keeps the two ranges disjoint.
    unsafe {
        fast_copy_nonoverlapping(
            phys_to_virt(source) as *const u8,
            destination.as_mut_ptr(),
            destination.len(),
        )
    };
}

/// Copy between disjoint owned frames in the controlled physical view.
///
/// # Safety
/// Both whole ranges must be live mapped RAM; destination is exclusively owned,
/// source is frozen, and the ranges must not overlap.
pub unsafe fn copy_identity(
    ram: &IdentityRam,
    source: PhysAddr,
    destination: PhysAddr,
    length: usize,
) {
    let _ = ram;
    // SAFETY: the caller proves ownership, initialization, mapping, length
    // and non-overlap. No user virtual pointer is dereferenced here.
    unsafe {
        fast_copy_nonoverlapping(
            phys_to_virt(source) as *const u8,
            phys_to_virt(destination) as *mut u8,
            length,
        )
    };
}

/// Temporarily view `length` initialized bytes of mapped physical RAM through
/// the controlled direct-map window without escaping the reference.
///
/// # Safety
/// `ram` must vouch for RAM mapped through `phys_to_virt`, the range must be
/// initialized, live, and not mutated concurrently during `f`.
pub unsafe fn with_identity_slice<R>(
    ram: &IdentityRam,
    source: PhysAddr,
    length: usize,
    f: impl FnOnce(&[u8]) -> R,
) -> R {
    let _ = ram;
    // SAFETY: caller proves live, initialized, non-mutated direct-mapped RAM.
    let slice = unsafe { core::slice::from_raw_parts(phys_to_virt(source) as *const u8, length) };
    f(slice)
}

/// Temporarily view `length` initialized bytes of exclusively owned mapped
/// physical RAM as mutable without escaping the reference.
///
/// # Safety
/// `ram` must vouch for RAM mapped through `phys_to_virt`, the range must be
/// initialized, live, exclusively owned, and disjoint from any memory `f`
/// aliases (e.g., never pass a `UserFrame::Shared` file page into filesystem I/O).
pub unsafe fn with_identity_slice_mut<R>(
    ram: &IdentityRam,
    destination: PhysAddr,
    length: usize,
    f: impl FnOnce(&mut [u8]) -> R,
) -> R {
    let _ = ram;
    // SAFETY: caller proves exclusively owned, initialized, non-aliased RAM.
    let slice =
        unsafe { core::slice::from_raw_parts_mut(phys_to_virt(destination) as *mut u8, length) };
    f(slice)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_copy_and_zero_handle_all_alignments_and_lengths() {
        let mut src = [0u8; 600];
        for (i, b) in src.iter_mut().enumerate() {
            *b = ((i * 73 + 19) & 0xff) as u8;
        }
        let mut dst = [0xAAu8; 600];
        for s_off in 0..8 {
            for d_off in 0..8 {
                for &len in &[0, 1, 7, 8, 15, 63, 64, 65, 127, 128, 129, 255, 256, 513] {
                    dst.fill(0xAA);
                    fast_copy_slice(&mut dst[d_off..d_off + len], &src[s_off..s_off + len]);
                    assert_eq!(&dst[d_off..d_off + len], &src[s_off..s_off + len]);
                    assert!(dst[..d_off].iter().all(|&b| b == 0xAA));
                    assert!(dst[d_off + len..].iter().all(|&b| b == 0xAA));
                    if s_off != d_off && len >= 16 {
                        dst.fill(0xCC);
                        // SAFETY: disjoint slices inside `src`/`dst`, `len >= 16`, non-coaligned.
                        unsafe {
                            copy_unaligned_shift_64(
                                src.as_ptr().add(s_off),
                                dst.as_mut_ptr().add(d_off),
                                len,
                            );
                        }
                        assert_eq!(&dst[d_off..d_off + len], &src[s_off..s_off + len]);
                        assert!(dst[..d_off].iter().all(|&b| b == 0xCC));
                        assert!(dst[d_off + len..].iter().all(|&b| b == 0xCC));
                    }
                }
            }
        }
        for d_off in 0..8 {
            for &len in &[0, 1, 7, 63, 64, 127, 128, 129, 257, 512] {
                dst.fill(0x55);
                // SAFETY: valid writable sub-slice inside `dst`.
                unsafe { fast_zero_bytes(dst.as_mut_ptr().add(d_off), len) };
                assert!(dst[d_off..d_off + len].iter().all(|&b| b == 0));
                assert!(dst[..d_off].iter().all(|&b| b == 0x55));
                assert!(dst[d_off + len..].iter().all(|&b| b == 0x55));
            }
        }
    }

    #[test]
    fn fast_shift_left_aligned_preserves_overlapping_tail() {
        let mut words = [0u64; 128];
        for (i, w) in words.iter_mut().enumerate() {
            *w = 0x1000_0000_0000_0000u64 + (i as u64) * 0x0102_0304_0506_0709;
        }
        for gap_words in [4usize, 5, 8, 16, 33] {
            for len_words in [0usize, 1, 7, 8, 16, 32, 64, 90] {
                if gap_words + len_words > words.len() {
                    continue;
                }
                let mut buf = words;
                let expected = buf[gap_words..gap_words + len_words].to_vec();
                let dst = buf.as_mut_ptr().cast::<u8>();
                let src = unsafe { dst.add(gap_words * 8) as *const u8 };
                // SAFETY: 8-byte aligned, `src - dst >= 32`, `len % 8 == 0`, in-bounds.
                unsafe { fast_shift_left_aligned(dst, src, len_words * 8) };
                assert_eq!(&buf[..len_words], expected.as_slice());
            }
        }
    }
}
