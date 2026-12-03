# Shared restricted image decoding

This independent library is shared by the image viewer and image thumbnail
executables. It depends on no private application crate or host API. Both callers
enter their existing Windows AppContainer/Linux worker restrictions before
parsing. Only opaque seek/read source bytes enter this library.

PNG, JPEG, GIF, WebP, BMP, ICO and TIFF use image-rs 0.25.10 and moxcms 0.8.1.
Orientation, embedded RGB ICC profiles and gray ICC profiles of gray images are
honored; output is straight-alpha sRGB RGBA8. A full decode (not a thumbnail) also
returns the raw EXIF block that image-rs extracts from a JPEG, PNG or WebP
(`Decoded::exif`), at most 1 MiB (`MAX_EXIF_BYTES`), for the caller to parse. image-rs converts CMYK samples to RGB
without a profile, so an embedded CMYK profile is not applied, exactly as for CMYK
files without one. An image whose embedded profile has another color model, or a
gray profile on a color image, fails to decode with an `Unsupported` error rather
than being claimed sRGB. CICP-only color signalling (AVIF nclx, PNG cICP) is not
converted: those pixels are used as sRGB. The first still frame is used. Original
dimensions are limited to 32768 pixels per edge and 256 MiB of RGBA storage
(`MAX_DECODED_BYTES` of image viewer API 0.5.0; the decoder's own allocation has the
same budget), or 128 MiB for the original of a thumbnail, whose workers have 512 MiB.
A full decode and a thumbnail refuse a JPEG file over 96 MiB ("This JPEG file is larger
than 96 MiB, the limit for JPEG images."): image-rs holds the whole file while a
progressive CMYK JPEG of 256 MiB of RGBA also keeps about 512 MiB of coefficients, and
the bound keeps that case at a measured 835 MiB of the image viewer's 1 GiB. A
thumbnail buffers the whole file too, whatever its dimensions; with the bound its
128 MiB buffer and 128 MiB decoder budget fit the thumbnail worker's 512 MiB. The size
comes from seeking to the end of the brokered source, which both SDKs answer from the
captured length without reading. Embedded color profiles
are limited to 4 MiB. Thumbnails reduce the frame first, averaging colors with alpha
weights so pixels next to transparency are not darkened or tinted, and orient the
small result afterwards. A frame that already fits the requested bound is not
resampled.

Source reads go through a seek-preserving window of at most 256 KiB: it batches
small codec reads into brokered reads and keeps fetched bytes across codec seeks,
so TIFF strips and tiles are not refetched once per strip.

## SVG

Plain UTF-8 SVG uses resvg/usvg 0.48.1 with the `text` and `raster-images` features.
Thumbnails rasterize directly to the requested aspect-preserving size without
upscaling. Viewers rasterize at original dimensions and retain those pixels, so later
zoom uses the existing image sampler rather than rerendering vector detail.

Everything resvg draws is drawn: paths and shapes, text, gradients, patterns, markers
(including `orient="auto-start-reverse"`), clip paths, masks, filters, local `use`,
`switch`, style sheets and raster images embedded as `data:` URIs. Embedded PNG, JPEG,
GIF and WebP go through this library's raster path with every raster limit (32768
pixels per edge, ICC to sRGB, orientation, but 128 MiB per image), then reach resvg as a
PNG that this library encoded, so resvg's own decoders never see document bytes.
Identical data is decoded once; all distinct embedded images share 128 MiB of pixels.
Each image is decoded within what that budget has left, so one that cannot fit is
left out by its declared size before its pixels are decoded, and none is decoded once
the budget is spent.

Content that is not drawn is skipped, never refused, and named in the note that
`decode_with_note` returns ("Not shown: linked images, scripts."):

- `script` elements and event attributes (`on…`): never run.
- `foreignObject` (HTML): skipped; inside a `switch`, its SVG fallback is drawn.
- Links to files or URLs: `image`/`feImage` and `use` hrefs and `url(...)` paint, clip,
  mask, filter and marker references that are not `#local`. Neither image resolver
  opens anything: no resource directory, filesystem or network access.
- Embedded images that are not PNG, JPEG, GIF or WebP (BMP, nested SVG, …), are
  damaged, or exceed a raster limit or the shared budget.

The note is computed and tested, but image viewer API 0.5.0 cannot carry it to the
status line yet (VIEW-06 in the [backlog](../../docs/implementation-backlog.md)).

A document that is malformed or over a bound is refused with the exact reason and
bound. Damage is a fragment that continues the host's "This image is damaged or
incomplete:" ("The SVG is not well-formed XML: the document ends too early (line 1,
column 75)", "The SVG text is not valid UTF-8 (line 2)"). A limit or unsupported
construct is a complete sentence starting with "This ", which the host shows alone.
The bounds are protection against hostile input, generous for real files:

| Bound | Value | Where |
| --- | --- | --- |
| Source size | 4 MiB | before parsing |
| XML nodes (elements, text runs, comments) | 262,144 | parser |
| Nesting of elements and references | 64 levels | before conversion |
| Converted tree after expanding references, estimated as 1 KiB per element plus 4 bytes per byte of attributes, text, references looked up or inherited for it, and presentation values of it and its ancestors (so at most 262,144 elements or 64 MiB of data), including every copy that a `use` inside never-drawn definitions builds | 256 MiB | before conversion |
| Style-rule checks (rules × elements) | 2^27 | before conversion, and while matching |
| Style parsing (declarations × bytes of their style sheet or `style` attribute), since usvg's CSS parser counts each declaration's position from the start of its text | 2^32 | before parsing styles |
| Text layout: for every line of every drawn `text` element (each `use` again), text runs × bytes plus bytes² / 512 (/ 128 for a line of two runs or more), about 140 ns a unit | 2^24 (about 2 s) | before conversion |
| `tref` lookups: every time usvg builds a `tref` (each `use` of it or an ancestor again, also in definitions never drawn) × the document's XML nodes, 0.7 to 2.3 ns a step | 2^28 (under 0.6 s) | before conversion |
| Original size | 32768 px per edge, 256 MiB | after conversion |
| Memory while drawing (tree, embedded images, canvas, buffers) | 448 MiB | before rendering |
| Weighted pixel operations at the drawing size | 2^33 | before rendering |

Expansion counts what usvg instantiates: each `use` target again, marker content once
per vertex (bounded by the shape's numbers), and pattern, clip-path, mask, filter and
`feImage` content once per referring element, with references from presentation
attributes, `style` attributes, inherited `fill`/`stroke`/`marker-*`, `context-fill`
and style sheets matched with usvg's own selector library. usvg also builds every `use`
where it stands, inside definitions that are never drawn too; the content of those
definitions and every copy such a `use` makes, nested `use` elements multiplying them,
count as elements with their attributes, text and style-rule declarations, so `use`
elements doubling a `text` of 4,000 letters at 17 levels of an unused `defs` (5 KB) are
refused instead of taking 560 MiB. The href usvg follows wins:
an unprefixed `href` before `xlink:href`, in any attribute order. Reference cycles are
refused ("This SVG is invalid: the reference on line N leads back to itself."), also
between `use` elements in unused definitions, except a marker within its own content,
which usvg skips. A repeated ID and a reference to a
missing element do not refuse the document: usvg ignores what it cannot resolve. Each
reference counts as its `url(#id)` text for every element it is looked up or inherited
for, and for every element that has its ID, so thousands of equal IDs referred to
thousands of times, or a list of thousands of references inherited by thousands of
shapes, are refused by the converted-tree bound instead of taking minutes.
usvg also parses inherited values again for every element, and keeps the parsed list
(dash numbers, font names) for each: every converted element is charged the presentation
attributes, `style` declarations and matching style-rule declarations of itself and all
its ancestors as its data, once per text run of text, where `font-family` and `font` weigh
8 (measured 57 bytes and 75 ns per one-letter font name, 4 bytes and 11 ns per dash
number). Style-rule declarations also count as data of every element they are copied onto,
including definitions that are never drawn. So a `stroke-dasharray` of 20,000 numbers
inherited by 20,000 paths, or a `font-family` of 10,000 names inherited by 10,000 texts,
is refused instead of taking 9 or 15 seconds and 1.5 or 5.3 GiB.
usvg lays text out one line (chunk) at a time, a line starting at a character with an
absolute `x` or `y`: every text run of the line (the character data between two tags or
comments) shapes the whole line again, the glyphs of later runs are found by a linear
search, and each glyph cluster counts the characters before it. The text layout bound
charges that per line, splitting lines only at a `tspan` with a plain number in `x` or
`y` whose own text starts the line and that nothing can hide or size to zero (no
`display`, `transform`, conditional attribute, zero or relative font size, or style rule
that may set one), so hidden line starts do not hide work. Multi-line labels and
exported paragraphs, one positioned `tspan` per line, cost about their bytes; 6,000
one-letter runs in one line, or 100,000 letters in one line, are refused instead of
taking 5 or 2.2 seconds (13.4 s for 10,000 runs, 32 s for a letter and a `tspan` of
200,000 letters).
usvg finds the target of a `tref` by searching the whole document for its ID, every time
it builds the `tref`: where it stands, and again for each `use` that copies it or an
ancestor, also inside definitions that are never drawn. The `tref` bound counts those
builds over every `use`, as many times as nested `use` elements multiply them (a `use`
cycle is refused), and charges each build the document's
nodes, whatever text it copies. A few `tref` elements cost nothing noticeable; 50,000 that
copy an empty element at the end of an 850 KB document are refused instead of taking 5.8
seconds.
The drawing bound follows resvg's recursion: layers for opacity, clip paths, masks,
filters and blend modes (clamped by resvg to five times the canvas per side), their
mask buffers, every filter primitive's result over the filter region, pattern tiles at
device scale, images decoded at each draw, and the dashes of dashed strokes (tiny-skia
allows a million per path drawn). The weights come from micro-benchmarks of resvg 0.48.1
(one unit is about 3 ns of release work here, so 2^33 units is roughly half a minute):
a box blur weighs 56 per region pixel at any radius (running sums), the recursive blur
used below 2 device pixels 110, a turbulence octave 36, a convolution kernel element 3,
a morphology kernel element 1, a pattern-filled pixel 3 and a dash 100. The memory
bound adds the reference pass's tree estimate (measured 0.6 to 0.9 KiB per converted
element and 3.5 bytes per byte of path data) to the buffers, leaving 64 MiB of the
workers' 512 MiB for code, fonts and allocator slack.

A DOCTYPE without an internal subset (`<!DOCTYPE svg PUBLIC …>`) is
blanked before parsing, keeping line numbers; an internal subset, where entities are
declared, is refused, so entities are never expanded. SVGZ is not supported. The SVG
root must use its standard namespace. The worker's memory/CPU limits and host
cancellation/deadlines remain the last bound; these synchronous stages are not
independently interruptible inside the worker.

Unchanged OFL-1.1 Noto Sans font bytes are embedded in the executable, with Latin,
Greek/Cyrillic, Arabic and Hebrew fallback. A font-family list without one of these
falls back to its generic family or to Noto Sans, so text never disappears. The fonts
are registered by reference (no copy) and only for documents with text. Exact
system-font appearance and full Unicode coverage are not claimed. See
[font provenance and hashes](fonts/README.md) and [OFL](fonts/OFL.txt). Missing
glyphs outside this bundled coverage may use the font's missing-glyph box. System
fonts are deliberately not passed in from the host: that needs a host API, exposes
the installed font set to document content and makes rendering differ by machine.

AVIF uses image-rs's native decoder with dav1d 0.11.0 bindings and statically
linked dav1d 1.5.4. The narrowly patched image-rs constructor receives the same
settings before decoding either color or alpha: one thread, frame delay one,
strict AV1 compliance, one selected layer and at most 16,777,216 pixels per frame.
That pixel cap accounts for 16-bit 4:4:4 color plus 16-bit alpha storage; it is
separate from the existing 32768-edge and 256 MiB decoded-output limits, and stays
at 16 Mi pixels when that limit rose from 128 MiB, keeping room for dav1d's frames,
image-rs's copy and an orientation. Native
references, stride padding, conversion scratch and parser metadata are additionally
contained by the worker process budget; files near a limit can still be refused.
The patch also ends construction with an error when the color or alpha item yields
no displayable frame (for example only a sequence header), instead of waiting for
one forever.

Only AVIF stages its encoded container before parsing, capped at 32 MiB with an
explicit excess-input error. This prevents the upstream tolerant parser from
hiding a read-limit error in a trailing box. Existing PNG/JPEG/etc source reads
remain streamed and acquire no new encoded-source ceiling. The upstream AVIF
container parser retains its own bounded-input copies. The first primary still
image is used; animation, derived grids, HDR tone mapping and complete AVIF
metadata fidelity are not claimed. ICC conversion uses the common policy;
otherwise image-rs's native color conversion supplies the pixels.

See [native build instructions](native/README.md) and the recorded
[image-rs patch](../../vendor/image/MIDNIGHT_PATCH.md). The MIT bindings,
BSD-2-Clause native decoder and MPL-2.0 parser notices are distributed with both
workers; the exact unmodified mp4parse source archive accompanies its license.
HEIC/HEIF is not supported: no royalty-free HEVC decoder is packaged.

Native packages are built for Windows x64 and Linux x86-64; ARM64 is not supported.
