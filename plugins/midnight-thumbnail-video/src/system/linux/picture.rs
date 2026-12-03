//! Decoder output to oriented sRGB RGBA within the output bounds, with the bundled profile's
//! rules: never enlarged, quarter-turn orientation, BT.709/BT.601/SD gamuts shown without
//! gamut mapping, the BT.709 camera transfer decoded to sRGB, wide gamut and HDR refused.
pub(super) use crate::colour::Pixels;
use crate::media::{OutputBounds, output_length};
use crate::orient::{Alpha, orient};
use std::io;

/// A frame's colour description in FFmpeg's (ISO/IEC 23091-2) code points.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Colour {
    pub(super) primaries: i32,
    pub(super) transfer: i32,
    pub(super) matrix: i32,
    pub(super) full_range: bool,
}

/// How a frame converts: the YCbCr matrix (601 or 709), its range, and whether the BT.709
/// camera transfer is decoded to sRGB afterwards.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Conversion {
    pub(super) matrix: i32,
    pub(super) full_range: bool,
    pub(super) transfer_709: bool,
}

/// Primaries shown without gamut mapping: BT.709 (1), unspecified (2) and the SD gamuts
/// BT.470BG (5) and SMPTE 170M (6). Transfers: BT.709/unspecified/BT.601 and sRGB, plus the
/// BT.470M/BG tags (4, 5) that SD streams carry for the BT.601 camera curve.
pub(super) fn displayable(primaries: i32, transfer: i32) -> bool {
    matches!(primaries, 1 | 2 | 5 | 6) && matches!(transfer, 1 | 2 | 4 | 5 | 6 | 13)
}

/// The conversion for `colour`; `rgb` for packed RGB sources, whose matrix is the identity.
pub(super) fn conversion(colour: Colour, rgb: bool, height: u32) -> io::Result<Conversion> {
    if !displayable(colour.primaries, colour.transfer) {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Video color space requires unsupported gamut or HDR conversion",
        ));
    }
    let matrix = match colour.matrix {
        0 if rgb => 709,
        1 => 709,
        2 if height <= 576 => 601,
        2 => 709,
        5 | 6 => 601,
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Unsupported video color matrix",
            ));
        }
    };
    Ok(Conversion {
        matrix,
        full_range: rgb || colour.full_range,
        transfer_709: colour.transfer != 13 && !(colour.transfer == 2 && rgb),
    })
}

/// The scaled size for a `width` x `height` source shown within `bounds` after `rotation`.
pub(super) fn fit(
    width: u32,
    height: u32,
    bounds: OutputBounds,
    rotation: i32,
) -> io::Result<(u32, u32)> {
    output_length(bounds.width, bounds.height)?;
    if width == 0 || height == 0 {
        return Err(io::Error::other("Decoded video dimensions are invalid"));
    }
    let (bound_width, bound_height) = if matches!(rotation, 90 | 270) {
        (bounds.height, bounds.width)
    } else {
        (bounds.width, bounds.height)
    };
    let scale = (f64::from(bound_width) / f64::from(width))
        .min(f64::from(bound_height) / f64::from(height))
        .min(1.0);
    let scaled_width = (f64::from(width) * scale).round().max(1.0) as u32;
    let scaled_height = (f64::from(height) * scale).round().max(1.0) as u32;
    Ok((scaled_width, scaled_height))
}

/// Rotate `scaled` (rows of `stride` bytes, `width` x `height` RGBA) clockwise by `rotation`
/// into a tight buffer, decoding the BT.709 transfer to sRGB when asked. Alpha is opaque: the
/// fourth byte of the scaler's and GStreamer's formats is undefined.
pub(super) fn finish(
    scaled: &[u8],
    stride: usize,
    width: u32,
    height: u32,
    rotation: i32,
    transfer_709: bool,
) -> io::Result<Pixels> {
    orient(
        scaled,
        stride,
        width,
        height,
        rotation,
        transfer_709,
        Alpha::Opaque,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_shrink_into_rotated_bounds_and_are_never_enlarged() {
        let bounds = OutputBounds {
            width: 32,
            height: 16,
        };
        assert_eq!(fit(640, 480, bounds, 0).unwrap(), (21, 16));
        // A quarter turn swaps the bound the picture must fit before rotation.
        assert_eq!(fit(640, 480, bounds, 90).unwrap(), (16, 12));
        assert_eq!(fit(4, 2, bounds, 0).unwrap(), (4, 2));
        assert!(
            fit(
                4,
                2,
                OutputBounds {
                    width: 0,
                    height: 1
                },
                0
            )
            .is_err()
        );
    }

    #[test]
    fn sd_and_hd_colour_is_shown_and_wide_gamut_or_hdr_is_refused() {
        let hd = Colour {
            primaries: 1,
            transfer: 1,
            matrix: 1,
            full_range: false,
        };
        assert_eq!(
            conversion(hd, false, 1080).unwrap(),
            Conversion {
                matrix: 709,
                full_range: false,
                transfer_709: true
            }
        );
        let unspecified_sd = Colour {
            primaries: 2,
            transfer: 2,
            matrix: 2,
            full_range: true,
        };
        assert_eq!(conversion(unspecified_sd, false, 480).unwrap().matrix, 601);
        let srgb = Colour {
            primaries: 1,
            transfer: 13,
            matrix: 0,
            full_range: true,
        };
        assert!(!conversion(srgb, true, 100).unwrap().transfer_709);
        for colour in [
            Colour {
                primaries: 9,
                transfer: 1,
                matrix: 9,
                full_range: false,
            },
            Colour {
                primaries: 1,
                transfer: 16,
                matrix: 1,
                full_range: false,
            },
            Colour {
                primaries: 9,
                transfer: 18,
                matrix: 9,
                full_range: false,
            },
        ] {
            assert_eq!(
                conversion(colour, false, 2160).unwrap_err().kind(),
                io::ErrorKind::Unsupported
            );
        }
    }
}
