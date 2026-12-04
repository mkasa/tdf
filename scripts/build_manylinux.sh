#!/bin/bash
# Build the Linux release binary inside a manylinux_2_28 container
# (AlmaLinux 8, glibc 2.28), so that it runs on RHEL 8 and later as well as
# on Ubuntu 20.04+ / Debian 10+. Used by the release job in
# .github/workflows/mkasa-release.yml; to try it locally (from the repository root):
#
#   docker run --rm -v "$PWD":/src -w /src quay.io/pypa/manylinux_2_28_$(uname -m) \
#       scripts/build_manylinux.sh <output-file>
#
# The binary is written to <output-file> (default: dist/tdf).
set -euo pipefail

OUT=${1:-dist/tdf}

# fontconfig: mupdf's system-fonts feature links against it.
# clang-devel: libclang for bindgen in mupdf-sys.
dnf install -y -q fontconfig-devel clang-devel

if ! command -v cargo >/dev/null 2>&1; then
    # The toolchain itself comes from rust-toolchain.toml.
    curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain none
    # shellcheck disable=SC1091
    source "$HOME/.cargo/env"
fi

# Keep the container's build out of a target/ the host may be using.
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-target-manylinux}
cargo build --locked --profile production

mkdir -p "$(dirname "$OUT")"
cp "$CARGO_TARGET_DIR/production/tdf" "$OUT"

# Report the newest glibc symbol version the binary needs; it must not
# exceed 2.28.
need=$(objdump -T "$OUT" | grep -o 'GLIBC_[0-9.]*' | sort -uV | tail -1)
echo "$OUT requires $need"
if [[ "$(printf '%s\n' "$need" GLIBC_2.28 | sort -V | tail -1)" != GLIBC_2.28 ]]; then
    echo "error: $OUT needs a glibc newer than 2.28" >&2
    exit 1
fi
