//! Owned, bounded exec input. No user pointer survives capture.
//! Strings and vectors are copied while the old private mm is frozen on the
//! kernel root. Bounds are project policy: 4096-byte path, 128 total entries,
//! 16KiB total argument/environment bytes including NULs. No shared-mm exec.
use alloc::vec::Vec;
pub const MAX_BYTES: usize = 16384;
pub const MAX_ENTRIES: usize = 128;
pub const SCRIPT_HEADER_BYTES: usize = 256;
pub const MAX_SCRIPT_DEPTH: usize = 4;

pub struct Script<'a> {
    pub interpreter: &'a [u8],
    pub argument: Option<&'a [u8]>,
}

/// A full header without a newline may truncate a path or an argument.
/// The optional argument is one byte string, including internal whitespace.
pub fn script_header(header: &[u8], complete: bool) -> Result<Option<Script<'_>>, i64> {
    let Some(body) = header.strip_prefix(b"#!") else {
        return Ok(None);
    };
    let mut line = match body.iter().position(|&b| b == b'\n') {
        Some(end) => &body[..end],
        None if complete => body,
        None => return Err(-8),
    };
    if line.contains(&0) {
        return Err(-8);
    }
    let blank = |b| matches!(b, b' ' | b'\t');
    fn trim_blanks(bytes: &[u8]) -> &[u8] {
        let is_text = |b| !matches!(b, b' ' | b'\t');
        let Some(start) = bytes.iter().position(|&b| is_text(b)) else {
            return &[];
        };
        let end = bytes.iter().rposition(|&b| is_text(b)).expect("has text");
        &bytes[start..=end]
    }
    line = trim_blanks(line);
    if line.is_empty() {
        return Err(-8);
    }
    let split = line.iter().position(|&b| blank(b)).unwrap_or(line.len());
    let argument = trim_blanks(&line[split..]);
    Ok(Some(Script {
        interpreter: &line[..split],
        argument: (!argument.is_empty()).then_some(argument),
    }))
}
pub trait Memory {
    fn read(&self, address: usize, bytes: &mut [u8]) -> bool;

    /// Try to capture a terminated string within one readable page. A miss
    /// leaves the byte reader responsible for fault and length precedence.
    fn single_page_string(&self, _address: usize, _cap: usize) -> Option<Result<Vec<u8>, i64>> {
        None
    }
}
impl Memory for crate::mm::user::UserAddressSpace<'_, '_> {
    fn read(&self, a: usize, b: &mut [u8]) -> bool {
        self.copy_from_user(a, b).is_ok()
    }

    fn single_page_string(&self, address: usize, cap: usize) -> Option<Result<Vec<u8>, i64>> {
        use crate::mm::paging::PAGE_SIZE;
        let len = cap.min(PAGE_SIZE - address % PAGE_SIZE);
        // The old address space is frozen. Only the owned prefix escapes
        // this borrow. A shared file, split string or translation miss falls
        // back without probing the page following a terminator.
        self.try_with_private_read_slice(address, len, |bytes| {
            bytes
                .iter()
                .position(|&b| b == 0)
                .map(|n| copy_bytes(&bytes[..n]))
        })
        .ok()
        .flatten()
        .flatten()
    }
}
pub struct Input {
    pub path: Vec<u8>,
    pub argv: Vec<Vec<u8>>,
    pub env: Vec<Vec<u8>>,
}
pub fn copy_bytes(bytes: &[u8]) -> Result<Vec<u8>, i64> {
    let mut out = Vec::new();
    out.try_reserve_exact(bytes.len()).map_err(|_| -12)?;
    out.extend_from_slice(bytes);
    Ok(out)
}

/// Returns true when `canonical` names the calling process's own `/proc/self/exe`
/// or `/proc/<pid>/exe` magic symlink.
pub fn is_proc_self_exe(canonical: &[u8], pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    if canonical == b"/proc/self/exe" {
        return true;
    }
    let Some(digits) = canonical
        .strip_prefix(b"/proc/")
        .and_then(|rest| rest.strip_suffix(b"/exe"))
    else {
        return false;
    };
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return false;
    }
    let mut value = 0u32;
    for &byte in digits {
        let Some(next) = value
            .checked_mul(10)
            .and_then(|v| v.checked_add(u32::from(byte - b'0')))
        else {
            return false;
        };
        value = next;
    }
    value == pid
}

fn string(m: &impl Memory, a: usize, cap: usize, full: i64) -> Result<Vec<u8>, i64> {
    if let Some(result) = m.single_page_string(a, cap) {
        return result;
    }
    let mut s = Vec::new();
    for i in 0..cap {
        let mut b = [0];
        if !m.read(a.checked_add(i).ok_or(-14i64)?, &mut b) {
            return Err(-14);
        }
        if b[0] == 0 {
            return Ok(s);
        }
        s.try_reserve(1).map_err(|_| -12i64)?;
        s.push(b[0]);
    }
    Err(full)
}
fn vector(
    m: &impl Memory,
    a: usize,
    entries: &mut usize,
    bytes: &mut usize,
) -> Result<Vec<Vec<u8>>, i64> {
    let mut out = Vec::new();
    if a == 0 {
        return Ok(out);
    }
    for i in 0..=MAX_ENTRIES {
        let mut raw = [0; 8];
        if !m.read(a.checked_add(i * 8).ok_or(-14i64)?, &mut raw) {
            return Err(-14);
        }
        let address = u64::from_le_bytes(raw) as usize;
        if address == 0 {
            return Ok(out);
        }
        if *entries == MAX_ENTRIES {
            return Err(-7);
        }
        let s = string(m, address, MAX_BYTES.saturating_sub(*bytes), -7)?;
        *bytes += s.len() + 1;
        *entries += 1;
        out.try_reserve(1).map_err(|_| -12i64)?;
        out.push(s);
    }
    Err(-7)
}
impl Input {
    /// Replace argv[0] and prepend the interpreter, its optional argument and
    /// the current script spelling. Preserve the original path for AT_EXECFN.
    pub fn redirect_script(&mut self, script: &Script<'_>, nested: bool) -> Result<(), i64> {
        let spelling = if nested { &self.argv[0] } else { &self.path };
        let tail = self.argv.iter().skip(1).chain(&self.env);
        let added = [Some(script.interpreter), script.argument, Some(spelling)]
            .into_iter()
            .flatten();
        if added.clone().count() + tail.clone().count() > MAX_ENTRIES
            || added
                .map(|s| s.len() + 1)
                .chain(tail.map(|s| s.len() + 1))
                .sum::<usize>()
                > MAX_BYTES
        {
            return Err(-7);
        }
        let interpreter = copy_bytes(script.interpreter)?;
        let argument = script.argument.map(copy_bytes).transpose()?;
        let filename = copy_bytes(spelling)?;
        self.argv
            .try_reserve(1 + usize::from(argument.is_some()))
            .map_err(|_| -12)?;
        self.argv[0] = filename;
        if let Some(argument) = argument {
            self.argv.insert(0, argument);
        }
        self.argv.insert(0, interpreter);
        Ok(())
    }

    pub fn capture(m: &impl Memory, path: usize, argv: usize, env: usize) -> Result<Self, i64> {
        Self::capture_at(m, path, argv, env, false)
    }

    pub fn capture_at(
        m: &impl Memory,
        path: usize,
        argv: usize,
        env: usize,
        allow_empty: bool,
    ) -> Result<Self, i64> {
        let path = string(m, path, 4096, -36)?;
        if path.is_empty() && !allow_empty {
            return Err(-2);
        }
        let (mut count, mut bytes) = (0, 0);
        let mut argv = vector(m, argv, &mut count, &mut bytes)?;
        let env = vector(m, env, &mut count, &mut bytes)?;
        // Linux supplies one empty argv[0] for an empty argument vector.
        if argv.is_empty() {
            argv.try_reserve_exact(1).map_err(|_| -12i64)?;
            argv.push(Vec::new());
        }
        Ok(Self { path, argv, env })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    struct Mem(Vec<u8>);
    impl Memory for Mem {
        fn read(&self, a: usize, b: &mut [u8]) -> bool {
            if a == 0 {
                return false;
            }
            let Some(s) = self.0.get(a..a.saturating_add(b.len())) else {
                return false;
            };
            b.copy_from_slice(s);
            true
        }
    }
    #[test]
    fn capture_owns_aliases_and_checks_faults() {
        let mut m = Mem(alloc::vec![0;100]);
        m.0[8..11].copy_from_slice(b"/x\0");
        m.0[32..40].copy_from_slice(&8u64.to_le_bytes());
        let input = Input::capture(&m, 8, 32, 32).unwrap();
        m.0[9] = b'y';
        assert_eq!(input.path, b"/x");
        assert_eq!(input.argv[0], b"/x");
        assert_eq!(input.env[0], b"/x");
        assert!(matches!(Input::capture(&m, 0, 0, 0), Err(-14)));
        assert!(matches!(Input::capture(&m, 8, usize::MAX, 0), Err(-14)));
        let empty = Input::capture(&m, 8, 0, 0).unwrap();
        assert_eq!(empty.argv.len(), 1);
        assert!(empty.argv[0].is_empty());
    }
    #[test]
    fn script_rewrites_argv_and_preserves_execfn_and_environment() {
        let mut input = Input {
            path: b"./script".to_vec(),
            argv: alloc::vec![b"ignored".to_vec(), b"argument".to_vec()],
            env: alloc::vec![b"A=B".to_vec()],
        };
        let sh = script_header(b"#! \t/bin/busybox sh  -e \t\nbody", false)
            .unwrap()
            .unwrap();
        input.redirect_script(&sh, false).unwrap();
        assert!(input.argv.iter().map(Vec::as_slice).eq([
            b"/bin/busybox".as_slice(),
            b"sh  -e",
            b"./script",
            b"argument"
        ]));
        let next = script_header(b"#!/second", true).unwrap().unwrap();
        input.redirect_script(&next, true).unwrap();
        assert_eq!(input.argv[0], b"/second");
        assert_eq!(input.argv[1], b"/bin/busybox");
        assert_eq!(input.path, b"./script");
        assert_eq!(input.env[0], b"A=B");
        assert!(matches!(script_header(b"#! /no-newline", false), Err(-8)));
        assert!(matches!(script_header(b"#! \t\n", true), Err(-8)));
        assert!(matches!(script_header(b"#!/a\0b\n", true), Err(-8)));
        assert!(script_header(b"\x7fELF", false).unwrap().is_none());
        input.argv.resize(MAX_ENTRIES - 1, Vec::new());
        assert_eq!(input.redirect_script(&sh, false), Err(-7));
        assert_eq!(input.argv[0], b"/second");
    }

    #[test]
    fn byte_and_entry_bounds_are_shared_across_vectors() {
        let mut m = Mem(alloc::vec![b'a';MAX_BYTES+8192]);
        m.0[8..11].copy_from_slice(b"/x\0");
        assert!(matches!(Input::capture(&m, 4096, 0, 0), Err(-36)));
        m.0[32..40].copy_from_slice(&8192u64.to_le_bytes());
        m.0[40..48].fill(0);
        assert!(matches!(Input::capture(&m, 8, 32, 0), Err(-7)));
        m.0[8192] = 0;
        for i in 0..MAX_ENTRIES {
            m.0[32 + i * 8..40 + i * 8].copy_from_slice(&8192u64.to_le_bytes());
        }
        m.0[32 + MAX_ENTRIES * 8..40 + MAX_ENTRIES * 8].fill(0);
        assert_eq!(
            Input::capture(&m, 8, 32, 0).unwrap().argv.len(),
            MAX_ENTRIES
        );
        assert!(matches!(Input::capture(&m, 8, 32, 32), Err(-7)));
    }

    #[test]
    fn proc_self_exe_matches_only_self_and_exact_pid() {
        assert!(is_proc_self_exe(b"/proc/self/exe", 7));
        assert!(is_proc_self_exe(b"/proc/7/exe", 7));
        assert!(!is_proc_self_exe(b"/proc/self/exe", 0));
        assert!(!is_proc_self_exe(b"/proc/8/exe", 7));
        assert!(!is_proc_self_exe(b"/proc/7/exe/", 7));
        assert!(!is_proc_self_exe(b"/proc//exe", 7));
        assert!(!is_proc_self_exe(b"/proc/abc/exe", 7));
        assert!(!is_proc_self_exe(b"/proc/9999999999999/exe", 7));
    }

    #[test]
    fn capture_at_allows_empty_path_only_when_requested() {
        let mut m = Mem(alloc::vec![0; 64]);
        m.0[8] = 0;
        assert_eq!(Input::capture(&m, 8, 0, 0).err(), Some(-2));
        let empty = Input::capture_at(&m, 8, 0, 0, true).unwrap();
        assert!(empty.path.is_empty());
        assert_eq!(empty.argv.len(), 1);
    }
}
