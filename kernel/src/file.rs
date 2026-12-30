//! File requests run on the kernel root, outside trap/user-space borrows.
//!
//! The bootstrap lends a filesystem for the whole family. There is no global
//! mutable volume. Each process owns its cwd and descriptor table; shared open
//! descriptions own offsets. Mutations dispatch only to writable VFS nodes;
//! the default ext4 namespace remains read-only. No user reference survives
//! this inactive-root, sole-hart event boundary.

#[path = "socket_io.rs"]
mod socket_io;
pub(crate) use socket_io::take_udp_yield_hint;

use alloc::{rc::Rc, vec::Vec};
use core::cell::RefCell;
use gensokyo::fd;
use gensokyo::fs::ext4_ro::FsError;
use gensokyo::fs::metadata::{self, Metadata};
use gensokyo::fs::ramfs::Kind;
use gensokyo::fs::vfs::DeviceKind;
pub use gensokyo::fs::vfs::{FileSystem, Node};
use gensokyo::mm::{
    paging::PAGE_SIZE,
    user::{validate_user_range, UserAddressSpace, UserL0Cursor},
};

const AT_FDCWD: i32 = -100;
const AT_SYMLINK_NOFOLLOW: u32 = 0x100;
const AT_SYMLINK_FOLLOW: u32 = 0x400;
const AT_NO_AUTOMOUNT: u32 = 0x800;
const AT_EMPTY_PATH: u32 = 0x1000;
const AT_STATX_SYNC_TYPE: u32 = 0x6000;
const STATX_RESERVED: u32 = 0x8000_0000;
// Linux uapi <linux/fcntl.h> (F_LINUX_SPECIFIC_BASE + 7..=10).
const F_SETPIPE_SZ: i32 = 1031;
const F_GETPIPE_SZ: i32 = 1032;
const F_ADD_SEALS: i32 = 1033;
const F_GET_SEALS: i32 = 1034;
const F_SEAL_SEAL: u32 = 0x0001;
const F_SEAL_SHRINK: u32 = 0x0002;
const F_SEAL_GROW: u32 = 0x0004;
const F_SEAL_WRITE: u32 = 0x0008;
const F_SEAL_ALL: u32 = F_SEAL_SEAL | F_SEAL_SHRINK | F_SEAL_GROW | F_SEAL_WRITE;
const SPLICE_F_MOVE: u32 = 1;
const SPLICE_F_NONBLOCK: u32 = 2;
const SPLICE_F_MORE: u32 = 4;
const SPLICE_F_GIFT: u32 = 8;
const SPLICE_F_VALID: u32 = SPLICE_F_MOVE | SPLICE_F_NONBLOCK | SPLICE_F_MORE | SPLICE_F_GIFT;
// Linux uapi <asm-generic/ioctls.h>: FIONREAD / TIOCINQ.
const FIONREAD: u32 = 0x541B;
// Linux MAX_RW_COUNT bounds byte transfers on both LP64 targets.
const MAX_RW_COUNT: usize = (i32::MAX as usize) & !(PAGE_SIZE - 1);
static ZERO_PAGE: [u8; PAGE_SIZE] = [0; PAGE_SIZE];

/// Cached pure-RAMFS writable parent directory for an uninterrupted fast-syscall
/// slice (`lat_fs` `openat(O_CREAT)` / `unlinkat` hot path). Cleared on every
/// `FastFileGuard::drop` before any slow syscall (`rmdir`/`rename`/`mount`) or
/// thread switch, and invalidated by fast `unlinkat(AT_REMOVEDIR)`.
#[repr(C, align(8))]
struct SliceParentDir {
    bytes: [u8; 128],
    len: usize,
    /// Byte offset inside `bytes[..len]` where the relative prefix after `cwd`
    /// begins (`u8::MAX` if `bytes` is not under `cwd`; `len as u8` if `bytes == cwd`).
    rel_off: u8,
    sgid: bool,
    handle: gensokyo::fs::ramfs::Handle,
    shared_path: Option<Rc<Vec<u8>>>,
    /// Validated independently through the VFS, including mount checks.
    /// Cleared with the child on rmdir, slice end or namespace change.
    ancestor: Option<(usize, gensokyo::fs::ramfs::Handle)>,
}

type ResolvedParentDir<'a> = (
    &'a gensokyo::fs::ramfs::Handle,
    bool,
    Option<&'a Rc<Vec<u8>>>,
);

impl SliceParentDir {
    #[inline]
    fn compute_rel_off(dir_path: &[u8], cwd: &[u8]) -> u8 {
        if dir_path == cwd {
            dir_path.len() as u8
        } else if cwd == b"/" {
            1
        } else if dir_path.len() > cwd.len() + 1
            && &dir_path[..cwd.len()] == cwd
            && dir_path[cwd.len()] == b'/'
        {
            (cwd.len() + 1) as u8
        } else {
            u8::MAX
        }
    }

    #[inline]
    fn resolve<'a>(
        slot: &'a mut Option<Self>,
        fs: &mut dyn FileSystem,
        dir_path: &[u8],
        cwd: &[u8],
        need_shared_path: bool,
    ) -> Option<ResolvedParentDir<'a>> {
        if dir_path.len() <= 1 || dir_path.len() > 127 {
            return None;
        }
        let hit = slot
            .as_ref()
            .is_some_and(|s| s.len == dir_path.len() && &s.bytes[..s.len] == dir_path);
        if !hit {
            let (handle, sgid) = fs.resolve_pure_ram_dir(dir_path)?;
            // Only a pure ancestor with no nested mounts can provide
            // direct siblings. The leaf lookup above remains authoritative.
            let ancestor = dir_path
                .iter()
                .rposition(|&b| b == b'/')
                .filter(|&n| n > 1)
                .and_then(|n| {
                    fs.resolve_pure_ram_dir(&dir_path[..n])
                        .map(|(parent, _)| (n, parent))
                });
            let mut bytes = [0u8; 128];
            bytes[..dir_path.len()].copy_from_slice(dir_path);
            // Store trailing `'/'` at `bytes[len]` so `match_user_leaf_abs`
            // verifies the full prefix + separator in one word-wide compare.
            bytes[dir_path.len()] = b'/';
            let rel_off = Self::compute_rel_off(dir_path, cwd);
            *slot = Some(Self {
                bytes,
                len: dir_path.len(),
                rel_off,
                handle,
                sgid,
                shared_path: None,
                ancestor,
            });
        }
        let entry = slot.as_mut()?;
        if need_shared_path && entry.shared_path.is_none() {
            let mut owned = Vec::new();
            if owned.try_reserve_exact(entry.len).is_ok() {
                owned.extend_from_slice(&entry.bytes[..entry.len]);
                if let Ok(rc) = Rc::try_new(owned) {
                    entry.shared_path = Some(rc);
                }
            }
        }
        Some((&entry.handle, entry.sgid, entry.shared_path.as_ref()))
    }

    /// Out-of-line relative-path matcher (`AT_FDCWD` without leading `'/'`) so
    /// the hot absolute-path matcher (`lat_fs` `/var/tmp/...`) stays tiny with
    /// zero relative-path branch/loop duplication.
    #[inline(never)]
    fn match_user_leaf_rel<'s>(
        &self,
        src: &'s [u8],
        dirfd: i32,
        cwd_validated: bool,
    ) -> Option<&'s [u8]> {
        if dirfd != AT_FDCWD || !cwd_validated || self.rel_off == u8::MAX {
            return None;
        }
        let ro = usize::from(self.rel_off);
        let tail = if ro == self.len {
            src
        } else {
            let rel = &self.bytes[ro..self.len];
            if src.len() < rel.len() + 3
                || !gensokyo::mm::phys::fast_eq_bytes(&src[..rel.len()], rel)
                || src[rel.len()] != b'/'
            {
                return None;
            }
            &src[rel.len() + 1..]
        };
        Self::scan_clean_leaf(tail)
    }

    #[inline(always)]
    fn scan_clean_leaf(tail: &[u8]) -> Option<&[u8]> {
        let limit = tail.len();
        debug_assert!(limit <= 256);
        let ptr = tail.as_ptr();
        let mut i = 0usize;
        while i < limit {
            // SAFETY: `i < limit == tail.len()`.
            let b = unsafe { *ptr.add(i) };
            if b == 0 {
                if i == 0 {
                    return None;
                }
                // SAFETY: `0 < i <= limit == tail.len()`.
                let first = unsafe { *ptr };
                if first == b'.' && (i == 1 || (i == 2 && unsafe { *ptr.add(1) } == b'.')) {
                    return None;
                }
                // SAFETY: `i <= tail.len()`.
                return Some(unsafe { core::slice::from_raw_parts(ptr, i) });
            }
            if b == b'/' {
                return None;
            }
            i += 1;
        }
        None
    }

    /// Zero-call absolute parent-prefix matcher (`bytes[..len + 1]` holds
    /// `"<parent>/"`) returning `(tail_ptr, tail_rem)` inside the validated
    /// user 4 KiB page without running `scan_clean_leaf`.
    #[inline(always)]
    unsafe fn match_user_prefix_abs(
        &self,
        sptr: *const u8,
        rem: usize,
    ) -> Option<(*const u8, usize)> {
        let plen_slash = self.len + 1;
        debug_assert!((2..=128).contains(&plen_slash));
        if rem < plen_slash + 2 {
            return None;
        }
        let bptr = self.bytes.as_ptr();
        #[cfg(target_arch = "loongarch64")]
        {
            if plen_slash >= 8 {
                let mut off = 0usize;
                while off + 8 < plen_slash {
                    // SAFETY: `off + 8 < plen_slash < rem` and `<= 128 == self.bytes.len()`.
                    let a = unsafe { (sptr.add(off) as *const u64).read_unaligned() };
                    let b = unsafe { *(bptr.add(off) as *const u64) };
                    if a != b {
                        return None;
                    }
                    off += 8;
                }
                let tail_off = plen_slash - 8;
                // SAFETY: `tail_off + 8 == plen_slash < rem` and `<= 128`.
                let a = unsafe { (sptr.add(tail_off) as *const u64).read_unaligned() };
                let b = unsafe { (bptr.add(tail_off) as *const u64).read_unaligned() };
                if a != b {
                    return None;
                }
            } else {
                let mut off = 0usize;
                while off < plen_slash {
                    if unsafe { *sptr.add(off) != *bptr.add(off) } {
                        return None;
                    }
                    off += 1;
                }
            }
        }
        #[cfg(not(target_arch = "loongarch64"))]
        {
            let saddr = sptr as usize;
            let shift_bytes = saddr & 7;
            let mut off = 0usize;
            if shift_bytes == 0 {
                while off + 8 <= plen_slash {
                    // SAFETY: `sptr`/`bptr` are 8-byte aligned; `off + 8 <= plen_slash <= 128 < rem`.
                    let a = unsafe { *(sptr.add(off) as *const u64) };
                    let b = unsafe { *(bptr.add(off) as *const u64) };
                    if a != b {
                        return None;
                    }
                    off += 8;
                }
                if off < plen_slash {
                    let shift = (8 - (plen_slash - off)) * 8;
                    // SAFETY: `sptr` is 8-byte aligned inside a 4 KiB page and
                    // `off` is a multiple of 8 with `off < plen_slash <= 128 < rem`.
                    let a = unsafe { *(sptr.add(off) as *const u64) };
                    let b = unsafe { *(bptr.add(off) as *const u64) };
                    if ((a ^ b) << shift) != 0 {
                        return None;
                    }
                }
            } else {
                // Aligned 64-bit shift-merge for unaligned user pointers (87.5% of
                // `lat_fs` paths) without any byte-by-byte loop or page over-read.
                let base = (saddr & !7) as *const u8;
                let s_bits = shift_bytes * 8;
                let r_bits = 64 - s_bits;
                // SAFETY: `base` is 8-byte aligned inside the same 4 KiB page as `sptr`.
                let mut cur = unsafe { *(base as *const u64) };
                while off + 8 <= plen_slash {
                    // SAFETY: `saddr + off + 8 <= saddr + plen_slash <= page_end - 2`
                    // and `shift_bytes >= 1`, so `base + off + 9 <= page_end - 2`;
                    // both `base + off` and `page_end` are 8-byte aligned, guaranteeing
                    // `base + off + 16 <= page_end` stays strictly within the page.
                    let next = unsafe { *(base.add(off + 8) as *const u64) };
                    let a = (cur >> s_bits) | (next << r_bits);
                    let b = unsafe { *(bptr.add(off) as *const u64) };
                    if a != b {
                        return None;
                    }
                    cur = next;
                    off += 8;
                }
                let rem_tail = plen_slash - off;
                if rem_tail != 0 {
                    let a = if rem_tail <= 8 - shift_bytes {
                        cur >> s_bits
                    } else {
                        // SAFETY: `shift_bytes + rem_tail >= 9`, so
                        // `base + off + 9 <= saddr + plen_slash <= page_end - 2`,
                        // guaranteeing `base + off + 16 <= page_end`.
                        let next = unsafe { *(base.add(off + 8) as *const u64) };
                        (cur >> s_bits) | (next << r_bits)
                    };
                    let b = unsafe { *(bptr.add(off) as *const u64) };
                    let mask_shift = (8 - rem_tail) * 8;
                    if ((a ^ b) << mask_shift) != 0 {
                        return None;
                    }
                }
            }
        }
        // SAFETY: `plen_slash + 2 <= rem`.
        Some((unsafe { sptr.add(plen_slash) }, rem - plen_slash))
    }

    /// Fused NUL-scan + slash/dot validation + `u64` pack for leaf names of
    /// length `1..=8` inside a validated user 4 KiB page, returning `(word, len)`
    /// directly in two registers with minimal register pressure.
    #[cfg(not(feature = "perf-profile"))]
    #[inline(always)]
    unsafe fn scan_pack_clean_leaf_le8(ptr: *const u8, rem: usize) -> Option<(u64, usize)> {
        if rem < 2 {
            return None;
        }
        if rem >= 8 {
            // SAFETY: the entire word is readable on the validated page.
            // RV64 uses aligned loads even for an unaligned leaf pointer.
            #[cfg(target_arch = "riscv64")]
            let word = unsafe {
                let shift = (ptr as usize & 7) * 8;
                let base = (ptr as usize & !7) as *const u64;
                if shift == 0 {
                    *base
                } else {
                    (*base >> shift) | (*base.add(1) << (64 - shift))
                }
            };
            #[cfg(not(target_arch = "riscv64"))]
            let word = unsafe { ptr.cast::<u64>().read_unaligned() };
            // Borrow propagation can mark bytes above the first NUL,
            // never bytes below it. Ignore all bytes after the terminator.
            let zeros = |x: u64| x.wrapping_sub(0x0101_0101_0101_0101) & !x & 0x8080_8080_8080_8080;
            let nul = zeros(word);
            if nul != 0 {
                let n = (nul.trailing_zeros() / 8) as usize;
                if n == 0 {
                    return None;
                }
                let w = word & ((1u64 << (8 * n)) - 1);
                if zeros(w ^ 0x2f2f_2f2f_2f2f_2f2f) != 0 || w == 0x2e || w == 0x2e2e {
                    return None;
                }
                return Some((w, n));
            }
        }
        let lim = rem.min(9);
        let mut w = 0u64;
        let mut i = 0usize;
        while i < lim {
            // SAFETY: `i < lim <= rem` lies inside the validated user page.
            let b = unsafe { *ptr.add(i) };
            if b == 0 {
                if i == 0 {
                    return None;
                }
                if (w as u8) == b'.' && (i == 1 || (i == 2 && ((w >> 8) as u8) == b'.')) {
                    return None;
                }
                return Some((w, i));
            }
            if b == b'/' || i == 8 {
                return None;
            }
            w |= u64::from(b) << (i * 8);
            i += 1;
        }
        None
    }

    /// Zero-call absolute-path matcher against this cached parent directory
    /// (`bytes[..len + 1]` holds `"<parent>/"`).
    #[inline(always)]
    fn match_user_leaf_abs<'s>(&self, src: &'s [u8]) -> Option<&'s [u8]> {
        // SAFETY: `src` is a live validated slice inside a single user page.
        let (tail_ptr, tail_rem) = unsafe { self.match_user_prefix_abs(src.as_ptr(), src.len())? };
        let tail = unsafe { core::slice::from_raw_parts(tail_ptr, tail_rem) };
        Self::scan_clean_leaf(tail)
    }

    /// Match a raw NUL-terminated user path slice directly against this cached
    /// parent directory (both canonical absolute paths and `AT_FDCWD` relative
    /// paths when `cwd_validated`), returning the validated leaf filename slice
    /// with zero stack copy and zero path-walk.
    #[inline(always)]
    fn match_user_leaf<'s>(
        &self,
        src: &'s [u8],
        dirfd: i32,
        cwd_validated: bool,
    ) -> Option<&'s [u8]> {
        if src.is_empty() {
            return None;
        }
        // SAFETY: `src` is non-empty.
        if unsafe { *src.as_ptr() } != b'/' {
            return self.match_user_leaf_rel(src, dirfd, cwd_validated);
        }
        self.match_user_leaf_abs(src)
    }

    /// Match an absolute sibling without another walk from the root.
    /// The old cached path may still be referenced by open descriptors,
    /// so drop only our Rc and rebuild the spelling for the new child.
    #[inline(never)]
    fn sibling_leaf<'s>(&mut self, src: &'s [u8], cwd: &[u8]) -> Option<&'s [u8]> {
        let (n, parent) = self.ancestor.as_ref()?;
        let start = *n + 1;
        let rest = src.strip_prefix(&self.bytes[..start])?;
        let slash = rest.iter().position(|&b| b == b'/' || b == 0)?;
        let len = start + slash;
        if slash == 0 || rest[0] == b'.' || rest[slash] != b'/' || len >= self.bytes.len() {
            return None;
        }
        let leaf = Self::scan_clean_leaf(&rest[slash + 1..])?;
        let (child, sgid) = parent.lookup_clean_dir_child(&rest[..slash])?;
        if sgid {
            return None;
        }
        self.bytes[start..=len].copy_from_slice(&rest[..=slash]);
        self.len = len;
        self.rel_off = Self::compute_rel_off(&self.bytes[..len], cwd);
        self.shared_path = None;
        self.sgid = sgid;
        self.handle = child;
        Some(leaf)
    }

    #[inline(never)]
    fn ensure_shared_path_cold(&mut self) -> Option<&Rc<Vec<u8>>> {
        if self.shared_path.is_none() {
            let mut owned = Vec::new();
            owned.try_reserve_exact(self.len).ok()?;
            owned.extend_from_slice(&self.bytes[..self.len]);
            self.shared_path = Some(Rc::try_new(owned).ok()?);
        }
        self.shared_path.as_ref()
    }

    #[inline(never)]
    fn make_node_path_slow(&self, name: &[u8]) -> Option<NodePath> {
        let total = self.len + 1 + name.len();
        if total <= 30 {
            let mut bytes = [0u8; 30];
            bytes[..self.len].copy_from_slice(&self.bytes[..self.len]);
            bytes[self.len] = b'/';
            bytes[self.len + 1..total].copy_from_slice(name);
            return Some(NodePath::Inline {
                bytes,
                len: total as u8,
            });
        }
        let mut v = Vec::new();
        v.try_reserve_exact(total).ok()?;
        v.extend_from_slice(&self.bytes[..self.len]);
        v.push(b'/');
        v.extend_from_slice(name);
        Some(NodePath::Owned(v))
    }

    /// Construct a `NodePath` for `self/name` without a 256-byte stack buffer,
    /// parent-path `memcpy`, or per-file heap allocation whenever `name.len() <= 15`.
    #[inline(always)]
    fn make_node_path(&mut self, name: &[u8]) -> Option<NodePath> {
        let n = name.len();
        if n <= 15 {
            let parent_rc = match self.shared_path.as_ref() {
                Some(rc) => rc,
                None => self.ensure_shared_path_cold()?,
            };
            let parent = Rc::clone(parent_rc);
            let mut words = [0u64, (n as u64) << 56];
            let dst = words.as_mut_ptr().cast::<u8>();
            let mut i = 0usize;
            while i < n {
                // SAFETY: `i < n <= 15`, `name.len() == n`, `dst` covers 16 writable bytes.
                unsafe { *dst.add(i) = *name.get_unchecked(i) };
                i += 1;
            }
            return Some(NodePath::Joined { parent, words });
        }
        self.make_node_path_slow(name)
    }
}

/// Split a clean canonical absolute path `/a/b/c` into `("/a/b", "c")`.
#[inline]
fn split_fast_parent(path: &[u8]) -> Option<(&[u8], &[u8])> {
    if path.len() <= 1 || path[0] != b'/' {
        return None;
    }
    let slash = path.iter().rposition(|&b| b == b'/')?;
    let name = &path[slash + 1..];
    if name.is_empty() || name == b"." || name == b".." || slash == 0 {
        return None;
    }
    Some((&path[..slash], name))
}

/// Scoped to the current FastFileGuard. The pathname survives fd changes,
/// but any operation that might replace a descriptor clears its ready bits.
pub(crate) struct SliceCache {
    path: Option<SliceLookup>,
    parent_dir: Option<SliceParentDir>,
    regular: [u64; fd::MAX_FDS / 64],
    regular_dirty: bool,
    cwd_validated: bool,
    /// Single-slot cached readable user page `(tlb_tag, va_page, pa_page)` for
    /// zero-walk path string reads in `fast_abs_path` and `fast_at_path`.
    path_page: (u64, usize, usize),
    /// Single-slot cached private user page `(tlb_tag, va_page, pa_rw)` (bit 0
    /// set iff writable) for zero-walk `pselect6` fd_set access.
    select_page: (u64, usize, usize),
    /// Separate cached private user page `(tlb_tag, va_page, pa_rw)` for
    /// `pselect6` timeout/sigmask so stack `timespec` never evicts heap/BSS `fd_set`.
    select_ts_page: (u64, usize, usize),
}

impl SliceCache {
    pub const fn new() -> Self {
        Self {
            path: None,
            parent_dir: None,
            regular: [0; fd::MAX_FDS / 64],
            regular_dirty: false,
            cwd_validated: false,
            path_page: (u64::MAX, usize::MAX, 0),
            select_page: (u64::MAX, usize::MAX, 0),
            select_ts_page: (u64::MAX, usize::MAX, 0),
        }
    }

    #[inline]
    pub fn invalidate_fds(&mut self) {
        if self.regular_dirty {
            self.regular.fill(0);
            self.regular_dirty = false;
        }
    }

    #[inline(never)]
    fn clear_path_cold(&mut self) {
        self.path = None;
    }

    #[inline(always)]
    pub fn invalidate_path(&mut self) {
        if self.path.is_some() {
            self.clear_path_cold();
        }
    }

    /// Cheaply reset only touched fields on `FastFileGuard::drop` so traps that
    /// never used the slice cache (e.g. `SIGSEGV`, `kill`, pipe blocks) pay
    /// two branches instead of overwriting ~200 bytes.
    #[inline]
    pub fn reset(&mut self) {
        if self.path.is_some() {
            self.path = None;
        }
        if self.parent_dir.is_some() {
            self.parent_dir = None;
        }
        if self.regular_dirty {
            self.regular.fill(0);
            self.regular_dirty = false;
        }
        self.cwd_validated = false;
        if self.path_page.1 != usize::MAX {
            self.path_page.1 = usize::MAX;
        }
        if self.select_page.1 != usize::MAX {
            self.select_page.1 = usize::MAX;
        }
        if self.select_ts_page.1 != usize::MAX {
            self.select_ts_page.1 = usize::MAX;
        }
    }
}

/// Caching metadata returned by `dispatch_express_fstat*` / `dispatch_express_statx`
/// so `express_stat_rust` can prime `STAT_ASM_CTX` without re-walking page tables.
pub(crate) enum ExpressStatHit {
    /// Stat succeeded for a cacheable non-`/proc` filesystem node via fd (`empty_pa == 0`
    /// for `fstat(80)`, or direct-map address of the user `""` byte for `AT_EMPTY_PATH`).
    Fd { empty_pa: usize },
    /// Stat succeeded for a cacheable non-`/proc` filesystem node via absolute path.
    AbsPath {
        path_pa_page: usize,
        path_len: usize,
    },
    /// Stat succeeded (or returned an error code) for an uncacheable target (pipe/socket/etc.).
    Uncacheable(i64),
}

/// Caching metadata returned by `dispatch_fast_pselect6_express` when a
/// single-set `pselect6(72)` call polls only regular files (all bits ready and
/// unmodified) with 8-byte-aligned single-page user buffers so `express_pselect6_rust`
/// can prime `SELECT_ASM_CTX` without re-walking page tables.
pub(crate) struct SelectPrimeInfo {
    pub nfds: i64,
    pub set_va: usize,
    pub set_pa: usize,
    pub ts_va: usize,
    pub ts_pa: usize,
    pub sig_va: usize,
    pub sig_pa: usize,
    pub w0: u64,
    pub w1: u64,
    pub w0_out: u64,
    pub w1_out: u64,
    pub ready_count: usize,
    pub set_is_write: bool,
    pub two_words: bool,
}

/// Path storage for open `Target::Node` descriptions. `Inline` avoids heap
/// allocation for paths `<= 30` bytes, `Joined` combines a cached shared parent
/// directory `Rc` with an inline `<= 15`-byte filename (zero per-file heap
/// alloc for `lat_fs` paths like `/var/tmp/lat_fs_123_abcdef/0/99`) while
/// keeping `size_of::<NodePath>()` strictly `<= 32` B (zero growth in `OpenFiles`).
#[derive(Clone)]
pub enum NodePath {
    Owned(Vec<u8>),
    Shared(Rc<Vec<u8>>),
    Inline {
        bytes: [u8; 30],
        len: u8,
    },
    Joined {
        parent: Rc<Vec<u8>>,
        /// Little-endian inline leaf name (`<= 15` bytes in `0..15`, length in
        /// top byte `words[1] >> 56`) so `openat` writes 2 aligned `sd` stores.
        words: [u64; 2],
    },
}

const _: () = assert!(core::mem::size_of::<NodePath>() <= 32);

impl NodePath {
    #[inline]
    fn from_slice(path: &[u8]) -> Option<Self> {
        if path.len() <= 30 {
            let mut bytes = [0u8; 30];
            bytes[..path.len()].copy_from_slice(path);
            Some(Self::Inline {
                bytes,
                len: path.len() as u8,
            })
        } else {
            let mut v = Vec::new();
            v.try_reserve_exact(path.len()).ok()?;
            v.extend_from_slice(path);
            Some(Self::Owned(v))
        }
    }

    #[inline]
    fn from_parent_and_name(
        parent: Option<&Rc<Vec<u8>>>,
        name: &[u8],
        full_path: &[u8],
    ) -> Option<Self> {
        if full_path.len() <= 30 {
            let mut bytes = [0u8; 30];
            bytes[..full_path.len()].copy_from_slice(full_path);
            return Some(Self::Inline {
                bytes,
                len: full_path.len() as u8,
            });
        }
        if name.len() <= 15 {
            if let Some(parent_rc) = parent {
                let mut words = [0u64, (name.len() as u64) << 56];
                // SAFETY: `name.len() <= 15 < 16`, `words` is 16 writable bytes.
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        name.as_ptr(),
                        words.as_mut_ptr().cast::<u8>(),
                        name.len(),
                    );
                }
                return Some(Self::Joined {
                    parent: Rc::clone(parent_rc),
                    words,
                });
            }
        }
        Self::from_slice(full_path)
    }

    fn to_vec(&self) -> Vec<u8> {
        match self {
            Self::Owned(v) => v.clone(),
            Self::Shared(s) => (**s).clone(),
            Self::Inline { bytes, len } => bytes[..usize::from(*len)].to_vec(),
            Self::Joined { parent, words } => {
                let n = (words[1] >> 56) as usize;
                // SAFETY: `n <= 15`, `words` is 16 contiguous initialized bytes.
                let name = unsafe { core::slice::from_raw_parts(words.as_ptr().cast::<u8>(), n) };
                let mut out = Vec::with_capacity(parent.len() + 1 + n);
                out.extend_from_slice(parent);
                out.push(b'/');
                out.extend_from_slice(name);
                out
            }
        }
    }

    fn try_to_vec(&self) -> Result<Vec<u8>, i64> {
        let mut out = Vec::new();
        match self {
            Self::Owned(v) => {
                out.try_reserve_exact(v.len()).map_err(|_| -12)?;
                out.extend_from_slice(v);
            }
            Self::Shared(s) => {
                out.try_reserve_exact(s.len()).map_err(|_| -12)?;
                out.extend_from_slice(s);
            }
            Self::Inline { bytes, len } => {
                let n = usize::from(*len);
                out.try_reserve_exact(n).map_err(|_| -12)?;
                out.extend_from_slice(&bytes[..n]);
            }
            Self::Joined { parent, words } => {
                let n = (words[1] >> 56) as usize;
                // SAFETY: `n <= 15`, `words` is 16 contiguous initialized bytes.
                let name = unsafe { core::slice::from_raw_parts(words.as_ptr().cast::<u8>(), n) };
                out.try_reserve_exact(parent.len() + 1 + n)
                    .map_err(|_| -12)?;
                out.extend_from_slice(parent);
                out.push(b'/');
                out.extend_from_slice(name);
            }
        }
        Ok(out)
    }

    #[inline]
    fn with_bytes<R>(&self, f: impl FnOnce(&[u8]) -> R) -> R {
        match self {
            Self::Owned(v) => f(v),
            Self::Shared(s) => f(s),
            Self::Inline { bytes, len } => f(&bytes[..usize::from(*len)]),
            Self::Joined { parent, words } => {
                let n = (words[1] >> 56) as usize;
                // SAFETY: `n <= 15`, `words` is 16 contiguous initialized bytes.
                let name = unsafe { core::slice::from_raw_parts(words.as_ptr().cast::<u8>(), n) };
                let total = parent.len() + 1 + n;
                if total <= 256 {
                    let mut buf = [0u8; 256];
                    buf[..parent.len()].copy_from_slice(parent);
                    buf[parent.len()] = b'/';
                    buf[parent.len() + 1..total].copy_from_slice(name);
                    f(&buf[..total])
                } else {
                    let owned = self.to_vec();
                    f(&owned)
                }
            }
        }
    }

    fn copy_prefix_into(&self, dst: &mut [u8]) {
        self.with_bytes(|p| {
            let n = p.len().min(dst.len());
            dst[..n].copy_from_slice(&p[..n]);
        });
    }
}

impl From<Vec<u8>> for NodePath {
    #[inline]
    fn from(v: Vec<u8>) -> Self {
        Self::Owned(v)
    }
}

/// One positive pathname resolution for an uninterrupted fast-syscall slice.
/// The guard must discard this before any namespace mutation or thread switch.
/// Cache the owned node only: data, permissions and timestamps remain live.
struct SliceLookup {
    bytes: [u8; 128],
    len: usize,
    follow: bool,
    writable: bool,
    nosymfollow: bool,
    node: Node,
    shared_path: Option<Rc<Vec<u8>>>,
}

struct ResolvedSlice {
    node: Node,
    writable: bool,
    nosymfollow: bool,
    shared_path: Option<Rc<Vec<u8>>>,
}

impl SliceLookup {
    /// Zero-clone lookup returning a borrowed `Node` on cache hit (used by
    /// express `newfstatat`/`statx` so `Simple stat` avoids cloning and
    /// dropping `Rc<ramfs::Node>` and `Rc<Vec<u8>>` every call).
    fn resolve_node_ref<'s>(
        slot: &'s mut Option<Self>,
        fs: &mut dyn FileSystem,
        path: &[u8],
        follow: bool,
    ) -> Option<&'s Node> {
        let hit = slot.as_ref().is_some_and(|h| {
            h.follow == follow && h.len == path.len() && &h.bytes[..h.len] == path
        });
        if !hit {
            let resolved = Self::resolve(slot, fs, path, follow)?;
            if slot.as_ref().is_some_and(|h| {
                h.follow == follow && h.len == path.len() && &h.bytes[..h.len] == path
            }) {
                return slot.as_ref().map(|h| &h.node);
            }
            drop(resolved);
            return None;
        }
        slot.as_ref().map(|h| &h.node)
    }

    fn resolve(
        slot: &mut Option<Self>,
        fs: &mut dyn FileSystem,
        path: &[u8],
        follow: bool,
    ) -> Option<ResolvedSlice> {
        if let Some(hit) = slot {
            if hit.follow == follow && &hit.bytes[..hit.len] == path {
                return Some(ResolvedSlice {
                    node: hit.node.clone(),
                    writable: hit.writable,
                    nosymfollow: hit.nosymfollow,
                    shared_path: hit.shared_path.clone(),
                });
            }
        }
        let node = if follow {
            fs.lookup(path)
        } else {
            fs.lookup_nofollow(path)
        }
        .ok()?;
        let writable = fs.writable(&node);
        let nosymfollow = fs.is_path_nosymfollow(path);
        let mut shared_path = None;
        // Exclude procfs, devices and mounts with backend-specific lifetimes.
        // The caller has validated and recopied the name from user memory.
        if path.len() <= 128 && matches!(node, Node::Memory(_) | Node::Disk(_)) && node.is_regular()
        {
            let mut bytes = [0; 128];
            bytes[..path.len()].copy_from_slice(path);
            let mut owned = Vec::new();
            if owned.try_reserve_exact(path.len()).is_ok() {
                owned.extend_from_slice(path);
                if let Ok(rc) = Rc::try_new(owned) {
                    shared_path = Some(rc);
                }
            }
            *slot = Some(Self {
                bytes,
                len: path.len(),
                follow,
                writable,
                nosymfollow,
                node: node.clone(),
                shared_path: shared_path.clone(),
            });
        }
        Some(ResolvedSlice {
            node,
            writable,
            nosymfollow,
            shared_path,
        })
    }
}

pub enum Target {
    Input,
    Output,
    Node {
        node: Node,
        path: NodePath,
    },
    Pipe(gensokyo::pipe::Endpoint),
    Socket(Rc<RefCell<socket_io::Socket>>),
    EventFd(Rc<RefCell<crate::event_io::EventFd>>),
    TimerFd(Rc<RefCell<crate::event_io::TimerFd>>),
    Epoll(Rc<RefCell<crate::event_io::EpollInstance>>),
    PidFd {
        pid: u32,
        exited: Rc<core::cell::Cell<bool>>,
    },
    Mqueue(Rc<RefCell<gensokyo::mqueue::Mqueue>>),
    SignalFd(Rc<core::cell::Cell<u64>>),
    Inotify(Rc<RefCell<gensokyo::inotify::InotifyInstance>>),
    Fanotify(Rc<RefCell<gensokyo::fanotify::FanotifyInstance>>),
    /// Non-spliceable anonymous kernel file handles (`fanotify_init`,
    /// `userfaultfd`, `fsopen`/`fspick`, `open_tree`, `memfd_secret`).
    AnonHandle(u8),
}

pub enum FileOutcome {
    Return(i64),
    Wait(Option<u64>),
    Signal(u8),
}

#[derive(Clone, Copy)]
pub struct FsCred {
    pub uid: u32,
    pub euid: u32,
    pub fsuid: u32,
    pub gid: u32,
    pub egid: u32,
    pub fsgid: u32,
    pub cap_sys_resource: bool,
    pub cap_dac_read_search: bool,
    pub cap_net_bind_service: bool,
}

impl Default for FsCred {
    fn default() -> Self {
        Self {
            uid: 0,
            euid: 0,
            fsuid: 0,
            gid: 0,
            egid: 0,
            fsgid: 0,
            cap_sys_resource: true,
            cap_dac_read_search: true,
            cap_net_bind_service: true,
        }
    }
}

fn dac_allows(uid: u32, gid: u32, meta: &Metadata, want: u32) -> bool {
    if want == 0 {
        return true;
    }
    if uid == 0 {
        // Root can always read/write (subject to mount writability) and search
        // directories; executing a regular file still requires an execute bit.
        if want & 1 != 0 && (meta.mode & 0o170000) == 0o100000 {
            return meta.mode & 0o111 != 0;
        }
        return true;
    }
    let perm = if uid == meta.uid {
        (meta.mode >> 6) & 7
    } else if gid == meta.gid {
        (meta.mode >> 3) & 7
    } else {
        meta.mode & 7
    };
    (perm & want) == want
}

type FifoEntry = ((u64, u64), gensokyo::pipe::FifoChannel);
type XattrEntry = ((u64, u64), Vec<u8>, Vec<u8>);
type FileHandleEntry = (u64, u64, Vec<u8>);
type MknodSpecialEntry = ((u64, u64), u32, u64);

struct LoopDeviceState {
    backing: Node,
    offset: u64,
    sizelimit: u64,
    flags: u32,
    file_name: [u8; 64],
}

struct AioContext {
    id: u64,
    events: alloc::collections::VecDeque<[u8; 32]>,
}

struct SharedFsState {
    fifos: RefCell<Vec<FifoEntry>>,
    memfd_seals: RefCell<Vec<(u64, u32)>>,
    xattrs: RefCell<Vec<XattrEntry>>,
    mqueues: RefCell<gensokyo::mqueue::MqueueTable>,
    inotify_hub: RefCell<gensokyo::inotify::InotifyHub>,
    fanotify_hub: RefCell<gensokyo::fanotify::FanotifyHub>,
    keyring: RefCell<gensokyo::keyring::KeyringStore>,
    aio_ctxs: RefCell<Vec<AioContext>>,
    next_aio_id: core::cell::Cell<u64>,
    file_handles: RefCell<Vec<FileHandleEntry>>,
    loop0: RefCell<Option<LoopDeviceState>>,
    mknod_specials: RefCell<Vec<MknodSpecialEntry>>,
    fsize_limit: core::cell::Cell<u64>,
}

pub struct Files<'a> {
    table: fd::Table<'a, Target>,
    cwd: Vec<u8>,
    cwd_node: Option<Node>,
    umask: u32,
    cred: FsCred,
    network: Rc<RefCell<socket_io::Network>>,
    shared: Rc<SharedFsState>,
}

fn copy_bytes(bytes: &[u8]) -> Result<Vec<u8>, i64> {
    let mut out = Vec::new();
    out.try_reserve_exact(bytes.len()).map_err(|_| -12)?;
    out.extend_from_slice(bytes);
    Ok(out)
}

fn fd_error(error: fd::Error) -> i64 {
    match error {
        fd::Error::BadFd => -9,
        fd::Error::InvalidMinimum => -22,
        fd::Error::TableFull => -24,
        fd::Error::OpenFilesFull => -23,
        fd::Error::NoMemory | fd::Error::RefOverflow => -12,
    }
}

pub(crate) fn fs_error_pub(error: FsError) -> i64 {
    fs_error(error)
}

pub(crate) fn fs_error(error: FsError) -> i64 {
    match error {
        FsError::ReadOnly => -30,
        FsError::CrossDevice => -18,
        FsError::AlreadyExists => -17,
        FsError::DirectoryNotEmpty => -39,
        FsError::NoSpace => -28,
        FsError::FileTooLarge => -27,
        FsError::Busy => -16,
        FsError::InvalidName => -22,
        FsError::Loop => -40,
        FsError::Permission => -1,
        FsError::NotFound => -2,
        FsError::NotDirectory => -20,
        FsError::IsDirectory => -21,
        FsError::NoMemory | FsError::Exhausted => -12,
        FsError::InvalidPath(_) | FsError::TooLarge | FsError::RequestTooLarge => -36,
        FsError::Unsupported(_) | FsError::UnsupportedFeature(_) => -95,
        FsError::Overflow => -75,
        _ => -5,
    }
}

const FAST_IOV: usize = 8;

/// Bounded snapshot of user `iovec` descriptors taken at the inactive-root
/// boundary before scatter copyout so output writes aliasing the table cannot
/// corrupt later vector entries. Common small calls avoid heap allocation.
enum IovSnapshot {
    Inline {
        len: usize,
        items: [(usize, usize); FAST_IOV],
    },
    Heap(Vec<(usize, usize)>),
}

impl IovSnapshot {
    fn empty() -> Self {
        Self::Inline {
            len: 0,
            items: [(0, 0); FAST_IOV],
        }
    }

    fn as_slice(&self) -> &[(usize, usize)] {
        match self {
            Self::Inline { len, items } => &items[..*len],
            Self::Heap(vectors) => vectors.as_slice(),
        }
    }
}

impl<'a> Files<'a> {
    #[inline(always)]
    pub(crate) fn fd_gen(&self) -> u64 {
        self.table.mutation_gen()
    }

    pub fn set_cred(&mut self, cred: FsCred, fsize_limit: u64) {
        self.cred = cred;
        self.shared.fsize_limit.set(fsize_limit);
    }

    pub fn open_pidfd(
        &mut self,
        pool: &'a fd::OpenFiles<Target>,
        pid: u32,
        exited: Rc<core::cell::Cell<bool>>,
        nonblock: bool,
        nofile: usize,
    ) -> Result<i64, i64> {
        let flags = if nonblock { 0x800 } else { 0 };
        self.table
            .open_limited(pool, Target::PidFd { pid, exited }, flags, true, nofile)
            .map(|fd| fd as i64)
            .map_err(fd_error)
    }

    pub fn pidfd_pid(&self, fd: usize, caller_pid: u32) -> Result<u32, i64> {
        let description = self.table.description(fd).map_err(fd_error)?;
        match &description.object {
            Target::PidFd { pid, .. } => Ok(*pid),
            Target::Node { node, path } if node.is_directory() => {
                // Linux pidfd_send_signal(2) also accepts /proc/<pid> and /proc/self directory fds.
                path.with_bytes(|path_bytes| {
                    let trimmed = path_bytes.strip_suffix(b"/").unwrap_or(path_bytes);
                    if trimmed == b"/proc/self" {
                        return Ok(caller_pid);
                    }
                    if let Some(rest) = trimmed.strip_prefix(b"/proc/") {
                        if !rest.is_empty() && rest.iter().all(|b| b.is_ascii_digit()) {
                            if let Ok(s) = core::str::from_utf8(rest) {
                                if let Ok(pid) = s.parse::<u32>() {
                                    return Ok(pid);
                                }
                            }
                        }
                    }
                    Err(-9)
                })
            }
            _ => Err(-9),
        }
    }

    fn inotify_emit(
        &self,
        filesystem: &mut dyn FileSystem,
        path: &[u8],
        node: Option<&Node>,
        mask: u32,
        cookie: u32,
    ) {
        let has_inotify = self.shared.inotify_hub.borrow().has_watches();
        let has_fanotify = self.shared.fanotify_hub.borrow().has_marks();
        if !has_inotify && !has_fanotify {
            return;
        }
        if has_fanotify {
            if let Some(n) = node {
                if let Ok((dev, meta)) = filesystem.metadata(n) {
                    let pid =
                        gensokyo::task::current::identity().map_or(1, |id| id.pid().get() as i32);
                    self.shared.fanotify_hub.borrow_mut().notify(
                        dev,
                        meta.inode,
                        n.is_directory(),
                        u64::from(mask),
                        pid,
                        path,
                    );
                }
            }
        }
        if !has_inotify {
            return;
        }
        let mut hub = self.shared.inotify_hub.borrow_mut();
        const PARENT_ONLY_INOTIFY: u32 = gensokyo::inotify::IN_CREATE
            | gensokyo::inotify::IN_DELETE
            | gensokyo::inotify::IN_MOVED_FROM
            | gensokyo::inotify::IN_MOVED_TO;
        if mask & PARENT_ONLY_INOTIFY == 0 {
            if let Some(n) = node {
                let is_dir = if n.is_directory() {
                    gensokyo::inotify::IN_ISDIR
                } else {
                    0
                };
                if let Ok((dev, meta)) = filesystem.metadata(n) {
                    hub.notify(dev, meta.inode, mask | is_dir, cookie, &[]);
                }
            }
        }
        // Also notify parent directory watchers with the basename.
        let trimmed = if path.len() > 1 && path.ends_with(b"/") {
            &path[..path.len() - 1]
        } else {
            path
        };
        if let Some(slash) = trimmed.iter().rposition(|&b| b == b'/') {
            let parent_path = if slash == 0 {
                b"/" as &[u8]
            } else {
                &trimmed[..slash]
            };
            let base = &trimmed[slash + 1..];
            if !base.is_empty() {
                if let Ok(parent_node) = filesystem.lookup(parent_path) {
                    if let Ok((pdev, pmeta)) = filesystem.metadata(&parent_node) {
                        let is_dir = if node.is_some_and(Node::is_directory) {
                            gensokyo::inotify::IN_ISDIR
                        } else {
                            0
                        };
                        hub.notify(pdev, pmeta.inode, mask | is_dir, cookie, base);
                    }
                }
            }
        }
    }

    /// Return a stable kernel-object identity for `kcmp(KCMP_FILE)`.
    pub fn kcmp_file_id(&self, fd: usize) -> Result<usize, i64> {
        let desc = self.table.description(fd).map_err(fd_error)?;
        Ok(&*desc as *const _ as usize)
    }

    pub fn pidfd_info(&self, fd: usize) -> Result<(u32, bool), i64> {
        let description = self.table.description(fd).map_err(fd_error)?;
        match &description.object {
            Target::PidFd { pid, .. } => Ok((*pid, description.status_flags & 0x800 != 0)),
            _ => Err(-9),
        }
    }

    pub fn signalfd_info(&self, fd: usize) -> Option<(u64, bool)> {
        let description = self.table.description(fd).ok()?;
        match &description.object {
            Target::SignalFd(mask) => Some((mask.get(), description.status_flags & 0x800 != 0)),
            _ => None,
        }
    }

    pub fn dup_from_other(
        &mut self,
        other: &Self,
        target_fd: usize,
        cloexec: bool,
        nofile: usize,
    ) -> Result<i64, i64> {
        self.table
            .duplicate_from_other_limited(&other.table, target_fd, cloexec, nofile)
            .map(|fd| fd as i64)
            .map_err(fd_error)
    }

    fn stamp_owner(&self, filesystem: &mut dyn FileSystem, path: &[u8], node: &Node, is_dir: bool) {
        let trimmed = {
            let mut end = path.len();
            while end > 1 && path[end - 1] == b'/' {
                end -= 1;
            }
            &path[..end]
        };
        let parent_path = match trimmed.iter().rposition(|&b| b == b'/') {
            Some(0) | None => b"/".as_slice(),
            Some(pos) => &trimmed[..pos],
        };
        let mut gid = self.cred.fsgid;
        let mut inherit_sgid = false;
        if let Ok(parent) = filesystem.lookup(parent_path) {
            if let Ok((_, pmeta)) = filesystem.metadata(&parent) {
                if pmeta.mode & 0o2000 != 0 {
                    gid = pmeta.gid;
                    inherit_sgid = true;
                }
            }
        }
        let orig_mode = filesystem.metadata(node).ok().map(|(_, m)| m.mode & 0o7777);
        if self.cred.fsuid != 0 || gid != 0 {
            let _ = filesystem.chown(node, self.cred.fsuid, gid);
        }
        if let Some(mut mode) = orig_mode {
            if is_dir && inherit_sgid {
                mode |= 0o2000;
            } else if !is_dir
                && mode & 0o2000 != 0
                && self.cred.fsuid != 0
                && self.cred.fsgid != gid
            {
                mode &= !0o2000;
            }
            let _ = filesystem.chmod(node, mode);
        }
    }

    /// Check UNIX DAC search (`X_OK`) on ancestor directories and optional
    /// write (`W_OK | X_OK`) on the immediate parent directory when `uid != 0`.
    fn check_path_access(
        &self,
        fs: &mut Option<&mut dyn FileSystem>,
        path: &[u8],
        uid: u32,
        gid: u32,
        need_parent_write: bool,
    ) -> Result<(), i64> {
        if uid == 0 {
            return Ok(());
        }
        let Some(filesystem) = fs.as_deref_mut() else {
            return Ok(());
        };
        let trimmed = {
            let mut end = path.len();
            while end > 1 && path[end - 1] == b'/' {
                end -= 1;
            }
            &path[..end]
        };
        if trimmed == b"/" {
            return Ok(());
        }
        let Some(last_slash) = trimmed.iter().rposition(|&b| b == b'/') else {
            return Ok(());
        };
        let mut idx = 0;
        while idx <= last_slash {
            if idx == 0 || trimmed[idx] == b'/' {
                let prefix = if idx == 0 {
                    b"/".as_slice()
                } else {
                    &trimmed[..idx]
                };
                if let Ok(dir) = filesystem.lookup(prefix) {
                    if dir.is_directory() {
                        if let Ok((_, meta)) = filesystem.metadata(&dir) {
                            let want = if idx == last_slash && need_parent_write {
                                3
                            } else {
                                1
                            };
                            if !dac_allows(uid, gid, &meta, want) {
                                return Err(-13);
                            }
                        }
                    }
                }
            }
            idx += 1;
        }
        Ok(())
    }

    /// Enforce POSIX sticky-bit (`S_ISVTX = 0o1000`) ownership restriction on
    /// unlinking or renaming `victim` inside a sticky parent directory.
    fn check_sticky_dir(
        &self,
        filesystem: &mut dyn FileSystem,
        path: &[u8],
        victim: &Node,
    ) -> Result<(), i64> {
        let mut end = path.len();
        while end > 1 && path[end - 1] == b'/' {
            end -= 1;
        }
        let trimmed = &path[..end];
        let Some(last_slash) = trimmed.iter().rposition(|&b| b == b'/') else {
            return Ok(());
        };
        let parent_path = if last_slash == 0 {
            b"/".as_slice()
        } else {
            &trimmed[..last_slash]
        };
        let Ok(parent_node) = filesystem.lookup(parent_path) else {
            return Ok(());
        };
        let Ok((_, parent_meta)) = filesystem.metadata(&parent_node) else {
            return Ok(());
        };
        if parent_meta.mode & 0o1000 == 0 {
            return Ok(());
        }
        let Ok((_, victim_meta)) = filesystem.metadata(victim) else {
            return Ok(());
        };
        let fsuid = self.cred.fsuid;
        if fsuid != 0 && parent_meta.uid != fsuid && victim_meta.uid != fsuid {
            return Err(-1); // EPERM
        }
        Ok(())
    }

    fn epoll_reaches(
        &self,
        start: &Rc<RefCell<crate::event_io::EpollInstance>>,
        target: &Rc<RefCell<crate::event_io::EpollInstance>>,
        depth: usize,
    ) -> bool {
        if depth > 8 {
            return false;
        }
        let mut children: [Option<Rc<RefCell<crate::event_io::EpollInstance>>>; 16] =
            [const { None }; 16];
        let mut count = 0usize;
        {
            let ep = start.borrow();
            for entry in ep.entries() {
                if count >= children.len() {
                    break;
                }
                if entry.fd >= 0 {
                    if let Ok(desc) = self.table.description(entry.fd as usize) {
                        if let Target::Epoll(child) = &desc.object {
                            if Rc::ptr_eq(child, target) {
                                return true;
                            }
                            children[count] = Some(child.clone());
                            count += 1;
                        }
                    }
                }
            }
        }
        for child in children[..count].iter().flatten() {
            if self.epoll_reaches(child, target, depth + 1) {
                return true;
            }
        }
        false
    }

    fn epoll_down_depth(
        &self,
        start: &Rc<RefCell<crate::event_io::EpollInstance>>,
        depth: usize,
    ) -> usize {
        if depth >= 6 {
            return depth;
        }
        let mut children: [Option<Rc<RefCell<crate::event_io::EpollInstance>>>; 16] =
            [const { None }; 16];
        let mut count = 0usize;
        {
            let ep = start.borrow();
            for entry in ep.entries() {
                if count >= children.len() {
                    break;
                }
                if entry.fd >= 0 {
                    if let Ok(desc) = self.table.description(entry.fd as usize) {
                        if let Target::Epoll(child) = &desc.object {
                            children[count] = Some(child.clone());
                            count += 1;
                        }
                    }
                }
            }
        }
        let mut best = 0usize;
        for child in children[..count].iter().flatten() {
            best = best.max(1 + self.epoll_down_depth(child, depth + 1));
        }
        best
    }

    fn epoll_up_depth(
        &self,
        node: &Rc<RefCell<crate::event_io::EpollInstance>>,
        depth: usize,
    ) -> usize {
        if depth >= 6 {
            return depth;
        }
        let mut parents: [Option<Rc<RefCell<crate::event_io::EpollInstance>>>; 16] =
            [const { None }; 16];
        let mut count = 0usize;
        for fd in 0..256 {
            if count >= parents.len() {
                break;
            }
            let Ok(desc) = self.table.description(fd) else {
                continue;
            };
            let Target::Epoll(candidate) = &desc.object else {
                continue;
            };
            if Rc::ptr_eq(candidate, node) {
                continue;
            }
            let cand = candidate.clone();
            drop(desc);
            let contains = {
                let ep = cand.borrow();
                ep.entries().iter().any(|entry| {
                    entry.fd >= 0
                        && self.table.description(entry.fd as usize).is_ok_and(
                            |d| matches!(&d.object, Target::Epoll(c) if Rc::ptr_eq(c, node)),
                        )
                })
            };
            if contains
                && !parents[..count]
                    .iter()
                    .flatten()
                    .any(|p| Rc::ptr_eq(p, &cand))
            {
                parents[count] = Some(cand);
                count += 1;
            }
        }
        let mut best = 0usize;
        for parent in parents[..count].iter().flatten() {
            best = best.max(1 + self.epoll_up_depth(parent, depth + 1));
        }
        best
    }

    /// Resolve an open descriptor to its filesystem path for `execveat(AT_EMPTY_PATH)`.
    pub fn fd_exec_path(&self, dirfd: i32) -> Result<(Vec<u8>, bool), i64> {
        if dirfd == AT_FDCWD {
            return Err(-13); // directory cannot be executed
        }
        if dirfd < 0 {
            return Err(-9);
        }
        let desc = self.table.description(dirfd as usize).map_err(fd_error)?;
        match &desc.object {
            Target::Node { node, path } => Ok((path.to_vec(), node.is_symlink())),
            _ => Err(-13),
        }
    }

    /// True if any open descriptor in this table has `(dev, ino)` open for writing.
    pub fn has_open_writer(&self, fs: &mut dyn FileSystem, dev: u64, ino: u64) -> bool {
        let slots = self.table.slot_count();
        for fd in 0..slots {
            let Ok(desc) = self.table.description(fd) else {
                continue;
            };
            if desc.status_flags & 3 == 0 {
                continue;
            }
            if let Target::Node { node, .. } = &desc.object {
                if let Ok((d, meta)) = fs.metadata(node) {
                    if d == dev && meta.inode == ino {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// True when `number` refers to an open `/proc` virtual node whose content
    /// or metadata depends on a fresh `ReadOnlyProc` snapshot.
    pub fn fd_is_proc(&self, number: usize) -> bool {
        let Ok(description) = self.table.description(number) else {
            return false;
        };
        matches!(
            &description.object,
            Target::Node {
                node: gensokyo::fs::vfs::Node::Proc(_),
                ..
            }
        )
    }

    /// True when the process's current working directory is inside `/proc`.
    pub fn cwd_is_proc(&self) -> bool {
        self.cwd == b"/proc" || self.cwd.starts_with(b"/proc/")
    }

    /// Snapshot descriptor readiness with no effects on offsets or pipe data.
    pub fn poll_events(&self, number: i32) -> Result<u16, i64> {
        self.classify_events(number, None)
    }

    // Only the node arm below has invariant readiness. A pipe or socket
    // returning the same mask now must still be polled on the next call.
    fn classify_events(&self, number: i32, regular: Option<&mut u64>) -> Result<u16, i64> {
        use crate::poll::{ERR, HUP, IN, NVAL, OUT, RDNORM, WRNORM};
        if number < 0 {
            return Ok(0);
        }
        let Ok(description) = self.table.description(number as usize) else {
            return Ok(NVAL);
        };
        match &description.object {
            Target::Pipe(pipe) => {
                let ready = pipe.readiness();
                let mut events = 0;
                if ready.readable {
                    events |= IN | RDNORM;
                }
                if ready.writable {
                    events |= OUT | WRNORM;
                }
                if ready.hangup {
                    events |= HUP;
                }
                if ready.error {
                    events |= ERR;
                }
                Ok(events)
            }
            Target::Socket(socket) => Ok(socket.borrow().events()),
            Target::EventFd(efd) => Ok(efd.borrow().poll_events()),
            Target::TimerFd(tfd) => Ok(tfd.borrow().poll_events()),
            Target::Epoll(_) => Ok(0),
            Target::PidFd { exited, .. } => Ok(if exited.get() { IN | RDNORM } else { 0 }),
            Target::Mqueue(mq) => Ok(mq.borrow().poll_events()),
            Target::SignalFd(_) => Ok(0),
            Target::Inotify(inst) => Ok(inst.borrow().poll_events()),
            Target::Fanotify(inst) => Ok(inst.borrow().poll_events()),
            Target::AnonHandle(_) => Ok(0),
            // Linux's default for ordinary files with no readiness callback.
            Target::Node { node, .. } if node.is_regular() || node.memory_device().is_some() => {
                if let Some(bits) = regular {
                    *bits |= 1u64 << (number as usize % 64);
                }
                Ok(IN | RDNORM | OUT | WRNORM)
            }
            _ => Err(-95),
        }
    }

    pub fn check_epoll(&self, epfd: usize) -> Result<(), i64> {
        let description = self.table.description(epfd).map_err(fd_error)?;
        match &description.object {
            Target::Epoll(_) => Ok(()),
            _ => Err(-22),
        }
    }

    /// Return `(dev, ino, cur_offset, file_size, status_flags, ofd_id)` for
    /// advisory `fcntl` record locking on a regular/node descriptor.
    pub fn lock_target_info(
        &self,
        fd: usize,
        fs: &mut Option<&mut dyn FileSystem>,
    ) -> Result<(u64, u64, u64, u64, u32, usize), i64> {
        let desc = self.table.description(fd).map_err(fd_error)?;
        let ofd_id = (&*desc as *const _) as usize;
        let status_flags = desc.status_flags;
        let offset = desc.offset;
        let Target::Node { node, .. } = &desc.object else {
            return Err(-9);
        };
        let (dev, meta) = fs
            .as_deref_mut()
            .ok_or(-19)?
            .metadata(node)
            .map_err(fs_error)?;
        Ok((dev, meta.inode, offset, meta.size, status_flags, ofd_id))
    }

    pub fn scan_epoll(
        &self,
        epfd: usize,
        maxevents: usize,
        out: &mut Vec<(u32, u64)>,
    ) -> Result<(), i64> {
        let epoll = {
            let description = self.table.description(epfd).map_err(fd_error)?;
            let Target::Epoll(ep) = &description.object else {
                return Err(-22);
            };
            ep.clone()
        };
        let mut ep = epoll.borrow_mut();
        let always = u32::from(crate::poll::ERR | crate::poll::HUP);
        const EPOLLONESHOT: u32 = 1 << 30;
        const EPOLLET: u32 = 1 << 31;
        for entry in ep.entries_mut() {
            if out.len() >= maxevents {
                break;
            }
            if entry.oneshot_disabled {
                continue;
            }
            let Ok(revents) = self.poll_events(entry.fd) else {
                continue;
            };
            if revents == crate::poll::NVAL {
                continue;
            }
            let matched = u32::from(revents) & (entry.events | always);
            let deliver = if entry.events & EPOLLET != 0 {
                let rising = matched & !entry.last_edge;
                entry.last_edge = matched;
                if rising != 0 {
                    matched
                } else {
                    0
                }
            } else {
                matched
            };
            if deliver != 0 {
                if entry.events & EPOLLONESHOT != 0 {
                    entry.oneshot_disabled = true;
                }
                out.try_reserve(1).map_err(|_| -12i64)?;
                out.push((deliver, entry.data));
            }
        }
        Ok(())
    }

    /// Memory requests arrive only after the family restored kernel roots,
    /// invalidated old user translations and ended active-space borrows.
    pub fn memory<'pool, 'storage>(
        &mut self,
        fs: &mut Option<&mut dyn FileSystem>,
        ext4_cache: Option<
            &mut Option<
                alloc::boxed::Box<gensokyo::mm::ext4_cache::Ext4PageCache<'pool, 'storage>>,
            >,
        >,
        space: &mut UserAddressSpace<'pool, 'storage>,
        request: crate::syscall::MemoryRequest,
    ) -> i64 {
        self.memory_inner(fs, ext4_cache, space, request)
            .unwrap_or_else(|e| e)
    }

    fn memory_inner<'pool, 'storage>(
        &mut self,
        fs: &mut Option<&mut dyn FileSystem>,
        ext4_cache: Option<
            &mut Option<
                alloc::boxed::Box<gensokyo::mm::ext4_cache::Ext4PageCache<'pool, 'storage>>,
            >,
        >,
        space: &mut UserAddressSpace<'pool, 'storage>,
        request: crate::syscall::MemoryRequest,
    ) -> Result<i64, i64> {
        use gensokyo::mm::paging::Permissions;
        use gensokyo::mm::user::{MemoryBacking, UserError, MAX_MAP_BYTES};
        fn error(e: UserError) -> i64 {
            match e {
                UserError::NoFrames
                | UserError::OutOfMemory
                | UserError::Page(
                    gensokyo::mm::paging::PageError::NoFrames
                    | gensokyo::mm::paging::PageError::OutOfMemory,
                ) => -12,
                UserError::AlreadyMapped => -17,
                UserError::NotUser | UserError::DeviceMapping => -1,
                UserError::NotMapped => -12,
                UserError::BackingIo => -5,
                UserError::AccessDenied => -13,
                UserError::Overflow => -22,
                UserError::OutOfRange => -22,
                other => panic!("VM ownership/page-table invariant failed: {:?}", other),
            }
        }
        let a = request.args;
        if request.number == crate::syscall::SYS_MSYNC {
            // Linux v6.12 mm/msync.c accepts zero flags and rejects a
            // simultaneous MS_ASYNC and MS_SYNC. No locked VMAs exist here.
            const MS_ASYNC: u32 = 1;
            const MS_INVALIDATE: u32 = 2;
            const MS_SYNC: u32 = 4;
            let flags = a[2] as u32;
            if flags & !(MS_ASYNC | MS_INVALIDATE | MS_SYNC) != 0
                || (flags & (MS_ASYNC | MS_SYNC)) == (MS_ASYNC | MS_SYNC)
            {
                return Err(-22);
            }
            space.sync_mapped_range(a[0], a[1]).map_err(error)?;
            return Ok(0);
        }
        if request.number == crate::syscall::SYS_MINCORE {
            let addr = a[0];
            let length = a[1];
            let vec_ptr = a[2];
            if addr % PAGE_SIZE != 0 {
                return Err(-22);
            }
            if length == 0 {
                return Ok(0);
            }
            let pages = length.div_ceil(PAGE_SIZE);
            let span = pages.checked_mul(PAGE_SIZE).ok_or(-12i64)?;
            if addr.checked_add(span).is_none() {
                return Err(-12);
            }
            if space.check_writable(vec_ptr, pages).is_err() {
                return Err(-14);
            }
            let mut buf = [0u8; 64];
            let mut offset = 0usize;
            while offset < pages {
                let chunk = (pages - offset).min(buf.len());
                for (i, slot) in buf[..chunk].iter_mut().enumerate() {
                    let Some(in_core) = space.mincore_page(addr + (offset + i) * PAGE_SIZE) else {
                        return Err(-12);
                    };
                    *slot = u8::from(in_core);
                }
                space
                    .copy_to_user(vec_ptr + offset, &buf[..chunk])
                    .map_err(|_| -14i64)?;
                offset += chunk;
            }
            return Ok(0);
        }
        if request.number == crate::syscall::SYS_MADVISE {
            let advice = a[2] as u32 as i32;
            match advice {
                // Linux <asm-generic/mman-common.h>: advisory no-ops on fully
                // resident private RAM frames still validate alignment & range.
                0 | 1 | 2 | 3 | 14 | 15 | 16 | 17 => {
                    space.madvise_range(a[0], a[1], false).map_err(error)?;
                    return Ok(0);
                }
                8 => {
                    // MADV_FREE: requires private anonymous pages.
                    space.madvise_free_range(a[0], a[1]).map_err(error)?;
                    return Ok(0);
                }
                4 => {
                    // MADV_DONTNEED
                    space.madvise_range(a[0], a[1], true).map_err(error)?;
                    return Ok(0);
                }
                _ => return Err(-22),
            }
        }
        if request.number == crate::syscall::SYS_MREMAP {
            // Linux UAPI <linux/mman.h>. Only the private anonymous resize
            // forms used by the original glibc workload are supported.
            const MAYMOVE: usize = 1;
            const FIXED_OR_DONTUNMAP: usize = 2 | 4;
            let flags = a[3];
            if flags & !(MAYMOVE | FIXED_OR_DONTUNMAP) != 0
                || (flags & FIXED_OR_DONTUNMAP != 0 && flags & MAYMOVE == 0)
            {
                return Err(-22);
            }
            if flags & FIXED_OR_DONTUNMAP != 0 {
                return Err(-95);
            }
            // SAFETY: the memory service runs on the inactive user root,
            // after the only hart has stopped user code and flushed its TLB.
            let remapped =
                unsafe { space.remap_private_anonymous(a[0], a[1], a[2], flags & MAYMOVE != 0) };
            #[cfg(feature = "syscall-audit-detail")]
            crate::println!(
                "Gensokyo: user elf: mremap old={:#x} old_len={:#x} new_len={:#x} result={:?}",
                a[0],
                a[1],
                a[2],
                remapped,
            );
            let address = remapped.map_err(|err| match err {
                UserError::NotMapped => -14,
                other => error(other),
            })?;
            crate::arch::paging::flush_instructions();
            return Ok(address as i64);
        }
        if request.number == 215 {
            // SAFETY: family invokes this service only at an inactive-root
            // boundary, with SIE=0 and all prior user TLB entries invalidated.
            unsafe { space.unmap_region(a[0], a[1]) }.map_err(error)?;
            return Ok(0);
        }
        if a[2] & !7 != 0 {
            return Err(-22);
        }
        let permissions = Permissions {
            read: a[2] & 1 != 0 || a[2] & 2 != 0,
            write: a[2] & 2 != 0,
            execute: a[2] & 4 != 0,
            user: true,
            device: false,
        };
        if request.number == 226 {
            // SAFETY: same inactive-root/exclusive-space contract as above.
            unsafe { space.protect_region(a[0], a[1], permissions) }.map_err(error)?;
            if permissions.execute {
                crate::arch::paging::flush_instructions();
            }
            return Ok(0);
        }
        if request.number != 222 {
            return Err(-38);
        }
        let flags = a[3];
        match flags & 3 {
            1 | 2 => {}
            0 => return Err(-22),
            _ => return Err(-95),
        } // SHARED_VALIDATE and unknown sharing modes remain unsupported.
        let allowed =
            3 | 0x10 | 0x20 | 0x800 | 0x1000 | 0x2000 | 0x4000 | 0x8000 | 0x20000 | 0x100000;
        if flags & !allowed != 0 || a[1] == 0 {
            return Err(-22);
        }
        if a[1] > MAX_MAP_BYTES {
            return Err(-12);
        }
        if a[5] & 4095 != 0 {
            return Err(-22);
        }
        let rounded = a[1].checked_add(4095).ok_or(-12)? & !4095;
        a[5].checked_add(rounded).ok_or(-75)?;
        let fixed = flags & (0x10 | 0x100000) != 0;
        let address = if fixed {
            a[0]
        } else {
            space.find_mapping(a[0], a[1]).map_err(error)?
        };
        let replace = flags & 0x10 != 0 && flags & 0x100000 == 0;
        if flags & 0x20 != 0 {
            let shared = flags & 3 == 1;
            // SAFETY: inactive-root boundary; zeroed anonymous data owns private
            // or reference-counted physical pool frames with no external backing.
            if shared {
                unsafe {
                    space.map_region(address, a[1], permissions, replace, |_, _| {
                        Ok(MemoryBacking::SharedAnonymous)
                    })
                }
                .map_err(error)?;
            } else if !fixed {
                unsafe { space.map_anonymous_private_free(address, a[1], permissions) }
                    .map_err(error)?;
            } else {
                unsafe { space.map_anonymous_private(address, a[1], permissions, replace) }
                    .map_err(error)?;
            }
        } else {
            let fd = a[4] as u32 as i32 as usize;
            let description = self.table.description(fd).map_err(fd_error)?;
            if description.status_flags & 3 == 1 {
                return Err(-13);
            }
            let Target::Node { node, .. } = &description.object else {
                return Err(-9);
            };
            if !node.is_regular() {
                return Err(-19);
            }
            let node = node.clone();
            let filesystem = fs.as_deref_mut().ok_or(-19)?;
            let (_, meta) = filesystem.metadata(&node).map_err(fs_error)?;
            let file_size = meta.size;
            if flags & 3 == 1 {
                let sealed_write = self
                    .shared
                    .memfd_seals
                    .borrow()
                    .iter()
                    .any(|(ino, seals)| *ino == meta.inode && seals & F_SEAL_WRITE != 0);
                if permissions.write && sealed_write {
                    return Err(-1);
                }
                let writable = description.status_flags & 3 == 2
                    && filesystem.writable(&node)
                    && !sealed_write;
                if permissions.write && !writable {
                    return Err(-13);
                }
                if let Node::Memory(handle) = &node {
                    let mapping = handle.shared_mapping(a[5] as u64, a[1], writable).map_err(
                        |e| match e {
                            gensokyo::fs::ramfs::Error::NoMemory => -12,
                            gensokyo::fs::ramfs::Error::NoSpace => -28,
                            gensokyo::fs::ramfs::Error::Busy => -16,
                            _ => -22,
                        },
                    )?;
                    // SAFETY: canonical pages own full page-aligned allocations;
                    // family stopped users, invalidated TLBs and holds no byte
                    // borrow. Leases outlive leaves.
                    unsafe {
                        space.map_shared_file_mapping(address, a[1], permissions, replace, mapping)
                    }
                    .map_err(error)?;
                    if permissions.execute {
                        crate::arch::paging::flush_instructions();
                    }
                    return Ok(address as i64);
                }
                // Immutable read-only lower files (ext4/FAT32) have no writers;
                // fall through to map their read-only bytes with identical semantics.
            }
            // Read at explicit file positions directly into newly allocated user
            // frames (or share cached immutable ext4 frames as `UserFrame::Cow`):
            // mmap never changes the shared open-description offset, and wholly
            // beyond-EOF pages remain faulting.
            struct MmapFileSource<'b, 'pool, 'storage> {
                filesystem: &'b mut dyn FileSystem,
                node: &'b Node,
                ext4_cache:
                    Option<&'b mut gensokyo::mm::ext4_cache::Ext4PageCache<'pool, 'storage>>,
                pool: &'pool gensokyo::mm::owned::FramePool<'storage>,
                ram: &'pool gensokyo::mm::phys::IdentityRam,
                batch_end_page: u32,
            }
            impl<'pool, 'storage> gensokyo::mm::user::PrivateFileSource<'pool, 'storage>
                for MmapFileSource<'_, 'pool, 'storage>
            {
                fn try_cached(
                    &mut self,
                    position: u64,
                ) -> Result<Option<Rc<gensokyo::mm::owned::OwnedFrames<'pool, 'storage>>>, UserError>
                {
                    if let (Node::Disk(disk_node), Some(cache)) =
                        (self.node, self.ext4_cache.as_deref_mut())
                    {
                        if position & (PAGE_SIZE as u64 - 1) == 0 {
                            if let Ok(page_idx) = u32::try_from(position >> 12) {
                                return cache
                                    .get_or_load_page(
                                        self.filesystem,
                                        self.pool,
                                        self.ram,
                                        *disk_node,
                                        page_idx,
                                        self.batch_end_page,
                                    )
                                    .map_err(|_| UserError::BackingIo);
                            }
                        }
                    }
                    Ok(None)
                }

                fn read_at(&mut self, position: u64, dst: &mut [u8]) -> Result<(), UserError> {
                    let got = self
                        .filesystem
                        .read_at(self.node, position, dst)
                        .map_err(|_| UserError::BackingIo)?;
                    if got != dst.len() {
                        return Err(UserError::BackingIo);
                    }
                    Ok(())
                }
            }
            let mut active_cache = if matches!(node, Node::Disk(_)) && !cfg!(feature = "user-probe")
            {
                ext4_cache.and_then(|slot| {
                    if slot.is_none() {
                        let cache = gensokyo::mm::ext4_cache::Ext4PageCache::try_new()?;
                        let boxed = alloc::boxed::Box::try_new(cache).ok()?;
                        *slot = Some(boxed);
                    }
                    slot.as_deref_mut()
                })
            } else {
                None
            };
            let pool = space.pool();
            let ram = space.ram();
            // O(1)-metadata `RoVma` fast path for read-only disk-file mappings
            // (e.g. `ld.so` mapping `libc.so.6` `.text`/`.rodata`): shares the
            // cached immutable `RoSegment` with lazy PTEs and zero per-page
            // `UserPage` allocation across `mmap`, `fork`, and `exit`.
            let mut mapped_ro_vma = false;
            if !permissions.write && space.can_map_ro_segment() {
                if let (Node::Disk(disk_node), Some(cache)) = (&node, active_cache.as_deref_mut()) {
                    let file_offset = a[5] as u64;
                    let total_pages = rounded / PAGE_SIZE;
                    if file_offset < file_size {
                        let filesz = (file_size - file_offset).min(rounded as u64);
                        let in_eof_pages = (filesz as usize).div_ceil(PAGE_SIZE).min(total_pages);
                        let tail_beyond_eof = total_pages - in_eof_pages;
                        if in_eof_pages >= 8
                            && (!replace || tail_beyond_eof == 0)
                            && tail_beyond_eof <= 64
                        {
                            if let Ok(Some(seg)) = cache.get_or_build_ro_segment(
                                filesystem,
                                pool,
                                ram,
                                *disk_node,
                                address as u64,
                                file_offset,
                                filesz,
                                in_eof_pages,
                            ) {
                                // SAFETY: inactive-root / sole-hart / flushed-TLB boundary;
                                // `seg` owns immutable refcounted disk-cache frames.
                                unsafe {
                                    space.map_ro_segment_mmap(
                                        address,
                                        a[1],
                                        permissions,
                                        replace,
                                        seg,
                                    )
                                }
                                .map_err(error)?;
                                mapped_ro_vma = true;
                            }
                        }
                    }
                }
            }
            if !mapped_ro_vma {
                let batch_end_page = (a[5] as u64)
                    .saturating_add(a[1] as u64)
                    .div_ceil(PAGE_SIZE as u64)
                    .min(u32::MAX as u64) as u32;
                let mut file_source = MmapFileSource {
                    filesystem,
                    node: &node,
                    ext4_cache: active_cache,
                    pool,
                    ram,
                    batch_end_page,
                };
                // SAFETY: inactive root; `file_source` touches only freshly allocated
                // exclusive user frames, the family-scoped ext4 page cache, and the
                // immutable backing volume, never the borrowed address space.
                unsafe {
                    space.map_file_private_direct(
                        address,
                        a[1],
                        permissions,
                        replace,
                        a[5] as u64,
                        file_size,
                        &mut file_source,
                    )
                }
                .map_err(error)?;
            }
        }
        if permissions.execute {
            crate::arch::paging::flush_instructions();
        }
        Ok(address as i64)
    }
    pub fn initial(
        pool: &'a fd::OpenFiles<Target>,
        cwd: &[u8],
        fs: &mut Option<&mut dyn FileSystem>,
    ) -> Result<Self, i64> {
        let cwd_node = match fs.as_deref_mut() {
            Some(filesystem) => Some(filesystem.lookup(cwd).map_err(fs_error)?),
            None => None,
        };
        let mut table = fd::Table::try_new().map_err(fd_error)?;
        table
            .open(pool, Target::Input, 0, false)
            .map_err(fd_error)?;
        table
            .open(pool, Target::Output, 1, false)
            .map_err(fd_error)?;
        table
            .open(pool, Target::Output, 1, false)
            .map_err(fd_error)?;
        Ok(Self {
            table,
            cwd: copy_bytes(cwd)?,
            cwd_node,
            umask: 0o022,
            cred: FsCred::default(),
            network: Rc::try_new(RefCell::new(Default::default())).map_err(|_| -12i64)?,
            shared: Rc::try_new(SharedFsState {
                fifos: RefCell::new(Vec::new()),
                memfd_seals: RefCell::new(Vec::new()),
                xattrs: RefCell::new(Vec::new()),
                mqueues: RefCell::new(Default::default()),
                inotify_hub: RefCell::new(Default::default()),
                fanotify_hub: RefCell::new(Default::default()),
                keyring: RefCell::new(Default::default()),
                aio_ctxs: RefCell::new(Vec::new()),
                next_aio_id: core::cell::Cell::new(1),
                file_handles: RefCell::new(Vec::new()),
                loop0: RefCell::new(None),
                mknod_specials: RefCell::new(Vec::new()),
                fsize_limit: core::cell::Cell::new(u64::MAX),
            })
            .map_err(|_| -12i64)?,
        })
    }

    /// Infallible commit step, called only after the replacement image is ready.
    pub fn close_exec(&mut self) {
        self.table.close_exec();
    }

    pub fn fork_copy(&self) -> Result<Self, i64> {
        let cwd = copy_bytes(&self.cwd)?;
        let table = self.table.fork_copy().map_err(fd_error)?;
        Ok(Self {
            table,
            cwd,
            cwd_node: self.cwd_node.clone(),
            umask: self.umask,
            cred: self.cred,
            network: self.network.clone(),
            shared: self.shared.clone(),
        })
    }

    fn read_user_path(
        &self,
        space: &mut UserAddressSpace<'_, '_>,
        address: usize,
    ) -> Result<Vec<u8>, i64> {
        const PAGE: usize = gensokyo::mm::paging::PAGE_SIZE;
        let mut raw = Vec::new();
        let mut buf = [0u8; 256];
        let mut offset = 0usize;
        while offset < 4096 {
            let addr = address.checked_add(offset).ok_or(-14)?;
            // Stay strictly inside one user page so reading ahead never crosses
            // onto an unmapped following page past a NUL terminator.
            let take = buf.len().min(PAGE - (addr & (PAGE - 1))).min(4096 - offset);
            space
                .copy_from_user(addr, &mut buf[..take])
                .map_err(|_| -14)?;
            if let Some(nul) = buf[..take].iter().position(|&b| b == 0) {
                raw.try_reserve_exact(nul).map_err(|_| -12)?;
                raw.extend_from_slice(&buf[..nul]);
                return Ok(raw);
            }
            raw.try_reserve(take).map_err(|_| -12)?;
            raw.extend_from_slice(&buf[..take]);
            offset += take;
        }
        Err(-36)
    }

    pub(crate) fn resolve_path(
        &self,
        fs: &mut Option<&mut dyn FileSystem>,
        raw: Vec<u8>,
        dirfd: i32,
    ) -> Result<Vec<u8>, i64> {
        if raw.is_empty() {
            return Err(-2);
        }
        if raw[0] == b'/' {
            return Ok(raw);
        }
        let description;
        let base_owned;
        let (base, base_node) = if dirfd == AT_FDCWD {
            (&self.cwd[..], self.cwd_node.as_ref())
        } else {
            description = self.table.description(dirfd as usize).map_err(fd_error)?;
            match &description.object {
                Target::Node { node, path } if node.is_directory() => {
                    base_owned = path.try_to_vec()?;
                    (&base_owned[..], Some(node))
                }
                _ => return Err(-20),
            }
        };
        Self::validate_directory(fs, base, base_node)?;
        let joined_length = base.len() + usize::from(!base.ends_with(b"/")) + raw.len();
        if joined_length >= 4096 {
            return Err(-36);
        }
        let mut joined = Vec::new();
        joined.try_reserve_exact(joined_length).map_err(|_| -12)?;
        joined.extend_from_slice(base);
        if !joined.ends_with(b"/") {
            joined.push(b'/');
        }
        joined.extend_from_slice(&raw);
        Ok(joined)
    }

    fn utimensat(
        &self,
        fs: &mut Option<&mut dyn FileSystem>,
        space: &mut UserAddressSpace<'_, '_>,
        a: [usize; 6],
    ) -> Result<i64, i64> {
        // asm-generic Linux timespec flags and the LP64 syscall layout.
        const NOW: i64 = (1 << 30) - 1;
        const OMIT: i64 = (1 << 30) - 2;
        let mut values = [(0, NOW); 2];
        if a[2] != 0 {
            let mut buffer = [0; 32];
            space.copy_from_user(a[2], &mut buffer).map_err(|_| -14)?;
            for ((seconds, nanos), bytes) in values.iter_mut().zip(buffer.chunks_exact(16)) {
                *seconds = i64::from_le_bytes(bytes[..8].try_into().expect("timespec seconds"));
                *nanos = i64::from_le_bytes(bytes[8..].try_into().expect("timespec nanoseconds"));
            }
        }
        // Linux treats two OMIT values as a no-op even for an absent path.
        if values.iter().all(|&(_, nanos)| nanos == OMIT) {
            return Ok(0);
        }
        let flags = a[3] as u32;
        if flags & !(AT_SYMLINK_NOFOLLOW | AT_EMPTY_PATH) != 0 || (a[1] == 0 && flags != 0) {
            return Err(-22);
        }
        if values
            .iter()
            .any(|&(_, ns)| !(0..1_000_000_000).contains(&ns) && ns != NOW && ns != OMIT)
        {
            return Err(-22);
        }
        let dirfd = a[0] as i32;
        let raw = if a[1] == 0 {
            if dirfd == AT_FDCWD {
                return Err(-14);
            }
            Vec::new()
        } else {
            self.read_user_path(space, a[1])?
        };
        let (node, ro_path) = if raw.is_empty() {
            if a[1] != 0 && flags & AT_EMPTY_PATH == 0 {
                return Err(-2);
            }
            if dirfd == AT_FDCWD {
                (self.cwd_node.clone().ok_or(-19)?, Some(self.cwd.clone()))
            } else {
                let description = self.table.description(dirfd as usize).map_err(fd_error)?;
                let Target::Node { node, path } = &description.object else {
                    return Err(-95);
                };
                (node.clone(), Some(path.to_vec()))
            }
        } else {
            let path = self.resolve_path(fs, raw, dirfd)?;
            self.check_path_access(fs, &path, self.cred.fsuid, self.cred.fsgid, false)?;
            let filesystem = fs.as_deref_mut().ok_or(-19)?;
            let node = if flags & AT_SYMLINK_NOFOLLOW != 0 {
                filesystem.lookup_nofollow(&path).map_err(fs_error)?
            } else {
                filesystem.lookup(&path).map_err(fs_error)?
            };
            (node, Some(path))
        };
        if let Some(p) = &ro_path {
            if fs.as_deref().is_some_and(|f| f.is_path_readonly(p)) {
                return Err(-30);
            }
        }
        if self.cred.fsuid != 0 {
            let filesystem = fs.as_deref_mut().ok_or(-19)?;
            let (_, meta) = filesystem.metadata(&node).map_err(fs_error)?;
            if self.cred.fsuid != meta.uid {
                let is_now_only =
                    a[2] == 0 || values.iter().all(|&(_, ns)| ns == NOW || ns == OMIT);
                if is_now_only {
                    if !dac_allows(self.cred.fsuid, self.cred.fsgid, &meta, 2) {
                        return Err(-13);
                    }
                } else {
                    return Err(-1);
                }
            }
        }
        let (seconds, nanoseconds) =
            crate::wall_clock::now().map_err(crate::syscall::clock_error)?;
        let now = metadata::Timestamp {
            seconds,
            nanoseconds: nanoseconds as u32,
        };
        let times = values.map(|(seconds, nanoseconds)| match nanoseconds {
            OMIT => None,
            NOW => Some(now),
            _ => Some(metadata::Timestamp {
                seconds,
                nanoseconds: nanoseconds as u32,
            }),
        });
        fs.as_deref_mut()
            .ok_or(-19)?
            .set_times(&node, times, now)
            .map_err(fs_error)?;
        Ok(0)
    }

    fn path(
        &self,
        fs: &mut Option<&mut dyn FileSystem>,
        space: &mut UserAddressSpace<'_, '_>,
        address: usize,
        dirfd: i32,
    ) -> Result<Vec<u8>, i64> {
        let raw = self.read_user_path(space, address)?;
        self.resolve_path(fs, raw, dirfd)
    }

    /// Minimal Linux `readlinkat(2)`: resolves `/proc/self`, `/proc/self/exe`,
    /// and `/proc/<pid>/exe`; rejects regular files (`-EINVAL`), invalid buffer
    /// lengths (`-EINVAL`), missing entries (`-ENOENT`), and bad buffers (`-EFAULT`).
    pub fn readlinkat(
        &self,
        fs: &mut Option<&mut dyn FileSystem>,
        space: &mut UserAddressSpace<'_, '_>,
        request: crate::syscall::FileRequest,
        current_pid: u32,
        exec_path: &[u8],
    ) -> Result<i64, i64> {
        let a = request.args;
        if (a[3] as isize) <= 0 {
            return Err(-22);
        }
        let dirfd = a[0] as u32 as i32;
        let raw = self.read_user_path(space, a[1])?;
        let mut pid_buf = [0u8; 16];
        let link_buf: Vec<u8>;
        let target: &[u8] = if raw.is_empty() {
            if dirfd == AT_FDCWD || dirfd < 0 {
                return Err(-2);
            }
            let desc = self.table.description(dirfd as usize).map_err(fd_error)?;
            let Target::Node { node, .. } = &desc.object else {
                return Err(-22);
            };
            if !node.is_symlink() {
                return Err(-22);
            }
            let filesystem = fs.as_deref_mut().ok_or(-19)?;
            link_buf = filesystem.read_link(node).map_err(fs_error)?;
            &link_buf
        } else {
            let path = self.resolve_path(fs, raw, dirfd)?;
            let canonical = Self::canonical(&path)?;
            if current_pid != 0 && canonical == b"/proc/self" {
                let len = format_decimal_u32(current_pid, &mut pid_buf);
                &pid_buf[..len]
            } else if current_pid != 0
                && !exec_path.is_empty()
                && gensokyo::exec::is_proc_self_exe(&canonical, current_pid)
            {
                exec_path
            } else if let Some(fd_str) = canonical.strip_prefix(b"/proc/self/fd/").or_else(|| {
                canonical.strip_prefix(b"/proc/").and_then(|rest| {
                    let slash = rest.iter().position(|&b| b == b'/')?;
                    let pid_bytes = &rest[..slash];
                    if !pid_bytes.is_empty() && pid_bytes.iter().all(|b| b.is_ascii_digit()) {
                        rest[slash + 1..].strip_prefix(b"fd/")
                    } else {
                        None
                    }
                })
            }) {
                if fd_str.is_empty() || !fd_str.iter().all(|b| b.is_ascii_digit()) {
                    return Err(-2);
                }
                let fd_num = core::str::from_utf8(fd_str)
                    .ok()
                    .and_then(|s| s.parse::<usize>().ok())
                    .ok_or(-2i64)?;
                let desc = self.table.description(fd_num).map_err(|_| -2i64)?;
                link_buf = match &desc.object {
                    Target::Node { path, .. } => {
                        path.with_bytes(|p| Self::canonical(p).unwrap_or_else(|_| p.to_vec()))
                    }
                    Target::Pipe(_) => b"pipe:[0]".to_vec(),
                    Target::Socket(_) => b"socket:[0]".to_vec(),
                    Target::Epoll(_) => b"anon_inode:[eventpoll]".to_vec(),
                    Target::EventFd(_) => b"anon_inode:[eventfd]".to_vec(),
                    Target::TimerFd(_) => b"anon_inode:[timerfd]".to_vec(),
                    Target::Inotify(_) => b"anon_inode:inotify".to_vec(),
                    Target::Fanotify(_) => b"anon_inode:fanotify".to_vec(),
                    Target::SignalFd { .. } => b"anon_inode:[signalfd]".to_vec(),
                    Target::PidFd { .. } => b"anon_inode:[pidfd]".to_vec(),
                    _ => b"anon_inode:[unknown]".to_vec(),
                };
                &link_buf
            } else {
                self.check_path_access(fs, &path, self.cred.fsuid, self.cred.fsgid, false)?;
                let filesystem = fs.as_deref_mut().ok_or(-19)?;
                let node = filesystem.lookup_nofollow(&path).map_err(fs_error)?;
                if !node.is_symlink() {
                    return Err(-22);
                }
                link_buf = filesystem.read_link(&node).map_err(fs_error)?;
                &link_buf
            }
        };
        let count = target.len().min(a[3]);
        space.check_writable(a[2], count).map_err(|_| -14)?;
        space
            .copy_to_user(a[2], &target[..count])
            .map_err(|_| -14)?;
        Ok(count as i64)
    }

    pub(super) fn record_mknod_special(&self, dev: u64, ino: u64, file_type: u32, rdev: u64) {
        let mut specials = self.shared.mknod_specials.borrow_mut();
        if specials.len() < 64 {
            specials.push(((dev, ino), file_type, rdev));
        }
    }

    fn apply_mknod_special(&self, dev: u64, meta: &mut Metadata) {
        let specials = self.shared.mknod_specials.borrow();
        if let Some(&(_, file_type, rdev)) = specials
            .iter()
            .find(|(key, _, _)| *key == (dev, meta.inode))
        {
            meta.mode = (meta.mode & 0o7777) | file_type;
            meta.rdev = rdev;
        }
    }

    fn stat_target(
        &self,
        fs: &mut Option<&mut dyn FileSystem>,
        target: &Target,
    ) -> Result<(u64, Metadata), i64> {
        match target {
            Target::Node { node, .. } => {
                let (dev, mut meta) = fs
                    .as_deref_mut()
                    .ok_or(-19)?
                    .metadata(node)
                    .map_err(fs_error)?;
                self.apply_mknod_special(dev, &mut meta);
                Ok((dev, meta))
            }
            // This kernel's console is an anonymous character object,
            // not a claim to be Linux ttyS0 or a disk inode. Its state
            // begins at the software boot epoch and owns no data blocks.
            Target::Input | Target::Output => Ok((
                0,
                Metadata {
                    inode: 1,
                    mode: 0o020666,
                    links: 1,
                    block_size: 4096,
                    ..Metadata::default()
                },
            )),
            Target::Socket(_)
            | Target::EventFd(_)
            | Target::TimerFd(_)
            | Target::Epoll(_)
            | Target::PidFd { .. }
            | Target::Mqueue(_)
            | Target::SignalFd(_)
            | Target::Inotify(_)
            | Target::Fanotify(_) => Ok((
                0,
                Metadata {
                    mode: 0o140777,
                    links: 1,
                    block_size: 4096,
                    ..Metadata::default()
                },
            )),
            Target::AnonHandle(kind) => Ok((
                0,
                Metadata {
                    inode: 0x1_0000 + u64::from(*kind),
                    mode: 0o100600,
                    links: 1,
                    block_size: 4096,
                    ..Metadata::default()
                },
            )),
            Target::Pipe(pipe) => Ok((
                0,
                Metadata {
                    inode: pipe.inode(),
                    mode: 0o010600,
                    links: 1,
                    block_size: 4096,
                    ..Metadata::default()
                },
            )),
        }
    }

    /// Caller-saved express `fstat(80)` writing directly into a pre-validated
    /// 128-byte user RAM destination pointer (zero extra page-table walk, zero
    /// stack copy, and zero `dyn FileSystem` vtable hops for regular RAM files).
    #[inline(never)]
    pub(crate) unsafe fn dispatch_express_fstat(
        &self,
        fs: &mut Option<&mut dyn FileSystem>,
        fd: usize,
        dst: *mut u8,
        no_specials: bool,
    ) -> Option<ExpressStatHit> {
        // SAFETY: sole hart, SIE=0, no active `RefCell` borrow on `OpenFiles`.
        let desc_ptr = unsafe { self.table.raw_description_ptr(fd)? };
        let obj = unsafe { &(*desc_ptr).object };
        let cacheable = match obj {
            Target::Node { node, .. } => {
                if matches!(node, Node::Proc(_)) {
                    return None;
                }
                if no_specials {
                    if let Node::Memory(handle) = node {
                        // SAFETY: caller validated `dst` points to 128 writable user bytes.
                        if let Some(ok) = unsafe { handle.write_stat_direct(dst) } {
                            return ok.then_some(ExpressStatHit::Fd { empty_pa: 0 });
                        }
                    }
                }
                true
            }
            _ => false,
        };
        let (device, data) = self.stat_target(fs, obj).ok()?;
        // SAFETY: caller validated `dst` points to 128 writable user bytes.
        unsafe { metadata::write_stat_to_ptr(&data, device, dst) }.then_some(if cacheable {
            ExpressStatHit::Fd { empty_pa: 0 }
        } else {
            ExpressStatHit::Uncacheable(0)
        })
    }

    /// Caller-saved express `newfstatat(79)` for cached absolute paths (e.g.
    /// `lmbench Simple stat`) writing directly to a pre-validated user pointer.
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    pub(crate) unsafe fn dispatch_express_fstatat(
        &self,
        fs: &mut Option<&mut dyn FileSystem>,
        space: &UserAddressSpace<'_, '_>,
        dirfd: i32,
        path_va: usize,
        flags: u32,
        dst: *mut u8,
        no_specials: bool,
        cache: &mut SliceCache,
    ) -> Option<ExpressStatHit> {
        if flags & !(AT_SYMLINK_NOFOLLOW | AT_NO_AUTOMOUNT | AT_EMPTY_PATH) != 0 || path_va == 0 {
            return None;
        }
        let max_in_page = (PAGE_SIZE - (path_va & (PAGE_SIZE - 1))).min(256);
        if max_in_page == 0 {
            return None;
        }
        let first_slice =
            Self::cached_user_path_slice(space, path_va, max_in_page, &mut cache.path_page)?;
        let path_pa_page = cache.path_page.2;
        let (device, data, hit) = if first_slice[0] == 0 {
            if flags & AT_EMPTY_PATH == 0 || dirfd < 0 {
                return None;
            }
            let empty_pa = path_pa_page + (path_va & (PAGE_SIZE - 1));
            // SAFETY: sole hart, SIE=0, no active `RefCell` borrow on `OpenFiles`.
            let desc_ptr = unsafe { self.table.raw_description_ptr(dirfd as usize)? };
            let obj = unsafe { &(*desc_ptr).object };
            let cacheable = match obj {
                Target::Node { node, .. } => {
                    if matches!(node, Node::Proc(_)) {
                        return None;
                    }
                    if no_specials {
                        if let Node::Memory(handle) = node {
                            // SAFETY: caller validated `dst` points to 128 writable user bytes.
                            if let Some(ok) = unsafe { handle.write_stat_direct(dst) } {
                                return ok.then_some(ExpressStatHit::Fd { empty_pa });
                            }
                        }
                    }
                    true
                }
                _ => false,
            };
            let (device, data) = self.stat_target(fs, obj).ok()?;
            let hit = if cacheable {
                ExpressStatHit::Fd { empty_pa }
            } else {
                ExpressStatHit::Uncacheable(0)
            };
            (device, data, hit)
        } else {
            if self.cred.fsuid != 0 {
                return None;
            }
            let path = Self::fast_abs_slice_from(first_slice)?;
            let path_len = path.len();
            let filesystem = fs.as_deref_mut()?;
            let (device, data) = if let Some(node) = SliceLookup::resolve_node_ref(
                &mut cache.path,
                filesystem,
                path,
                flags & AT_SYMLINK_NOFOLLOW == 0,
            ) {
                if matches!(node, Node::Proc(_)) {
                    return None;
                }
                if no_specials {
                    if let Node::Memory(handle) = node {
                        // SAFETY: caller validated `dst` points to 128 writable user bytes.
                        if let Some(ok) = unsafe { handle.write_stat_direct(dst) } {
                            return ok.then_some(ExpressStatHit::AbsPath {
                                path_pa_page,
                                path_len,
                            });
                        }
                    }
                }
                filesystem.metadata(node).ok()?
            } else {
                let ResolvedSlice { node, .. } = SliceLookup::resolve(
                    &mut cache.path,
                    filesystem,
                    path,
                    flags & AT_SYMLINK_NOFOLLOW == 0,
                )?;
                if matches!(node, Node::Proc(_)) {
                    return None;
                }
                if no_specials {
                    if let Node::Memory(handle) = &node {
                        // SAFETY: caller validated `dst` points to 128 writable user bytes.
                        if let Some(ok) = unsafe { handle.write_stat_direct(dst) } {
                            return ok.then_some(ExpressStatHit::AbsPath {
                                path_pa_page,
                                path_len,
                            });
                        }
                    }
                }
                filesystem.metadata(&node).ok()?
            };
            (
                device,
                data,
                ExpressStatHit::AbsPath {
                    path_pa_page,
                    path_len,
                },
            )
        };
        // SAFETY: caller validated `dst` points to 128 writable user bytes.
        unsafe { metadata::write_stat_to_ptr(&data, device, dst) }.then_some(hit)
    }

    /// Caller-saved express `statx(291)` for cached absolute paths or
    /// `AT_EMPTY_PATH` fds (`musl-la`, `glibc-rv`, `glibc-la` `Simple stat` /
    /// `Simple fstat`) writing directly to a pre-validated 256-byte user pointer.
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    pub(crate) unsafe fn dispatch_express_statx(
        &self,
        fs: &mut Option<&mut dyn FileSystem>,
        space: &UserAddressSpace<'_, '_>,
        dirfd: i32,
        path_va: usize,
        flags: u32,
        mask: u32,
        dst: *mut u8,
        no_specials: bool,
        cache: &mut SliceCache,
    ) -> Option<ExpressStatHit> {
        if flags & !(AT_SYMLINK_NOFOLLOW | AT_NO_AUTOMOUNT | AT_EMPTY_PATH | AT_STATX_SYNC_TYPE)
            != 0
            || (flags & AT_STATX_SYNC_TYPE) == AT_STATX_SYNC_TYPE
            || mask & STATX_RESERVED != 0
            || path_va == 0
        {
            return None;
        }
        let max_in_page = (PAGE_SIZE - (path_va & (PAGE_SIZE - 1))).min(256);
        if max_in_page == 0 {
            return None;
        }
        let first_slice =
            Self::cached_user_path_slice(space, path_va, max_in_page, &mut cache.path_page)?;
        let path_pa_page = cache.path_page.2;
        let (device, data, hit) = if first_slice[0] == 0 {
            if flags & AT_EMPTY_PATH == 0 || dirfd < 0 {
                return None;
            }
            let empty_pa = path_pa_page + (path_va & (PAGE_SIZE - 1));
            // SAFETY: sole hart, SIE=0, no active `RefCell` borrow on `OpenFiles`.
            let desc_ptr = unsafe { self.table.raw_description_ptr(dirfd as usize)? };
            let obj = unsafe { &(*desc_ptr).object };
            let cacheable = match obj {
                Target::Node { node, .. } => {
                    if matches!(node, Node::Proc(_)) {
                        return None;
                    }
                    if no_specials {
                        if let Node::Memory(handle) = node {
                            // SAFETY: caller validated `dst` points to 256 writable user bytes.
                            if let Some(ok) = unsafe { handle.write_statx_direct(dst) } {
                                return ok.then_some(ExpressStatHit::Fd { empty_pa });
                            }
                        }
                    }
                    true
                }
                _ => false,
            };
            let (device, data) = self.stat_target(fs, obj).ok()?;
            let hit = if cacheable {
                ExpressStatHit::Fd { empty_pa }
            } else {
                ExpressStatHit::Uncacheable(0)
            };
            (device, data, hit)
        } else {
            if self.cred.fsuid != 0 {
                return None;
            }
            let path = Self::fast_abs_slice_from(first_slice)?;
            let path_len = path.len();
            let filesystem = fs.as_deref_mut()?;
            let (device, data) = if let Some(node) = SliceLookup::resolve_node_ref(
                &mut cache.path,
                filesystem,
                path,
                flags & AT_SYMLINK_NOFOLLOW == 0,
            ) {
                if matches!(node, Node::Proc(_)) {
                    return None;
                }
                if no_specials {
                    if let Node::Memory(handle) = node {
                        // SAFETY: caller validated `dst` points to 256 writable user bytes.
                        if let Some(ok) = unsafe { handle.write_statx_direct(dst) } {
                            return ok.then_some(ExpressStatHit::AbsPath {
                                path_pa_page,
                                path_len,
                            });
                        }
                    }
                }
                filesystem.metadata(node).ok()?
            } else {
                let ResolvedSlice { node, .. } = SliceLookup::resolve(
                    &mut cache.path,
                    filesystem,
                    path,
                    flags & AT_SYMLINK_NOFOLLOW == 0,
                )?;
                if matches!(node, Node::Proc(_)) {
                    return None;
                }
                if no_specials {
                    if let Node::Memory(handle) = &node {
                        // SAFETY: caller validated `dst` points to 256 writable user bytes.
                        if let Some(ok) = unsafe { handle.write_statx_direct(dst) } {
                            return ok.then_some(ExpressStatHit::AbsPath {
                                path_pa_page,
                                path_len,
                            });
                        }
                    }
                }
                filesystem.metadata(&node).ok()?
            };
            (
                device,
                data,
                ExpressStatHit::AbsPath {
                    path_pa_page,
                    path_len,
                },
            )
        };
        // SAFETY: caller validated `dst` points to 256 writable user bytes.
        unsafe { metadata::write_statx_to_ptr(&data, device, dst) }.then_some(hit)
    }

    fn write_stat_bytes(
        space: &mut UserAddressSpace<'_, '_>,
        address: usize,
        bytes: &[u8],
    ) -> Result<i64, i64> {
        if (address & (PAGE_SIZE - 1)) + bytes.len() <= PAGE_SIZE {
            if let Ok(Some(())) = space.try_with_private_write_slice(address, bytes.len(), |dst| {
                dst.copy_from_slice(bytes);
            }) {
                return Ok(0);
            }
        }
        space
            .check_writable(address, bytes.len())
            .map_err(|_| -14)?;
        space.copy_to_user(address, bytes).map_err(|_| -14)?;
        Ok(0)
    }

    fn write_stat(
        space: &mut UserAddressSpace<'_, '_>,
        address: usize,
        device: u64,
        data: &Metadata,
    ) -> Result<i64, i64> {
        let out = metadata::stat_bytes(data, device).ok_or(-75)?;
        Self::write_stat_bytes(space, address, &out)
    }

    fn write_statx(
        space: &mut UserAddressSpace<'_, '_>,
        address: usize,
        device: u64,
        data: &Metadata,
    ) -> Result<i64, i64> {
        let out = metadata::statx_bytes(data, device).ok_or(-75)?;
        Self::write_stat_bytes(space, address, &out)
    }

    fn stat_at_target(
        &self,
        fs: &mut Option<&mut dyn FileSystem>,
        space: &mut UserAddressSpace<'_, '_>,
        dirfd: i32,
        path_address: usize,
        empty_path: bool,
        nofollow: bool,
    ) -> Result<(u64, Metadata), i64> {
        let raw = self.read_user_path(space, path_address)?;
        if raw.is_empty() {
            if !empty_path {
                return Err(-2);
            }
            if dirfd == AT_FDCWD {
                Self::validate_directory(fs, &self.cwd, self.cwd_node.as_ref())?;
                let filesystem = fs.as_deref_mut().ok_or(-19)?;
                let node = filesystem.lookup(&self.cwd).map_err(fs_error)?;
                filesystem.metadata(&node).map_err(fs_error)
            } else {
                let description = self.table.description(dirfd as usize).map_err(fd_error)?;
                self.stat_target(fs, &description.object)
            }
        } else {
            let path = self.resolve_path(fs, raw, dirfd)?;
            self.check_path_access(fs, &path, self.cred.fsuid, self.cred.fsgid, false)?;
            let filesystem = fs.as_deref_mut().ok_or(-19)?;
            let node = if nofollow {
                filesystem.lookup_nofollow(&path).map_err(fs_error)?
            } else {
                filesystem.lookup(&path).map_err(fs_error)?
            };
            let (dev, mut meta) = filesystem.metadata(&node).map_err(fs_error)?;
            self.apply_mknod_special(dev, &mut meta);
            Ok((dev, meta))
        }
    }

    /// This path-based frontend deliberately rejects detached/replaced cwd or
    /// dirfd names, rather than redirecting an old directory handle into a new
    /// same-named inode. Full Linux detached-dentry traversal is not supported.
    fn validate_directory(
        fs: &mut Option<&mut dyn FileSystem>,
        path: &[u8],
        expected: Option<&Node>,
    ) -> Result<(), i64> {
        if let Some(expected) = expected {
            let filesystem = fs.as_deref_mut().ok_or(-19)?;
            let actual = filesystem.lookup(path).map_err(fs_error)?;
            let old = filesystem.metadata(expected).map_err(fs_error)?;
            let new = filesystem.metadata(&actual).map_err(fs_error)?;
            if (old.0, old.1.inode) != (new.0, new.1.inode) {
                return Err(-2);
            }
        }
        Ok(())
    }

    /// Normalize only AFTER filesystem lookup validated each component's
    /// directory type. Otherwise /regular/.. would incorrectly become root.
    pub fn canonical(path: &[u8]) -> Result<Vec<u8>, i64> {
        let mut out = Vec::new();
        out.try_reserve_exact(path.len().max(1)).map_err(|_| -12)?;
        out.push(b'/');
        for component in path.split(|&byte| byte == b'/') {
            match component {
                b"" | b"." => {}
                b".." => {
                    if out.len() > 1 {
                        let slash = out
                            .iter()
                            .rposition(|&byte| byte == b'/')
                            .expect("absolute path");
                        out.truncate(slash.max(1));
                    }
                }
                name => {
                    if out.len() != 1 {
                        out.push(b'/');
                    }
                    out.extend_from_slice(name);
                }
            }
        }
        Ok(out)
    }

    /// Outlined translation-miss helper for [`Self::cached_user_path_slice`] so
    /// hot express path syscalls avoid register-spill bloat from page-table walks.
    #[inline(never)]
    fn cached_user_path_slice_miss(
        space: &UserAddressSpace<'_, '_>,
        path_ptr: usize,
        max_in_page: usize,
        tag: u64,
        va_page: usize,
        path_page: &mut (u64, usize, usize),
    ) -> Option<usize> {
        let pa_rw = space.resolve_private_read_page(path_ptr, max_in_page)?;
        let base = pa_rw & !(PAGE_SIZE - 1);
        *path_page = (tag, va_page, base);
        Some(base)
    }

    /// Resolve a single readable user page slice `[ptr, ptr + max_in_page)`
    /// using the 1-slot `SliceCache::path_page` translation cache.
    #[inline(always)]
    fn cached_user_path_slice<'s>(
        space: &UserAddressSpace<'_, '_>,
        path_ptr: usize,
        max_in_page: usize,
        path_page: &mut (u64, usize, usize),
    ) -> Option<&'s [u8]> {
        let va_page = path_ptr & !(PAGE_SIZE - 1);
        let page_off = path_ptr & (PAGE_SIZE - 1);
        let tag = space.tlb_tag();
        let pa_base = if path_page.1 == va_page && path_page.0 == tag {
            path_page.2
        } else {
            Self::cached_user_path_slice_miss(
                space,
                path_ptr,
                max_in_page,
                tag,
                va_page,
                path_page,
            )?
        };
        // SAFETY: `pa_base` is a validated readable private user page matching
        // current `space.tlb_tag()`, sole hart with SIE=0, and
        // `page_off + max_in_page <= PAGE_SIZE`.
        Some(unsafe { core::slice::from_raw_parts((pa_base + page_off) as *const u8, max_in_page) })
    }

    /// Cold 2-page-straddling user path copy (`musl` `strdup` 48-byte slots
    /// crossing a 4 KiB page boundary every ~85 strings) so express `unlinkat`/
    /// `openat` and `fast_at_path` never fall back to `TERMINATE` and wipe
    /// `SliceCache::parent_dir`.
    #[inline(never)]
    fn copy_cross_page_user_path<'p>(
        space: &UserAddressSpace<'_, '_>,
        path_ptr: usize,
        head_slice: &[u8],
        buf: &'p mut [core::mem::MaybeUninit<u8>; 256],
        path_page: &mut (u64, usize, usize),
    ) -> Option<&'p [u8]> {
        let head_len = head_slice.len();
        if head_len == 0 || head_len >= 256 {
            return None;
        }
        let next_va = path_ptr.checked_add(head_len)?;
        debug_assert_eq!(next_va & (PAGE_SIZE - 1), 0);
        let tail_cap = 256 - head_len;
        let tail_slice = Self::cached_user_path_slice(space, next_va, tail_cap, path_page)?;
        let nul_in_tail = tail_slice.iter().position(|&b| b == 0)?;
        let total = head_len + nul_in_tail + 1;
        let dst = buf.as_mut_ptr().cast::<u8>();
        // SAFETY: `head_len + nul_in_tail + 1 <= 256`, disjoint stack `buf`,
        // `head_slice` and `tail_slice` are validated readable user RAM slices.
        unsafe {
            core::ptr::copy_nonoverlapping(head_slice.as_ptr(), dst, head_len);
            core::ptr::copy_nonoverlapping(tail_slice.as_ptr(), dst.add(head_len), nul_in_tail + 1);
            Some(core::slice::from_raw_parts(dst, total))
        }
    }

    /// Stack-allocated zero-heap helper for absolute non-`/proc` paths in the
    /// trap fast path. Rejects relative paths, `chroot` prefixes, non-root
    /// callers, `/proc` paths, `/..` or `/.` components, `//`, and paths
    /// crossing a page boundary so the normal slow path handles all edge cases.
    /// Validate a single-page normalized non-`/proc` absolute path directly
    /// from an already-resolved user RAM slice without copying onto the stack.
    #[inline]
    fn fast_abs_slice_from(src: &[u8]) -> Option<&[u8]> {
        if src.len() < 2 || src[0] != b'/' {
            return None;
        }
        let mut i = 1usize;
        let mut prev = b'/';
        while i < src.len() {
            let b = src[i];
            if b == 0 {
                if i < 2 || prev == b'/' {
                    return None;
                }
                if i >= 5 && &src[..5] == b"/proc" {
                    return None;
                }
                return Some(&src[..i]);
            }
            if prev == b'/' && (b == b'/' || b == b'.') {
                return None;
            }
            prev = b;
            i += 1;
        }
        None
    }

    fn fast_abs_path<'p>(
        &self,
        space: &UserAddressSpace<'_, '_>,
        path_ptr: usize,
        buf: &'p mut [core::mem::MaybeUninit<u8>; 256],
        path_page: &mut (u64, usize, usize),
    ) -> Option<&'p [u8]> {
        if self.cred.fsuid != 0 || path_ptr == 0 {
            return None;
        }
        let max_in_page = (PAGE_SIZE - (path_ptr & (PAGE_SIZE - 1))).min(buf.len());
        if max_in_page < 2 {
            return None;
        }
        let src = Self::cached_user_path_slice(space, path_ptr, max_in_page, path_page)?;
        if src[0] != b'/' {
            return None;
        }
        let mut i = 1usize;
        let mut prev = b'/';
        while i < src.len() {
            let b = src[i];
            if b == 0 {
                if i < 2 || prev == b'/' {
                    return None;
                }
                if i >= 5 && &src[..5] == b"/proc" {
                    return None;
                }
                // SAFETY: `i <= max_in_page <= buf.len()`; copying initialized
                // bytes from `src[..i]` into `buf[..i]` (disjoint stack buffer).
                unsafe {
                    core::ptr::copy_nonoverlapping(src.as_ptr(), buf.as_mut_ptr().cast::<u8>(), i);
                }
                // SAFETY: `buf[..i]` was just initialized above.
                return Some(unsafe { core::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), i) });
            }
            if prev == b'/' && (b == b'/' || b == b'.') {
                return None;
            }
            prev = b;
            i += 1;
        }
        None
    }

    /// Stack-allocated zero-heap helper for absolute OR `AT_FDCWD` simple
    /// relative paths (no `.`/`..`/`//`/`/proc`) in in-trap create/unlink fast paths.
    #[allow(clippy::too_many_arguments)]
    fn fast_at_path<'p>(
        &self,
        fs: &mut Option<&mut dyn FileSystem>,
        space: &UserAddressSpace<'_, '_>,
        dirfd: i32,
        path_ptr: usize,
        buf: &'p mut [core::mem::MaybeUninit<u8>; 256],
        cwd_validated: &mut bool,
        path_page: &mut (u64, usize, usize),
    ) -> Option<&'p [u8]> {
        if self.cred.fsuid != 0 || path_ptr == 0 {
            return None;
        }
        let max_in_page = (PAGE_SIZE - (path_ptr & (PAGE_SIZE - 1))).min(buf.len());
        if max_in_page == 0 {
            return None;
        }
        let page1 = Self::cached_user_path_slice(space, path_ptr, max_in_page, path_page)?;
        let mut cross_buf = [core::mem::MaybeUninit::<u8>::uninit(); 256];
        let src: &[u8] = if max_in_page < 256 && !page1.contains(&0) {
            Self::copy_cross_page_user_path(space, path_ptr, page1, &mut cross_buf, path_page)?
        } else {
            page1
        };
        if src.len() < 2 {
            return None;
        }
        let dst_base = buf.as_mut_ptr().cast::<u8>();
        let first = *src.first()?;
        if first == 0 {
            return None;
        }
        if first == b'/' {
            let mut i = 1usize;
            let mut prev = b'/';
            while i < src.len() {
                let b = src[i];
                if b == 0 {
                    if i < 2 || prev == b'/' {
                        return None;
                    }
                    if i >= 5 && &src[..5] == b"/proc" {
                        return None;
                    }
                    // SAFETY: `i <= max_in_page <= 256`, disjoint stack `buf`.
                    unsafe {
                        core::ptr::copy_nonoverlapping(src.as_ptr(), dst_base, i);
                    }
                    // SAFETY: `buf[..i]` was initialized above.
                    return Some(unsafe { core::slice::from_raw_parts(dst_base, i) });
                }
                if prev == b'/' && (b == b'/' || b == b'.') {
                    return None;
                }
                prev = b;
                i += 1;
            }
            None
        } else {
            if dirfd != AT_FDCWD || self.cwd.starts_with(b"/proc") {
                return None;
            }
            let cwd = &self.cwd;
            let need_slash = !cwd.ends_with(b"/");
            let prefix = cwd.len() + usize::from(need_slash);
            if prefix >= buf.len() {
                return None;
            }
            let limit = src.len().min(buf.len() - prefix);
            let mut i = 0usize;
            let mut prev = b'/';
            while i < limit {
                let b = src[i];
                if b == 0 {
                    if i == 0 || prev == b'/' {
                        return None;
                    }
                    // SAFETY: `prefix + i <= buf.len() == 256`, disjoint stack `buf`.
                    unsafe {
                        core::ptr::copy_nonoverlapping(cwd.as_ptr(), dst_base, cwd.len());
                        if need_slash {
                            dst_base.add(cwd.len()).write(b'/');
                        }
                        core::ptr::copy_nonoverlapping(src.as_ptr(), dst_base.add(prefix), i);
                    }
                    let total = prefix + i;
                    // SAFETY: `buf[..total]` was initialized above.
                    let slice = unsafe { core::slice::from_raw_parts(dst_base, total) };
                    if total >= 5 && &slice[..5] == b"/proc" {
                        return None;
                    }
                    if !*cwd_validated {
                        Self::validate_directory(fs, &self.cwd, self.cwd_node.as_ref()).ok()?;
                        *cwd_validated = true;
                    }
                    return Some(slice);
                }
                if prev == b'/' && (b == b'/' || b == b'.') {
                    return None;
                }
                prev = b;
                i += 1;
            }
            None
        }
    }

    /// Returns true if any inotify watch, fanotify mark, or memfd seal is
    /// currently registered in this process family. Computed once per slice in
    /// `FastFileGuard::arm` since none of those hooks can be added in-trap.
    #[inline]
    pub fn has_fast_io_hooks(&self) -> bool {
        self.shared.inotify_hub.borrow().has_watches()
            || self.shared.fanotify_hub.borrow().has_marks()
            || !self.shared.memfd_seals.borrow().is_empty()
    }

    /// Returns true if any named FIFO or `mknod` special entry is currently
    /// registered in this process family. Computed once per slice since neither
    /// can be added in-trap.
    #[inline]
    pub fn has_fast_specials(&self) -> bool {
        !self.shared.fifos.borrow().is_empty() || !self.shared.mknod_specials.borrow().is_empty()
    }

    /// Current `RLIMIT_FSIZE` soft limit cached for express file writes.
    #[inline(always)]
    pub fn fsize_limit(&self) -> u64 {
        self.shared.fsize_limit.get()
    }

    #[inline(always)]
    pub(crate) fn is_root_fs_cred(&self) -> bool {
        self.cred.fsuid == 0 && self.cred.fsgid == 0
    }

    /// Direct pointer to the open description for `fd` without a `RefMut` guard.
    ///
    /// # Safety
    /// Same sole-hart SIE=0 non-reentrant contract as `fd::Table::raw_description_ptr`.
    #[inline]
    pub unsafe fn raw_description_ptr(&self, fd: usize) -> Option<*mut fd::Description<Target>> {
        // SAFETY: forwarded from caller.
        unsafe { self.table.raw_description_ptr(fd) }
    }

    /// Dedicated small-stack fast path for hot, non-blocking I/O syscalls
    /// (`lseek`, `read`, `write`, `pread64`, `pwrite64`, `sendto`, `recvfrom`,
    /// `close`, `fstat`) executed inline on the trap stack without unwinding
    /// through `UserContext` or the outer scheduler loop. Stack-heavy fast
    /// paths (path lookup, `pselect6`/`ppoll`, `readv`/`writev`, socket
    /// control) are outlined into `#[inline(never)]` helpers so hot `read`/
    /// `write`/`lseek` keep a minimal prologue and zero large stack arrays.
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    pub fn dispatch_fast_io(
        &mut self,
        pool: &'a fd::OpenFiles<Target>,
        fs: &mut Option<&mut dyn FileSystem>,
        space: &mut UserAddressSpace<'_, '_>,
        request: crate::syscall::FileRequest,
        nofile: usize,
        locks_empty: bool,
        allow_ipc_fast: bool,
        no_hooks: bool,
        no_specials: bool,
        pre_wait: &mut Option<Option<u64>>,
        cache: &mut SliceCache,
    ) -> Option<i64> {
        let a = request.args;
        match request.number {
            34 | 35 | 56 | 79 | 291 => {
                return self.dispatch_fast_path_io(
                    pool,
                    fs,
                    space,
                    request,
                    nofile,
                    locks_empty,
                    no_hooks,
                    no_specials,
                    cache,
                );
            }
            crate::syscall::SYS_PSELECT6 => {
                return self.dispatch_fast_pselect6(space, a, cache);
            }
            crate::syscall::SYS_PPOLL => {
                return self.dispatch_fast_ppoll(space, a, nofile);
            }
            198 | 199 => {
                return match self.socket_io(fs, pool, space, request, nofile) {
                    Some(FileOutcome::Return(val)) => Some(val),
                    _ => None,
                };
            }
            _ => {}
        }
        let fd = a[0] as u32 as i32;
        if fd < 0 {
            return None;
        }
        let descriptor = fd as usize;
        match request.number {
            57 => {
                if !locks_empty || !no_hooks {
                    return None;
                }
                let can_fast_close = {
                    let desc = self.table.description(descriptor).ok()?;
                    match &desc.object {
                        Target::Node { node, .. } => !matches!(node, Node::Proc(_)),
                        Target::Socket(_) => true,
                        Target::Pipe(_) => allow_ipc_fast,
                        _ => false,
                    }
                };
                if !can_fast_close {
                    return None;
                }
                self.table.close(descriptor).ok()?;
                Some(0)
            }
            62 => {
                let mut description = self.table.description(descriptor).ok()?;
                let Target::Node { node, .. } = &description.object else {
                    return None;
                };
                if node.memory_device().is_some() || node.is_directory() {
                    return None;
                }
                let base: i128 = match a[2] as u32 {
                    0 => 0,
                    1 => description.offset as i128,
                    2 => fs.as_deref_mut()?.metadata(node).ok()?.1.size as i128,
                    _ => return None,
                };
                let next = base.checked_add(a[1] as i64 as i128)?;
                if next < 0 || next > i64::MAX as i128 {
                    return None;
                }
                description.offset = next as u64;
                Some(next as i64)
            }
            63 | 67 => {
                let count = a[2];
                if count > isize::MAX as usize {
                    return None;
                }
                let mut description = self.table.description(descriptor).ok()?;
                let desc = &mut *description;
                if desc.status_flags & 3 == 1 {
                    return None; // O_WRONLY
                }
                match &desc.object {
                    Target::Node { node, .. } => {
                        if let Some(kind) = node.memory_device() {
                            if count == 0 {
                                return Some(0);
                            }
                            return match kind {
                                DeviceKind::Null => Some(0),
                                DeviceKind::Zero | DeviceKind::Full => {
                                    let want = count.min(65536);
                                    a[1].checked_add(want)?;
                                    if (a[1] & (PAGE_SIZE - 1)) + want <= PAGE_SIZE {
                                        return match space.try_with_private_write_slice(
                                            a[1],
                                            want,
                                            |dst| {
                                                // SAFETY: `dst` is valid writable RAM of length `want`.
                                                unsafe {
                                                    gensokyo::mm::phys::fast_zero_bytes(
                                                        dst.as_mut_ptr(),
                                                        dst.len(),
                                                    );
                                                }
                                            },
                                        ) {
                                            Ok(Some(())) => Some(want as i64),
                                            _ => None,
                                        };
                                    }
                                    let mut cursor = UserL0Cursor::new();
                                    let mut done = 0usize;
                                    while done < want {
                                        let addr = a[1] + done;
                                        let chunk =
                                            (want - done).min(PAGE_SIZE - (addr & (PAGE_SIZE - 1)));
                                        match cursor.with_private_write_slice(
                                            space,
                                            addr,
                                            chunk,
                                            |dst| {
                                                // SAFETY: validated writable user page slice.
                                                unsafe {
                                                    gensokyo::mm::phys::fast_zero_bytes(
                                                        dst.as_mut_ptr(),
                                                        dst.len(),
                                                    );
                                                }
                                            },
                                        ) {
                                            Ok(Some(())) => done += chunk,
                                            _ if done > 0 => break,
                                            _ => return None,
                                        }
                                    }
                                    Some(done as i64)
                                }
                                _ => None,
                            };
                        }
                        if !no_hooks || !node.is_regular() || matches!(node, Node::Proc(_)) {
                            return None;
                        }
                        let pos = if request.number == 67 {
                            let off = a[3] as i64;
                            if off < 0 {
                                return None;
                            }
                            off as u64
                        } else {
                            desc.offset
                        };
                        if count == 0 {
                            return Some(0);
                        }
                        if pos
                            .checked_add(count as u64)
                            .is_none_or(|end| end > i64::MAX as u64)
                        {
                            return None;
                        }
                        let got = if (a[1] & (PAGE_SIZE - 1)) + count <= PAGE_SIZE {
                            if let Node::Memory(handle) = node {
                                match space.try_with_private_write_slice(a[1], count, |dst| {
                                    handle.fast_read_at(pos, dst)
                                }) {
                                    Ok(Some(Some(n))) if n <= count => n,
                                    _ => return None,
                                }
                            } else {
                                let filesystem = fs.as_deref_mut()?;
                                match space.try_with_private_write_slice(a[1], count, |dst| {
                                    filesystem.read_at(node, pos, dst)
                                }) {
                                    Ok(Some(Ok(n))) if n <= count => n,
                                    _ => return None,
                                }
                            }
                        } else if matches!(request.number, 63 | 67) && count <= 1_048_576 {
                            let filesystem = fs.as_deref_mut()?;
                            fast_read_regular_multipage(filesystem, space, node, pos, a[1], count)?
                        } else {
                            return None;
                        };
                        if request.number == 63 {
                            desc.offset = pos + got as u64;
                        }
                        Some(got as i64)
                    }
                    Target::Pipe(pipe) if request.number == 63 => {
                        if count == 0 {
                            return Some(0);
                        }
                        if count > 65536 || a[1].checked_add(count).is_none() {
                            return None;
                        }
                        if !cfg!(feature = "serial-dispatch") && count >= PAGE_SIZE {
                            // SAFETY: family-scoped pipe drops before FramePool in `process::run`.
                            match unsafe { pipe.try_read_cow(space, a[1], count) } {
                                Ok(Some(n)) => return Some(n as i64),
                                Err(gensokyo::pipe::Error::WouldBlock)
                                    if desc.status_flags & 0x800 == 0 =>
                                {
                                    *pre_wait = Some(None);
                                    return None;
                                }
                                Ok(None) => {}
                                Err(_) => return None,
                            }
                        }
                        if (a[1] & (PAGE_SIZE - 1)) + count <= PAGE_SIZE {
                            // Check empty blocking pipe BEFORE walking the user page table
                            // so `lat_ctx` / `Pipe latency` / `hackbench` skip a 4-level
                            // software walk on every blocking 1-byte pipe read.
                            if pipe.readable_bytes() == 0 {
                                return if !pipe.has_writers() {
                                    Some(0)
                                } else if desc.status_flags & 0x800 == 0 {
                                    *pre_wait = Some(None);
                                    None
                                } else {
                                    Some(-11)
                                };
                            }
                            let got = match space
                                .try_with_private_write_slice(a[1], count, |dst| pipe.peek(dst))
                            {
                                Ok(Some(Ok(n))) => n,
                                Ok(Some(Err(gensokyo::pipe::Error::WouldBlock)))
                                    if desc.status_flags & 0x800 == 0 =>
                                {
                                    *pre_wait = Some(None);
                                    return None;
                                }
                                _ => return None,
                            };
                            if got > 0 {
                                pipe.discard(got).ok()?;
                            }
                            Some(got as i64)
                        } else {
                            let want = pipe.readable_bytes().min(count);
                            if want == 0 {
                                return None;
                            }
                            // Pre-check that every destination page for the
                            // available pipe bytes is already materialized and
                            // private-writable so a Reserved demand-fault stack
                            // page never causes a spurious short read (e.g.
                            // LTP epoll_wait01 SAFE_READ(65536)).
                            let mut check = 0usize;
                            while check < want {
                                let addr = a[1] + check;
                                let chunk =
                                    (want - check).min(PAGE_SIZE - (addr & (PAGE_SIZE - 1)));
                                match space.try_with_private_write_slice(addr, chunk, |_| ()) {
                                    Ok(Some(())) => {}
                                    _ => return None,
                                }
                                check += chunk;
                            }
                            let mut done = 0usize;
                            while done < want {
                                let addr = a[1] + done;
                                let chunk = (want - done).min(PAGE_SIZE - (addr & (PAGE_SIZE - 1)));
                                let got =
                                    match space.try_with_private_write_slice(addr, chunk, |dst| {
                                        pipe.peek(dst)
                                    }) {
                                        Ok(Some(Ok(n))) => n,
                                        _ if done > 0 => break,
                                        _ => return None,
                                    };
                                if got == 0 {
                                    break;
                                }
                                pipe.discard(got).ok()?;
                                done += got;
                                if got < chunk {
                                    break;
                                }
                            }
                            if done == 0 {
                                return None;
                            }
                            Some(done as i64)
                        }
                    }
                    Target::Socket(socket) if request.number == 63 => {
                        let nonblock = desc.status_flags & 0x800 != 0;
                        match Self::socket_recv(space, socket, request) {
                            Ok(n) => Some(n),
                            Err(-11) if !nonblock && !socket.borrow().has_timeout() => {
                                *pre_wait = Some(None);
                                None
                            }
                            _ => None,
                        }
                    }
                    _ => None,
                }
            }
            64 | 68 => {
                let count = a[2];
                if count > isize::MAX as usize {
                    return None;
                }
                let mut description = self.table.description(descriptor).ok()?;
                let desc = &mut *description;
                if desc.status_flags & 3 == 0 {
                    return None; // O_RDONLY
                }
                match &desc.object {
                    Target::Node { node, .. } => {
                        if matches!(node.memory_device(), Some(DeviceKind::Full)) {
                            return None;
                        }
                        if node.memory_device().is_some()
                            || matches!(node, Node::Device(gensokyo::fs::vfs::DeviceKind::Loop0))
                        {
                            if Self::device_buffer(a[1], count).is_err() {
                                return None;
                            }
                            return Some(count.min(MAX_RW_COUNT) as i64);
                        }
                        if !no_hooks
                            || !node.is_regular()
                            || matches!(node, Node::Proc(_))
                            || desc.status_flags & 0x400 != 0
                        {
                            return None;
                        }
                        let pos = if request.number == 68 {
                            let off = a[3] as i64;
                            if off < 0 {
                                return None;
                            }
                            off as u64
                        } else {
                            desc.offset
                        };
                        if count == 0 {
                            return Some(0);
                        }
                        let end = pos.checked_add(count as u64)?;
                        if end > i64::MAX as u64 || end > self.shared.fsize_limit.get() {
                            return None;
                        }
                        let got = if (a[1] & (PAGE_SIZE - 1)) + count <= PAGE_SIZE {
                            if let Node::Memory(handle) = node {
                                match space.try_with_private_read_slice(a[1], count, |src| {
                                    if let Some(n) = handle.fast_write_at(pos, src) {
                                        Ok(n)
                                    } else {
                                        fs.as_deref_mut()
                                            .ok_or(FsError::IoError)?
                                            .write_at(node, pos, src)
                                    }
                                }) {
                                    Ok(Some(Ok(n))) if n <= count => n,
                                    _ => return None,
                                }
                            } else {
                                let filesystem = fs.as_deref_mut()?;
                                match space.try_with_private_read_slice(a[1], count, |src| {
                                    filesystem.write_at(node, pos, src)
                                }) {
                                    Ok(Some(Ok(n))) if n <= count => n,
                                    _ => return None,
                                }
                            }
                        } else if matches!(request.number, 64 | 68) && count <= 1_048_576 {
                            let filesystem = fs.as_deref_mut()?;
                            fast_write_regular_multipage(filesystem, space, node, pos, a[1], count)?
                        } else {
                            return None;
                        };
                        if request.number == 64 {
                            desc.offset = pos + got as u64;
                        }
                        Some(got as i64)
                    }
                    Target::Pipe(pipe) if request.number == 64 => {
                        if count == 0 {
                            return Some(0);
                        }
                        if count > 65536 || a[1].checked_add(count).is_none() {
                            return None;
                        }
                        if !cfg!(feature = "serial-dispatch")
                            && count >= gensokyo::pipe::COW_MIN_BYTES
                        {
                            // SAFETY: family-scoped pipe drops before FramePool in `process::run`.
                            match unsafe { pipe.try_write_cow(space, a[1], count) } {
                                Ok(Some(n)) => return Some(n as i64),
                                Err(gensokyo::pipe::Error::WouldBlock)
                                    if desc.status_flags & 0x800 == 0 =>
                                {
                                    *pre_wait = Some(None);
                                    return None;
                                }
                                Ok(None) => {}
                                Err(_) => return None,
                            }
                        }
                        if (a[1] & (PAGE_SIZE - 1)) + count <= PAGE_SIZE {
                            match space.try_with_private_read_slice(a[1], count, |src| {
                                pipe.write(src, count <= gensokyo::pipe::PIPE_BUF)
                            }) {
                                Ok(Some(Ok(n))) => Some(n as i64),
                                Ok(Some(Err(gensokyo::pipe::Error::WouldBlock)))
                                    if desc.status_flags & 0x800 == 0 =>
                                {
                                    *pre_wait = Some(None);
                                    None
                                }
                                _ => None,
                            }
                        } else if count > gensokyo::pipe::PIPE_BUF {
                            // POSIX only requires atomicity for writes <= PIPE_BUF;
                            // larger transfers (e.g. lmbench 64 KiB bw_pipe) may
                            // stream page-by-page without an intermediate buffer.
                            let mut done = 0usize;
                            while done < count {
                                let addr = a[1] + done;
                                let chunk =
                                    (count - done).min(PAGE_SIZE - (addr & (PAGE_SIZE - 1)));
                                let n =
                                    match space.try_with_private_read_slice(addr, chunk, |src| {
                                        pipe.write(src, false)
                                    }) {
                                        Ok(Some(Ok(n))) => n,
                                        _ if done > 0 => break,
                                        _ => return None,
                                    };
                                done += n;
                                if n < chunk {
                                    break;
                                }
                            }
                            if done == 0 {
                                return None;
                            }
                            Some(done as i64)
                        } else {
                            return None;
                        }
                    }
                    Target::Socket(socket) if request.number == 64 => {
                        let nonblock = desc.status_flags & 0x800 != 0;
                        match self.socket_send(space, socket, request) {
                            Ok(n) => Some(n),
                            Err(-11) if !nonblock => {
                                *pre_wait = Some(None);
                                None
                            }
                            _ => None,
                        }
                    }
                    _ => None,
                }
            }
            65 | 66 | 69 | 70 => {
                self.dispatch_fast_vec_io(fs, space, descriptor, request, no_hooks)
            }
            80 => {
                let description = self.table.description(descriptor).ok()?;
                if let Target::Node { node, .. } = &description.object {
                    if matches!(node, Node::Proc(_)) {
                        return None;
                    }
                }
                let (device, data) = self.stat_target(fs, &description.object).ok()?;
                Self::write_stat(space, a[1], device, &data).ok()
            }
            206 | 207 => {
                let _ = allow_ipc_fast;
                let flags = a[3];
                let allowed = 0x40
                    | if request.number == 206 { 0x4000 } else { 0 }
                    | if request.number == 207 { 0x2 } else { 0 };
                if flags & !allowed != 0 {
                    return None;
                }
                let description = self.table.description(descriptor).ok()?;
                let nonblock = description.status_flags & 0x800 != 0;
                let Target::Socket(socket) = &description.object else {
                    return None;
                };
                let res = if request.number == 206 {
                    self.socket_send(space, socket, request)
                } else {
                    Self::socket_recv(space, socket, request)
                };
                match res {
                    Ok(n) => Some(n),
                    Err(-11)
                        if !nonblock
                            && flags & 0x40 == 0
                            && (request.number == 206 || !socket.borrow().has_timeout()) =>
                    {
                        *pre_wait = Some(None);
                        None
                    }
                    _ => None,
                }
            }
            200 | 201 | 202 | 203 | 204 | 205 | 208 | 209 | 242 => {
                match self.socket_io(fs, pool, space, request, nofile) {
                    Some(FileOutcome::Return(val)) => Some(val),
                    Some(FileOutcome::Wait(deadline)) => {
                        *pre_wait = Some(deadline);
                        None
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// Caller-saved express stream-socket `read(63)` / `write(64)` (`iperf3`
    /// TCP hot path), avoiding full 32-GPR traps and `try_fast_file_syscall`.
    /// Returns `Some(Ok(n))` when handled, `Some(Err(would_block_pre_wait))`
    /// when a blocking socket must park in `FileWaiting`, or `None` to fall back.
    ///
    /// # Safety
    /// Sole hart with SIE=0; `desc_ptr` points to a live `Description<Target>`
    /// belonging to this process's open-file table.
    #[inline(always)]
    #[allow(clippy::too_many_arguments)]
    pub(crate) unsafe fn express_stream_socket_rw(
        &self,
        space: &mut UserAddressSpace<'_, '_>,
        desc_ptr: *mut fd::Description<Target>,
        fd: usize,
        buf: usize,
        count: usize,
        nr: usize,
        thread_idx: u16,
    ) -> Option<Result<i64, bool>> {
        let desc = unsafe { &*desc_ptr };
        if desc.status_flags & 0x200000 != 0 {
            return None;
        }
        let Target::Socket(socket) = &desc.object else {
            return None;
        };
        let nonblock = desc.status_flags & 0x800 != 0;
        let req = crate::syscall::FileRequest {
            number: nr,
            args: [fd, buf, count, 0, 0, 0],
        };
        let res = if nr == 64 {
            self.socket_send(space, socket, req)
        } else {
            Self::socket_recv(space, socket, req)
        };
        match res {
            Ok(n) => Some(Ok(n)),
            Err(-11) if !nonblock && (nr == 64 || !socket.borrow().has_timeout()) => {
                if let Ok(mut sock) = socket.try_borrow_mut() {
                    if nr == 64 {
                        sock.set_write_waiter(thread_idx);
                    } else {
                        sock.set_read_waiter(thread_idx);
                    }
                }
                Some(Err(true))
            }
            Err(-32) if nr == 64 => None,
            Err(e) => Some(Ok(e)),
        }
    }

    /// Caller-saved express socket control syscalls (`198`/`200`/`203`/`208`/`209`)
    /// bypassing full 32-GPR traps and `try_fast_file_syscall`.
    #[inline(always)]
    pub(crate) fn express_socket_ctrl(
        &mut self,
        fs: &mut Option<&mut dyn FileSystem>,
        pool: &'a fd::OpenFiles<Target>,
        space: &mut UserAddressSpace<'_, '_>,
        request: crate::syscall::FileRequest,
        nofile: usize,
        pre_wait: &mut Option<Option<u64>>,
    ) -> Option<i64> {
        match self.socket_io(fs, pool, space, request, nofile) {
            Some(FileOutcome::Return(val)) => Some(val),
            Some(FileOutcome::Wait(deadline)) => {
                *pre_wait = Some(deadline);
                None
            }
            _ => None,
        }
    }

    /// Ultra-lean in-place express close for a descriptor matching
    /// `EXPRESS_ASM_CTX.cached_fd` (`lat_fs` `benchmark_mk` hot path): drops
    /// only the 8-byte `Handle` (and `parent` `Rc` if `Joined`) in place
    /// without an uninlined closure, `Rc::drop_slow` call edges, stack copy of
    /// `Target`, or `drop_in_place::<Option<Description<Target>>>`.
    #[cfg(not(feature = "perf-profile"))]
    #[inline(always)]
    pub(crate) fn try_express_close_cached_leaf(&mut self, descriptor: usize) -> Option<i64> {
        struct CachedRamFastDrop;
        impl fd::FastDropInPlace<Target> for CachedRamFastDrop {
            #[inline(always)]
            unsafe fn try_drop_in_place(obj: &mut Target) -> bool {
                match obj {
                    Target::Node {
                        node: Node::Memory(h),
                        path: NodePath::Joined { parent, .. } | NodePath::Shared(parent),
                    } => {
                        if h.strong_count() <= 1 || Rc::strong_count(parent) <= 1 {
                            return false;
                        }
                        // SAFETY: sole hart with SIE=0; `h` (`Rc<ramfs::Node>`) and
                        // `parent` (`Rc<Vec<u8>>`) are two disjoint live heap
                        // allocations verified `strong_count > 1` above, so
                        // decrementing `h` cannot alter `parent`'s count. Asserting
                        // `> 1` immediately before each `drop(ptr::read(..))` lets
                        // LLVM prove `Rc::drop_slow` unreachable and keep
                        // `express_close` a zero-spill leaf. Caller immediately
                        // overwrites `*entry = None` via `ptr::write`.
                        unsafe {
                            let h_val = core::ptr::read(h);
                            let p_val = core::ptr::read(parent);
                            core::hint::assert_unchecked(h_val.strong_count() > 1);
                            drop(h_val);
                            core::hint::assert_unchecked(Rc::strong_count(&p_val) > 1);
                            drop(p_val);
                        }
                        true
                    }
                    Target::Node {
                        node: Node::Memory(h),
                        path: NodePath::Inline { .. },
                    } => {
                        if h.strong_count() <= 1 {
                            return false;
                        }
                        // SAFETY: `NodePath::Inline` is POD; `h` verified
                        // `strong_count > 1` on the sole hart with SIE=0, and
                        // caller immediately overwrites `*entry = None`.
                        unsafe {
                            let h_val = core::ptr::read(h);
                            core::hint::assert_unchecked(h_val.strong_count() > 1);
                            drop(h_val);
                        }
                        true
                    }
                    _ => false,
                }
            }
        }
        // SAFETY: sole hart, SIE=0, no active `RefCell` borrow on `OpenFiles`.
        let ok = unsafe {
            self.table
                .close_cached_hit_with::<CachedRamFastDrop>(descriptor)
        };
        ok.then_some(0)
    }

    /// Caller-saved express `close(fd)` fast path for non-`/proc` descriptors
    /// and unopened fds (`-EBADF`, avoiding full traps on `close(3..1024)` loops).
    #[inline(always)]
    pub(crate) fn try_express_close(
        &mut self,
        fd: i32,
        locks_empty: bool,
        allow_ipc_fast: bool,
        no_hooks: bool,
    ) -> Option<i64> {
        if fd < 0 {
            return Some(-9);
        }
        if !locks_empty || !no_hooks {
            return None;
        }
        let descriptor = fd as usize;
        // SAFETY: sole hart, SIE=0, no active `RefCell` borrow on `OpenFiles`.
        let Some(desc_ptr) = (unsafe { self.table.raw_description_ptr(descriptor) }) else {
            return Some(-9);
        };
        let can_fast_close = match unsafe { &(*desc_ptr).object } {
            Target::Node { node, .. } => !matches!(node, Node::Proc(_)),
            Target::Socket(_) | Target::Pipe(_) => allow_ipc_fast,
            _ => false,
        };
        if !can_fast_close {
            return None;
        }
        // SAFETY: sole hart, SIE=0, no active `RefCell` borrow on `OpenFiles`.
        unsafe { self.table.close_raw(descriptor).ok()? };
        Some(0)
    }

    /// Cold 2-page-crossing unlink path invoked only when `path_va` lies within
    /// 255 bytes of a 4 KiB page end and its NUL terminator spills onto page 2.
    #[inline(never)]
    fn try_express_unlinkat_cross_page(
        space: &UserAddressSpace<'_, '_>,
        dirfd: i32,
        path_va: usize,
        head_slice: &[u8],
        cache: &mut SliceCache,
    ) -> Option<i64> {
        let mut cross_buf = [core::mem::MaybeUninit::<u8>::uninit(); 256];
        let full = Self::copy_cross_page_user_path(
            space,
            path_va,
            head_slice,
            &mut cross_buf,
            &mut cache.path_page,
        )?;
        let pd = cache.parent_dir.as_ref()?;
        let name = pd.match_user_leaf(full, dirfd, cache.cwd_validated)?;
        // SAFETY: sole hart, SIE=0; `pd.handle` is a validated pure-RAMFS
        // directory and `name` is validated non-empty without `/` or `.`/`..`.
        let res = unsafe { pd.handle.express_unlink_file(name) };
        cache.invalidate_path();
        match res {
            Ok(()) => Some(0),
            Err(gensokyo::fs::ramfs::Error::NotFound) => Some(-2),
            _ => None,
        }
    }

    /// Zero-call leaf `unlinkat(dirfd, path, 0)` for the 99% hot `lat_fs`
    /// `benchmark_rm` path: hits cached `parent_dir`, cached `path_page`,
    /// absolute prefix, empty `cache.path`, and `express_unlink_file_hit` with
    /// zero function calls or callee-saved spills; returns `None` on any miss.
    #[cfg(not(feature = "perf-profile"))]
    #[inline(always)]
    pub(crate) fn try_express_unlinkat_leaf(
        &self,
        space: &UserAddressSpace<'_, '_>,
        path_va: usize,
        cache: &SliceCache,
    ) -> Option<i64> {
        if path_va == 0 || cache.path.is_some() {
            return None;
        }
        let pd = cache.parent_dir.as_ref()?;
        let va_page = path_va & !(PAGE_SIZE - 1);
        let page_off = path_va & (PAGE_SIZE - 1);
        if cache.path_page.1 != va_page || cache.path_page.0 != space.tlb_tag() {
            return None;
        }
        let sptr = (cache.path_page.2 + page_off) as *const u8;
        let rem = PAGE_SIZE - page_off;
        // SAFETY: `cache.path_page` matches `va_page` and live `space.tlb_tag()`;
        // `sptr..sptr + rem` is validated readable user RAM inside one 4 KiB page.
        let (tail_ptr, tail_rem) = unsafe { pd.match_user_prefix_abs(sptr, rem)? };
        unsafe { pd.handle.express_unlink_file_hit_tail(tail_ptr, tail_rem)? };
        Some(0)
    }

    /// Retry the next checked unlink when the argument moved to another
    /// user page. The directory is still frozen. Only read existing private
    /// mappings, never fault in a page or perform any filesystem operation.
    /// A mismatch leaves the cursor and translation cache unchanged.
    #[cfg(not(feature = "perf-profile"))]
    #[inline(never)]
    pub(crate) fn retry_unlink_run(
        space: &UserAddressSpace<'_, '_>,
        path: usize,
        cache: &mut SliceCache,
        ur: &mut crate::user::UnlinkRunAsmCtx,
    ) -> Option<()> {
        if path == 0 || ur.done >= ur.limit || cache.path_page.0 != space.tlb_tag() {
            return None;
        }
        let [word, mask] = ur.table[ur.done];
        let bytes = word.to_le_bytes();
        let name = &bytes[..mask.count_ones() as usize / 8];
        let prefix = &ur.prefix[..ur.prefix_len];
        let size = prefix.len() + name.len();
        let head = size.min(PAGE_SIZE - (path & (PAGE_SIZE - 1)));
        let mut page = cache.path_page;
        let first = Self::cached_user_path_slice(space, path, head, &mut page)?;
        let split = head.min(prefix.len());
        if first[..split] != prefix[..split] || first[split..] != name[..head - split] {
            return None;
        }
        if head < size {
            let rest = Self::cached_user_path_slice(
                space,
                path.checked_add(head)?,
                size - head,
                &mut page,
            )?;
            let remaining = &prefix[split..];
            if !rest.starts_with(remaining) || rest[remaining.len()..] != name[head - split..] {
                return None;
            }
        }
        // Both spans including the NUL matched. Retain the last page as
        // a hint only; trap.S checks the next pointer and full contents.
        cache.path_page = page;
        ur.va_page = page.1;
        ur.pa_page = page.2;
        ur.done += 1;
        Some(())
    }

    /// Pre-scan consecutive recyclable files in the cached pure-RAMFS parent
    /// directory and arm `UNLINK_RUN_CTX` for the pure-assembly `unlinkat` fast
    /// path. Only arms for absolute prefixes (`8..=128` B, starting with `'/'`,
    /// where POSIX `unlinkat` ignores `dirfd`).
    #[cfg(not(feature = "perf-profile"))]
    #[inline]
    pub(crate) fn try_arm_unlink_run(
        cache: &SliceCache,
        ur: &mut crate::user::UnlinkRunAsmCtx,
    ) -> bool {
        let Some(pd) = cache.parent_dir.as_ref() else {
            return false;
        };
        let plen = pd.len + 1;
        if !(8..=128).contains(&plen) || pd.bytes[0] != b'/' || cache.path_page.1 == usize::MAX {
            return false;
        }
        // SAFETY: sole hart, SIE=0; `pd.handle` is a validated pure-RAMFS directory.
        let Some((start_hint, count)) =
            (unsafe { pd.handle.scan_express_unlink_run(&mut ur.table) })
        else {
            return false;
        };
        ur.prefix[..plen].copy_from_slice(&pd.bytes[..plen]);
        ur.prefix_len = plen;
        ur.va_page = cache.path_page.1;
        ur.pa_page = cache.path_page.2;
        ur.start_hint = start_hint;
        // The next trap validates the unsigned distance from va_page.
        // Keep both aligned word loads of an unaligned leaf on this page.
        ur.max_offset = PAGE_SIZE - plen - 16;
        ur.done = 0;
        ur.limit = count;
        true
    }

    /// Synchronously commit `done` trap-verified unlinks in the cached parent
    /// directory before any other syscall, fault, signal, or slice exit runs.
    #[cfg(not(feature = "perf-profile"))]
    #[inline]
    pub(crate) fn commit_unlink_run(cache: &SliceCache, start_hint: usize, done: usize) {
        if done == 0 {
            return;
        }
        if let Some(pd) = cache.parent_dir.as_ref() {
            // SAFETY: sole hart, SIE=0; `start_hint..start_hint + done` was
            // validated by `scan_express_unlink_run` with zero intervening FS
            // mutations while `EXPRESS_ASM_CTX.enabled == 0`.
            unsafe {
                pd.handle.commit_express_unlink_run(start_hint, done);
            }
        }
    }

    /// Direct zero-copy express `unlinkat(dirfd, path, 0)` when `path` hits
    /// `cache.parent_dir` (99% of `lat_fs` `benchmark_rm` calls). Avoids
    /// 256-byte stack path copies, `split_fast_parent`, and `dyn FileSystem`
    /// vtables; returns `None` on prefix miss so the caller falls through to
    /// `dispatch_fast_path_io` to populate `cache.parent_dir`.
    #[inline(always)]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn try_express_unlinkat_fast(
        &self,
        space: &UserAddressSpace<'_, '_>,
        dirfd: i32,
        path_va: usize,
        locks_empty: bool,
        no_hooks: bool,
        no_specials: bool,
        cache: &mut SliceCache,
    ) -> Option<i64> {
        if !locks_empty || !no_hooks || !no_specials || self.cred.fsuid != 0 || path_va == 0 {
            return None;
        }
        let pd = cache.parent_dir.as_mut()?;
        let max_in_page = (PAGE_SIZE - (path_va & (PAGE_SIZE - 1))).min(256);
        let src = Self::cached_user_path_slice(space, path_va, max_in_page, &mut cache.path_page)?;
        let Some(name) = pd
            .match_user_leaf(src, dirfd, cache.cwd_validated)
            .or_else(|| pd.sibling_leaf(src, &self.cwd))
        else {
            if max_in_page < 256 {
                return Self::try_express_unlinkat_cross_page(space, dirfd, path_va, src, cache);
            }
            return None;
        };
        // SAFETY: sole hart, SIE=0; `pd.handle` is a validated pure-RAMFS
        // directory and `name` is validated non-empty without `/` or `.`/`..`.
        let res = unsafe { pd.handle.express_unlink_file(name) };
        cache.invalidate_path();
        match res {
            Ok(()) => Some(0),
            Err(gensokyo::fs::ramfs::Error::NotFound) => Some(-2),
            _ => None,
        }
    }

    /// Cold 2-page-crossing `openat(O_CREAT)` path invoked only when `path_va`
    /// straddles a 4 KiB page boundary.
    #[inline(never)]
    #[allow(clippy::too_many_arguments, clippy::type_complexity)]
    fn try_express_openat_cross_page(
        &mut self,
        pool: &'a fd::OpenFiles<Target>,
        space: &UserAddressSpace<'_, '_>,
        dirfd: i32,
        path_va: usize,
        head_slice: &[u8],
        flags: u32,
        mode_arg: u32,
        nofile: usize,
        cache: &mut SliceCache,
    ) -> Option<(
        i64,
        Option<(
            *mut fd::Description<Target>,
            *const gensokyo::fs::ramfs::RawFileNode,
            u32,
            bool,
        )>,
    )> {
        const O_CREAT: u32 = 0x40;
        const O_EXCL: u32 = 0x80;
        const O_TRUNC: u32 = 0x200;
        const O_CLOEXEC: u32 = 0x80000;
        let mut cross_buf = [core::mem::MaybeUninit::<u8>::uninit(); 256];
        let full = Self::copy_cross_page_user_path(
            space,
            path_va,
            head_slice,
            &mut cross_buf,
            &mut cache.path_page,
        )?;
        let pd = cache.parent_dir.as_mut()?;
        let name = pd.match_user_leaf(full, dirfd, cache.cwd_validated)?;
        let vacant_fd = self.table.peek_vacant_limited(pool, nofile).ok()?;
        let stored_path = pd.make_node_path(name)?;
        let mode = mode_arg & 0o7777 & !self.umask;
        let want_creat = flags & O_CREAT != 0;
        let want_excl = flags & O_EXCL != 0;
        let want_trunc = flags & O_TRUNC != 0 && flags & 3 != 0;
        // SAFETY: sole hart, SIE=0; validated pure-RAMFS directory and leaf name.
        match unsafe {
            pd.handle
                .express_open_create_file(name, want_creat, want_excl, want_trunc, mode)
        } {
            Ok((handle, created)) => {
                if created {
                    cache.invalidate_path();
                }
                let raw_node = handle.raw_file_node();
                let status_flags = flags & !(O_CREAT | O_EXCL | O_TRUNC | O_CLOEXEC);
                // SAFETY: sole hart, SIE=0, no active `RefCell` borrow on `pool.slots`.
                let (fd, desc_ptr) = unsafe {
                    self.table
                        .open_at_vacant_raw(
                            pool,
                            vacant_fd,
                            Target::Node {
                                node: Node::Memory(handle),
                                path: stored_path,
                            },
                            status_flags,
                            flags & O_CLOEXEC != 0,
                        )
                        .ok()?
                };
                let prearm = raw_node.map(|raw| (desc_ptr, raw, status_flags, created));
                Some((fd as i64, prearm))
            }
            Err(gensokyo::fs::ramfs::Error::NoSpace) => Some((-28, None)),
            Err(gensokyo::fs::ramfs::Error::Exists) => Some((-17, None)),
            Err(gensokyo::fs::ramfs::Error::NotFound) => Some((-2, None)),
            Err(_) => None,
        }
    }

    /// Create under an already validated absolute parent. A changed user
    /// page may need a translation before the first mutation.
    #[cfg(not(feature = "perf-profile"))]
    #[inline(always)]
    #[allow(clippy::too_many_arguments, clippy::type_complexity)]
    pub(crate) fn try_express_openat_leaf(
        &mut self,
        pool: &'a fd::OpenFiles<Target>,
        space: &UserAddressSpace<'_, '_>,
        path_va: usize,
        flags: u32,
        mode_arg: u32,
        nofile: usize,
        cache: &mut SliceCache,
        promote_hint: bool,
    ) -> Option<(
        usize,
        *mut fd::Description<Target>,
        *const gensokyo::fs::ramfs::RawFileNode,
        u32,
        *const *mut u8,
        usize,
        u8,
    )> {
        const O_CREAT: u32 = 0x40;
        const O_EXCL: u32 = 0x80;
        const O_TRUNC: u32 = 0x200;
        const O_NONBLOCK: u32 = 0x800;
        const O_LARGEFILE: u32 = 0x8000;
        const O_NOATIME: u32 = 0x40000;
        const O_CLOEXEC: u32 = 0x80000;
        if (flags & O_CREAT) == 0
            || flags & 3 == 3
            || (flags
                & !(3
                    | O_CREAT
                    | O_EXCL
                    | O_TRUNC
                    | O_NONBLOCK
                    | O_LARGEFILE
                    | O_NOATIME
                    | O_CLOEXEC))
                != 0
            || (flags & O_TRUNC != 0 && flags & 3 == 0)
            || path_va == 0
            || cache.path.is_some()
        {
            return None;
        }
        let pd = cache.parent_dir.as_mut()?;
        if pd.sgid {
            return None;
        }
        let rem = PAGE_SIZE - (path_va & (PAGE_SIZE - 1));
        // Resolve a changed argument page once. The user cannot run between
        // this read and descriptor publication on the sole hart. Near the
        // boundary the ordinary two-page path remains responsible for misses.
        let src = Self::cached_user_path_slice(space, path_va, rem.min(256), &mut cache.path_page)?;
        // SAFETY: src lies wholly within the validated private page.
        let (name_word, n) = if let Some((tail, len)) =
            unsafe { pd.match_user_prefix_abs(src.as_ptr(), src.len()) }
        {
            // SAFETY: the tail is inside src and len is its remaining size.
            unsafe { SliceParentDir::scan_pack_clean_leaf_le8(tail, len)? }
        } else {
            // A child change is uncommon. Only clean short names can be
            // installed here, and no inode or fd has been reserved yet.
            let name = pd.sibling_leaf(src, &self.cwd)?;
            if name.len() > 8 {
                return None;
            }
            let mut bytes = [0; 8];
            bytes[..name.len()].copy_from_slice(name);
            (u64::from_le_bytes(bytes), name.len())
        };
        if pd.shared_path.is_none() {
            pd.ensure_shared_path_cold()?;
        }
        let parent_rc = pd.shared_path.as_ref()?;
        // SAFETY: sole hart, SIE=0, no active `RefCell` borrow on `pool.slots`.
        let (fd, pool_idx) = unsafe { self.table.peek_vacant_hit(pool, nofile)? };
        let mode = mode_arg & 0o7777 & !self.umask;
        let promote_zero = promote_hint && (flags & 3) != 0;
        // SAFETY: sole hart, SIE=0; validated pure-RAMFS directory and packed leaf name.
        let (handle, promoted_ptrs, zero_cap, zero_mask) = unsafe {
            pd.handle
                .express_open_create_file_hit_packed(name_word, n, mode, promote_zero)?
        };
        // SAFETY: `express_open_create_file_hit_packed` always returns a `Kind::File` handle.
        let raw_node = unsafe { handle.raw_file_node().unwrap_unchecked() };
        let status_flags = flags & !(O_CREAT | O_EXCL | O_TRUNC | O_CLOEXEC);
        // SAFETY: sole hart, SIE=0, `(fd, pool_idx)` just validated vacant above.
        let desc_ptr = unsafe {
            self.table.install_vacant_hit(
                pool,
                fd,
                pool_idx,
                Target::Node {
                    node: Node::Memory(handle),
                    path: NodePath::Joined {
                        parent: Rc::clone(parent_rc),
                        words: [name_word, (n as u64) << 56],
                    },
                },
                status_flags,
                flags & O_CLOEXEC != 0,
            )
        };
        Some((
            fd,
            desc_ptr,
            raw_node,
            status_flags,
            promoted_ptrs,
            zero_cap,
            zero_mask,
        ))
    }

    /// Direct zero-copy express `openat(dirfd, path, flags, mode)` when `path`
    /// hits `cache.parent_dir` (99% of `lat_fs` `benchmark_mk` calls). Bypasses
    /// 256-byte stack copies, `split_fast_parent`, `dyn FileSystem` vtables,
    /// `RefCell` borrows on `OpenFiles`, and duplicate FD table scans.
    ///
    /// On success, returns `Some((fd, Some((desc_ptr, raw_node, status_flags, created))))`
    /// so the caller can pre-arm `EXPRESS_ASM_CTX` directly without a follow-up
    /// `populate_express_fd_cache` lookup on the immediately following `write`.
    #[inline(always)]
    #[allow(clippy::too_many_arguments, clippy::type_complexity)]
    pub(crate) fn try_express_openat_fast(
        &mut self,
        pool: &'a fd::OpenFiles<Target>,
        space: &UserAddressSpace<'_, '_>,
        dirfd: i32,
        path_va: usize,
        flags: u32,
        mode_arg: u32,
        nofile: usize,
        cache: &mut SliceCache,
    ) -> Option<(
        i64,
        Option<(
            *mut fd::Description<Target>,
            *const gensokyo::fs::ramfs::RawFileNode,
            u32,
            bool,
        )>,
    )> {
        const O_CREAT: u32 = 0x40;
        const O_EXCL: u32 = 0x80;
        const O_TRUNC: u32 = 0x200;
        const O_NONBLOCK: u32 = 0x800;
        const O_LARGEFILE: u32 = 0x8000;
        const O_NOATIME: u32 = 0x40000;
        const O_CLOEXEC: u32 = 0x80000;
        if flags & 3 == 3
            || (flags
                & !(3
                    | O_CREAT
                    | O_EXCL
                    | O_TRUNC
                    | O_NONBLOCK
                    | O_LARGEFILE
                    | O_NOATIME
                    | O_CLOEXEC))
                != 0
            || (flags & O_TRUNC != 0 && flags & 3 == 0)
            || self.cred.fsuid != 0
            || self.cred.fsgid != 0
            || path_va == 0
        {
            return None;
        }
        let pd = cache.parent_dir.as_mut()?;
        if pd.sgid {
            return None;
        }
        let max_in_page = (PAGE_SIZE - (path_va & (PAGE_SIZE - 1))).min(256);
        let src = Self::cached_user_path_slice(space, path_va, max_in_page, &mut cache.path_page)?;
        let Some(name) = pd
            .match_user_leaf(src, dirfd, cache.cwd_validated)
            .or_else(|| pd.sibling_leaf(src, &self.cwd))
        else {
            if max_in_page < 256 {
                return self.try_express_openat_cross_page(
                    pool, space, dirfd, path_va, src, flags, mode_arg, nofile, cache,
                );
            }
            return None;
        };
        let vacant_fd = self.table.peek_vacant_limited(pool, nofile).ok()?;
        let stored_path = pd.make_node_path(name)?;
        let mode = mode_arg & 0o7777 & !self.umask;
        let want_creat = flags & O_CREAT != 0;
        let want_excl = flags & O_EXCL != 0;
        let want_trunc = flags & O_TRUNC != 0 && flags & 3 != 0;
        // SAFETY: sole hart, SIE=0; `pd.handle` is a validated pure-RAMFS
        // directory and `name` is validated non-empty without `/` or `.`/`..`.
        match unsafe {
            pd.handle
                .express_open_create_file(name, want_creat, want_excl, want_trunc, mode)
        } {
            Ok((handle, created)) => {
                if created {
                    cache.invalidate_path();
                }
                let raw_node = handle.raw_file_node();
                let status_flags = flags & !(O_CREAT | O_EXCL | O_TRUNC | O_CLOEXEC);
                // SAFETY: sole hart, SIE=0, no active `RefCell` borrow on `pool.slots`.
                let (fd, desc_ptr) = unsafe {
                    self.table
                        .open_at_vacant_raw(
                            pool,
                            vacant_fd,
                            Target::Node {
                                node: Node::Memory(handle),
                                path: stored_path,
                            },
                            status_flags,
                            flags & O_CLOEXEC != 0,
                        )
                        .ok()?
                };
                let prearm = raw_node.map(|raw| (desc_ptr, raw, status_flags, created));
                Some((fd as i64, prearm))
            }
            Err(gensokyo::fs::ramfs::Error::NoSpace) => Some((-28, None)),
            Err(gensokyo::fs::ramfs::Error::Exists) => Some((-17, None)),
            Err(gensokyo::fs::ramfs::Error::NotFound) => Some((-2, None)),
            Err(_) => None,
        }
    }

    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn dispatch_fast_path_io(
        &mut self,
        pool: &'a fd::OpenFiles<Target>,
        fs: &mut Option<&mut dyn FileSystem>,
        space: &mut UserAddressSpace<'_, '_>,
        request: crate::syscall::FileRequest,
        nofile: usize,
        locks_empty: bool,
        no_hooks: bool,
        no_specials: bool,
        cache: &mut SliceCache,
    ) -> Option<i64> {
        let a = request.args;
        match request.number {
            34 => {
                // Fast in-trap RAMFS mkdirat(dirfd, path, mode) (`lat_fs` subdir setup).
                if !no_hooks || !no_specials || self.cred.fsuid != 0 || self.cred.fsgid != 0 {
                    return None;
                }
                let mut path_buf = [core::mem::MaybeUninit::<u8>::uninit(); 256];
                let path = self.fast_at_path(
                    fs,
                    space,
                    a[0] as u32 as i32,
                    a[1],
                    &mut path_buf,
                    &mut cache.cwd_validated,
                    &mut cache.path_page,
                )?;
                let filesystem = fs.as_deref_mut()?;
                let (base, name) = split_fast_parent(path)?;
                let (dir_handle, has_sgid, _) = SliceParentDir::resolve(
                    &mut cache.parent_dir,
                    filesystem,
                    base,
                    &self.cwd,
                    false,
                )?;
                if has_sgid {
                    return None;
                }
                let mode = (a[2] as u32) & 0o7777 & !self.umask;
                let res = filesystem.ram_dir_mkdir(dir_handle, name, mode);
                cache.invalidate_path();
                match res {
                    Some(Ok(())) => Some(0),
                    Some(Err(FsError::AlreadyExists)) => Some(-17),
                    Some(Err(FsError::NoSpace)) => Some(-28),
                    _ => None,
                }
            }
            35 => {
                // Fast in-trap RAMFS unlinkat(dirfd, path, 0 | AT_REMOVEDIR) (`lat_fs`).
                const AT_REMOVEDIR: u32 = 0x200;
                let flags = a[2] as u32;
                if (flags & !AT_REMOVEDIR) != 0
                    || !no_hooks
                    || !locks_empty
                    || !no_specials
                    || self.cred.fsuid != 0
                {
                    return None;
                }
                let mut path_buf = [core::mem::MaybeUninit::<u8>::uninit(); 256];
                let path = self.fast_at_path(
                    fs,
                    space,
                    a[0] as u32 as i32,
                    a[1],
                    &mut path_buf,
                    &mut cache.cwd_validated,
                    &mut cache.path_page,
                )?;
                let filesystem = fs.as_deref_mut()?;
                if flags == AT_REMOVEDIR {
                    if path == self.cwd.as_slice() {
                        return None;
                    }
                    let (base, name) = split_fast_parent(path)?;
                    let (dir_handle, _, _) = SliceParentDir::resolve(
                        &mut cache.parent_dir,
                        filesystem,
                        base,
                        &self.cwd,
                        false,
                    )?;
                    let res = filesystem.ram_dir_rmdir(dir_handle, name);
                    cache.invalidate_path();
                    cache.parent_dir = None;
                    return match res {
                        Some(Ok(())) => Some(0),
                        Some(Err(FsError::NotFound)) => Some(-2),
                        Some(Err(FsError::DirectoryNotEmpty)) => Some(-39),
                        _ => None,
                    };
                }
                if let Some((base, name)) = split_fast_parent(path) {
                    if let Some((dir_handle, _, _)) = SliceParentDir::resolve(
                        &mut cache.parent_dir,
                        filesystem,
                        base,
                        &self.cwd,
                        false,
                    ) {
                        // SAFETY: sole hart, SIE=0; `dir_handle` is a validated
                        // pure-RAMFS directory from `resolve_pure_ram_dir`.
                        let res = unsafe { dir_handle.express_unlink_file(name) };
                        cache.invalidate_path();
                        return match res {
                            Ok(()) => Some(0),
                            Err(gensokyo::fs::ramfs::Error::NotFound) => Some(-2),
                            _ => None,
                        };
                    }
                }
                if filesystem.is_path_readonly(path) {
                    return None;
                }
                let victim = filesystem.lookup_nofollow(path).ok()?;
                if !matches!(victim, Node::Memory(_)) || !victim.is_regular() {
                    return None;
                }
                cache.invalidate_path();
                filesystem.remove(path, Kind::File).ok()?;
                Some(0)
            }
            56 => {
                // Fast regular-file openat: existing open (e.g. lmbench open/close)
                // plus RAMFS O_CREAT/O_TRUNC/O_EXCL creation (e.g. lmbench lat_fs).
                const O_CREAT: u32 = 0x40;
                const O_EXCL: u32 = 0x80;
                const O_TRUNC: u32 = 0x200;
                const O_NONBLOCK: u32 = 0x800;
                const O_LARGEFILE: u32 = 0x8000;
                const O_NOATIME: u32 = 0x40000;
                const O_CLOEXEC: u32 = 0x80000;
                let flags = a[2] as u32;
                if flags & 3 == 3 || !no_hooks || !no_specials {
                    return None;
                }
                if flags & !(3 | O_NONBLOCK | O_LARGEFILE | O_NOATIME | O_CLOEXEC) == 0
                    && self.cred.fsuid == 0
                {
                    let path_va = a[1];
                    if path_va == 0 {
                        return None;
                    }
                    let max_in_page = (PAGE_SIZE - (path_va & (PAGE_SIZE - 1))).min(256);
                    let first_slice = Self::cached_user_path_slice(
                        space,
                        path_va,
                        max_in_page,
                        &mut cache.path_page,
                    )?;
                    let path = Self::fast_abs_slice_from(first_slice)?;
                    let filesystem = fs.as_deref_mut()?;
                    let ResolvedSlice {
                        node,
                        writable,
                        nosymfollow,
                        shared_path,
                    } = SliceLookup::resolve(&mut cache.path, filesystem, path, true)?;
                    if !node.is_regular()
                        || matches!(node, Node::Proc(_))
                        || node.memory_device().is_some()
                    {
                        return None;
                    }
                    if flags & 3 != 0 && (!writable || filesystem.is_path_readonly(path)) {
                        return None;
                    }
                    if nosymfollow {
                        return None;
                    }
                    let stored_path = match shared_path {
                        Some(rc) => NodePath::Shared(rc),
                        None => {
                            let mut v = Vec::new();
                            v.try_reserve_exact(path.len()).ok()?;
                            v.extend_from_slice(path);
                            NodePath::Owned(v)
                        }
                    };
                    let fd = self
                        .table
                        .open_limited(
                            pool,
                            Target::Node {
                                node,
                                path: stored_path,
                            },
                            flags & !O_CLOEXEC,
                            flags & O_CLOEXEC != 0,
                            nofile,
                        )
                        .ok()?;
                    return Some(fd as i64);
                }
                if flags
                    & !(3
                        | O_CREAT
                        | O_EXCL
                        | O_TRUNC
                        | O_NONBLOCK
                        | O_LARGEFILE
                        | O_NOATIME
                        | O_CLOEXEC)
                    != 0
                    || (flags & O_TRUNC != 0 && flags & 3 == 0)
                    || !locks_empty
                    || self.cred.fsuid != 0
                    || self.cred.fsgid != 0
                {
                    return None;
                }
                let mut path_buf = [core::mem::MaybeUninit::<u8>::uninit(); 256];
                let path = self.fast_at_path(
                    fs,
                    space,
                    a[0] as u32 as i32,
                    a[1],
                    &mut path_buf,
                    &mut cache.cwd_validated,
                    &mut cache.path_page,
                )?;
                let filesystem = fs.as_deref_mut()?;
                // Single-pass O(1) pure-RAMFS directory open/create fast path
                // (avoids 5 path walks, lower ext4 misses, and path heap alloc).
                if let Some((base, name)) = split_fast_parent(path) {
                    if let Some((dir_handle, has_sgid, shared_dir_path)) = SliceParentDir::resolve(
                        &mut cache.parent_dir,
                        filesystem,
                        base,
                        &self.cwd,
                        path.len() > 30 && name.len() <= 15,
                    ) {
                        if !has_sgid {
                            let vacant_fd = self.table.peek_vacant_limited(pool, nofile).ok()?;
                            let stored_path =
                                NodePath::from_parent_and_name(shared_dir_path, name, path)?;
                            let mode = (a[3] as u32) & 0o7777 & !self.umask;
                            let want_creat = flags & O_CREAT != 0;
                            let want_excl = flags & O_EXCL != 0;
                            let want_trunc = flags & O_TRUNC != 0 && flags & 3 != 0;
                            // SAFETY: sole hart, SIE=0; `dir_handle` is a validated
                            // pure-RAMFS directory from `resolve_pure_ram_dir`.
                            match unsafe {
                                dir_handle.express_open_create_file(
                                    name, want_creat, want_excl, want_trunc, mode,
                                )
                            } {
                                Ok((handle, created)) => {
                                    if created {
                                        cache.invalidate_path();
                                    }
                                    let fd = self
                                        .table
                                        .open_at_vacant(
                                            pool,
                                            vacant_fd,
                                            Target::Node {
                                                node: Node::Memory(handle),
                                                path: stored_path,
                                            },
                                            flags & !(O_CREAT | O_EXCL | O_TRUNC | O_CLOEXEC),
                                            flags & O_CLOEXEC != 0,
                                        )
                                        .ok()?;
                                    return Some(fd as i64);
                                }
                                Err(gensokyo::fs::ramfs::Error::NoSpace) => return Some(-28),
                                Err(gensokyo::fs::ramfs::Error::Exists) => return Some(-17),
                                Err(gensokyo::fs::ramfs::Error::NotFound) => return Some(-2),
                                Err(_) => return None,
                            }
                        }
                    }
                }
                if filesystem.is_path_nosymfollow(path)
                    || ((flags & 3 != 0 || flags & O_CREAT != 0)
                        && filesystem.is_path_readonly(path))
                {
                    return None;
                }
                // Pre-check descriptor/open-file capacity and allocate path storage
                // before mutating the filesystem so EMFILE/ENFILE/ENOMEM never leaves
                // behind a newly created inode or truncated file.
                self.table
                    .check_open_capacity_n_limited(pool, 1, nofile)
                    .ok()?;
                let stored_path = NodePath::from_slice(path)?;
                let (node, created) = match filesystem.lookup(path) {
                    Ok(existing) => {
                        if flags & (O_CREAT | O_EXCL) == (O_CREAT | O_EXCL) {
                            return None;
                        }
                        if !matches!(existing, Node::Memory(_))
                            || !existing.is_regular()
                            || (flags & 3 != 0 && !filesystem.writable(&existing))
                        {
                            return None;
                        }
                        (existing, false)
                    }
                    Err(FsError::NotFound) if flags & O_CREAT != 0 => {
                        let mode = (a[3] as u32) & 0o7777 & !self.umask;
                        cache.invalidate_path();
                        let node = filesystem.create(path, Kind::File, mode).ok()?;
                        self.stamp_owner(filesystem, path, &node, false);
                        (node, true)
                    }
                    Err(_) => return None,
                };
                if !created && flags & O_TRUNC != 0 && flags & 3 != 0 {
                    filesystem.truncate(&node, 0).ok()?;
                }
                let fd = self
                    .table
                    .open_limited(
                        pool,
                        Target::Node {
                            node,
                            path: stored_path,
                        },
                        flags & !(O_CREAT | O_EXCL | O_TRUNC | O_CLOEXEC),
                        flags & O_CLOEXEC != 0,
                        nofile,
                    )
                    .ok()?;
                Some(fd as i64)
            }
            79 => {
                let flags = a[3] as u32;
                if flags & !(AT_SYMLINK_NOFOLLOW | AT_NO_AUTOMOUNT | AT_EMPTY_PATH) != 0 {
                    return None;
                }
                if flags & AT_EMPTY_PATH != 0 {
                    let first_byte = match space.try_with_private_read_slice(a[1], 1, |b| b[0]) {
                        Ok(Some(b)) => b,
                        _ => return None,
                    };
                    if first_byte == 0 {
                        let fd = a[0] as u32 as i32;
                        if fd < 0 {
                            return None;
                        }
                        let description = self.table.description(fd as usize).ok()?;
                        if let Target::Node { node, .. } = &description.object {
                            if matches!(node, Node::Proc(_)) {
                                return None;
                            }
                        }
                        let (device, data) = self.stat_target(fs, &description.object).ok()?;
                        return Self::write_stat(space, a[2], device, &data).ok();
                    }
                }
                let mut path_buf = [core::mem::MaybeUninit::<u8>::uninit(); 256];
                let path = self.fast_abs_path(space, a[1], &mut path_buf, &mut cache.path_page)?;
                let filesystem = fs.as_deref_mut()?;
                let ResolvedSlice { node, .. } = SliceLookup::resolve(
                    &mut cache.path,
                    filesystem,
                    path,
                    flags & AT_SYMLINK_NOFOLLOW == 0,
                )?;
                if matches!(node, Node::Proc(_)) {
                    return None;
                }
                let (device, data) = filesystem.metadata(&node).ok()?;
                Self::write_stat(space, a[2], device, &data).ok()
            }
            291 => {
                let flags = a[2] as u32;
                let mask = a[3] as u32;
                if flags
                    & !(AT_SYMLINK_NOFOLLOW | AT_NO_AUTOMOUNT | AT_EMPTY_PATH | AT_STATX_SYNC_TYPE)
                    != 0
                    || (flags & AT_STATX_SYNC_TYPE) == AT_STATX_SYNC_TYPE
                    || mask & STATX_RESERVED != 0
                {
                    return None;
                }
                let first_byte = match space.try_with_private_read_slice(a[1], 1, |b| b[0]) {
                    Ok(Some(b)) => b,
                    _ => return None,
                };
                if first_byte == 0 {
                    if flags & AT_EMPTY_PATH == 0 {
                        return None;
                    }
                    let fd = a[0] as u32 as i32;
                    if fd < 0 {
                        return None;
                    }
                    let description = self.table.description(fd as usize).ok()?;
                    if let Target::Node { node, .. } = &description.object {
                        if matches!(node, Node::Proc(_)) {
                            return None;
                        }
                    }
                    let (device, data) = self.stat_target(fs, &description.object).ok()?;
                    return Self::write_statx(space, a[4], device, &data).ok();
                }
                let mut path_buf = [core::mem::MaybeUninit::<u8>::uninit(); 256];
                let path = self.fast_abs_path(space, a[1], &mut path_buf, &mut cache.path_page)?;
                let filesystem = fs.as_deref_mut()?;
                let ResolvedSlice { node, .. } = SliceLookup::resolve(
                    &mut cache.path,
                    filesystem,
                    path,
                    flags & AT_SYMLINK_NOFOLLOW == 0,
                )?;
                if matches!(node, Node::Proc(_)) {
                    return None;
                }
                let (device, data) = filesystem.metadata(&node).ok()?;
                Self::write_statx(space, a[4], device, &data).ok()
            }
            _ => None,
        }
    }

    #[inline(always)]
    fn select_read_ptr(
        space: &UserAddressSpace<'_, '_>,
        addr: usize,
        len: usize,
        select_page: &mut (u64, usize, usize),
    ) -> Option<*const u8> {
        let off = addr & (PAGE_SIZE - 1);
        if off + len > PAGE_SIZE {
            return None;
        }
        let va_page = addr & !(PAGE_SIZE - 1);
        let tag = space.tlb_tag();
        if select_page.0 == tag && select_page.1 == va_page {
            return Some(((select_page.2 & !(PAGE_SIZE - 1)) + off) as *const u8);
        }
        let pa_rw = space.resolve_private_read_page(addr, len)?;
        *select_page = (tag, va_page, pa_rw);
        Some(((pa_rw & !(PAGE_SIZE - 1)) + off) as *const u8)
    }

    #[inline(always)]
    fn select_write_ptr(
        space: &mut UserAddressSpace<'_, '_>,
        addr: usize,
        len: usize,
        select_page: &mut (u64, usize, usize),
    ) -> Option<*mut u8> {
        let off = addr & (PAGE_SIZE - 1);
        if off + len > PAGE_SIZE {
            return None;
        }
        let va_page = addr & !(PAGE_SIZE - 1);
        let tag = space.tlb_tag();
        if select_page.0 == tag && select_page.1 == va_page && (select_page.2 & 1) != 0 {
            return Some(((select_page.2 & !(PAGE_SIZE - 1)) + off) as *mut u8);
        }
        let pa_rw = space.resolve_private_write_page(addr, len)?;
        *select_page = (space.tlb_tag(), va_page, pa_rw);
        Some(((pa_rw & !(PAGE_SIZE - 1)) + off) as *mut u8)
    }

    #[inline(never)]
    pub(crate) fn dispatch_fast_pselect6(
        &self,
        space: &mut UserAddressSpace<'_, '_>,
        a: [usize; 6],
        cache: &mut SliceCache,
    ) -> Option<i64> {
        self.dispatch_fast_pselect6_express(space, a, cache)
            .map(|(v, _)| v)
    }

    #[inline(never)]
    pub(crate) fn dispatch_fast_pselect6_express(
        &self,
        space: &mut UserAddressSpace<'_, '_>,
        a: [usize; 6],
        cache: &mut SliceCache,
    ) -> Option<(i64, Option<SelectPrimeInfo>)> {
        // Zero-allocation in-trap fast path for immediately-ready or
        // zero-timeout pselect6 (e.g. iperf3, lmbench Select on 100 fd's).
        const IN: u16 = 0x0001;
        const PRI: u16 = 0x0002;
        const OUT: u16 = 0x0004;
        const ERR: u16 = 0x0008;
        const HUP: u16 = 0x0010;
        const NVAL: u16 = 0x0020;
        const RDNORM: u16 = 0x0040;
        const WRNORM: u16 = 0x0100;
        const EVENTS: [u16; 3] = [IN | RDNORM | HUP | ERR, OUT | WRNORM | ERR, PRI];

        let count = a[0] as u32 as i32;
        if count < 0 {
            return None;
        }
        let usable = (count as usize).min(gensokyo::fd::MAX_FDS);
        let tag_before = space.tlb_tag();
        // Require no sigmask swap: either NULL or { sigset_ptr: NULL, size }.
        let sig_pa = if a[5] != 0 {
            let p = Self::select_read_ptr(space, a[5], 8, &mut cache.select_ts_page)?;
            // SAFETY: `p` is validated readable private user RAM of length 8.
            let mask_ptr = unsafe { core::ptr::read_unaligned(p as *const u64) };
            if mask_ptr != 0 {
                return None;
            }
            p as usize
        } else {
            0
        };
        let (zero_timeout, ts_pa) = if a[4] != 0 {
            let p = Self::select_read_ptr(space, a[4], 16, &mut cache.select_ts_page)?;
            // SAFETY: `p` is validated readable private user RAM of length 16.
            let (sec, nsec) = unsafe {
                (
                    core::ptr::read_unaligned(p as *const i64),
                    core::ptr::read_unaligned(p.add(8) as *const i64),
                )
            };
            if sec < 0 || !(0..1_000_000_000).contains(&nsec) {
                return None;
            }
            (sec == 0 && nsec == 0, p as usize)
        } else {
            (false, 0)
        };
        // Register-only fast path when nfds <= 64 (covers 100% of iperf3 calls),
        // and zero-array single-set regular fast lane when 64 < nfds <= 256 with
        // readfds-only OR writefds-only (`lmbench Select on 100 fd's` uses writefds):
        // zero stack array zeroing and zero write-back stores when all bits hit `cache.regular`.
        if usable > 64 {
            if usable <= 256 && ((a[1] != 0) ^ (a[2] != 0)) && a[3] == 0 {
                let set_is_write = a[2] != 0;
                let set_va = if set_is_write { a[2] } else { a[1] };
                let words = usable.div_ceil(64);
                let width = words * 8;
                let tail_bits = usable % 64;
                let tail_mask = if tail_bits == 0 {
                    u64::MAX
                } else {
                    (1u64 << tail_bits) - 1
                };
                let p = Self::select_write_ptr(space, set_va, width, &mut cache.select_page)?;
                let mut ready_count = 0usize;
                let mut all_regular = true;
                let mut last_raw = 0u64;
                let mut last_masked = 0u64;
                let mut w0 = 0u64;
                let mut w1_raw = 0u64;
                for wi in 0..words {
                    // SAFETY: `p` is validated writable (and readable) private user RAM of `width` bytes.
                    let raw = unsafe { core::ptr::read_unaligned(p.add(wi * 8) as *const u64) };
                    let req = if wi + 1 == words {
                        last_raw = raw;
                        last_masked = raw & tail_mask;
                        last_masked
                    } else {
                        raw
                    };
                    if wi == 0 {
                        w0 = req;
                    } else if wi == 1 {
                        w1_raw = raw;
                    }
                    if (req & !cache.regular[wi]) != 0 {
                        all_regular = false;
                        break;
                    }
                    ready_count += req.count_ones() as usize;
                }
                if all_regular {
                    if ready_count == 0 && !zero_timeout {
                        return None;
                    }
                    if last_raw != last_masked {
                        // Clear out-of-range tail bits above `usable` when non-zero.
                        // SAFETY: `p` is validated writable private user RAM of `width` bytes.
                        unsafe {
                            core::ptr::write_unaligned(
                                p.add((words - 1) * 8) as *mut u64,
                                last_masked,
                            );
                        }
                    }
                    let prime = (usable <= 128
                        && ready_count > 0
                        && space.tlb_tag() == tag_before
                        && (set_va & 7) == 0
                        && (a[4] == 0 || (a[4] & 7) == 0)
                        && (a[5] == 0 || (a[5] & 7) == 0))
                        .then_some(SelectPrimeInfo {
                            nfds: i64::from(count),
                            set_va,
                            set_pa: p as usize,
                            ts_va: a[4],
                            ts_pa,
                            sig_va: a[5],
                            sig_pa,
                            w0,
                            w1: w1_raw,
                            w0_out: w0,
                            w1_out: last_masked,
                            ready_count,
                            set_is_write,
                            two_words: true,
                        });
                    return Some((ready_count as i64, prime));
                }
            }
            return self
                .dispatch_fast_pselect6_wide(space, a, cache, usable, zero_timeout)
                .map(|v| (v, None));
        }
        let mask = if usable == 0 {
            0u64
        } else if usable == 64 {
            u64::MAX
        } else {
            (1u64 << usable) - 1
        };
        let mut req_r = 0u64;
        let mut req_w = 0u64;
        let mut req_e = 0u64;
        let mut raw_single = 0u64;
        let mut out_r: *mut u8 = core::ptr::null_mut();
        let mut out_w: *mut u8 = core::ptr::null_mut();
        let mut out_e: *mut u8 = core::ptr::null_mut();
        if usable != 0 {
            if a[1] != 0 {
                let p = Self::select_write_ptr(space, a[1], 8, &mut cache.select_page)?;
                out_r = p;
                // SAFETY: `p` is validated writable (and readable) private user RAM of length 8.
                let raw = unsafe { core::ptr::read_unaligned(p as *const u64) };
                raw_single = raw;
                req_r = raw & mask;
            }
            if a[2] != 0 {
                let p = Self::select_write_ptr(space, a[2], 8, &mut cache.select_page)?;
                out_w = p;
                // SAFETY: `p` is validated writable (and readable) private user RAM of length 8.
                let raw = unsafe { core::ptr::read_unaligned(p as *const u64) };
                if a[1] == 0 {
                    raw_single = raw;
                }
                req_w = raw & mask;
            }
            if a[3] != 0 {
                let p = Self::select_write_ptr(space, a[3], 8, &mut cache.select_page)?;
                out_e = p;
                // SAFETY: `p` is validated writable (and readable) private user RAM of length 8.
                req_e = unsafe { core::ptr::read_unaligned(p as *const u64) } & mask;
            }
        }
        let mut rdy_r = 0u64;
        let mut rdy_w = 0u64;
        let mut rdy_e = 0u64;
        let mut ready_count = 0usize;
        let mut all_regular = usable != 0;
        let mut wanted = req_r | req_w | req_e;
        while wanted != 0 {
            let bit_index = wanted.trailing_zeros();
            let bit = 1u64 << bit_index;
            wanted &= !bit;
            // SAFETY: sole hart, SIE=0, no active `RefCell` borrow on `OpenFiles`.
            let desc_ptr = unsafe { self.table.raw_description_ptr(bit_index as usize)? };
            let events = match unsafe { &(*desc_ptr).object } {
                Target::Socket(socket) => {
                    all_regular = false;
                    socket.borrow().events()
                }
                Target::Pipe(pipe) => {
                    all_regular = false;
                    let ready = pipe.readiness();
                    let mut ev = 0u16;
                    if ready.readable {
                        ev |= IN | RDNORM;
                    }
                    if ready.writable {
                        ev |= OUT | WRNORM;
                    }
                    if ready.hangup {
                        ev |= HUP;
                    }
                    if ready.error {
                        ev |= ERR;
                    }
                    ev
                }
                Target::Node { node, .. }
                    if node.is_regular() && node.memory_device().is_none() =>
                {
                    IN | OUT | RDNORM | WRNORM
                }
                _ => {
                    all_regular = false;
                    match self.poll_events(bit_index as i32) {
                        Ok(ev) if ev & NVAL == 0 => ev,
                        _ => return None,
                    }
                }
            };
            if events & NVAL != 0 {
                return None;
            }
            if req_r & bit != 0 && events & EVENTS[0] != 0 {
                rdy_r |= bit;
                ready_count += 1;
            }
            if req_w & bit != 0 && events & EVENTS[1] != 0 {
                rdy_w |= bit;
                ready_count += 1;
            }
            if req_e & bit != 0 && events & EVENTS[2] != 0 {
                rdy_e |= bit;
                ready_count += 1;
            }
        }
        if ready_count == 0 && !zero_timeout {
            return None;
        }
        if usable != 0 {
            // SAFETY: `out_r`/`out_w`/`out_e` were validated writable private user
            // pointers of length 8 above before any fd readiness query.
            unsafe {
                if !out_r.is_null() {
                    core::ptr::write_unaligned(out_r as *mut u64, rdy_r);
                }
                if !out_w.is_null() {
                    core::ptr::write_unaligned(out_w as *mut u64, rdy_w);
                }
                if !out_e.is_null() {
                    core::ptr::write_unaligned(out_e as *mut u64, rdy_e);
                }
            }
        }
        let prime = if all_regular
            && ready_count > 0
            && ((a[1] != 0) ^ (a[2] != 0))
            && a[3] == 0
            && space.tlb_tag() == tag_before
            && (a[4] == 0 || (a[4] & 7) == 0)
            && (a[5] == 0 || (a[5] & 7) == 0)
        {
            let set_is_write = a[2] != 0;
            let (set_va, set_pa, w0) = if set_is_write {
                (a[2], out_w as usize, req_w)
            } else {
                (a[1], out_r as usize, req_r)
            };
            ((set_va & 7) == 0).then_some(SelectPrimeInfo {
                nfds: i64::from(count),
                set_va,
                set_pa,
                ts_va: a[4],
                ts_pa,
                sig_va: a[5],
                sig_pa,
                w0: raw_single,
                w1: 0,
                w0_out: w0,
                w1_out: 0,
                ready_count,
                set_is_write,
                two_words: false,
            })
        } else {
            None
        };
        Some((ready_count as i64, prime))
    }

    #[inline(never)]
    fn dispatch_fast_pselect6_wide(
        &self,
        space: &mut UserAddressSpace<'_, '_>,
        a: [usize; 6],
        cache: &mut SliceCache,
        usable: usize,
        zero_timeout: bool,
    ) -> Option<i64> {
        const FD_WORDS: usize = gensokyo::fd::MAX_FDS / 64;
        const IN: u16 = 0x0001;
        const PRI: u16 = 0x0002;
        const OUT: u16 = 0x0004;
        const ERR: u16 = 0x0008;
        const HUP: u16 = 0x0010;
        const NVAL: u16 = 0x0020;
        const RDNORM: u16 = 0x0040;
        const WRNORM: u16 = 0x0100;
        const EVENTS: [u16; 3] = [IN | RDNORM | HUP | ERR, OUT | WRNORM | ERR, PRI];
        let words = usable.div_ceil(64);
        let width = words * 8;
        let tail_bits = usable % 64;
        let tail_mask = if tail_bits == 0 {
            u64::MAX
        } else {
            (1u64 << tail_bits) - 1
        };
        let mut out_ptrs = [core::ptr::null_mut::<u8>(); 3];
        let mut requested = [[0u64; FD_WORDS]; 3];
        let addrs = [a[1], a[2], a[3]];
        for (set_idx, addr) in addrs.into_iter().enumerate() {
            if addr != 0 {
                let p = Self::select_write_ptr(space, addr, width, &mut cache.select_page)?;
                out_ptrs[set_idx] = p;
                for wi in 0..words {
                    // SAFETY: `p` is validated writable (and readable) private user RAM of `width` bytes.
                    let mut v = unsafe { core::ptr::read_unaligned(p.add(wi * 8) as *const u64) };
                    if wi + 1 == words {
                        v &= tail_mask;
                    }
                    requested[set_idx][wi] = v;
                }
            }
        }
        let mut ready = [[0u64; FD_WORDS]; 3];
        let mut ready_count = 0usize;
        for word in 0..words {
            let mut wanted = requested[0][word] | requested[1][word] | requested[2][word];
            // Ordinary files are always readable and writable, never PRI.
            // Count each requested set separately even for the same fd.
            let known = cache.regular[word];
            ready[0][word] = requested[0][word] & known;
            ready[1][word] = requested[1][word] & known;
            ready_count += (ready[0][word].count_ones() + ready[1][word].count_ones()) as usize;
            wanted &= !known;
            while wanted != 0 {
                let bit_index = wanted.trailing_zeros();
                let bit = 1u64 << bit_index;
                wanted &= !bit;
                let fd_num = (word * 64 + bit_index as usize) as i32;
                let before = cache.regular[word];
                let events = match self.classify_events(fd_num, Some(&mut cache.regular[word])) {
                    Ok(ev) if ev & NVAL == 0 => ev,
                    _ => return None,
                };
                if cache.regular[word] != before {
                    cache.regular_dirty = true;
                }
                for set_idx in 0..3 {
                    if requested[set_idx][word] & bit != 0 && events & EVENTS[set_idx] != 0 {
                        ready[set_idx][word] |= bit;
                        ready_count += 1;
                    }
                }
            }
        }
        if ready_count == 0 && !zero_timeout {
            return None;
        }
        for (set_idx, p) in out_ptrs.into_iter().enumerate() {
            if !p.is_null() {
                for wi in 0..words {
                    // SAFETY: `p` was validated writable private user RAM of `width` bytes above.
                    unsafe {
                        core::ptr::write_unaligned(p.add(wi * 8) as *mut u64, ready[set_idx][wi]);
                    }
                }
            }
        }
        Some(ready_count as i64)
    }

    #[inline(never)]
    fn dispatch_fast_ppoll(
        &self,
        space: &mut UserAddressSpace<'_, '_>,
        a: [usize; 6],
        nofile: usize,
    ) -> Option<i64> {
        // Zero-allocation in-trap fast path for small immediately-ready
        // or zero-timeout ppoll.
        const ALWAYS: u16 = 0x0008 | 0x0010 | 0x0020; // ERR | HUP | NVAL
        let nfds = a[1] as u32 as usize;
        if a[3] != 0 || nfds > 16 || nfds > nofile {
            return None;
        }
        let zero_timeout = if a[2] != 0 {
            match space.try_with_private_read_slice(a[2], 16, |src| {
                let sec = i64::from_le_bytes(src[..8].try_into().unwrap());
                let nsec = i64::from_le_bytes(src[8..16].try_into().unwrap());
                (sec, nsec)
            }) {
                Ok(Some((sec, nsec))) if sec >= 0 && (0..1_000_000_000).contains(&nsec) => {
                    sec == 0 && nsec == 0
                }
                _ => return None,
            }
        } else {
            false
        };
        if nfds == 0 {
            return if zero_timeout { Some(0) } else { None };
        }
        let bytes = nfds * 8;
        let mut entries = [(0i32, 0u16, 0u16); 16];
        match space.try_with_private_read_slice(a[0], bytes, |src| {
            for (i, slot) in entries[..nfds].iter_mut().enumerate() {
                let off = i * 8;
                let fd_num = i32::from_le_bytes(src[off..off + 4].try_into().unwrap());
                let events = u16::from_le_bytes(src[off + 4..off + 6].try_into().unwrap());
                *slot = (fd_num, events, 0);
            }
        }) {
            Ok(Some(())) => {}
            _ => return None,
        }
        let mut ready_count = 0usize;
        for slot in &mut entries[..nfds] {
            if slot.0 < 0 {
                slot.2 = 0;
                continue;
            }
            let ev = match self.poll_events(slot.0) {
                Ok(ev) => ev,
                Err(_) => return None,
            };
            let revents = ev & (slot.1 | ALWAYS);
            slot.2 = revents;
            if revents != 0 {
                ready_count += 1;
            }
        }
        if ready_count == 0 && !zero_timeout {
            return None;
        }
        match space.try_with_private_write_slice(a[0], bytes, |dst| {
            for (i, slot) in entries[..nfds].iter().enumerate() {
                let off = i * 8 + 6;
                dst[off..off + 2].copy_from_slice(&slot.2.to_le_bytes());
            }
        }) {
            Ok(Some(())) => Some(ready_count as i64),
            _ => None,
        }
    }

    #[inline(never)]
    fn dispatch_fast_vec_io(
        &self,
        fs: &mut Option<&mut dyn FileSystem>,
        space: &mut UserAddressSpace<'_, '_>,
        descriptor: usize,
        request: crate::syscall::FileRequest,
        no_hooks: bool,
    ) -> Option<i64> {
        let a = request.args;
        let iovcnt = a[2] as u32 as i32;
        if !(1..=4).contains(&iovcnt) {
            return None;
        }
        let is_write = matches!(request.number, 66 | 70);
        let is_pos = matches!(request.number, 69 | 70);
        let mut description = self.table.description(descriptor).ok()?;
        if is_write {
            if description.status_flags & 3 == 0 {
                return None; // O_RDONLY
            }
        } else if description.status_flags & 3 == 1 {
            return None; // O_WRONLY
        }
        let Target::Node { node, .. } = &description.object else {
            return None;
        };
        if !no_hooks
            || node.memory_device().is_some()
            || !node.is_regular()
            || matches!(node, Node::Proc(_))
            || (is_write && description.status_flags & 0x400 != 0)
        {
            return None;
        }
        let pos = if is_pos {
            let off = a[3] as i64;
            if off < 0 {
                return None;
            }
            off as u64
        } else {
            description.offset
        };
        let nvec = iovcnt as usize;
        let iov_bytes = nvec * 16;
        if (a[1] & (PAGE_SIZE - 1)) + iov_bytes > PAGE_SIZE {
            return None;
        }
        let mut iovs = [(0usize, 0usize); 4];
        match space.try_with_private_read_slice(a[1], iov_bytes, |src| {
            for (i, slot) in iovs[..nvec].iter_mut().enumerate() {
                let off = i * 16;
                let base = usize::from_le_bytes(src[off..off + 8].try_into().unwrap());
                let len = usize::from_le_bytes(src[off + 8..off + 16].try_into().unwrap());
                *slot = (base, len);
            }
        }) {
            Ok(Some(())) => {}
            _ => return None,
        }
        let max_total = if !is_write && !is_pos {
            4096
        } else if is_pos {
            65536
        } else {
            1_048_576
        };
        let mut total = 0usize;
        for &(base, len) in &iovs[..nvec] {
            total = total.checked_add(len)?;
            if len > isize::MAX as usize || total > max_total {
                return None;
            }
            if len != 0 {
                base.checked_add(len)?;
                if (base & (PAGE_SIZE - 1)) + len > PAGE_SIZE {
                    return None;
                }
            }
        }
        if total == 0 {
            return Some(0);
        }
        let end = pos.checked_add(total as u64)?;
        if end > i64::MAX as u64 || (is_write && end > self.shared.fsize_limit.get()) {
            return None;
        }
        let mut done = 0usize;
        if let Node::Memory(handle) = node {
            // Direct RAM-file fast path bypassing `dyn FileSystem` vtables and
            // `node.clone()` (critical for musl stdio `fread`/`fwrite` in iozone).
            if is_write {
                'mem_write: for &(base, len) in &iovs[..nvec] {
                    let mut off = 0usize;
                    while off < len {
                        let addr = base + off;
                        let chunk = (len - off).min(PAGE_SIZE - (addr & (PAGE_SIZE - 1)));
                        let got = match space.try_with_private_read_slice(addr, chunk, |src| {
                            if let Some(n) = handle.fast_write_at(pos + done as u64, src) {
                                Ok(n)
                            } else {
                                fs.as_deref_mut().ok_or(FsError::IoError)?.write_at(
                                    node,
                                    pos + done as u64,
                                    src,
                                )
                            }
                        }) {
                            Ok(Some(Ok(n))) if n <= chunk => n,
                            _ if done > 0 => break 'mem_write,
                            _ => return None,
                        };
                        done += got;
                        off += got;
                        if got < chunk {
                            break 'mem_write;
                        }
                    }
                }
            } else {
                'mem_read: for &(base, len) in &iovs[..nvec] {
                    let mut off = 0usize;
                    while off < len {
                        let addr = base + off;
                        let chunk = (len - off).min(PAGE_SIZE - (addr & (PAGE_SIZE - 1)));
                        let got = match space.try_with_private_write_slice(addr, chunk, |dst| {
                            handle.fast_read_at(pos + done as u64, dst)
                        }) {
                            Ok(Some(Some(n))) if n <= chunk => n,
                            _ if done > 0 => break 'mem_read,
                            _ => return None,
                        };
                        done += got;
                        off += got;
                        if got < chunk {
                            break 'mem_read;
                        }
                    }
                }
            }
        } else {
            let filesystem = fs.as_deref_mut()?;
            let node_clone = node.clone();
            if is_write {
                'vec_write: for &(base, len) in &iovs[..nvec] {
                    let mut off = 0usize;
                    while off < len {
                        let addr = base + off;
                        let chunk = (len - off).min(PAGE_SIZE - (addr & (PAGE_SIZE - 1)));
                        let got = match space.try_with_private_read_slice(addr, chunk, |src| {
                            filesystem.write_at(&node_clone, pos + done as u64, src)
                        }) {
                            Ok(Some(Ok(n))) if n <= chunk => n,
                            _ if done > 0 => break 'vec_write,
                            _ => return None,
                        };
                        done += got;
                        off += got;
                        if got < chunk {
                            break 'vec_write;
                        }
                    }
                }
            } else {
                'vec_read: for &(base, len) in &iovs[..nvec] {
                    let mut off = 0usize;
                    while off < len {
                        let addr = base + off;
                        let chunk = (len - off).min(PAGE_SIZE - (addr & (PAGE_SIZE - 1)));
                        let got = match space.try_with_private_write_slice(addr, chunk, |dst| {
                            filesystem.read_at(&node_clone, pos + done as u64, dst)
                        }) {
                            Ok(Some(Ok(n))) if n <= chunk => n,
                            _ if done > 0 => break 'vec_read,
                            _ => return None,
                        };
                        done += got;
                        off += got;
                        if got < chunk {
                            break 'vec_read;
                        }
                    }
                }
            }
        }
        if !is_pos {
            description.offset = pos + done as u64;
        }
        Some(done as i64)
    }

    #[inline(never)]
    pub fn dispatch(
        &mut self,
        pool: &'a fd::OpenFiles<Target>,
        fs: &mut Option<&mut dyn FileSystem>,
        space: &mut UserAddressSpace<'_, '_>,
        mut request: crate::syscall::FileRequest,
        nofile: usize,
    ) -> FileOutcome {
        use crate::syscall::{
            SYS_PREADV, SYS_PREADV2, SYS_PWRITEV, SYS_PWRITEV2, SYS_READV, SYS_WRITEV,
        };
        if matches!(request.number, SYS_PREADV2 | SYS_PWRITEV2) {
            // The shared LP64 ABI passes the entire signed offset in a3 and
            // an int-sized rwf_t in a5. Reject unsupported per-call policies
            // before consuming buffers or entering a pipe wait.
            let offset = request.args[3] as i64;
            if offset < -1 {
                return FileOutcome::Return(-22);
            }
            if request.args[5] as u32 != 0 {
                return FileOutcome::Return(-95);
            }
            // Lower -1 before pipe dispatch so it shares stream semantics as
            // well as regular-file cursors. A blocked request is still owned
            // by the process as the original syscall and is lowered on retry.
            request.number = match (request.number, offset) {
                (SYS_PREADV2, -1) => SYS_READV,
                (SYS_PWRITEV2, -1) => SYS_WRITEV,
                (SYS_PREADV2, _) => SYS_PREADV,
                _ => SYS_PWRITEV,
            };
        }
        if request.number == 59 {
            return FileOutcome::Return(
                self.create_pipe(pool, space, request.args, nofile)
                    .unwrap_or_else(|e| e),
            );
        }
        if request.number == crate::syscall::SYS_SENDFILE {
            let result = self.sendfile(fs, space, request.args);
            let nonblock = result == Err(-11)
                && self
                    .table
                    .description(request.args[0] as i32 as usize)
                    .is_ok_and(|description| description.status_flags & 0x800 != 0);
            return Self::stream_outcome(result, nonblock);
        }
        if request.number == crate::syscall::SYS_SPLICE {
            let flags = request.args[5] as u32;
            let result = self.splice(fs, space, request.args);
            let nonblock = result == Err(-11)
                && (flags & SPLICE_F_NONBLOCK != 0
                    || self
                        .table
                        .description(request.args[0] as i32 as usize)
                        .is_ok_and(|d| d.status_flags & 0x800 != 0)
                    || self
                        .table
                        .description(request.args[2] as i32 as usize)
                        .is_ok_and(|d| d.status_flags & 0x800 != 0));
            return Self::stream_outcome(result, nonblock);
        }
        if request.number == crate::syscall::SYS_TEE {
            let flags = request.args[3] as u32;
            let result = self.tee(request.args);
            let nonblock = result == Err(-11)
                && (flags & SPLICE_F_NONBLOCK != 0
                    || self
                        .table
                        .description(request.args[0] as i32 as usize)
                        .is_ok_and(|d| d.status_flags & 0x800 != 0)
                    || self
                        .table
                        .description(request.args[1] as i32 as usize)
                        .is_ok_and(|d| d.status_flags & 0x800 != 0));
            return Self::stream_outcome(result, nonblock);
        }
        if request.number == crate::syscall::SYS_VMSPLICE {
            let flags = request.args[3] as u32;
            let result = self.vmsplice(space, request.args);
            let nonblock = result == Err(-11)
                && (flags & SPLICE_F_NONBLOCK != 0
                    || self
                        .table
                        .description(request.args[0] as i32 as usize)
                        .is_ok_and(|d| d.status_flags & 0x800 != 0));
            return Self::stream_outcome(result, nonblock);
        }
        if request.number == crate::syscall::SYS_COPY_FILE_RANGE {
            return FileOutcome::Return(
                self.copy_file_range(fs, space, request.args)
                    .map_or_else(|e| e, |n| n as i64),
            );
        }
        if request.number == crate::syscall::SYS_MEMFD_CREATE {
            return FileOutcome::Return(
                self.memfd_create(pool, fs, space, request.args, nofile)
                    .unwrap_or_else(|e| e),
            );
        }
        if request.number == crate::syscall::SYS_OPENAT2 {
            return FileOutcome::Return(
                self.openat2(pool, fs, space, request.args, nofile)
                    .unwrap_or_else(|e| e),
            );
        }
        if matches!(
            request.number,
            crate::syscall::SYS_SETXATTR..=crate::syscall::SYS_FREMOVEXATTR
        ) {
            return FileOutcome::Return(
                self.xattr_dispatch(fs, space, request)
                    .unwrap_or_else(|e| e),
            );
        }
        if request.number == crate::syscall::SYS_SIGNALFD4 {
            return FileOutcome::Return(
                self.signalfd4(pool, space, request.args, nofile)
                    .unwrap_or_else(|e| e),
            );
        }
        if matches!(
            request.number,
            crate::syscall::SYS_MQ_OPEN..=crate::syscall::SYS_MQ_GETSETATTR
        ) {
            return self.mq_dispatch(pool, space, request, nofile);
        }
        if let Some(outcome) = self.socket_io(fs, pool, space, request, nofile) {
            return outcome;
        }
        if let Some(outcome) = self.pipe_io(space, request) {
            return outcome;
        }
        if let Some(outcome) = self.event_fd_io(space, request) {
            return outcome;
        }
        match self.dispatch_inner(pool, fs, space, request, nofile) {
            Ok(v) => FileOutcome::Return(v),
            Err(-27) if self.shared.fsize_limit.get() != u64::MAX => FileOutcome::Signal(25),
            Err(error) => FileOutcome::Return(error),
        }
    }

    fn create_pipe(
        &mut self,
        pool: &'a fd::OpenFiles<Target>,
        space: &mut UserAddressSpace<'_, '_>,
        a: [usize; 6],
        nofile: usize,
    ) -> Result<i64, i64> {
        let flags = a[1] as u32;
        if flags & !(0x800 | 0x4000 | 0x80000) != 0 {
            return Err(-22);
        }
        space.check_writable(a[0], 8).map_err(|_| -14)?;
        self.table
            .check_open_capacity_n_limited(pool, 2, nofile)
            .map_err(fd_error)?;
        let (read, write) = gensokyo::pipe::pair().map_err(|e| match e {
            gensokyo::pipe::Error::Exhausted => -23,
            _ => -12,
        })?;
        let status = flags & (0x800 | 0x4000);
        let ids = self
            .table
            .open_pair_limited(
                pool,
                [Target::Pipe(read), Target::Pipe(write)],
                [status, status | 1],
                flags & 0x80000 != 0,
                nofile,
            )
            .map_err(fd_error)?;
        let mut bytes = [0; 8];
        bytes[..4].copy_from_slice(&(ids[0] as i32).to_le_bytes());
        bytes[4..].copy_from_slice(&(ids[1] as i32).to_le_bytes());
        if space.copy_to_user(a[0], &bytes).is_err() {
            self.table.close(ids[1]).expect("pipe copy rollback writer");
            self.table.close(ids[0]).expect("pipe copy rollback reader");
            return Err(-14);
        }
        Ok(0)
    }

    fn event_fd_io(
        &self,
        space: &mut UserAddressSpace<'_, '_>,
        request: crate::syscall::FileRequest,
    ) -> Option<FileOutcome> {
        let a = request.args;
        if !matches!(request.number, 63 | 64) {
            return None;
        }
        let description = self.table.description(a[0] as u32 as i32 as usize).ok()?;
        let nonblock = description.status_flags & 0x800 != 0;
        match &description.object {
            Target::EventFd(efd) => {
                if request.number == 63 {
                    if a[2] < 8 {
                        return Some(FileOutcome::Return(-22));
                    }
                    if space.check_writable(a[1], 8).is_err() {
                        return Some(FileOutcome::Return(-14));
                    }
                    if let Some(val) = efd.borrow_mut().try_read() {
                        if space.copy_to_user(a[1], &val.to_le_bytes()).is_err() {
                            return Some(FileOutcome::Return(-14));
                        }
                        Some(FileOutcome::Return(8))
                    } else if nonblock {
                        Some(FileOutcome::Return(-11))
                    } else {
                        Some(FileOutcome::Wait(None))
                    }
                } else {
                    if a[2] < 8 {
                        return Some(FileOutcome::Return(-22));
                    }
                    let mut raw = [0u8; 8];
                    if space.check_readable(a[1], 8).is_err()
                        || space.copy_from_user(a[1], &mut raw).is_err()
                    {
                        return Some(FileOutcome::Return(-14));
                    }
                    let add = u64::from_le_bytes(raw);
                    match efd.borrow_mut().try_write(add) {
                        Ok(true) => Some(FileOutcome::Return(8)),
                        Ok(false) => {
                            if nonblock {
                                Some(FileOutcome::Return(-11))
                            } else {
                                Some(FileOutcome::Wait(None))
                            }
                        }
                        Err(e) => Some(FileOutcome::Return(e)),
                    }
                }
            }
            Target::TimerFd(tfd) => {
                if request.number == 64 {
                    return Some(FileOutcome::Return(-22));
                }
                if a[2] < 8 {
                    return Some(FileOutcome::Return(-22));
                }
                if space.check_writable(a[1], 8).is_err() {
                    return Some(FileOutcome::Return(-14));
                }
                let read_res = tfd.borrow_mut().try_read();
                match read_res {
                    Ok(Some(count)) => {
                        if space.copy_to_user(a[1], &count.to_le_bytes()).is_err() {
                            return Some(FileOutcome::Return(-14));
                        }
                        Some(FileOutcome::Return(8))
                    }
                    Ok(None) => {
                        if nonblock {
                            Some(FileOutcome::Return(-11))
                        } else {
                            Some(FileOutcome::Wait(tfd.borrow().deadline()))
                        }
                    }
                    Err(e) => Some(FileOutcome::Return(e)),
                }
            }
            Target::Inotify(inst) => {
                if request.number != 63 {
                    return Some(FileOutcome::Return(-22));
                }
                let count = a[2].min(4096);
                let mut buf = [0u8; 4096];
                match inst.borrow_mut().read_events(&mut buf[..count]) {
                    Ok(n) => {
                        if space.check_writable(a[1], n).is_err()
                            || space.copy_to_user(a[1], &buf[..n]).is_err()
                        {
                            Some(FileOutcome::Return(-14))
                        } else {
                            Some(FileOutcome::Return(n as i64))
                        }
                    }
                    Err(-11) if !nonblock => Some(FileOutcome::Wait(None)),
                    Err(e) => Some(FileOutcome::Return(e)),
                }
            }
            Target::Fanotify(inst) => {
                if request.number != 63 {
                    return Some(FileOutcome::Return(-22));
                }
                if a[2] < gensokyo::fanotify::FAN_EVENT_METADATA_LEN {
                    return Some(FileOutcome::Return(-22));
                }
                if !inst.borrow().has_events() {
                    return Some(if nonblock {
                        FileOutcome::Return(-11)
                    } else {
                        FileOutcome::Wait(None)
                    });
                }
                None
            }
            _ => None,
        }
    }

    /// Fast O(1) readiness pre-check for `State::FileWaiting` threads so the
    /// scheduler skips unready pipe/socket/eventfd waiters without walking
    /// user page tables or running full syscall dispatch.
    pub fn is_file_wait_ready(&self, request: crate::syscall::FileRequest) -> bool {
        let fd = request.args[0] as u32 as i32;
        if fd < 0 {
            return true;
        }
        let Ok(description) = self.table.description(fd as usize) else {
            return true;
        };
        match (&description.object, request.number) {
            (Target::Pipe(pipe), 63 | 65) => {
                let r = pipe.readiness();
                r.readable || r.hangup
            }
            (Target::Pipe(pipe), 64 | 66) => {
                let r = pipe.readiness();
                r.writable || r.error
            }
            (Target::Socket(sock), 63 | 65 | 202 | 207 | 242) => {
                let ev = sock.borrow().events();
                ev & (crate::poll::IN | crate::poll::HUP | crate::poll::ERR) != 0
            }
            (Target::Socket(sock), 64 | 66 | 206) => {
                let ev = sock.borrow().events();
                ev & (crate::poll::OUT | crate::poll::HUP | crate::poll::ERR) != 0
            }
            (Target::EventFd(efd), 63) => efd.borrow().poll_events() & crate::poll::IN != 0,
            (Target::EventFd(efd), 64) => efd.borrow().poll_events() & crate::poll::OUT != 0,
            (Target::Inotify(inst), 63) => inst.borrow().poll_events() & crate::poll::IN != 0,
            (Target::Fanotify(inst), 63) => inst.borrow().poll_events() & crate::poll::IN != 0,
            _ => true,
        }
    }

    /// Register `thread_idx` as the waiter hint on the underlying pipe/socket
    /// when a blocking I/O call enters `State::FileWaiting`.
    pub fn register_fd_waiter(
        &self,
        fd: usize,
        want_read: bool,
        want_write: bool,
        thread_idx: u16,
    ) {
        let Ok(description) = self.table.description(fd) else {
            return;
        };
        match &description.object {
            Target::Pipe(pipe) => {
                if want_read {
                    pipe.set_read_waiter(thread_idx);
                }
                if want_write {
                    pipe.set_write_waiter(thread_idx);
                }
            }
            Target::Socket(sock) => {
                if let Ok(mut s) = sock.try_borrow_mut() {
                    if want_read {
                        s.set_read_waiter(thread_idx);
                    }
                    if want_write {
                        s.set_write_waiter(thread_idx);
                    }
                }
            }
            _ => {}
        }
    }

    pub fn register_file_waiter(&self, request: crate::syscall::FileRequest, thread_idx: u16) {
        let fd = request.args[0] as u32 as i32;
        if fd < 0 {
            return;
        }
        let Ok(description) = self.table.description(fd as usize) else {
            return;
        };
        match (&description.object, request.number) {
            (Target::Pipe(pipe), 63 | 65) => pipe.set_read_waiter(thread_idx),
            (Target::Pipe(pipe), 64 | 66) => pipe.set_write_waiter(thread_idx),
            (Target::Socket(sock), 63 | 65 | 202 | 207 | 242) => {
                if let Ok(mut s) = sock.try_borrow_mut() {
                    s.set_read_waiter(thread_idx);
                }
            }
            (Target::Socket(sock), 64 | 66 | 206) => {
                if let Ok(mut s) = sock.try_borrow_mut() {
                    s.set_write_waiter(thread_idx);
                }
            }
            _ => {}
        }
    }

    /// Fast single-page pipe read completion for O(1) scheduler direct handoff.
    /// Avoids `service_file`, `set_current_sp`, and `copy_to_user`'s redundant
    /// range validation when the destination fits in one already-mapped page.
    /// Falls back to `None` on multi-page, COW, EOF, or unmapped/fault cases.
    #[inline(always)]
    pub(crate) fn fast_pipe_handoff_read(
        &self,
        space: &mut UserAddressSpace<'_, '_>,
        request: crate::syscall::FileRequest,
        cache: &mut (u64, usize, usize),
    ) -> Option<i64> {
        if request.number == 207 {
            return self.fast_socket_handoff_recv(space, request, cache);
        }
        if request.number != 63 {
            return None;
        }
        let a = request.args;
        let count = a[2];
        if count == 0 || count >= PAGE_SIZE || (a[1] & (PAGE_SIZE - 1)) + count > PAGE_SIZE {
            return None;
        }
        let fd = a[0] as u32 as i32;
        if fd < 0 {
            return None;
        }
        // SAFETY: sole hart with SIE=0, non-reentrant handoff with no active
        // `RefCell` borrow on `OpenFiles::slots`.
        let desc_ptr = unsafe { self.table.raw_description_ptr(fd as usize)? };
        let Target::Pipe(pipe) = (unsafe { &(*desc_ptr).object }) else {
            return None;
        };
        if !pipe.is_reader() || pipe.readable_bytes() == 0 {
            return None;
        }
        let va_page = a[1] & !(PAGE_SIZE - 1);
        let page_off = a[1] & (PAGE_SIZE - 1);
        let tag = space.tlb_tag();
        let pa_base = if cache.0 == tag && cache.1 == va_page {
            cache.2
        } else {
            let pa_rw = space.resolve_private_write_page(a[1], count)?;
            let base = pa_rw & !(PAGE_SIZE - 1);
            *cache = (space.tlb_tag(), va_page, base);
            base
        };
        let dst_ptr = (pa_base + page_off) as *mut u8;
        if count <= 8 {
            // SAFETY: `dst_ptr` points to `count` validated private-writable
            // user bytes matching `space.tlb_tag()`, disjoint from pipe ring.
            if let Some(n) = unsafe { pipe.try_take_small(dst_ptr, count) } {
                return Some(n as i64);
            }
        }
        // SAFETY: `pa_base` is a validated private-writable user page matching
        // current `space.tlb_tag()`, sole hart with SIE=0, disjoint from pipe ring.
        let dst = unsafe { core::slice::from_raw_parts_mut(dst_ptr, count) };
        let got = match pipe.take_into(dst) {
            Ok(n) if n > 0 => n,
            _ => return None,
        };
        Some(got as i64)
    }

    /// Out-of-line socket receive completion for direct in-trap `recvfrom(207)`
    /// handoffs (`netperf` `TCP_RR` / `UDP_RR`) so `try_in_trap_pipe_switch`
    /// keeps a minimal prologue for pipe context switches.
    #[inline(never)]
    fn fast_socket_handoff_recv(
        &self,
        space: &mut UserAddressSpace<'_, '_>,
        request: crate::syscall::FileRequest,
        cache: &mut (u64, usize, usize),
    ) -> Option<i64> {
        let a = request.args;
        let count = a[2];
        if a[3] != 0
            || count == 0
            || count > PAGE_SIZE
            || (a[1] & (PAGE_SIZE - 1)) + count > PAGE_SIZE
        {
            return None;
        }
        let fd = a[0] as u32 as i32;
        if fd < 0 {
            return None;
        }
        // SAFETY: sole hart with SIE=0, non-reentrant handoff with no active
        // `RefCell` borrow on `OpenFiles::slots`.
        let desc_ptr = unsafe { self.table.raw_description_ptr(fd as usize)? };
        let Target::Socket(socket) = (unsafe { &(*desc_ptr).object }) else {
            return None;
        };
        let va_page = a[1] & !(PAGE_SIZE - 1);
        let page_off = a[1] & (PAGE_SIZE - 1);
        let tag = space.tlb_tag();
        let pa_base = if cache.0 == tag && cache.1 == va_page {
            cache.2
        } else {
            let pa_rw = space.resolve_private_write_page(a[1], count)?;
            let base = pa_rw & !(PAGE_SIZE - 1);
            *cache = (space.tlb_tag(), va_page, base);
            base
        };
        let mut sock = socket.try_borrow_mut().ok()?;
        if sock.is_datagram() {
            let (addr_dst, len_dst, copy_addr_len) = if a[4] != 0 {
                if a[5] == 0
                    || (a[4] & (PAGE_SIZE - 1)) + 16 > PAGE_SIZE
                    || (a[5] & (PAGE_SIZE - 1)) + 4 > PAGE_SIZE
                {
                    return None;
                }
                let lp = space.resolve_private_write_page(a[5], 4)?;
                let len_ptr = ((lp & !(PAGE_SIZE - 1)) + (a[5] & (PAGE_SIZE - 1))) as *mut u8;
                // SAFETY: `len_ptr` is validated writable user RAM of length 4.
                let user_len =
                    usize::try_from(unsafe { core::ptr::read_unaligned(len_ptr as *const i32) })
                        .ok()?
                        .min(16);
                let ap = space.resolve_private_write_page(a[4], user_len.max(1))?;
                let addr_ptr = ((ap & !(PAGE_SIZE - 1)) + (a[4] & (PAGE_SIZE - 1))) as *mut u8;
                (addr_ptr, len_ptr, user_len)
            } else {
                (core::ptr::null_mut(), core::ptr::null_mut(), 0)
            };
            // SAFETY: `pa_base` validated writable user RAM for `count` bytes.
            let dst =
                unsafe { core::slice::from_raw_parts_mut((pa_base + page_off) as *mut u8, count) };
            let (got, from_bytes) = sock.try_express_udp_read_with_addr(dst, &mut [])?;
            if !addr_dst.is_null() {
                // SAFETY: validated writable user RAM for `copy_addr_len <= 16` and `4` bytes.
                unsafe {
                    if copy_addr_len != 0 {
                        core::ptr::copy_nonoverlapping(
                            from_bytes.as_ptr(),
                            addr_dst,
                            copy_addr_len,
                        );
                    }
                    core::ptr::write_unaligned(len_dst as *mut u32, 16);
                }
            }
            Some(got as i64)
        } else {
            if a[4] != 0 {
                return None;
            }
            // SAFETY: `pa_base` validated writable user RAM for `count` bytes.
            let dst =
                unsafe { core::slice::from_raw_parts_mut((pa_base + page_off) as *mut u8, count) };
            let got = sock.try_express_stream_read(dst, &mut [])?;
            Some(got as i64)
        }
    }

    /// Retry scalar pipe read (`63`) or write (`64`) on the scheduler's
    /// inactive-root path without refreshing `/proc` or rebuilding credentials.
    /// Non-pipe, still-blocked, or `SIGPIPE` calls fall through to full dispatch.
    pub(crate) fn retry_pipe_io(
        &self,
        space: &mut UserAddressSpace<'_, '_>,
        request: crate::syscall::FileRequest,
    ) -> Option<i64> {
        if !matches!(request.number, 63 | 64) {
            return None;
        }
        match self.pipe_io(space, request)? {
            FileOutcome::Return(value) => Some(value),
            FileOutcome::Wait(_) | FileOutcome::Signal(_) => None,
        }
    }

    fn pipe_io(
        &self,
        space: &mut UserAddressSpace<'_, '_>,
        request: crate::syscall::FileRequest,
    ) -> Option<FileOutcome> {
        use gensokyo::pipe::{Error, CAPACITY, PIPE_BUF};
        let a = request.args;
        if !matches!(request.number, 63..=66) {
            return None;
        }
        let description = self.table.description(a[0] as u32 as i32 as usize).ok()?;
        let Target::Pipe(pipe) = &description.object else {
            return None;
        };
        let result = (|| -> Result<usize, i64> {
            if request.number == 63 {
                if !pipe.is_reader() {
                    return Err(-9);
                }
                if a[2] > isize::MAX as usize {
                    return Err(-22);
                }
                if !cfg!(feature = "serial-dispatch") && a[2] >= PAGE_SIZE {
                    // SAFETY: family-scoped pipe drops before FramePool in `process::run`.
                    match unsafe { pipe.try_read_cow(space, a[1], a[2].min(CAPACITY)) } {
                        Ok(Some(n)) => return Ok(n),
                        Err(Error::WouldBlock) => return Err(-11),
                        Err(_) => return Err(-9),
                        Ok(None) => {}
                    }
                }
                let count = pipe
                    .peek_slices(a[2].min(CAPACITY), |s1, s2| -> Result<usize, i64> {
                        let total = s1.len() + s2.len();
                        if total == 0 {
                            return Ok(0);
                        }
                        if !s1.is_empty() {
                            space.copy_to_user(a[1], s1).map_err(|_| -14)?;
                        }
                        if !s2.is_empty() {
                            space.copy_to_user(a[1] + s1.len(), s2).map_err(|_| -14)?;
                        }
                        Ok(total)
                    })
                    .map_err(|e| if e == Error::WouldBlock { -11 } else { -9 })??;
                if count != 0 {
                    pipe.discard(count)
                        .expect("inactive-root read cannot race pipe");
                }
                return Ok(count);
            }
            if request.number == 65 {
                if !pipe.is_reader() {
                    return Err(-9);
                }
                // Validate iovec table/count/total before blocking on an empty
                // pipe so blocking retries allocate nothing on the kernel heap.
                let total = Self::validate_iovecs(space, a[1], a[2])?;
                if total == 0 {
                    return Ok(0);
                }
                let available = pipe
                    .peek_slices(total.min(CAPACITY), |s1, s2| s1.len() + s2.len())
                    .map_err(|e| if e == Error::WouldBlock { -11 } else { -9 })?;
                if available == 0 {
                    return Ok(0);
                }
                let (vectors, _) = Self::snapshot_iovecs(space, a[1], a[2])?;
                let copied = pipe
                    .peek_slices(available, |s1, s2| -> Result<usize, i64> {
                        let mut copied = 0usize;
                        for &(address, length) in vectors.as_slice() {
                            let want = length.min(available - copied);
                            if want == 0 {
                                if length == 0 {
                                    continue;
                                }
                                break;
                            }
                            if space.check_writable(address, want).is_err() {
                                if copied == 0 {
                                    return Err(-14);
                                }
                                break;
                            }
                            let mut rem = want;
                            let mut dst = address;
                            let mut fault = false;
                            while rem > 0 {
                                let src_slice = if copied < s1.len() {
                                    let take = rem.min(s1.len() - copied);
                                    &s1[copied..copied + take]
                                } else {
                                    let off2 = copied - s1.len();
                                    let take = rem.min(s2.len() - off2);
                                    &s2[off2..off2 + take]
                                };
                                if space.copy_to_user(dst, src_slice).is_err() {
                                    fault = true;
                                    break;
                                }
                                let n = src_slice.len();
                                copied += n;
                                dst += n;
                                rem -= n;
                            }
                            if fault {
                                if copied == 0 {
                                    return Err(-14);
                                }
                                break;
                            }
                            if copied == available {
                                break;
                            }
                        }
                        Ok(copied)
                    })
                    .map_err(|e| if e == Error::WouldBlock { -11 } else { -9 })??;
                if copied != 0 {
                    pipe.discard(copied)
                        .expect("inactive-root readv cannot race pipe");
                }
                return Ok(copied);
            }
            // Named FIFOs opened O_RDWR are both readable and writable.
            // Validate the requested direction for write and writev.
            if !pipe.is_writer() {
                return Err(-9);
            }
            let vector = request.number == 66;
            let count = if vector { a[2] } else { 1 };
            if vector && count > 1024 {
                return Err(-22);
            }
            if count == 0 {
                return Ok(0);
            }
            let mut total = if vector { 0usize } else { a[2] };
            if vector {
                space.check_readable(a[1], count * 16).map_err(|_| -14)?;
                for i in 0..count {
                    let mut record = [0; 16];
                    space
                        .copy_from_user(a[1] + i * 16, &mut record)
                        .map_err(|_| -14)?;
                    let length = u64::from_le_bytes(record[8..].try_into().unwrap()) as usize;
                    total = total.checked_add(length).ok_or(-22)?;
                }
            }
            if total > isize::MAX as usize {
                return Err(-22);
            }
            if total == 0 {
                return Ok(0);
            }
            if !pipe.has_readers() {
                return Err(-32);
            }
            if !cfg!(feature = "serial-dispatch")
                && !vector
                && total >= gensokyo::pipe::COW_MIN_BYTES
            {
                // SAFETY: family-scoped pipe drops before FramePool in `process::run`.
                match unsafe { pipe.try_write_cow(space, a[1], total.min(CAPACITY)) } {
                    Ok(Some(n)) => return Ok(n),
                    Err(Error::WouldBlock) => return Err(-11),
                    Err(Error::BrokenPipe) => return Err(-32),
                    Err(_) => return Err(-9),
                    Ok(None) => {}
                }
            }
            let want_total = total.min(CAPACITY);
            let atomic = total <= PIPE_BUF;
            pipe.write_with(want_total, atomic, |s1, s2| -> Result<usize, i64> {
                let cap = s1.len() + s2.len();
                let mut used = 0usize;
                for i in 0..count {
                    if used == cap {
                        break;
                    }
                    let (address, length) = if vector {
                        let mut record = [0; 16];
                        space
                            .copy_from_user(a[1] + i * 16, &mut record)
                            .map_err(|_| -14)?;
                        (
                            u64::from_le_bytes(record[..8].try_into().unwrap()) as usize,
                            u64::from_le_bytes(record[8..].try_into().unwrap()) as usize,
                        )
                    } else {
                        (a[1], a[2])
                    };
                    let want = length.min(cap - used);
                    if want == 0 {
                        continue;
                    }
                    let mut rem = want;
                    let mut src = address;
                    let mut fault = false;
                    while rem > 0 {
                        let dst_slice = if used < s1.len() {
                            let take = rem.min(s1.len() - used);
                            &mut s1[used..used + take]
                        } else {
                            let off2 = used - s1.len();
                            let take = rem.min(s2.len() - off2);
                            &mut s2[off2..off2 + take]
                        };
                        if space.copy_from_user(src, dst_slice).is_err() {
                            fault = true;
                            break;
                        }
                        let n = dst_slice.len();
                        used += n;
                        src += n;
                        rem -= n;
                    }
                    if fault {
                        if used == 0 {
                            return Err(-14);
                        } else {
                            break;
                        }
                    }
                }
                Ok(used)
            })
            .map_err(|e| match e {
                Error::WouldBlock => -11,
                Error::BrokenPipe => -32,
                Error::NoMemory => -12,
                _ => -9,
            })?
        })();
        Some(Self::stream_outcome(
            result,
            description.status_flags & 0x800 != 0,
        ))
    }

    fn stream_outcome(result: Result<usize, i64>, nonblock: bool) -> FileOutcome {
        match result {
            Ok(count) => FileOutcome::Return(count as i64),
            Err(-11) if !nonblock => FileOutcome::Wait(None),
            Err(-32) => FileOutcome::Signal(13),
            Err(error) => FileOutcome::Return(error),
        }
    }

    /// Copy from a regular file using one staging page. This runs on the
    /// inactive root with no scheduling or backend reentry into the FD pool.
    /// A stream wait can replay the request only when no bytes were accepted.
    fn sendfile(
        &self,
        fs: &mut Option<&mut dyn FileSystem>,
        space: &mut UserAddressSpace<'_, '_>,
        [out_fd, in_fd, offset_ptr, count, ..]: [usize; 6],
    ) -> Result<usize, i64> {
        use gensokyo::pipe::Error;
        let in_fd = in_fd as i32 as usize;
        let out_fd = out_fd as i32 as usize;
        let (source, input_offset) = {
            let input = self.table.description(in_fd).map_err(fd_error)?;
            if input.status_flags & 3 == 1 {
                return Err(-9);
            }
            let Target::Node { node, .. } = &input.object else {
                return Err(if offset_ptr == 0 { -22 } else { -29 });
            };
            if !node.is_regular() {
                return Err(-22);
            }
            (node.clone(), input.offset)
        };
        let position = if offset_ptr == 0 {
            input_offset
        } else {
            let mut bytes = [0; 8];
            space
                .copy_from_user(offset_ptr, &mut bytes)
                .map_err(|_| -14)?;
            // Copyout must be possible before any bytes reach the output.
            space
                .check_writable(offset_ptr, bytes.len())
                .map_err(|_| -14)?;
            u64::try_from(i64::from_le_bytes(bytes)).map_err(|_| -22)?
        };
        let mut output = self.table.description(out_fd).map_err(fd_error)?;
        if output.status_flags & 3 == 0 {
            return Err(-9);
        }
        if output.status_flags & 0x400 != 0 {
            return Err(-22); // Linux sendfile rejects O_APPEND.
        }
        let filesystem = fs.as_deref_mut().ok_or(-19)?;
        // Snapshot EOF before writing, including when the output aliases the
        // source inode at another offset.
        let size = filesystem.metadata(&source).map_err(fs_error)?.1.size;
        let limit = (count.min(MAX_RW_COUNT) as u64).min(size.saturating_sub(position)) as usize;
        let mut copied = 0;
        let mut buffer = [0; PAGE_SIZE];
        let result = (|| {
            while copied < limit {
                let chunk = (limit - copied).min(buffer.len());
                let read_at = position + copied as u64;
                let bytes = &mut buffer[..chunk];
                let sent = if let Target::Socket(socket) = &output.object {
                    socket.borrow().send_stream(bytes, |writable| {
                        filesystem
                            .read_at(&source, read_at, writable)
                            .map_err(fs_error)
                    })?
                } else {
                    let got = filesystem
                        .read_at(&source, read_at, bytes)
                        .map_err(fs_error)?;
                    let bytes = bytes.get(..got).ok_or(-5)?;
                    match &output.object {
                        Target::Node { node, .. } if node.memory_device().is_some() => got,
                        Target::Node { node, .. } if node.is_regular() => {
                            if output.offset > (i64::MAX as u64).saturating_sub(got as u64) {
                                return Err(-27);
                            }
                            let sent = filesystem
                                .write_at(node, output.offset, bytes)
                                .map_err(fs_error)?;
                            if sent > got {
                                return Err(-5);
                            }
                            output.offset += sent as u64;
                            sent
                        }
                        Target::Pipe(pipe) => {
                            pipe.write(bytes, false).map_err(|error| match error {
                                Error::WouldBlock => -11,
                                Error::BrokenPipe => -32,
                                _ => -9,
                            })?
                        }
                        Target::Output => {
                            for &byte in bytes {
                                crate::arch::put_byte(byte);
                            }
                            got
                        }
                        _ => return Err(-22),
                    }
                };
                if sent == 0 {
                    break;
                }
                copied += sent;
            }
            Ok(copied)
        })();
        if copied == 0 {
            return result;
        }
        drop(output);
        // Only committed bytes consume input. Acquire the input description
        // after releasing the output borrow even when both FDs alias.
        let end = position + copied as u64;
        if offset_ptr == 0 {
            self.table.description(in_fd).map_err(fd_error)?.offset = end;
        } else {
            space
                .copy_to_user(offset_ptr, &end.to_le_bytes())
                .map_err(|_| -14)?;
        }
        Ok(copied)
    }

    fn splice(
        &self,
        fs: &mut Option<&mut dyn FileSystem>,
        space: &mut UserAddressSpace<'_, '_>,
        [in_fd, off_in_ptr, out_fd, off_out_ptr, len, flags]: [usize; 6],
    ) -> Result<usize, i64> {
        use gensokyo::pipe::Error;
        let flags = flags as u32;
        if flags & !SPLICE_F_VALID != 0 {
            return Err(-22);
        }
        let in_fd = in_fd as i32 as usize;
        let out_fd = out_fd as i32 as usize;
        let (in_is_pipe, in_node, in_offset, in_nonblock) = {
            let d = self.table.description(in_fd).map_err(fd_error)?;
            if d.status_flags & 0x200000 != 0 || d.status_flags & 3 == 1 {
                return Err(-9);
            }
            match &d.object {
                Target::Pipe(p) => {
                    if !p.is_reader() {
                        return Err(-9);
                    }
                    if off_in_ptr != 0 {
                        return Err(-29);
                    }
                    (true, None, 0u64, d.status_flags & 0x800 != 0)
                }
                Target::Node { node, .. }
                    if node.is_regular() || node.memory_device().is_some() =>
                {
                    (
                        false,
                        Some(node.clone()),
                        d.offset,
                        d.status_flags & 0x800 != 0,
                    )
                }
                _ => return Err(-22),
            }
        };
        let (out_is_pipe, out_node, out_offset, out_append) = {
            let d = self.table.description(out_fd).map_err(fd_error)?;
            if d.status_flags & 0x200000 != 0 || d.status_flags & 3 == 0 {
                return Err(-9);
            }
            match &d.object {
                Target::Pipe(p) => {
                    if !p.is_writer() {
                        return Err(-9);
                    }
                    if off_out_ptr != 0 {
                        return Err(-29);
                    }
                    (true, None, 0u64, false)
                }
                Target::Node { node, .. }
                    if node.is_regular() || node.memory_device().is_some() =>
                {
                    if d.status_flags & 0x400 != 0 {
                        return Err(-22);
                    }
                    (false, Some(node.clone()), d.offset, false)
                }
                _ => return Err(-22),
            }
        };
        let _ = (in_nonblock, out_append);
        if !in_is_pipe && !out_is_pipe {
            return Err(-22);
        }
        let read_off =
            |ptr: usize, default: u64, space: &mut UserAddressSpace<'_, '_>| -> Result<u64, i64> {
                if ptr == 0 {
                    Ok(default)
                } else {
                    let mut raw = [0u8; 8];
                    space.copy_from_user(ptr, &mut raw).map_err(|_| -14)?;
                    space.check_writable(ptr, 8).map_err(|_| -14)?;
                    u64::try_from(i64::from_le_bytes(raw)).map_err(|_| -22)
                }
            };
        let in_pos = if in_is_pipe {
            0
        } else {
            read_off(off_in_ptr, in_offset, space)?
        };
        let out_pos = if out_is_pipe {
            0
        } else {
            read_off(off_out_ptr, out_offset, space)?
        };
        if len == 0 {
            return Ok(0);
        }
        let limit = len.min(MAX_RW_COUNT);
        let mut buf = [0u8; PAGE_SIZE];
        let mut copied = 0usize;
        if in_is_pipe && out_is_pipe {
            // Pipe -> Pipe: reject same pipe (Linux returns EINVAL) without
            // holding two RefCell borrows simultaneously when in_fd aliases out_fd.
            let in_inode = {
                let d_in = self.table.description(in_fd).map_err(fd_error)?;
                let Target::Pipe(p_in) = &d_in.object else {
                    return Err(-22);
                };
                p_in.inode()
            };
            let out_inode = {
                let d_out = self.table.description(out_fd).map_err(fd_error)?;
                let Target::Pipe(p_out) = &d_out.object else {
                    return Err(-22);
                };
                p_out.inode()
            };
            if in_inode == out_inode {
                return Err(-22);
            }
            while copied < limit {
                let want = (limit - copied).min(buf.len());
                let got = {
                    let d_in = self.table.description(in_fd).map_err(fd_error)?;
                    let Target::Pipe(p_in) = &d_in.object else {
                        return Err(-22);
                    };
                    match p_in.peek(&mut buf[..want]) {
                        Ok(n) => n,
                        Err(Error::WouldBlock) if copied > 0 => break,
                        Err(Error::WouldBlock) => return Err(-11),
                        Err(_) => return Err(-9),
                    }
                };
                if got == 0 {
                    break;
                }
                let wrote = {
                    let d_out = self.table.description(out_fd).map_err(fd_error)?;
                    let Target::Pipe(p_out) = &d_out.object else {
                        return Err(-22);
                    };
                    match p_out.write(&buf[..got], false) {
                        Ok(n) => n,
                        Err(Error::WouldBlock) if copied > 0 => break,
                        Err(Error::WouldBlock) => return Err(-11),
                        Err(Error::BrokenPipe) => return Err(-32),
                        Err(_) => return Err(-9),
                    }
                };
                {
                    let d_in = self.table.description(in_fd).map_err(fd_error)?;
                    if let Target::Pipe(p_in) = &d_in.object {
                        let _ = p_in.discard(wrote);
                    }
                }
                copied += wrote;
                if wrote < got {
                    break;
                }
            }
            return Ok(copied);
        }
        let filesystem = fs.as_deref_mut().ok_or(-19)?;
        if in_is_pipe {
            let dst = out_node.expect("regular dst");
            while copied < limit {
                let want = (limit - copied).min(buf.len());
                let got = {
                    let d_in = self.table.description(in_fd).map_err(fd_error)?;
                    let Target::Pipe(p_in) = &d_in.object else {
                        return Err(-22);
                    };
                    match p_in.peek(&mut buf[..want]) {
                        Ok(n) => n,
                        Err(Error::WouldBlock) if copied > 0 => break,
                        Err(Error::WouldBlock) => return Err(-11),
                        Err(_) => return Err(-9),
                    }
                };
                if got == 0 {
                    break;
                }
                let wrote = filesystem
                    .write_at(&dst, out_pos + copied as u64, &buf[..got])
                    .map_err(fs_error)?;
                {
                    let d_in = self.table.description(in_fd).map_err(fd_error)?;
                    if let Target::Pipe(p_in) = &d_in.object {
                        let _ = p_in.discard(wrote);
                    }
                }
                copied += wrote;
                if wrote < got {
                    break;
                }
            }
            if copied > 0 {
                let end = out_pos + copied as u64;
                if off_out_ptr == 0 {
                    self.table.description(out_fd).map_err(fd_error)?.offset = end;
                } else {
                    space
                        .copy_to_user(off_out_ptr, &end.to_le_bytes())
                        .map_err(|_| -14)?;
                }
            }
            Ok(copied)
        } else {
            let src = in_node.expect("regular src");
            let avail = if src.memory_device().is_some() {
                limit
            } else {
                let size = filesystem.metadata(&src).map_err(fs_error)?.1.size;
                (limit as u64).min(size.saturating_sub(in_pos)) as usize
            };
            while copied < avail {
                let want = (avail - copied).min(buf.len());
                let got = filesystem
                    .read_at(&src, in_pos + copied as u64, &mut buf[..want])
                    .map_err(fs_error)?;
                if got == 0 {
                    break;
                }
                let wrote = {
                    let d_out = self.table.description(out_fd).map_err(fd_error)?;
                    let Target::Pipe(p_out) = &d_out.object else {
                        return Err(-22);
                    };
                    match p_out.write(&buf[..got], false) {
                        Ok(n) => n,
                        Err(Error::WouldBlock) if copied > 0 => break,
                        Err(Error::WouldBlock) => return Err(-11),
                        Err(Error::BrokenPipe) => return Err(-32),
                        Err(_) => return Err(-9),
                    }
                };
                copied += wrote;
                if wrote < got {
                    break;
                }
            }
            if copied > 0 {
                let end = in_pos + copied as u64;
                if off_in_ptr == 0 {
                    self.table.description(in_fd).map_err(fd_error)?.offset = end;
                } else {
                    space
                        .copy_to_user(off_in_ptr, &end.to_le_bytes())
                        .map_err(|_| -14)?;
                }
            }
            Ok(copied)
        }
    }

    fn tee(&self, [in_fd, out_fd, len, flags, ..]: [usize; 6]) -> Result<usize, i64> {
        use gensokyo::pipe::Error;
        let flags = flags as u32;
        if flags & !SPLICE_F_VALID != 0 {
            return Err(-22);
        }
        let in_fd = in_fd as i32 as usize;
        let out_fd = out_fd as i32 as usize;
        let in_inode = {
            let d_in = self.table.description(in_fd).map_err(fd_error)?;
            let Target::Pipe(p_in) = &d_in.object else {
                return Err(-22);
            };
            if !p_in.is_reader() {
                return Err(-22);
            }
            p_in.inode()
        };
        let out_inode = {
            let d_out = self.table.description(out_fd).map_err(fd_error)?;
            let Target::Pipe(p_out) = &d_out.object else {
                return Err(-22);
            };
            if !p_out.is_writer() {
                return Err(-22);
            }
            p_out.inode()
        };
        if in_inode == out_inode {
            return Err(-22);
        }
        if len == 0 {
            return Ok(0);
        }
        let want = len.min(MAX_RW_COUNT).min(gensokyo::pipe::CAPACITY);
        let mut temp = Vec::new();
        temp.try_reserve_exact(want.min(PAGE_SIZE))
            .map_err(|_| -12)?;
        temp.resize(want.min(PAGE_SIZE), 0);
        let got = {
            let d_in = self.table.description(in_fd).map_err(fd_error)?;
            let Target::Pipe(p_in) = &d_in.object else {
                return Err(-22);
            };
            match p_in.peek(&mut temp) {
                Ok(n) => n,
                Err(Error::WouldBlock) => return Err(-11),
                Err(_) => return Err(-9),
            }
        };
        if got == 0 {
            return Ok(0);
        }
        let d_out = self.table.description(out_fd).map_err(fd_error)?;
        let Target::Pipe(p_out) = &d_out.object else {
            return Err(-22);
        };
        match p_out.write(&temp[..got], false) {
            Ok(n) => Ok(n),
            Err(Error::WouldBlock) => Err(-11),
            Err(Error::BrokenPipe) => Err(-32),
            Err(_) => Err(-9),
        }
    }

    fn vmsplice(
        &self,
        space: &mut UserAddressSpace<'_, '_>,
        [fd, iov_ptr, nr_segs, flags, ..]: [usize; 6],
    ) -> Result<usize, i64> {
        use gensokyo::pipe::Error;
        let flags = flags as u32;
        if flags & !SPLICE_F_VALID != 0 {
            return Err(-22);
        }
        if nr_segs > 1024 {
            return Err(-22);
        }
        let fd = fd as i32 as usize;
        let (is_reader, is_writer) = {
            let d = self.table.description(fd).map_err(fd_error)?;
            let Target::Pipe(p) = &d.object else {
                return Err(-9);
            };
            (p.is_reader(), p.is_writer())
        };
        if nr_segs == 0 {
            return Ok(0);
        }
        let (iovs, _) = Self::snapshot_iovecs(space, iov_ptr, nr_segs)?;
        let mut total = 0usize;
        let mut buf = [0u8; PAGE_SIZE];
        if is_writer {
            for &(base, len) in iovs.as_slice() {
                if len == 0 {
                    continue;
                }
                let mut done = 0usize;
                while done < len && total < MAX_RW_COUNT {
                    let chunk = (len - done).min(buf.len()).min(MAX_RW_COUNT - total);
                    space
                        .copy_from_user(base + done, &mut buf[..chunk])
                        .map_err(|_| if total > 0 { 0i64 } else { -14i64 })
                        .or_else(|e| if e == 0 { Ok(()) } else { Err(e) })?;
                    let d = self.table.description(fd).map_err(fd_error)?;
                    let Target::Pipe(p) = &d.object else {
                        return Err(-9);
                    };
                    match p.write(&buf[..chunk], false) {
                        Ok(n) => {
                            done += n;
                            total += n;
                            if n < chunk {
                                return Ok(total);
                            }
                        }
                        Err(Error::WouldBlock) if total > 0 => return Ok(total),
                        Err(Error::WouldBlock) => return Err(-11),
                        Err(Error::BrokenPipe) => return Err(-32),
                        Err(_) => return Err(-9),
                    }
                }
            }
            Ok(total)
        } else if is_reader {
            for &(base, len) in iovs.as_slice() {
                if len == 0 {
                    continue;
                }
                let mut done = 0usize;
                while done < len && total < MAX_RW_COUNT {
                    let chunk = (len - done).min(buf.len()).min(MAX_RW_COUNT - total);
                    let got = {
                        let d = self.table.description(fd).map_err(fd_error)?;
                        let Target::Pipe(p) = &d.object else {
                            return Err(-9);
                        };
                        match p.peek(&mut buf[..chunk]) {
                            Ok(n) => n,
                            Err(Error::WouldBlock) if total > 0 => return Ok(total),
                            Err(Error::WouldBlock) => return Err(-11),
                            Err(_) => return Err(-9),
                        }
                    };
                    if got == 0 {
                        return Ok(total);
                    }
                    space
                        .copy_to_user(base + done, &buf[..got])
                        .map_err(|_| -14)?;
                    let d = self.table.description(fd).map_err(fd_error)?;
                    if let Target::Pipe(p) = &d.object {
                        let _ = p.discard(got);
                    }
                    done += got;
                    total += got;
                    if got < chunk {
                        return Ok(total);
                    }
                }
            }
            Ok(total)
        } else {
            Err(-9)
        }
    }

    fn copy_file_range(
        &self,
        fs: &mut Option<&mut dyn FileSystem>,
        space: &mut UserAddressSpace<'_, '_>,
        [in_fd, off_in_ptr, out_fd, off_out_ptr, len, flags]: [usize; 6],
    ) -> Result<usize, i64> {
        if flags != 0 {
            return Err(-22);
        }
        let in_fd = in_fd as i32 as usize;
        let out_fd = out_fd as i32 as usize;
        let (src, src_default) = {
            let d = self.table.description(in_fd).map_err(fd_error)?;
            if d.status_flags & 3 == 1 {
                return Err(-9);
            }
            match &d.object {
                Target::Node { node, .. } if node.is_directory() => return Err(-21),
                Target::Node { node, .. } if node.is_regular() => (node.clone(), d.offset),
                _ => return Err(-22),
            }
        };
        let (dst, dst_default) = {
            let d = self.table.description(out_fd).map_err(fd_error)?;
            if d.status_flags & 3 == 0 {
                return Err(-9);
            }
            if d.status_flags & 0x400 != 0 {
                return Err(-9);
            }
            match &d.object {
                Target::Node { node, .. } if node.is_directory() => return Err(-21),
                Target::Node { node, .. } if node.is_regular() => (node.clone(), d.offset),
                _ => return Err(-22),
            }
        };
        let read_off =
            |ptr: usize, def: u64, space: &mut UserAddressSpace<'_, '_>| -> Result<u64, i64> {
                if ptr == 0 {
                    Ok(def)
                } else {
                    let mut raw = [0u8; 8];
                    space.copy_from_user(ptr, &mut raw).map_err(|_| -14)?;
                    space.check_writable(ptr, 8).map_err(|_| -14)?;
                    u64::try_from(i64::from_le_bytes(raw)).map_err(|_| -22)
                }
            };
        let in_pos = read_off(off_in_ptr, src_default, space)?;
        let out_pos = read_off(off_out_ptr, dst_default, space)?;
        if len == 0 {
            return Ok(0);
        }
        let filesystem = fs.as_deref_mut().ok_or(-19)?;
        let src_meta = filesystem.metadata(&src).map_err(fs_error)?;
        let dst_meta = filesystem.metadata(&dst).map_err(fs_error)?;
        if src_meta.0 == dst_meta.0 && src_meta.1.inode == dst_meta.1.inode {
            let end_in = in_pos.saturating_add(len as u64);
            let end_out = out_pos.saturating_add(len as u64);
            if in_pos < end_out && out_pos < end_in {
                return Err(-22);
            }
        }
        let limit =
            (len.min(MAX_RW_COUNT) as u64).min(src_meta.1.size.saturating_sub(in_pos)) as usize;
        let mut buf = [0u8; PAGE_SIZE];
        let mut copied = 0usize;
        while copied < limit {
            let chunk = (limit - copied).min(buf.len());
            let got = filesystem
                .read_at(&src, in_pos + copied as u64, &mut buf[..chunk])
                .map_err(fs_error)?;
            if got == 0 {
                break;
            }
            let wrote = filesystem
                .write_at(&dst, out_pos + copied as u64, &buf[..got])
                .map_err(fs_error)?;
            copied += wrote;
            if wrote < got {
                break;
            }
        }
        if copied > 0 {
            if let Ok((seconds, nanoseconds)) = crate::wall_clock::now() {
                let now = metadata::Timestamp {
                    seconds,
                    nanoseconds: nanoseconds as u32,
                };
                let _ = filesystem.set_times(&dst, [None, Some(now)], now);
            }
            let new_in = in_pos + copied as u64;
            let new_out = out_pos + copied as u64;
            if off_in_ptr == 0 {
                self.table.description(in_fd).map_err(fd_error)?.offset = new_in;
            } else {
                space
                    .copy_to_user(off_in_ptr, &new_in.to_le_bytes())
                    .map_err(|_| -14)?;
            }
            if off_out_ptr == 0 {
                self.table.description(out_fd).map_err(fd_error)?.offset = new_out;
            } else {
                space
                    .copy_to_user(off_out_ptr, &new_out.to_le_bytes())
                    .map_err(|_| -14)?;
            }
        }
        Ok(copied)
    }

    fn memfd_create(
        &mut self,
        pool: &'a fd::OpenFiles<Target>,
        fs: &mut Option<&mut dyn FileSystem>,
        space: &mut UserAddressSpace<'_, '_>,
        [name_ptr, flags, ..]: [usize; 6],
        nofile: usize,
    ) -> Result<i64, i64> {
        use core::sync::atomic::{AtomicUsize, Ordering};
        static NEXT_MEMFD: AtomicUsize = AtomicUsize::new(1);
        const MFD_CLOEXEC: u32 = 1;
        const MFD_ALLOW_SEALING: u32 = 2;
        const MFD_NOEXEC_SEAL: u32 = 8;
        const MFD_EXEC: u32 = 16;
        let flags = flags as u32;
        if flags & !(MFD_CLOEXEC | MFD_ALLOW_SEALING | MFD_NOEXEC_SEAL | MFD_EXEC) != 0 {
            return Err(-22);
        }
        if flags & MFD_NOEXEC_SEAL != 0 && flags & MFD_EXEC != 0 {
            return Err(-22);
        }
        if name_ptr == 0 {
            return Err(-14);
        }
        let name = self.read_user_path(space, name_ptr)?;
        if name.len() > 249 {
            return Err(-22);
        }
        self.table
            .check_open_capacity_limited(pool, nofile)
            .map_err(fd_error)?;
        let filesystem = fs.as_deref_mut().ok_or(-19)?;
        if filesystem.lookup(b"/tmp").is_err() {
            let _ = filesystem.create(b"/tmp", Kind::Directory, 0o1777);
        }
        let id = NEXT_MEMFD.fetch_add(1, Ordering::Relaxed);
        let mut tmp_path = Vec::new();
        tmp_path.try_reserve_exact(32).map_err(|_| -12)?;
        tmp_path.extend_from_slice(b"/tmp/.memfd-");
        let mut digits = [0u8; 20];
        let mut n = id;
        let mut d = 0;
        loop {
            digits[d] = b'0' + (n % 10) as u8;
            d += 1;
            n /= 10;
            if n == 0 {
                break;
            }
        }
        for b in digits[..d].iter().rev() {
            tmp_path.push(*b);
        }
        let mode = if flags & MFD_NOEXEC_SEAL != 0 {
            0o666
        } else {
            0o777
        };
        let node = filesystem
            .create(&tmp_path, Kind::File, mode)
            .map_err(fs_error)?;
        let _ = filesystem.remove(&tmp_path, Kind::File);
        let (_, meta) = filesystem.metadata(&node).map_err(fs_error)?;
        let initial_seals = if flags & MFD_ALLOW_SEALING != 0 {
            0
        } else {
            F_SEAL_SEAL
        };
        {
            let mut seals = self.shared.memfd_seals.borrow_mut();
            seals.try_reserve(1).map_err(|_| -12)?;
            seals.push((meta.inode, initial_seals));
        }
        let mut display = Vec::new();
        display.try_reserve_exact(8 + name.len()).map_err(|_| -12)?;
        display.extend_from_slice(b"/memfd:");
        display.extend_from_slice(&name);
        let fd = self
            .table
            .open_limited(
                pool,
                Target::Node {
                    node,
                    path: NodePath::Owned(display),
                },
                2, // O_RDWR
                flags & MFD_CLOEXEC != 0,
                nofile,
            )
            .map_err(fd_error)?;
        Ok(fd as i64)
    }

    fn openat2(
        &mut self,
        pool: &'a fd::OpenFiles<Target>,
        fs: &mut Option<&mut dyn FileSystem>,
        space: &mut UserAddressSpace<'_, '_>,
        [dirfd, pathname, how_ptr, size, ..]: [usize; 6],
        nofile: usize,
    ) -> Result<i64, i64> {
        const OPEN_HOW_SIZE: usize = 24;
        const RESOLVE_VALID: u64 = 0x01 | 0x02 | 0x04 | 0x08 | 0x10 | 0x20;
        if size < OPEN_HOW_SIZE {
            return Err(-22);
        }
        if size > PAGE_SIZE {
            return Err(-7); // E2BIG
        }
        if how_ptr == 0 {
            return Err(-14);
        }
        let mut raw = [0u8; OPEN_HOW_SIZE];
        space.copy_from_user(how_ptr, &mut raw).map_err(|_| -14)?;
        if size > OPEN_HOW_SIZE {
            let mut extra = [0u8; 64];
            let mut off = OPEN_HOW_SIZE;
            while off < size {
                let chunk = (size - off).min(extra.len());
                space
                    .copy_from_user(how_ptr + off, &mut extra[..chunk])
                    .map_err(|_| -14)?;
                if extra[..chunk].iter().any(|&b| b != 0) {
                    return Err(-7); // E2BIG
                }
                off += chunk;
            }
        }
        let flags = u64::from_le_bytes(raw[0..8].try_into().unwrap());
        let mode = u64::from_le_bytes(raw[8..16].try_into().unwrap());
        let resolve = u64::from_le_bytes(raw[16..24].try_into().unwrap());
        if resolve & !RESOLVE_VALID != 0 {
            return Err(-22);
        }
        // Linux openat2: mode must be 0 unless O_CREAT(0x40) or O_TMPFILE(0x410000).
        if flags & 0x40 == 0 && mode != 0 {
            return Err(-22);
        }
        if mode & !0o7777 != 0 {
            return Err(-22);
        }
        if resolve != 0 {
            let raw_path = self.read_user_path(space, pathname)?;
            let dirfd_i = dirfd as u32 as i32;
            // RESOLVE_BENEATH (0x08): reject absolute paths or `..` escaping dirfd.
            if resolve & 0x08 != 0 {
                if raw_path.starts_with(b"/") {
                    return Err(-18); // EXDEV
                }
                let mut depth: isize = 0;
                for seg in raw_path.split(|&b| b == b'/') {
                    match seg {
                        b"" | b"." => {}
                        b".." => {
                            depth -= 1;
                            if depth < 0 {
                                return Err(-18);
                            }
                        }
                        _ => depth += 1,
                    }
                }
            }
            let path = self.resolve_path(fs, raw_path, dirfd_i)?;
            let canon = Self::canonical(&path)?;
            // RESOLVE_NO_MAGICLINKS (0x02): reject /proc/*/fd/* or /proc/self/fd/* magic links.
            if resolve & 0x02 != 0
                && (canon.starts_with(b"/proc/self/fd/")
                    || canon.starts_with(b"/proc/self/exe")
                    || (canon.starts_with(b"/proc/") && canon.windows(4).any(|w| w == b"/fd/")))
            {
                return Err(-40); // ELOOP
            }
            // RESOLVE_NO_SYMLINKS (0x04): reject if any path component or final target is a symlink.
            if resolve & 0x04 != 0 {
                if let Some(filesystem) = fs.as_deref_mut() {
                    if let Ok(node) = filesystem.lookup_nofollow(&path) {
                        if node.is_symlink() {
                            return Err(-40); // ELOOP
                        }
                    }
                }
            }
            // RESOLVE_NO_XDEV (0x01): reject crossing mount boundaries from dirfd.
            if resolve & 0x01 != 0 {
                let base_path = if dirfd_i == AT_FDCWD {
                    self.cwd.clone()
                } else {
                    let desc = self.table.description(dirfd_i as usize).map_err(fd_error)?;
                    match &desc.object {
                        Target::Node { path, .. } => path.to_vec(),
                        _ => return Err(-20),
                    }
                };
                if let Some(filesystem) = fs.as_deref() {
                    if filesystem.mount_id(&base_path) != filesystem.mount_id(&path) {
                        return Err(-18); // EXDEV
                    }
                }
            }
        }
        let req = crate::syscall::FileRequest {
            number: 56,
            args: [dirfd, pathname, flags as usize, mode as usize, 0, 0],
        };
        self.dispatch_inner(pool, fs, space, req, nofile)
    }

    fn xattr_dispatch(
        &self,
        fs: &mut Option<&mut dyn FileSystem>,
        space: &mut UserAddressSpace<'_, '_>,
        request: crate::syscall::FileRequest,
    ) -> Result<i64, i64> {
        use crate::syscall::{
            SYS_FGETXATTR, SYS_FLISTXATTR, SYS_FREMOVEXATTR, SYS_FSETXATTR, SYS_GETXATTR,
            SYS_LGETXATTR, SYS_LISTXATTR, SYS_LLISTXATTR, SYS_LREMOVEXATTR, SYS_LSETXATTR,
            SYS_REMOVEXATTR, SYS_SETXATTR,
        };
        const XATTR_CREATE: u32 = 1;
        const XATTR_REPLACE: u32 = 2;
        const XATTR_NAME_MAX: usize = 255;
        const XATTR_SIZE_MAX: usize = 65536;
        let a = request.args;
        let (dev, ino, is_reg_or_dir) = match request.number {
            SYS_FSETXATTR | SYS_FGETXATTR | SYS_FLISTXATTR | SYS_FREMOVEXATTR => {
                let fd = a[0] as u32 as i32;
                if fd < 0 {
                    return Err(-9);
                }
                let desc = self.table.description(fd as usize).map_err(fd_error)?;
                let Target::Node { node, .. } = &desc.object else {
                    return Err(-95);
                };
                let filesystem = fs.as_deref_mut().ok_or(-19)?;
                let (dev, mut meta) = filesystem.metadata(node).map_err(fs_error)?;
                self.apply_mknod_special(dev, &mut meta);
                let ok = (node.is_regular() || node.is_directory())
                    && matches!(meta.mode & 0o170000, 0 | 0o100000 | 0o040000);
                (dev, meta.inode, ok)
            }
            SYS_LSETXATTR | SYS_LGETXATTR | SYS_LLISTXATTR | SYS_LREMOVEXATTR => {
                let path = self.path(fs, space, a[0], AT_FDCWD)?;
                let filesystem = fs.as_deref_mut().ok_or(-19)?;
                let node = filesystem.lookup_nofollow(&path).map_err(fs_error)?;
                let (dev, mut meta) = filesystem.metadata(&node).map_err(fs_error)?;
                self.apply_mknod_special(dev, &mut meta);
                let ok = (node.is_regular() || node.is_directory())
                    && matches!(meta.mode & 0o170000, 0 | 0o100000 | 0o040000);
                (dev, meta.inode, ok)
            }
            _ => {
                let path = self.path(fs, space, a[0], AT_FDCWD)?;
                let filesystem = fs.as_deref_mut().ok_or(-19)?;
                let node = filesystem.lookup(&path).map_err(fs_error)?;
                let (dev, mut meta) = filesystem.metadata(&node).map_err(fs_error)?;
                self.apply_mknod_special(dev, &mut meta);
                let ok = (node.is_regular() || node.is_directory())
                    && matches!(meta.mode & 0o170000, 0 | 0o100000 | 0o040000);
                (dev, meta.inode, ok)
            }
        };
        let key = (dev, ino);
        let read_xattr_name =
            |space: &mut UserAddressSpace<'_, '_>, ptr: usize| -> Result<Vec<u8>, i64> {
                if ptr == 0 {
                    return Err(-14);
                }
                let name = self.read_user_path(space, ptr)?;
                if name.is_empty() {
                    return Err(-34); // ERANGE
                }
                if name.len() > XATTR_NAME_MAX {
                    return Err(-34);
                }
                if name.starts_with(b"user.") {
                    if !is_reg_or_dir {
                        // Linux fs/xattr.c xattr_permission(): user.* on non-regular/non-dir
                        // returns -ENODATA on get and -EPERM on set/remove.
                        if matches!(request.number, SYS_GETXATTR | SYS_LGETXATTR | SYS_FGETXATTR) {
                            return Err(-61);
                        }
                        return Err(-1);
                    }
                } else if name.starts_with(b"trusted.") {
                    if self.cred.fsuid != 0 {
                        return Err(-1);
                    }
                } else if !(name.starts_with(b"security.") || name.starts_with(b"system.")) {
                    return Err(-95); // EOPNOTSUPP
                }
                Ok(name)
            };
        match request.number {
            SYS_SETXATTR | SYS_LSETXATTR | SYS_FSETXATTR => {
                let name = read_xattr_name(space, a[1])?;
                let val_ptr = a[2];
                let size = a[3];
                let flags = a[4] as u32;
                if flags & !(XATTR_CREATE | XATTR_REPLACE) != 0 {
                    return Err(-22);
                }
                if size > XATTR_SIZE_MAX {
                    return Err(-7); // E2BIG
                }
                let mut val = Vec::new();
                if size > 0 {
                    if val_ptr == 0 {
                        return Err(-14);
                    }
                    val.try_reserve_exact(size).map_err(|_| -12)?;
                    val.resize(size, 0);
                    space.copy_from_user(val_ptr, &mut val).map_err(|_| -14)?;
                }
                let mut table = self.shared.xattrs.borrow_mut();
                if let Some(slot) = table.iter_mut().find(|(k, n, _)| *k == key && *n == name) {
                    if flags & XATTR_CREATE != 0 {
                        return Err(-17); // EEXIST
                    }
                    slot.2 = val;
                } else {
                    if flags & XATTR_REPLACE != 0 {
                        return Err(-61); // ENODATA
                    }
                    table.try_reserve(1).map_err(|_| -12)?;
                    table.push((key, name, val));
                }
                Ok(0)
            }
            SYS_GETXATTR | SYS_LGETXATTR | SYS_FGETXATTR => {
                let name = read_xattr_name(space, a[1])?;
                let val_ptr = a[2];
                let size = a[3];
                let table = self.shared.xattrs.borrow();
                let Some((_, _, val)) = table.iter().find(|(k, n, _)| *k == key && *n == name)
                else {
                    return Err(-61); // ENODATA
                };
                if size == 0 {
                    return Ok(val.len() as i64);
                }
                if size < val.len() {
                    return Err(-34); // ERANGE
                }
                if val_ptr == 0 {
                    return Err(-14);
                }
                if !val.is_empty() {
                    space.copy_to_user(val_ptr, val).map_err(|_| -14)?;
                }
                Ok(val.len() as i64)
            }
            SYS_LISTXATTR | SYS_LLISTXATTR | SYS_FLISTXATTR => {
                let list_ptr = a[1];
                let size = a[2];
                let table = self.shared.xattrs.borrow();
                let mut total = 0usize;
                for (k, n, _) in table.iter() {
                    if *k == key {
                        if n.starts_with(b"trusted.") && self.cred.fsuid != 0 {
                            continue;
                        }
                        total += n.len() + 1;
                    }
                }
                if size == 0 {
                    return Ok(total as i64);
                }
                if size < total {
                    return Err(-34); // ERANGE
                }
                if total > 0 {
                    if list_ptr == 0 {
                        return Err(-14);
                    }
                    let mut out = Vec::new();
                    out.try_reserve_exact(total).map_err(|_| -12)?;
                    for (k, n, _) in table.iter() {
                        if *k == key {
                            if n.starts_with(b"trusted.") && self.cred.fsuid != 0 {
                                continue;
                            }
                            out.extend_from_slice(n);
                            out.push(0);
                        }
                    }
                    space.copy_to_user(list_ptr, &out).map_err(|_| -14)?;
                }
                Ok(total as i64)
            }
            SYS_REMOVEXATTR | SYS_LREMOVEXATTR | SYS_FREMOVEXATTR => {
                let name = read_xattr_name(space, a[1])?;
                let mut table = self.shared.xattrs.borrow_mut();
                let Some(pos) = table.iter().position(|(k, n, _)| *k == key && *n == name) else {
                    return Err(-61); // ENODATA
                };
                table.swap_remove(pos);
                Ok(0)
            }
            _ => Err(-38),
        }
    }

    fn signalfd4(
        &mut self,
        pool: &'a fd::OpenFiles<Target>,
        space: &mut UserAddressSpace<'_, '_>,
        [fd, mask_ptr, sizemask, flags, ..]: [usize; 6],
        nofile: usize,
    ) -> Result<i64, i64> {
        const SFD_NONBLOCK: u32 = 0x800;
        const SFD_CLOEXEC: u32 = 0x80000;
        let flags = flags as u32;
        if flags & !(SFD_NONBLOCK | SFD_CLOEXEC) != 0 {
            return Err(-22);
        }
        if sizemask != 8 {
            return Err(-22);
        }
        if mask_ptr == 0 {
            return Err(-14);
        }
        let mut raw = [0u8; 8];
        space.copy_from_user(mask_ptr, &mut raw).map_err(|_| -14)?;
        let unmaskable = (1u64 << 8) | (1u64 << 18); // SIGKILL | SIGSTOP
        let mask = u64::from_le_bytes(raw) & !unmaskable;
        let fd = fd as u32 as i32;
        if fd == -1 {
            let cell = Rc::try_new(core::cell::Cell::new(mask)).map_err(|_| -12i64)?;
            self.table
                .open_limited(
                    pool,
                    Target::SignalFd(cell),
                    flags & SFD_NONBLOCK,
                    flags & SFD_CLOEXEC != 0,
                    nofile,
                )
                .map(|id| id as i64)
                .map_err(fd_error)
        } else {
            if fd < 0 {
                return Err(-9);
            }
            let desc = self.table.description(fd as usize).map_err(fd_error)?;
            let Target::SignalFd(cell) = &desc.object else {
                return Err(-22);
            };
            cell.set(mask);
            Ok(i64::from(fd))
        }
    }

    fn mq_dispatch(
        &mut self,
        pool: &'a fd::OpenFiles<Target>,
        space: &mut UserAddressSpace<'_, '_>,
        request: crate::syscall::FileRequest,
        nofile: usize,
    ) -> FileOutcome {
        use crate::syscall::{
            SYS_MQ_GETSETATTR, SYS_MQ_NOTIFY, SYS_MQ_OPEN, SYS_MQ_TIMEDRECEIVE, SYS_MQ_TIMEDSEND,
            SYS_MQ_UNLINK,
        };
        use gensokyo::mqueue::{MqAttr, MQ_ATTR_BYTES};
        let a = request.args;
        match request.number {
            SYS_MQ_OPEN => {
                let res = (|| -> Result<i64, i64> {
                    let oflag = a[1] as u32;
                    if oflag & 3 == 3 {
                        return Err(-22);
                    }
                    let name = self.read_user_path(space, a[0])?;
                    let attr = if oflag & 0x40 != 0 && a[3] != 0 {
                        let mut raw = [0u8; MQ_ATTR_BYTES];
                        space.copy_from_user(a[3], &mut raw).map_err(|_| -14)?;
                        Some(MqAttr::from_bytes(&raw))
                    } else {
                        None
                    };
                    self.table
                        .check_open_capacity_limited(pool, nofile)
                        .map_err(fd_error)?;
                    let mq = self.shared.mqueues.borrow_mut().open_with_uid(
                        &name,
                        oflag,
                        attr,
                        self.cred.euid,
                        (a[2] as u32) & 0o777 & !self.umask,
                    )?;
                    let status = (oflag & 3) | (oflag & 0x800);
                    self.table
                        .open_limited(pool, Target::Mqueue(mq), status, true, nofile)
                        .map(|id| id as i64)
                        .map_err(fd_error)
                })();
                FileOutcome::Return(res.unwrap_or_else(|e| e))
            }
            SYS_MQ_UNLINK => {
                let res = (|| -> Result<i64, i64> {
                    let name = self.read_user_path(space, a[0])?;
                    self.shared
                        .mqueues
                        .borrow_mut()
                        .unlink_with_uid(&name, self.cred.euid)?;
                    Ok(0)
                })();
                FileOutcome::Return(res.unwrap_or_else(|e| e))
            }
            SYS_MQ_TIMEDSEND => {
                let fd = a[0] as u32 as i32;
                let msg_ptr = a[1];
                let msg_len = a[2];
                let prio = a[3] as u32;
                let ts_ptr = a[4];
                if fd < 0 {
                    return FileOutcome::Return(-9);
                }
                let (mq, nonblock) = match self.table.description(fd as usize).map_err(fd_error) {
                    Ok(d) => {
                        if d.status_flags & 3 == 0 {
                            return FileOutcome::Return(-9);
                        }
                        let Target::Mqueue(mq) = &d.object else {
                            return FileOutcome::Return(-9);
                        };
                        (mq.clone(), d.status_flags & 0x800 != 0)
                    }
                    Err(e) => return FileOutcome::Return(e),
                };
                if msg_len > gensokyo::mqueue::HARD_MSGSIZE as usize {
                    return FileOutcome::Return(-90);
                }
                let mut data = Vec::new();
                if msg_len > 0 {
                    if msg_ptr == 0 {
                        return FileOutcome::Return(-14);
                    }
                    if data.try_reserve_exact(msg_len).is_err() {
                        return FileOutcome::Return(-12);
                    }
                    data.resize(msg_len, 0);
                    if space.copy_from_user(msg_ptr, &mut data).is_err() {
                        return FileOutcome::Return(-14);
                    }
                }
                let deadline = if ts_ptr != 0 {
                    let mut raw = [0u8; 16];
                    if space.copy_from_user(ts_ptr, &mut raw).is_err() {
                        return FileOutcome::Return(-14);
                    }
                    let sec = i64::from_le_bytes(raw[0..8].try_into().unwrap());
                    let nsec = i64::from_le_bytes(raw[8..16].try_into().unwrap());
                    let Ok(ts) = gensokyo::time::Timespec::new(sec, nsec) else {
                        return FileOutcome::Return(-22);
                    };
                    let Ok(clock) = crate::arch::time::CLOCK.timebase() else {
                        return FileOutcome::Return(-95);
                    };
                    match crate::wall_clock::absolute_deadline(clock, &ts) {
                        Ok(d) => Some(d),
                        Err(_) => return FileOutcome::Return(-22),
                    }
                } else {
                    None
                };
                let send_res = mq.borrow_mut().send(&data, prio);
                match send_res {
                    Ok(_) => FileOutcome::Return(0),
                    Err(-11) if nonblock => FileOutcome::Return(-11),
                    Err(-11) => {
                        if let Some(d) = deadline {
                            if crate::arch::time::ticks() >= d {
                                return FileOutcome::Return(-110); // ETIMEDOUT
                            }
                        }
                        FileOutcome::Wait(deadline)
                    }
                    Err(e) => FileOutcome::Return(e),
                }
            }
            SYS_MQ_TIMEDRECEIVE => {
                let fd = a[0] as u32 as i32;
                let msg_ptr = a[1];
                let msg_len = a[2];
                let prio_ptr = a[3];
                let ts_ptr = a[4];
                if fd < 0 {
                    return FileOutcome::Return(-9);
                }
                let (mq, nonblock) = match self.table.description(fd as usize).map_err(fd_error) {
                    Ok(d) => {
                        if d.status_flags & 3 == 1 {
                            return FileOutcome::Return(-9);
                        }
                        let Target::Mqueue(mq) = &d.object else {
                            return FileOutcome::Return(-9);
                        };
                        (mq.clone(), d.status_flags & 0x800 != 0)
                    }
                    Err(e) => return FileOutcome::Return(e),
                };
                let deadline = if ts_ptr != 0 {
                    let mut raw = [0u8; 16];
                    if space.copy_from_user(ts_ptr, &mut raw).is_err() {
                        return FileOutcome::Return(-14);
                    }
                    let sec = i64::from_le_bytes(raw[0..8].try_into().unwrap());
                    let nsec = i64::from_le_bytes(raw[8..16].try_into().unwrap());
                    let Ok(ts) = gensokyo::time::Timespec::new(sec, nsec) else {
                        return FileOutcome::Return(-22);
                    };
                    let Ok(clock) = crate::arch::time::CLOCK.timebase() else {
                        return FileOutcome::Return(-95);
                    };
                    match crate::wall_clock::absolute_deadline(clock, &ts) {
                        Ok(d) => Some(d),
                        Err(_) => return FileOutcome::Return(-22),
                    }
                } else {
                    None
                };
                if msg_len > 0 && space.check_writable(msg_ptr, msg_len).is_err() {
                    return FileOutcome::Return(-14);
                }
                if prio_ptr != 0 && space.check_writable(prio_ptr, 4).is_err() {
                    return FileOutcome::Return(-14);
                }
                let recv_res = mq.borrow_mut().receive(msg_len);
                match recv_res {
                    Ok(msg) => {
                        if !msg.data.is_empty() && space.copy_to_user(msg_ptr, &msg.data).is_err() {
                            return FileOutcome::Return(-14);
                        }
                        if prio_ptr != 0
                            && space
                                .copy_to_user(prio_ptr, &msg.prio.to_le_bytes())
                                .is_err()
                        {
                            return FileOutcome::Return(-14);
                        }
                        FileOutcome::Return(msg.data.len() as i64)
                    }
                    Err(-11) if nonblock => FileOutcome::Return(-11),
                    Err(-11) => {
                        if let Some(d) = deadline {
                            if crate::arch::time::ticks() >= d {
                                return FileOutcome::Return(-110);
                            }
                        }
                        FileOutcome::Wait(deadline)
                    }
                    Err(e) => FileOutcome::Return(e),
                }
            }
            SYS_MQ_NOTIFY => {
                let res = (|| -> Result<i64, i64> {
                    let fd = a[0] as u32 as i32;
                    let sevp = a[1];
                    if fd < 0 {
                        return Err(-9);
                    }
                    let desc = self.table.description(fd as usize).map_err(fd_error)?;
                    let Target::Mqueue(mq) = &desc.object else {
                        return Err(-9);
                    };
                    let mut mq = mq.borrow_mut();
                    if sevp == 0 {
                        mq.notify_owner = None;
                        return Ok(0);
                    }
                    let mut raw = [0u8; 16];
                    space.copy_from_user(sevp, &mut raw).map_err(|_| -14)?;
                    let sig = i32::from_le_bytes([raw[8], raw[9], raw[10], raw[11]]);
                    let notify = i32::from_le_bytes([raw[12], raw[13], raw[14], raw[15]]);
                    let signo = match notify {
                        1 => 0u8, // SIGEV_NONE
                        0 => {
                            if !(1..=64).contains(&sig) {
                                return Err(-22);
                            }
                            sig as u8
                        }
                        _ => return Err(-22),
                    };
                    if mq.notify_owner.is_some() {
                        return Err(-16); // EBUSY
                    }
                    mq.notify_owner = Some((1, signo));
                    Ok(0)
                })();
                FileOutcome::Return(res.unwrap_or_else(|e| e))
            }
            SYS_MQ_GETSETATTR => {
                let res = (|| -> Result<i64, i64> {
                    let fd = a[0] as u32 as i32;
                    let new_ptr = a[1];
                    let old_ptr = a[2];
                    if fd < 0 {
                        return Err(-9);
                    }
                    let new_flags = if new_ptr != 0 {
                        let mut raw = [0u8; MQ_ATTR_BYTES];
                        space.copy_from_user(new_ptr, &mut raw).map_err(|_| -14)?;
                        let attr = MqAttr::from_bytes(&raw);
                        if attr.flags & !0x800 != 0 {
                            return Err(-22);
                        }
                        Some(attr.flags as u32)
                    } else {
                        None
                    };
                    let mut desc = self.table.description(fd as usize).map_err(fd_error)?;
                    let Target::Mqueue(mq) = &desc.object else {
                        return Err(-9);
                    };
                    let old = mq.borrow().attr(desc.status_flags & 0x800 != 0);
                    if let Some(nf) = new_flags {
                        desc.status_flags = (desc.status_flags & !0x800) | (nf & 0x800);
                    }
                    drop(desc);
                    if old_ptr != 0 {
                        space
                            .copy_to_user(old_ptr, &old.to_bytes())
                            .map_err(|_| -14)?;
                    }
                    Ok(0)
                })();
                FileOutcome::Return(res.unwrap_or_else(|e| e))
            }
            _ => FileOutcome::Return(-38),
        }
    }

    /// Explicit-position IO never changes the shared open description offset:
    /// no temporary seek/restore and no new descriptor. The caller is on the
    /// inactive kernel root, sole hart, and releases FD pool borrows before
    /// another handle operation. Backend callbacks never reenter the FD table.
    fn positioned_io(
        &mut self,
        fs: &mut Option<&mut dyn FileSystem>,
        space: &mut UserAddressSpace<'_, '_>,
        request: crate::syscall::FileRequest,
    ) -> Result<i64, i64> {
        let a = request.args;
        // Linux ksys_pread64/pwrite64 check negative pos before fd lookup.
        let offset = a[3] as i64;
        if offset < 0 {
            return Err(-22);
        }
        let write = request.number == 68;
        let node = {
            let d = self
                .table
                .description(a[0] as u32 as i32 as usize)
                .map_err(fd_error)?;
            match &d.object {
                Target::Node { node, .. } => {
                    if (write && d.status_flags & 3 == 0) || (!write && d.status_flags & 3 == 1) {
                        return Err(-9);
                    }
                    node.clone()
                }
                _ => return Err(-29), // Linux checks positioned capability before access mode on streams.
            }
        };
        if node.is_directory() {
            return Err(-21);
        }
        // Validate the requested range before the bounded transfer/EOF path,
        // matching Linux rw_verify_area's signed offset overflow refusal.
        if a[2] > isize::MAX as usize
            || (offset as u64)
                .checked_add(a[2] as u64)
                .is_none_or(|end| end > i64::MAX as u64)
        {
            return Err(-22);
        }
        if write {
            return self.write_file(fs, space, request, Some(offset as u64));
        }
        if let Some(kind) = node.memory_device() {
            return Self::read_memory_device(space, kind, &[(a[1], a[2])]).map(|n| n as i64);
        }
        if matches!(node, Node::Device(gensokyo::fs::vfs::DeviceKind::Loop0)) {
            return Self::read_memory_device(
                space,
                gensokyo::fs::vfs::DeviceKind::Zero,
                &[(a[1], a[2])],
            )
            .map(|n| n as i64);
        }
        let filesystem = fs.as_deref_mut().ok_or(-19)?;
        let size = filesystem.metadata(&node).map_err(fs_error)?.1.size;
        let want = a[2]
            .min(4096)
            .min(size.saturating_sub(offset as u64) as usize);
        if want == 0 {
            return Ok(0);
        }
        space.check_writable(a[1], want).map_err(|_| -14)?;
        let mut bytes = [0; 4096];
        let got = filesystem
            .read_at(&node, offset as u64, &mut bytes[..want])
            .map_err(fs_error)?;
        if got > want {
            return Err(-5);
        }
        space.copy_to_user(a[1], &bytes[..got]).map_err(|_| -14)?;
        Ok(got as i64)
    }

    fn for_each_iov(
        space: &mut UserAddressSpace<'_, '_>,
        table: usize,
        count: usize,
        mut on_entry: impl FnMut(usize, usize) -> Result<(), i64>,
    ) -> Result<usize, i64> {
        if count > 1024 {
            return Err(-22);
        }
        if count == 0 {
            return Ok(0);
        }
        space.check_readable(table, count * 16).map_err(|_| -14)?;
        let mut total = 0usize;
        for index in 0..count {
            let mut record = [0; 16];
            space
                .copy_from_user(table + index * 16, &mut record)
                .map_err(|_| -14)?;
            let address = u64::from_le_bytes(record[..8].try_into().unwrap()) as usize;
            let length = usize::try_from(u64::from_le_bytes(record[8..].try_into().unwrap()))
                .map_err(|_| -22)?;
            total = total
                .checked_add(length)
                .filter(|&n| n <= isize::MAX as usize)
                .ok_or(-22)?;
            on_entry(address, length)?;
        }
        Ok(total)
    }

    fn validate_iovecs(
        space: &mut UserAddressSpace<'_, '_>,
        table: usize,
        count: usize,
    ) -> Result<usize, i64> {
        Self::for_each_iov(space, table, count, |_, _| Ok(()))
    }

    fn snapshot_iovecs(
        space: &mut UserAddressSpace<'_, '_>,
        table: usize,
        count: usize,
    ) -> Result<(IovSnapshot, usize), i64> {
        if count > 1024 {
            return Err(-22);
        }
        if count == 0 {
            return Ok((IovSnapshot::empty(), 0));
        }
        if count <= FAST_IOV {
            let mut items = [(0, 0); FAST_IOV];
            let mut next = 0;
            let total = Self::for_each_iov(space, table, count, |address, length| {
                items[next] = (address, length);
                next += 1;
                Ok(())
            })?;
            Ok((IovSnapshot::Inline { len: next, items }, total))
        } else {
            // Check table readability before allocating so EFAULT keeps priority.
            space.check_readable(table, count * 16).map_err(|_| -14)?;
            let mut vectors = Vec::new();
            vectors.try_reserve_exact(count).map_err(|_| -12)?;
            let total = Self::for_each_iov(space, table, count, |address, length| {
                vectors.push((address, length));
                Ok(())
            })?;
            Ok((IovSnapshot::Heap(vectors), total))
        }
    }

    /// Check the ABI address range without touching its backing pages. Null
    /// reads and discard writes have no payload transfer even on unmapped RAM.
    fn device_buffer(address: usize, length: usize) -> Result<(), i64> {
        if length != 0 {
            validate_user_range(address, length).map_err(|_| -14)?;
        }
        Ok(())
    }

    /// Read at most one page, as for other descriptor reads. A copy crossing
    /// into a faulting page returns the already cleared prefix.
    fn read_memory_device(
        space: &mut UserAddressSpace<'_, '_>,
        kind: DeviceKind,
        vectors: &[(usize, usize)],
    ) -> Result<usize, i64> {
        for &(address, length) in vectors {
            if length > isize::MAX as usize {
                return Err(-22);
            }
            Self::device_buffer(address, length)?;
        }
        match kind {
            DeviceKind::Null => return Ok(0),
            DeviceKind::Zero | DeviceKind::Full => {}
            DeviceKind::Random | DeviceKind::Urandom => {
                use gensokyo::random_io::{Source, SourceError, MAX_READ};
                let mut copied = 0;
                let mut scratch = [0u8; MAX_READ];
                for &(address, length) in vectors {
                    let mut cursor = address;
                    let end = address + length.min(MAX_READ - copied);
                    while cursor < end {
                        let chunk = (PAGE_SIZE - cursor % PAGE_SIZE).min(end - cursor);
                        if space.check_writable(cursor, chunk).is_err() {
                            return if copied == 0 { Err(-14) } else { Ok(copied) };
                        }
                        if let Err(err) = crate::entropy::Stream.fill(&mut scratch[..chunk]) {
                            return if copied != 0 {
                                Ok(copied)
                            } else {
                                Err(match err {
                                    SourceError::Exhausted => -5,
                                    SourceError::Unseeded | SourceError::Busy => -11,
                                })
                            };
                        }
                        let ok = space.copy_to_user(cursor, &scratch[..chunk]).is_ok();
                        scratch[..chunk].fill(0);
                        if !ok {
                            return if copied == 0 { Err(-14) } else { Ok(copied) };
                        }
                        copied += chunk;
                        cursor += chunk;
                    }
                    if copied == MAX_READ {
                        break;
                    }
                }
                return Ok(copied);
            }
            _ => unreachable!("checked memory device"),
        }
        let mut copied = 0;
        for &(address, length) in vectors {
            let mut cursor = address;
            let end = address + length.min(PAGE_SIZE - copied);
            while cursor < end {
                let chunk = (PAGE_SIZE - cursor % PAGE_SIZE).min(end - cursor);
                if space.copy_to_user(cursor, &ZERO_PAGE[..chunk]).is_err() {
                    return if copied == 0 { Err(-14) } else { Ok(copied) };
                }
                copied += chunk;
                cursor += chunk;
            }
            if copied == PAGE_SIZE {
                break;
            }
        }
        Ok(copied)
    }

    fn read_node_chunk(
        filesystem: &mut dyn FileSystem,
        space: &mut UserAddressSpace<'_, '_>,
        node: &Node,
        position: u64,
        address: usize,
        bytes: &mut [u8],
    ) -> Result<usize, i64> {
        space
            .check_writable(address, bytes.len())
            .map_err(|_| -14)?;
        let got = filesystem
            .read_at(node, position, bytes)
            .map_err(fs_error)?;
        let bytes = bytes.get(..got).ok_or(-5)?;
        space.copy_to_user(address, bytes).map_err(|_| -14)?;
        Ok(got)
    }

    #[cold]
    fn read_node_chunk_buffered(
        filesystem: &mut dyn FileSystem,
        space: &mut UserAddressSpace<'_, '_>,
        node: &Node,
        position: u64,
        address: usize,
        length: usize,
    ) -> Result<usize, i64> {
        let mut buffer = [0u8; PAGE_SIZE];
        Self::read_node_chunk(
            filesystem,
            space,
            node,
            position,
            address,
            &mut buffer[..length],
        )
    }

    /// Read into user pages while the sole hart runs on the inactive root.
    /// Only copied bytes consume the shared offset, including on a later
    /// mapping or device failure. The backend cannot reenter the FD pool.
    fn read_file(
        fs: &mut Option<&mut dyn FileSystem>,
        space: &mut UserAddressSpace<'_, '_>,
        node: &Node,
        start: u64,
        address: usize,
        count: usize,
    ) -> Result<usize, i64> {
        if let Some(kind) = node.memory_device() {
            return Self::read_memory_device(space, kind, &[(address, count)]);
        }
        let filesystem = fs.as_deref_mut().ok_or(-19)?;
        let size = filesystem.metadata(node).map_err(fs_error)?.1.size;
        let paged = node.is_regular() && !matches!(node, Node::Proc(_));
        let limit = if paged { MAX_RW_COUNT } else { PAGE_SIZE };
        let want = (count.min(limit) as u64).min(size.saturating_sub(start)) as usize;
        let mut copied = 0;
        let result = (|| {
            while copied < want {
                #[cfg(feature = "disk-suite")]
                if crate::arch::watchdog::expired().is_some() {
                    return Err(-4);
                }
                let cursor = address.checked_add(copied).ok_or(-14)?;
                let chunk = if paged {
                    PAGE_SIZE - cursor % PAGE_SIZE
                } else {
                    PAGE_SIZE
                };
                let length = (want - copied).min(chunk);
                let position = start + copied as u64;
                let got = match space
                    .try_with_private_write_slice(cursor, length, |dst| {
                        filesystem.read_at(node, position, dst).map_err(fs_error)
                    })
                    .map_err(|_| -14)?
                {
                    Some(res) => res?,
                    None => Self::read_node_chunk_buffered(
                        filesystem, space, node, position, cursor, length,
                    )?,
                };
                if got > length {
                    return Err(-5);
                }
                copied += got;
                if got < length {
                    break;
                }
            }
            Ok(copied)
        })();
        if copied == 0 {
            result
        } else {
            Ok(copied)
        }
    }

    fn read_node_vectors(
        fs: &mut Option<&mut dyn FileSystem>,
        space: &mut UserAddressSpace<'_, '_>,
        node: &Node,
        start_offset: u64,
        vectors: &[(usize, usize)],
    ) -> Result<usize, i64> {
        if let Some(kind) = node.memory_device() {
            return Self::read_memory_device(space, kind, vectors);
        }
        let filesystem = fs.as_deref_mut().ok_or(-19)?;
        let size = filesystem.metadata(node).map_err(fs_error)?.1.size;
        let mut position = start_offset;
        let mut copied = 0usize;
        let mut bytes = [0; 4096];
        for &(address, length) in vectors {
            let want = length
                .min(4096 - copied)
                .min(size.saturating_sub(position) as usize);
            if want == 0 {
                if length == 0 {
                    continue;
                }
                break;
            }
            // Preflight one whole bounded vector before any copyout.
            let result = Self::read_node_chunk(
                filesystem,
                space,
                node,
                position,
                address,
                &mut bytes[..want],
            );
            match result {
                Ok(got) => {
                    copied += got;
                    position += got as u64;
                    if got < length || copied == 4096 {
                        break;
                    }
                }
                Err(error) => return if copied == 0 { Err(error) } else { Ok(copied) },
            }
        }
        Ok(copied)
    }

    /// Scatter read on regular/virtual nodes sharing the open description's
    /// `f_pos`. Consumed prefix advances the cursor even on a later fault;
    /// first-vector faults and zero-length reads leave the cursor untouched.
    fn read_vector_file(
        &mut self,
        fs: &mut Option<&mut dyn FileSystem>,
        space: &mut UserAddressSpace<'_, '_>,
        request: crate::syscall::FileRequest,
    ) -> Result<i64, i64> {
        let a = request.args;
        let descriptor = a[0] as u32 as i32 as usize;
        let (node, start_offset) = {
            let description = self.table.description(descriptor).map_err(fd_error)?;
            if description.status_flags & 3 == 1 {
                return Err(-9);
            }
            match &description.object {
                Target::Pipe(_) => unreachable!("pipe IO is intercepted before file dispatch"),
                Target::Input => return Err(-95),
                Target::Output => return Err(-9),
                Target::Socket(_)
                | Target::EventFd(_)
                | Target::TimerFd(_)
                | Target::Epoll(_)
                | Target::PidFd { .. }
                | Target::Mqueue(_)
                | Target::SignalFd(_)
                | Target::Inotify(_)
                | Target::Fanotify(_)
                | Target::AnonHandle(_) => {
                    return Err(-95);
                }
                Target::Node { node, .. } => (node.clone(), description.offset),
            }
        };
        if node.is_directory() {
            return Err(-21);
        }
        let (vectors, total) = Self::snapshot_iovecs(space, a[1], a[2])?;
        if total == 0 {
            return Ok(0);
        }
        let copied = Self::read_node_vectors(fs, space, &node, start_offset, vectors.as_slice())?;
        if copied != 0 && node.memory_device().is_none() {
            self.table
                .description(descriptor)
                .expect("live readv descriptor")
                .offset = start_offset + copied as u64;
        }
        Ok(copied as i64)
    }

    /// LP64 preadv/pwritev use a full-width pos_l (a3); pos_h (a4) has no
    /// remaining bits at 64-bit word size. See Linux v6.12 fs/read_write.c
    /// pos_from_hilo/do_preadv/do_pwritev for ABI/error ordering (no code copied).
    /// Snapshot read iovecs: destinations may alias the table. Writes only
    /// validate it, since no output can mutate the frozen table before reuse.
    /// All allocations/borrows die before U resumes; no new FD or shared cursor.
    fn positioned_vector_io(
        &mut self,
        fs: &mut Option<&mut dyn FileSystem>,
        space: &mut UserAddressSpace<'_, '_>,
        request: crate::syscall::FileRequest,
    ) -> Result<i64, i64> {
        let a = request.args;
        let offset = a[3] as i64;
        if offset < 0 {
            return Err(-22);
        }
        let write = request.number == 70;
        let node = {
            let d = self
                .table
                .description(a[0] as u32 as i32 as usize)
                .map_err(fd_error)?;
            match &d.object {
                Target::Node { node, .. } => {
                    if (write && d.status_flags & 3 == 0) || (!write && d.status_flags & 3 == 1) {
                        return Err(-9);
                    }
                    node.clone()
                }
                _ => return Err(-29),
            }
        };
        if node.is_directory() {
            return Err(-21);
        }
        if write {
            let total = Self::validate_iovecs(space, a[1], a[2])?;
            if total == 0 {
                return Ok(0);
            }
            if (offset as u64)
                .checked_add(total as u64)
                .is_none_or(|end| end > i64::MAX as u64)
            {
                return Err(-22);
            }
            // Write cannot mutate user memory/table while U is frozen. Reuse
            // the existing bounded writev path, including append and prefix errors.
            return self.write_file(fs, space, request, Some(offset as u64));
        }
        let (vectors, total) = Self::snapshot_iovecs(space, a[1], a[2])?;
        if total == 0 {
            return Ok(0);
        }
        if (offset as u64)
            .checked_add(total as u64)
            .is_none_or(|end| end > i64::MAX as u64)
        {
            return Err(-22);
        }
        Self::read_node_vectors(fs, space, &node, offset as u64, vectors.as_slice())
            .map(|n| n as i64)
    }

    /// User buffers are copied into bounded kernel storage before each write.
    /// The iovec table cannot change: U is inactive, no shared mm or other hart
    /// runs, and the backend never writes user memory. Validate every descriptor
    /// and the total length before committing the first vector. Later buffer
    /// faults preserve a successful prefix and its shared description offset.
    fn write_file(
        &mut self,
        fs: &mut Option<&mut dyn FileSystem>,
        space: &mut UserAddressSpace<'_, '_>,
        request: crate::syscall::FileRequest,
        explicit_offset: Option<u64>,
    ) -> Result<i64, i64> {
        let a = request.args;
        let vector = matches!(request.number, 66 | 70);
        let count = if vector { a[2] } else { 1 };
        if vector && count > 1024 {
            return Err(-22);
        }
        if count == 0 {
            return Ok(0);
        }
        if !vector && a[2] > isize::MAX as usize {
            return Err(-22);
        }
        let mut description = self
            .table
            .description(a[0] as u32 as i32 as usize)
            .map_err(fd_error)?;
        let Target::Node { node, .. } = &description.object else {
            return Err(-9);
        };
        let node = node.clone();
        if matches!(node.memory_device(), Some(DeviceKind::Full)) {
            return Err(-28);
        }
        if node.memory_device().is_some()
            || matches!(node, Node::Device(gensokyo::fs::vfs::DeviceKind::Loop0))
        {
            let total = if vector {
                Self::for_each_iov(space, a[1], a[2], Self::device_buffer)?
            } else {
                Self::device_buffer(a[1], a[2])?;
                a[2]
            };
            // Null and zero accept writes without reading the payload or
            // advancing a position, including with append and positioned I/O.
            return Ok(total.min(MAX_RW_COUNT) as i64);
        }
        if vector {
            Self::validate_iovecs(space, a[1], a[2])?;
        }
        if !node.is_regular() {
            return Err(-21);
        }
        let filesystem = fs.as_deref_mut().ok_or(-19)?;
        let cur_meta_size = if !self.shared.memfd_seals.borrow().is_empty() {
            if let Ok((_, meta)) = filesystem.metadata(&node) {
                if let Some(&(_, seals)) = self
                    .shared
                    .memfd_seals
                    .borrow()
                    .iter()
                    .find(|(ino, _)| *ino == meta.inode)
                {
                    if seals & F_SEAL_WRITE != 0 {
                        return Err(-1);
                    }
                    Some((seals, meta.size))
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };
        let mut position = if description.status_flags & 0x400 != 0 {
            filesystem.metadata(&node).map_err(fs_error)?.1.size
        } else {
            explicit_offset.unwrap_or(description.offset)
        };
        if let Some((seals, cur_size)) = cur_meta_size {
            if seals & F_SEAL_GROW != 0 {
                let req_len = if !vector { a[2] as u64 } else { 1 };
                if position.saturating_add(req_len) > cur_size {
                    return Err(-1);
                }
            }
        }
        // Linux pwrite with O_APPEND appends despite its explicit offset,
        // but still leaves f_pos unchanged (documented Linux/POSIX difference).
        let scalar_write = request.number == crate::syscall::SYS_WRITE;
        let limit = if scalar_write {
            MAX_RW_COUNT
        } else {
            PAGE_SIZE
        };
        let mut written = 0;
        let result = (|| -> Result<(), i64> {
            for index in 0..count {
                let (address, length) = if vector {
                    let mut record = [0; 16];
                    space
                        .copy_from_user(a[1] + index * 16, &mut record)
                        .map_err(|_| -14)?;
                    (
                        u64::from_le_bytes(record[..8].try_into().unwrap()) as usize,
                        u64::from_le_bytes(record[8..].try_into().unwrap()) as usize,
                    )
                } else {
                    (a[1], a[2])
                };
                let length = length.min(limit - written);
                let mut consumed = 0;
                while consumed < length {
                    let address = address.checked_add(consumed).ok_or(-14)?;
                    // End ordinary write chunks at user page boundaries so a
                    // fault in the next page can return the committed prefix.
                    let chunk = if scalar_write {
                        PAGE_SIZE - address % PAGE_SIZE
                    } else {
                        PAGE_SIZE
                    };
                    let mut want = (length - consumed).min(chunk);
                    let fsize_limit = self.shared.fsize_limit.get();
                    if node.is_regular() && fsize_limit != u64::MAX {
                        if position >= fsize_limit {
                            return if written > 0 { Ok(()) } else { Err(-27) };
                        }
                        let room = (fsize_limit - position).min(want as u64) as usize;
                        if room == 0 {
                            return if written > 0 { Ok(()) } else { Err(-27) };
                        }
                        want = room;
                    }
                    let end = position
                        .checked_add(want as u64)
                        .filter(|&n| n <= i64::MAX as u64)
                        .ok_or(-27)?;
                    let got = match space
                        .try_with_private_read_slice(address, want, |src| {
                            filesystem.write_at(&node, position, src).map_err(fs_error)
                        })
                        .map_err(|_| -14)?
                    {
                        Some(res) => res?,
                        None => {
                            let mut buffer = [0u8; PAGE_SIZE];
                            space
                                .copy_from_user(address, &mut buffer[..want])
                                .map_err(|_| -14)?;
                            filesystem
                                .write_at(&node, position, &buffer[..want])
                                .map_err(fs_error)?
                        }
                    };
                    if got > want {
                        return Err(-5);
                    }
                    position = end - (want - got) as u64;
                    written += got;
                    consumed += got;
                    if got < want {
                        return Ok(());
                    }
                }
                if written == limit {
                    break;
                }
            }
            Ok(())
        })();
        if written == 0 {
            result?;
        } else if explicit_offset.is_none() {
            description.offset = position;
        }
        if written > 0 {
            if let Target::Node { path, .. } = &description.object {
                path.with_bytes(|p| {
                    self.inotify_emit(filesystem, p, Some(&node), gensokyo::inotify::IN_MODIFY, 0);
                });
            }
        }
        Ok(written as i64)
    }

    #[inline(never)]
    fn dispatch_inner(
        &mut self,
        pool: &'a fd::OpenFiles<Target>,
        fs: &mut Option<&mut dyn FileSystem>,
        space: &mut UserAddressSpace<'_, '_>,
        request: crate::syscall::FileRequest,
        nofile: usize,
    ) -> Result<i64, i64> {
        let a = request.args;
        let descriptor = a[0] as u32 as i32 as usize;
        match request.number {
            // asm-generic umount2 and mount. This boot namespace supports
            // one read-only vfat mount with its default options.
            39 => {
                // MNT_FORCE(1) | MNT_DETACH(2) | MNT_EXPIRE(4) | UMOUNT_NOFOLLOW(8)
                if a[1] & !0xf != 0 {
                    return Err(-22);
                }
                let target = self.path(fs, space, a[0], AT_FDCWD)?;
                fs.as_deref_mut()
                    .ok_or(-19)?
                    .umount(&target)
                    .map_err(fs_error)?;
                Ok(0)
            }
            40 => {
                const MS_RDONLY: usize = 1;
                const MS_REMOUNT: usize = 32;
                const MS_NOSYMFOLLOW: usize = 256;
                const MS_BIND: usize = 4096;
                const ALLOWED_MOUNT_FLAGS: usize = 1
                    | 2
                    | 4
                    | 8
                    | 16
                    | MS_REMOUNT
                    | 64
                    | MS_NOSYMFOLLOW
                    | 1024
                    | 2048
                    | MS_BIND
                    | (1 << 21)
                    | (1 << 24);
                let flags = a[3] & 0xffff_ffff;
                let flags = if flags & 0xffff_0000 == 0xc0ed_0000 {
                    flags & 0xffff
                } else {
                    flags
                };
                if flags & !ALLOWED_MOUNT_FLAGS != 0 {
                    return Err(-95);
                }
                let source = if a[0] != 0 {
                    self.read_user_path(space, a[0])?
                } else {
                    Vec::new()
                };
                let target_raw = self.path(fs, space, a[1], AT_FDCWD)?;
                let target = Self::canonical(&target_raw)?;
                let fstype = if a[2] != 0 {
                    self.read_user_path(space, a[2])?
                } else {
                    Vec::new()
                };
                if fstype == b"vfat" {
                    if flags & !1 != 0 || a[4] != 0 {
                        return Err(-95);
                    }
                    let src_path = self.path(fs, space, a[0], AT_FDCWD)?;
                    fs.as_deref_mut()
                        .ok_or(-19)?
                        .mount_vfat(&src_path, &target)
                        .map_err(|error| match error {
                            FsError::Corrupt(_) | FsError::OutsideDevice => -22,
                            error => fs_error(error),
                        })?;
                    return Ok(0);
                }
                if fstype == b"tmpfs"
                    || (flags & MS_REMOUNT != 0)
                    || (flags & MS_BIND != 0)
                    || source == b"/dev/loop0"
                {
                    let filesystem = fs.as_deref_mut().ok_or(-19)?;
                    filesystem
                        .mount_tmpfs(&source, &target, flags & MS_RDONLY != 0)
                        .map_err(fs_error)?;
                    filesystem.set_mount_nosymfollow(&target, flags & MS_NOSYMFOLLOW != 0);
                    return Ok(0);
                }
                Err(-19)
            }
            65 => self.read_vector_file(fs, space, request),
            67 | 68 => self.positioned_io(fs, space, request),
            69 | 70 => self.positioned_vector_io(fs, space, request),
            52 | 53 => {
                let (node, mode, ro_path) = if request.number == 52 {
                    let description = self.table.description(descriptor).map_err(fd_error)?;
                    let Target::Node { node, path } = &description.object else {
                        return Err(-95);
                    };
                    (node.clone(), a[1] as u32, path.to_vec())
                } else {
                    // RV64 legacy fchmodat has three arguments, no flags.
                    let path = self.path(fs, space, a[1], a[0] as u32 as i32)?;
                    self.check_path_access(fs, &path, self.cred.fsuid, self.cred.fsgid, false)?;
                    let node = fs
                        .as_deref_mut()
                        .ok_or(-19)?
                        .lookup(&path)
                        .map_err(fs_error)?;
                    (node, a[2] as u32, path)
                };
                let filesystem = fs.as_deref_mut().ok_or(-19)?;
                if filesystem.is_path_readonly(&ro_path) {
                    return Err(-30);
                }
                let (_, meta) = filesystem.metadata(&node).map_err(fs_error)?;
                if self.cred.fsuid != 0 && self.cred.fsuid != meta.uid {
                    return Err(-1);
                }
                let mut mode = mode;
                if self.cred.fsuid != 0 && self.cred.fsgid != meta.gid {
                    mode &= !0o2000;
                }
                filesystem.chmod(&node, mode).map_err(fs_error)?;
                if self.shared.inotify_hub.borrow().has_watches() {
                    if let Ok((dev, meta)) = filesystem.metadata(&node) {
                        self.shared.inotify_hub.borrow_mut().notify(
                            dev,
                            meta.inode,
                            gensokyo::inotify::IN_ATTRIB,
                            0,
                            &[],
                        );
                    }
                }
                Ok(0)
            }
            25 => {
                // fcntl(2): fd-local CLOEXEC versus shared description flags.
                match a[1] as u32 as i32 {
                    0 | 1030 => self
                        .table
                        .duplicate_from_limited(
                            descriptor,
                            a[2] as u32 as usize,
                            a[1] as u32 == 1030,
                            nofile,
                        )
                        .map(|n| n as i64)
                        .map_err(fd_error),
                    1 => self
                        .table
                        .close_on_exec(descriptor)
                        .map(i64::from)
                        .map_err(fd_error),
                    2 => {
                        self.table
                            .set_close_on_exec(descriptor, a[2] & 1 != 0)
                            .map_err(fd_error)?;
                        Ok(0)
                    }
                    3 => Ok(i64::from(
                        self.table
                            .description(descriptor)
                            .map_err(fd_error)?
                            .status_flags,
                    )),
                    4 => {
                        let mut description =
                            self.table.description(descriptor).map_err(fd_error)?;
                        // Unsupported mutable flags: ASYNC/DIRECT/NOATIME.
                        if a[2] & (0x2000 | 0x4000 | 0x40000) != 0 {
                            return Err(-95);
                        }
                        let mask = 0x400 | 0x800;
                        description.status_flags =
                            (description.status_flags & !mask) | (a[2] as u32 & mask);
                        Ok(0)
                    }
                    F_SETPIPE_SZ => {
                        let description = self.table.description(descriptor).map_err(fd_error)?;
                        match &description.object {
                            Target::Pipe(pipe) => {
                                let req = a[2] as isize;
                                if req < 0 {
                                    return Err(-22);
                                }
                                pipe.set_capacity(req as usize, self.cred.cap_sys_resource)
                                    .map(|cap| cap as i64)
                            }
                            _ => Err(-9),
                        }
                    }
                    F_GETPIPE_SZ => {
                        let description = self.table.description(descriptor).map_err(fd_error)?;
                        match &description.object {
                            Target::Pipe(pipe) => Ok(pipe.capacity() as i64),
                            // Linux fs/pipe.c pipe_fcntl() returns -EBADF for non-pipes.
                            _ => Err(-9),
                        }
                    }
                    F_ADD_SEALS => {
                        let description = self.table.description(descriptor).map_err(fd_error)?;
                        let Target::Node { node, .. } = &description.object else {
                            return Err(-22);
                        };
                        if description.status_flags & 3 == 0 {
                            return Err(-1);
                        }
                        let add = a[2] as u32;
                        if add & !F_SEAL_ALL != 0 {
                            return Err(-22);
                        }
                        let filesystem = fs.as_deref_mut().ok_or(-19)?;
                        let (_, meta) = filesystem.metadata(node).map_err(fs_error)?;
                        let mut seals = self.shared.memfd_seals.borrow_mut();
                        let Some((_, cur)) = seals.iter_mut().find(|(ino, _)| *ino == meta.inode)
                        else {
                            return Err(-22);
                        };
                        if *cur & F_SEAL_SEAL != 0 {
                            return Err(-1);
                        }
                        *cur |= add;
                        Ok(0)
                    }
                    F_GET_SEALS => {
                        let description = self.table.description(descriptor).map_err(fd_error)?;
                        let Target::Node { node, .. } = &description.object else {
                            return Err(-22);
                        };
                        let filesystem = fs.as_deref_mut().ok_or(-19)?;
                        let (_, meta) = filesystem.metadata(node).map_err(fs_error)?;
                        let seals = self.shared.memfd_seals.borrow();
                        match seals.iter().find(|(ino, _)| *ino == meta.inode) {
                            Some((_, cur)) => Ok(i64::from(*cur)),
                            None => Err(-22),
                        }
                    }
                    _ => {
                        let _fd = self.table.description(descriptor).map_err(fd_error)?;
                        Err(-22)
                    }
                }
            }
            54 | 55 => {
                let (node, uid, gid, ro_path) = if request.number == 55 {
                    let description = self.table.description(descriptor).map_err(fd_error)?;
                    let Target::Node { node, path } = &description.object else {
                        return Err(-95);
                    };
                    (node.clone(), a[1] as u32, a[2] as u32, path.to_vec())
                } else {
                    if a[4] as u32 & !(AT_EMPTY_PATH | AT_SYMLINK_NOFOLLOW) != 0 {
                        return Err(-22);
                    }
                    let raw = self.read_user_path(space, a[1])?;
                    let dirfd = a[0] as u32 as i32;
                    let (node, path) = if raw.is_empty() {
                        if a[4] as u32 & AT_EMPTY_PATH == 0 {
                            return Err(-2);
                        }
                        if dirfd == AT_FDCWD {
                            (self.cwd_node.clone().ok_or(-19)?, self.cwd.clone())
                        } else {
                            let description =
                                self.table.description(dirfd as usize).map_err(fd_error)?;
                            let Target::Node { node, path } = &description.object else {
                                return Err(-95);
                            };
                            (node.clone(), path.to_vec())
                        }
                    } else {
                        let path = self.resolve_path(fs, raw, dirfd)?;
                        self.check_path_access(fs, &path, self.cred.fsuid, self.cred.fsgid, false)?;
                        let filesystem = fs.as_deref_mut().ok_or(-19)?;
                        let node = if a[4] as u32 & AT_SYMLINK_NOFOLLOW != 0 {
                            filesystem.lookup_nofollow(&path).map_err(fs_error)?
                        } else {
                            filesystem.lookup(&path).map_err(fs_error)?
                        };
                        (node, path)
                    };
                    (node, a[2] as u32, a[3] as u32, path)
                };
                let filesystem = fs.as_deref_mut().ok_or(-19)?;
                if filesystem.is_path_readonly(&ro_path) {
                    return Err(-30);
                }
                let (_, meta) = filesystem.metadata(&node).map_err(fs_error)?;
                if self.cred.fsuid != 0 {
                    let uid_change = uid != u32::MAX && uid != meta.uid;
                    let gid_change = gid != u32::MAX && gid != meta.gid;
                    if uid_change
                        || (gid_change && (self.cred.fsuid != meta.uid || gid != self.cred.fsgid))
                    {
                        return Err(-1);
                    }
                }
                filesystem.chown(&node, uid, gid).map_err(fs_error)?;
                if self.shared.inotify_hub.borrow().has_watches() {
                    if let Ok((dev, meta)) = filesystem.metadata(&node) {
                        self.shared.inotify_hub.borrow_mut().notify(
                            dev,
                            meta.inode,
                            gensokyo::inotify::IN_ATTRIB,
                            0,
                            &[],
                        );
                    }
                }
                Ok(0)
            }
            38 | crate::syscall::SYS_RENAMEAT2 => {
                let flags = if request.number == 38 { 0 } else { a[4] as u32 };
                if flags & !1 != 0 {
                    return Err(-22);
                }
                let old = self.path(fs, space, a[1], a[0] as i32)?;
                let new = self.path(fs, space, a[3], a[2] as i32)?;
                self.check_path_access(fs, &old, self.cred.fsuid, self.cred.fsgid, true)?;
                self.check_path_access(fs, &new, self.cred.fsuid, self.cred.fsgid, true)?;
                let filesystem = fs.as_deref_mut().ok_or(-19)?;
                let old_node = filesystem.lookup_nofollow(&old).ok();
                if self.cred.fsuid != 0 {
                    if let Some(ref onode) = old_node {
                        self.check_sticky_dir(filesystem, &old, onode)?;
                    }
                    if let Ok(nnode) = filesystem.lookup_nofollow(&new) {
                        self.check_sticky_dir(filesystem, &new, &nnode)?;
                    }
                }
                filesystem
                    .rename(&old, &new, flags == 1)
                    .map_err(fs_error)?;
                let cookie = self.shared.inotify_hub.borrow_mut().next_cookie();
                self.inotify_emit(
                    filesystem,
                    &old,
                    old_node.as_ref(),
                    gensokyo::inotify::IN_MOVED_FROM,
                    cookie,
                );
                self.inotify_emit(
                    filesystem,
                    &new,
                    old_node.as_ref(),
                    gensokyo::inotify::IN_MOVED_TO,
                    cookie,
                );
                if let Some(ref n) = old_node {
                    if let Ok((dev, meta)) = filesystem.metadata(n) {
                        self.shared.inotify_hub.borrow_mut().notify(
                            dev,
                            meta.inode,
                            gensokyo::inotify::IN_MOVE_SELF,
                            0,
                            &[],
                        );
                    }
                }
                Ok(0)
            }
            crate::syscall::SYS_UTIMENSAT => self.utimensat(fs, space, a),
            166 => {
                let old = self.umask;
                self.umask = a[0] as u32 & 0o777;
                Ok(i64::from(old))
            }
            34 | 35 => {
                let mut path = self.path(fs, space, a[1], a[0] as u32 as i32)?;
                self.check_path_access(fs, &path, self.cred.fsuid, self.cred.fsgid, true)?;
                let filesystem = fs.as_deref_mut().ok_or(-19)?;
                if request.number == 34 {
                    while path.len() > 1 && path.ends_with(b"/") {
                        path.pop();
                    }
                    let node = filesystem
                        .create(&path, Kind::Directory, a[2] as u32 & 0o7777 & !self.umask)
                        .map_err(fs_error)?;
                    self.stamp_owner(filesystem, &path, &node, true);
                    self.inotify_emit(
                        filesystem,
                        &path,
                        Some(&node),
                        gensokyo::inotify::IN_CREATE,
                        0,
                    );
                } else {
                    if a[2] as u32 & !0x200 != 0 {
                        return Err(-22);
                    }
                    // Resolve without following final symlink so dangling symlinks
                    // can be unlinked while /file/ still returns ENOTDIR.
                    let victim = filesystem.lookup_nofollow(&path).map_err(fs_error)?;
                    if self.cred.fsuid != 0 {
                        self.check_sticky_dir(filesystem, &path, &victim)?;
                    }
                    let victim_id = filesystem.metadata(&victim).ok().map(|(d, m)| (d, m.inode));
                    while path.len() > 1 && path.ends_with(b"/") {
                        path.pop();
                    }
                    let kind = if a[2] as u32 & 0x200 != 0 {
                        Kind::Directory
                    } else {
                        Kind::File
                    };
                    filesystem.remove(&path, kind).map_err(fs_error)?;
                    self.inotify_emit(
                        filesystem,
                        &path,
                        Some(&victim),
                        gensokyo::inotify::IN_DELETE,
                        0,
                    );
                    if let Some((dev, ino)) = victim_id {
                        let mut hub = self.shared.inotify_hub.borrow_mut();
                        if kind == Kind::File {
                            hub.notify(dev, ino, gensokyo::inotify::IN_ATTRIB, 0, &[]);
                        }
                        hub.notify(dev, ino, gensokyo::inotify::IN_DELETE_SELF, 0, &[]);
                    }
                }
                Ok(0)
            }
            crate::syscall::SYS_MKNODAT => {
                let mode = a[2] as u32;
                let file_type = mode & 0o170000;
                let perm = mode & 0o7777 & !self.umask;
                let kind = match file_type {
                    0 | 0o100000 | 0o140000 => Kind::File,
                    0o010000 => Kind::Fifo,
                    0o020000 | 0o060000 if self.cred.fsuid == 0 => Kind::File,
                    0o020000 | 0o060000 => return Err(-1),
                    _ => return Err(-22),
                };
                let path = self.path(fs, space, a[1], a[0] as u32 as i32)?;
                if path.len() > 1 && path.ends_with(b"/") {
                    return Err(-2);
                }
                self.check_path_access(fs, &path, self.cred.fsuid, self.cred.fsgid, true)?;
                let filesystem = fs.as_deref_mut().ok_or(-19)?;
                let node = filesystem.create(&path, kind, perm).map_err(fs_error)?;
                if matches!(file_type, 0o020000 | 0o060000 | 0o140000) {
                    if let Ok((dev, meta)) = filesystem.metadata(&node) {
                        let rdev = if file_type == 0o140000 {
                            0
                        } else {
                            a[3] as u64
                        };
                        let mut specials = self.shared.mknod_specials.borrow_mut();
                        if specials.len() < 64 {
                            specials.push(((dev, meta.inode), file_type, rdev));
                        }
                    }
                }
                self.stamp_owner(filesystem, &path, &node, false);
                Ok(0)
            }
            crate::syscall::SYS_SYMLINKAT => {
                let target = self.read_user_path(space, a[0])?;
                if target.is_empty() {
                    return Err(-2);
                }
                let linkpath = self.path(fs, space, a[2], a[1] as u32 as i32)?;
                if linkpath.len() > 1 && linkpath.ends_with(b"/") {
                    return Err(-2);
                }
                self.check_path_access(fs, &linkpath, self.cred.fsuid, self.cred.fsgid, true)?;
                let filesystem = fs.as_deref_mut().ok_or(-19)?;
                let node = filesystem
                    .create_symlink(&linkpath, &target)
                    .map_err(fs_error)?;
                self.stamp_owner(filesystem, &linkpath, &node, false);
                Ok(0)
            }
            crate::syscall::SYS_LINKAT => {
                let flags = a[4] as u32;
                if flags & !(AT_SYMLINK_FOLLOW | AT_EMPTY_PATH) != 0 {
                    return Err(-22);
                }
                let olddirfd = a[0] as u32 as i32;
                let raw_old = self.read_user_path(space, a[1])?;
                let (old_node, old_path_opt) = if raw_old.is_empty() {
                    if flags & AT_EMPTY_PATH == 0 {
                        return Err(-2);
                    }
                    if olddirfd == AT_FDCWD {
                        (self.cwd_node.clone().ok_or(-19)?, Some(self.cwd.clone()))
                    } else {
                        let desc = self
                            .table
                            .description(olddirfd as usize)
                            .map_err(fd_error)?;
                        let Target::Node { node, path } = &desc.object else {
                            return Err(-2);
                        };
                        (node.clone(), Some(path.to_vec()))
                    }
                } else {
                    let oldpath = self.resolve_path(fs, raw_old, olddirfd)?;
                    self.check_path_access(fs, &oldpath, self.cred.fsuid, self.cred.fsgid, false)?;
                    let filesystem = fs.as_deref_mut().ok_or(-19)?;
                    let node = if flags & AT_SYMLINK_FOLLOW != 0 {
                        filesystem.lookup(&oldpath).map_err(fs_error)?
                    } else {
                        filesystem.lookup_nofollow(&oldpath).map_err(fs_error)?
                    };
                    (node, Some(oldpath))
                };
                let newpath = self.path(fs, space, a[3], a[2] as u32 as i32)?;
                if newpath.len() > 1 && newpath.ends_with(b"/") {
                    return Err(-2);
                }
                self.check_path_access(fs, &newpath, self.cred.fsuid, self.cred.fsgid, true)?;
                let filesystem = fs.as_deref_mut().ok_or(-19)?;
                if let Some(ref oldp) = old_path_opt {
                    if filesystem.mount_id(oldp) != filesystem.mount_id(&newpath) {
                        return Err(-18);
                    }
                }
                filesystem
                    .hard_link(&old_node, &newpath)
                    .map_err(fs_error)?;
                Ok(0)
            }
            crate::syscall::SYS_STATFS | crate::syscall::SYS_FSTATFS => {
                let mut nosymfollow = false;
                let stats = if request.number == crate::syscall::SYS_STATFS {
                    let path = self.path(fs, space, a[0], AT_FDCWD)?;
                    self.check_path_access(fs, &path, self.cred.fsuid, self.cred.fsgid, false)?;
                    let filesystem = fs.as_deref_mut().ok_or(-19)?;
                    nosymfollow = filesystem.is_path_nosymfollow(&path);
                    let node = filesystem.lookup(&path).map_err(fs_error)?;
                    filesystem.statfs(&node)
                } else {
                    let description = self.table.description(descriptor).map_err(fd_error)?;
                    match &description.object {
                        Target::Node { node, path } => {
                            let filesystem = fs.as_deref_mut().ok_or(-19)?;
                            nosymfollow = path.with_bytes(|p| filesystem.is_path_nosymfollow(p));
                            filesystem.statfs(node)
                        }
                        Target::Pipe(_) => Ok(metadata::StatFs {
                            magic: 0x5049_5045,
                            block_size: 4096,
                            blocks: 0,
                            free_blocks: 0,
                            available_blocks: 0,
                            inodes: 0,
                            free_inodes: 0,
                            id: 0,
                            name_max: 255,
                            read_only: false,
                        }),
                        _ => return Err(-95),
                    }
                }
                .map_err(fs_error)?;
                let mut out = metadata::statfs_bytes(stats);
                if nosymfollow {
                    // Linux ST_NOSYMFOLLOW = 0x2000 at f_flags (word 10, bytes 80..88).
                    let flags = u64::from_le_bytes(out[80..88].try_into().unwrap()) | 0x2000;
                    out[80..88].copy_from_slice(&flags.to_le_bytes());
                }
                Self::write_stat_bytes(space, a[1], &out)
            }
            crate::syscall::SYS_TRUNCATE => {
                let size = a[1] as i64;
                if size < 0 {
                    return Err(-22);
                }
                let path = self.path(fs, space, a[0], AT_FDCWD)?;
                self.check_path_access(fs, &path, self.cred.fsuid, self.cred.fsgid, false)?;
                let filesystem = fs.as_deref_mut().ok_or(-19)?;
                let node = filesystem.lookup(&path).map_err(fs_error)?;
                if node.is_directory() {
                    return Err(-21);
                }
                if !node.is_regular() {
                    return Err(-22);
                }
                if self.cred.fsuid != 0 {
                    let (_, meta) = filesystem.metadata(&node).map_err(fs_error)?;
                    if !dac_allows(self.cred.fsuid, self.cred.fsgid, &meta, 2) {
                        return Err(-13);
                    }
                }
                if filesystem.is_path_readonly(&path) {
                    return Err(-30);
                }
                if (size as u64) > self.shared.fsize_limit.get() {
                    return Err(-27);
                }
                filesystem.truncate(&node, size as u64).map_err(fs_error)?;
                Ok(0)
            }
            46 => {
                let description = self.table.description(descriptor).map_err(fd_error)?;
                if description.status_flags & 3 == 0 {
                    return Err(-22);
                }
                if a[1] > i64::MAX as usize {
                    return Err(-22);
                }
                let Target::Node { node, .. } = &description.object else {
                    return Err(-22);
                };
                if node.memory_device().is_some()
                    || matches!(node, Node::Device(gensokyo::fs::vfs::DeviceKind::Loop0))
                {
                    return Err(-22);
                }
                let filesystem = fs.as_deref_mut().ok_or(-19)?;
                let new_size = a[1] as u64;
                if !self.shared.memfd_seals.borrow().is_empty() {
                    if let Ok((_, meta)) = filesystem.metadata(node) {
                        if let Some(&(_, seals)) = self
                            .shared
                            .memfd_seals
                            .borrow()
                            .iter()
                            .find(|(ino, _)| *ino == meta.inode)
                        {
                            if (new_size < meta.size && seals & F_SEAL_SHRINK != 0)
                                || (new_size > meta.size && seals & F_SEAL_GROW != 0)
                            {
                                return Err(-1);
                            }
                        }
                    }
                }
                if new_size > self.shared.fsize_limit.get() {
                    return Err(-27);
                }
                filesystem.truncate(node, new_size).map_err(fs_error)?;
                Ok(0)
            }
            crate::syscall::SYS_FALLOCATE => {
                const KEEP_SIZE: u32 = 1;
                let description = self.table.description(descriptor).map_err(fd_error)?;
                let (offset, length) = (a[2] as i64, a[3] as i64);
                if offset < 0 || length <= 0 {
                    return Err(-22);
                }
                let mode = a[1] as u32;
                if mode & !KEEP_SIZE != 0 {
                    return Err(-95);
                }
                if description.status_flags & 3 == 0 {
                    return Err(-9);
                }
                let node = match &description.object {
                    Target::Node { node, .. } if node.is_directory() => return Err(-21),
                    Target::Node { node, .. } if node.is_regular() => node,
                    Target::Pipe(_) => return Err(-29),
                    _ => return Err(-19),
                };
                let end = offset.checked_add(length).ok_or(-27)? as u64;
                fs.as_deref_mut()
                    .ok_or(-19)?
                    .allocate_to(node, end, mode == KEEP_SIZE)
                    .map_err(fs_error)?;
                Ok(0)
            }
            crate::syscall::SYS_FSYNC | crate::syscall::SYS_FDATASYNC => {
                let description = self.table.description(descriptor).map_err(fd_error)?;
                let Target::Node { node, .. } = &description.object else {
                    return Err(-22);
                };
                if matches!(node, Node::Device(gensokyo::fs::vfs::DeviceKind::Loop0)) {
                    return Ok(0);
                }
                let data_only = request.number == crate::syscall::SYS_FDATASYNC;
                fs.as_deref_mut()
                    .ok_or(-19)?
                    .sync_node(node, data_only)
                    .map_err(|error| match error {
                        // A target with no sync operation uses Linux's EINVAL.
                        FsError::Unsupported(_) => -22,
                        error => fs_error(error),
                    })?;
                Ok(0)
            }
            48 => {
                let mode = a[2] as u32;
                if mode & !7 != 0 {
                    return Err(-22);
                }
                let path = self.path(fs, space, a[1], a[0] as u32 as i32)?;
                let (uid, gid) = (self.cred.uid, self.cred.gid);
                self.check_path_access(fs, &path, uid, gid, false)?;
                let filesystem = fs.as_deref_mut().ok_or(-19)?;
                let node = filesystem.lookup(&path).map_err(fs_error)?;
                if mode & 2 != 0
                    && (!filesystem.writable(&node) || filesystem.is_path_readonly(&path))
                {
                    return Err(-30);
                }
                let (_, meta) = filesystem.metadata(&node).map_err(fs_error)?;
                if !dac_allows(uid, gid, &meta, mode & 7) {
                    return Err(-13);
                }
                Ok(0)
            }
            29 => {
                let description = self.table.description(descriptor).map_err(fd_error)?;
                match (a[1] as u32, &description.object) {
                    (FIONREAD, Target::Pipe(pipe)) => {
                        let count = i32::try_from(pipe.readable_bytes()).unwrap_or(i32::MAX);
                        space.check_writable(a[2], 4).map_err(|_| -14)?;
                        space
                            .copy_to_user(a[2], &count.to_le_bytes())
                            .map_err(|_| -14)?;
                        Ok(0)
                    }
                    (FIONREAD, Target::Inotify(inst)) => {
                        let count =
                            i32::try_from(inst.borrow().readable_bytes()).unwrap_or(i32::MAX);
                        space.check_writable(a[2], 4).map_err(|_| -14)?;
                        space
                            .copy_to_user(a[2], &count.to_le_bytes())
                            .map_err(|_| -14)?;
                        Ok(0)
                    }
                    (
                        crate::rtc::RTC_RD_TIME,
                        Target::Node {
                            node: Node::Device(gensokyo::fs::vfs::DeviceKind::Rtc),
                            ..
                        },
                    ) => {
                        space.check_writable(a[2], 36).map_err(|_| -14)?;
                        space
                            .copy_to_user(a[2], &crate::rtc::read()?)
                            .map_err(|_| -14)?;
                        Ok(0)
                    }
                    (
                        0x4c82, // LOOP_CTL_GET_FREE
                        Target::Node {
                            node: Node::Device(gensokyo::fs::vfs::DeviceKind::LoopControl),
                            ..
                        },
                    ) => {
                        if self.shared.loop0.borrow().is_none() {
                            Ok(0)
                        } else {
                            Err(-17)
                        }
                    }
                    (
                        0x4c80 | 0x4c81, // LOOP_CTL_ADD | LOOP_CTL_REMOVE
                        Target::Node {
                            node: Node::Device(gensokyo::fs::vfs::DeviceKind::LoopControl),
                            ..
                        },
                    ) => Ok(0),
                    (
                        cmd,
                        Target::Node {
                            node: Node::Device(gensokyo::fs::vfs::DeviceKind::Loop0),
                            ..
                        },
                    ) => match cmd {
                        0x4c00 => {
                            // LOOP_SET_FD
                            let backing_fd = a[2] as u32 as i32;
                            if backing_fd < 0 {
                                return Err(-9);
                            }
                            if self.shared.loop0.borrow().is_some() {
                                return Err(-16);
                            }
                            let bdesc = self
                                .table
                                .description(backing_fd as usize)
                                .map_err(fd_error)?;
                            let Target::Node { node, path } = &bdesc.object else {
                                return Err(-22);
                            };
                            if !node.is_regular() {
                                return Err(-22);
                            }
                            let mut file_name = [0u8; 64];
                            path.copy_prefix_into(&mut file_name[..63]);
                            *self.shared.loop0.borrow_mut() = Some(LoopDeviceState {
                                backing: node.clone(),
                                offset: 0,
                                sizelimit: 0,
                                flags: 0,
                                file_name,
                            });
                            Ok(0)
                        }
                        0x4c0a => {
                            // LOOP_CONFIGURE
                            if self.shared.loop0.borrow().is_some() {
                                return Err(-16);
                            }
                            let mut cfg = [0u8; 240];
                            space.copy_from_user(a[2], &mut cfg).map_err(|_| -14)?;
                            let backing_fd = i32::from_le_bytes(cfg[0..4].try_into().unwrap());
                            if backing_fd < 0 {
                                return Err(-9);
                            }
                            let bdesc = self
                                .table
                                .description(backing_fd as usize)
                                .map_err(fd_error)?;
                            let Target::Node { node, path } = &bdesc.object else {
                                return Err(-22);
                            };
                            if !node.is_regular() {
                                return Err(-22);
                            }
                            let offset = u64::from_le_bytes(cfg[32..40].try_into().unwrap());
                            let sizelimit = u64::from_le_bytes(cfg[40..48].try_into().unwrap());
                            let flags = u32::from_le_bytes(cfg[56..60].try_into().unwrap());
                            let mut file_name = [0u8; 64];
                            file_name.copy_from_slice(&cfg[64..128]);
                            if file_name[0] == 0 {
                                path.copy_prefix_into(&mut file_name[..63]);
                            }
                            *self.shared.loop0.borrow_mut() = Some(LoopDeviceState {
                                backing: node.clone(),
                                offset,
                                sizelimit,
                                flags,
                                file_name,
                            });
                            Ok(0)
                        }
                        0x4c01 => {
                            // LOOP_CLR_FD
                            let mut slot = self.shared.loop0.borrow_mut();
                            if slot.is_none() {
                                return Err(-6);
                            }
                            *slot = None;
                            Ok(0)
                        }
                        0x4c04 => {
                            // LOOP_SET_STATUS64
                            let mut raw = [0u8; 232];
                            space.copy_from_user(a[2], &mut raw).map_err(|_| -14)?;
                            let mut slot = self.shared.loop0.borrow_mut();
                            let Some(st) = slot.as_mut() else {
                                return Err(-6);
                            };
                            st.offset = u64::from_le_bytes(raw[24..32].try_into().unwrap());
                            st.sizelimit = u64::from_le_bytes(raw[32..40].try_into().unwrap());
                            st.flags = u32::from_le_bytes(raw[48..52].try_into().unwrap());
                            st.file_name.copy_from_slice(&raw[56..120]);
                            Ok(0)
                        }
                        0x4c05 => {
                            // LOOP_GET_STATUS64
                            let slot = self.shared.loop0.borrow();
                            let Some(st) = slot.as_ref() else {
                                return Err(-6);
                            };
                            let mut raw = [0u8; 232];
                            raw[24..32].copy_from_slice(&st.offset.to_le_bytes());
                            raw[32..40].copy_from_slice(&st.sizelimit.to_le_bytes());
                            raw[48..52].copy_from_slice(&st.flags.to_le_bytes());
                            raw[56..120].copy_from_slice(&st.file_name);
                            space.check_writable(a[2], raw.len()).map_err(|_| -14)?;
                            space.copy_to_user(a[2], &raw).map_err(|_| -14)?;
                            Ok(0)
                        }
                        0x8008_1272 => {
                            // BLKGETSIZE64
                            let sz: u64 = {
                                let slot = self.shared.loop0.borrow();
                                if let Some(st) = slot.as_ref() {
                                    let filesystem = fs.as_deref_mut().ok_or(-19)?;
                                    let (_, meta) =
                                        filesystem.metadata(&st.backing).map_err(fs_error)?;
                                    let avail = meta.size.saturating_sub(st.offset);
                                    if st.sizelimit > 0 {
                                        avail.min(st.sizelimit)
                                    } else {
                                        avail
                                    }
                                } else {
                                    300 * 1024 * 1024
                                }
                            };
                            space.check_writable(a[2], 8).map_err(|_| -14)?;
                            space
                                .copy_to_user(a[2], &sz.to_le_bytes())
                                .map_err(|_| -14)?;
                            Ok(0)
                        }
                        0x1260 => {
                            // BLKGETSIZE (512B sectors)
                            let sectors: u64 = {
                                let slot = self.shared.loop0.borrow();
                                if let Some(st) = slot.as_ref() {
                                    let filesystem = fs.as_deref_mut().ok_or(-19)?;
                                    let (_, meta) =
                                        filesystem.metadata(&st.backing).map_err(fs_error)?;
                                    meta.size.saturating_sub(st.offset) / 512
                                } else {
                                    (300 * 1024 * 1024) / 512
                                }
                            };
                            space.check_writable(a[2], 8).map_err(|_| -14)?;
                            space
                                .copy_to_user(a[2], &sectors.to_le_bytes())
                                .map_err(|_| -14)?;
                            Ok(0)
                        }
                        0x1268 | 0x8008_1270 => {
                            // BLKSSZGET / BLKBSZGET
                            let val: u32 = if cmd == 0x1268 { 512 } else { 4096 };
                            space.check_writable(a[2], 4).map_err(|_| -14)?;
                            space
                                .copy_to_user(a[2], &val.to_le_bytes())
                                .map_err(|_| -14)?;
                            Ok(0)
                        }
                        0x125e => {
                            // BLKROGET
                            let ro: i32 = self
                                .shared
                                .loop0
                                .borrow()
                                .as_ref()
                                .map_or(0, |st| i32::from(st.flags & 1 != 0));
                            space.check_writable(a[2], 4).map_err(|_| -14)?;
                            space
                                .copy_to_user(a[2], &ro.to_le_bytes())
                                .map_err(|_| -14)?;
                            Ok(0)
                        }
                        0x125d => Ok(0), // BLKROSET
                        _ => Err(-25),
                    },
                    _ => Err(-25),
                }
            }
            80 => {
                let description = self.table.description(descriptor).map_err(fd_error)?;
                let (device, data) = self.stat_target(fs, &description.object)?;
                Self::write_stat(space, a[1], device, &data)
            }
            79 => {
                let flags = a[3] as u32;
                if flags & !(AT_SYMLINK_NOFOLLOW | AT_NO_AUTOMOUNT | AT_EMPTY_PATH) != 0 {
                    return Err(-22);
                }
                let (device, data) = self.stat_at_target(
                    fs,
                    space,
                    a[0] as u32 as i32,
                    a[1],
                    flags & AT_EMPTY_PATH != 0,
                    flags & AT_SYMLINK_NOFOLLOW != 0,
                )?;
                Self::write_stat(space, a[2], device, &data)
            }
            291 => {
                let flags = a[2] as u32;
                let mask = a[3] as u32;
                if flags
                    & !(AT_SYMLINK_NOFOLLOW | AT_NO_AUTOMOUNT | AT_EMPTY_PATH | AT_STATX_SYNC_TYPE)
                    != 0
                    || (flags & AT_STATX_SYNC_TYPE) == AT_STATX_SYNC_TYPE
                    || mask & STATX_RESERVED != 0
                {
                    return Err(-22);
                }
                let (device, data) = self.stat_at_target(
                    fs,
                    space,
                    a[0] as u32 as i32,
                    a[1],
                    flags & AT_EMPTY_PATH != 0,
                    flags & AT_SYMLINK_NOFOLLOW != 0,
                )?;
                Self::write_statx(space, a[4], device, &data)
            }
            61 => {
                let mut description = self.table.description(descriptor).map_err(fd_error)?;
                let Target::Node { node, path } = &description.object else {
                    return Err(-20);
                };
                if !node.is_directory() {
                    return Err(-20);
                }
                if path
                    .with_bytes(|p| Self::validate_directory(fs, p, Some(node)))
                    .is_err()
                {
                    return Err(-2);
                }
                let filesystem = fs.as_deref_mut().ok_or(-19)?;
                let entries = path
                    .with_bytes(|p| filesystem.read_dir(node, p))
                    .map_err(fs_error)?;
                let index = usize::try_from(description.offset).map_err(|_| -22)?;
                if index >= entries.len() {
                    return Ok(0);
                }
                let capacity = (a[2] as u32 as usize).min(4096);
                let mut buffer = [0u8; 4096];
                let mut used = 0;
                let mut next = index;
                for entry in &entries[index..] {
                    let kind = metadata::dirent_type(entry.file_type()).ok_or(-5)?;
                    let Some(size) = metadata::dirent_bytes(
                        &mut buffer[used..capacity],
                        entry.inode(),
                        (next + 1) as i64,
                        kind,
                        entry.name(),
                    ) else {
                        break;
                    };
                    let copied = a[1].checked_add(used).is_some_and(|address| {
                        space.check_writable(address, size).is_ok()
                            && space
                                .copy_to_user(address, &buffer[used..used + size])
                                .is_ok()
                    });
                    if !copied {
                        return if used == 0 { Err(-14) } else { Ok(used as i64) };
                    }
                    used += size;
                    next += 1;
                    // d_off denotes the next validated entry. A later user
                    // fault returns the successful prefix, preserving its
                    // shared cursor rather than replaying copied records.
                    description.offset = next as u64;
                }
                if used == 0 {
                    return Err(-22);
                }
                Ok(used as i64)
            }
            17 => {
                Self::validate_directory(fs, &self.cwd, self.cwd_node.as_ref())?;
                let count = self.cwd.len() + 1;
                if a[1] < count {
                    return Err(-34);
                }
                space.check_writable(a[0], count).map_err(|_| -14)?;
                space.copy_to_user(a[0], &self.cwd).map_err(|_| -14)?;
                space
                    .copy_to_user(a[0] + self.cwd.len(), &[0])
                    .map_err(|_| -14)?;
                Ok(count as i64)
            }
            23 => self
                .table
                .duplicate_limited(descriptor, nofile)
                .map(|fd| fd as i64)
                .map_err(fd_error),
            24 => {
                let new = a[1] as u32 as i32 as usize;
                if descriptor == new || a[2] as u32 & !0x80000 != 0 {
                    return Err(-22);
                }
                self.table
                    .duplicate_to_limited(descriptor, new, a[2] as u32 != 0, nofile)
                    .map(|fd| fd as i64)
                    .map_err(fd_error)
            }
            49 => {
                let path = self.path(fs, space, a[0], -100)?;
                self.check_path_access(fs, &path, self.cred.fsuid, self.cred.fsgid, false)?;
                let filesystem = fs.as_deref_mut().ok_or(-19)?;
                let node = filesystem.lookup(&path).map_err(fs_error)?;
                if !node.is_directory() {
                    return Err(-20);
                }
                let (_, meta) = filesystem.metadata(&node).map_err(fs_error)?;
                if !dac_allows(self.cred.fsuid, self.cred.fsgid, &meta, 1) {
                    return Err(-13);
                }
                self.cwd = Self::canonical(&path)?;
                self.cwd_node = Some(node);
                Ok(0)
            }
            50 => {
                let description = self.table.description(descriptor).map_err(fd_error)?;
                let Target::Node { node, path } = &description.object else {
                    return Err(-20);
                };
                if !node.is_directory() {
                    return Err(-20);
                }
                let next_cwd = path.with_bytes(Self::canonical)?;
                let next_node = node.clone();
                let (_, meta) = fs
                    .as_deref_mut()
                    .ok_or(-19)?
                    .metadata(&next_node)
                    .map_err(fs_error)?;
                if !dac_allows(self.cred.fsuid, self.cred.fsgid, &meta, 1) {
                    return Err(-13);
                }
                self.cwd = next_cwd;
                self.cwd_node = Some(next_node);
                Ok(0)
            }
            223 => {
                let description = self.table.description(descriptor).map_err(fd_error)?;
                match &description.object {
                    Target::Input
                    | Target::Output
                    | Target::Pipe(_)
                    | Target::Socket(_)
                    | Target::EventFd(_)
                    | Target::TimerFd(_)
                    | Target::Epoll(_)
                    | Target::PidFd { .. }
                    | Target::Mqueue(_)
                    | Target::SignalFd(_)
                    | Target::Inotify(_)
                    | Target::Fanotify(_)
                    | Target::AnonHandle(_) => {
                        return Err(-29);
                    }
                    Target::Node { node, .. } if node.memory_device().is_some() => {
                        return Err(-29);
                    }
                    Target::Node { .. } => {}
                }
                let len = a[2] as i64;
                let advice = a[3] as u32 as i32;
                if len < 0 || !(0..=5).contains(&advice) {
                    return Err(-22);
                }
                Ok(0)
            }
            19 => {
                // eventfd2(initval, flags)
                use crate::event_io::{EventFd, EFD_CLOEXEC, EFD_NONBLOCK, EFD_SEMAPHORE};
                let initval = a[0] as u32;
                let flags = a[1] as u32;
                if flags & !(EFD_SEMAPHORE | EFD_NONBLOCK | EFD_CLOEXEC) != 0 {
                    return Err(-22);
                }
                let efd = Rc::try_new(RefCell::new(EventFd::new(
                    initval,
                    flags & EFD_SEMAPHORE != 0,
                )))
                .map_err(|_| -12i64)?;
                let status_flags = 2 | (flags & EFD_NONBLOCK);
                self.table
                    .open_limited(
                        pool,
                        Target::EventFd(efd),
                        status_flags,
                        flags & EFD_CLOEXEC != 0,
                        nofile,
                    )
                    .map(|fd| fd as i64)
                    .map_err(fd_error)
            }
            20 => {
                // epoll_create1(flags)
                use crate::event_io::{EpollInstance, EPOLL_CLOEXEC};
                let flags = a[0] as u32;
                if flags & !EPOLL_CLOEXEC != 0 {
                    return Err(-22);
                }
                let ep = Rc::try_new(RefCell::new(EpollInstance::new())).map_err(|_| -12i64)?;
                self.table
                    .open_limited(
                        pool,
                        Target::Epoll(ep),
                        2,
                        flags & EPOLL_CLOEXEC != 0,
                        nofile,
                    )
                    .map(|fd| fd as i64)
                    .map_err(fd_error)
            }
            21 => {
                // epoll_ctl(epfd, op, fd, event)
                use crate::event_io::{EPOLL_CTL_ADD, EPOLL_CTL_DEL, EPOLL_CTL_MOD};
                let epfd_raw = a[0] as u32 as i32;
                let op = a[1] as u32 as i32;
                let fd_raw = a[2] as u32 as i32;
                let event_ptr = a[3];
                if epfd_raw < 0 || fd_raw < 0 {
                    return Err(-9);
                }
                let epfd = epfd_raw as usize;
                let fd = fd_raw as usize;
                let epoll = {
                    let desc = self.table.description(epfd).map_err(fd_error)?;
                    let Target::Epoll(ep) = &desc.object else {
                        return Err(-22);
                    };
                    ep.clone()
                };
                let target_desc = self.table.description(fd).map_err(fd_error)?;
                if epfd == fd {
                    return Err(-22);
                }
                if matches!(target_desc.object, Target::Node { .. }) {
                    // Linux epoll_ctl rejects regular files/directories with EPERM.
                    return Err(-1);
                }
                let child_epoll = match &target_desc.object {
                    Target::Epoll(child) => Some(child.clone()),
                    _ => None,
                };
                drop(target_desc);
                let (events, data) = if op == EPOLL_CTL_ADD || op == EPOLL_CTL_MOD {
                    let mut raw = [0u8; 16];
                    if space.check_readable(event_ptr, 16).is_err()
                        || space.copy_from_user(event_ptr, &mut raw).is_err()
                    {
                        return Err(-14);
                    }
                    (
                        u32::from_le_bytes(raw[0..4].try_into().unwrap()),
                        u64::from_le_bytes(raw[8..16].try_into().unwrap()),
                    )
                } else if op == EPOLL_CTL_DEL {
                    (0, 0)
                } else {
                    return Err(-22);
                };
                if op == EPOLL_CTL_ADD {
                    if let Some(child_ep) = child_epoll {
                        if Rc::ptr_eq(&epoll, &child_ep) {
                            return Err(-22);
                        }
                        if self.epoll_reaches(&child_ep, &epoll, 0) {
                            return Err(-40); // ELOOP
                        }
                        let down = self.epoll_down_depth(&child_ep, 0);
                        let up = self.epoll_up_depth(&epoll, 0);
                        if down + up + 1 > 4 {
                            return Err(-22); // EINVAL: Linux EP_MAX_NESTS = 4 (5 links rejected)
                        }
                    }
                }
                epoll.borrow_mut().ctl(op, fd_raw, events, data)?;
                Ok(0)
            }
            32 => {
                // flock(fd, operation)
                let _ = self.table.description(descriptor).map_err(fd_error)?;
                let op = a[1] as u32 as i32;
                let base = op & !4; // strip LOCK_NB(4)
                if !matches!(base, 1 | 2 | 8) {
                    return Err(-22);
                }
                Ok(0)
            }
            85 => {
                // timerfd_create(clockid, flags)
                use crate::event_io::{TimerFd, TFD_CLOEXEC, TFD_NONBLOCK};
                let clockid = a[0] as u32 as i32;
                let flags = a[1] as u32;
                if !matches!(clockid, 0 | 1 | 7) {
                    return Err(-22);
                }
                if flags & !(TFD_NONBLOCK | TFD_CLOEXEC) != 0 {
                    return Err(-22);
                }
                let tfd = Rc::try_new(RefCell::new(TimerFd::new(clockid))).map_err(|_| -12i64)?;
                self.table
                    .open_limited(
                        pool,
                        Target::TimerFd(tfd),
                        flags & TFD_NONBLOCK,
                        flags & TFD_CLOEXEC != 0,
                        nofile,
                    )
                    .map(|fd| fd as i64)
                    .map_err(fd_error)
            }
            86 => {
                // timerfd_settime(fd, flags, new_value, old_value)
                let flags = a[1] as u32;
                let new_ptr = a[2];
                let old_ptr = a[3];
                let tfd = {
                    let desc = self.table.description(descriptor).map_err(fd_error)?;
                    let Target::TimerFd(tfd) = &desc.object else {
                        return Err(-22);
                    };
                    tfd.clone()
                };
                let mut raw = [0u8; 32];
                if space.check_readable(new_ptr, 32).is_err()
                    || space.copy_from_user(new_ptr, &mut raw).is_err()
                {
                    return Err(-14);
                }
                if old_ptr != 0 && space.check_writable(old_ptr, 32).is_err() {
                    return Err(-14);
                }
                let old = tfd.borrow_mut().settime(flags, &raw)?;
                if old_ptr != 0 && space.copy_to_user(old_ptr, &old).is_err() {
                    return Err(-14);
                }
                Ok(0)
            }
            87 => {
                // timerfd_gettime(fd, curr_value)
                let curr_ptr = a[1];
                let tfd = {
                    let desc = self.table.description(descriptor).map_err(fd_error)?;
                    let Target::TimerFd(tfd) = &desc.object else {
                        return Err(-22);
                    };
                    tfd.clone()
                };
                let curr = tfd.borrow().gettime()?;
                if space.check_writable(curr_ptr, 32).is_err()
                    || space.copy_to_user(curr_ptr, &curr).is_err()
                {
                    return Err(-14);
                }
                Ok(0)
            }
            439 => {
                // faccessat2(dirfd, pathname, mode, flags)
                let mode = a[2] as u32;
                let flags = a[3] as u32;
                if mode & !7 != 0 || flags & !(0x100 | 0x200 | 0x1000) != 0 {
                    return Err(-22);
                }
                let (uid, gid) = if flags & 0x200 != 0 {
                    (self.cred.euid, self.cred.egid)
                } else {
                    (self.cred.uid, self.cred.gid)
                };
                let path = self.path(fs, space, a[1], a[0] as u32 as i32)?;
                self.check_path_access(fs, &path, uid, gid, false)?;
                let filesystem = fs.as_deref_mut().ok_or(-19)?;
                let node = if flags & AT_SYMLINK_NOFOLLOW != 0 {
                    filesystem.lookup_nofollow(&path).map_err(fs_error)?
                } else {
                    filesystem.lookup(&path).map_err(fs_error)?
                };
                if mode & 2 != 0
                    && (!filesystem.writable(&node) || filesystem.is_path_readonly(&path))
                {
                    return Err(-30);
                }
                let (_, meta) = filesystem.metadata(&node).map_err(fs_error)?;
                if !dac_allows(uid, gid, &meta, mode & 7) {
                    return Err(-13);
                }
                Ok(0)
            }
            452 => {
                // fchmodat2(dirfd, pathname, mode, flags)
                let flags = a[3] as u32;
                if flags & !0x100 != 0 {
                    return Err(-22);
                }
                if flags & 0x100 != 0 {
                    return Err(-95);
                }
                let path = self.path(fs, space, a[1], a[0] as u32 as i32)?;
                self.check_path_access(fs, &path, self.cred.fsuid, self.cred.fsgid, false)?;
                let filesystem = fs.as_deref_mut().ok_or(-19)?;
                let node = filesystem.lookup(&path).map_err(fs_error)?;
                if filesystem.is_path_readonly(&path) {
                    return Err(-30);
                }
                let (_, meta) = filesystem.metadata(&node).map_err(fs_error)?;
                if self.cred.fsuid != 0 && self.cred.fsuid != meta.uid {
                    return Err(-1);
                }
                filesystem.chmod(&node, a[2] as u32).map_err(fs_error)?;
                self.inotify_emit(
                    filesystem,
                    &path,
                    Some(&node),
                    gensokyo::inotify::IN_ATTRIB,
                    0,
                );
                Ok(0)
            }
            56 => {
                const O_NOCTTY: u32 = 0x100;
                const O_DSYNC: u32 = 0x1000;
                const O_DIRECT: u32 = 0x4000;
                const O_NOATIME: u32 = 0x40000;
                const O_SYNC_HI: u32 = 0x100000;
                const O_PATH: u32 = 0x200000;
                let flags = a[2] as u32;
                if flags & O_PATH == 0 && flags & 3 == 3 {
                    return Err(-22);
                }
                if flags
                    & !(3
                        | 0x40
                        | 0x80
                        | O_NOCTTY
                        | 0x200
                        | 0x400
                        | 0x800
                        | O_DSYNC
                        | O_DIRECT
                        | 0x8000
                        | 0x10000
                        | 0x20000
                        | O_NOATIME
                        | 0x80000
                        | O_SYNC_HI
                        | O_PATH)
                    != 0
                {
                    return Err(-22);
                }
                // Explicit subset: no read-only truncation or O_CREAT directory.
                if flags & O_PATH == 0 && flags & 0x200 != 0 && flags & 3 == 0 {
                    return Err(-22);
                }
                if flags & O_PATH == 0 && flags & (0x40 | 0x10000) == (0x40 | 0x10000) {
                    return Err(-22);
                }
                self.table
                    .check_open_capacity_limited(pool, nofile)
                    .map_err(fd_error)?;
                let mut path = self.path(fs, space, a[1], a[0] as u32 as i32)?;
                // Allocation may precede validation, but the normalized bytes
                // are used only after lookup/create validates every component.
                let mut stored_path = Self::canonical(&path)?;
                // Follow `/proc/self/fd/<N>` and `/proc/<pid>/fd/<N>` magic links.
                if let Some(fd_str) = stored_path.strip_prefix(b"/proc/self/fd/").or_else(|| {
                    stored_path.strip_prefix(b"/proc/").and_then(|rest| {
                        let slash = rest.iter().position(|&b| b == b'/')?;
                        let pid_bytes = &rest[..slash];
                        if !pid_bytes.is_empty() && pid_bytes.iter().all(|b| b.is_ascii_digit()) {
                            rest[slash + 1..].strip_prefix(b"fd/")
                        } else {
                            None
                        }
                    })
                }) {
                    if !fd_str.is_empty() && fd_str.iter().all(|b| b.is_ascii_digit()) {
                        if let Some(fd_num) = core::str::from_utf8(fd_str)
                            .ok()
                            .and_then(|s| s.parse::<usize>().ok())
                        {
                            let desc = self.table.description(fd_num).map_err(|_| -2i64)?;
                            if let Target::Node { path: target_p, .. } = &desc.object {
                                path = target_p.to_vec();
                                stored_path = Self::canonical(&path)?;
                            }
                        }
                    }
                }
                self.check_path_access(fs, &path, self.cred.fsuid, self.cred.fsgid, false)?;
                let is_opath = flags & O_PATH != 0;
                let nofollow = flags & 0x20000 != 0;
                let creat_excl = !is_opath && flags & (0x40 | 0x80) == (0x40 | 0x80);
                // Enforce MS_NOSYMFOLLOW on mounted subtrees when following symlinks,
                // and resolve final symlink target into `stored_path` for `realpath()`.
                if !nofollow {
                    let filesystem = fs.as_deref_mut().ok_or(-19)?;
                    if let Ok(nf_node) = filesystem.lookup_nofollow(&path) {
                        if nf_node.is_symlink() {
                            if !is_opath && filesystem.is_path_nosymfollow(&path) {
                                return Err(-40); // ELOOP
                            }
                            if let Ok(target) = filesystem.read_link(&nf_node) {
                                let resolved = if target.starts_with(b"/") {
                                    target
                                } else {
                                    let mut base = stored_path.clone();
                                    if let Some(sl) = base.iter().rposition(|&b| b == b'/') {
                                        base.truncate(sl + 1);
                                    } else {
                                        base.clear();
                                        base.push(b'/');
                                    }
                                    base.extend_from_slice(&target);
                                    base
                                };
                                if let Ok(c) = Self::canonical(&resolved) {
                                    stored_path = c;
                                }
                            }
                        }
                    }
                }
                let mut created = false;
                let node = if nofollow || creat_excl {
                    let lookup_res = fs.as_deref_mut().ok_or(-19)?.lookup_nofollow(&path);
                    match lookup_res {
                        Ok(node) => {
                            if creat_excl {
                                return Err(-17);
                            }
                            if nofollow && !is_opath && node.is_symlink() {
                                return Err(-40);
                            }
                            node
                        }
                        Err(FsError::NotFound) if !is_opath && flags & 0x40 != 0 => {
                            self.check_path_access(
                                fs,
                                &path,
                                self.cred.fsuid,
                                self.cred.fsgid,
                                true,
                            )?;
                            let filesystem = fs.as_deref_mut().ok_or(-19)?;
                            let node = filesystem
                                .create(&path, Kind::File, a[3] as u32 & 0o7777 & !self.umask)
                                .map_err(fs_error)?;
                            self.stamp_owner(filesystem, &path, &node, false);
                            created = true;
                            node
                        }
                        Err(error) => return Err(fs_error(error)),
                    }
                } else {
                    let lookup_res = fs.as_deref_mut().ok_or(-19)?.lookup(&path);
                    match lookup_res {
                        Ok(node) => node,
                        Err(FsError::NotFound) if !is_opath && flags & 0x40 != 0 => {
                            self.check_path_access(
                                fs,
                                &path,
                                self.cred.fsuid,
                                self.cred.fsgid,
                                true,
                            )?;
                            let filesystem = fs.as_deref_mut().ok_or(-19)?;
                            let node = filesystem
                                .create(&path, Kind::File, a[3] as u32 & 0o7777 & !self.umask)
                                .map_err(fs_error)?;
                            self.stamp_owner(filesystem, &path, &node, false);
                            created = true;
                            node
                        }
                        Err(error) => return Err(fs_error(error)),
                    }
                };
                let filesystem = fs.as_deref_mut().ok_or(-19)?;
                if flags & 0x10000 != 0 && !node.is_directory() {
                    return Err(-20);
                }
                if !is_opath && flags & (3 | 0x40) != 0 && node.is_directory() {
                    return Err(-21);
                }
                if !is_opath && !created && self.cred.fsuid != 0 {
                    let want = match flags & 3 {
                        0 => 4,
                        1 => 2,
                        _ => 6,
                    };
                    let (_, meta) = filesystem.metadata(&node).map_err(fs_error)?;
                    if !dac_allows(self.cred.fsuid, self.cred.fsgid, &meta, want) {
                        return Err(-13);
                    }
                    if flags & O_NOATIME != 0 && meta.uid != self.cred.fsuid {
                        return Err(-1);
                    }
                }
                if node.is_fifo() {
                    let (dev, meta) = filesystem.metadata(&node).map_err(fs_error)?;
                    let acc = flags & 3;
                    let nonblock = flags & 0x800 != 0;
                    let channel = {
                        let mut fifos = self.shared.fifos.borrow_mut();
                        if let Some((_, ch)) = fifos.iter().find(|(k, _)| *k == (dev, meta.inode)) {
                            ch.clone()
                        } else {
                            let ch =
                                gensokyo::pipe::FifoChannel::new(meta.inode).map_err(|_| -12i64)?;
                            fifos.try_reserve(1).map_err(|_| -12i64)?;
                            fifos.push(((dev, meta.inode), ch.clone()));
                            ch
                        }
                    };
                    if acc == 1 && nonblock && channel.readers() == 0 {
                        return Err(-6);
                    }
                    let endpoint = channel.open(acc != 1, acc != 0);
                    return self
                        .table
                        .open_limited(
                            pool,
                            Target::Pipe(endpoint),
                            flags & !(0x80000 | 0x40 | 0x80 | 0x200),
                            flags & 0x80000 != 0,
                            nofile,
                        )
                        .map(|fd| fd as i64)
                        .map_err(fd_error);
                }
                if flags & 3 != 0
                    && (!filesystem.writable(&node) || filesystem.is_path_readonly(&stored_path))
                {
                    return Err(-30);
                }
                if flags & 0x200 != 0
                    && node.memory_device().is_none()
                    && !matches!(node, Node::Device(gensokyo::fs::vfs::DeviceKind::Loop0))
                {
                    filesystem.truncate(&node, 0).map_err(fs_error)?;
                }
                if created {
                    self.inotify_emit(
                        filesystem,
                        &stored_path,
                        Some(&node),
                        gensokyo::inotify::IN_CREATE,
                        0,
                    );
                }
                self.inotify_emit(
                    filesystem,
                    &stored_path,
                    Some(&node),
                    gensokyo::inotify::IN_OPEN,
                    0,
                );
                self.table
                    .open_limited(
                        pool,
                        Target::Node {
                            node,
                            path: NodePath::Owned(stored_path),
                        },
                        flags & !(0x80000 | 0x40 | 0x80 | 0x200),
                        flags & 0x80000 != 0,
                        nofile,
                    )
                    .map(|fd| fd as i64)
                    .map_err(fd_error)
            }
            57 => {
                if let Ok(desc) = self.table.description(descriptor) {
                    if let Target::Node { node, path } = &desc.object {
                        let mask = if desc.status_flags & 3 != 0 {
                            gensokyo::inotify::IN_CLOSE_WRITE
                        } else {
                            gensokyo::inotify::IN_CLOSE_NOWRITE
                        };
                        let node_clone = node.clone();
                        let path_clone = path.clone();
                        drop(desc);
                        if let Some(filesystem) = fs.as_deref_mut() {
                            path_clone.with_bytes(|p| {
                                self.inotify_emit(filesystem, p, Some(&node_clone), mask, 0);
                            });
                        }
                    }
                }
                self.table.close(descriptor).map_err(fd_error)?;
                Ok(0)
            }
            62 => {
                let mut description = self.table.description(descriptor).map_err(fd_error)?;
                let Target::Node { node, .. } = &description.object else {
                    return Err(-29);
                };
                if node.memory_device().is_some()
                    || matches!(node, Node::Device(gensokyo::fs::vfs::DeviceKind::Loop0))
                {
                    // Linux VFS accepts SEEK_SET through SEEK_HOLE, and
                    // null_lseek resets the position regardless of offset.
                    if a[2] as u32 > 4 {
                        return Err(-22);
                    }
                    description.offset = 0;
                    return Ok(0);
                }
                let directory = node.is_directory();
                let base = match a[2] as u32 {
                    0 => 0,
                    1 => description.offset as i128,
                    2 if !directory => {
                        fs.as_deref_mut()
                            .ok_or(-19)?
                            .metadata(node)
                            .map_err(fs_error)?
                            .1
                            .size as i128
                    }
                    _ => return Err(-22),
                };
                let new = base + (a[1] as i64 as i128);
                if new < 0 {
                    return Err(-22);
                }
                if new > i64::MAX as i128 {
                    return Err(-75);
                }
                description.offset = new as u64;
                Ok(new as i64)
            }
            63 => {
                let mut description = self.table.description(descriptor).map_err(fd_error)?;
                if description.status_flags & 3 == 1 {
                    return Err(-9);
                }
                if let Target::Fanotify(inst) = &description.object {
                    let inst = inst.clone();
                    let event_f_flags = inst.borrow().event_f_flags;
                    drop(description);
                    let count = a[2].min(4096);
                    if count < gensokyo::fanotify::FAN_EVENT_METADATA_LEN {
                        return Err(-22);
                    }
                    let mut out = [0u8; 4096];
                    let mut written = 0usize;
                    while written + gensokyo::fanotify::FAN_EVENT_METADATA_LEN <= count {
                        let Some(ev) = inst.borrow_mut().pop_event() else {
                            break;
                        };
                        let ev_fd = if let Some(filesystem) = fs.as_deref_mut() {
                            if let Ok(node) = filesystem.lookup(&ev.path) {
                                let status = event_f_flags & (3 | 0x800);
                                let cloexec = event_f_flags & 0x80000 != 0;
                                match self.table.open_limited(
                                    pool,
                                    Target::Node {
                                        node,
                                        path: NodePath::Owned(ev.path.clone()),
                                    },
                                    status,
                                    cloexec,
                                    nofile,
                                ) {
                                    Ok(fd) => fd as i32,
                                    Err(_) => gensokyo::fanotify::FAN_NOFD,
                                }
                            } else {
                                gensokyo::fanotify::FAN_NOFD
                            }
                        } else {
                            gensokyo::fanotify::FAN_NOFD
                        };
                        let rec = gensokyo::fanotify::encode_metadata(ev.mask, ev_fd, ev.pid);
                        out[written..written + rec.len()].copy_from_slice(&rec);
                        written += rec.len();
                    }
                    if written == 0 {
                        return Err(-11);
                    }
                    if space.check_writable(a[1], written).is_err()
                        || space.copy_to_user(a[1], &out[..written]).is_err()
                    {
                        return Err(-14);
                    }
                    return Ok(written as i64);
                }
                let Target::Node { node, .. } = &description.object else {
                    return Err(if matches!(&description.object, Target::Input) {
                        -95
                    } else {
                        -9
                    });
                };
                if node.is_directory() {
                    return Err(-21);
                }
                let read = Self::read_file(fs, space, node, description.offset, a[1], a[2])?;
                let is_mem_dev = node.memory_device().is_some();
                if !is_mem_dev {
                    description.offset += read as u64;
                }
                if self.shared.inotify_hub.borrow().has_watches()
                    || self.shared.fanotify_hub.borrow().has_marks()
                {
                    let info = if let Target::Node { node, path } = &description.object {
                        Some((node.clone(), path.clone()))
                    } else {
                        None
                    };
                    if let (Some(filesystem), Some((node_clone, path_bytes))) =
                        (fs.as_deref_mut(), info)
                    {
                        path_bytes.with_bytes(|p| {
                            self.inotify_emit(
                                filesystem,
                                p,
                                Some(&node_clone),
                                gensokyo::inotify::IN_ACCESS,
                                0,
                            );
                        });
                    }
                }
                Ok(read as i64)
            }
            64 | 66 => {
                let description = self.table.description(descriptor).map_err(fd_error)?;
                match &description.object {
                    Target::Pipe(_) => unreachable!("pipe IO is intercepted before file dispatch"),
                    Target::Input => Err(-9),
                    Target::Socket(_)
                    | Target::EventFd(_)
                    | Target::TimerFd(_)
                    | Target::Epoll(_)
                    | Target::PidFd { .. }
                    | Target::Mqueue(_)
                    | Target::SignalFd(_)
                    | Target::Inotify(_)
                    | Target::Fanotify(_)
                    | Target::AnonHandle(_) => Err(-95),
                    Target::Node { .. } => {
                        if description.status_flags & 3 == 0 {
                            return Err(-9);
                        }
                        drop(description);
                        self.write_file(fs, space, request, None)
                    }
                    Target::Output => {
                        drop(description);
                        Ok(crate::syscall::standalone_file(
                            crate::syscall::FileRequest {
                                number: request.number,
                                args: [1, a[1], a[2], 0, 0, 0],
                            },
                            space,
                        ))
                    }
                }
            }
            crate::syscall::SYS_INOTIFY_INIT1 => {
                use gensokyo::inotify::{InotifyInstance, IN_CLOEXEC, IN_NONBLOCK};
                let flags = a[0] as u32;
                if flags & !(IN_NONBLOCK | IN_CLOEXEC) != 0 {
                    return Err(-22);
                }
                let inst = Rc::try_new(RefCell::new(InotifyInstance::new())).map_err(|_| -12i64)?;
                self.shared.inotify_hub.borrow_mut().register(&inst)?;
                self.table
                    .open_limited(
                        pool,
                        Target::Inotify(inst),
                        flags & IN_NONBLOCK,
                        flags & IN_CLOEXEC != 0,
                        nofile,
                    )
                    .map(|fd| fd as i64)
                    .map_err(fd_error)
            }
            crate::syscall::SYS_FANOTIFY_INIT => {
                use gensokyo::fanotify::*;
                let flags = a[0] as u32;
                let event_flags = a[1] as u32;
                if self.cred.fsuid != 0 {
                    return Err(-1);
                }
                if event_flags & 3 == 3 {
                    return Err(-22);
                }
                let class = flags & 0x0c;
                if class == 0x0c {
                    return Err(-22);
                }
                let fid_flags =
                    FAN_REPORT_FID | FAN_REPORT_DIR_FID | FAN_REPORT_NAME | FAN_REPORT_TARGET_FID;
                if (class == FAN_CLASS_CONTENT || class == FAN_CLASS_PRE_CONTENT)
                    && (flags & fid_flags != 0)
                {
                    return Err(-22);
                }
                if (flags & FAN_REPORT_NAME != 0) && (flags & FAN_REPORT_DIR_FID == 0) {
                    return Err(-22);
                }
                if (flags & FAN_REPORT_TARGET_FID != 0)
                    && (flags & (FAN_REPORT_FID | FAN_REPORT_DIR_FID | FAN_REPORT_NAME)
                        != (FAN_REPORT_FID | FAN_REPORT_DIR_FID | FAN_REPORT_NAME))
                {
                    return Err(-22);
                }
                if (flags & FAN_REPORT_PIDFD != 0) && (flags & FAN_REPORT_TID != 0) {
                    return Err(-22);
                }
                let inst = Rc::new(RefCell::new(FanotifyInstance::new(flags, event_flags)));
                self.shared.fanotify_hub.borrow_mut().register(&inst);
                self.table
                    .open_limited(
                        pool,
                        Target::Fanotify(inst),
                        if flags & FAN_NONBLOCK != 0 { 0x800 } else { 0 },
                        flags & FAN_CLOEXEC != 0,
                        nofile,
                    )
                    .map(|fd| fd as i64)
                    .map_err(fd_error)
            }
            crate::syscall::SYS_FANOTIFY_MARK => {
                use gensokyo::fanotify::*;
                let flags = a[1] as u32;
                let mask = a[2] as u64;
                let dirfd = a[3] as u32 as i32;
                let pathname_ptr = a[4];
                let inst = {
                    let desc = self.table.description(descriptor).map_err(fd_error)?;
                    let Target::Fanotify(inst) = &desc.object else {
                        return Err(-22);
                    };
                    inst.clone()
                };
                let (dev, meta, is_dir) = if pathname_ptr == 0 {
                    if dirfd == AT_FDCWD {
                        let node = self.cwd_node.clone().ok_or(-19)?;
                        let filesystem = fs.as_deref_mut().ok_or(-19)?;
                        let (d, m) = filesystem.metadata(&node).map_err(fs_error)?;
                        (d, m, node.is_directory())
                    } else {
                        let desc = self.table.description(dirfd as usize).map_err(fd_error)?;
                        let Target::Node { node, .. } = &desc.object else {
                            return Err(-22);
                        };
                        let node = node.clone();
                        drop(desc);
                        let filesystem = fs.as_deref_mut().ok_or(-19)?;
                        let (d, m) = filesystem.metadata(&node).map_err(fs_error)?;
                        (d, m, node.is_directory())
                    }
                } else {
                    let raw = self.read_user_path(space, pathname_ptr)?;
                    let path = self.resolve_path(fs, raw, dirfd)?;
                    let filesystem = fs.as_deref_mut().ok_or(-19)?;
                    let node = if flags & FAN_MARK_DONT_FOLLOW != 0 {
                        filesystem.lookup_nofollow(&path).map_err(fs_error)?
                    } else {
                        filesystem.lookup(&path).map_err(fs_error)?
                    };
                    let (d, m) = filesystem.metadata(&node).map_err(fs_error)?;
                    (d, m, node.is_directory())
                };
                if flags & FAN_MARK_ONLYDIR != 0 && !is_dir {
                    return Err(-20);
                }
                let scope = if flags & FAN_MARK_MOUNT != 0 {
                    MarkScope::Mount { dev }
                } else if flags & FAN_MARK_FILESYSTEM != 0 {
                    MarkScope::Filesystem { dev }
                } else {
                    MarkScope::Inode {
                        dev,
                        ino: meta.inode,
                    }
                };
                inst.borrow_mut().mark(flags, mask, scope, is_dir)?;
                Ok(0)
            }
            crate::syscall::SYS_USERFAULTFD => {
                const UFFD_USER_MODE_ONLY: u32 = 1;
                let flags = a[0] as u32;
                if flags & !(0x80000 | 0x800 | UFFD_USER_MODE_ONLY) != 0 {
                    return Err(-22);
                }
                self.table
                    .open_limited(
                        pool,
                        Target::AnonHandle(2),
                        flags & 0x800,
                        flags & 0x80000 != 0,
                        nofile,
                    )
                    .map(|fd| fd as i64)
                    .map_err(fd_error)
            }
            crate::syscall::SYS_OPEN_TREE => {
                const OPEN_TREE_CLONE: u32 = 1;
                const OPEN_TREE_CLOEXEC: u32 = 0x80000;
                const AT_SYMLINK_NOFOLLOW: u32 = 0x100;
                const AT_EMPTY_PATH: u32 = 0x1000;
                const AT_RECURSIVE: u32 = 0x8000;
                let dirfd = a[0] as u32 as i32;
                let flags = a[2] as u32;
                if flags
                    & !(OPEN_TREE_CLONE
                        | OPEN_TREE_CLOEXEC
                        | AT_SYMLINK_NOFOLLOW
                        | AT_EMPTY_PATH
                        | AT_RECURSIVE)
                    != 0
                {
                    return Err(-22);
                }
                let raw = self.read_user_path(space, a[1])?;
                if raw.is_empty() {
                    if flags & AT_EMPTY_PATH == 0 {
                        return Err(-2);
                    }
                } else {
                    let path = self.resolve_path(fs, raw, dirfd)?;
                    let filesystem = fs.as_deref_mut().ok_or(-19)?;
                    let _ = filesystem.lookup(&path).map_err(fs_error)?;
                }
                self.table
                    .open_limited(
                        pool,
                        Target::AnonHandle(3),
                        0x200000,
                        flags & OPEN_TREE_CLOEXEC != 0,
                        nofile,
                    )
                    .map(|fd| fd as i64)
                    .map_err(fd_error)
            }
            crate::syscall::SYS_FSOPEN => {
                const FSOPEN_CLOEXEC: u32 = 1;
                let flags = a[1] as u32;
                if flags & !FSOPEN_CLOEXEC != 0 {
                    return Err(-22);
                }
                let name = self.read_user_path(space, a[0])?;
                if !matches!(
                    name.as_slice(),
                    b"tmpfs" | b"ext4" | b"ext2" | b"vfat" | b"proc"
                ) {
                    return Err(-19);
                }
                self.table
                    .open_limited(
                        pool,
                        Target::AnonHandle(4),
                        0,
                        flags & FSOPEN_CLOEXEC != 0,
                        nofile,
                    )
                    .map(|fd| fd as i64)
                    .map_err(fd_error)
            }
            crate::syscall::SYS_FSCONFIG => {
                // fsconfig(fd, cmd, key, value, aux)
                let fd = a[0] as u32 as i32;
                let cmd = a[1] as u32;
                let key_ptr = a[2];
                let val_ptr = a[3];
                let aux = a[4] as u32 as i32;
                if fd < 0 {
                    return Err(-22);
                }
                let desc = self.table.description(fd as usize).map_err(|_| -22i64)?;
                if !matches!(desc.object, Target::AnonHandle(4 | 5)) {
                    return Err(-22);
                }
                drop(desc);
                match cmd {
                    0 => {
                        // FSCONFIG_SET_FLAG
                        if key_ptr == 0 || val_ptr != 0 || aux != 0 {
                            return Err(-22);
                        }
                        let _ = self.read_user_path(space, key_ptr)?;
                        Ok(0)
                    }
                    1 => {
                        // FSCONFIG_SET_STRING
                        if key_ptr == 0 || val_ptr == 0 || aux != 0 {
                            return Err(-22);
                        }
                        let _ = self.read_user_path(space, key_ptr)?;
                        let _ = self.read_user_path(space, val_ptr)?;
                        Ok(0)
                    }
                    2 => {
                        // FSCONFIG_SET_BINARY
                        if key_ptr == 0 || val_ptr == 0 || aux <= 0 {
                            return Err(-22);
                        }
                        let _ = self.read_user_path(space, key_ptr)?;
                        space
                            .check_readable(val_ptr, aux as usize)
                            .map_err(|_| -14)?;
                        Ok(0)
                    }
                    3 | 4 => {
                        // FSCONFIG_SET_PATH / FSCONFIG_SET_PATH_EMPTY
                        if key_ptr == 0 || val_ptr == 0 {
                            return Err(-22);
                        }
                        if aux != AT_FDCWD {
                            if aux < 0 {
                                return Err(-22);
                            }
                            let _ = self.table.description(aux as usize).map_err(|_| -22i64)?;
                        }
                        let _ = self.read_user_path(space, key_ptr)?;
                        let _ = self.read_user_path(space, val_ptr)?;
                        Ok(0)
                    }
                    5 => {
                        // FSCONFIG_SET_FD
                        if key_ptr == 0 || val_ptr != 0 || aux < 0 {
                            return Err(-22);
                        }
                        let _ = self.read_user_path(space, key_ptr)?;
                        let _ = self.table.description(aux as usize).map_err(fd_error)?;
                        Ok(0)
                    }
                    6 | 7 => {
                        // FSCONFIG_CMD_CREATE / FSCONFIG_CMD_RECONFIGURE
                        if key_ptr != 0 || val_ptr != 0 || aux != 0 {
                            return Err(-22);
                        }
                        Ok(0)
                    }
                    _ => Err(-95),
                }
            }
            crate::syscall::SYS_FSMOUNT => {
                // fsmount(fs_fd, flags, attr_flags)
                const FSMOUNT_CLOEXEC: u32 = 1;
                let fs_fd = a[0] as u32 as i32;
                let flags = a[1] as u32;
                let attr_flags = a[2] as u32;
                if fs_fd < 0 {
                    return Err(-9);
                }
                if flags & !FSMOUNT_CLOEXEC != 0 || attr_flags & !0xff != 0 {
                    return Err(-22);
                }
                let desc = self.table.description(fs_fd as usize).map_err(fd_error)?;
                if !matches!(desc.object, Target::AnonHandle(4)) {
                    return Err(-22);
                }
                drop(desc);
                self.table
                    .open_limited(
                        pool,
                        Target::AnonHandle(3),
                        0,
                        flags & FSMOUNT_CLOEXEC != 0,
                        nofile,
                    )
                    .map(|fd| fd as i64)
                    .map_err(fd_error)
            }
            crate::syscall::SYS_MOVE_MOUNT => {
                // move_mount(from_dfd, from_path, to_dfd, to_path, flags)
                let from_dfd = a[0] as u32 as i32;
                let to_dfd = a[2] as u32 as i32;
                let flags = a[4] as u32;
                if flags & !0x77 != 0 {
                    return Err(-22);
                }
                if a[1] == 0 || a[3] == 0 {
                    return Err(-14);
                }
                let from_raw = self.read_user_path(space, a[1])?;
                let to_raw = self.read_user_path(space, a[3])?;
                if from_raw.is_empty() {
                    if flags & 0x04 == 0 {
                        return Err(-2);
                    }
                    if from_dfd != AT_FDCWD {
                        let _ = self
                            .table
                            .description(from_dfd as usize)
                            .map_err(fd_error)?;
                    }
                } else {
                    let eff_dfd = if from_dfd != AT_FDCWD
                        && self
                            .table
                            .description(from_dfd as usize)
                            .is_ok_and(|d| matches!(d.object, Target::AnonHandle(3)))
                    {
                        AT_FDCWD
                    } else {
                        from_dfd
                    };
                    let from_path = self.resolve_path(fs, from_raw, eff_dfd)?;
                    let filesystem = fs.as_deref_mut().ok_or(-19)?;
                    let _ = filesystem.lookup(&from_path).map_err(fs_error)?;
                }
                if to_raw.is_empty() {
                    if flags & 0x40 == 0 {
                        return Err(-2);
                    }
                    if to_dfd != AT_FDCWD {
                        let _ = self.table.description(to_dfd as usize).map_err(fd_error)?;
                    }
                } else {
                    let target_raw = self.resolve_path(fs, to_raw, to_dfd)?;
                    let target = Self::canonical(&target_raw)?;
                    fs.as_deref_mut()
                        .ok_or(-19)?
                        .mount_tmpfs(b"tmpfs", &target, false)
                        .map_err(fs_error)?;
                }
                Ok(0)
            }
            crate::syscall::SYS_FSPICK => {
                const FSPICK_CLOEXEC: u32 = 0x1;
                const FSPICK_SYMLINK_NOFOLLOW: u32 = 0x2;
                const FSPICK_NO_AUTOMOUNT: u32 = 0x4;
                const FSPICK_EMPTY_PATH: u32 = 0x8;
                let dirfd = a[0] as u32 as i32;
                let flags = a[2] as u32;
                if flags
                    & !(FSPICK_CLOEXEC
                        | FSPICK_SYMLINK_NOFOLLOW
                        | FSPICK_NO_AUTOMOUNT
                        | FSPICK_EMPTY_PATH)
                    != 0
                {
                    return Err(-22);
                }
                let raw = self.read_user_path(space, a[1])?;
                if raw.is_empty() {
                    if flags & FSPICK_EMPTY_PATH == 0 {
                        return Err(-2);
                    }
                } else {
                    let path = self.resolve_path(fs, raw, dirfd)?;
                    let filesystem = fs.as_deref_mut().ok_or(-19)?;
                    let _ = filesystem.lookup(&path).map_err(fs_error)?;
                }
                self.table
                    .open_limited(
                        pool,
                        Target::AnonHandle(5),
                        0,
                        flags & FSPICK_CLOEXEC != 0,
                        nofile,
                    )
                    .map(|fd| fd as i64)
                    .map_err(fd_error)
            }
            crate::syscall::SYS_MEMFD_SECRET => {
                let flags = a[0] as u32;
                if flags & !0x80000 != 0 {
                    return Err(-22);
                }
                self.table
                    .open_limited(pool, Target::AnonHandle(6), 2, flags & 0x80000 != 0, nofile)
                    .map(|fd| fd as i64)
                    .map_err(fd_error)
            }
            crate::syscall::SYS_PERF_EVENT_OPEN => {
                let attr_ptr = a[0];
                let flags = a[4] as u32;
                const PERF_FLAG_FD_CLOEXEC: u32 = 1 << 3;
                if attr_ptr == 0 {
                    return Err(-14);
                }
                let mut hdr = [0u8; 8];
                space.copy_from_user(attr_ptr, &mut hdr).map_err(|_| -14)?;
                self.table
                    .open_limited(
                        pool,
                        Target::AnonHandle(7),
                        0,
                        flags & PERF_FLAG_FD_CLOEXEC != 0,
                        nofile,
                    )
                    .map(|fd| fd as i64)
                    .map_err(fd_error)
            }
            crate::syscall::SYS_IO_URING_SETUP => {
                let entries = a[0] as u32;
                let params_ptr = a[1];
                if entries == 0 || entries > 32768 {
                    return Err(-22);
                }
                if params_ptr == 0 {
                    return Err(-14);
                }
                let mut params = [0u8; 120];
                space
                    .copy_from_user(params_ptr, &mut params)
                    .map_err(|_| -14)?;
                space.copy_to_user(params_ptr, &params).map_err(|_| -14)?;
                self.table
                    .open_limited(pool, Target::AnonHandle(8), 0, true, nofile)
                    .map(|fd| fd as i64)
                    .map_err(fd_error)
            }
            crate::syscall::SYS_BPF => {
                const BPF_MAP_CREATE: u32 = 0;
                let cmd = a[0] as u32;
                let attr_ptr = a[1];
                let size = a[2] as u32;
                if cmd != BPF_MAP_CREATE || size < 16 {
                    return Err(-22);
                }
                let mut attr = [0u8; 16];
                space.copy_from_user(attr_ptr, &mut attr).map_err(|_| -14)?;
                self.table
                    .open_limited(pool, Target::AnonHandle(9), 0, true, nofile)
                    .map(|fd| fd as i64)
                    .map_err(fd_error)
            }
            crate::syscall::SYS_INOTIFY_ADD_WATCH => {
                use gensokyo::inotify::{IN_DONT_FOLLOW, IN_ONLYDIR};
                let mask = a[2] as u32;
                let inst = {
                    let desc = self.table.description(descriptor).map_err(fd_error)?;
                    let Target::Inotify(inst) = &desc.object else {
                        return Err(-22);
                    };
                    inst.clone()
                };
                let path = self.path(fs, space, a[1], AT_FDCWD)?;
                let filesystem = fs.as_deref_mut().ok_or(-19)?;
                let node = if mask & IN_DONT_FOLLOW != 0 {
                    filesystem.lookup_nofollow(&path).map_err(fs_error)?
                } else {
                    filesystem.lookup(&path).map_err(fs_error)?
                };
                if mask & IN_ONLYDIR != 0 && !node.is_directory() {
                    return Err(-20);
                }
                let (dev, meta) = filesystem.metadata(&node).map_err(fs_error)?;
                let wd = inst.borrow_mut().add_watch(dev, meta.inode, mask)?;
                Ok(i64::from(wd))
            }
            crate::syscall::SYS_INOTIFY_RM_WATCH => {
                let wd = a[1] as u32 as i32;
                let desc = self.table.description(descriptor).map_err(fd_error)?;
                let Target::Inotify(inst) = &desc.object else {
                    return Err(-22);
                };
                inst.borrow_mut().rm_watch(wd)?;
                Ok(0)
            }
            crate::syscall::SYS_READLINKAT => self.readlinkat(fs, space, request, 0, b""),
            crate::syscall::SYS_CLOSE_RANGE => {
                let first = a[0] as u32;
                let last = a[1] as u32;
                let flags = a[2] as u32;
                const CLOSE_RANGE_UNSHARE: u32 = 2;
                const CLOSE_RANGE_CLOEXEC: u32 = 4;
                if first > last || flags & !(CLOSE_RANGE_UNSHARE | CLOSE_RANGE_CLOEXEC) != 0 {
                    return Err(-22);
                }
                let hi = (last as usize).min(gensokyo::fd::MAX_FDS - 1);
                if (first as usize) <= hi {
                    for fd in (first as usize)..=hi {
                        if flags & CLOSE_RANGE_CLOEXEC != 0 {
                            let _ = self.table.set_close_on_exec(fd, true);
                        } else {
                            let _ = self.table.close(fd);
                        }
                    }
                }
                Ok(0)
            }
            crate::syscall::SYS_ADD_KEY => {
                let key_type = self.read_user_path(space, a[0])?;
                let desc = self.read_user_path(space, a[1])?;
                let payload_ptr = a[2];
                let plen = a[3];
                let ring_id = a[4] as u32 as i32;
                let mut payload = Vec::new();
                if key_type == b"big_key" {
                    if plen >= (1 << 20) {
                        return Err(-22);
                    }
                    if plen > 0 {
                        if payload_ptr == 0 {
                            return Err(-14);
                        }
                        space.check_readable(payload_ptr, plen).map_err(|_| -14)?;
                        let keep = plen.min(64);
                        payload.resize(keep, 0);
                        space
                            .copy_from_user(payload_ptr, &mut payload)
                            .map_err(|_| -14)?;
                    }
                } else if plen > 0 {
                    if plen > 65536 {
                        return Err(-22);
                    }
                    if payload_ptr == 0 {
                        return Err(-14);
                    }
                    payload.resize(plen, 0);
                    space
                        .copy_from_user(payload_ptr, &mut payload)
                        .map_err(|_| -14)?;
                }
                let serial = self.shared.keyring.borrow_mut().add_key(
                    &key_type,
                    &desc,
                    &payload,
                    ring_id,
                    self.cred.fsuid,
                    self.cred.fsgid,
                )?;
                Ok(serial as i64)
            }
            crate::syscall::SYS_REQUEST_KEY => {
                let key_type = self.read_user_path(space, a[0])?;
                let desc = self.read_user_path(space, a[1])?;
                if a[2] != 0 {
                    let _ = self.read_user_path(space, a[2])?;
                }
                let dest_ring = a[3] as u32 as i32;
                let now_secs = crate::wall_clock::now().map_or(0, |(s, _)| s);
                let serial = self
                    .shared
                    .keyring
                    .borrow_mut()
                    .request_key(&key_type, &desc, dest_ring, now_secs)?;
                Ok(serial as i64)
            }
            crate::syscall::SYS_KEYCTL => {
                use gensokyo::keyring::*;
                let cmd = a[0] as u32 as i32;
                match cmd {
                    KEYCTL_GET_KEYRING_ID => {
                        let id = a[1] as u32 as i32;
                        let serial = self.shared.keyring.borrow().resolve_ring(id)?;
                        Ok(serial as i64)
                    }
                    KEYCTL_JOIN_SESSION_KEYRING => {
                        let name = if a[1] == 0 {
                            None
                        } else {
                            Some(self.read_user_path(space, a[1])?)
                        };
                        let serial = self.shared.keyring.borrow_mut().join_session(
                            name.as_deref(),
                            self.cred.fsuid,
                            self.cred.fsgid,
                        )?;
                        Ok(serial as i64)
                    }
                    KEYCTL_UPDATE => {
                        let id = a[1] as u32 as i32;
                        let ptr = a[2];
                        let len = a[3];
                        if len > 65536 {
                            return Err(-22);
                        }
                        let mut payload = Vec::new();
                        if len > 0 {
                            if ptr == 0 {
                                return Err(-14);
                            }
                            payload.resize(len, 0);
                            space.copy_from_user(ptr, &mut payload).map_err(|_| -14)?;
                        }
                        self.shared.keyring.borrow_mut().update(id, &payload)?;
                        Ok(0)
                    }
                    KEYCTL_REVOKE => {
                        self.shared
                            .keyring
                            .borrow_mut()
                            .revoke(a[1] as u32 as i32)?;
                        Ok(0)
                    }
                    KEYCTL_INVALIDATE => {
                        self.shared
                            .keyring
                            .borrow_mut()
                            .invalidate(a[1] as u32 as i32)?;
                        Ok(0)
                    }
                    KEYCTL_CLEAR => {
                        self.shared.keyring.borrow_mut().clear(a[1] as u32 as i32)?;
                        Ok(0)
                    }
                    KEYCTL_LINK => {
                        self.shared
                            .keyring
                            .borrow_mut()
                            .link(a[1] as u32 as i32, a[2] as u32 as i32)?;
                        Ok(0)
                    }
                    KEYCTL_UNLINK => {
                        self.shared
                            .keyring
                            .borrow_mut()
                            .unlink(a[1] as u32 as i32, a[2] as u32 as i32)?;
                        Ok(0)
                    }
                    KEYCTL_SEARCH => {
                        let ring_id = a[1] as u32 as i32;
                        let key_type = self.read_user_path(space, a[2])?;
                        let desc = self.read_user_path(space, a[3])?;
                        let dest_ring = a[4] as u32 as i32;
                        let serial = self
                            .shared
                            .keyring
                            .borrow_mut()
                            .search(ring_id, &key_type, &desc, dest_ring)?;
                        Ok(serial as i64)
                    }
                    KEYCTL_READ => {
                        let id = a[1] as u32 as i32;
                        let buf_ptr = a[2];
                        let buf_len = a[3];
                        let data = self.shared.keyring.borrow().read_key(id)?;
                        if buf_ptr != 0 && buf_len > 0 {
                            let n = data.len().min(buf_len);
                            space.check_writable(buf_ptr, n).map_err(|_| -14)?;
                            space.copy_to_user(buf_ptr, &data[..n]).map_err(|_| -14)?;
                        }
                        Ok(data.len() as i64)
                    }
                    KEYCTL_DESCRIBE => {
                        let id = a[1] as u32 as i32;
                        let buf_ptr = a[2];
                        let buf_len = a[3];
                        let data = self.shared.keyring.borrow().describe(id)?;
                        if buf_ptr != 0 && buf_len > 0 {
                            let n = data.len().min(buf_len);
                            space.check_writable(buf_ptr, n).map_err(|_| -14)?;
                            space.copy_to_user(buf_ptr, &data[..n]).map_err(|_| -14)?;
                        }
                        Ok(data.len() as i64)
                    }
                    KEYCTL_SETPERM => {
                        self.shared
                            .keyring
                            .borrow_mut()
                            .set_perm(a[1] as u32 as i32, a[2] as u32)?;
                        Ok(0)
                    }
                    KEYCTL_CHOWN => {
                        let _ = self
                            .shared
                            .keyring
                            .borrow()
                            .resolve_ring(a[1] as u32 as i32)?;
                        Ok(0)
                    }
                    KEYCTL_SET_TIMEOUT => {
                        let now_secs = crate::wall_clock::now().map_or(0, |(s, _)| s);
                        self.shared.keyring.borrow_mut().set_timeout(
                            a[1] as u32 as i32,
                            a[2] as u32,
                            now_secs,
                        )?;
                        Ok(0)
                    }
                    KEYCTL_SET_REQKEY_KEYRING => {
                        let prev = self
                            .shared
                            .keyring
                            .borrow_mut()
                            .set_reqkey_default(a[1] as u32 as i32)?;
                        Ok(prev as i64)
                    }
                    KEYCTL_GET_PERSISTENT => {
                        let ring = a[2] as u32 as i32;
                        let serial = self.shared.keyring.borrow().resolve_ring(ring)?;
                        Ok(serial as i64)
                    }
                    _ => Err(-95),
                }
            }
            crate::syscall::SYS_IO_SETUP => {
                let nr_events = a[0] as u32;
                let ctx_ptr = a[1];
                if nr_events == 0 || nr_events > 65536 {
                    return Err(-22);
                }
                if ctx_ptr == 0 {
                    return Err(-14);
                }
                let mut cur = [0u8; 8];
                space.copy_from_user(ctx_ptr, &mut cur).map_err(|_| -14)?;
                if u64::from_le_bytes(cur) != 0 {
                    return Err(-22);
                }
                let mut ctxs = self.shared.aio_ctxs.borrow_mut();
                if ctxs.len() >= 32 {
                    return Err(-11);
                }
                let n = self.shared.next_aio_id.get();
                self.shared.next_aio_id.set(n + 1);
                let id = 0x1000_0000u64 + n * 0x1000;
                space.check_writable(ctx_ptr, 8).map_err(|_| -14)?;
                space
                    .copy_to_user(ctx_ptr, &id.to_le_bytes())
                    .map_err(|_| -14)?;
                ctxs.push(AioContext {
                    id,
                    events: alloc::collections::VecDeque::new(),
                });
                Ok(0)
            }
            crate::syscall::SYS_IO_DESTROY => {
                let id = a[0] as u64;
                let mut ctxs = self.shared.aio_ctxs.borrow_mut();
                let Some(pos) = ctxs.iter().position(|c| c.id == id) else {
                    return Err(-22);
                };
                ctxs.swap_remove(pos);
                Ok(0)
            }
            crate::syscall::SYS_IO_SUBMIT => {
                let id = a[0] as u64;
                let nr = a[1] as i64;
                let iocbpp = a[2];
                if nr < 0 {
                    return Err(-22);
                }
                if !self.shared.aio_ctxs.borrow().iter().any(|c| c.id == id) {
                    return Err(-22);
                }
                if nr == 0 {
                    return Ok(0);
                }
                let mut submitted = 0i64;
                for i in 0..nr as usize {
                    let mut ptr_raw = [0u8; 8];
                    if space.copy_from_user(iocbpp + i * 8, &mut ptr_raw).is_err() {
                        return if submitted > 0 {
                            Ok(submitted)
                        } else {
                            Err(-14)
                        };
                    }
                    let cb_ptr = u64::from_le_bytes(ptr_raw) as usize;
                    let mut cb = [0u8; 64];
                    if space.copy_from_user(cb_ptr, &mut cb).is_err() {
                        return if submitted > 0 {
                            Ok(submitted)
                        } else {
                            Err(-14)
                        };
                    }
                    let aio_data = u64::from_le_bytes(cb[0..8].try_into().unwrap());
                    let opcode = u16::from_le_bytes(cb[16..18].try_into().unwrap());
                    let fildes = u32::from_le_bytes(cb[20..24].try_into().unwrap()) as i32;
                    let buf_addr = u64::from_le_bytes(cb[24..32].try_into().unwrap()) as usize;
                    let nbytes = u64::from_le_bytes(cb[32..40].try_into().unwrap()) as usize;
                    let offset = i64::from_le_bytes(cb[40..48].try_into().unwrap());
                    if fildes < 0 {
                        return if submitted > 0 {
                            Ok(submitted)
                        } else {
                            Err(-9)
                        };
                    }
                    let res: i64 = match opcode {
                        0 => {
                            // IOCB_CMD_PREAD
                            if offset < 0 {
                                return if submitted > 0 {
                                    Ok(submitted)
                                } else {
                                    Err(-22)
                                };
                            }
                            let Ok(desc) = self.table.description(fildes as usize) else {
                                return if submitted > 0 {
                                    Ok(submitted)
                                } else {
                                    Err(-9)
                                };
                            };
                            if desc.status_flags & 3 == 1 {
                                return if submitted > 0 {
                                    Ok(submitted)
                                } else {
                                    Err(-9)
                                };
                            }
                            let Target::Node { node, .. } = &desc.object else {
                                return if submitted > 0 {
                                    Ok(submitted)
                                } else {
                                    Err(-22)
                                };
                            };
                            let node = node.clone();
                            drop(desc);
                            if nbytes > 0 && space.check_writable(buf_addr, nbytes).is_err() {
                                return if submitted > 0 {
                                    Ok(submitted)
                                } else {
                                    Err(-14)
                                };
                            }
                            let Some(filesystem) = fs.as_deref_mut() else {
                                return Err(-19);
                            };
                            let mut tmp = alloc::vec![0u8; nbytes.min(65536)];
                            match filesystem.read_at(&node, offset as u64, &mut tmp) {
                                Ok(n) => {
                                    if n > 0 && space.copy_to_user(buf_addr, &tmp[..n]).is_err() {
                                        -14
                                    } else {
                                        n as i64
                                    }
                                }
                                Err(e) => fs_error(e),
                            }
                        }
                        1 => {
                            // IOCB_CMD_PWRITE
                            if offset < 0 {
                                return if submitted > 0 {
                                    Ok(submitted)
                                } else {
                                    Err(-22)
                                };
                            }
                            let Ok(desc) = self.table.description(fildes as usize) else {
                                return if submitted > 0 {
                                    Ok(submitted)
                                } else {
                                    Err(-9)
                                };
                            };
                            if desc.status_flags & 3 == 0 {
                                return if submitted > 0 {
                                    Ok(submitted)
                                } else {
                                    Err(-9)
                                };
                            }
                            let Target::Node { node, .. } = &desc.object else {
                                return if submitted > 0 {
                                    Ok(submitted)
                                } else {
                                    Err(-22)
                                };
                            };
                            let node = node.clone();
                            drop(desc);
                            let mut tmp = alloc::vec![0u8; nbytes.min(65536)];
                            if !tmp.is_empty() && space.copy_from_user(buf_addr, &mut tmp).is_err()
                            {
                                return if submitted > 0 {
                                    Ok(submitted)
                                } else {
                                    Err(-14)
                                };
                            }
                            let Some(filesystem) = fs.as_deref_mut() else {
                                return Err(-19);
                            };
                            match filesystem.write_at(&node, offset as u64, &tmp) {
                                Ok(n) => n as i64,
                                Err(e) => fs_error(e),
                            }
                        }
                        2 | 3 => 0, // IOCB_CMD_FSYNC / FDSYNC
                        _ => {
                            return if submitted > 0 {
                                Ok(submitted)
                            } else {
                                Err(-22)
                            }
                        }
                    };
                    let mut ev = [0u8; 32];
                    ev[0..8].copy_from_slice(&aio_data.to_le_bytes());
                    ev[8..16].copy_from_slice(&(cb_ptr as u64).to_le_bytes());
                    ev[16..24].copy_from_slice(&res.to_le_bytes());
                    ev[24..32].copy_from_slice(&0i64.to_le_bytes());
                    if let Some(ctx) = self
                        .shared
                        .aio_ctxs
                        .borrow_mut()
                        .iter_mut()
                        .find(|c| c.id == id)
                    {
                        if ctx.events.len() < 256 {
                            ctx.events.push_back(ev);
                        }
                    }
                    submitted += 1;
                }
                Ok(submitted)
            }
            crate::syscall::SYS_IO_CANCEL => {
                if a[1] == 0 || a[2] == 0 {
                    return Err(-14);
                }
                if space.check_readable(a[1], 64).is_err()
                    || space.check_writable(a[2], 32).is_err()
                {
                    return Err(-14);
                }
                let id = a[0] as u64;
                if !self.shared.aio_ctxs.borrow().iter().any(|c| c.id == id) {
                    return Err(-22);
                }
                Err(-11)
            }
            crate::syscall::SYS_IO_GETEVENTS => {
                let id = a[0] as u64;
                let min_nr = a[1] as i64;
                let nr = a[2] as i64;
                let events_ptr = a[3];
                let timeout_ptr = a[4];
                if min_nr < 0 || nr < 0 || min_nr > nr {
                    return Err(-22);
                }
                if timeout_ptr != 0 {
                    let mut ts = [0u8; 16];
                    space
                        .copy_from_user(timeout_ptr, &mut ts)
                        .map_err(|_| -14)?;
                    let sec = i64::from_le_bytes(ts[0..8].try_into().unwrap());
                    let nsec = i64::from_le_bytes(ts[8..16].try_into().unwrap());
                    if sec < 0 || !(0..1_000_000_000).contains(&nsec) {
                        return Err(-22);
                    }
                }
                let mut ctxs = self.shared.aio_ctxs.borrow_mut();
                let Some(ctx) = ctxs.iter_mut().find(|c| c.id == id) else {
                    return Err(-22);
                };
                let mut count = 0usize;
                while (count as i64) < nr {
                    let Some(ev) = ctx.events.pop_front() else {
                        break;
                    };
                    let dst = events_ptr + count * 32;
                    if space.check_writable(dst, 32).is_err()
                        || space.copy_to_user(dst, &ev).is_err()
                    {
                        ctx.events.push_front(ev);
                        return if count > 0 {
                            Ok(count as i64)
                        } else {
                            Err(-14)
                        };
                    }
                    count += 1;
                }
                Ok(count as i64)
            }
            crate::syscall::SYS_READAHEAD => {
                let offset = a[1] as i64;
                let description = self.table.description(descriptor).map_err(fd_error)?;
                if description.status_flags & 0x200000 != 0 {
                    return Err(-9); // EBADF on O_PATH fd
                }
                if offset < 0 {
                    return Err(-22);
                }
                if description.status_flags & 3 == 1 {
                    return Err(-9);
                }
                match &description.object {
                    Target::Node { node, .. } if node.is_regular() => Ok(0),
                    _ => Err(-22),
                }
            }
            crate::syscall::SYS_SYNC_FILE_RANGE => {
                let offset = a[1] as i64;
                let nbytes = a[2] as i64;
                let flags = a[3] as u32;
                if offset < 0 || nbytes < 0 || flags & !7 != 0 {
                    return Err(-22);
                }
                let description = self.table.description(descriptor).map_err(fd_error)?;
                match &description.object {
                    Target::Node { node, .. } if node.is_regular() => Ok(0),
                    _ => Err(-29), // ESPIPE for pipes, sockets, devices, directories
                }
            }
            crate::syscall::SYS_CHROOT => {
                let path = self.path(fs, space, a[0], AT_FDCWD)?;
                self.check_path_access(fs, &path, self.cred.fsuid, self.cred.fsgid, false)?;
                let filesystem = fs.as_deref_mut().ok_or(-19)?;
                let node = filesystem.lookup(&path).map_err(fs_error)?;
                if !node.is_directory() {
                    return Err(-20);
                }
                if self.cred.fsuid != 0 {
                    let (_, meta) = filesystem.metadata(&node).map_err(fs_error)?;
                    if !dac_allows(self.cred.fsuid, self.cred.fsgid, &meta, 1) {
                        return Err(-13);
                    }
                    return Err(-1); // EPERM
                }
                Ok(0)
            }
            crate::syscall::SYS_UNSHARE => {
                const VALID_UNSHARE: u64 = 0x7e06_0680;
                const NEED_ROOT: u64 = 0x6e02_0080; // CLONE_NEWNS|NEWCGROUP|NEWUTS|NEWIPC|NEWPID|NEWNET|NEWTIME
                let flags = a[0] as u64;
                if flags & !VALID_UNSHARE != 0 {
                    return Err(-22);
                }
                if flags & NEED_ROOT != 0 && self.cred.fsuid != 0 {
                    return Err(-1); // EPERM
                }
                Ok(0)
            }
            crate::syscall::SYS_NAME_TO_HANDLE_AT => {
                const MAX_HANDLE_SZ: u32 = 128;
                const HANDLE_PAYLOAD: u32 = 16;
                const HANDLE_TYPE_INO: i32 = 1;
                let dirfd = a[0] as u32 as i32;
                let pathname = a[1];
                let handle_ptr = a[2];
                let mount_id_ptr = a[3];
                let flags = a[4] as u32;
                if flags & !(AT_EMPTY_PATH | AT_SYMLINK_FOLLOW) != 0 {
                    return Err(-22);
                }
                if handle_ptr == 0 || mount_id_ptr == 0 {
                    return Err(-14);
                }
                let mut hdr = [0u8; 8];
                space
                    .copy_from_user(handle_ptr, &mut hdr)
                    .map_err(|_| -14)?;
                let handle_bytes = u32::from_le_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
                if handle_bytes > MAX_HANDLE_SZ {
                    return Err(-22);
                }
                if space.check_writable(mount_id_ptr, 4).is_err() {
                    return Err(-14);
                }
                let raw = self.read_user_path(space, pathname)?;
                let (node, canonical_path) = if raw.is_empty() {
                    if flags & AT_EMPTY_PATH == 0 {
                        return Err(-2);
                    }
                    if dirfd == AT_FDCWD {
                        (self.cwd_node.clone().ok_or(-19)?, copy_bytes(&self.cwd)?)
                    } else {
                        if dirfd < 0 {
                            return Err(-9);
                        }
                        let desc = self.table.description(dirfd as usize).map_err(fd_error)?;
                        let Target::Node { node, path } = &desc.object else {
                            return Err(-22);
                        };
                        (node.clone(), path.try_to_vec()?)
                    }
                } else {
                    let resolved = self.resolve_path(fs, raw, dirfd)?;
                    let canon = Self::canonical(&resolved)?;
                    let filesystem = fs.as_deref_mut().ok_or(-19)?;
                    let node = if flags & AT_SYMLINK_FOLLOW != 0 {
                        filesystem.lookup(&resolved).map_err(fs_error)?
                    } else {
                        filesystem.lookup_nofollow(&resolved).map_err(fs_error)?
                    };
                    (node, canon)
                };
                if handle_bytes < HANDLE_PAYLOAD {
                    space
                        .copy_to_user(handle_ptr, &HANDLE_PAYLOAD.to_le_bytes())
                        .map_err(|_| -14)?;
                    return Err(-75); // EOVERFLOW
                }
                let filesystem = fs.as_deref_mut().ok_or(-19)?;
                let (dev, meta) = filesystem.metadata(&node).map_err(fs_error)?;
                let mut out = [0u8; 24];
                out[0..4].copy_from_slice(&HANDLE_PAYLOAD.to_le_bytes());
                out[4..8].copy_from_slice(&HANDLE_TYPE_INO.to_le_bytes());
                out[8..16].copy_from_slice(&dev.to_le_bytes());
                out[16..24].copy_from_slice(&meta.inode.to_le_bytes());
                space.copy_to_user(handle_ptr, &out).map_err(|_| -14)?;
                space
                    .copy_to_user(mount_id_ptr, &(dev as i32).to_le_bytes())
                    .map_err(|_| -14)?;
                let mut cache = self.shared.file_handles.borrow_mut();
                if let Some(entry) = cache
                    .iter_mut()
                    .find(|(d, i, _)| *d == dev && *i == meta.inode)
                {
                    entry.2 = canonical_path;
                } else {
                    if cache.len() >= 64 {
                        cache.remove(0);
                    }
                    cache.push((dev, meta.inode, canonical_path));
                }
                Ok(0)
            }
            crate::syscall::SYS_OPEN_BY_HANDLE_AT => {
                const MAX_HANDLE_SZ: u32 = 128;
                const HANDLE_PAYLOAD: u32 = 16;
                const HANDLE_TYPE_INO: i32 = 1;
                let mount_fd = a[0] as u32 as i32;
                let handle_ptr = a[1];
                let flags = a[2] as u32;
                if !self.cred.cap_dac_read_search {
                    return Err(-1); // EPERM (CAP_DAC_READ_SEARCH required)
                }
                let mount_path = if mount_fd != AT_FDCWD {
                    if mount_fd < 0 {
                        return Err(-9);
                    }
                    let desc = self
                        .table
                        .description(mount_fd as usize)
                        .map_err(fd_error)?;
                    match &desc.object {
                        Target::Node { path, .. } => Some(path.to_vec()),
                        _ => return Err(-116),
                    }
                } else {
                    None
                };
                if handle_ptr == 0 {
                    return Err(-14);
                }
                let mut hdr = [0u8; 8];
                space
                    .copy_from_user(handle_ptr, &mut hdr)
                    .map_err(|_| -14)?;
                let handle_bytes = u32::from_le_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
                let handle_type = i32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]);
                if handle_bytes == 0 || handle_bytes > MAX_HANDLE_SZ {
                    return Err(-22);
                }
                if handle_bytes != HANDLE_PAYLOAD || handle_type != HANDLE_TYPE_INO {
                    return Err(-116); // ESTALE
                }
                let mut payload = [0u8; 16];
                space
                    .copy_from_user(handle_ptr + 8, &mut payload)
                    .map_err(|_| -14)?;
                let dev = u64::from_le_bytes(payload[0..8].try_into().unwrap());
                let ino = u64::from_le_bytes(payload[8..16].try_into().unwrap());
                let cached_path = self
                    .shared
                    .file_handles
                    .borrow()
                    .iter()
                    .find(|(d, i, _)| *d == dev && *i == ino)
                    .map(|(_, _, p)| p.clone())
                    .ok_or(-116i64)?;
                let filesystem = fs.as_deref_mut().ok_or(-19)?;
                if let Some(mpath) = mount_path {
                    if filesystem.lookup(&mpath).is_err() {
                        return Err(-116); // ESTALE
                    }
                }
                let node = filesystem
                    .lookup_nofollow(&cached_path)
                    .map_err(|_| -116i64)?;
                if node.is_symlink() {
                    return Err(-40); // ELOOP
                }
                let (cur_dev, cur_meta) = filesystem.metadata(&node).map_err(|_| -116i64)?;
                if cur_dev != dev || cur_meta.inode != ino {
                    return Err(-116);
                }
                if flags & 3 != 0 && node.is_directory() {
                    return Err(-21);
                }
                let status = flags & (3 | 0x400 | 0x800);
                let cloexec = flags & 0x80000 != 0;
                let fd = self
                    .table
                    .open_limited(
                        pool,
                        Target::Node {
                            node,
                            path: NodePath::Owned(cached_path),
                        },
                        status,
                        cloexec,
                        nofile,
                    )
                    .map_err(fd_error)?;
                Ok(fd as i64)
            }
            _ => {
                crate::syscall::record_unsupported(request.number);
                Err(-38)
            }
        }
    }
}

fn format_decimal_u32(mut value: u32, out: &mut [u8; 16]) -> usize {
    let mut tmp = [0u8; 16];
    let mut len = 0usize;
    loop {
        tmp[len] = b'0' + (value % 10) as u8;
        len += 1;
        value /= 10;
        if value == 0 {
            break;
        }
    }
    for i in 0..len {
        out[i] = tmp[len - 1 - i];
    }
    len
}

/// Outlined multi-page regular-file read fastpath so `dispatch_fast_io` keeps
/// a minimal prologue/stack frame on single-page and non-file syscalls.
#[inline(never)]
fn fast_read_regular_multipage(
    filesystem: &mut dyn FileSystem,
    space: &mut UserAddressSpace<'_, '_>,
    node: &Node,
    pos: u64,
    user_buf: usize,
    count: usize,
) -> Option<usize> {
    user_buf.checked_add(count)?;
    // Aligned full-page reads can share RAMFS frames until either side
    // writes. Bound the stack array to 16 frames and amortize mapping costs
    // over at least four pages. Other sizes use the ordinary copy path.
    if (16384..=65536).contains(&count)
        && ((pos as usize) & (PAGE_SIZE - 1)) == 0
        && (user_buf & (PAGE_SIZE - 1)) == 0
        && (count & (PAGE_SIZE - 1)) == 0
    {
        if let Node::Memory(handle) = node {
            if let Some(raw_node) = handle.raw_file_node() {
                let page_count = count >> 12;
                let mut borrowed: [Option<
                    alloc::rc::Rc<gensokyo::mm::owned::OwnedFrames<'static, 'static>>,
                >; 16] = [const { None }; 16];
                // SAFETY: `raw_node` is a live RAMFS regular file on the sole hart
                // (`SIE=0`/`CRMD.IE=0`); `try_borrow_cow_pages` checks `page_end <= length / 4096`
                // and returns `Rc`s from the family's `FramePool` that drop before the pool.
                if unsafe {
                    gensokyo::fs::ramfs::RawFileNode::try_borrow_cow_pages(
                        raw_node,
                        (pos as usize) >> 12,
                        page_count,
                        &mut borrowed[..page_count],
                    )
                } {
                    // SAFETY: `borrowed` frames belong to `space`'s `FramePool`.
                    if let Ok(true) = unsafe {
                        space.try_install_cow_slice(user_buf, &mut borrowed[..page_count])
                    } {
                        return Some(count);
                    }
                }
            }
        }
    }
    let mut cursor = UserL0Cursor::new();
    let mut user_va = user_buf;
    let mut faulted = false;
    if let Some(res) = filesystem.read_at_pages(node, pos, count, &mut |page, page_off, chunk| {
        let mut copied = 0usize;
        while copied < chunk {
            let addr = user_va + copied;
            let step = (chunk - copied).min(PAGE_SIZE - (addr & (PAGE_SIZE - 1)));
            match cursor.with_private_write_slice(space, addr, step, |dst| {
                page.read(page_off + copied, dst);
            }) {
                Ok(Some(())) => copied += step,
                _ => {
                    faulted = true;
                    return if copied > 0 { Ok(copied) } else { Err(()) };
                }
            }
        }
        user_va += copied;
        Ok(copied)
    }) {
        return match res {
            Ok(n) if n > 0 || !faulted => Some(n),
            _ => None,
        };
    }
    let mut done = 0usize;
    while done < count {
        let addr = user_buf + done;
        let chunk = (count - done).min(PAGE_SIZE - (addr & (PAGE_SIZE - 1)));
        let n = match cursor.with_private_write_slice(space, addr, chunk, |dst| {
            filesystem.read_at(node, pos + done as u64, dst)
        }) {
            Ok(Some(Ok(n))) if n <= chunk => n,
            _ if done > 0 => break,
            _ => return None,
        };
        done += n;
        if n < chunk {
            break;
        }
    }
    Some(done)
}

/// Outlined multi-page regular-file write fastpath so `dispatch_fast_io` keeps
/// a minimal prologue/stack frame on single-page and non-file syscalls.
#[inline(never)]
fn fast_write_regular_multipage(
    filesystem: &mut dyn FileSystem,
    space: &mut UserAddressSpace<'_, '_>,
    node: &Node,
    pos: u64,
    user_buf: usize,
    count: usize,
) -> Option<usize> {
    user_buf.checked_add(count)?;
    let mut cursor = UserL0Cursor::new();
    let mut user_va = user_buf;
    let mut faulted = false;
    if let Some(res) = filesystem.write_at_pages(node, pos, count, &mut |page, page_off, chunk| {
        let mut copied = 0usize;
        while copied < chunk {
            let addr = user_va + copied;
            let step = (chunk - copied).min(PAGE_SIZE - (addr & (PAGE_SIZE - 1)));
            match cursor.with_private_read_slice(space, addr, step, |src| {
                page.write(page_off + copied, src);
            }) {
                Ok(Some(())) => copied += step,
                _ => {
                    faulted = true;
                    return if copied > 0 { Ok(copied) } else { Err(()) };
                }
            }
        }
        user_va += copied;
        Ok(copied)
    }) {
        return match res {
            Ok(n) if n > 0 || !faulted => Some(n),
            _ => None,
        };
    }
    let mut done = 0usize;
    while done < count {
        let addr = user_buf + done;
        let chunk = (count - done).min(PAGE_SIZE - (addr & (PAGE_SIZE - 1)));
        let n = match cursor.with_private_read_slice(space, addr, chunk, |src| {
            filesystem.write_at(node, pos + done as u64, src)
        }) {
            Ok(Some(Ok(n))) if n <= chunk => n,
            _ if done > 0 => break,
            _ => return None,
        };
        done += n;
        if n < chunk {
            break;
        }
    }
    Some(done)
}
