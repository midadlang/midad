#!/bin/sh
# Install midad from a release archive.
#
#   curl -fsSL https://midad.dev/install.sh | sh
#
# What it does: picks the archive for this machine, checks its published
# sha256, and unpacks `midad` and `libmidad_rt.a` into ~/.local/bin (or
# $MIDAD_PREFIX/bin). Nothing else is touched, and nothing is downloaded from
# anywhere but the release page.
#
# `libmidad_rt.a` lands next to the binary on purpose, not in a library
# directory: the compiler looks for it beside the running `midad` first, and a
# `--native-all --backend cranelift` build links it from there.
#
# Windows is not supported: the releases carry Linux (glibc x86-64 and arm64)
# and macOS (Apple silicon and Intel) archives only. On Windows, run this
# inside WSL.
#
# Environment:
#   MIDAD_VERSION   install a specific version, e.g. MIDAD_VERSION=0.7.0
#   MIDAD_PREFIX    install under PREFIX/bin, default $HOME/.local
set -eu

fail() {
  printf 'install: %s\n' "$1" >&2
  exit 1
}

case "$(uname -s)" in
  Linux) os=unknown-linux-gnu ;;
  Darwin) os=apple-darwin ;;
  MINGW*|MSYS*|CYGWIN*) fail "Windows is not supported. Run this inside WSL." ;;
  *) fail "unsupported system: $(uname -s). Linux and macOS archives are published." ;;
esac

case "$(uname -m)" in
  x86_64|amd64) arch=x86_64 ;;
  arm64|aarch64) arch=aarch64 ;;
  *) fail "unsupported machine: $(uname -m). The archives are x86_64 and aarch64." ;;
esac

target="$arch-$os"
version="${MIDAD_VERSION:-}"
if [ -z "$version" ]; then
  # The latest release, read from the redirect the releases page answers with.
  latest="$(curl -fsSLI -o /dev/null -w '%{url_effective}' https://github.com/midadlang/midad/releases/latest)" \
    || fail "could not reach the release page"
  version="${latest##*/v}"
  [ -n "$version" ] || fail "could not read the latest version from $latest"
fi

asset="midad-$target.tar.gz"
base="https://github.com/midadlang/midad/releases/download/v$version"
dir="${MIDAD_PREFIX:-$HOME/.local}/bin"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT INT TERM

printf 'install: midad %s for %s\n' "$version" "$target"
if ! curl -fsSL "$base/$asset" -o "$tmp/$asset"; then
  # 0.7.0 went out without the macOS arm64 archive: no Apple-silicon runner was
  # assigned to the release job. A later release may attach one, so the download
  # is still tried and only its failure explains itself.
  if [ "$target" = "aarch64-apple-darwin" ]; then
    fail "this release has no macOS Apple silicon archive ($base/$asset). Build from a checkout instead: https://midad.dev/docs/getting-started/install/"
  fi
  fail "no archive at $base/$asset"
fi
curl -fsSL "$base/$asset.sha256" -o "$tmp/$asset.sha256" || fail "no checksum at $base/$asset.sha256"

expected="$(cut -d' ' -f1 "$tmp/$asset.sha256")"
if command -v sha256sum >/dev/null 2>&1; then
  actual="$(sha256sum "$tmp/$asset" | cut -d' ' -f1)"
elif command -v shasum >/dev/null 2>&1; then
  actual="$(shasum -a 256 "$tmp/$asset" | cut -d' ' -f1)"
else
  fail "no sha256sum or shasum to check the archive with"
fi
[ "$expected" = "$actual" ] || fail "checksum mismatch: the archive is not the one the release published"

tar -xzf "$tmp/$asset" -C "$tmp" || fail "could not unpack $asset"
mkdir -p "$dir"
install -m 0755 "$tmp/midad" "$dir/midad" 2>/dev/null || {
  cp "$tmp/midad" "$dir/midad" && chmod 0755 "$dir/midad"
}
# Not an `&&` list: under `set -e` a missing file would end the script here with
# the install already done, which reads as a failure.
if [ -f "$tmp/libmidad_rt.a" ]; then
  cp "$tmp/libmidad_rt.a" "$dir/libmidad_rt.a"
fi

printf 'install: %s/midad\n' "$dir"
case ":$PATH:" in
  *":$dir:"*) ;;
  *) printf 'install: add %s to PATH to run it, or move the binary somewhere already on PATH\n' "$dir" ;;
esac
# The version the binary reports is the last check: an archive that carries the
# wrong build would otherwise install quietly and answer `--version` with
# something the person did not ask for.
installed="$("$dir/midad" --version 2>&1)" || fail "installed binary does not run: $installed"
case "$installed" in
  *"$version"*) printf 'install: %s\n' "$installed" ;;
  *) fail "installed binary reports '$installed', expected version $version" ;;
esac
