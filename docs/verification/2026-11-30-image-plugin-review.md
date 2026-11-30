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

## Fixed afterwards: values usvg parses again for every element

usvg reads an inherited value again for each element it applies to (and walks all
ancestors for `font-size` and `text-decoration`), keeps the parsed list for each element
(a `stroke-dasharray`'s numbers, a text run's family names), and copies a style rule's
declarations onto every element the rule matches, also onto definitions that are never
drawn. The expansion estimate counted none of it. It now charges every converted element
the presentation attributes, `style` declarations and matching style-rule declarations of
itself and all its ancestors as data, once per text run of text, with `font-family` and
`font` weighing 8, and counts copied style-rule declarations as data of every element that
gets them (`src/svg/references.rs`). A cap on list lengths alone was not chosen: the
element count, not the list length, makes these documents expensive, so 1,024 dash numbers
inherited by the 230,000 paths that fit in 4 MiB would still keep about 0.9 GiB of lists.

Times and peak resident memory of the whole decode, same machine and profile as above:

| Document | Before | After |
| --- | --- | --- |
| `stroke-dasharray` of 20,000 numbers inherited by 20,000 paths (400 KB) | 8.9 s, 1.5 GiB | refused in 2.3 ms |
| The same from a style rule on their group (400 KB) | 9.3 s, 1.5 GiB | refused in 0.2 s |
| `font-family` of 10,000 names inherited by 10,000 `text` elements (160 KB) | 14.6 s, 5.3 GiB | refused in 1.1 ms |
| 8,000 dash numbers inherited by 8,000 paths, as attribute, `style` or rule (160 KB) | 1.4 to 1.5 s, 259 MiB | refused in 1 to 51 ms |
| 3,000 family names inherited by 3,000 texts, as attribute or `font` rule (48 KB) | 1.4 s, 505 MiB | refused in 0.4 ms |
| A rule copying 8,000 dash numbers onto 8,000 paths (264 KB) | 1.6 s, 382 MiB | refused in 52 ms |
| The same rule onto 8,000 undrawn paths in `defs` (72 KB) | 0.13 s, 131 MiB | refused in 51 ms |

The regression tests `long_values_inherited_by_many_elements_are_refused_before_conversion`
and `style_rule_values_copied_onto_many_elements_count_as_their_data` (`tests/svg_safety.rs`)
failed against the previous pass (each document accepted after 1.4 to 1.6 s) and pass
with the change; `ordinary_inherited_and_style_sheet_values_are_drawn` passed before and
after. The realistic flowchart and map of `large_realistic_documents_stay_far_below_every_bound`
now estimate 2.7 and 4.2 million data bytes (before 0.4 and 2.1 million), 12 and 16 % of
the converted-tree bound.

`bash scripts/validate.sh --offline --only viewer-image,thumbnail-image` passed: 3 steps,
104 tests, none failed. `cargo fmt -- --check` and `cargo clippy --all-targets -- -D
warnings` passed for the decoder workspace.

## Not fixed

- **Many text runs in one `text` element.** usvg's text layout takes time growing with the
  square of the runs of one `text` element, whatever their values: 5,000 runs (40 KB)
  took 3.5 s and 10,000 runs (80 KB) 13.4 s, as runs split by comments or as `tspan`
  children. The workers' CPU limits end such a decode.
