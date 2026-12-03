# `tdf`

A terminal-based PDF viewer.

Designed to be performant, very responsive, and work well with even very large PDFs. Built with [`ratatui`](https://github.com/ratatui-org/ratatui).

![What it looks like](./example_scrt.png)

## Features:
- Asynchronous Rendering
- Searching
- Hot reloading
- Responsive details about rendering/search progress
- Reactive layout
- Password-protected documents (you'll be prompted for the password)

## Installation

### macOS (Homebrew)

```sh
brew tap mkasa/tap
brew trust mkasa/tap
brew install mkasa/tap/tdf
```

Use the full name `mkasa/tap/tdf`: a plain `brew install tdf` installs the upstream version from homebrew-core.

### Linux (mise)

```sh
mise use -g github:mkasa/tdf
```

Prebuilt binaries are available for x86_64 and aarch64. They need `libfontconfig` at runtime, which most desktop distributions already have.

### From source

1. Get the rust toolchain from [rustup.rs](https://rustup.rs)
2. Run `cargo install --git https://github.com/mkasa/tdf.git`

If you want to use this with `epub`s or `cbz`s, add `--features epub` or `--features cbz` to the command line (or `--features cbz,epub` for both)

## To Build
First, you need to install the system dependencies. This will generally only include `libfontconfig` and `clang`. If you're on linux, these will probably show up in your package manager as something like `libfontconfig1-devel` or `libfontconfig-dev` and just `clang`.

If it turns out that you're missing one of these, it will fail to compile and tell you what library you're missing. Find the development package for that library in your package manager, install it, and try to build again. Now, the important steps:

1. Get the rust toolchain from [rustup.rs](https://rustup.rs)
2. Clone the repo and `cd` into it
3. Run `cargo build --release`

The binary should then be found at `./target/release/tdf`.

## Why in the world would you use this?

I dunno. Just for fun, mostly.

## Can I contribute?

Yeah, sure. Please do.

This repository is a fork of [itsjunetime/tdf](https://github.com/itsjunetime/tdf), and the two projects have different contribution policies.

### Upstream (itsjunetime/tdf)

The original author does not accept AI-generated, AI-assisted, or otherwise AI-involved code. If you plan to send a patch upstream, follow their rules and do not submit AI-assisted work there.

### This fork

Much of this fork has been written with AI assistance, and AI-assisted contributions are welcome here as long as you understand what you are submitting. In practice, that means you should be able to write the change yourself given enough time. Small patches of a few lines are fine either way, since they are easy to review.

All contributions will be treated as licensed under MPL-2.0 :)
