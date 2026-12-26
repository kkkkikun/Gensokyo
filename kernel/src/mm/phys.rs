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
#[cfg(target_arch = "riscv64")]
use core::sync::atomic::{AtomicBool, Ordering};
#[cfg(target_arch = "loongarch64")]
use core::sync::atomic::{AtomicU8, Ordering};

/// Runtime-discovered RV64 `Zicboz` (`cbo.zero`, 64-byte block) capability,
/// enabled at boot only after confirming DTB `riscv,cboz-block-size == 64` and
/// passing a live sentinel self-test.
#[cfg(target_arch = "riscv64")]
#[no_mangle]
pub static RISCV64_CBOZ_64: AtomicBool = AtomicBool::new(false);

/// Runtime-discovered RV64 `Zbb` (`orc.b`, etc.) capability, enabled at boot
/// only after confirming every CPU node in the DTB advertises `zbb` and passing
/// a live `orc.b` sentinel self-test.
#[cfg(target_arch = "riscv64")]
pub static RISCV64_ZBB_READY: AtomicBool = AtomicBool::new(false);

/// Runtime-discovered LA64 `LASX` (256-bit `xvld`/`xvst`/`xvxor.v`) capability,
/// enabled at boot only after confirming `cpucfg(2)` advertises `FP | LSX | LASX`
/// and passing a live sentinel self-test. Exported for `trap.S` pure-asm loops.
#[cfg(target_arch = "loongarch64")]
#[no_mangle]
pub static LOONGARCH64_LASX_ENABLED: AtomicU8 = AtomicU8::new(0);

/// Probe and verify RV64 `Zicboz` (`cbo.zero` with 64-byte block size) from DTB
/// `riscv,cboz-block-size`. Leaves scalar `sd` zeroing active if absent or != 64.
#[cfg(target_arch = "riscv64")]
pub fn init_riscv64_cboz(block_size: Option<u32>) -> bool {
    if block_size != Some(64) {
        return false;
    }
    #[repr(C, align(64))]
    struct AlignedBuf([u8; 192]);
    let mut buf = AlignedBuf([0xA5; 192]);
    let mid = unsafe { buf.0.as_mut_ptr().add(64) };
    // SAFETY: `mid` is 64-byte aligned inside `buf` with 64-byte guards on both
    // sides; DTB reported `riscv,cboz-block-size = 64` and OpenSBI enables
    // `menvcfg.CBZE` on Zicboz harts.
    unsafe {
        core::arch::asm!(
            ".option push",
            ".option arch, +zicboz",
            "cbo.zero 0({d})",
            ".option pop",
            d = in(reg) mid,
            options(nostack),
        );
    }
    let ok = buf.0[..64].iter().all(|&b| b == 0xA5)
        && buf.0[64..128].iter().all(|&b| b == 0)
        && buf.0[128..].iter().all(|&b| b == 0xA5);
    assert!(ok, "Zicboz cbo.zero 64-byte self-test failed");
    RISCV64_CBOZ_64.store(true, Ordering::Relaxed);
    true
}

/// Probe and verify RV64 `Zbb` (`orc.b`) from DTB ISA properties. Leaves
/// scalar word scanning active if absent.
#[cfg(target_arch = "riscv64")]
pub fn init_riscv64_zbb(advertised: bool) -> bool {
    if !advertised {
        return false;
    }
    let test_in: u64 = 0x00_ff_01_00_80_7f_00_01;
    let test_out: u64;
    let zero_out: u64;
    // SAFETY: DTB advertised `zbb` consistently across CPU nodes; `orc.b` is a
    // pure GPR-to-GPR instruction with no memory or CSR side effects.
    unsafe {
        core::arch::asm!(
            ".option push",
            ".option arch, +zbb",
            "orc.b {out}, {inp}",
            "orc.b {zout}, zero",
            ".option pop",
            inp = in(reg) test_in,
            out = lateout(reg) test_out,
            zout = lateout(reg) zero_out,
            options(pure, nomem, nostack),
        );
    }
    assert_eq!(
        test_out, 0x00_ff_ff_00_ff_ff_00_ff,
        "RV64 Zbb orc.b self-test failed"
    );
    assert_eq!(zero_out, 0, "RV64 Zbb orc.b zero self-test failed");
    RISCV64_ZBB_READY.store(true, Ordering::Relaxed);
    true
}

/// Probe and verify LA64 `LASX` (256-bit SIMD) via `cpucfg(2)` (`FP | LSX | LASX`),
/// enabling hardware-accelerated zero/copy kernels while preserving user `$f0`
/// and `EUEN` across every trap.
#[cfg(target_arch = "loongarch64")]
pub fn init_loongarch64_lasx() -> bool {
    let cfg2: u32;
    // SAFETY: `cpucfg` reads read-only processor capability word 2 without side effects.
    unsafe {
        core::arch::asm!(
            "cpucfg {out}, {idx}",
            idx = in(reg) 2u32,
            out = lateout(reg) cfg2,
            options(nomem, nostack, preserves_flags),
        );
    }
    const FP_LSX_LASX: u32 = (1 << 0) | (1 << 6) | (1 << 7);
    if (cfg2 & FP_LSX_LASX) != FP_LSX_LASX {
        return false;
    }
    let mut zbuf = [0xA5u8; 192];
    let mut sbuf = [0u8; 96];
    let mut dbuf = [0x5Au8; 192];
    for (i, b) in sbuf.iter_mut().enumerate() {
        *b = (i as u8).wrapping_mul(37).wrapping_add(11);
    }
    // SAFETY: sole boot hart before user mode; exercises `xvld`/`xvst`/`xvxor.v`
    // on unaligned offsets (+3) and verifies exact bounds + `EUEN == 0` on exit.
    unsafe {
        let mut euen_after: usize;
        core::arch::asm!(
            "csrrd {euen}, 0x2",
            "li.d {tmp}, 7",
            "csrwr {tmp}, 0x2",
            "xvxor.v $xr0, $xr0, $xr0",
            "xvst $xr0, {z}, 0",
            "xvst $xr0, {z}, 32",
            "xvld $xr0, {s}, 0",
            "xvst $xr0, {d}, 0",
            "xvld $xr0, {s}, 32",
            "xvst $xr0, {d}, 32",
            "csrwr {euen}, 0x2",
            "csrrd {euen_after}, 0x2",
            z = in(reg) zbuf.as_mut_ptr().add(64),
            s = in(reg) sbuf.as_ptr().add(3),
            d = in(reg) dbuf.as_mut_ptr().add(67),
            euen = out(reg) _,
            tmp = out(reg) _,
            euen_after = out(reg) euen_after,
            options(nostack),
        );
        assert_eq!(euen_after, 0, "LASX self-test left EUEN non-zero");
    }
    assert!(
        zbuf[..64].iter().all(|&b| b == 0xA5)
            && zbuf[64..128].iter().all(|&b| b == 0)
            && zbuf[128..].iter().all(|&b| b == 0xA5),
        "LASX zero self-test failed"
    );
    assert!(
        dbuf[..67].iter().all(|&b| b == 0x5A)
            && dbuf[67..131] == sbuf[3..67]
            && dbuf[131..].iter().all(|&b| b == 0x5A),
        "LASX copy self-test failed"
    );
    LOONGARCH64_LASX_ENABLED.store(1, Ordering::Relaxed);
    // Verify the LASX fill, u64/strided-i32 reduction, and 32-lane byte scan
    // helpers against reference scalar values on live hardware before user mode.
    {
        #[repr(C, align(32))]
        struct Aligned32([u8; 384]);
        let mut fbuf = Aligned32([0x11; 384]);
        // SAFETY: valid writable sub-slice inside `fbuf`.
        unsafe { fill_bytes_fast(fbuf.0.as_mut_ptr().add(32), 296, 0x5C) };
        assert!(
            fbuf.0[..32].iter().all(|&b| b == 0x11)
                && fbuf.0[32..328].iter().all(|&b| b == 0x5C)
                && fbuf.0[328..].iter().all(|&b| b == 0x11),
            "LASX fill_bytes_fast self-test failed"
        );
        let mut wbuf = [0u64; 40];
        let mut expected_u64 = 0u64;
        for (i, slot) in wbuf.iter_mut().enumerate() {
            let v = 0x0102_0304_0506_0708u64
                .wrapping_mul((i + 1) as u64)
                .wrapping_add(0x9e37_79b9_7f4a_7c15);
            *slot = v;
            expected_u64 = expected_u64.wrapping_add(v);
        }
        // SAFETY: 8-byte aligned slice of 40 u64 words (320 bytes).
        let got_u64 = unsafe { sum_u64_fast(wbuf.as_ptr().cast::<u8>(), wbuf.len() * 8) };
        assert_eq!(got_u64, expected_u64, "LASX sum_u64_fast self-test failed");

        let mut ibuf = [0i32; 80]; // 320 bytes = 20 strided-16 i32 elements
        let mut expected_i32 = 0i32;
        for (i, slot) in ibuf.iter_mut().enumerate() {
            *slot = ((i as i32).wrapping_mul(1_000_003)).wrapping_sub(777);
            if i % 4 == 0 {
                expected_i32 = expected_i32.wrapping_add(*slot);
            }
        }
        // SAFETY: 4-byte aligned slice of 320 bytes (multiple of 16).
        let got_i32 = unsafe { sum_strided16_i32_fast(ibuf.as_ptr().cast::<u8>(), ibuf.len() * 4) };
        assert_eq!(
            got_i32, expected_i32,
            "LASX sum_strided16_i32_fast self-test failed"
        );

        let mut scan_buf = Aligned32([b'a'; 384]);
        // Test every byte lane across a full 128-byte LASX unroll window.
        for lane in [0usize, 7, 8, 15, 16, 23, 31, 63, 96, 127, 135, 255, 319] {
            scan_buf.0.fill(b'a');
            scan_buf.0[lane] = 0;
            // SAFETY: 8-byte aligned 320-byte readable slice.
            let pos_z = unsafe { scan_words_fast(scan_buf.0.as_ptr(), 320, ScanMode::Zero) };
            assert_eq!(pos_z, lane & !7, "LASX scan Zero failed at lane {lane}");

            scan_buf.0[lane] = b'Z';
            // SAFETY: 8-byte aligned 320-byte readable slice.
            let pos_zc =
                unsafe { scan_words_fast(scan_buf.0.as_ptr(), 320, ScanMode::ZeroOrByte(b'Z')) };
            assert_eq!(
                pos_zc,
                lane & !7,
                "LASX scan ZeroOrByte failed at lane {lane}"
            );
            // SAFETY: 8-byte aligned 320-byte readable slice.
            let pos_only =
                unsafe { scan_words_fast(scan_buf.0.as_ptr(), 320, ScanMode::OnlyByte(b'Z')) };
            assert_eq!(
                pos_only,
                lane & !7,
                "LASX scan OnlyByte failed at lane {lane}"
            );
        }
    }
    true
}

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

/// Fast inline byte-slice equality avoiding `compiler_builtins::memcmp`'s
/// byte-at-a-time loop on hot pathname and filename comparisons (`lat_fs`).
/// Uses 64-bit word loads whenever both pointers are 8-byte aligned (or always
/// on LoongArch64, which supports unaligned `ld.d` in hardware).
#[inline(always)]
pub fn fast_eq_bytes(a: &[u8], b: &[u8]) -> bool {
    let mut rem = a.len();
    if rem != b.len() {
        return false;
    }
    let mut pa = a.as_ptr();
    let mut pb = b.as_ptr();
    // SAFETY: `pa` and `pb` are valid for reads of `rem` bytes.
    unsafe {
        #[cfg(target_arch = "loongarch64")]
        {
            while rem >= 8 {
                if (pa as *const u64).read_unaligned() != (pb as *const u64).read_unaligned() {
                    return false;
                }
                pa = pa.add(8);
                pb = pb.add(8);
                rem -= 8;
            }
        }
        #[cfg(not(target_arch = "loongarch64"))]
        {
            let align = (pa as usize) | (pb as usize);
            if (align & 7) == 0 {
                while rem >= 8 {
                    if *(pa as *const u64) != *(pb as *const u64) {
                        return false;
                    }
                    pa = pa.add(8);
                    pb = pb.add(8);
                    rem -= 8;
                }
            } else if (align & 3) == 0 {
                while rem >= 4 {
                    if *(pa as *const u32) != *(pb as *const u32) {
                        return false;
                    }
                    pa = pa.add(4);
                    pb = pb.add(4);
                    rem -= 4;
                }
            }
        }
        while rem > 0 {
            if *pa != *pb {
                return false;
            }
            pa = pa.add(1);
            pb = pb.add(1);
            rem -= 1;
        }
    }
    true
}

/// Straight-line 256-byte (32 × `usize`) register-file copy for `TrapFrame`
/// and `UserContext` context switches (`lat_ctx`, `lat_pipe`, `futex`, and
/// trap unwinds), avoiding `compiler_builtins::mem::memcpy`'s unrolled-1x
/// 8-byte loop (~200 insns -> 64 insns, zero frame / zero loop overhead).
///
/// # Safety
/// `src` and `dst` must be 8-byte aligned, non-overlapping pointers valid for
/// reads and writes of 32 `usize` words (256 bytes) respectively.
#[inline(never)]
pub unsafe fn copy_regs_256(src: *const usize, dst: *mut usize) {
    #[cfg(target_arch = "riscv64")]
    // SAFETY: caller guarantees 8-byte aligned, non-overlapping 256-byte buffers.
    unsafe {
        core::arch::asm!(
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
            s = in(reg) src,
            d = in(reg) dst,
            r0 = out(reg) _,
            r1 = out(reg) _,
            r2 = out(reg) _,
            r3 = out(reg) _,
            options(nostack),
        );
    }
    #[cfg(target_arch = "loongarch64")]
    // SAFETY: caller guarantees 8-byte aligned, non-overlapping 256-byte buffers.
    // When `LOONGARCH64_LASX_ENABLED == 1`, copies 8 × 32B via `$xr0` while
    // saving/restoring user `$f0` via `movfr2gr.d`/`movgr2fr.d` iff `EUEN != 0`.
    unsafe {
        if LOONGARCH64_LASX_ENABLED.load(Ordering::Relaxed) != 0 {
            core::arch::asm!(
                "csrrd {euen}, 0x2",
                "li.d {tmp}, 7",
                "csrwr {tmp}, 0x2",
                "beqz {euen}, 1f",
                "movfr2gr.d {save}, $f0",
                "1:",
                "xvld $xr0, {s}, 0",
                "xvst $xr0, {d}, 0",
                "xvld $xr0, {s}, 32",
                "xvst $xr0, {d}, 32",
                "xvld $xr0, {s}, 64",
                "xvst $xr0, {d}, 64",
                "xvld $xr0, {s}, 96",
                "xvst $xr0, {d}, 96",
                "xvld $xr0, {s}, 128",
                "xvst $xr0, {d}, 128",
                "xvld $xr0, {s}, 160",
                "xvst $xr0, {d}, 160",
                "xvld $xr0, {s}, 192",
                "xvst $xr0, {d}, 192",
                "xvld $xr0, {s}, 224",
                "xvst $xr0, {d}, 224",
                "beqz {euen}, 2f",
                "movgr2fr.d $f0, {save}",
                "2:",
                "csrwr {euen}, 0x2",
                s = in(reg) src,
                d = in(reg) dst,
                euen = out(reg) _,
                tmp = out(reg) _,
                save = out(reg) _,
                options(nostack),
            );
            return;
        }
        core::arch::asm!(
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
            s = in(reg) src,
            d = in(reg) dst,
            r0 = out(reg) _,
            r1 = out(reg) _,
            r2 = out(reg) _,
            r3 = out(reg) _,
            options(nostack),
        );
    }
    #[cfg(not(any(target_arch = "riscv64", target_arch = "loongarch64")))]
    // SAFETY: caller guarantees valid non-overlapping 32-word slices.
    unsafe {
        core::ptr::copy_nonoverlapping(src, dst, 32);
    }
}

/// Fast straight-line 256-byte (32 × `u64`) all-zero check for inactive
/// scalar FP register images during in-trap `rt_sigreturn`, avoiding reads
/// from a separate `ZERO_FREGISTERS` buffer and inner branches.
///
/// # Safety
/// `src` must be 8-byte aligned and valid for reads of 32 `u64` values (256 B).
#[inline(never)]
pub unsafe fn is_zero_256_aligned(src: *const u64) -> bool {
    #[cfg(target_arch = "riscv64")]
    // SAFETY: caller guarantees 8-byte aligned readable 256-byte buffer.
    unsafe {
        let acc: usize;
        core::arch::asm!(
            "ld {a0}, 0({s})",
            "ld {a1}, 8({s})",
            "ld {a2}, 16({s})",
            "ld {a3}, 24({s})",
            "ld {t}, 32({s})",  "or {a0}, {a0}, {t}",
            "ld {t}, 40({s})",  "or {a1}, {a1}, {t}",
            "ld {t}, 48({s})",  "or {a2}, {a2}, {t}",
            "ld {t}, 56({s})",  "or {a3}, {a3}, {t}",
            "ld {t}, 64({s})",  "or {a0}, {a0}, {t}",
            "ld {t}, 72({s})",  "or {a1}, {a1}, {t}",
            "ld {t}, 80({s})",  "or {a2}, {a2}, {t}",
            "ld {t}, 88({s})",  "or {a3}, {a3}, {t}",
            "ld {t}, 96({s})",  "or {a0}, {a0}, {t}",
            "ld {t}, 104({s})", "or {a1}, {a1}, {t}",
            "ld {t}, 112({s})", "or {a2}, {a2}, {t}",
            "ld {t}, 120({s})", "or {a3}, {a3}, {t}",
            "ld {t}, 128({s})", "or {a0}, {a0}, {t}",
            "ld {t}, 136({s})", "or {a1}, {a1}, {t}",
            "ld {t}, 144({s})", "or {a2}, {a2}, {t}",
            "ld {t}, 152({s})", "or {a3}, {a3}, {t}",
            "ld {t}, 160({s})", "or {a0}, {a0}, {t}",
            "ld {t}, 168({s})", "or {a1}, {a1}, {t}",
            "ld {t}, 176({s})", "or {a2}, {a2}, {t}",
            "ld {t}, 184({s})", "or {a3}, {a3}, {t}",
            "ld {t}, 192({s})", "or {a0}, {a0}, {t}",
            "ld {t}, 200({s})", "or {a1}, {a1}, {t}",
            "ld {t}, 208({s})", "or {a2}, {a2}, {t}",
            "ld {t}, 216({s})", "or {a3}, {a3}, {t}",
            "ld {t}, 224({s})", "or {a0}, {a0}, {t}",
            "ld {t}, 232({s})", "or {a1}, {a1}, {t}",
            "ld {t}, 240({s})", "or {a2}, {a2}, {t}",
            "ld {t}, 248({s})", "or {a3}, {a3}, {t}",
            "or {a0}, {a0}, {a1}",
            "or {a2}, {a2}, {a3}",
            "or {a0}, {a0}, {a2}",
            s = in(reg) src,
            a0 = out(reg) acc,
            a1 = out(reg) _,
            a2 = out(reg) _,
            a3 = out(reg) _,
            t = out(reg) _,
            options(nostack, readonly),
        );
        acc == 0
    }
    #[cfg(target_arch = "loongarch64")]
    // SAFETY: caller guarantees 8-byte aligned readable 256-byte buffer.
    // When `LOONGARCH64_LASX_ENABLED == 1`, ORs all 8 × 32B chunks via
    // `$xr0`/`$xr1` and extracts lanes via `xvpickve2gr.d` without touching
    // any `$fcc` register, saving/restoring `$f0`/`$f1` iff `EUEN != 0`.
    unsafe {
        if LOONGARCH64_LASX_ENABLED.load(Ordering::Relaxed) != 0 {
            let acc: usize;
            core::arch::asm!(
                "csrrd {euen}, 0x2",
                "li.d {t}, 7",
                "csrwr {t}, 0x2",
                "beqz {euen}, 1f",
                "movfr2gr.d {s0}, $f0",
                "movfr2gr.d {s1}, $f1",
                "1:",
                "xvld $xr0, {s}, 0",
                "xvld $xr1, {s}, 32",
                "xvor.v $xr0, $xr0, $xr1",
                "xvld $xr1, {s}, 64",
                "xvor.v $xr0, $xr0, $xr1",
                "xvld $xr1, {s}, 96",
                "xvor.v $xr0, $xr0, $xr1",
                "xvld $xr1, {s}, 128",
                "xvor.v $xr0, $xr0, $xr1",
                "xvld $xr1, {s}, 160",
                "xvor.v $xr0, $xr0, $xr1",
                "xvld $xr1, {s}, 192",
                "xvor.v $xr0, $xr0, $xr1",
                "xvld $xr1, {s}, 224",
                "xvor.v $xr0, $xr0, $xr1",
                "xvpickve2gr.d {a0}, $xr0, 0",
                "xvpickve2gr.d {a1}, $xr0, 1",
                "xvpickve2gr.d {a2}, $xr0, 2",
                "xvpickve2gr.d {a3}, $xr0, 3",
                "or {a0}, {a0}, {a1}",
                "or {a2}, {a2}, {a3}",
                "or {a0}, {a0}, {a2}",
                "beqz {euen}, 2f",
                "movgr2fr.d $f0, {s0}",
                "movgr2fr.d $f1, {s1}",
                "2:",
                "csrwr {euen}, 0x2",
                s = in(reg) src,
                a0 = out(reg) acc,
                a1 = out(reg) _,
                a2 = out(reg) _,
                a3 = out(reg) _,
                t = out(reg) _,
                euen = out(reg) _,
                s0 = out(reg) _,
                s1 = out(reg) _,
                options(nostack, readonly),
            );
            return acc == 0;
        }
        let acc: usize;
        core::arch::asm!(
            "ld.d {a0}, {s}, 0",
            "ld.d {a1}, {s}, 8",
            "ld.d {a2}, {s}, 16",
            "ld.d {a3}, {s}, 24",
            "ld.d {t}, {s}, 32",  "or {a0}, {a0}, {t}",
            "ld.d {t}, {s}, 40",  "or {a1}, {a1}, {t}",
            "ld.d {t}, {s}, 48",  "or {a2}, {a2}, {t}",
            "ld.d {t}, {s}, 56",  "or {a3}, {a3}, {t}",
            "ld.d {t}, {s}, 64",  "or {a0}, {a0}, {t}",
            "ld.d {t}, {s}, 72",  "or {a1}, {a1}, {t}",
            "ld.d {t}, {s}, 80",  "or {a2}, {a2}, {t}",
            "ld.d {t}, {s}, 88",  "or {a3}, {a3}, {t}",
            "ld.d {t}, {s}, 96",  "or {a0}, {a0}, {t}",
            "ld.d {t}, {s}, 104", "or {a1}, {a1}, {t}",
            "ld.d {t}, {s}, 112", "or {a2}, {a2}, {t}",
            "ld.d {t}, {s}, 120", "or {a3}, {a3}, {t}",
            "ld.d {t}, {s}, 128", "or {a0}, {a0}, {t}",
            "ld.d {t}, {s}, 136", "or {a1}, {a1}, {t}",
            "ld.d {t}, {s}, 144", "or {a2}, {a2}, {t}",
            "ld.d {t}, {s}, 152", "or {a3}, {a3}, {t}",
            "ld.d {t}, {s}, 160", "or {a0}, {a0}, {t}",
            "ld.d {t}, {s}, 168", "or {a1}, {a1}, {t}",
            "ld.d {t}, {s}, 176", "or {a2}, {a2}, {t}",
            "ld.d {t}, {s}, 184", "or {a3}, {a3}, {t}",
            "ld.d {t}, {s}, 192", "or {a0}, {a0}, {t}",
            "ld.d {t}, {s}, 200", "or {a1}, {a1}, {t}",
            "ld.d {t}, {s}, 208", "or {a2}, {a2}, {t}",
            "ld.d {t}, {s}, 216", "or {a3}, {a3}, {t}",
            "ld.d {t}, {s}, 224", "or {a0}, {a0}, {t}",
            "ld.d {t}, {s}, 232", "or {a1}, {a1}, {t}",
            "ld.d {t}, {s}, 240", "or {a2}, {a2}, {t}",
            "ld.d {t}, {s}, 248", "or {a3}, {a3}, {t}",
            "or {a0}, {a0}, {a1}",
            "or {a2}, {a2}, {a3}",
            "or {a0}, {a0}, {a2}",
            s = in(reg) src,
            a0 = out(reg) acc,
            a1 = out(reg) _,
            a2 = out(reg) _,
            a3 = out(reg) _,
            t = out(reg) _,
            options(nostack, readonly),
        );
        acc == 0
    }
    #[cfg(not(any(target_arch = "riscv64", target_arch = "loongarch64")))]
    {
        let mut acc = 0u64;
        for i in 0..32 {
            // SAFETY: caller guarantees valid readable 32-word buffer.
            acc |= unsafe { *src.add(i) };
        }
        acc == 0
    }
}

/// Fast branchless 256-byte (32 × `u64`) equality check for active scalar FP
/// register snapshots during in-trap `rt_sigreturn`:
/// - LA64 with boot-probed LASX: 8 × 32B `xvld`/`xvxor.v`/`xvor.v` + lane OR
///   (zero `$fcc` mutation, saves/restores `$f0..$f2` iff `EUEN != 0`).
/// - RV64 & scalar LA64: straight-line 4-way XOR/OR accumulator with zero
///   inner branches.
///
/// # Safety
/// Both `a` and `b` must be 8-byte aligned and valid for reads of 32 `u64` values (256 B).
#[inline(never)]
pub unsafe fn fp_regs_equal_256(a: *const u64, b: *const u64) -> bool {
    #[cfg(target_arch = "loongarch64")]
    // SAFETY: caller guarantees 8-byte aligned readable 256-byte buffers.
    unsafe {
        if LOONGARCH64_LASX_ENABLED.load(Ordering::Relaxed) != 0 {
            let acc: usize;
            core::arch::asm!(
                "csrrd {euen}, 0x2",
                "li.d {t}, 7",
                "csrwr {t}, 0x2",
                "beqz {euen}, 1f",
                "movfr2gr.d {s0}, $f0",
                "movfr2gr.d {s1}, $f1",
                "movfr2gr.d {s2}, $f2",
                "1:",
                "xvld $xr0, {a}, 0",   "xvld $xr1, {b}, 0",   "xvxor.v $xr0, $xr0, $xr1",
                "xvld $xr1, {a}, 32",  "xvld $xr2, {b}, 32",  "xvxor.v $xr1, $xr1, $xr2", "xvor.v $xr0, $xr0, $xr1",
                "xvld $xr1, {a}, 64",  "xvld $xr2, {b}, 64",  "xvxor.v $xr1, $xr1, $xr2", "xvor.v $xr0, $xr0, $xr1",
                "xvld $xr1, {a}, 96",  "xvld $xr2, {b}, 96",  "xvxor.v $xr1, $xr1, $xr2", "xvor.v $xr0, $xr0, $xr1",
                "xvld $xr1, {a}, 128", "xvld $xr2, {b}, 128", "xvxor.v $xr1, $xr1, $xr2", "xvor.v $xr0, $xr0, $xr1",
                "xvld $xr1, {a}, 160", "xvld $xr2, {b}, 160", "xvxor.v $xr1, $xr1, $xr2", "xvor.v $xr0, $xr0, $xr1",
                "xvld $xr1, {a}, 192", "xvld $xr2, {b}, 192", "xvxor.v $xr1, $xr1, $xr2", "xvor.v $xr0, $xr0, $xr1",
                "xvld $xr1, {a}, 224", "xvld $xr2, {b}, 224", "xvxor.v $xr1, $xr1, $xr2", "xvor.v $xr0, $xr0, $xr1",
                "xvpickve2gr.d {d0}, $xr0, 0",
                "xvpickve2gr.d {d1}, $xr0, 1",
                "xvpickve2gr.d {d2}, $xr0, 2",
                "xvpickve2gr.d {d3}, $xr0, 3",
                "or {d0}, {d0}, {d1}",
                "or {d2}, {d2}, {d3}",
                "or {d0}, {d0}, {d2}",
                "beqz {euen}, 2f",
                "movgr2fr.d $f0, {s0}",
                "movgr2fr.d $f1, {s1}",
                "movgr2fr.d $f2, {s2}",
                "2:",
                "csrwr {euen}, 0x2",
                a = in(reg) a,
                b = in(reg) b,
                d0 = out(reg) acc,
                d1 = out(reg) _,
                d2 = out(reg) _,
                d3 = out(reg) _,
                t = out(reg) _,
                euen = out(reg) _,
                s0 = out(reg) _,
                s1 = out(reg) _,
                s2 = out(reg) _,
                options(nostack, readonly),
            );
            return acc == 0;
        }
    }
    let mut acc0 = 0u64;
    let mut acc1 = 0u64;
    let mut i = 0usize;
    while i < 32 {
        // SAFETY: `a` and `b` each cover 32 aligned `u64` entries.
        unsafe {
            acc0 |= (*a.add(i) ^ *b.add(i)) | (*a.add(i + 1) ^ *b.add(i + 1));
            acc1 |= (*a.add(i + 2) ^ *b.add(i + 2)) | (*a.add(i + 3) ^ *b.add(i + 3));
        }
        i += 4;
    }
    (acc0 | acc1) == 0
}

#[cfg(target_arch = "riscv64")]
#[inline(always)]
unsafe fn zero_aligned8_cboz(mut d: *mut u8, mut rem: usize) {
    debug_assert!((d as usize).is_multiple_of(8));
    let head = (64usize.wrapping_sub(d as usize)) & 63;
    if head != 0 {
        let mut h = head.min(rem);
        while h >= 8 {
            // SAFETY: `d` is 8-byte aligned and `h <= rem`.
            unsafe {
                *(d as *mut u64) = 0;
                d = d.add(8);
            }
            h -= 8;
            rem -= 8;
        }
    }
    let bulk256 = rem & !255;
    if bulk256 != 0 {
        // SAFETY: `d` is 64-byte aligned with `bulk256` writable bytes (`% 256 == 0`).
        let end = unsafe { d.add(bulk256) };
        unsafe {
            core::arch::asm!(
                ".option push",
                ".option arch, +zicboz",
                "1:",
                "cbo.zero 0({d})",
                "addi {d}, {d}, 64",
                "cbo.zero 0({d})",
                "addi {d}, {d}, 64",
                "cbo.zero 0({d})",
                "addi {d}, {d}, 64",
                "cbo.zero 0({d})",
                "addi {d}, {d}, 64",
                "bltu {d}, {end}, 1b",
                ".option pop",
                d = inout(reg) d,
                end = in(reg) end,
                options(nostack),
            );
        }
        rem -= bulk256;
    }
    let bulk64 = rem & !63;
    if bulk64 != 0 {
        // SAFETY: `d` is 64-byte aligned with `bulk64` writable bytes (`% 64 == 0`).
        let end = unsafe { d.add(bulk64) };
        unsafe {
            core::arch::asm!(
                ".option push",
                ".option arch, +zicboz",
                "1:",
                "cbo.zero 0({d})",
                "addi {d}, {d}, 64",
                "bltu {d}, {end}, 1b",
                ".option pop",
                d = inout(reg) d,
                end = in(reg) end,
                options(nostack),
            );
        }
        rem -= bulk64;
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

/// Zero the non-GPR gaps of an inactive-FP Linux signal frame in a single
/// zero-frame leaf without tail loops:
/// - RV64 (`FRAME_SIZE = 1088`): `[0..304)` and `[560..1088)` (leaving
///   `[304..560)` for `copy_regs_256` + `cur_pc`).
/// - LA64 (`FRAME_SIZE = 880`): `[0..304)` and `[568..880)` (leaving
///   `[304..568)` for `cur_pc` + `copy_regs_256`).
///
/// # Safety
/// `dst` must be 8-byte aligned and valid for writes of `FRAME_SIZE` bytes
/// (`1088` on RV64, `880` on LA64).
#[inline(never)]
pub unsafe fn zero_signal_frame_inactive(dst: *mut u8) {
    #[cfg(target_arch = "riscv64")]
    // SAFETY: caller guarantees 8-byte aligned writable 1088-byte buffer.
    // When `dst` is 64-byte aligned (normal `enter_in_trap` frames) and
    // `RISCV64_CBOZ_64` is active, 14 straight-line `cbo.zero` instructions
    // clear `[0..320)` and `[512..1088)` (bytes `[304..320)` and `[512..560)`
    // are immediately overwritten by `copy_regs_256` + `cur_pc`).
    unsafe {
        if RISCV64_CBOZ_64.load(Ordering::Relaxed) {
            if (dst as usize).is_multiple_of(64) {
                core::arch::asm!(
                    ".option push",
                    ".option arch, +zicboz",
                    "cbo.zero 0({d})",
                    "addi {p}, {d}, 64",
                    "cbo.zero 0({p})",
                    "addi {p}, {d}, 128",
                    "cbo.zero 0({p})",
                    "addi {p}, {d}, 192",
                    "cbo.zero 0({p})",
                    "addi {p}, {d}, 256",
                    "cbo.zero 0({p})",
                    "addi {p}, {d}, 512",
                    "cbo.zero 0({p})",
                    "addi {p}, {d}, 576",
                    "cbo.zero 0({p})",
                    "addi {p}, {d}, 640",
                    "cbo.zero 0({p})",
                    "addi {p}, {d}, 704",
                    "cbo.zero 0({p})",
                    "addi {p}, {d}, 768",
                    "cbo.zero 0({p})",
                    "addi {p}, {d}, 832",
                    "cbo.zero 0({p})",
                    "addi {p}, {d}, 896",
                    "cbo.zero 0({p})",
                    "addi {p}, {d}, 960",
                    "cbo.zero 0({p})",
                    "addi {p}, {d}, 1024",
                    "cbo.zero 0({p})",
                    ".option pop",
                    d = in(reg) dst,
                    p = out(reg) _,
                    options(nostack),
                );
                return;
            }
            zero_aligned8_cboz(dst, 304);
            zero_aligned8_cboz(dst.add(560), 528);
            return;
        }
        zero_aligned_256(dst, 256);
        let p = dst.add(256).cast::<u64>();
        *p.add(0) = 0;
        *p.add(1) = 0;
        *p.add(2) = 0;
        *p.add(3) = 0;
        *p.add(4) = 0;
        *p.add(5) = 0;
        zero_aligned_256(dst.add(560), 512);
        let q = dst.add(1072).cast::<u64>();
        *q.add(0) = 0;
        *q.add(1) = 0;
    }
    #[cfg(target_arch = "loongarch64")]
    // SAFETY: caller guarantees 8-byte aligned writable 880-byte buffer.
    unsafe {
        if LOONGARCH64_LASX_ENABLED.load(Ordering::Relaxed) != 0 {
            core::arch::asm!(
                "csrrd {euen}, 0x2",
                "li.d {tmp}, 7",
                "csrwr {tmp}, 0x2",
                "beqz {euen}, 1f",
                "movfr2gr.d {save}, $f0",
                "1:",
                "xvxor.v $xr0, $xr0, $xr0",
                // `[0..304)`: 9 × 32B (288B) + 16B
                "xvst $xr0, {d}, 0",
                "xvst $xr0, {d}, 32",
                "xvst $xr0, {d}, 64",
                "xvst $xr0, {d}, 96",
                "xvst $xr0, {d}, 128",
                "xvst $xr0, {d}, 160",
                "xvst $xr0, {d}, 192",
                "xvst $xr0, {d}, 224",
                "xvst $xr0, {d}, 256",
                "st.d $zero, {d}, 288",
                "st.d $zero, {d}, 296",
                // `[568..880)`: 9 × 32B (288B) + 24B
                "xvst $xr0, {d}, 568",
                "xvst $xr0, {d}, 600",
                "xvst $xr0, {d}, 632",
                "xvst $xr0, {d}, 664",
                "xvst $xr0, {d}, 696",
                "xvst $xr0, {d}, 728",
                "xvst $xr0, {d}, 760",
                "xvst $xr0, {d}, 792",
                "xvst $xr0, {d}, 824",
                "st.d $zero, {d}, 856",
                "st.d $zero, {d}, 864",
                "st.d $zero, {d}, 872",
                "beqz {euen}, 2f",
                "movgr2fr.d $f0, {save}",
                "2:",
                "csrwr {euen}, 0x2",
                d = in(reg) dst,
                euen = out(reg) _,
                tmp = out(reg) _,
                save = out(reg) _,
                options(nostack),
            );
            return;
        }
        zero_aligned_256(dst, 256);
        let p = dst.add(256).cast::<u64>();
        *p.add(0) = 0;
        *p.add(1) = 0;
        *p.add(2) = 0;
        *p.add(3) = 0;
        *p.add(4) = 0;
        *p.add(5) = 0;
        zero_aligned_256(dst.add(568), 256);
        let q = dst.add(824).cast::<u64>();
        *q.add(0) = 0;
        *q.add(1) = 0;
        *q.add(2) = 0;
        *q.add(3) = 0;
        *q.add(4) = 0;
        *q.add(5) = 0;
        *q.add(6) = 0;
    }
    #[cfg(not(any(target_arch = "riscv64", target_arch = "loongarch64")))]
    // SAFETY: host test fallback zeroes 880 bytes.
    unsafe {
        core::ptr::write_bytes(dst, 0, 880);
    }
}

/// Fast active-FP signal-frame gap zeroing + register copy leaf:
/// - RV64: zeroes `[0..304)` and `[816..1088)` via 9 straight-line `cbo.zero`
///   and 2 stores when `dst` is 64B-aligned and `RISCV64_CBOZ_64` is active,
///   then copies GPRs `[304..560)` and FPRs `[560..816)`.
/// - LA64: under a SINGLE `CSR.EUEN` enable/restore pair when LASX is active,
///   zeroes `[0..304)`, `[568..592)`, `[848..880)` and copies GPRs `[312..568)`
///   and FPRs `[592..848)` at 256 bits (eliminating 4 calls & 2 `csrwr` exits).
///
/// # Safety
/// `dst` must be 8-byte aligned and writable for `FRAME_SIZE` bytes (`1088` RV64,
/// `880` LA64); `regs` and `fp` must be 8-byte aligned readable 256-byte buffers
/// disjoint from `dst`.
#[inline(never)]
pub unsafe fn fill_signal_frame_active_body(dst: *mut u8, regs: *const usize, fp: *const u64) {
    #[cfg(target_arch = "riscv64")]
    // SAFETY: caller guarantees aligned disjoint 1088B `dst` and 256B `regs`/`fp`.
    unsafe {
        if RISCV64_CBOZ_64.load(Ordering::Relaxed) && (dst as usize).is_multiple_of(64) {
            core::arch::asm!(
                ".option push",
                ".option arch, +zicboz",
                "cbo.zero 0({d})",
                "addi {p}, {d}, 64",
                "cbo.zero 0({p})",
                "addi {p}, {d}, 128",
                "cbo.zero 0({p})",
                "addi {p}, {d}, 192",
                "cbo.zero 0({p})",
                "addi {p}, {d}, 256",
                "cbo.zero 0({p})",
                "sd zero, 816({d})",
                "sd zero, 824({d})",
                "addi {p}, {d}, 832",
                "cbo.zero 0({p})",
                "addi {p}, {d}, 896",
                "cbo.zero 0({p})",
                "addi {p}, {d}, 960",
                "cbo.zero 0({p})",
                "addi {p}, {d}, 1024",
                "cbo.zero 0({p})",
                ".option pop",
                d = in(reg) dst,
                p = out(reg) _,
                options(nostack),
            );
        } else {
            fast_zero_bytes(dst, 304);
            fast_zero_bytes(dst.add(816), 1088 - 816);
        }
        copy_regs_256(regs, dst.add(304).cast::<usize>());
        copy_regs_256(fp.cast::<usize>(), dst.add(560).cast::<usize>());
    }
    #[cfg(target_arch = "loongarch64")]
    // SAFETY: caller guarantees aligned disjoint 880B `dst` and 256B `regs`/`fp`.
    unsafe {
        if LOONGARCH64_LASX_ENABLED.load(Ordering::Relaxed) != 0 {
            core::arch::asm!(
                "csrrd {euen}, 0x2",
                "li.d {tmp}, 7",
                "csrwr {tmp}, 0x2",
                "beqz {euen}, 1f",
                "movfr2gr.d {save}, $f0",
                "1:",
                "xvxor.v $xr0, $xr0, $xr0",
                // Zero `[0..304)`: 9 × 32B + 16B
                "xvst $xr0, {d}, 0",
                "xvst $xr0, {d}, 32",
                "xvst $xr0, {d}, 64",
                "xvst $xr0, {d}, 96",
                "xvst $xr0, {d}, 128",
                "xvst $xr0, {d}, 160",
                "xvst $xr0, {d}, 192",
                "xvst $xr0, {d}, 224",
                "xvst $xr0, {d}, 256",
                "st.d $zero, {d}, 288",
                "st.d $zero, {d}, 296",
                // Zero `[568..592)` (24B) and `[848..880)` (32B)
                "st.d $zero, {d}, 568",
                "st.d $zero, {d}, 576",
                "st.d $zero, {d}, 584",
                "xvst $xr0, {d}, 848",
                // Copy GPRs `[312..568)`
                "xvld $xr0, {r}, 0",   "xvst $xr0, {d}, 312",
                "xvld $xr0, {r}, 32",  "xvst $xr0, {d}, 344",
                "xvld $xr0, {r}, 64",  "xvst $xr0, {d}, 376",
                "xvld $xr0, {r}, 96",  "xvst $xr0, {d}, 408",
                "xvld $xr0, {r}, 128", "xvst $xr0, {d}, 440",
                "xvld $xr0, {r}, 160", "xvst $xr0, {d}, 472",
                "xvld $xr0, {r}, 192", "xvst $xr0, {d}, 504",
                "xvld $xr0, {r}, 224", "xvst $xr0, {d}, 536",
                // Copy FPRs `[592..848)`
                "xvld $xr0, {f}, 0",   "xvst $xr0, {d}, 592",
                "xvld $xr0, {f}, 32",  "xvst $xr0, {d}, 624",
                "xvld $xr0, {f}, 64",  "xvst $xr0, {d}, 656",
                "xvld $xr0, {f}, 96",  "xvst $xr0, {d}, 688",
                "xvld $xr0, {f}, 128", "xvst $xr0, {d}, 720",
                "xvld $xr0, {f}, 160", "xvst $xr0, {d}, 752",
                "xvld $xr0, {f}, 192", "xvst $xr0, {d}, 784",
                "xvld $xr0, {f}, 224", "xvst $xr0, {d}, 816",
                "beqz {euen}, 2f",
                "movgr2fr.d $f0, {save}",
                "2:",
                "csrwr {euen}, 0x2",
                d = in(reg) dst,
                r = in(reg) regs,
                f = in(reg) fp,
                euen = out(reg) _,
                tmp = out(reg) _,
                save = out(reg) _,
                options(nostack),
            );
            return;
        }
        fast_zero_bytes(dst, 304);
        copy_regs_256(regs, dst.add(312).cast::<usize>());
        fast_zero_bytes(dst.add(568), 24);
        copy_regs_256(fp.cast::<usize>(), dst.add(592).cast::<usize>());
        fast_zero_bytes(dst.add(848), 32);
    }
    #[cfg(not(any(target_arch = "riscv64", target_arch = "loongarch64")))]
    {
        let _ = (dst, regs, fp);
    }
}

/// Stream `n_pages` full 4 KiB source pages into `n_pages + 1` destination
/// pages starting at byte offset `off` (`0 < off < 4096`), eliminating per-page
/// `fast_copy_large` call overhead on mismatched-offset bulk pipe transfers
/// (`lmbench bw_pipe`: writer offset 0, reader offset 128).
///
/// # Safety
/// - `0 < off < 4096`.
/// - `src_bases` points to `n_pages` readable 4 KiB-aligned kernel direct-map
///   page bases (`PAGE_SIZE` readable bytes each).
/// - `dst_bases` points to `n_pages + 1` writable 4 KiB-aligned kernel
///   direct-map page bases covering `[dst_bases[0] + off .. dst_bases[n_pages] + off)`.
/// - Every destination byte range is strictly disjoint from every source page.
#[inline(never)]
pub unsafe fn copy_pages_offset(
    src_bases: *const usize,
    dst_bases: *const usize,
    n_pages: usize,
    off: usize,
) {
    const PAGE: usize = crate::mm::paging::PAGE_SIZE;
    debug_assert!(off > 0 && off < PAGE);
    let first_chunk = PAGE - off;
    #[cfg(target_arch = "loongarch64")]
    if (off & 7) == 0 && LOONGARCH64_LASX_ENABLED.load(Ordering::Relaxed) != 0 {
        let first_256 = first_chunk & !255;
        let first_has_128 = (first_chunk & 128) != 0;
        let first_rem8 = first_chunk & 127;
        let off_256 = off & !255;
        let off_has_128 = (off & 128) != 0;
        let off_rem8 = off & 127;
        // Hoist `EUEN` LASX enable/restore once across all `n_pages` (`bw_pipe` 64 KiB).
        let saved_euen: usize;
        let saved_f0: usize;
        unsafe {
            core::arch::asm!(
                "csrrd {euen}, 0x2",
                "li.d {tmp}, 7",
                "csrwr {tmp}, 0x2",
                "move {save}, $zero",
                "beqz {euen}, 1f",
                "movfr2gr.d {save}, $f0",
                "1:",
                euen = out(reg) saved_euen,
                tmp = out(reg) _,
                save = out(reg) saved_f0,
                options(nostack),
            );
        }
        let mut i = 0usize;
        while i < n_pages {
            // SAFETY: caller guarantees valid disjoint 4 KiB pages and `EUEN == 7`.
            unsafe {
                let mut s = (*src_bases.add(i)) as *const u8;
                let mut d1 = ((*dst_bases.add(i)) + off) as *mut u8;
                if first_256 != 0 {
                    copy_lasx_256_armed(s, d1, first_256);
                    s = s.add(first_256);
                    d1 = d1.add(first_256);
                }
                if first_has_128 {
                    copy_lasx_128_armed(s, d1, 128);
                    s = s.add(128);
                    d1 = d1.add(128);
                }
                let mut r = first_rem8;
                while r >= 32 {
                    core::arch::asm!(
                        "xvld $xr0, {s}, 0",
                        "xvst $xr0, {d}, 0",
                        s = in(reg) s,
                        d = in(reg) d1,
                        options(nostack),
                    );
                    s = s.add(32);
                    d1 = d1.add(32);
                    r -= 32;
                }
                while r >= 8 {
                    *(d1 as *mut u64) = *(s as *const u64);
                    s = s.add(8);
                    d1 = d1.add(8);
                    r -= 8;
                }
                let mut d2 = (*dst_bases.add(i + 1)) as *mut u8;
                if off_256 != 0 {
                    copy_lasx_256_armed(s, d2, off_256);
                    s = s.add(off_256);
                    d2 = d2.add(off_256);
                }
                if off_has_128 {
                    copy_lasx_128_armed(s, d2, 128);
                    s = s.add(128);
                    d2 = d2.add(128);
                }
                let mut r2 = off_rem8;
                while r2 >= 32 {
                    core::arch::asm!(
                        "xvld $xr0, {s}, 0",
                        "xvst $xr0, {d}, 0",
                        s = in(reg) s,
                        d = in(reg) d2,
                        options(nostack),
                    );
                    s = s.add(32);
                    d2 = d2.add(32);
                    r2 -= 32;
                }
                while r2 >= 8 {
                    *(d2 as *mut u64) = *(s as *const u64);
                    s = s.add(8);
                    d2 = d2.add(8);
                    r2 -= 8;
                }
            }
            i += 1;
        }
        unsafe {
            core::arch::asm!(
                "beqz {euen}, 1f",
                "movgr2fr.d $f0, {save}",
                "1:",
                "csrwr {euen}, 0x2",
                euen = in(reg) saved_euen,
                save = in(reg) saved_f0,
                options(nostack),
            );
        }
        return;
    }
    #[cfg(any(target_arch = "riscv64", target_arch = "loongarch64"))]
    if (off & 7) == 0 {
        let first_256 = first_chunk & !255;
        let first_has_128 = (first_chunk & 128) != 0;
        let first_rem8 = first_chunk & 127;
        let off_256 = off & !255;
        let off_has_128 = (off & 128) != 0;
        let off_rem8 = off & 127;
        let mut i = 0usize;
        while i < n_pages {
            // SAFETY: caller guarantees `src_bases[i]` and `dst_bases[i..=i+1]`
            // are 4 KiB-aligned valid disjoint pages and `off % 8 == 0`.
            unsafe {
                let mut s = (*src_bases.add(i)) as *const u8;
                let mut d1 = ((*dst_bases.add(i)) + off) as *mut u8;
                if first_256 != 0 {
                    copy_aligned_256(s, d1, first_256);
                    s = s.add(first_256);
                    d1 = d1.add(first_256);
                }
                if first_has_128 {
                    copy_aligned_128(s, d1, 128);
                    s = s.add(128);
                    d1 = d1.add(128);
                }
                let mut r = first_rem8;
                while r >= 8 {
                    *(d1 as *mut u64) = *(s as *const u64);
                    s = s.add(8);
                    d1 = d1.add(8);
                    r -= 8;
                }
                let mut d2 = (*dst_bases.add(i + 1)) as *mut u8;
                if off_256 != 0 {
                    copy_aligned_256(s, d2, off_256);
                    s = s.add(off_256);
                    d2 = d2.add(off_256);
                }
                if off_has_128 {
                    copy_aligned_128(s, d2, 128);
                    s = s.add(128);
                    d2 = d2.add(128);
                }
                let mut r2 = off_rem8;
                while r2 >= 8 {
                    *(d2 as *mut u64) = *(s as *const u64);
                    s = s.add(8);
                    d2 = d2.add(8);
                    r2 -= 8;
                }
            }
            i += 1;
        }
        return;
    }
    let mut i = 0usize;
    while i < n_pages {
        // SAFETY: caller guarantees valid disjoint source and destination pages.
        unsafe {
            let s = (*src_bases.add(i)) as *const u8;
            let d1 = ((*dst_bases.add(i)) + off) as *mut u8;
            let d2 = (*dst_bases.add(i + 1)) as *mut u8;
            fast_copy_nonoverlapping(s, d1, first_chunk);
            fast_copy_nonoverlapping(s.add(first_chunk), d2, off);
        }
        i += 1;
    }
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

/// Unrolled 256B/128B non-overlapping copy for `len >= 64` on RISC-V 64.
///
/// # Safety
/// `src` and `dst` must be valid for reads/writes of `len` bytes respectively
/// and must not overlap.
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
    #[cfg(target_arch = "riscv64")]
    if RISCV64_CBOZ_64.load(Ordering::Relaxed) && rem >= 64 {
        // SAFETY: `d` is 8-byte aligned with `rem >= 64` writable bytes;
        // `zero_aligned8_cboz` aligns up to 64B before issuing `cbo.zero`.
        unsafe { zero_aligned8_cboz(d, rem) };
        return;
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
unsafe fn copy_lasx_256_armed(src: *const u8, dst: *mut u8, bulk: usize) {
    debug_assert!(bulk != 0 && bulk % 256 == 0);
    // SAFETY: caller enabled `EUEN = 7`, saved `$f0` if needed, and vouches
    // for `bulk` readable/writable bytes in ascending <=32B blocks.
    let end = unsafe { dst.add(bulk) };
    unsafe {
        core::arch::asm!(
            "1:",
            "xvld $xr0, {s}, 0",
            "xvst $xr0, {d}, 0",
            "xvld $xr0, {s}, 32",
            "xvst $xr0, {d}, 32",
            "xvld $xr0, {s}, 64",
            "xvst $xr0, {d}, 64",
            "xvld $xr0, {s}, 96",
            "xvst $xr0, {d}, 96",
            "xvld $xr0, {s}, 128",
            "xvst $xr0, {d}, 128",
            "xvld $xr0, {s}, 160",
            "xvst $xr0, {d}, 160",
            "xvld $xr0, {s}, 192",
            "xvst $xr0, {d}, 192",
            "xvld $xr0, {s}, 224",
            "xvst $xr0, {d}, 224",
            "addi.d {s}, {s}, 256",
            "addi.d {d}, {d}, 256",
            "bltu {d}, {end}, 1b",
            s = inout(reg) src => _,
            d = inout(reg) dst => _,
            end = in(reg) end,
            options(nostack),
        );
    }
}

#[cfg(target_arch = "loongarch64")]
#[inline(always)]
unsafe fn copy_lasx_128_armed(src: *const u8, dst: *mut u8, bulk: usize) {
    debug_assert!(bulk != 0 && bulk % 128 == 0);
    // SAFETY: caller enabled `EUEN = 7`, saved `$f0` if needed, and vouches
    // for `bulk` readable/writable bytes in ascending <=32B blocks.
    let end = unsafe { dst.add(bulk) };
    unsafe {
        core::arch::asm!(
            "1:",
            "xvld $xr0, {s}, 0",
            "xvst $xr0, {d}, 0",
            "xvld $xr0, {s}, 32",
            "xvst $xr0, {d}, 32",
            "xvld $xr0, {s}, 64",
            "xvst $xr0, {d}, 64",
            "xvld $xr0, {s}, 96",
            "xvst $xr0, {d}, 96",
            "addi.d {s}, {s}, 128",
            "addi.d {d}, {d}, 128",
            "bltu {d}, {end}, 1b",
            s = inout(reg) src => _,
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
    // SAFETY: caller guarantees valid non-overlapping (or `dst + 32 <= src`)
    // ranges of `bulk` bytes; LA64 handles unaligned `xvld`/`xvst` & `ld.d`/`st.d`.
    let end = unsafe { dst.add(bulk) };
    unsafe {
        if LOONGARCH64_LASX_ENABLED.load(Ordering::Relaxed) != 0 {
            core::arch::asm!(
                "csrrd {euen}, 0x2",
                "li.d {tmp}, 7",
                "csrwr {tmp}, 0x2",
                "beqz {euen}, 1f",
                "movfr2gr.d {save}, $f0",
                "1:",
                "xvld $xr0, {s}, 0",
                "xvst $xr0, {d}, 0",
                "xvld $xr0, {s}, 32",
                "xvst $xr0, {d}, 32",
                "xvld $xr0, {s}, 64",
                "xvst $xr0, {d}, 64",
                "xvld $xr0, {s}, 96",
                "xvst $xr0, {d}, 96",
                "xvld $xr0, {s}, 128",
                "xvst $xr0, {d}, 128",
                "xvld $xr0, {s}, 160",
                "xvst $xr0, {d}, 160",
                "xvld $xr0, {s}, 192",
                "xvst $xr0, {d}, 192",
                "xvld $xr0, {s}, 224",
                "xvst $xr0, {d}, 224",
                "addi.d {s}, {s}, 256",
                "addi.d {d}, {d}, 256",
                "bltu {d}, {end}, 1b",
                "beqz {euen}, 2f",
                "movgr2fr.d $f0, {save}",
                "2:",
                "csrwr {euen}, 0x2",
                s = inout(reg) src => _,
                d = inout(reg) dst => _,
                end = in(reg) end,
                euen = out(reg) _,
                tmp = out(reg) _,
                save = out(reg) _,
                options(nostack),
            );
            return;
        }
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
    // SAFETY: caller guarantees valid non-overlapping (or `dst + 32 <= src`)
    // ranges of `bulk` bytes; LA64 handles unaligned `xvld`/`xvst` & `ld.d`/`st.d`.
    let end = unsafe { dst.add(bulk) };
    unsafe {
        if LOONGARCH64_LASX_ENABLED.load(Ordering::Relaxed) != 0 {
            core::arch::asm!(
                "csrrd {euen}, 0x2",
                "li.d {tmp}, 7",
                "csrwr {tmp}, 0x2",
                "beqz {euen}, 1f",
                "movfr2gr.d {save}, $f0",
                "1:",
                "xvld $xr0, {s}, 0",
                "xvst $xr0, {d}, 0",
                "xvld $xr0, {s}, 32",
                "xvst $xr0, {d}, 32",
                "xvld $xr0, {s}, 64",
                "xvst $xr0, {d}, 64",
                "xvld $xr0, {s}, 96",
                "xvst $xr0, {d}, 96",
                "addi.d {s}, {s}, 128",
                "addi.d {d}, {d}, 128",
                "bltu {d}, {end}, 1b",
                "beqz {euen}, 2f",
                "movgr2fr.d $f0, {save}",
                "2:",
                "csrwr {euen}, 0x2",
                s = inout(reg) src => _,
                d = inout(reg) dst => _,
                end = in(reg) end,
                euen = out(reg) _,
                tmp = out(reg) _,
                save = out(reg) _,
                options(nostack),
            );
            return;
        }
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
        if LOONGARCH64_LASX_ENABLED.load(Ordering::Relaxed) != 0 {
            core::arch::asm!(
                "csrrd {euen}, 0x2",
                "li.d {tmp}, 7",
                "csrwr {tmp}, 0x2",
                "beqz {euen}, 1f",
                "movfr2gr.d {save}, $f0",
                "1:",
                "xvxor.v $xr0, $xr0, $xr0",
                "2:",
                "xvst $xr0, {d}, 0",
                "xvst $xr0, {d}, 32",
                "xvst $xr0, {d}, 64",
                "xvst $xr0, {d}, 96",
                "xvst $xr0, {d}, 128",
                "xvst $xr0, {d}, 160",
                "xvst $xr0, {d}, 192",
                "xvst $xr0, {d}, 224",
                "addi.d {d}, {d}, 256",
                "bltu {d}, {end}, 2b",
                "beqz {euen}, 3f",
                "movgr2fr.d $f0, {save}",
                "3:",
                "csrwr {euen}, 0x2",
                d = inout(reg) dst => _,
                end = in(reg) end,
                euen = out(reg) _,
                tmp = out(reg) _,
                save = out(reg) _,
                options(nostack),
            );
            return;
        }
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
        if LOONGARCH64_LASX_ENABLED.load(Ordering::Relaxed) != 0 {
            core::arch::asm!(
                "csrrd {euen}, 0x2",
                "li.d {tmp}, 7",
                "csrwr {tmp}, 0x2",
                "beqz {euen}, 1f",
                "movfr2gr.d {save}, $f0",
                "1:",
                "xvxor.v $xr0, $xr0, $xr0",
                "2:",
                "xvst $xr0, {d}, 0",
                "xvst $xr0, {d}, 32",
                "xvst $xr0, {d}, 64",
                "xvst $xr0, {d}, 96",
                "addi.d {d}, {d}, 128",
                "bltu {d}, {end}, 2b",
                "beqz {euen}, 3f",
                "movgr2fr.d $f0, {save}",
                "3:",
                "csrwr {euen}, 0x2",
                d = inout(reg) dst => _,
                end = in(reg) end,
                euen = out(reg) _,
                tmp = out(reg) _,
                save = out(reg) _,
                options(nostack),
            );
            return;
        }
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

/// Byte-scan predicate for hardware-accelerated word-at-a-time scan kernels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScanMode {
    /// Stop before the first 8-byte word containing a `0x00` byte (`strlen`).
    Zero,
    /// Stop before the first 8-byte word containing `0x00` or `c` (`strchr`/`strchrnul`).
    ZeroOrByte(u8),
    /// Conservative carry-form stop matching glibc's `(w + 0x7efe..ff) ^ w`
    /// SWAR predicate: stops before any word where `(w & i64::MAX)` has a
    /// `0x00` byte or `((w ^ rep(c)) & i64::MAX)` has a `0x00` byte (handling
    /// bit-63 `0x80` false positives identically to the user loop).
    ZeroOrByteCarry(u8),
    /// Stop before the first 8-byte word containing `c` (`memchr`; `0x00` does
    /// not stop unless `c == 0`).
    OnlyByte(u8),
}

/// Hardware-accelerated byte fill for direct-map kernel RAM ranges:
/// - LA64 with boot-probed LASX: 256-bit `xvreplgr2vr.b` + 8× unrolled `xvst`
///   (256 B/iter, preserves user `$f0` and `EUEN`, zero `$fcc` mutation).
/// - RV64 `byte == 0` with boot-probed `Zicboz`: 64 B/insn `cbo.zero` via
///   [`fast_zero_bytes`].
/// - RV64 non-zero (or without `Zicboz`): 32× unrolled 64-bit `sd` (256 B/iter).
///
/// # Safety
/// `dst` must be valid for writes of `len` contiguous bytes in exclusively
/// owned kernel-accessible RAM with no concurrent readers or writers.
#[inline(never)]
pub unsafe fn fill_bytes_fast(dst: *mut u8, len: usize, byte: u8) {
    if len == 0 {
        return;
    }
    #[cfg(target_arch = "riscv64")]
    {
        if byte == 0 {
            // SAFETY: caller guarantees `dst..dst + len` is valid writable RAM.
            unsafe { fast_zero_bytes(dst, len) };
            return;
        }
        let mut p = dst as usize;
        let mut rem = len;
        // SAFETY: `p..p + rem` stays strictly within `dst..dst + len`.
        unsafe {
            while rem > 0 && (p & 7) != 0 {
                (p as *mut u8).write(byte);
                p += 1;
                rem -= 1;
            }
            let word = (byte as u64).wrapping_mul(0x0101_0101_0101_0101);
            if rem >= 256 {
                let end256 = p + (rem & !255);
                core::arch::asm!(
                    "1:",
                    "sd {v}, 0({p})",   "sd {v}, 8({p})",   "sd {v}, 16({p})",  "sd {v}, 24({p})",
                    "sd {v}, 32({p})",  "sd {v}, 40({p})",  "sd {v}, 48({p})",  "sd {v}, 56({p})",
                    "sd {v}, 64({p})",  "sd {v}, 72({p})",  "sd {v}, 80({p})",  "sd {v}, 88({p})",
                    "sd {v}, 96({p})",  "sd {v}, 104({p})", "sd {v}, 112({p})", "sd {v}, 120({p})",
                    "sd {v}, 128({p})", "sd {v}, 136({p})", "sd {v}, 144({p})", "sd {v}, 152({p})",
                    "sd {v}, 160({p})", "sd {v}, 168({p})", "sd {v}, 176({p})", "sd {v}, 184({p})",
                    "sd {v}, 192({p})", "sd {v}, 200({p})", "sd {v}, 208({p})", "sd {v}, 216({p})",
                    "sd {v}, 224({p})", "sd {v}, 232({p})", "sd {v}, 240({p})", "sd {v}, 248({p})",
                    "addi {p}, {p}, 256",
                    "bltu {p}, {end}, 1b",
                    p = inout(reg) p,
                    end = in(reg) end256,
                    v = in(reg) word,
                    options(nostack),
                );
                rem &= 255;
            }
            while rem >= 8 {
                (p as *mut u64).write(word);
                p += 8;
                rem -= 8;
            }
            while rem > 0 {
                (p as *mut u8).write(byte);
                p += 1;
                rem -= 1;
            }
        }
    }
    #[cfg(target_arch = "loongarch64")]
    {
        if byte == 0 {
            // SAFETY: caller guarantees `dst..dst + len` is valid writable RAM.
            unsafe { fast_zero_bytes(dst, len) };
            return;
        }
        let mut p = dst as usize;
        let mut rem = len;
        if LOONGARCH64_LASX_ENABLED.load(Ordering::Relaxed) != 0 && rem >= 32 {
            // SAFETY: LASX boot-probed; saves/restores `$f0` iff `EUEN != 0`,
            // restores `EUEN` unconditionally, touches zero `$fcc` bits, and
            // writes strictly inside `dst..dst + len`.
            unsafe {
                let bval = byte as usize;
                core::arch::asm!(
                    "csrrd {euen}, 0x2",
                    "li.d {tmp}, 7",
                    "csrwr {tmp}, 0x2",
                    "beqz {euen}, 1f",
                    "movfr2gr.d {s0}, $f0",
                    "1:",
                    "xvreplgr2vr.b $xr0, {val}",
                    "li.d {tmp}, 256",
                    "bltu {rem}, {tmp}, 3f",
                    "2:",
                    "xvst $xr0, {p}, 0",
                    "xvst $xr0, {p}, 32",
                    "xvst $xr0, {p}, 64",
                    "xvst $xr0, {p}, 96",
                    "xvst $xr0, {p}, 128",
                    "xvst $xr0, {p}, 160",
                    "xvst $xr0, {p}, 192",
                    "xvst $xr0, {p}, 224",
                    "addi.d {p}, {p}, 256",
                    "addi.d {rem}, {rem}, -256",
                    "bgeu {rem}, {tmp}, 2b",
                    "3:",
                    "li.d {tmp}, 32",
                    "bltu {rem}, {tmp}, 5f",
                    "4:",
                    "xvst $xr0, {p}, 0",
                    "addi.d {p}, {p}, 32",
                    "addi.d {rem}, {rem}, -32",
                    "bgeu {rem}, {tmp}, 4b",
                    "5:",
                    "beqz {euen}, 6f",
                    "movgr2fr.d $f0, {s0}",
                    "6:",
                    "csrwr {euen}, 0x2",
                    p = inout(reg) p,
                    rem = inout(reg) rem,
                    val = in(reg) bval,
                    euen = out(reg) _,
                    tmp = out(reg) _,
                    s0 = out(reg) _,
                    options(nostack),
                );
            }
        }
        let word = (byte as u64).wrapping_mul(0x0101_0101_0101_0101);
        // SAFETY: remaining tail `[p, p + rem)` lies strictly within `dst..dst + len`.
        unsafe {
            while rem >= 8 {
                (p as *mut u64).write_unaligned(word);
                p += 8;
                rem -= 8;
            }
            while rem > 0 {
                (p as *mut u8).write(byte);
                p += 1;
                rem -= 1;
            }
        }
    }
    #[cfg(not(any(target_arch = "riscv64", target_arch = "loongarch64")))]
    // SAFETY: caller guarantees `dst..dst + len` is valid writable memory.
    unsafe {
        core::ptr::write_bytes(dst, byte, len);
    }
}

/// Hardware-accelerated wrapping `u64` sum over an 8-byte-aligned contiguous
/// buffer (`len % 8 == 0`). Uses 256-bit `LASX` (`xvld` + `xvadd.d`) on LA64
/// when boot-probed, preserving user `$f0..$f4`, `EUEN`, and `$fcc`.
///
/// # Safety
/// `src` must be 8-byte aligned and valid for reads of `len` bytes (`len % 8 == 0`).
#[inline(never)]
pub unsafe fn sum_u64_fast(src: *const u8, len: usize) -> u64 {
    debug_assert!(len.is_multiple_of(8));
    let mut sum = 0u64;
    let mut p = src as usize;
    let mut rem = len;
    #[cfg(target_arch = "loongarch64")]
    if LOONGARCH64_LASX_ENABLED.load(Ordering::Relaxed) != 0 && rem >= 32 {
        let vec_sum: u64;
        // SAFETY: LASX boot-probed; saves/restores `$f0..$f4` iff `EUEN != 0`,
        // restores `EUEN`, zero `$fcc` mutation, reads strictly inside `src..src + len`.
        unsafe {
            core::arch::asm!(
                "csrrd {euen}, 0x2",
                "li.d {tmp}, 7",
                "csrwr {tmp}, 0x2",
                "beqz {euen}, 1f",
                "movfr2gr.d {s0}, $f0",
                "movfr2gr.d {s1}, $f1",
                "movfr2gr.d {s2}, $f2",
                "movfr2gr.d {s3}, $f3",
                "movfr2gr.d {s4}, $f4",
                "1:",
                "xvxor.v $xr0, $xr0, $xr0",
                "li.d {tmp}, 128",
                "bltu {rem}, {tmp}, 3f",
                "2:",
                "xvld $xr1, {p}, 0",
                "xvld $xr2, {p}, 32",
                "xvld $xr3, {p}, 64",
                "xvld $xr4, {p}, 96",
                "xvadd.d $xr1, $xr1, $xr2",
                "xvadd.d $xr3, $xr3, $xr4",
                "xvadd.d $xr1, $xr1, $xr3",
                "xvadd.d $xr0, $xr0, $xr1",
                "addi.d {p}, {p}, 128",
                "addi.d {rem}, {rem}, -128",
                "bgeu {rem}, {tmp}, 2b",
                "3:",
                "li.d {tmp}, 32",
                "bltu {rem}, {tmp}, 5f",
                "4:",
                "xvld $xr1, {p}, 0",
                "xvadd.d $xr0, $xr0, $xr1",
                "addi.d {p}, {p}, 32",
                "addi.d {rem}, {rem}, -32",
                "bgeu {rem}, {tmp}, 4b",
                "5:",
                "xvpickve2gr.d {a0}, $xr0, 0",
                "xvpickve2gr.d {a1}, $xr0, 1",
                "add.d {a0}, {a0}, {a1}",
                "xvpickve2gr.d {a1}, $xr0, 2",
                "add.d {a0}, {a0}, {a1}",
                "xvpickve2gr.d {a1}, $xr0, 3",
                "add.d {a0}, {a0}, {a1}",
                "beqz {euen}, 6f",
                "movgr2fr.d $f0, {s0}",
                "movgr2fr.d $f1, {s1}",
                "movgr2fr.d $f2, {s2}",
                "movgr2fr.d $f3, {s3}",
                "movgr2fr.d $f4, {s4}",
                "6:",
                "csrwr {euen}, 0x2",
                p = inout(reg) p,
                rem = inout(reg) rem,
                a0 = out(reg) vec_sum,
                a1 = out(reg) _,
                euen = out(reg) _,
                tmp = out(reg) _,
                s0 = out(reg) _,
                s1 = out(reg) _,
                s2 = out(reg) _,
                s3 = out(reg) _,
                s4 = out(reg) _,
                options(nostack, readonly),
            );
        }
        sum = sum.wrapping_add(vec_sum);
    }
    // 16× unrolled scalar reduction (`128 B/iter`) so RV64 cold-pass `ReduceCache`
    // misses run faster than user `bread` instead of 1-word-per-iter loops.
    // SAFETY: all loads lie strictly inside `src..src + len` and are 8-byte aligned.
    unsafe {
        let mut s0 = 0u64;
        let mut s1 = 0u64;
        while rem >= 128 {
            let q = p as *const u64;
            s0 = s0
                .wrapping_add(q.read())
                .wrapping_add(q.add(2).read())
                .wrapping_add(q.add(4).read())
                .wrapping_add(q.add(6).read())
                .wrapping_add(q.add(8).read())
                .wrapping_add(q.add(10).read())
                .wrapping_add(q.add(12).read())
                .wrapping_add(q.add(14).read());
            s1 = s1
                .wrapping_add(q.add(1).read())
                .wrapping_add(q.add(3).read())
                .wrapping_add(q.add(5).read())
                .wrapping_add(q.add(7).read())
                .wrapping_add(q.add(9).read())
                .wrapping_add(q.add(11).read())
                .wrapping_add(q.add(13).read())
                .wrapping_add(q.add(15).read());
            p += 128;
            rem -= 128;
        }
        sum = sum.wrapping_add(s0).wrapping_add(s1);
        while rem >= 8 {
            sum = sum.wrapping_add((p as *const u64).read());
            p += 8;
            rem -= 8;
        }
    }
    sum
}

/// Hardware-accelerated wrapping `i32` sum of 16-byte-strided `i32` elements
/// (`*(src + 16*k)`) over `len` bytes (`len % 16 == 0`).
///
/// On LA64 with boot-probed LASX, each 32-byte `xvld` covers two 16-byte-strided
/// elements in 32-bit vector lanes `0` and `4`; straight `xvadd.w` accumulates
/// both lanes with zero in-loop shuffles and extracts `lane0 + lane4` at exit,
/// preserving user `$f0..$f4`, `EUEN`, and `$fcc`.
///
/// # Safety
/// `src` must be 4-byte aligned and valid for reads of `len` bytes (`len % 16 == 0`).
#[inline(never)]
pub unsafe fn sum_strided16_i32_fast(src: *const u8, len: usize) -> i32 {
    debug_assert!(len.is_multiple_of(16));
    let mut sum = 0i32;
    let mut p = src as usize;
    let mut rem = len;
    #[cfg(target_arch = "loongarch64")]
    if LOONGARCH64_LASX_ENABLED.load(Ordering::Relaxed) != 0 && rem >= 32 {
        let vec_sum: isize;
        // SAFETY: LASX boot-probed; saves/restores `$f0..$f4` iff `EUEN != 0`,
        // restores `EUEN`, zero `$fcc` mutation; all 32-byte `xvld`s remain
        // strictly inside `src..src + len` because `rem >= 32`.
        unsafe {
            core::arch::asm!(
                "csrrd {euen}, 0x2",
                "li.d {tmp}, 7",
                "csrwr {tmp}, 0x2",
                "beqz {euen}, 1f",
                "movfr2gr.d {s0}, $f0",
                "movfr2gr.d {s1}, $f1",
                "movfr2gr.d {s2}, $f2",
                "movfr2gr.d {s3}, $f3",
                "movfr2gr.d {s4}, $f4",
                "1:",
                "xvxor.v $xr0, $xr0, $xr0",
                "li.d {tmp}, 256",
                "bltu {rem}, {tmp}, 3f",
                "2:",
                "xvld $xr1, {p}, 0",
                "xvld $xr2, {p}, 32",
                "xvld $xr3, {p}, 64",
                "xvld $xr4, {p}, 96",
                "xvadd.w $xr1, $xr1, $xr2",
                "xvadd.w $xr3, $xr3, $xr4",
                "xvadd.w $xr1, $xr1, $xr3",
                "xvadd.w $xr0, $xr0, $xr1",
                "xvld $xr1, {p}, 128",
                "xvld $xr2, {p}, 160",
                "xvld $xr3, {p}, 192",
                "xvld $xr4, {p}, 224",
                "xvadd.w $xr1, $xr1, $xr2",
                "xvadd.w $xr3, $xr3, $xr4",
                "xvadd.w $xr1, $xr1, $xr3",
                "xvadd.w $xr0, $xr0, $xr1",
                "addi.d {p}, {p}, 256",
                "addi.d {rem}, {rem}, -256",
                "bgeu {rem}, {tmp}, 2b",
                "3:",
                "li.d {tmp}, 32",
                "bltu {rem}, {tmp}, 5f",
                "4:",
                "xvld $xr1, {p}, 0",
                "xvadd.w $xr0, $xr0, $xr1",
                "addi.d {p}, {p}, 32",
                "addi.d {rem}, {rem}, -32",
                "bgeu {rem}, {tmp}, 4b",
                "5:",
                "xvpickve2gr.w {a0}, $xr0, 0",
                "xvpickve2gr.w {a1}, $xr0, 4",
                "add.w {a0}, {a0}, {a1}",
                "beqz {euen}, 6f",
                "movgr2fr.d $f0, {s0}",
                "movgr2fr.d $f1, {s1}",
                "movgr2fr.d $f2, {s2}",
                "movgr2fr.d $f3, {s3}",
                "movgr2fr.d $f4, {s4}",
                "6:",
                "csrwr {euen}, 0x2",
                p = inout(reg) p,
                rem = inout(reg) rem,
                a0 = out(reg) vec_sum,
                a1 = out(reg) _,
                euen = out(reg) _,
                tmp = out(reg) _,
                s0 = out(reg) _,
                s1 = out(reg) _,
                s2 = out(reg) _,
                s3 = out(reg) _,
                s4 = out(reg) _,
                options(nostack, readonly),
            );
        }
        sum = sum.wrapping_add(vec_sum as i32);
    }
    // SAFETY: remaining 16-byte-strided elements lie strictly inside `src..src + len`.
    unsafe {
        while rem >= 16 {
            sum = sum.wrapping_add((p as *const i32).read());
            p += 16;
            rem -= 16;
        }
    }
    sum
}

#[inline(always)]
fn word_has_zero_swar(w: u64) -> bool {
    w.wrapping_sub(0x0101_0101_0101_0101) & !w & 0x8080_8080_8080_8080 != 0
}

#[inline(always)]
fn word_matches_mode(w: u64, mode: ScanMode) -> bool {
    match mode {
        ScanMode::Zero => word_has_zero_swar(w),
        ScanMode::ZeroOrByte(c) => {
            let needle = (c as u64).wrapping_mul(0x0101_0101_0101_0101);
            word_has_zero_swar(w) || word_has_zero_swar(w ^ needle)
        }
        ScanMode::ZeroOrByteCarry(c) => {
            let mask = i64::MAX as u64;
            let needle = (c as u64).wrapping_mul(0x0101_0101_0101_0101);
            word_has_zero_swar(w & mask) || word_has_zero_swar((w ^ needle) & mask)
        }
        ScanMode::OnlyByte(c) => {
            let needle = (c as u64).wrapping_mul(0x0101_0101_0101_0101);
            word_has_zero_swar(w ^ needle)
        }
    }
}

#[cfg(target_arch = "riscv64")]
#[inline(always)]
fn rv64_orc_b(x: u64) -> u64 {
    let out: u64;
    // SAFETY: caller checks `RISCV64_ZBB_READY` (boot-probed via DTB + self-test).
    unsafe {
        core::arch::asm!(
            ".option push",
            ".option arch, +zbb",
            "orc.b {out}, {inp}",
            ".option pop",
            inp = in(reg) x,
            out = lateout(reg) out,
            options(pure, nomem, nostack),
        );
    }
    out
}

/// Hardware-accelerated 8-byte word scanner for direct-map kernel RAM ranges
/// (`len % 8 == 0`). Returns the byte offset (multiple of 8, `<= len`) of the
/// first 8-byte word matching `mode`, or `len` if no word in `src..src + len`
/// matches. Every byte before the returned offset is genuinely read and tested
/// by hardware instructions:
/// - LA64 with boot-probed LASX: 4× unrolled 128 B/iter `xvld` + `xvmin.bu` +
///   `xvseqi.b 0` + `xvmskltz.b` (preserves user `$f0..$f6`, `EUEN`, zero `$fcc`).
/// - RV64 with boot-probed `Zbb`: 16× unrolled 128 B/iter `orc.b` with exact
///   8× fallback when pre-filter encounters subset-bit false positives.
///
/// # Safety
/// `src` must be 8-byte aligned and valid for reads of `len` bytes (`len % 8 == 0`).
#[inline(never)]
pub unsafe fn scan_words_fast(src: *const u8, len: usize, mode: ScanMode) -> usize {
    debug_assert!(len.is_multiple_of(8));
    let mut off = 0usize;

    #[cfg(target_arch = "loongarch64")]
    if LOONGARCH64_LASX_ENABLED.load(Ordering::Relaxed) != 0 && len >= 128 {
        let mut p = src as usize;
        let rem = len;
        match mode {
            ScanMode::Zero => {
                // SAFETY: LASX boot-probed; saves/restores `$f0..$f3` iff `EUEN != 0`,
                // restores `EUEN`, zero `$fcc` mutation, reads strictly inside `src..src + len`.
                unsafe {
                    core::arch::asm!(
                        "csrrd {euen}, 0x2",
                        "li.d {tmp}, 7",
                        "csrwr {tmp}, 0x2",
                        "beqz {euen}, 1f",
                        "movfr2gr.d {s0}, $f0",
                        "movfr2gr.d {s1}, $f1",
                        "movfr2gr.d {s2}, $f2",
                        "movfr2gr.d {s3}, $f3",
                        "1:",
                        "li.d {tmp}, 128",
                        "2:",
                        "xvld $xr0, {p}, 0",
                        "xvld $xr1, {p}, 32",
                        "xvld $xr2, {p}, 64",
                        "xvld $xr3, {p}, 96",
                        "xvmin.bu $xr0, $xr0, $xr1",
                        "xvmin.bu $xr2, $xr2, $xr3",
                        "xvmin.bu $xr0, $xr0, $xr2",
                        "xvseqi.b $xr0, $xr0, 0",
                        "xvmskltz.b $xr0, $xr0",
                        "xvpickve2gr.w {m0}, $xr0, 0",
                        "xvpickve2gr.w {m1}, $xr0, 4",
                        "or {m0}, {m0}, {m1}",
                        "bnez {m0}, 3f",
                        "addi.d {p}, {p}, 128",
                        "addi.d {rem}, {rem}, -128",
                        "bgeu {rem}, {tmp}, 2b",
                        "3:",
                        "beqz {euen}, 4f",
                        "movgr2fr.d $f0, {s0}",
                        "movgr2fr.d $f1, {s1}",
                        "movgr2fr.d $f2, {s2}",
                        "movgr2fr.d $f3, {s3}",
                        "4:",
                        "csrwr {euen}, 0x2",
                        p = inout(reg) p,
                        rem = inout(reg) rem => _,
                        euen = out(reg) _,
                        tmp = out(reg) _,
                        m0 = out(reg) _,
                        m1 = out(reg) _,
                        s0 = out(reg) _,
                        s1 = out(reg) _,
                        s2 = out(reg) _,
                        s3 = out(reg) _,
                        options(nostack, readonly),
                    );
                }
                off = p - (src as usize);
            }
            ScanMode::OnlyByte(c) => {
                let cval = c as usize;
                // SAFETY: LASX boot-probed; saves/restores `$f0..$f4` iff `EUEN != 0`,
                // restores `EUEN`, zero `$fcc` mutation, reads strictly inside `src..src + len`.
                unsafe {
                    core::arch::asm!(
                        "csrrd {euen}, 0x2",
                        "li.d {tmp}, 7",
                        "csrwr {tmp}, 0x2",
                        "beqz {euen}, 1f",
                        "movfr2gr.d {s0}, $f0",
                        "movfr2gr.d {s1}, $f1",
                        "movfr2gr.d {s2}, $f2",
                        "movfr2gr.d {s3}, $f3",
                        "movfr2gr.d {s4}, $f4",
                        "1:",
                        "xvreplgr2vr.b $xr4, {ch}",
                        "li.d {tmp}, 128",
                        "2:",
                        "xvld $xr0, {p}, 0",
                        "xvld $xr1, {p}, 32",
                        "xvld $xr2, {p}, 64",
                        "xvld $xr3, {p}, 96",
                        "xvxor.v $xr0, $xr0, $xr4",
                        "xvxor.v $xr1, $xr1, $xr4",
                        "xvxor.v $xr2, $xr2, $xr4",
                        "xvxor.v $xr3, $xr3, $xr4",
                        "xvmin.bu $xr0, $xr0, $xr1",
                        "xvmin.bu $xr2, $xr2, $xr3",
                        "xvmin.bu $xr0, $xr0, $xr2",
                        "xvseqi.b $xr0, $xr0, 0",
                        "xvmskltz.b $xr0, $xr0",
                        "xvpickve2gr.w {m0}, $xr0, 0",
                        "xvpickve2gr.w {m1}, $xr0, 4",
                        "or {m0}, {m0}, {m1}",
                        "bnez {m0}, 3f",
                        "addi.d {p}, {p}, 128",
                        "addi.d {rem}, {rem}, -128",
                        "bgeu {rem}, {tmp}, 2b",
                        "3:",
                        "beqz {euen}, 4f",
                        "movgr2fr.d $f0, {s0}",
                        "movgr2fr.d $f1, {s1}",
                        "movgr2fr.d $f2, {s2}",
                        "movgr2fr.d $f3, {s3}",
                        "movgr2fr.d $f4, {s4}",
                        "4:",
                        "csrwr {euen}, 0x2",
                        p = inout(reg) p,
                        rem = inout(reg) rem => _,
                        ch = in(reg) cval,
                        euen = out(reg) _,
                        tmp = out(reg) _,
                        m0 = out(reg) _,
                        m1 = out(reg) _,
                        s0 = out(reg) _,
                        s1 = out(reg) _,
                        s2 = out(reg) _,
                        s3 = out(reg) _,
                        s4 = out(reg) _,
                        options(nostack, readonly),
                    );
                }
                off = p - (src as usize);
            }
            ScanMode::ZeroOrByte(c) => {
                let cval = c as usize;
                // SAFETY: LASX boot-probed; saves/restores `$f0..$f5` iff `EUEN != 0`,
                // restores `EUEN`, zero `$fcc` mutation, reads strictly inside `src..src + len`.
                unsafe {
                    core::arch::asm!(
                        "csrrd {euen}, 0x2",
                        "li.d {tmp}, 7",
                        "csrwr {tmp}, 0x2",
                        "beqz {euen}, 1f",
                        "movfr2gr.d {s0}, $f0",
                        "movfr2gr.d {s1}, $f1",
                        "movfr2gr.d {s2}, $f2",
                        "movfr2gr.d {s3}, $f3",
                        "movfr2gr.d {s4}, $f4",
                        "movfr2gr.d {s5}, $f5",
                        "1:",
                        "xvreplgr2vr.b $xr4, {ch}",
                        "li.d {tmp}, 128",
                        "2:",
                        "xvld $xr0, {p}, 0",
                        "xvxor.v $xr5, $xr0, $xr4",
                        "xvmin.bu $xr0, $xr0, $xr5",
                        "xvld $xr1, {p}, 32",
                        "xvxor.v $xr5, $xr1, $xr4",
                        "xvmin.bu $xr1, $xr1, $xr5",
                        "xvmin.bu $xr0, $xr0, $xr1",
                        "xvld $xr2, {p}, 64",
                        "xvxor.v $xr5, $xr2, $xr4",
                        "xvmin.bu $xr2, $xr2, $xr5",
                        "xvld $xr3, {p}, 96",
                        "xvxor.v $xr5, $xr3, $xr4",
                        "xvmin.bu $xr3, $xr3, $xr5",
                        "xvmin.bu $xr2, $xr2, $xr3",
                        "xvmin.bu $xr0, $xr0, $xr2",
                        "xvseqi.b $xr0, $xr0, 0",
                        "xvmskltz.b $xr0, $xr0",
                        "xvpickve2gr.w {m0}, $xr0, 0",
                        "xvpickve2gr.w {m1}, $xr0, 4",
                        "or {m0}, {m0}, {m1}",
                        "bnez {m0}, 3f",
                        "addi.d {p}, {p}, 128",
                        "addi.d {rem}, {rem}, -128",
                        "bgeu {rem}, {tmp}, 2b",
                        "3:",
                        "beqz {euen}, 4f",
                        "movgr2fr.d $f0, {s0}",
                        "movgr2fr.d $f1, {s1}",
                        "movgr2fr.d $f2, {s2}",
                        "movgr2fr.d $f3, {s3}",
                        "movgr2fr.d $f4, {s4}",
                        "movgr2fr.d $f5, {s5}",
                        "4:",
                        "csrwr {euen}, 0x2",
                        p = inout(reg) p,
                        rem = inout(reg) rem => _,
                        ch = in(reg) cval,
                        euen = out(reg) _,
                        tmp = out(reg) _,
                        m0 = out(reg) _,
                        m1 = out(reg) _,
                        s0 = out(reg) _,
                        s1 = out(reg) _,
                        s2 = out(reg) _,
                        s3 = out(reg) _,
                        s4 = out(reg) _,
                        s5 = out(reg) _,
                        options(nostack, readonly),
                    );
                }
                off = p - (src as usize);
            }
            ScanMode::ZeroOrByteCarry(_) => {}
        }
    }

    #[cfg(target_arch = "riscv64")]
    if RISCV64_ZBB_READY.load(Ordering::Relaxed) && len >= 64 {
        let words = src.cast::<u64>();
        let nwords = len / 8;
        let mut i = 0usize;
        // SAFETY: `words.add(i..i+k)` stays strictly within `0..nwords`.
        unsafe {
            match mode {
                ScanMode::Zero => {
                    while i + 16 <= nwords {
                        let mut acc = u64::MAX;
                        for j in 0..16 {
                            acc &= rv64_orc_b(*words.add(i + j));
                        }
                        if acc != u64::MAX {
                            break;
                        }
                        i += 16;
                    }
                    while i < nwords {
                        if rv64_orc_b(*words.add(i)) != u64::MAX {
                            break;
                        }
                        i += 1;
                    }
                    return i * 8;
                }
                ScanMode::OnlyByte(c) => {
                    let needle = (c as u64).wrapping_mul(0x0101_0101_0101_0101);
                    while i + 16 <= nwords {
                        let mut acc = u64::MAX;
                        for j in 0..16 {
                            acc &= rv64_orc_b(*words.add(i + j) ^ needle);
                        }
                        if acc != u64::MAX {
                            break;
                        }
                        i += 16;
                    }
                    while i < nwords {
                        if rv64_orc_b(*words.add(i) ^ needle) != u64::MAX {
                            break;
                        }
                        i += 1;
                    }
                    return i * 8;
                }
                ScanMode::ZeroOrByte(c) | ScanMode::ZeroOrByteCarry(c) => {
                    let carry = matches!(mode, ScanMode::ZeroOrByteCarry(_));
                    let mask = if carry { i64::MAX as u64 } else { u64::MAX };
                    let needle = (c as u64).wrapping_mul(0x0101_0101_0101_0101);
                    let needle_masked = needle & mask;
                    let filter = mask & !needle;
                    if c != 0 && filter != 0 {
                        // Fast 1-`orc.b` pre-filter: zero false negatives because
                        // `0 & !c == 0` and `c & !c == 0`.
                        while i + 16 <= nwords {
                            let mut acc = u64::MAX;
                            for j in 0..16 {
                                acc &= rv64_orc_b(*words.add(i + j) & filter);
                            }
                            if acc != u64::MAX {
                                break;
                            }
                            i += 16;
                        }
                    }
                    // Exact 8× unrolled fallback handles subset-bit false
                    // positives (`b & !c == 0`, e.g. `'a'` vs `'o'`) at full speed.
                    while i + 8 <= nwords {
                        let mut acc = u64::MAX;
                        for j in 0..8 {
                            let x = *words.add(i + j) & mask;
                            acc &= rv64_orc_b(x) & rv64_orc_b(x ^ needle_masked);
                        }
                        if acc != u64::MAX {
                            break;
                        }
                        i += 8;
                    }
                    while i < nwords {
                        let x = *words.add(i) & mask;
                        if (rv64_orc_b(x) & rv64_orc_b(x ^ needle_masked)) != u64::MAX {
                            break;
                        }
                        i += 1;
                    }
                    return i * 8;
                }
            }
        }
    }

    // Exact 8-byte scalar tail (and host/non-vector fallback).
    // SAFETY: `off..len` is 8-byte aligned inside `src..src + len`.
    unsafe {
        while off < len {
            let w = *(src.add(off).cast::<u64>());
            if word_matches_mode(w, mode) {
                return off;
            }
            off += 8;
        }
    }
    len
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

    #[test]
    fn copy_regs_256_and_copy_pages_offset_preserve_exact_bytes() {
        let mut src_regs = [0usize; 32];
        for (i, slot) in src_regs.iter_mut().enumerate() {
            *slot = 0x1111_0000usize.wrapping_add(i.wrapping_mul(0x0101_0003));
        }
        let mut dst_regs = [0usize; 32];
        // SAFETY: aligned non-overlapping 32-word arrays.
        unsafe { copy_regs_256(src_regs.as_ptr(), dst_regs.as_mut_ptr()) };
        assert_eq!(dst_regs, src_regs);

        const PAGE: usize = crate::mm::paging::PAGE_SIZE;
        let mut s0 = [0u8; PAGE];
        let mut s1 = [0u8; PAGE];
        for i in 0..PAGE {
            s0[i] = ((i * 37 + 11) & 0xff) as u8;
            s1[i] = ((i * 53 + 29) & 0xff) as u8;
        }
        let mut d0 = [0xEEu8; PAGE];
        let mut d1 = [0xEEu8; PAGE];
        let mut d2 = [0xEEu8; PAGE];
        for &off in &[8usize, 13, 128, 4088] {
            d0.fill(0xEE);
            d1.fill(0xEE);
            d2.fill(0xEE);
            let src_bases = [s0.as_ptr() as usize, s1.as_ptr() as usize];
            let dst_bases = [
                d0.as_mut_ptr() as usize,
                d1.as_mut_ptr() as usize,
                d2.as_mut_ptr() as usize,
            ];
            // SAFETY: valid disjoint page buffers with `0 < off < PAGE`.
            unsafe { copy_pages_offset(src_bases.as_ptr(), dst_bases.as_ptr(), 2, off) };
            assert!(d0[..off].iter().all(|&b| b == 0xEE));
            assert_eq!(&d0[off..], &s0[..PAGE - off]);
            assert_eq!(&d1[..off], &s0[PAGE - off..]);
            assert_eq!(&d1[off..], &s1[..PAGE - off]);
            assert_eq!(&d2[..off], &s1[PAGE - off..]);
            assert!(d2[off..].iter().all(|&b| b == 0xEE));
        }

        let mut fp = [0u64; 32];
        // SAFETY: 32 aligned `u64` words.
        assert!(unsafe { is_zero_256_aligned(fp.as_ptr()) });
        for idx in [0usize, 1, 15, 31] {
            fp[idx] = 1;
            // SAFETY: 32 aligned `u64` words.
            assert!(!unsafe { is_zero_256_aligned(fp.as_ptr()) });
            fp[idx] = 0;
        }
    }

    #[test]
    fn fill_sum_and_scan_helpers_match_exact_semantics() {
        let mut buf = [0xAAu8; 640];
        for &off in &[0usize, 1, 7, 8, 15, 31, 32] {
            for &len in &[0usize, 1, 7, 8, 31, 32, 64, 255, 256, 300] {
                for &byte in &[0u8, 0x5Au8, 0xFFu8] {
                    buf.fill(0xAA);
                    // SAFETY: `off + len <= buf.len()`.
                    unsafe { fill_bytes_fast(buf.as_mut_ptr().add(off), len, byte) };
                    assert!(buf[..off].iter().all(|&b| b == 0xAA));
                    assert!(buf[off..off + len].iter().all(|&b| b == byte));
                    assert!(buf[off + len..].iter().all(|&b| b == 0xAA));
                }
            }
        }

        let mut words = [0u64; 64];
        let mut expected_u64 = 0u64;
        for (i, w) in words.iter_mut().enumerate() {
            *w = (i as u64)
                .wrapping_mul(0x9e37_79b9_7f4a_7c15)
                .wrapping_add(17);
            expected_u64 = expected_u64.wrapping_add(*w);
        }
        // SAFETY: aligned 64-word array.
        assert_eq!(
            unsafe { sum_u64_fast(words.as_ptr().cast::<u8>(), words.len() * 8) },
            expected_u64
        );

        let mut i32s = [0i32; 128]; // 512 bytes = 32 strided-16 elements
        let mut expected_i32 = 0i32;
        for (i, v) in i32s.iter_mut().enumerate() {
            *v = (i as i32).wrapping_mul(-123_457).wrapping_add(999);
            if i % 4 == 0 {
                expected_i32 = expected_i32.wrapping_add(*v);
            }
        }
        // SAFETY: aligned 512-byte array.
        assert_eq!(
            unsafe { sum_strided16_i32_fast(i32s.as_ptr().cast::<u8>(), i32s.len() * 4) },
            expected_i32
        );

        // Exhaustively verify ScanMode::Zero, ZeroOrByte, ZeroOrByteCarry, OnlyByte.
        let mut sbuf = [b'a'; 256];
        for pos in [0usize, 7, 8, 15, 63, 64, 127, 128, 248, 255] {
            sbuf.fill(b'a');
            sbuf[pos] = 0;
            // SAFETY: 8-byte aligned 256-byte buffer.
            assert_eq!(
                unsafe { scan_words_fast(sbuf.as_ptr(), sbuf.len(), ScanMode::Zero) },
                pos & !7
            );
            // OnlyByte('z') must NOT stop on NUL.
            assert_eq!(
                unsafe { scan_words_fast(sbuf.as_ptr(), sbuf.len(), ScanMode::OnlyByte(b'z')) },
                sbuf.len()
            );

            sbuf.fill(b'a');
            sbuf[pos] = b'z';
            assert_eq!(
                unsafe { scan_words_fast(sbuf.as_ptr(), sbuf.len(), ScanMode::ZeroOrByte(b'z')) },
                pos & !7
            );
            assert_eq!(
                unsafe { scan_words_fast(sbuf.as_ptr(), sbuf.len(), ScanMode::OnlyByte(b'z')) },
                pos & !7
            );
        }

        // Verify ZeroOrByteCarry catches 0x80 in byte 7 (matches glibc carry SWAR).
        sbuf.fill(b'a');
        sbuf[71] = 0x80; // byte 7 of word 8 (offset 64)
                         // SAFETY: 8-byte aligned 256-byte buffer.
        assert_eq!(
            unsafe { scan_words_fast(sbuf.as_ptr(), sbuf.len(), ScanMode::ZeroOrByteCarry(b'z')) },
            64
        );
        // Byte 6 being 0x80 is NOT masked out and does NOT false-trigger.
        sbuf.fill(b'a');
        sbuf[70] = 0x80;
        assert_eq!(
            unsafe { scan_words_fast(sbuf.as_ptr(), sbuf.len(), ScanMode::ZeroOrByteCarry(b'z')) },
            256
        );
    }
}
