//! The colour tables and the frame type every decoder family shares.
use std::sync::OnceLock;

/// One oriented sRGB RGBA frame of a decoder family. The Media Foundation helpers convert
/// into an allocation they reuse instead.
#[cfg(any(
    feature = "bundled",
    all(feature = "system", target_os = "linux"),
    test
))]
pub(crate) struct Pixels {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) rgba: Vec<u8>,
}

/// Each 8-bit value unchanged: the table of a frame without a transfer to decode.
pub(crate) const IDENTITY: [u8; 256] = {
    let mut table = [0; 256];
    let mut value = 0;
    while value < 256 {
        table[value] = value as u8;
        value += 1;
    }
    table
};

/// The BT.709/BT.601 camera transfer decoded and re-encoded as sRGB, for each 8-bit value.
pub(crate) fn transfer_709() -> &'static [u8; 256] {
    static TABLE: OnceLock<[u8; 256]> = OnceLock::new();
    TABLE.get_or_init(|| {
        std::array::from_fn(|value| {
            let encoded = value as f64 / 255.0;
            let linear = if encoded < 0.081 {
                encoded / 4.5
            } else {
                ((encoded + 0.099) / 1.099).powf(1.0 / 0.45)
            };
            let srgb = if linear <= 0.0031308 {
                linear * 12.92
            } else {
                1.055 * linear.powf(1.0 / 2.4) - 0.055
            };
            (srgb * 255.0).round().clamp(0.0, 255.0) as u8
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_transfer_table_is_monotonic_and_keeps_black_and_white() {
        let table = transfer_709();
        assert_eq!((table[0], table[255]), (0, 255));
        assert!(table.windows(2).all(|pair| pair[0] <= pair[1]));
        assert_eq!(IDENTITY[200], 200);
    }
}
