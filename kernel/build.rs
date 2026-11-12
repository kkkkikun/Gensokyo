use std::{env, fs, path::PathBuf};

fn main() {
    // Host library tests use normal std linking, not the bare-metal link script.
    if env::var("CARGO_CFG_TARGET_OS").unwrap() != "none" {
        return;
    }
    let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap();
    // Board-specific physical load addresses, not a shared virtual-memory model.
    // QEMU LA virt maps RAM above 256 MiB starting at physical 0x80000000.
    let (output_arch, physical_base) = match arch.as_str() {
        "riscv64" => ("riscv", "0x80200000"),
        "loongarch64" => ("loongarch", "0x80200000"),
        other => panic!("unsupported kernel architecture: {other}"),
    };
    let template = fs::read_to_string("linker.ld.in").unwrap();
    let linker = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("kernel.ld");
    fs::write(
        &linker,
        template
            .replace("@ARCH@", output_arch)
            .replace("@PHYSICAL_BASE@", physical_base),
    )
    .unwrap();
    println!("cargo:rerun-if-changed=linker.ld.in");
    println!("cargo:rustc-link-arg=-T{}", linker.display());
    println!("cargo:rustc-link-arg=--build-id=none");
}
