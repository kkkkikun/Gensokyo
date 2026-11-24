# Original hidden crate inputs

The submission service may filter every hidden path component. Each crate's
original `vendor/<crate>/cargo-checksum.json` still lists such inputs; Cargo
must verify the complete list, not a manifest with entries removed.

These files preserve the exact original bytes of 35 registered hidden
inputs from 17 vendored packages (including the optional RAMFS component). A backup is stored at
`config/vendor-hidden/<crate>/<SHA256>`; its original path and expected hash
are in that crate's unmodified checksum manifest. `scripts/prepare-vendor.py`
restores missing files and `.cargo-checksum.json`, rejecting conflicts,
damaged backups, path traversal and symlinks. It neither fetches content nor
changes package hashes. Existing files must already match; none are replaced.

The inputs are third-party crate metadata, chiefly VCS records and CI files,
under their original packages' licenses; the original license and attribution
files remain in `vendor/`. Package versions, licenses and provenance are
recorded in `docs/references.md`. Backups are build-distribution metadata,
not project-authored workflows or additional compiled dependencies.
