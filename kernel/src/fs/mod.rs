//! The file systems of the kernel.
//!
//! The default contest path keeps ext4 unchanged and owns bounded additive
//! RAM entries across families. Typed nodes retain their real backend identity.
//! The optional component probe also compares the pristine imported RAMFS.

pub mod ext4_file;
pub mod ext4_ro;
pub mod fat32;
pub mod metadata;
pub mod namespace;
pub mod overlay;
pub mod partition;
pub mod procfs;
pub mod ramfs;
#[cfg(feature = "ramfs-probe")]
pub mod ramfs_probe;
pub mod vfs;
