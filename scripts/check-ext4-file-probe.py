#!/usr/bin/env python3
"""Check the report of the ext4 file probe against the image of the file system.

The checker compares what the kernel printed with what the host knows about
the image: the values of the superblock, the size of the root directory and
the bytes of the file that the host wrote into the image. The bytes that the
kernel read are compared byte by byte with the file of the host and with the
file that debugfs takes out of the image again.

The usage is:

    check-ext4-file-probe.py <log of the kernel> <log of the image>
"""

import hashlib
import re
import sys

SUPERBLOCK = re.compile(
    r"Gensokyo: ext4 file probe: the superblock: magic=0x(?P<magic>[0-9a-f]+) "
    r"block_size=(?P<block_size>\d+) blocks=(?P<blocks>\d+) inodes=(?P<inodes>\d+) "
    r"first_data_block=(?P<first_data_block>\d+) blocks_per_group=(?P<blocks_per_group>\d+) "
    r"inodes_per_group=(?P<inodes_per_group>\d+) inode_size=(?P<inode_size>\d+) "
    r"desc_size=(?P<desc_size>\d+) state=(?P<state>\d+) groups=(?P<groups>\d+)"
)
FEATURES = re.compile(
    r"Gensokyo: ext4 file probe: the features: compat=0x(?P<compat>[0-9a-f]+) "
    r"incompat=0x(?P<incompat>[0-9a-f]+) ro_compat=0x(?P<ro_compat>[0-9a-f]+) "
    r"metadata_csum=(?P<metadata_csum>\d) integrity_verified=(?P<integrity_verified>\d)"
)
ROOT = re.compile(
    r"Gensokyo: ext4 file probe: the root inode: number=(?P<number>\d+) "
    r"mode=0x(?P<mode>[0-9a-f]+) is_directory=(?P<is_directory>\d) size=(?P<size>\d+)"
)
EXTENTS = re.compile(
    r"Gensokyo: ext4 file probe: the extents of the root inode: count=(?P<count>\d+) "
    r"depth=(?P<depth>\d+) blocks=(?P<blocks>\d+)"
)
DIRECTORY = re.compile(
    r"Gensokyo: ext4 file probe: the directory /subdir: inode=(?P<inode>\d+) "
    r"mode=0x(?P<mode>[0-9a-f]+) size=(?P<size>\d+)"
)
FILE = re.compile(
    r"Gensokyo: ext4 file probe: the file /subdir/data.bin: inode=(?P<inode>\d+) "
    r"mode=0x(?P<mode>[0-9a-f]+) size=(?P<size>\d+)"
)
NESTED = re.compile(
    r"Gensokyo: ext4 file probe: the nested directory /subdir/nested: inode=(?P<inode>\d+) "
    r"mode=0x(?P<mode>[0-9a-f]+) size=(?P<size>\d+)"
)
INNER = re.compile(
    r"Gensokyo: ext4 file probe: the file /subdir/nested/inner.bin: inode=(?P<inode>\d+) "
    r"mode=0x(?P<mode>[0-9a-f]+) size=(?P<size>\d+)"
)
UP = re.compile(
    r"Gensokyo: ext4 file probe: the file /subdir/nested/../data.bin: inode=(?P<inode>\d+) "
    r"mode=0x(?P<mode>[0-9a-f]+) size=(?P<size>\d+)"
)
DOT = re.compile(
    r"Gensokyo: ext4 file probe: the file /subdir/./data.bin: inode=(?P<inode>\d+) "
    r"mode=0x(?P<mode>[0-9a-f]+) size=(?P<size>\d+)"
)
EMPTY = re.compile(
    r"Gensokyo: ext4 file probe: the empty file: inode=(?P<inode>\d+) "
    r"mode=0x(?P<mode>[0-9a-f]+) size=(?P<size>\d+)"
)
CHUNK = re.compile(
    r"Gensokyo: ext4 file probe: chunk (?P<index>\d+): offset=(?P<offset>\d+) "
    r"length=(?P<length>\d+) remainder=(?P<remainder>\w+) hex=(?P<hex>[0-9a-f]*)"
)
READ = re.compile(
    r"Gensokyo: ext4 file probe: (?P<label>[a-z ]+): offset=(?P<offset>\d+) "
    r"length=(?P<length>\d+) remainder=(?P<remainder>\w+) hex=(?P<hex>[0-9a-f]*)"
)
ERROR = re.compile(
    r"Gensokyo: ext4 file probe: (?P<label>[a-z ]+): error=(?P<error>.+)$",
    re.MULTILINE,
)
REQUESTS = re.compile(
    r"Gensokyo: ext4 file probe: the device received (?P<requests>\d+) request"
)


def fail(message):
    print(f"check-ext4-file-probe: {message}", file=sys.stderr)
    sys.exit(1)


def parse_image_log(path):
    """Read the values that the host and the tools of the image report."""
    values = {}
    with open(path, "r", encoding="utf-8", errors="replace") as handle:
        for line in handle:
            line = line.rstrip("\n")
            if ":" not in line:
                continue
            key, value = line.split(":", 1)
            values[key.strip()] = value.strip()
    return values


def bytes_of(text):
    """The bytes that a hexadecimal text holds."""
    if len(text) % 2 != 0:
        fail("a hexadecimal text of an odd length")
    return bytes.fromhex(text)


def main():
    if len(sys.argv) != 3:
        fail("usage: check-ext4-file-probe.py <log of the kernel> <log of the image>")
    kernel_log = sys.argv[1]
    image_log = sys.argv[2]

    with open(kernel_log, "r", encoding="utf-8", errors="replace") as handle:
        kernel = handle.read()
    values = parse_image_log(image_log)

    if "Gensokyo: ext4 file probe: the observation succeeded" not in kernel:
        fail("the kernel did not report a successful observation")
    if "Gensokyo: PANIC" in kernel:
        fail("the kernel panicked")
    if "TRAP" in kernel:
        fail("the kernel took a trap")
    if "Gensokyo: boot ok" not in kernel:
        fail("the boot of the kernel did not finish")
    if "the device is read only" not in kernel:
        fail("the kernel did not report that the device is read only")

    # Every report of the probe has to appear exactly once.
    for report in (
        "the superblock:",
        "the features:",
        "the root inode:",
        "the extents of the root inode:",
        "the directory /subdir:",
        "the file /subdir/data.bin:",
        "the device received",
    ):
        count = kernel.count("Gensokyo: ext4 file probe: " + report)
        if count != 1:
            fail(f"the report {report!r} appears {count} times instead of once")

    superblock = SUPERBLOCK.search(kernel)
    if superblock is None:
        fail("the kernel did not report the superblock")
    features = FEATURES.search(kernel)
    if features is None:
        fail("the kernel did not report the features")

    # The values of the superblock have to be the values that the tool of the
    # image reports.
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
    image_features = values.get("features", "")
    if "metadata_csum" not in image_features:
        fail("the image does not have the checksums of the metadata")
    if features.group("metadata_csum") != "1":
        fail("the kernel does not report the checksums of the metadata")
    if features.group("integrity_verified") != "0":
        fail("the kernel claims that it verified the integrity of the metadata")

    # The root directory has to hold more than one block, and the property has
    # to come from the size of the inode and from the extents of the inode.
    root = ROOT.search(kernel)
    if root is None:
        fail("the kernel did not report the root inode")
    if root.group("number") != "2":
        fail(f"the root inode is {root.group('number')}, not 2")
    if root.group("is_directory") != "1":
        fail("the root inode is not a directory")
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

    # The file of the host and the file that debugfs took out of the image.
    content_path = values.get("content", "")
    if not content_path:
        fail("the log of the image does not report the file of the host")
    with open(content_path, "rb") as handle:
        content = handle.read()
    if values.get("content_size", "") != str(len(content)):
        fail("the log of the image does not report the size of the file of the host")
    digest = values.get("content_sha256", "")
    if hashlib.sha256(content).hexdigest() != digest:
        fail("the file of the host does not match its digest")
    dump_path = values.get("dump", "")
    if not dump_path:
        fail("the log of the image does not report the file of debugfs")
    with open(dump_path, "rb") as handle:
        dump = handle.read()
    if dump != content:
        fail(
            "the file that debugfs took out of the image holds "
            f"{len(dump)} byte(s) and the file of the host holds {len(content)}"
        )

    # The file of the kernel has to be the file of the host.
    file_report = FILE.search(kernel)
    if file_report is None:
        fail("the kernel did not report the file of the directory")
    if int(file_report.group("size")) != len(content):
        fail(
            f"the kernel reports the size {file_report.group('size')} "
            f"but the file of the host holds {len(content)} byte(s)"
        )
    directory = DIRECTORY.search(kernel)
    if directory is None:
        fail("the kernel did not report the directory of the file")
    if int(directory.group("size")) < 4096:
        fail("the directory of the file holds less than one block")

    # Every read of the kernel has to leave the rest of its buffer alone.
    for match in CHUNK.finditer(kernel):
        if match.group("remainder") != "unchanged":
            fail("a read of the kernel changed the bytes behind the bytes it read")
    for match in READ.finditer(kernel):
        if match.group("remainder") != "unchanged":
            fail("a read of the kernel changed the bytes behind the bytes it read")

    # The chunks of the file have to follow each other and have to hold the
    # bytes of the file of the host.
    chunks = CHUNK.findall(kernel)
    if not chunks:
        fail("the kernel did not report a single chunk of the file")
    offset = 0
    for index, chunk in enumerate(chunks):
        if int(chunk[1]) != offset:
            fail(f"the chunk {index} starts at {chunk[1]} instead of {offset}")
        length = int(chunk[2])
        data = bytes_of(chunk[4])
        if len(data) != length:
            fail(f"the chunk {index} holds {len(data)} byte(s) instead of {length}")
        if data != content[offset:offset + length]:
            fail(f"the bytes of the chunk {index} are not the bytes of the file")
        offset += length
    if offset != len(content):
        fail(f"the chunks hold {offset} byte(s) and the file holds {len(content)}")

    # The read that crosses the end of a block.
    crossing = READ.search(kernel)
    if crossing is None or crossing.group("label").strip() != "the crossing":
        fail("the kernel did not report the read that crosses a block")
    if crossing.group("offset") != "4095" or crossing.group("length") != "16":
        fail("the read that crosses a block has the wrong offset or length")
    if bytes_of(crossing.group("hex")) != content[4095:4111]:
        fail("the bytes of the read that crosses a block are not the bytes of the file")

    # The read at the end of the file and the reads behind it.
    tail = READ.search(kernel, crossing.end())
    if tail is None or tail.group("label").strip() != "the tail":
        fail("the kernel did not report the read at the end of the file")
    if int(tail.group("length")) != 10:
        fail(f"the read at the end of the file returned {tail.group('length')} byte(s)")
    if bytes_of(tail.group("hex")) != content[len(content) - 10:]:
        fail("the bytes of the read at the end of the file are not the bytes of the file")
    for label in ("the end", "the past the end"):
        match = re.search(
            r"Gensokyo: ext4 file probe: " + label + r": offset=(\d+) length=(\d+) remainder=(\w+)",
            kernel,
        )
        if match is None:
            fail(f"the kernel did not report the read {label!r}")
        if match.group(2) != "0":
            fail(f"the read {label!r} returned {match.group(2)} byte(s) instead of none")
        if match.group(3) != "unchanged":
            fail(f"the read {label!r} changed the bytes behind the bytes it read")

    # The directory in the directory of the file, and the file in it.
    nested = NESTED.search(kernel)
    if nested is None:
        fail("the kernel did not report the nested directory")
    inner = INNER.search(kernel)
    if inner is None:
        fail("the kernel did not report the file of the nested directory")
    if nested.group("inode") == inner.group("inode"):
        fail("the nested directory and the file in it have the same inode")
    if inner.group("size") != str(len(content)):
        fail(
            f"the kernel reports the size {inner.group('size')} of the file in the "
            f"nested directory but the file of the host holds {len(content)} byte(s)"
        )

    # The parent of a directory and the current directory, named by a path.
    up = UP.search(kernel)
    if up is None:
        fail("the kernel did not report the file that the parent of a directory names")
    if up.group("inode") != file_report.group("inode"):
        fail(
            f"the path with a parent names the inode {up.group('inode')} "
            f"and the file of the directory is the inode {file_report.group('inode')}"
        )
    dot = DOT.search(kernel)
    if dot is None:
        fail("the kernel did not report the file that the current directory names")
    if dot.group("inode") != file_report.group("inode"):
        fail(
            f"the path with the current directory names the inode {dot.group('inode')} "
            f"and the file of the directory is the inode {file_report.group('inode')}"
        )

    # The empty file.
    empty = EMPTY.search(kernel)
    if empty is None:
        fail("the kernel did not report the empty file")
    if empty.group("size") != "0":
        fail(f"the empty file holds {empty.group('size')} byte(s) instead of none")
    empty_read = re.search(
        r"Gensokyo: ext4 file probe: the empty file: offset=(\d+) length=(\d+) remainder=(\w+)",
        kernel,
    )
    if empty_read is None:
        fail("the kernel did not read the empty file")
    if empty_read.group(2) != "0":
        fail(f"the read of the empty file returned {empty_read.group(2)} byte(s)")

    # The paths and the reads that have to fail.
    for label, error in (
        ("the missing path", "not found"),
        ("a regular file as a directory", "not a directory"),
        ("a regular file as a directory with a dot", "not a directory"),
        ("a separator at the end of a file", "not a directory"),
        ("the symbolic link", "unsupported: a symbolic link"),
        ("the directory as a file", "is a directory"),
    ):
        found = None
        for candidate in ERROR.finditer(kernel):
            if candidate.group("label").strip() == label:
                found = candidate
                break
        if found is None:
            fail(f"the kernel did not report the error of {label!r}")
        if found.group("error").strip() != error:
            fail(
                f"the error of {label!r} is {found.group('error').strip()!r} "
                f"instead of {error!r}"
            )

    # The image must not have changed.
    path = values.get("path", "")
    before = values.get("sha256_before", "")
    if not path or not before:
        fail("the log of the image does not report the digest of the image")
    with open(path, "rb") as handle:
        after = hashlib.sha256(handle.read()).hexdigest()
    if after != before:
        fail(f"the image changed during the run: {before} -> {after}")

    requests = REQUESTS.search(kernel)
    if requests is None:
        fail("the kernel did not report the number of the requests")
    if int(requests.group("requests")) == 0:
        fail("the kernel did not read anything")

    print(
        "check-ext4-file-probe: the kernel read the file of the image: "
        f"{len(content)} byte(s) in {len(chunks)} chunk(s), "
        f"{requests.group('requests')} requests, the image did not change"
    )


if __name__ == "__main__":
    main()
