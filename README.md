# custom-os

`custom-os` is a modular Rust starter framework for composing small,
bootable research operating systems from profiles and reusable kernel modules.

The project targets x86_64 QEMU and compile-time composition. It is not a
Linux-compatible, POSIX-complete, production-secure, or general-purpose OS.

The repository is under active construction. A release is not considered
complete until its generated images have passed the documented QEMU serial
smoke tests.

## Development entry points

```console
cargo run --package custom-os-cli -- --help
cargo xtask --help
```

The pinned nightly toolchain is used for the Rust OS bootloader image builder;
host-side code remains ordinary Rust and is tested on the host target.

