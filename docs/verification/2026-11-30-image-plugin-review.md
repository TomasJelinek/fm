# Image plugin review — 2026-11-30

## Scope

A review of the shared image decoder (`plugins/image-decoder`), the image viewer
(`plugins/midnight-viewer-image`) and the image thumbnailer
(`plugins/midnight-thumbnail-image`) for defects on hostile input: panics, unbounded
memory or work, color and orientation handling, threading, protocol use and dead code.

## Method

Source reading of the three workspaces, then measurements with temporary probe tests that
are not part of the repository:

- A mutation run over images that image-rs encoded (PNG gray, gray-alpha, RGBA, 16-bit
  and with an ICC profile; JPEG color and gray; GIF; WebP; BMP; ICO; TIFF 8- and 16-bit),
  the two AVIF fixtures and an SVG with gradients, filters, patterns, markers, clip paths,
  masks, `use` and text: 1 to 6 random byte edits each, decoded in full and as a 5 x 7
  thumbnail, every panic caught and every decode over 1.5 s reported. The non-AVIF images
  ran 31,500 edits each (882,000 decodes); the AVIF fixtures ran until the first abort
  below.
- SVG documents built to stress the reference pass, timed with `decode`.

Linux 7.0.0-44-generic, Intel Core Ultra 9 285K, debug test profile of the decoder
workspace (optimized as that workspace configures it).

## Results

Raster formats other than AVIF: no panic, no slow decode, and every thumbnail fitted its
bound.

The SVG reference pass did unbounded work of its own before conversion:

| Document | Before | After |
| --- | --- | --- |
| 40,000 `<g id="a"/>`, 40,000 `<rect fill="url(#a)"/>` (1.3 MB) | accepted after 5.3 s | refused in 38 ms |
| 40,000 unknown elements with one ID, 40,000 `use` of it (1.2 MB) | accepted after 5.8 s | refused in 44 ms |
| 40,000 `<g id=""/>`, 40,000 `<textPath href="#"/>` (1.2 MB) | accepted after 8.3 s | refused in 59 ms |
| 20 levels of `use` passing `context-fill`/`context-stroke` on (1.7 KB) | 65 ms, doubling per level; 28 levels exhaust memory | 0.3 ms |
| `url(#x)` 20,000 times inherited by 20,000 shapes (280 KB) | 1.1 s | 4 ms |
| 80,000 `foreignObject` children of one `switch` (1.3 MB) | 14.6 s | 5.6 ms |

The times grew with the square of the size (the context levels exponentially), so
documents near the 4 MiB source bound took minutes. The fix charges every examined target,
missing reference and copied reference against the expansion budget, keeps reference lists
free of repeats and decides a `switch` fallback once per `switch`. The regression tests
`repeated_ids_and_long_inherited_reference_lists_are_bounded`,
`context_paint_passed_through_many_levels_stays_one_reference` and
`many_html_children_of_a_switch_are_checked_in_linear_time` (`tests/svg_safety.rs`) failed
against the previous pass (a document accepted after 5.3 s; a 512 MiB allocation failing
under a 3 GB address-space limit; 99.5 s against a 10 s bound) and pass with the fix.

`bash scripts/validate.sh --offline --only viewer-image,thumbnail-image,image-process-ignored`
passed: 6 steps, 229 tests, none failed. `cargo fmt -- --check` and
`cargo clippy --all-targets -- -D warnings` passed for the three workspaces.

## Fixed afterwards: monochrome AVIF

An 8-bit AVIF whose primary item is 4:0:0 (a gray image, or the `draw_points_idat.avif`
fixture with its primary item pointed at its alpha bitstream) aborted the debug decoder:
the patched image-rs (`vendor/image`, `src/codecs/avif/decoder.rs`, 8-bit branch of
`read_image`) built U and V plane slices from the null pointers dav1d leaves for 4:0:0,
so dav1d 0.11.0's `Plane::as_ref` failed the `slice::from_raw_parts` precondition, a
non-unwinding panic; release builds were left with undefined behavior. The 8-bit branch
now passes empty chroma planes for 4:0:0, as the 10/12-bit branch did
(`vendor/image/MIDNIGHT_PATCH.md`). The test
`a_gray_avif_decodes_without_reading_absent_chroma_planes` (`tests/avif.rs`) aborted
with that precondition before the change and passes after it.

## Not fixed

- **Values usvg parses again for every element.** usvg reads an inherited or style-sheet
  value afresh for each element it applies to, which the expansion estimate does not
  count: a `stroke-dasharray` of 20,000 numbers inherited by 20,000 paths (400 KB) took
  8.4 s, the same from a style rule 8.8 s, and a `font-family` list of 10,000 names
  inherited by 10,000 `text` elements (160 KB) 14.5 s. The workers' CPU limits end such a
  decode; bounding it before conversion needs a model of usvg's inherited attributes.
