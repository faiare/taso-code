# Taso Code

**T**aso **A**in't **S**low, **O**kay?

A lightweight IDE written in Rust with [GPUI](https://www.gpui.rs/). It is still early in development, and for now it only runs on macOS.

## Installing

You will need a Mac with Apple silicon and macOS 26 or later. Download the disk image from the [latest release](https://github.com/faiare/taso-code/releases/latest), open it, and drag Taso Code to the Applications folder.

## Building

You will need:

- Rust (2024 edition)
- Xcode
- Zig 0.17

To run it:

```sh
cargo run --release
```

To open a project directly, pass its path:

```sh
cargo run --release -- path/to/project
```

To build the macOS app, install [cargo-about](https://github.com/EmbarkStudios/cargo-about), which collects the licenses of the dependencies, and run the script. The app is written to `target/release`.

```sh
cargo install cargo-about --version 0.9.3 --locked --features cli
./macos/bundle.sh
```

The app can also install a `taso` command that opens directories and files from the terminal. Choose the only item in the ツール (Tools) menu.

## The name

Taso stands for "Taso Ain't Slow, Okay?", and yes, the T stands for Taso.

It also means "level" or "layer" in Finnish. In old Japanese, *taso* (誰そ) means "who is it?", which is a fair question to ask of most code, even your own.

## License

Licensed under either the [Apache License 2.0](LICENSE-APACHE) or the [MIT license](LICENSE-MIT), at your option.

Unless you say otherwise, any contribution you submit for inclusion in this project will be dual-licensed as above, without any additional terms.

The app includes other open source software. Its licenses come with the app: choose オープンソースライセンス (Open source licenses) in the app menu.
