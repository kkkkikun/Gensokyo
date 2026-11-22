//! The file systems of the kernel.
//!
//! The modules of this directory read the format of a file system. They read
//! only: none of them has an interface to write, to flush or to repair.

pub mod ext4_file;
pub mod ext4_ro;
pub mod metadata;
pub mod namespace;
