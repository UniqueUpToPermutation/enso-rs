# content

Textures, fonts, sounds and other assets this project loads. They're
compiled into `target/content/` (a `.png` becomes a `.png.ktx2` with mip
levels), by the `content` module when the engine starts, or by hand:

```sh
# from the project folder (the builder finds content/ from here)
cargo run --manifest-path .okami/Cargo.toml -p okami-content --bin okami-content-builder
```

Only files that changed since the last build are compiled again.

## Settings

Each kind of file has settings, set in TOML files next to the files:

- `textures.toml` (or `fonts.toml`) sets them for that kind in its folder
  and every folder below (a deeper folder's file overrides a higher one's);
- `name.png.toml` sets them for `name.png` alone.

Each file only sets what it changes:

```toml
# textures.toml
mips = true       # generate smaller levels down to 1×1
srgb = true       # colour (sRGB); false for data (normal maps, masks)
max_size = 0      # scale down so neither side exceeds this; 0: no limit
```

Fonts (`.ttf`, `.otf`) become text atlases; `fonts.toml` and
`name.ttf.toml` set:

```toml
chars = "ABC abc 123"  # the characters to include (default: ASCII and some music symbols)
glyph_px = 48.0        # atlas pixels per em: sharper up close, bigger atlas
range_px = 6.0         # how far outlines and glows can reach, in atlas pixels
```

Loading at run time goes through the `content` workstream:
`okami_content::runtime::find::<TextureImporter>(&engine)` gives a loader's
mailboxes to connect to.
