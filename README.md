# Taso Code

**T**aso **A**in't **S**low, **O**kay?

A lightweight IDE written in Rust with [GPUI](https://www.gpui.rs/). It is still early in development, and for now it only runs on macOS.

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

To build the macOS app, run `./macos/bundle.sh`. The app is written to `target/release`.

The app can also install a `taso` command that opens directories and files from the terminal. Choose the only item in the ツール (Tools) menu.

## The name

Taso stands for "Taso Ain't Slow, Okay?", and yes, the T stands for Taso.

It also means "level" or "layer" in Finnish. In old Japanese, *taso* (誰そ) means "who is it?", which is a fair question to ask of most code, even your own.

## License

Licensed under either the [Apache License 2.0](LICENSE-APACHE) or the [MIT license](LICENSE-MIT), at your option.

Unless you say otherwise, any contribution you submit for inclusion in this project will be dual-licensed as above, without any additional terms.
