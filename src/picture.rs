//! Pictures: decoding PNG files within bounds, and comparing two of them pixel by pixel.
//!
//! What is decided here, and why:
//!
//! - **Size.** A picture is refused when a side is over 16384 pixels or it has over 16777216 pixels (4096 x 4096),
//!   judged from the header before any pixel is decoded. Pictures of different size differ; they are never scaled,
//!   cropped or padded.
//! - **Color type and depth.** Every picture is read as red, green, blue and alpha, 16 bits each: palettes are
//!   expanded, a `tRNS` chunk becomes alpha, gray is repeated into all three colors, a missing alpha is opaque, and an
//!   8-bit value `v` becomes `v * 257`, so an 8-bit picture and a 16-bit picture of the same image are equal. The
//!   tolerance is in 8-bit steps: a channel differs when its 16-bit difference is over `tolerance * 257`.
//! - **Alpha** is a channel like the others. Two pixels that are both fully transparent are equal whatever their colors,
//!   because nobody sees them.
//! - **Not read:** color profiles, gamma and every other ancillary chunk. Two files are compared by their samples.
//! - **Animated PNG** is refused: which frame is the picture is not for us to guess.

use std::io::Cursor;

use png::{BitDepth, ColorType, Decoder, Limits, Reader, Transformations};

/// The longest side of a picture.
pub(crate) const MAX_SIDE: u32 = 16384;
/// The most pixels of a picture.
pub(crate) const MAX_PIXELS: u32 = 1 << 24;

/// A decoded picture, kept as the decoder gave it, at most 8 bytes a pixel.
#[derive(Debug)]
pub(crate) struct Picture {
    width: u32,
    height: u32,
    samples: usize,
    sixteen: bool,
    data: Vec<u8>,
}

/// One pixel: red, green, blue, alpha, 16 bits each.
type Rgba = [u16; 4];

impl Picture {
    pub(crate) fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// At most `MAX_PIXELS`, which is checked when decoding.
    fn pixels(&self) -> u32 {
        self.width * self.height
    }

    /// Writes row `y` as 16-bit RGBA.
    fn row(&self, y: u32, out: &mut Vec<Rgba>) {
        out.clear();
        let stride = self.width as usize * self.samples * if self.sixteen { 2 } else { 1 };
        let row = &self.data[y as usize * stride..][..stride];
        let sample =
            |bytes: &[u8]| -> u16 { if self.sixteen { u16::from_be_bytes([bytes[0], bytes[1]]) } else { u16::from(bytes[0]) * 257 } };
        let width = if self.sixteen { 2 } else { 1 };
        for px in row.chunks_exact(self.samples * width) {
            let mut s = px.chunks_exact(width).map(sample);
            let rgba = match self.samples {
                1 => {
                    let g = s.next().unwrap_or(0);
                    [g, g, g, u16::MAX]
                }
                2 => {
                    let g = s.next().unwrap_or(0);
                    [g, g, g, s.next().unwrap_or(0)]
                }
                3 => [s.next().unwrap_or(0), s.next().unwrap_or(0), s.next().unwrap_or(0), u16::MAX],
                _ => [s.next().unwrap_or(0), s.next().unwrap_or(0), s.next().unwrap_or(0), s.next().unwrap_or(0)],
            };
            out.push(rgba);
        }
    }
}

/// A decoder past the header, with what `decode` needs to know about its output.
struct Opened<'a> {
    reader: Reader<Cursor<&'a [u8]>>,
    samples: usize,
    sixteen: bool,
    /// The bytes of the whole decoded picture.
    size: usize,
}

/// Reads a PNG's header and refuses anything over the limits above, before anything is allocated for pixels.
fn open(bytes: &[u8]) -> Result<Opened<'_>, String> {
    // The size is read from the file's first chunk, before the decoder is built.
    if bytes.len() >= 24 && bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) && &bytes[12..16] == b"IHDR" {
        let side = |at: usize| u32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
        check_size(side(16), side(20))?;
    }
    let limits = Limits { bytes: (1 << 24) * 8 + (16 << 20) };
    let mut decoder = Decoder::new_with_limits(Cursor::new(bytes), limits);
    decoder.set_transformations(Transformations::EXPAND);
    let reader = decoder.read_info().map_err(|e| format!("not a readable PNG: {e}"))?;
    let (width, height) = reader.info().size();
    check_size(width, height)?;
    if reader.info().animation_control.is_some() {
        return Err("is an animated PNG, which is not read".to_owned());
    }
    let (color, depth) = reader.output_color_type();
    let samples = match color {
        ColorType::Grayscale => 1,
        ColorType::GrayscaleAlpha => 2,
        ColorType::Rgb => 3,
        ColorType::Rgba => 4,
        ColorType::Indexed => return Err("a palette was not expanded".to_owned()),
    };
    let sixteen = match depth {
        BitDepth::Eight => false,
        BitDepth::Sixteen => true,
        _ => return Err("has a bit depth that was not expanded".to_owned()),
    };
    let size = reader.output_buffer_size().ok_or("is too large to read")?;
    Ok(Opened { reader, samples, sixteen, size })
}

/// Decodes a PNG, refusing anything over the limits above before it allocates for pixels.
pub(crate) fn decode(bytes: &[u8]) -> Result<Picture, String> {
    let Opened { mut reader, samples, sixteen, size } = open(bytes)?;
    let (width, height) = reader.info().size();
    let mut data = vec![0; size];
    let info = reader.next_frame(&mut data).map_err(|e| format!("not a readable PNG: {e}"))?;
    reader.finish().map_err(|e| format!("not a readable PNG: {e}"))?;
    data.truncate(info.buffer_size());
    Ok(Picture { width, height, samples, sixteen, data })
}

/// What `decode` would say of a file, without keeping its pixels: the same decoder reads it to its end, one row at
/// a time into one row's memory. Only the decoder knows whether a file is whole: its compressed data, the filter of
/// every row and the amount of data can be wrong in a file whose every chunk checksum is right.
pub(crate) fn check(bytes: &[u8]) -> Result<(), String> {
    let mut reader = open(bytes)?.reader;
    while reader.next_row().map_err(|e| format!("not a readable PNG: {e}"))?.is_some() {}
    reader.finish().map_err(|e| format!("not a readable PNG: {e}"))
}

fn check_size(width: u32, height: u32) -> Result<(), String> {
    if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE || u64::from(width) * u64::from(height) > u64::from(MAX_PIXELS) {
        return Err(format!("claims {width} x {height} pixels; at most {MAX_SIDE} on a side and {MAX_PIXELS} pixels are read"));
    }
    Ok(())
}

/// How two pictures of the same size compare.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Difference {
    /// Pixels with a channel over the tolerance.
    pub(crate) differing: u32,
    pub(crate) total: u32,
    /// The largest channel difference, in 8-bit steps, rounded up.
    pub(crate) largest: u8,
    /// 8-bit RGBA of the difference, when asked for.
    pub(crate) image: Option<Vec<u8>>,
}

/// Compares two pictures of the same size. `tolerance` is in 8-bit steps per channel.
pub(crate) fn compare(golden: &Picture, actual: &Picture, tolerance: u8, want_image: bool) -> Difference {
    assert_eq!(golden.size(), actual.size(), "pictures of different size are not compared pixel by pixel");
    let allowed = u32::from(tolerance) * 257;
    let (mut a, mut b) = (Vec::new(), Vec::new());
    let (mut differing, mut largest) = (0u32, 0u32);
    if golden.samples == 4 && actual.samples == 4 && !golden.sixteen && !actual.sixteen {
        // The usual case, 8-bit RGBA on both sides, compared where it lies.
        let limit = tolerance;
        for (g, n) in golden.data.as_chunks::<4>().0.iter().zip(actual.data.as_chunks::<4>().0) {
            let worst = if g[3] == 0 && n[3] == 0 { 0 } else { g.iter().zip(n).map(|(x, y)| x.abs_diff(*y)).max().unwrap_or(0) };
            largest = largest.max(u32::from(worst));
            differing += u32::from(worst > limit);
        }
        if differing == 0 || !want_image {
            return Difference { differing, total: golden.pixels(), largest: u8::try_from(largest).unwrap_or(u8::MAX), image: None };
        }
        (differing, largest) = (0, 0);
    }
    let mut image = want_image.then(|| Vec::with_capacity(usize::try_from(golden.pixels()).map_or(0, |p| p * 4)));
    for y in 0..golden.height {
        golden.row(y, &mut a);
        actual.row(y, &mut b);
        for (g, n) in a.iter().zip(&b) {
            let worst = if g[3] == 0 && n[3] == 0 { 0 } else { g.iter().zip(n).map(|(x, y)| u32::from(x.abs_diff(*y))).max().unwrap_or(0) };
            largest = largest.max(worst);
            let differs = worst > allowed;
            differing += u32::from(differs);
            if let Some(image) = &mut image {
                image.extend_from_slice(&if differs { [255, 0, 0, 255] } else { faded(*g) });
            }
        }
    }
    Difference { differing, total: golden.pixels(), largest: u8::try_from(largest.div_ceil(257)).unwrap_or(u8::MAX), image }
}

/// A pixel that matches, as a light gray of its brightness, so the red ones stand out.
fn faded(g: Rgba) -> [u8; 4] {
    let sum = u32::from(g[0]) + u32::from(g[1]) + u32::from(g[2]);
    let gray = 192 + u8::try_from(sum / 3 * u32::from(g[3]) / u32::from(u16::MAX) / 257 / 4).unwrap_or(0);
    [gray, gray, gray, 255]
}

/// Encodes 8-bit RGBA as a PNG.
pub(crate) fn encode_rgba8(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width, height);
    encoder.set_color(ColorType::Rgba);
    encoder.set_depth(BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
    writer.write_image_data(rgba).map_err(|e| e.to_string())?;
    writer.finish().map_err(|e| e.to_string())?;
    Ok(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A tiny seeded generator, enough for properties. No dependency for it.
    pub(crate) struct Rng(pub(crate) u64);

    impl Rng {
        pub(crate) fn below(&mut self, n: u32) -> u32 {
            u32::try_from(self.next() % u64::from(n)).unwrap()
        }

        pub(crate) fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
    }

    pub(crate) fn encode(width: u32, height: u32, color: ColorType, depth: BitDepth, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(color);
        encoder.set_depth(depth);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(data).unwrap();
        writer.finish().unwrap();
        out
    }

    /// Random 8-bit RGBA bytes, some pixels transparent.
    pub(crate) fn random_rgba(rng: &mut Rng, width: u32, height: u32) -> Vec<u8> {
        let mut data: Vec<u8> = (0..width * height * 4).map(|_| u8::try_from(rng.below(256)).unwrap()).collect();
        for px in data.as_chunks_mut::<4>().0 {
            if rng.below(4) == 0 {
                px[3] = 0;
            }
        }
        data
    }

    fn rgba(width: u32, height: u32, data: &[u8]) -> Picture {
        decode(&encode(width, height, ColorType::Rgba, BitDepth::Eight, data)).unwrap()
    }

    #[test]
    fn a_picture_never_differs_from_itself() {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        for _ in 0..50 {
            let (width, height) = (1 + rng.below(40), 1 + rng.below(40));
            let data = random_rgba(&mut rng, width, height);
            let (one, two) = (rgba(width, height, &data), rgba(width, height, &data));
            let found = compare(&one, &two, 0, true);
            assert_eq!((found.differing, found.largest), (0, 0));
        }
    }

    #[test]
    fn comparing_is_symmetric() {
        let mut rng = Rng(42);
        for _ in 0..100 {
            let (width, height) = (1 + rng.below(30), 1 + rng.below(30));
            let (one, two) = (random_rgba(&mut rng, width, height), random_rgba(&mut rng, width, height));
            let (one, two) = (rgba(width, height, &one), rgba(width, height, &two));
            let tolerance = u8::try_from(rng.below(256)).unwrap();
            let (forward, backward) = (compare(&one, &two, tolerance, false), compare(&two, &one, tolerance, false));
            assert_eq!((forward.differing, forward.largest, forward.total), (backward.differing, backward.largest, backward.total));
        }
    }

    #[test]
    fn tolerance_is_per_channel_and_inclusive() {
        let a = rgba(1, 1, &[10, 20, 30, 255]);
        let b = rgba(1, 1, &[13, 20, 30, 255]);
        assert_eq!(compare(&a, &b, 2, false).differing, 1);
        assert_eq!(compare(&a, &b, 3, false).differing, 0);
        assert_eq!(compare(&a, &b, 3, false).largest, 3);
    }

    #[test]
    fn transparent_pixels_are_equal_whatever_their_color() {
        let a = rgba(1, 1, &[1, 2, 3, 0]);
        let b = rgba(1, 1, &[200, 2, 3, 0]);
        assert_eq!(compare(&a, &b, 0, false).differing, 0);
        let c = rgba(1, 1, &[200, 2, 3, 1]);
        assert_eq!(compare(&a, &c, 0, false).differing, 1);
    }

    #[test]
    fn eight_and_sixteen_bits_agree_and_gray_is_repeated() {
        let g8 = decode(&encode(1, 1, ColorType::Grayscale, BitDepth::Eight, &[0x80])).unwrap();
        let g16 = decode(&encode(1, 1, ColorType::Rgb, BitDepth::Sixteen, &[0x80, 0x80, 0x80, 0x80, 0x80, 0x80])).unwrap();
        assert_eq!(compare(&g8, &g16, 0, false).differing, 0);
        let rgba8 = rgba(1, 1, &[0x80, 0x80, 0x80, 0xFF]);
        assert_eq!(compare(&g8, &rgba8, 0, false).differing, 0);
        let off = decode(&encode(1, 1, ColorType::Grayscale, BitDepth::Sixteen, &[0x80, 0x01])).unwrap();
        assert_eq!(compare(&g8, &off, 0, false).differing, 1, "a 16-bit difference shows at tolerance 0");
        assert_eq!(compare(&g8, &off, 1, false).differing, 0);
    }

    #[test]
    fn refuses_a_picture_that_claims_to_be_huge_before_decoding() {
        // The header of a 60000 x 60000 picture, with no pixels after it.
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&60000u32.to_be_bytes());
        ihdr.extend_from_slice(&60000u32.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        bytes.extend_from_slice(&13u32.to_be_bytes());
        let mut chunk = b"IHDR".to_vec();
        chunk.extend_from_slice(&ihdr);
        bytes.extend_from_slice(&chunk);
        bytes.extend_from_slice(&png_crc(&chunk).to_be_bytes());
        let err = decode(&bytes).unwrap_err();
        assert!(err.contains("60000 x 60000"), "{err}");
    }

    pub(crate) fn png_crc(data: &[u8]) -> u32 {
        let mut crc = !0u32;
        for &b in data {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = if crc & 1 == 1 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
            }
        }
        !crc
    }

    #[test]
    fn refuses_garbage_and_truncated_files() {
        assert!(decode(b"not a png").is_err());
        let good = encode(4, 4, ColorType::Rgba, BitDepth::Eight, &[7; 64]);
        assert!(decode(&good).is_ok());
        assert!(decode(&good[..good.len() - 12]).is_err());
    }

    #[test]
    fn the_diff_image_marks_differing_pixels_red() {
        let a = rgba(2, 1, &[0, 0, 0, 255, 9, 9, 9, 255]);
        let b = rgba(2, 1, &[0, 0, 0, 255, 99, 9, 9, 255]);
        let d = compare(&a, &b, 0, true);
        let image = d.image.unwrap();
        assert_eq!(&image[4..], &[255, 0, 0, 255]);
        assert_eq!(image[3], 255);
        assert_ne!(&image[..3], &[255, 0, 0]);
        assert!(decode(&encode_rgba8(2, 1, &image).unwrap()).is_ok());
    }
}

/// Properties over made headers and files. The seed is fixed, so every run makes the same ones; `PBT_SEED` and
/// `PBT_MAX_RUNS` search further, and a failure prints the smallest input and a `PBT_REPLAY` line for it.
#[cfg(test)]
mod props {
    use tear_pbt::prelude::*;

    use super::tests::{encode, png_crc};
    use super::*;

    const SEED: u64 = 0x5EED;
    /// Failures are printed, not saved: tests leave nothing in the repository.
    const NOT_SAVED: &str = "none";

    /// A file that ends after its header: anything that starts on the pixels has none to read.
    fn header_only(width: u32, height: u32, color: u8) -> Vec<u8> {
        let mut chunk = b"IHDR".to_vec();
        chunk.extend_from_slice(&width.to_be_bytes());
        chunk.extend_from_slice(&height.to_be_bytes());
        chunk.extend_from_slice(&[8, color, 0, 0, 0]);
        let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13];
        out.extend_from_slice(&chunk);
        out.extend_from_slice(&png_crc(&chunk).to_be_bytes());
        out
    }

    #[test]
    fn a_header_is_refused_for_its_size_only_when_over_the_limits() {
        let side = || {
            gens::one_of([
                gens::u32_range(1..=MAX_SIDE),
                gens::u32_range(MAX_SIDE - 1..=MAX_SIDE + 2),
                gens::u32_range(0..=u32::MAX),
                gens::constant_from([0, 1, 1023, 1024, 1025, 4095, 4096, 4097]),
            ])
        };
        let color = gens::constant_from([0, 2, 4, 6]);
        property((side(), side(), color), |cx, (width, height, color): (u32, u32, u8)| {
            let bytes = header_only(width, height, color);
            let pixels = u64::from(width) * u64::from(height);
            let sides = (1..=16384).contains(&width) && (1..=16384).contains(&height);
            let refused = !sides || pixels > 16_777_216;
            cx.collect(match (sides, refused) {
                (false, _) => "a side",
                (true, true) => "only the pixels",
                (true, false) => "within",
            });
            let claim = format!("claims {width} x {height} pixels");
            // Without pixels it is an error either way; which one says whether the header was enough.
            let errors = [decode(&bytes).unwrap_err(), check(&bytes).unwrap_err()];
            for error in errors {
                prop_assert_eq!(error.starts_with(&claim), refused, "{error}");
            }
        })
        .cover("a side", 20.0)
        .cover("only the pixels", 5.0)
        .cover("within", 10.0)
        .seed(SEED)
        .runs(500)
        .failure_dir(NOT_SAVED)
        .check();
    }

    #[test]
    fn any_bytes_are_an_error_or_a_picture_and_check_agrees() {
        let damaged = gens::tuple((gens::bytes_len(16..=16), gens::usize_range(0..=999), gens::bytes_len(0..=3))).map(|(px, at, new)| {
            let mut bytes = encode(2, 2, ColorType::Rgba, BitDepth::Eight, &px);
            let at = at % bytes.len();
            let to = bytes.len().min(at + new.len());
            bytes.splice(at..to, new);
            bytes
        });
        property(gens::one_of([gens::bytes(), damaged]), |cx, bytes: Vec<u8>| {
            let (decoded, checked) = (decode(&bytes).map(drop), check(&bytes));
            cx.collect(if decoded.is_ok() { "a picture" } else { "refused" });
            prop_assert_eq!(decoded.is_ok(), checked.is_ok(), "{decoded:?} {checked:?}");
        })
        .cover("a picture", 5.0)
        .cover("refused", 50.0)
        .seed(SEED)
        .runs(500)
        .failure_dir(NOT_SAVED)
        .check();
    }
}
