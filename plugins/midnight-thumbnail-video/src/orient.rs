//! The last step every decoder family shares: scaled RGBA rows turned upright into a tight
//! sRGB RGBA frame, with the BT.709 camera transfer decoded to sRGB when asked. It runs once
//! per played frame, so an unturned frame goes row by row without per-pixel placement. The
//! Media Foundation helpers convert and turn their pictures themselves (`colour` only).
use crate::{
    colour::{IDENTITY, Pixels, transfer_709},
    media::output_length,
};
use std::io;

/// What a frame's fourth byte holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Alpha {
    /// The scaler's alpha, kept.
    Source,
    /// Undefined (an `x` byte): the frame is opaque. Only the Linux platform helpers have it.
    #[cfg_attr(
        not(all(feature = "system", target_os = "linux")),
        allow(
            dead_code,
            reason = "only the Linux platform helpers' formats lack alpha"
        )
    )]
    Opaque,
}

/// Turn `scaled` (rows of `stride` bytes, `width` x `height` RGBA) clockwise by `rotation`
/// (90, 180 or 270; anything else leaves it upright) into a tight buffer, decoding the BT.709
/// transfer to sRGB when asked.
pub(crate) fn orient(
    scaled: &[u8],
    stride: usize,
    width: u32,
    height: u32,
    rotation: i32,
    transfer_709: bool,
    alpha: Alpha,
) -> io::Result<Pixels> {
    let (output_width, output_height) = if matches!(rotation, 90 | 270) {
        (height, width)
    } else {
        (width, height)
    };
    let mut rgba = vec![0; output_length(output_width, output_height)?];
    let (width, height) = (width as usize, height as usize);
    if stride < width * 4 || scaled.len() < stride * (height - 1) + width * 4 {
        return Err(io::Error::other("Invalid scaled video stride"));
    }
    let table = if transfer_709 {
        self::transfer_709()
    } else {
        &IDENTITY
    };
    let pixel = |source: &[u8; 4]| {
        [
            table[usize::from(source[0])],
            table[usize::from(source[1])],
            table[usize::from(source[2])],
            if alpha == Alpha::Source {
                source[3]
            } else {
                255
            },
        ]
    };
    for y in 0..height {
        let row = scaled[y * stride..y * stride + width * 4]
            .as_chunks::<4>()
            .0;
        if !matches!(rotation, 90 | 180 | 270) {
            let target = rgba[y * width * 4..(y + 1) * width * 4]
                .as_chunks_mut::<4>()
                .0;
            for (target, source) in target.iter_mut().zip(row) {
                *target = pixel(source);
            }
            continue;
        }
        for (x, source) in row.iter().enumerate() {
            let (out_x, out_y) = match rotation {
                90 => (height - y - 1, x),
                180 => (width - x - 1, height - y - 1),
                _ => (y, width - x - 1),
            };
            let target = (out_y * output_width as usize + out_x) * 4;
            rgba[target..target + 4].copy_from_slice(&pixel(source));
        }
    }
    Ok(Pixels {
        width: output_width,
        height: output_height,
        rgba,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotation_moves_pixels_clockwise_and_the_transfer_maps_to_srgb() {
        // 2x1: red, green.
        let scaled = [255, 0, 0, 0, 0, 255, 0, 0];
        let upright = orient(&scaled, 8, 2, 1, 0, false, Alpha::Opaque).unwrap();
        assert_eq!(upright.rgba, [255, 0, 0, 255, 0, 255, 0, 255]);
        let turned = orient(&scaled, 8, 2, 1, 90, false, Alpha::Opaque).unwrap();
        assert_eq!((turned.width, turned.height), (1, 2));
        assert_eq!(turned.rgba, [255, 0, 0, 255, 0, 255, 0, 255]);
        let flipped = orient(&scaled, 8, 2, 1, 180, false, Alpha::Opaque).unwrap();
        assert_eq!(flipped.rgba, [0, 255, 0, 255, 255, 0, 0, 255]);
        let back = orient(&scaled, 8, 2, 1, 270, false, Alpha::Opaque).unwrap();
        assert_eq!(back.rgba, [0, 255, 0, 255, 255, 0, 0, 255]);
        let mid = orient(&[128, 128, 128, 0], 4, 1, 1, 0, true, Alpha::Opaque).unwrap();
        assert!(mid.rgba[0] > 128 && mid.rgba[0] == mid.rgba[1]);
        assert_eq!(
            orient(
                &[0, 0, 0, 0, 255, 255, 255, 0],
                8,
                2,
                1,
                0,
                true,
                Alpha::Opaque
            )
            .unwrap()
            .rgba,
            [0, 0, 0, 255, 255, 255, 255, 255]
        );
    }

    #[test]
    fn rows_beyond_the_picture_in_the_stride_are_skipped_and_source_alpha_can_be_kept() {
        // 2x2 with four padding bytes after each row, alpha 1 to 4.
        let scaled = [
            1, 1, 1, 1, 2, 2, 2, 2, 9, 9, 9, 9, //
            3, 3, 3, 3, 4, 4, 4, 4, 9, 9, 9, 9,
        ];
        let kept = orient(&scaled, 12, 2, 2, 0, false, Alpha::Source).unwrap();
        assert_eq!(kept.rgba, [1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4]);
        let turned = orient(&scaled, 12, 2, 2, 90, false, Alpha::Source).unwrap();
        assert_eq!(
            turned.rgba,
            [3, 3, 3, 3, 1, 1, 1, 1, 4, 4, 4, 4, 2, 2, 2, 2]
        );
        assert!(orient(&scaled[..19], 12, 2, 2, 0, false, Alpha::Source).is_err());
        assert!(orient(&scaled, 4, 2, 2, 0, false, Alpha::Source).is_err());
    }
}
