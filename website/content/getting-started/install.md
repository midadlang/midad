---
title: Install midad
description: Install the midad compiler from a prebuilt archive, cargo, Homebrew, or a source checkout, and check that it works.
---

# Install

`midad` is a single binary. It needs no runtime, no package manager and no
service. Pick whichever of these fits your machine.

## Requirements

| what | needed for |
| --- | --- |
| nothing | `check`, `run`, `fmt`, `vendor`, `new`, bundled `build` |
| a C compiler (`cc`) | `build --native-all` and `--native-handlers`, which emit C |
| Rust (stable) | installing with `cargo install`, or building from source |
| `libsqlite3` at run time | programs that call `db.*` (the interpreter loads it with `dlopen`) |

There is no Node, no Python and no Go in the toolchain. The interpreter and the
C backend are one binary.

## Prebuilt archives

{{archives}}

Download one from the [releases page](https://github.com/midadlang/midad/releases),
unpack it, and put both files it holds on your `PATH`:

```console
$ curl -LO https://github.com/midadlang/midad/releases/download/v{{version}}/midad-x86_64-unknown-linux-gnu.tar.gz
$ curl -LO https://github.com/midadlang/midad/releases/download/v{{version}}/midad-x86_64-unknown-linux-gnu.tar.gz.sha256
$ sha256sum -c midad-x86_64-unknown-linux-gnu.tar.gz.sha256
$ tar xzf midad-x86_64-unknown-linux-gnu.tar.gz
$ mkdir -p ~/.local/bin
$ install -m 0755 midad libmidad_rt.a ~/.local/bin/
$ export PATH="$HOME/.local/bin:$PATH"
```

The archive holds two files: `midad`, and `libmidad_rt.a`, the runtime archive a
whole-program Cranelift build links into the executable it writes. Keep them in
the same directory. The compiler looks for the archive next to the running
binary first, then where the build tree was, and `MIDAD_RT_A` overrides both;
without it `midad build --native-all --backend cranelift` stops and prints the
paths it tried. The C backend does not need it.

The `mkdir` is there because `~/.local/bin` does not exist on a machine that has
never installed a per-user program, and `install` will not create it: it fails
with `No such file or directory`. The `export` lasts for that shell, and most
systems do not have `~/.local/bin` on `PATH` already, so add the same line to
`~/.bashrc` or `~/.zshrc`. If you would rather not touch `PATH`, install to
`/usr/local/bin` instead, which is already on it:

```console
$ sudo install -m 0755 midad libmidad_rt.a /usr/local/bin/
```

## With cargo

```console
$ cargo install midad --locked
$ midad --version
midad 0.5.1
```

crates.io has **0.5.1**, published 2026-12-07, so this path installs the release
before this one. {{version}} is on the [releases page](https://github.com/midadlang/midad/releases)
and in the Homebrew tap; it is not in the crate registry yet. Use the archive
above if you want what the rest of this documentation describes.

This builds the command line from the published crate. One thing it does not
put next to the binary is `libmidad_rt.a`, the runtime archive the Cranelift
backend links into the executables it builds. The C backend does not need it.
If you want Cranelift builds from a `cargo install`, build the archive in a
checkout and point `MIDAD_RT_A` at it:

```console
$ cargo build --release -p midad-rt
$ export MIDAD_RT_A="$PWD/target/release/libmidad_rt.a"
```

The release archives ship the archive already, so this only affects
`cargo install`.

## With Homebrew

```console
$ brew install midadlang/tap/midad
```

The tap is `midadlang/homebrew-tap` and the formula installs the release archive
for your platform.

## From a checkout

With Rust stable and, for the C backend, a C compiler:

```console
$ git clone https://github.com/midadlang/midad
$ cd midad
$ sh install.sh
```

`install.sh` builds a release binary and copies it to `~/.local/bin`, and tells
you if that directory is not on your `PATH`. `PREFIX=/usr/local sh install.sh`
puts it somewhere else.

If you would rather keep the build in place:

```console
$ cargo build --release
$ export PATH="$PWD/target/release:$PATH"
```

## Check that it works

```console
$ midad --version
midad {{version}}
$ midad
```

`midad` with no arguments prints its usage and exits with code 2. If you see
the usage, the install worked.

Next: [your first program](first-program.md).
