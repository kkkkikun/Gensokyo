//! The layout of the `uname` system information structure.
//!
//! The structure is the generic Linux `struct utsname`: six fields of 65
//! bytes each, so 390 bytes in total. The layout is fixed by the kernel ABI
//! and by the upstream basic test, which declares the same structure in its
//! own source (`basic/user/src/oscomp/uname.c`):
//!
//! ```c
//! struct utsname {
//!     char sysname[65];
//!     char nodename[65];
//!     char release[65];
//!     char version[65];
//!     char machine[65];
//!     char domainname[65];
//! };
//! ```
//!
//! Every field is a NUL terminated string that occupies the whole field, so
//! the bytes behind the terminator are zero. The structure is defined here
//! once, with byte arrays, so that no padding of a Rust structure can change
//! the layout that the user program reads.

/// The size of one field of the structure.
pub const FIELD_LENGTH: usize = 65;

/// The number of fields of the structure.
pub const FIELD_COUNT: usize = 6;

/// The size of the whole structure.
pub const STRUCTURE_SIZE: usize = FIELD_LENGTH * FIELD_COUNT;

/// The fields of the structure, in the order of the ABI.
pub const FIELD_NAMES: [&str; FIELD_COUNT] = [
    "sysname",
    "nodename",
    "release",
    "version",
    "machine",
    "domainname",
];

/// The index of the `sysname` field.
pub const SYSNAME: usize = 0;
/// The index of the `nodename` field.
pub const NODENAME: usize = 1;
/// The index of the `release` field.
pub const RELEASE: usize = 2;
/// The index of the `version` field.
pub const VERSION: usize = 3;
/// The index of the `machine` field.
pub const MACHINE: usize = 4;
/// The index of the `domainname` field.
pub const DOMAINNAME: usize = 5;

/// Why a field could not be filled.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FieldError {
    /// The value does not fit into the field with its terminator.
    ValueTooLong,
    /// The field index is outside the structure.
    UnknownField,
}

impl core::fmt::Display for FieldError {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            FieldError::ValueTooLong => write!(
                formatter,
                "the value does not fit into {FIELD_LENGTH} bytes with its terminator"
            ),
            FieldError::UnknownField => {
                write!(formatter, "the field index is outside the structure")
            }
        }
    }
}

/// The system information structure of `uname(2)`.
///
/// The structure is one byte array of the size of the ABI structure, so the
/// layout cannot be changed by padding or by the field order of a Rust
/// structure. The fields are reached by their offset, which is defined once
/// in [`FIELD_LENGTH`] and the field index constants.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Utsname {
    bytes: [u8; STRUCTURE_SIZE],
}

// The layout of the structure is checked at compile time, so a change of the
// field types cannot silently change what the user program reads.
const _: () = assert!(core::mem::size_of::<Utsname>() == STRUCTURE_SIZE);
const _: () = assert!(core::mem::align_of::<Utsname>() == 1);

impl Utsname {
    /// A structure whose fields are all empty.
    pub const fn empty() -> Self {
        Self {
            bytes: [0; STRUCTURE_SIZE],
        }
    }

    /// Fill one field with a NUL terminated string.
    ///
    /// The bytes behind the terminator are zero, so the field always occupies
    /// the whole field. A value that does not leave room for the terminator
    /// is refused, because a field without a terminator would run into the
    /// next one.
    pub fn set(&mut self, field: usize, value: &str) -> Result<(), FieldError> {
        self.set_bytes(field, value.as_bytes())
    }

    /// Fill one field with raw bytes (up to `FIELD_LENGTH - 1`) and zero-pad
    /// the remainder, matching Linux `sethostname`/`setdomainname` ABI.
    pub fn set_bytes(&mut self, field: usize, bytes: &[u8]) -> Result<(), FieldError> {
        if bytes.len() >= FIELD_LENGTH {
            return Err(FieldError::ValueTooLong);
        }
        let target = self.field_mut(field).ok_or(FieldError::UnknownField)?;
        target.fill(0);
        target[..bytes.len()].copy_from_slice(bytes);
        Ok(())
    }

    /// The raw bytes of one field.
    pub fn field(&self, field: usize) -> Option<&[u8]> {
        let start = field.checked_mul(FIELD_LENGTH)?;
        self.bytes.get(start..start + FIELD_LENGTH)
    }

    /// The text of one field, up to its terminator.
    pub fn field_text(&self, field: usize) -> Option<&str> {
        let bytes = self.field(field)?;
        let end = bytes
            .iter()
            .position(|byte| *byte == 0)
            .unwrap_or(bytes.len());
        core::str::from_utf8(&bytes[..end]).ok()
    }

    /// The whole structure as the bytes that the user program reads.
    pub fn as_bytes(&self) -> &[u8; STRUCTURE_SIZE] {
        &self.bytes
    }

    /// The mutable bytes of one field.
    fn field_mut(&mut self, field: usize) -> Option<&mut [u8]> {
        let start = field.checked_mul(FIELD_LENGTH)?;
        self.bytes.get_mut(start..start + FIELD_LENGTH)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_structure_has_the_size_of_the_abi() {
        assert_eq!(STRUCTURE_SIZE, 390);
        assert_eq!(FIELD_LENGTH, 65);
        assert_eq!(FIELD_COUNT, 6);
        assert_eq!(core::mem::size_of::<Utsname>(), STRUCTURE_SIZE);
    }

    #[test]
    fn an_empty_structure_is_all_zero() {
        let structure = Utsname::empty();
        assert!(structure.as_bytes().iter().all(|byte| *byte == 0));
    }

    #[test]
    fn a_field_holds_a_terminated_string_and_zeroes_the_rest() {
        let mut structure = Utsname::empty();
        structure.set(SYSNAME, "Gensokyo").expect("the value fits");
        let bytes = structure.field(SYSNAME).expect("the field exists");
        assert_eq!(&bytes[..8], b"Gensokyo");
        assert_eq!(bytes[8], 0, "the value is not terminated");
        assert!(bytes[9..].iter().all(|byte| *byte == 0));
        assert_eq!(structure.field_text(SYSNAME), Some("Gensokyo"));
    }

    #[test]
    fn the_fields_do_not_share_bytes() {
        let mut structure = Utsname::empty();
        structure.set(MACHINE, "riscv64").expect("the value fits");
        structure.set(RELEASE, "1.0.0").expect("the value fits");
        assert_eq!(structure.field_text(MACHINE), Some("riscv64"));
        assert_eq!(structure.field_text(RELEASE), Some("1.0.0"));
        assert_eq!(structure.field_text(SYSNAME), Some(""));
        // The field after the one that was filled is still empty.
        assert!(structure
            .field(VERSION)
            .expect("the field exists")
            .iter()
            .all(|b| *b == 0));
    }

    #[test]
    fn a_value_that_leaves_no_room_for_the_terminator_is_refused() {
        let mut structure = Utsname::empty();
        let too_long = "x".repeat(FIELD_LENGTH);
        assert_eq!(
            structure.set(SYSNAME, &too_long),
            Err(FieldError::ValueTooLong)
        );
        // The longest value that still leaves room for the terminator fits.
        let longest = "x".repeat(FIELD_LENGTH - 1);
        assert!(structure.set(SYSNAME, &longest).is_ok());
        assert_eq!(structure.field_text(SYSNAME), Some(longest.as_str()));
    }

    #[test]
    fn an_unknown_field_is_refused() {
        let mut structure = Utsname::empty();
        assert_eq!(
            structure.set(FIELD_COUNT, "x"),
            Err(FieldError::UnknownField)
        );
        assert_eq!(structure.field(FIELD_COUNT), None);
    }

    #[test]
    fn every_field_name_has_an_index() {
        assert_eq!(FIELD_NAMES[SYSNAME], "sysname");
        assert_eq!(FIELD_NAMES[NODENAME], "nodename");
        assert_eq!(FIELD_NAMES[RELEASE], "release");
        assert_eq!(FIELD_NAMES[VERSION], "version");
        assert_eq!(FIELD_NAMES[MACHINE], "machine");
        assert_eq!(FIELD_NAMES[DOMAINNAME], "domainname");
    }
}
