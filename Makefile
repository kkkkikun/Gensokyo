ARCH ?= riscv64
PROFILE ?= release
# The submission service calls make all without extra feature arguments.
# Explicit FEATURES= remains available for boot-only development probes.
FEATURES ?= contest
GDB ?= 0

.PHONY: all build run smoke prepare fmt check check-virtio

all:
	bash scripts/build.sh riscv64 $(PROFILE) '$(FEATURES)'
	bash scripts/build.sh loongarch64 $(PROFILE) '$(FEATURES)'
	python3 scripts/make-aux-fat32.py disk.img
	python3 scripts/make-aux-fat32.py disk-la.img

build:
	bash scripts/build.sh $(ARCH) $(PROFILE) '$(FEATURES)'

run: build
	bash scripts/run.sh $(ARCH) $(GDB)

smoke:
	bash scripts/smoke.sh

prepare:
	python3 scripts/prepare-vendor.py

fmt: prepare
	cargo +nightly-2025-05-20 fmt --all --check

check: fmt
	cargo +nightly-2025-05-20 test --lib --config config/cargo.toml --offline --locked
	cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf -- -D warnings
	cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat -- -D warnings

# The gates of the optional VirtIO driver library. The library must build for
# both architectures, pass the lint of both architectures and leave the host
# tests of the library green. The Makefile's default contest build also
# enables this library; this target isolates its development gates.
check-virtio: prepare
	cargo +nightly-2025-05-20 test --lib --config config/cargo.toml --offline --locked --features virtio-blk
	cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features virtio-blk -- -D warnings
	cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features virtio-blk -- -D warnings
