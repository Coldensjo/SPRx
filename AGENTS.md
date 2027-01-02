# SPRx — Agent Guide

A small, fast viewer, extractor and item editor for Tibia client files. Tauri 2, React 18 + TypeScript + Vite, Rust
(`src-tauri/`), Bun. How to run and build it is in [README.md](README.md).

## Checks

- Frontend: `bun run build`. Backend: `cargo check` in `src-tauri/`.
- There are no unit tests. The probes do that work, run from `src-tauri/`:

```sh
cargo run --example probe_dat -- <file.dat> <file.spr> [out_dir]          # renders things to PNG; compare before and after
cargo run --example probe -- <file.spr> [out.png] [start_id]
cargo run --release --example roundtrip -- <file.dat> [file.spr] [items.otb] [items.xml]
cargo run --release --example edit_test -- <asset_dir> <scratch_dir>
```

**Run `roundtrip` and `edit_test` after every change to a reader or writer.** Writing without edits must give back every
byte.

The version number stands in three files: `package.json`, `src-tauri/tauri.conf.json`, `src-tauri/Cargo.toml`.

## Where things are

- Backend (`src-tauri/src/`): `lib.rs` has the commands, `spr.rs`, `dat.rs`, `otb.rs` and `itemsxml.rs` read and write one
  format each, `protocol.rs` serves the pictures.
- Frontend (`src/`): `App.tsx` owns the open files and tabs, `Viewer.tsx` shows sprites, `ThingsView.tsx` things,
  `ThingEditor.tsx` edits them, `spr.ts` holds all calls to the backend.
- **A new command** goes into `lib.rs` and its `generate_handler!`, then with its types into `spr.ts` (camelCase). **A new
  picture route** goes into `protocol.rs` `dispatch`, with its address in `spr.ts`.

## File formats

- `.spr`: 32×32 sprites. The reader tries several header layouts and takes the best. `.otfi` with `transparency: true`
  means RGBA.
- `.dat`: items start at id 100, outfits, effects and missiles at 1. The parser tries the flag tables of each version until
  one ends exactly at the end of the file. 7.50 and older has no patternZ byte. Entries without sprites are legal.
- Keep the comments that explain how a format is detected.

## Editing without loss

- `Thing.attrs` and `Thing.groups` are what is written. `width`, `frames`, `sprite_index` and `props` are only derived for
  the view: never write from them.
- Each attribute keeps its bytes in `raw`, and they are written back as long as the value is unchanged. Unknown flags are
  kept, and the order is never changed.
- `validate_thing` refuses what the file's layout cannot hold.
- A sprite is replaced in place only when one slot uses it; otherwise it gets a new id. Untouched sprites keep their order.
- In `items.xml` only the changed `<item>` is written anew. `items.otb` is kept as a raw tree.
- Saving writes a temporary file and renames it, only for files with changes.

## Frontend

- Function components and hooks, `memo` on grid rows. Lists are virtualized. CSS classes start with `ss-`; no CSS-in-JS,
  no Tailwind.
- Editor fields commit on blur or Enter. After any edit call `onEdited(spriteCount?)`: it refreshes the picture caches and
  the Save button.
- Dropped pictures arrive in `App.tsx` and go through `imageDropRef` to `ThingsView`, which looks at what is under the
  cursor.

## What not to do

- No network: this is a tool for local files.
- Do not break the two picture addresses, `spr://` and on Windows `http://spr.localhost`.
- Do not ask the user for the format or version of a file: it is detected.
- No dependency on Sprite Forge; its code is adapted here.
- No tests, docs or config files unless asked.
