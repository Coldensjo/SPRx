# SPRx

A small, fast viewer, extractor and item editor for Tibia client files. Open `Tibia.dat` or `Tibia.spr`, and it finds the other one by itself.

## Development

You need [Bun](https://bun.sh) and [Rust](https://rustup.rs).

```sh
bun install
bun run tauri:dev     # on Linux: ./sprx.sh
```

## Build

```sh
bun run tauri:build:portable   # one portable .exe: src-tauri/target/release/sprx-portable.exe
bun run tauri:build            # installer: src-tauri/target/release/bundle/nsis/
bun run tauri:build:all        # both
```

[AGENTS.md](AGENTS.md) describes the code and the command-line checks.

## Credits

The code that reads `.spr` and `.dat` files is adapted from [Sprite Forge](https://github.com/Frenvius/sprite-forge) by Frenvius. Thank you!
