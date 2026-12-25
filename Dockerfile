# Gensokyo OS Kernel Build & Evaluation Environment
#
# Matches the verified 2026 competition container image:
#   - Education mirror: docker.educg.net/cg/os-contest:20260510
#     (manifest sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58)
#   - Docker Hub mirror: zhouzhouyi/os-contest:20260510
#     (manifest sha256:85dec949df7cef41fd03d30c6ad69f952204540e18d2c62bced9d2e262fef12d)
#   - Shared config digest: sha256:60e9bfa0ecdc6be93d9beb6b1d249f34163b08e32e97f090590a93a92e9357ac
#
# Base image contents (Ubuntu 24.04, linux/amd64):
#   - Rust toolchain: nightly-2025-05-20 (rustc 1.89.0-nightly 60dabef95)
#     with pre-installed targets:
#       * riscv64imac-unknown-none-elf
#       * loongarch64-unknown-none-softfloat
#     and rustfmt / clippy components
#   - QEMU: qemu-system-riscv64 10.0.2 & qemu-system-loongarch64 10.0.2
#   - Cross GCC toolchains (RV64/LA64 glibc & musl) and Python 3
#
# Usage:
#   # 1. Build the reproducible environment image
#   docker build -t gensokyo-env .
#
#   # 2. Build kernel-rv, kernel-la, disk.img, and disk-la.img completely offline
#   docker run --rm --network none -v "$PWD":/workspace -w /workspace gensokyo-env make all
#
#   # 3. Run host unit tests, formatting checks, and dual-architecture Clippy gates
#   docker run --rm --network none -v "$PWD":/workspace -w /workspace gensokyo-env make check
#
# To pull from Docker Hub instead of the education mirror:
#   docker build --build-arg BASE_IMAGE=zhouzhouyi/os-contest:20260510 -t gensokyo-env .

ARG BASE_IMAGE=docker.educg.net/cg/os-contest:20260510
FROM ${BASE_IMAGE}

LABEL org.opencontainers.image.title="Gensokyo OS Kernel Build Environment" \
      org.opencontainers.image.description="Reproducible offline build and QEMU verification environment for Gensokyo (RISC-V 64 & LoongArch 64)" \
      org.opencontainers.image.licenses="Apache-2.0"

ENV RUSTUP_TOOLCHAIN=nightly-2025-05-20 \
    CARGO_NET_OFFLINE=true \
    LC_ALL=C.UTF-8 \
    LANG=C.UTF-8

# Verify all required offline build and verification tools exist in the base image.
RUN set -eux; \
    rustc +nightly-2025-05-20 --version; \
    cargo +nightly-2025-05-20 --version; \
    rustup target list --installed --toolchain nightly-2025-05-20 | grep -qx 'riscv64imac-unknown-none-elf'; \
    rustup target list --installed --toolchain nightly-2025-05-20 | grep -qx 'loongarch64-unknown-none-softfloat'; \
    python3 --version; \
    make --version | head -n 1; \
    qemu-system-riscv64 --version | head -n 1; \
    qemu-system-loongarch64 --version | head -n 1

WORKDIR /workspace

CMD ["make", "all"]
