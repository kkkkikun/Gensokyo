#![no_std]
#![feature(allocator_api)]

//! Boot-memory descriptions, frame bookkeeping, explicit native PTE formats
//! and process identity.
//! The library can also be tested on the host without executing privileged code.

extern crate alloc;

#[cfg(test)]
extern crate std;

pub mod boot;
pub mod boot_plan;
pub mod boot_programs;
pub mod elf;
pub mod exec;
pub mod fanotify;
pub mod fd;
pub mod flock;
pub mod fs;
pub mod futex;
pub mod inotify;
pub mod keyring;
pub mod la_sched_compat;
pub mod loop_offload;
pub mod membarrier;
pub mod mm;
pub mod mqueue;
pub mod pipe;
pub mod random;
pub mod random_io;
pub mod shm;
pub mod sysinfo;
pub mod sysv_ipc;
pub mod task;
pub mod time;
pub mod uname;
pub mod user_image;
// The binding of the vendored VirtIO guest driver library. It is compiled
// only when the feature `virtio-blk` is on.
#[cfg(feature = "virtio-blk")]
pub mod virtio_driver;
pub use mm::paging;
