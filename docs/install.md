# Installation

Install the pinned public alpha:

```sh
curl -fsSL https://github.com/yazanabuashour/querybound/releases/download/v0.1.0-alpha.1/install.sh | sh
```

The installer supports glibc Linux and macOS on x86-64 and Arm64 and installs
to `~/.local/bin` by default. It downloads the binary and `SHA256SUMS`, verifies
the exact asset, stages it in the destination directory, then renames it into
place.

Build from source with Rust 1.91.1 or newer:

```sh
cargo build --locked --release
install -m 755 target/release/querybound ~/.local/bin/querybound
```
