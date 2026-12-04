#!/bin/bash
# Print the Homebrew formula for mkasa/homebrew-tap (Formula/tdf.rb).
# Usage: scripts/homebrew-formula.sh <tag> <SHA256SUMS file>
set -euo pipefail

tag="$1"
sums="$2"
base="https://github.com/mkasa/tdf/releases/download/${tag}"

sha() {
  local s
  s=$(awk -v f="$1" '$2 == f || $2 == "*" f { print $1 }' "$sums")
  if [ -z "$s" ]; then
    echo "no checksum for $1 in $sums" >&2
    exit 1
  fi
  echo "$s"
}

darwin_arm=$(sha tdf-aarch64-apple-darwin)
darwin_intel=$(sha tdf-x86_64-apple-darwin)
linux_arm=$(sha tdf-aarch64-unknown-linux-gnu)
linux_intel=$(sha tdf-x86_64-unknown-linux-gnu)

cat <<RUBY
class Tdf < Formula
  desc "Terminal-based PDF viewer (mkasa's fork of itsjunetime/tdf)"
  homepage "https://github.com/mkasa/tdf"
  license "AGPL-3.0-only"

  on_macos do
    on_arm do
      url "${base}/tdf-aarch64-apple-darwin"
      sha256 "${darwin_arm}"
    end
    on_intel do
      url "${base}/tdf-x86_64-apple-darwin"
      sha256 "${darwin_intel}"
    end
  end

  # The Linux binaries are built against glibc 2.28 and need the system's
  # libfontconfig.
  on_linux do
    on_arm do
      url "${base}/tdf-aarch64-unknown-linux-gnu"
      sha256 "${linux_arm}"
    end
    on_intel do
      url "${base}/tdf-x86_64-unknown-linux-gnu"
      sha256 "${linux_intel}"
    end
  end

  def install
    bin.install Dir["tdf-*"].first => "tdf"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/tdf --version")
  end
end
RUBY
