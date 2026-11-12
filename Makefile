ARCH ?= riscv64
PROFILE ?= release
FEATURES ?=
GDB ?= 0

.PHONY: all build run smoke fmt check

all:
	bash scripts/build.sh riscv64 $(PROFILE) '$(FEATURES)'
	bash scripts/build.sh loongarch64 $(PROFILE) '$(FEATURES)'

build:
	bash scripts/build.sh $(ARCH) $(PROFILE) '$(FEATURES)'

run: build
	bash scripts/run.sh $(ARCH) $(GDB)

smoke:
	bash scripts/smoke.sh

fmt:
	cargo +nightly-2025-05-20 fmt --all --check

check: fmt
	cargo +nightly-2025-05-20 test --lib --offline --locked
	cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf -- -D warnings
	cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat -- -D warnings
