//! Decoder output to oriented sRGB RGBA8 within the output bounds. Each output pixel averages
//! its whole box of source samples (a box filter), so a large frame shrinks without aliasing;
//! the frame is never enlarged. The YCbCr matrix, range and the BT.709-to-sRGB transfer follow
//! the bundled profile, so both decoders show a file alike.
pub(super) use crate::colour::Pixels;
use crate::colour::{IDENTITY, transfer_709};
use crate::media::output_length;
use std::io;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Layout {
    /// 8-bit luma plane, then interleaved 8-bit Cb/Cr at half resolution.
    Nv12,
    /// 16-bit little-endian samples (10 significant high bits), laid out like NV12.
    P010,
    /// 8-bit luma plane, then Cb and Cr planes at half resolution and half stride.
    I420,
    /// Like I420 with the Cr plane first.
    Yv12,
    /// Packed 4:2:2: Y0 Cb Y1 Cr.
    Yuy2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Matrix {
    Bt601,
    Bt709,
}

/// The geometry and color of one decoded frame buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Format {
    pub layout: Layout,
    /// Luma rows and row bytes allocated in the buffer.
    pub rows: u32,
    pub stride: u32,
    /// The visible picture inside the buffer.
    pub left: u32,
    pub top: u32,
    pub width: u32,
    pub height: u32,
    pub matrix: Matrix,
    pub full_range: bool,
    /// Decode BT.709/BT.601 camera transfer to sRGB, as the bundled profile does.
    pub transfer_709: bool,
    /// Clockwise quarter turns that show the picture upright: 0, 90, 180 or 270.
    pub rotation: u32,
}

impl Format {
    /// Bytes the buffer must hold for this layout.
    fn required(&self) -> Option<usize> {
        let stride = self.stride as usize;
        let rows = self.rows as usize;
        let chroma_rows = rows.div_ceil(2);
        let luma = stride.checked_mul(rows)?;
        match self.layout {
            Layout::Nv12 | Layout::P010 => luma.checked_add(stride.checked_mul(chroma_rows)?),
            Layout::I420 | Layout::Yv12 => {
                luma.checked_add((stride / 2).checked_mul(chroma_rows)?.checked_mul(2)?)
            }
            Layout::Yuy2 => Some(luma),
        }
    }

    /// Bytes of a luma row that the picture reads. Every layout shares chroma between a pair
    /// of columns, so an odd last column reads its pair's chroma one column further: the
    /// columns count to the next even one.
    fn row_bytes(&self) -> Option<u32> {
        let columns = self
            .left
            .checked_add(self.width)?
            .checked_next_multiple_of(2)?;
        match self.layout {
            Layout::Nv12 | Layout::I420 | Layout::Yv12 => Some(columns),
            Layout::P010 | Layout::Yuy2 => columns.checked_mul(2),
        }
    }

    /// Reject geometry that does not fit the buffer before any sample is read.
    fn check(&self, length: usize) -> io::Result<()> {
        let fits = self.width > 0
            && self.height > 0
            && u64::from(self.width) * u64::from(self.height) <= 32 * 1024 * 1024
            && matches!(self.rotation, 0 | 90 | 180 | 270)
            && self
                .top
                .checked_add(self.height)
                .is_some_and(|bottom| bottom <= self.rows)
            && self.row_bytes().is_some_and(|row| row <= self.stride)
            && self.required().is_some_and(|required| required <= length);
        if !fits {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Decoded video frame does not match its format",
            ));
        }
        Ok(())
    }
}

/// The output size for a picture of `width`x`height` turned by `rotation`, within `bound`.
pub(super) fn fitted(
    width: u32,
    height: u32,
    rotation: u32,
    bound: (u32, u32),
) -> io::Result<(u32, u32)> {
    output_length(bound.0, bound.1)?;
    let (bound_w, bound_h) = if rotation == 90 || rotation == 270 {
        (bound.1, bound.0)
    } else {
        bound
    };
    let scale = (f64::from(bound_w) / f64::from(width))
        .min(f64::from(bound_h) / f64::from(height))
        .min(1.0);
    let scaled_w = (f64::from(width) * scale).round().max(1.0) as u32;
    let scaled_h = (f64::from(height) * scale).round().max(1.0) as u32;
    Ok((scaled_w, scaled_h))
}

/// Convert, shrink and orient one frame. `buffer` is the locked decoder output.
///
/// Each output row sums its box of source rows into per-column totals (luma, and the chroma
/// covering each luma column), then each output pixel sums its columns and converts the mean
/// in fixed point. The layout is matched once per row, not per sample, and the means use
/// reciprocals instead of divisions, so a 1080p frame converts in a few milliseconds.
pub(super) fn convert(buffer: &[u8], format: &Format, bound: (u32, u32)) -> io::Result<Pixels> {
    format.check(buffer.len())?;
    let (scaled_w, scaled_h) = fitted(format.width, format.height, format.rotation, bound)?;
    let (output_w, output_h) = if format.rotation == 90 || format.rotation == 270 {
        (scaled_h, scaled_w)
    } else {
        (scaled_w, scaled_h)
    };
    let mut rgba = vec![0; output_length(output_w, output_h)?];
    let planes = Planes::new(buffer, format);
    let colour = Fixed::new(format.matrix, format.full_range);
    let single = Single::new(&colour);
    let table = if format.transfer_709 {
        transfer_709()
    } else {
        &IDENTITY
    };
    let (width, height) = (format.width as usize, format.height as usize);
    let (scaled_w, scaled_h) = (scaled_w as usize, scaled_h as usize);
    // The source columns of output column `x`: `columns[x]..columns[x + 1]`, at least one.
    let columns: Vec<(usize, usize)> = (0..scaled_w)
        .map(|x| {
            let x0 = x * width / scaled_w;
            (x0, ((x + 1) * width / scaled_w).max(x0 + 1))
        })
        .collect();
    let widest = columns.iter().map(|(x0, x1)| x1 - x0).max().unwrap_or(1);
    let mut rows = Rows::new(width);
    let mut row = vec![0u8; scaled_w * 4];
    let mut reciprocals = vec![0u64; widest + 1];
    for out_y in 0..scaled_h {
        let y0 = out_y * height / scaled_h;
        let y1 = ((out_y + 1) * height / scaled_h).max(y0 + 1);
        rows.clear();
        for y in y0..y1 {
            rows.add(&planes, format.left as usize, format.top as usize + y);
        }
        let box_rows = (y1 - y0) as u64;
        if box_rows == 1 && scaled_w == width {
            // Shown at its own size: each box is one sample, its total the sample itself.
            let samples = rows.luma.iter().zip(&rows.blue).zip(&rows.red);
            for (pixel, ((&luma, &blue), &red)) in
                row.as_chunks_mut::<4>().0.iter_mut().zip(samples)
            {
                let [r, g, b] = single.rgb(luma, blue, red);
                *pixel = [
                    table[usize::from(r)],
                    table[usize::from(g)],
                    table[usize::from(b)],
                    255,
                ];
            }
            place(&mut rgba, &row, format.rotation, out_y, scaled_w, scaled_h);
            continue;
        }
        for (count, reciprocal) in reciprocals.iter_mut().enumerate().skip(1) {
            *reciprocal = mean_reciprocal(box_rows * count as u64);
        }
        for (pixel, &(x0, x1)) in row.as_chunks_mut::<4>().0.iter_mut().zip(&columns) {
            let (luma, blue, red) = rows.sum(x0, x1);
            let reciprocal = reciprocals[x1 - x0];
            let [r, g, b] = colour.rgb(
                mean(luma, reciprocal),
                mean(blue, reciprocal),
                mean(red, reciprocal),
            );
            *pixel = [
                table[usize::from(r)],
                table[usize::from(g)],
                table[usize::from(b)],
                255,
            ];
        }
        place(&mut rgba, &row, format.rotation, out_y, scaled_w, scaled_h);
    }
    Ok(Pixels {
        width: output_w,
        height: output_h,
        rgba,
    })
}

/// Fixed-point bits of the reciprocal that turns a box's sum into its mean.
const MEAN_BITS: u32 = 24;

/// The multiplier that turns the sum of `count` 8-bit samples into their mean in 1/256 steps.
fn mean_reciprocal(count: u64) -> u64 {
    ((256u64 << MEAN_BITS) + count / 2) / count.max(1)
}

/// The mean of a box in 1/256 of a sample step (0 to 65,280), rounded.
#[inline]
fn mean(sum: u64, reciprocal: u64) -> i32 {
    ((sum * reciprocal + (1 << (MEAN_BITS - 1))) >> MEAN_BITS) as i32
}

/// Write converted output row `out_y` of a `width` x `height` picture into the frame turned
/// clockwise by `rotation`.
fn place(rgba: &mut [u8], row: &[u8], rotation: u32, out_y: usize, width: usize, height: usize) {
    if rotation == 0 {
        rgba[out_y * width * 4..(out_y + 1) * width * 4].copy_from_slice(row);
        return;
    }
    for (out_x, pixel) in row.as_chunks::<4>().0.iter().enumerate() {
        // (column, row, output width) of the turned frame.
        let (target_x, target_y, stride) = match rotation {
            90 => (height - out_y - 1, out_x, height),
            180 => (width - out_x - 1, height - out_y - 1, width),
            _ => (out_y, width - out_x - 1, height),
        };
        let target = (target_y * stride + target_x) * 4;
        rgba[target..target + 4].copy_from_slice(pixel);
    }
}

/// Per-column totals of the source rows in one output row's box: luma, and the Cb and Cr
/// samples that cover each luma column.
struct Rows {
    luma: Vec<u32>,
    blue: Vec<u32>,
    red: Vec<u32>,
}

impl Rows {
    fn new(width: usize) -> Self {
        Self {
            luma: vec![0; width],
            blue: vec![0; width],
            red: vec![0; width],
        }
    }

    fn clear(&mut self) {
        for totals in [&mut self.luma, &mut self.blue, &mut self.red] {
            totals.fill(0);
        }
    }

    /// Add buffer row `y` of the visible columns, which start at buffer column `left`. The
    /// layout is matched once per row; `Format::check` has proved every index in bounds.
    fn add(&mut self, planes: &Planes, left: usize, y: usize) {
        let (b, stride) = (planes.buffer, planes.stride);
        let totals = self
            .luma
            .iter_mut()
            .zip(self.blue.iter_mut())
            .zip(self.red.iter_mut());
        match planes.layout {
            Layout::Nv12 => {
                let luma = &b[y * stride..];
                let chroma = &b[planes.chroma + (y / 2) * stride..];
                for (column, ((l, cb), cr)) in totals.enumerate() {
                    let x = left + column;
                    let pair = (x / 2) * 2;
                    *l += u32::from(luma[x]);
                    *cb += u32::from(chroma[pair]);
                    *cr += u32::from(chroma[pair + 1]);
                }
            }
            Layout::P010 => {
                // The high byte of each little-endian 16-bit sample keeps its top eight bits.
                let luma = &b[y * stride..];
                let chroma = &b[planes.chroma + (y / 2) * stride..];
                for (column, ((l, cb), cr)) in totals.enumerate() {
                    let x = left + column;
                    let pair = (x / 2) * 4;
                    *l += u32::from(luma[x * 2 + 1]);
                    *cb += u32::from(chroma[pair + 1]);
                    *cr += u32::from(chroma[pair + 3]);
                }
            }
            Layout::I420 | Layout::Yv12 => {
                let luma = &b[y * stride..];
                let offset = (y / 2) * (stride / 2);
                let first = &b[planes.chroma + offset..];
                let second = &b[planes.second + offset..];
                let (blue, red) = if planes.layout == Layout::I420 {
                    (first, second)
                } else {
                    (second, first)
                };
                for (column, ((l, cb), cr)) in totals.enumerate() {
                    let x = left + column;
                    *l += u32::from(luma[x]);
                    *cb += u32::from(blue[x / 2]);
                    *cr += u32::from(red[x / 2]);
                }
            }
            Layout::Yuy2 => {
                let packed = &b[y * stride..];
                for (column, ((l, cb), cr)) in totals.enumerate() {
                    let x = left + column;
                    let pair = (x / 2) * 4;
                    *l += u32::from(packed[pair + (x % 2) * 2]);
                    *cb += u32::from(packed[pair + 1]);
                    *cr += u32::from(packed[pair + 3]);
                }
            }
        }
    }

    /// The totals of visible columns `x0..x1`.
    #[inline]
    fn sum(&self, x0: usize, x1: usize) -> (u64, u64, u64) {
        let total = |values: &[u32]| values[x0..x1].iter().map(|&value| u64::from(value)).sum();
        (total(&self.luma), total(&self.blue), total(&self.red))
    }
}

/// The planes of a checked buffer.
struct Planes<'a> {
    buffer: &'a [u8],
    layout: Layout,
    stride: usize,
    chroma: usize,
    second: usize,
}

impl<'a> Planes<'a> {
    fn new(buffer: &'a [u8], format: &Format) -> Self {
        let stride = format.stride as usize;
        let luma = stride * format.rows as usize;
        let quarter = (stride / 2) * (format.rows as usize).div_ceil(2);
        Self {
            buffer,
            layout: format.layout,
            stride,
            chroma: luma,
            second: luma + quarter,
        }
    }
}

/// Fixed-point bits of the colour coefficients.
const COEFFICIENT_BITS: u32 = 12;
/// The shift from a coefficient times a mean in 1/256 steps to an 8-bit component.
const FIXED_SHIFT: u32 = COEFFICIENT_BITS + 8;

/// The YCbCr-to-RGB conversion in fixed point: coefficients scaled by 2^12, applied to means
/// in 1/256 of a sample step.
struct Fixed {
    luma_offset: i32,
    luma_scale: i32,
    red_cr: i32,
    green_cb: i32,
    green_cr: i32,
    blue_cb: i32,
}

impl Fixed {
    fn new(matrix: Matrix, full_range: bool) -> Self {
        let (kr, kb) = match matrix {
            Matrix::Bt601 => (0.299, 0.114),
            Matrix::Bt709 => (0.2126, 0.0722),
        };
        let kg = 1.0 - kr - kb;
        let (luma_offset, luma_scale, chroma_scale) = if full_range {
            (0, 1.0, 1.0)
        } else {
            (16, 255.0 / 219.0, 255.0 / 224.0)
        };
        let fixed = |value: f64| (value * f64::from(1 << COEFFICIENT_BITS)).round() as i32;
        Self {
            luma_offset: luma_offset << 8,
            luma_scale: fixed(luma_scale),
            red_cr: fixed(2.0 * (1.0 - kr) * chroma_scale),
            green_cb: fixed(2.0 * (1.0 - kb) * kb / kg * chroma_scale),
            green_cr: fixed(2.0 * (1.0 - kr) * kr / kg * chroma_scale),
            blue_cb: fixed(2.0 * (1.0 - kb) * chroma_scale),
        }
    }

    /// RGB of means in 1/256 steps. The largest sum of terms, about 65,280 x 1.16 + 32,768 x
    /// 2.12 times 2^12, stays below 2^31.
    #[inline]
    fn rgb(&self, luma: i32, cb: i32, cr: i32) -> [u8; 3] {
        let y = (luma - self.luma_offset) * self.luma_scale + (1 << (FIXED_SHIFT - 1));
        let (cb, cr) = (cb - (128 << 8), cr - (128 << 8));
        let clamp = |value: i32| (value >> FIXED_SHIFT).clamp(0, 255) as u8;
        [
            clamp(y + self.red_cr * cr),
            clamp(y - self.green_cb * cb - self.green_cr * cr),
            clamp(y + self.blue_cb * cb),
        ]
    }
}

/// `Fixed::rgb` of single samples as table lookups: each term for each 8-bit value. A sample
/// is its own mean (`value << 8`), so both give the same pixel.
struct Single {
    luma: [i32; 256],
    red_cr: [i32; 256],
    green_cb: [i32; 256],
    green_cr: [i32; 256],
    blue_cb: [i32; 256],
}

impl Single {
    fn new(colour: &Fixed) -> Self {
        let term = |coefficient: i32| -> [i32; 256] {
            std::array::from_fn(|value| coefficient * (((value as i32) << 8) - (128 << 8)))
        };
        Self {
            luma: std::array::from_fn(|value| {
                (((value as i32) << 8) - colour.luma_offset) * colour.luma_scale
                    + (1 << (FIXED_SHIFT - 1))
            }),
            red_cr: term(colour.red_cr),
            green_cb: term(colour.green_cb),
            green_cr: term(colour.green_cr),
            blue_cb: term(colour.blue_cb),
        }
    }

    /// RGB of one sample of each plane; the totals of a one-sample box are below 256.
    #[inline]
    fn rgb(&self, luma: u32, cb: u32, cr: u32) -> [u8; 3] {
        let (luma, cb, cr) = (
            (luma & 0xff) as usize,
            (cb & 0xff) as usize,
            (cr & 0xff) as usize,
        );
        let y = self.luma[luma];
        let clamp = |value: i32| (value >> FIXED_SHIFT).clamp(0, 255) as u8;
        [
            clamp(y + self.red_cr[cr]),
            clamp(y - self.green_cb[cb] - self.green_cr[cr]),
            clamp(y + self.blue_cb[cb]),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn format(layout: Layout, width: u32, height: u32, stride: u32) -> Format {
        Format {
            layout,
            rows: height,
            stride,
            left: 0,
            top: 0,
            width,
            height,
            matrix: Matrix::Bt601,
            full_range: true,
            transfer_709: false,
            rotation: 0,
        }
    }

    /// A full-range BT.601 NV12 frame whose left half is pure red and right half pure blue.
    fn halves(width: u32, height: u32) -> Vec<u8> {
        let (w, h) = (width as usize, height as usize);
        // Full-range BT.601: red is (76, 85, 255), blue is (29, 255, 107).
        let mut bytes = vec![0; w * h + w * h.div_ceil(2)];
        for y in 0..h {
            for x in 0..w {
                bytes[y * w + x] = if x < w / 2 { 76 } else { 29 };
            }
        }
        for y in 0..h.div_ceil(2) {
            for x in 0..w / 2 {
                let (cb, cr) = if x * 2 < w / 2 { (85, 255) } else { (255, 107) };
                bytes[w * h + y * w + x * 2] = cb;
                bytes[w * h + y * w + x * 2 + 1] = cr;
            }
        }
        bytes
    }

    fn near(pixel: &[u8], expected: [u8; 3]) -> bool {
        pixel[..3]
            .iter()
            .zip(expected)
            .all(|(actual, expected)| actual.abs_diff(expected) <= 3)
            && pixel[3] == 255
    }

    #[test]
    fn nv12_converts_with_its_matrix_and_shrinks_by_whole_boxes() {
        let bytes = halves(8, 4);
        let pixels = convert(&bytes, &format(Layout::Nv12, 8, 4, 8), (4, 4)).unwrap();
        assert_eq!((pixels.width, pixels.height), (4, 2));
        let rows: Vec<&[u8]> = pixels.rgba.chunks(4).collect();
        assert!(near(rows[0], [255, 0, 0]), "{:?}", rows[0]);
        assert!(near(rows[1], [255, 0, 0]), "{:?}", rows[1]);
        assert!(near(rows[2], [0, 0, 255]), "{:?}", rows[2]);
        assert!(near(rows[3], [0, 0, 255]), "{:?}", rows[3]);
    }

    #[test]
    fn quarter_turns_put_the_left_half_where_it_belongs_upright() {
        let bytes = halves(8, 4);
        for (rotation, size, red_first) in [
            (90, (4, 8), true),
            (180, (8, 4), false),
            (270, (4, 8), false),
        ] {
            let mut format = format(Layout::Nv12, 8, 4, 8);
            format.rotation = rotation;
            let pixels = convert(&bytes, &format, (8, 8)).unwrap();
            assert_eq!((pixels.width, pixels.height), size, "{rotation}");
            let first = &pixels.rgba[..4];
            let expected = if red_first { [255, 0, 0] } else { [0, 0, 255] };
            assert!(near(first, expected), "{rotation}: {first:?}");
        }
    }

    #[test]
    fn limited_range_bt709_white_and_black_are_full_scale() {
        // Limited range: Y 16..235, chroma 128 is neutral.
        let mut bytes = vec![235, 235, 16, 16];
        bytes.extend_from_slice(&[128, 128]);
        let mut format = format(Layout::Nv12, 2, 2, 2);
        format.matrix = Matrix::Bt709;
        format.full_range = false;
        let pixels = convert(&bytes, &format, (2, 2)).unwrap();
        assert!(near(&pixels.rgba[..4], [255, 255, 255]));
        assert!(near(&pixels.rgba[8..12], [0, 0, 0]));
    }

    #[test]
    fn every_layout_reads_its_own_chroma_position() {
        // A 2x2 neutral-gray frame in each layout: every output pixel is the same gray.
        let gray = |pixels: &Pixels| {
            pixels
                .rgba
                .chunks(4)
                .all(|pixel| near(pixel, [128, 128, 128]))
        };
        let cases: [(Layout, Vec<u8>, u32); 5] = [
            (Layout::Nv12, vec![128, 128, 128, 128, 128, 128], 2),
            (Layout::I420, vec![128, 128, 128, 128, 128, 128], 2),
            (Layout::Yv12, vec![128, 128, 128, 128, 128, 128], 2),
            (Layout::Yuy2, vec![128; 8], 4),
            (Layout::P010, [0u8, 128].repeat(6), 4),
        ];
        for (layout, bytes, stride) in cases {
            let pixels = convert(&bytes, &format(layout, 2, 2, stride), (2, 2)).unwrap();
            assert!(gray(&pixels), "{layout:?}: {:?}", pixels.rgba);
        }
    }

    #[test]
    fn geometry_outside_the_buffer_is_rejected_before_reading() {
        let bytes = halves(8, 4);
        let mut cropped = format(Layout::Nv12, 8, 4, 8);
        cropped.top = 1;
        assert!(convert(&bytes, &cropped, (8, 8)).is_err());
        let mut wide = format(Layout::Nv12, 8, 4, 8);
        wide.left = 2;
        assert!(convert(&bytes, &wide, (8, 8)).is_err());
        assert!(convert(&bytes[..40], &format(Layout::Nv12, 8, 4, 8), (8, 8)).is_err());
        let mut turned = format(Layout::Nv12, 8, 4, 8);
        turned.rotation = 45;
        assert!(convert(&bytes, &turned, (8, 8)).is_err());
        assert!(convert(&bytes, &format(Layout::Nv12, 8, 4, 8), (0, 8)).is_err());
    }

    /// Chroma is shared by a pair of columns, so a picture whose last column is odd reads the
    /// pair's chroma one column (one sample pair) beyond it. A decoder type whose stride ends
    /// exactly at that odd column used to read past the buffer and panic in the helper; it is
    /// refused as a mismatched format instead, while the same picture in an even stride
    /// converts.
    #[test]
    fn an_odd_last_column_needs_its_chroma_pair_inside_the_stride() {
        // Two rows of a 3-pixel picture: the stride that ends at its odd last column, the one
        // padded to the next even column, and the bytes either needs (`Format::required`).
        let length = |layout, stride: u32| {
            let stride = stride as usize;
            match layout {
                Layout::Nv12 | Layout::P010 => stride * 3,
                Layout::I420 | Layout::Yv12 => stride * 2 + (stride / 2) * 2,
                Layout::Yuy2 => stride * 2,
            }
        };
        for (layout, odd, even) in [
            (Layout::Nv12, 3, 4),
            (Layout::I420, 3, 4),
            (Layout::Yv12, 3, 4),
            (Layout::P010, 6, 8),
            (Layout::Yuy2, 6, 8),
        ] {
            let tight = vec![128; length(layout, odd)];
            let result = std::panic::catch_unwind(|| {
                convert(&tight, &format(layout, 3, 2, odd), (3, 2)).map(|pixels| pixels.width)
            });
            assert!(
                matches!(result, Ok(Err(ref error)) if error.kind() == io::ErrorKind::InvalidData),
                "{layout:?}: {result:?}"
            );
            let padded = vec![128; length(layout, even)];
            let pixels = convert(&padded, &format(layout, 3, 2, even), (3, 2)).unwrap();
            assert_eq!((pixels.width, pixels.height), (3, 2), "{layout:?}");
        }
    }

    /// The converter before the row-wise fixed-point one: a float mean of each box, sample by
    /// sample. The fast converter must match it within one step.
    fn reference(buffer: &[u8], format: &Format, bound: (u32, u32)) -> Pixels {
        let (scaled_w, scaled_h) =
            fitted(format.width, format.height, format.rotation, bound).unwrap();
        let (output_w, output_h) = if format.rotation == 90 || format.rotation == 270 {
            (scaled_h, scaled_w)
        } else {
            (scaled_w, scaled_h)
        };
        let mut rgba = vec![0; output_length(output_w, output_h).unwrap()];
        let planes = ReferencePlanes::new(buffer, format);
        let coefficients = Coefficients::new(format.matrix, format.full_range);
        let table = format.transfer_709.then(transfer_709);
        let (width, height) = (format.width as usize, format.height as usize);
        let (scaled_w, scaled_h) = (scaled_w as usize, scaled_h as usize);
        for out_y in 0..scaled_h {
            let y0 = out_y * height / scaled_h;
            let y1 = ((out_y + 1) * height / scaled_h).max(y0 + 1);
            for out_x in 0..scaled_w {
                let x0 = out_x * width / scaled_w;
                let x1 = ((out_x + 1) * width / scaled_w).max(x0 + 1);
                let (mut luma, mut blue, mut red) = (0u64, 0u64, 0u64);
                for y in y0..y1 {
                    for x in x0..x1 {
                        let (sample_y, sample_cb, sample_cr) =
                            planes.sample(format.left as usize + x, format.top as usize + y);
                        luma += u64::from(sample_y);
                        blue += u64::from(sample_cb);
                        red += u64::from(sample_cr);
                    }
                }
                let count = ((y1 - y0) * (x1 - x0)) as f64;
                let mut pixel =
                    coefficients.rgb(luma as f64 / count, blue as f64 / count, red as f64 / count);
                if let Some(table) = &table {
                    for component in &mut pixel {
                        *component = table[usize::from(*component)];
                    }
                }
                let (target_x, target_y) = match format.rotation {
                    90 => (scaled_h - out_y - 1, out_x),
                    180 => (scaled_w - out_x - 1, scaled_h - out_y - 1),
                    270 => (out_y, scaled_w - out_x - 1),
                    _ => (out_x, out_y),
                };
                let target = (target_y * output_w as usize + target_x) * 4;
                rgba[target..target + 4].copy_from_slice(&[pixel[0], pixel[1], pixel[2], 255]);
            }
        }
        Pixels {
            width: output_w,
            height: output_h,
            rgba,
        }
    }

    /// 8-bit samples of a checked buffer.
    struct ReferencePlanes<'a> {
        buffer: &'a [u8],
        layout: Layout,
        stride: usize,
        chroma: usize,
        second: usize,
    }

    impl<'a> ReferencePlanes<'a> {
        fn new(buffer: &'a [u8], format: &Format) -> Self {
            let stride = format.stride as usize;
            let luma = stride * format.rows as usize;
            let quarter = (stride / 2) * (format.rows as usize).div_ceil(2);
            Self {
                buffer,
                layout: format.layout,
                stride,
                chroma: luma,
                second: luma + quarter,
            }
        }

        /// (Y, Cb, Cr) at a luma position; chroma is the sample covering it.
        #[inline]
        fn sample(&self, x: usize, y: usize) -> (u8, u8, u8) {
            let b = self.buffer;
            match self.layout {
                Layout::Nv12 => {
                    let chroma = self.chroma + (y / 2) * self.stride + (x / 2) * 2;
                    (b[y * self.stride + x], b[chroma], b[chroma + 1])
                }
                Layout::P010 => {
                    // The high byte of each little-endian 16-bit sample keeps its top eight bits.
                    let chroma = self.chroma + (y / 2) * self.stride + (x / 2) * 4;
                    (b[y * self.stride + x * 2 + 1], b[chroma + 1], b[chroma + 3])
                }
                Layout::I420 | Layout::Yv12 => {
                    let offset = (y / 2) * (self.stride / 2) + x / 2;
                    let (cb, cr) = if self.layout == Layout::I420 {
                        (self.chroma + offset, self.second + offset)
                    } else {
                        (self.second + offset, self.chroma + offset)
                    };
                    (b[y * self.stride + x], b[cb], b[cr])
                }
                Layout::Yuy2 => {
                    let pair = y * self.stride + (x / 2) * 4;
                    (b[pair + (x % 2) * 2], b[pair + 1], b[pair + 3])
                }
            }
        }
    }

    struct Coefficients {
        luma_offset: f64,
        luma_scale: f64,
        chroma_scale: f64,
        red_cr: f64,
        green_cb: f64,
        green_cr: f64,
        blue_cb: f64,
    }

    impl Coefficients {
        fn new(matrix: Matrix, full_range: bool) -> Self {
            let (kr, kb) = match matrix {
                Matrix::Bt601 => (0.299, 0.114),
                Matrix::Bt709 => (0.2126, 0.0722),
            };
            let kg = 1.0 - kr - kb;
            let (luma_offset, luma_scale, chroma_scale) = if full_range {
                (0.0, 1.0, 1.0)
            } else {
                (16.0, 255.0 / 219.0, 255.0 / 224.0)
            };
            Self {
                luma_offset,
                luma_scale,
                chroma_scale,
                red_cr: 2.0 * (1.0 - kr),
                green_cb: 2.0 * (1.0 - kb) * kb / kg,
                green_cr: 2.0 * (1.0 - kr) * kr / kg,
                blue_cb: 2.0 * (1.0 - kb),
            }
        }

        fn rgb(&self, luma: f64, cb: f64, cr: f64) -> [u8; 3] {
            let y = (luma - self.luma_offset) * self.luma_scale;
            let cb = (cb - 128.0) * self.chroma_scale;
            let cr = (cr - 128.0) * self.chroma_scale;
            let clamp = |value: f64| value.round().clamp(0.0, 255.0) as u8;
            [
                clamp(y + self.red_cr * cr),
                clamp(y - self.green_cb * cb - self.green_cr * cr),
                clamp(y + self.blue_cb * cb),
            ]
        }
    }

    /// A frame of `layout` whose samples vary in every row and column, so boxes, chroma pairs
    /// and crops all show.
    fn patterned(layout: Layout, rows: u32, stride: u32) -> Vec<u8> {
        let format = Format {
            layout,
            rows,
            stride,
            ..format(layout, 1, 1, stride)
        };
        let length = format.required().unwrap();
        (0..length)
            .map(|index| ((index * 37 + (index / stride as usize) * 11) % 256) as u8)
            .collect()
    }

    #[test]
    fn the_fast_converter_matches_the_sample_by_sample_reference() {
        let cases = [
            (Layout::Nv12, 1),
            (Layout::I420, 1),
            (Layout::Yv12, 1),
            (Layout::P010, 2),
            (Layout::Yuy2, 2),
        ];
        let mut compared = 0;
        for (layout, bytes_per_column) in cases {
            for (width, height, left, top, bound) in [
                (16, 8, 0, 0, (16, 8)),
                (17, 9, 1, 1, (40, 40)),
                (17, 9, 1, 1, (5, 7)),
                (30, 20, 2, 0, (13, 6)),
                (24, 12, 0, 2, (7, 3)),
                (9, 30, 0, 0, (1, 1)),
            ] {
                let stride = (left + width + 3) / 2 * 2 * bytes_per_column;
                let rows = top + height + 1;
                let bytes = patterned(layout, rows, stride);
                for rotation in [0, 90, 180, 270] {
                    for (matrix, full_range, transfer_709) in [
                        (Matrix::Bt601, true, false),
                        (Matrix::Bt709, false, true),
                        (Matrix::Bt709, true, false),
                        (Matrix::Bt601, false, true),
                    ] {
                        let format = Format {
                            layout,
                            rows,
                            stride,
                            left,
                            top,
                            width,
                            height,
                            matrix,
                            full_range,
                            transfer_709,
                            rotation,
                        };
                        let fast = convert(&bytes, &format, bound).unwrap();
                        let slow = reference(&bytes, &format, bound);
                        assert_eq!((fast.width, fast.height), (slow.width, slow.height));
                        let worst = fast
                            .rgba
                            .iter()
                            .zip(&slow.rgba)
                            .map(|(fast, slow)| fast.abs_diff(*slow))
                            .max()
                            .unwrap();
                        // One step before the transfer curve, which is steepest near black
                        // (a step of 1 there becomes up to 4 in sRGB).
                        let allowed = if transfer_709 { 4 } else { 1 };
                        assert!(
                            worst <= allowed,
                            "{format:?} within {bound:?}: off by {worst}"
                        );
                        compared += 1;
                    }
                }
            }
        }
        assert_eq!(compared, 5 * 6 * 4 * 4);
    }
}
