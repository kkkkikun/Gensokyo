//! Trusted integration probe for the unchanged ArceOS RAM filesystem.
//!
//! The imported code is axfs_ramfs 0.1.2 / axfs_vfs 0.1.2 (axfs_crates
//! 2841e2dd7ef131cc98d465863f7b3badeb72907e). We select its Apache-2.0
//! license option; original authorship/manifests remain in vendor. This
//! Gensokyo probe is independently written, not an upstream test copy.
//!
//! Only small trusted paths/lengths are passed here. Upstream growth and
//! Arc/BTreeMap allocation are infallible, metadata is not a Linux inode,
//! and offset arithmetic needs bounds at an eventual syscall boundary.
//! No user request can reach this backend yet. Caller keeps SIE=0 and owns
//! the kernel heap; spin locks do not make our allocator interrupt-safe.

use alloc::sync::Arc;
use axfs_ramfs::RamFileSystem;
use axfs_vfs::{VfsDirEntry, VfsError, VfsNodeType, VfsOps, VfsResult};

pub fn check() -> VfsResult {
    for _ in 0..32 {
        let fs = RamFileSystem::new();
        let root = fs.root_dir();
        root.create("scratch", VfsNodeType::Dir)?;
        root.create("scratch/data", VfsNodeType::File)?;
        let file = root.clone().lookup("scratch/data")?;
        assert_eq!(file.write_at(4, b"hello")?, 5);
        let mut bytes = [0xaa; 16];
        assert_eq!(file.read_at(0, &mut bytes)?, 9);
        assert_eq!(&bytes[..9], b"\0\0\0\0hello");
        assert_eq!(bytes[9], 0xaa);
        file.truncate(6)?;
        file.truncate(10)?;
        assert_eq!(file.read_at(4, &mut bytes)?, 6);
        assert_eq!(&bytes[..6], b"he\0\0\0\0");
        assert_eq!(file.get_attr()?.size(), 10);
        assert_eq!(root.remove("scratch"), Err(VfsError::DirectoryNotEmpty));
        assert_eq!(
            root.create("scratch/data", VfsNodeType::File),
            Err(VfsError::AlreadyExists)
        );
        let directory = root.clone().lookup("scratch")?;
        assert!(Arc::ptr_eq(&directory.clone().lookup("..")?, &root));
        let mut entries = [
            VfsDirEntry::default(),
            VfsDirEntry::default(),
            VfsDirEntry::default(),
        ];
        assert_eq!(directory.read_dir(0, &mut entries)?, 3);
        assert_eq!(entries[2].name_as_bytes(), b"data");
        assert_eq!(entries[2].entry_type(), VfsNodeType::File);
        root.remove("scratch/data")?;
        assert_eq!(
            root.clone().lookup("scratch/data").err(),
            Some(VfsError::NotFound)
        );
        // An unlinked open object remains valid; dropping every Arc/Weak at
        // round end must release it. The bare-metal caller compares heap stats.
        assert_eq!(file.write_at(0, b"ok")?, 2);
        assert_eq!(file.read_at(0, &mut bytes)?, 10);
        assert_eq!(&bytes[..2], b"ok");
        root.remove("scratch")?;
        assert_eq!(root.remove("scratch"), Err(VfsError::NotFound));
        assert!(fs.root_dir_node().get_entries().is_empty());
    }
    Ok(())
}

/// The bounded port on the actual fixed 2MiB kernel allocator. This includes
/// an intentionally oversized fallible allocation, not physical-RAM OOM.
pub fn check_bounded_kernel_heap() {
    use super::metadata::Timestamp;
    use super::ramfs::{Error, Kind, Limits, RamFs};
    for _ in 0..32 {
        let mut fs = RamFs::new(
            Limits {
                nodes: 4,
                data_capacity: crate::mm::FRAME_SIZE,
                file_bytes: 2 * crate::mm::FRAME_SIZE,
            },
            Timestamp::default(),
        )
        .unwrap();
        let root = fs.root();
        let old = fs.create(&root, b"old", Kind::File, 0o600).unwrap();
        fs.write_at(&old, 0, b"0123456789abcdef").unwrap();
        let before = fs.usage();
        assert_eq!(
            fs.write_at(&old, crate::mm::FRAME_SIZE as u64, b"x"),
            Err(Error::NoSpace)
        );
        assert_eq!(fs.usage(), before);
        fs.remove(&root, b"old", Kind::File).unwrap();
        let new = fs.create(&root, b"old", Kind::File, 0o644).unwrap();
        assert_ne!(
            fs.metadata(&old).unwrap().inode,
            fs.metadata(&new).unwrap().inode
        );
        assert_eq!(fs.write_at(&new, 0, b"new"), Err(Error::NoSpace));
        drop(old);
        assert_eq!(fs.write_at(&new, 0, b"new"), Ok(3));
        let mut out = [0xaa; 8];
        assert_eq!(fs.read_at(&new, u64::MAX, &mut out), Ok(0));
        assert_eq!(fs.write_at(&new, u64::MAX, b"x"), Err(Error::TooLarge));
    }
    let mut fs = RamFs::new(
        Limits {
            nodes: 2,
            data_capacity: 16 * 1024 * 1024,
            file_bytes: 16 * 1024 * 1024,
        },
        Timestamp::default(),
    )
    .unwrap();
    let root = fs.root();
    let file = fs.create(&root, b"oom", Kind::File, 0o600).unwrap();
    fs.write_at(&file, 0, b"keep").unwrap();
    let before = fs.usage();
    assert_eq!(fs.truncate(&file, 8 * 1024 * 1024), Err(Error::NoMemory));
    assert_eq!(fs.usage(), before);
    assert_eq!(fs.metadata(&file).unwrap().size, 4);
    let mut bytes = [0; 4];
    assert_eq!(fs.read_at(&file, 0, &mut bytes), Ok(4));
    assert_eq!(&bytes, b"keep");
}

/// Exercise real boot-pool storage beyond the size of the kernel heap.
pub fn check_frame_backing(
    pool: &'static crate::mm::owned::FramePool<'static>,
    ram: crate::mm::phys::IdentityRam,
) {
    use super::metadata::Timestamp;
    use super::ramfs::{Error, Kind, Limits, RamFs};
    use crate::mm::{shared::PageSource, FRAME_SIZE};
    const SIZE: usize = 3 * 1024 * 1024;
    let free = pool.free_frames();
    let mut fs = RamFs::with_backing(
        Limits {
            nodes: 3,
            data_capacity: SIZE,
            file_bytes: 4 * 1024 * 1024,
        },
        Timestamp::default(),
        PageSource::Frames(pool, ram),
    )
    .unwrap();
    let root = fs.root();
    let file = fs.create(&root, b"payload", Kind::File, 0o600).unwrap();
    fs.write_at(&file, (FRAME_SIZE - 1) as u64, b"xy").unwrap();
    fs.allocate_to(&file, SIZE as u64, true).unwrap();
    assert_eq!(free - pool.free_frames(), SIZE / FRAME_SIZE);
    assert_eq!(fs.metadata(&file).unwrap().size, FRAME_SIZE as u64 + 1);
    assert_eq!(fs.metadata(&file).unwrap().blocks_512, (SIZE / 512) as u64);
    let before = fs.usage();
    assert_eq!(
        fs.allocate_to(&file, SIZE as u64 + 1, true),
        Err(Error::NoSpace)
    );
    assert_eq!(fs.usage(), before);
    let shared = file.shared_pages(0, 3 * FRAME_SIZE, true).unwrap();
    let repeated = file.shared_pages(0, FRAME_SIZE, false).unwrap();
    // SAFETY: both calls only compare the addressed live pages, with owners
    // kept in the leases. No hardware mappings or users exist in this probe.
    unsafe { assert_eq!(shared[0].identity_address(), repeated[0].identity_address()) };
    assert!(shared[2].beyond_eof());
    assert_eq!(fs.truncate(&file, 0), Err(Error::Busy));
    drop((repeated, shared));
    fs.truncate(&file, SIZE as u64).unwrap();
    let mut bytes = [0xff; 4];
    assert_eq!(
        fs.read_at(&file, (FRAME_SIZE - 1) as u64, &mut bytes),
        Ok(4)
    );
    assert_eq!(&bytes, b"xy\0\0");
    fs.truncate(&file, 2).unwrap();
    assert_eq!(free - pool.free_frames(), 1);
    let lease = file.shared_pages(0, FRAME_SIZE, true).unwrap();
    fs.remove(&root, b"payload", Kind::File).unwrap();
    drop(file);
    assert_eq!(free - pool.free_frames(), 1);
    drop(lease);
    assert_eq!(fs.usage().data_capacity, 0);
    assert_eq!(pool.free_frames(), free);
}

#[cfg(test)]
mod tests {
    #[test]
    fn imported_component_handles_real_mutation_and_open_unlink_lifetimes() {
        super::check().unwrap();
    }

    #[test]
    fn bounded_port_matches_imported_file_bytes_for_trusted_operations() {
        use crate::fs::metadata::Timestamp;
        use crate::fs::ramfs::{Kind, Limits, RamFs};
        use axfs_vfs::{VfsNodeType, VfsOps};
        let original = axfs_ramfs::RamFileSystem::new();
        let original_root = original.root_dir();
        original_root.create("f", VfsNodeType::File).unwrap();
        let original_file = original_root.lookup("f").unwrap();
        let mut bounded = RamFs::new(Limits::default(), Timestamp::default()).unwrap();
        let root = bounded.root();
        let file = bounded.create(&root, b"f", Kind::File, 0o600).unwrap();
        for length in [0, 13, 4, 32, 8] {
            original_file.truncate(length).unwrap();
            bounded.truncate(&file, length).unwrap();
            original_file.write_at(7, b"xy").unwrap();
            bounded.write_at(&file, 7, b"xy").unwrap();
            let mut left = [0xaa; 64];
            let mut right = left;
            assert_eq!(
                original_file.read_at(0, &mut left).unwrap(),
                bounded.read_at(&file, 0, &mut right).unwrap()
            );
            assert_eq!(left, right);
        }
    }
}
