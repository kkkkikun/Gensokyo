#!/usr/bin/env python3
"""Check the report of the ext4 probe against the image of the file system.

The checker compares what the kernel printed with what the tools of the image
report about the same image: the values of the superblock, the inode of the
root directory and the names of the entries of the root directory. The names
are compared as the bytes of the disk, so that a name that is not readable as
text is compared as well.

The usage is:

    check-ext4-probe.py <log of the kernel> <log of the image>
"""

import hashlib
import re
import sys

SUPERBLOCK = re.compile(
    r"Gensokyo: ext4 probe: the superblock: magic=0x(?P<magic>[0-9a-f]+) "
    r"block_size=(?P<block_size>\d+) blocks=(?P<blocks>\d+) inodes=(?P<inodes>\d+) "
    r"first_data_block=(?P<first_data_block>\d+) blocks_per_group=(?P<blocks_per_group>\d+) "
    r"inodes_per_group=(?P<inodes_per_group>\d+) inode_size=(?P<inode_size>\d+) "
    r"desc_size=(?P<desc_size>\d+) state=(?P<state>\d+) groups=(?P<groups>\d+)"
)
FEATURES = re.compile(
    r"Gensokyo: ext4 probe: the features: compat=0x(?P<compat>[0-9a-f]+) "
    r"incompat=0x(?P<incompat>[0-9a-f]+) ro_compat=0x(?P<ro_compat>[0-9a-f]+) "
    r"metadata_csum=(?P<metadata_csum>\d) integrity_verified=(?P<integrity_verified>\d)"
)
GROUP = re.compile(
    r"Gensokyo: ext4 probe: the group 0: inode_table=(?P<inode_table>\d+) "
    r"free_blocks=(?P<free_blocks>\d+) free_inodes=(?P<free_inodes>\d+)"
)
ROOT_INODE = re.compile(
    r"Gensokyo: ext4 probe: the root inode: number=(?P<number>\d+) "
    r"mode=0x(?P<mode>[0-9a-f]+) is_directory=(?P<is_directory>\d) "
    r"size=(?P<size>\d+) flags=0x(?P<flags>[0-9a-f]+)"
)
ENTRY = re.compile(
    r"Gensokyo: ext4 probe: the entry (?P<index>\d+): inode=(?P<inode>\d+) "
    r"type=(?P<type>\d+) name=(?P<name>[0-9a-f]*)"
)
ENTRY_COUNT = re.compile(r"Gensokyo: ext4 probe: the root directory holds (?P<count>\d+) entr")
EXTENTS = re.compile(
    r"Gensokyo: ext4 probe: the extents of the root inode: count=(?P<count>\d+) "
    r"depth=(?P<depth>\d+) blocks=(?P<blocks>\d+)"
)
REQUESTS = re.compile(r"Gensokyo: ext4 probe: the device received (?P<requests>\d+) request")


def fail(message):
    print(f"check-ext4-probe: {message}", file=sys.stderr)
    sys.exit(1)


def parse_image_log(path):
    """Read the values that the tools of the image report."""
    values = {}
    entries = []
    with open(path, "r", encoding="utf-8", errors="replace") as handle:
        for line in handle:
            line = line.rstrip("\n")
            if line.startswith("root_entry: "):
                entries.append(line[len("root_entry: ") :])
                continue
            if ":" not in line:
                continue
            key, value = line.split(":", 1)
            values[key.strip()] = value.strip()
    return values, entries


def main():
    if len(sys.argv) != 3:
        fail("usage: check-ext4-probe.py <log of the kernel> <log of the image>")
    kernel_log = sys.argv[1]
    image_log = sys.argv[2]

    with open(kernel_log, "r", encoding="utf-8", errors="replace") as handle:
        kernel = handle.read()
    values, entries = parse_image_log(image_log)

    if "Gensokyo: ext4 probe: the observation succeeded" not in kernel:
        fail("the kernel did not report a successful observation")
    if "Gensokyo: PANIC" in kernel:
        fail("the kernel panicked")
    if "TRAP" in kernel:
        fail("the kernel took a trap")
    if "Gensokyo: boot ok" not in kernel:
        fail("the boot of the kernel did not finish")
    if "Gensokyo: ext4 probe: the capacity is" not in kernel:
        fail("the kernel did not report the capacity of the device")
    if "the device is read only" not in kernel:
        fail("the kernel did not report that the device is read only")

    # Every report of the probe has to appear exactly once: a report that
    # appears twice means that the probe ran twice or that the output of the
    # machine was mixed with another one.
    for report in (
        "the superblock:",
        "the features:",
        "the group 0:",
        "the root inode:",
        "the extents of the root inode:",
        "the root directory holds",
        "the device received",
    ):
        count = kernel.count("Gensokyo: ext4 probe: " + report)
        if count != 1:
            fail(f"the report {report!r} appears {count} times instead of once")

    superblock = SUPERBLOCK.search(kernel)
    if superblock is None:
        fail("the kernel did not report the superblock")
    features = FEATURES.search(kernel)
    if features is None:
        fail("the kernel did not report the features")
    group = GROUP.search(kernel)
    if group is None:
        fail("the kernel did not report the group of the root inode")
    root = ROOT_INODE.search(kernel)
    if root is None:
        fail("the kernel did not report the root inode")

    # The values of the superblock have to be the values that the tool of the
    # image reports. This is the check of the offsets of the parser.
    expected = {
        "block_size": "block_size",
        "blocks": "blocks_count",
        "inodes": "inodes_count",
        "inode_size": "inode_size",
        "desc_size": "desc_size",
        "blocks_per_group": "blocks_per_group",
        "inodes_per_group": "inodes_per_group",
    }
    for field, key in expected.items():
        if key not in values:
            fail(f"the log of the image does not report {key}")
        if superblock.group(field) != values[key]:
            fail(
                f"the kernel reports {field}={superblock.group(field)} "
                f"but the image reports {key}={values[key]}"
            )
    if values.get("state", "") != "clean":
        fail(f"the image is not clean: {values.get('state')}")
    if superblock.group("state") != "1":
        fail("the kernel does not report the state of a clean file system")

    # The features of the file system have to be the ones that the image
    # declares. The checksums of the metadata are not verified, and the
    # report has to say so.
    image_features = values.get("features", "")
    declares_csum = "metadata_csum" in image_features
    if declares_csum != (features.group("metadata_csum") == "1"):
        fail("the kernel and the image disagree about the checksums of the metadata")
    if features.group("integrity_verified") != "0":
        fail("the kernel claims that it verified the integrity of the metadata")
    if "has_journal" not in image_features:
        fail("the image does not have a journal, the test image is not the expected one")

    # The root inode has to be the inode number two and has to be a directory.
    if root.group("number") != "2":
        fail(f"the root inode is {root.group('number')}, not 2")
    if root.group("is_directory") != "1":
        fail("the root inode is not a directory")

    # The directory of the root has to hold more than one block, and the
    # property has to come from the size of the inode and from the extents of
    # the inode, not from the number of the files of the directory.
    extents = EXTENTS.search(kernel)
    if extents is None:
        fail("the kernel did not report the extents of the root inode")
    if extents.group("depth") != "0":
        fail(f"the extents of the root inode have the depth {extents.group('depth')}")
    if int(extents.group("blocks")) < 2:
        fail(
            "the root directory holds only "
            f"{extents.group('blocks')} block(s), the test needs more than one"
        )
    if int(root.group("size")) < 2 * 4096:
        fail(
            f"the size of the root inode is {root.group('size')}, "
            "the test needs more than one block"
        )

    # The entries of the root directory have to be the entries of the image.
    # The names are compared as the bytes of the disk, so that two names that
    # are not text are never taken for the same name.
    found = ENTRY.findall(kernel)
    if not found:
        fail("the kernel did not report any entry of the root directory")
    names = [match[3].lower() for match in found]
    expected_names = [".", ".."] + entries
    expected_hex = [name.encode("utf-8").hex() for name in expected_names]
    if names != expected_hex:
        fail(
            f"the kernel reports the entries {names} "
            f"but the image holds {expected_hex}"
        )
    count = ENTRY_COUNT.search(kernel)
    if count is None:
        fail("the kernel did not report the number of the entries")
    if int(count.group("count")) != len(names):
        fail(
            f"the kernel reports {count.group('count')} entries but printed {len(names)}"
        )

    # The image must not have changed.
    path = values.get("path", "")
    digest = values.get("sha256_before", "")
    if not path or not digest:
        fail("the log of the image does not report the digest of the image")
    with open(path, "rb") as handle:
        after = hashlib.sha256(handle.read()).hexdigest()
    if after != digest:
        fail(f"the image changed during the run: {digest} -> {after}")

    requests = REQUESTS.search(kernel)
    if requests is None:
        fail("the kernel did not report the number of the requests")
    if int(requests.group("requests")) == 0:
        fail("the kernel did not read anything")

    print(
        "check-ext4-probe: the kernel read the image of the file system: "
        f"{len(names)} entries of the root directory, "
        f"{requests.group('requests')} requests, the image did not change"
    )


if __name__ == "__main__":
    main()
