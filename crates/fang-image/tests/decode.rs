use fang_image::*;
use std::sync::Arc;
use std::time::Duration;

const BASELINE: &[u8] = include_bytes!("data/baseline.jpg");
const PROGRESSIVE: &[u8] = include_bytes!("data/progressive.jpg");
const GREY: &[u8] = include_bytes!("data/grey.jpg");
const CMYK: &[u8] = include_bytes!("data/cmyk.jpg");
const ROTATED: &[u8] = include_bytes!("data/rotated.jpg");
const LOSSY_WEBP: &[u8] = include_bytes!("data/lossy.webp");
const ALPHA_WEBP: &[u8] = include_bytes!("data/alpha.webp");
const ANIMATED_WEBP: &[u8] = include_bytes!("data/animated.webp");
const BMP: &[u8] = include_bytes!("data/plain.bmp");
const PALETTE_BMP: &[u8] = include_bytes!("data/palette.bmp");
const ICONS: &[u8] = include_bytes!("data/icons.ico");
const PNG_ICONS: &[u8] = include_bytes!("data/png.ico");

fn limits() -> Limits {
    Limits::default()
}

fn full(bytes: &[u8]) -> Image {
    decode(bytes, None, &limits()).unwrap()
}

fn pixel(image: &Image, x: u32, y: u32) -> [u8; 4] {
    let at = ((y * image.width + x) * 4) as usize;
    image.pixels[at..at + 4].try_into().unwrap()
}

fn near(a: [u8; 4], b: [u8; 4]) {
    let close = a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 12);
    assert!(close, "{a:?} is not near {b:?}");
}

fn png_file(width: u32, height: u32, color: png::ColorType, data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width, height);
    encoder.set_color(color);
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(data).unwrap();
    writer.finish().unwrap();
    out
}

/// Two frames of 4x4: red, then a green 2x2 square in the middle.
fn gif_file(dispose: gif::DisposalMethod) -> Vec<u8> {
    let mut out = Vec::new();
    let palette = [255, 0, 0, 0, 255, 0];
    let mut encoder = gif::Encoder::new(&mut out, 4, 4, &palette).unwrap();
    encoder.set_repeat(gif::Repeat::Infinite).unwrap();
    let mut frame = gif::Frame::from_indexed_pixels(4, 4, vec![0; 16], None);
    frame.delay = 7;
    encoder.write_frame(&frame).unwrap();
    let mut frame = gif::Frame::from_indexed_pixels(2, 2, vec![1; 4], None);
    (frame.left, frame.top, frame.dispose) = (1, 1, dispose);
    encoder.write_frame(&frame).unwrap();
    let mut frame = gif::Frame::from_indexed_pixels(1, 1, vec![1], None);
    frame.delay = 3;
    encoder.write_frame(&frame).unwrap();
    drop(encoder);
    out
}

fn samples() -> Vec<Vec<u8>> {
    let mut samples: Vec<Vec<u8>> = [
        BASELINE,
        PROGRESSIVE,
        GREY,
        CMYK,
        ROTATED,
        LOSSY_WEBP,
        ALPHA_WEBP,
        ANIMATED_WEBP,
        BMP,
        PALETTE_BMP,
        ICONS,
        PNG_ICONS,
    ]
    .map(<[u8]>::to_vec)
    .into();
    samples.push(gif_file(gif::DisposalMethod::Previous));
    samples.push(png_file(9, 7, png::ColorType::Rgba, &[77; 9 * 7 * 4]));
    samples
}

#[test]
fn decodes_every_format() {
    for bytes in [BASELINE, PROGRESSIVE, LOSSY_WEBP, BMP, PALETTE_BMP] {
        let info = read_info(bytes, &limits()).unwrap();
        assert_eq!((info.width, info.height), (64, 48));
        let image = full(bytes);
        assert!(image.complete, "{:?}", info.format);
        near(pixel(&image, 8, 8), [200, 30, 30, 255]);
        near(pixel(&image, 56, 8), [30, 30, 200, 255]);
        near(pixel(&image, 8, 44), [30, 180, 30, 255]);
    }
    assert_eq!(pixel(&full(GREY), 8, 8)[3], 255);
    near(pixel(&full(CMYK), 8, 8), [200, 30, 30, 255]);
    assert_eq!(decode(b"hello", None, &limits()), Err(Error::UnknownFormat));
}

#[test]
fn turns_photos_upright() {
    let info = read_info(ROTATED, &limits()).unwrap();
    assert_eq!((info.width, info.height), (48, 64));
    let image = decode(ROTATED, Some((24, 32)), &limits()).unwrap();
    assert_eq!((image.width, image.height), (24, 32));
    // Turned clockwise: the green bottom is now on the left, red is at the top.
    near(pixel(&image, 2, 4), [30, 180, 30, 255]);
    near(pixel(&image, 20, 4), [200, 30, 30, 255]);
    near(pixel(&image, 20, 28), [30, 30, 200, 255]);
}

#[test]
fn gives_premultiplied_pixels() {
    let file = png_file(1, 1, png::ColorType::Rgba, &[200, 100, 0, 128]);
    assert_eq!(full(&file).pixels, [100, 50, 0, 128]);
    let file = png_file(2, 1, png::ColorType::GrayscaleAlpha, &[255, 0, 80, 255]);
    assert_eq!(full(&file).pixels, [0, 0, 0, 0, 80, 80, 80, 255]);
    near(pixel(&full(ALPHA_WEBP), 8, 8), [100, 15, 15, 128]);
}

#[test]
fn decodes_to_a_smaller_size() {
    for bytes in samples() {
        let image = decode(&bytes, Some((3, 2)), &limits()).unwrap();
        assert_eq!((image.width, image.height), (3, 2));
        assert_eq!(image.pixels.len(), 3 * 2 * 4);
    }
    let image = decode(BASELINE, Some((16, 12)), &limits()).unwrap();
    near(pixel(&image, 2, 2), [200, 30, 30, 255]);
    near(pixel(&image, 13, 11), [30, 180, 30, 255]);
}

#[test]
fn picks_the_best_icon() {
    let size = |bytes, target| {
        let image = decode(bytes, target, &limits()).unwrap();
        (image.width, image.height)
    };
    for bytes in [ICONS, PNG_ICONS] {
        assert_eq!(size(bytes, None), (48, 48));
        assert_eq!(size(bytes, Some((16, 16))), (16, 16));
        assert_eq!(size(bytes, Some((24, 24))), (24, 24));
        assert_eq!(size(bytes, Some((99, 99))), (48, 48));
    }
    near(pixel(&full(ICONS), 8, 8), [100, 15, 15, 128]);
}

#[test]
fn plays_gif() {
    let (red, green, empty) = ([255, 0, 0, 255], [0, 255, 0, 255], [0; 4]);
    for (dispose, middle) in [
        (gif::DisposalMethod::Keep, green),
        (gif::DisposalMethod::Background, empty),
        (gif::DisposalMethod::Previous, red),
    ] {
        let bytes = gif_file(dispose);
        assert!(is_animated(&bytes));
        assert_eq!(pixel(&full(&bytes), 1, 1), red);
        let mut animation = Animation::new(bytes.into(), None, &limits()).unwrap();
        for _ in 0..2 {
            let first = animation.next_frame().unwrap().unwrap();
            assert_eq!(first.delay, Duration::from_millis(70));
            assert_eq!(pixel(&first.image, 1, 1), red);
            let second = animation.next_frame().unwrap().unwrap();
            assert_eq!(second.delay, Duration::from_millis(100));
            assert_eq!(pixel(&second.image, 1, 1), green);
            assert_eq!(pixel(&second.image, 3, 3), red);
            let third = animation.next_frame().unwrap().unwrap();
            assert_eq!(pixel(&third.image, 1, 1), middle);
            assert_eq!(pixel(&third.image, 0, 0), green);
            assert!(animation.next_frame().unwrap().is_none());
            assert_eq!(animation.plays(), None);
            animation.restart().unwrap();
        }
    }
}

#[test]
fn plays_webp() {
    assert!(is_animated(ANIMATED_WEBP));
    assert!(!is_animated(LOSSY_WEBP) && !is_animated(BASELINE));
    let mut animation = Animation::new(ANIMATED_WEBP.into(), Some((4, 4)), &limits()).unwrap();
    assert_eq!(animation.plays(), Some(2));
    for (colour, delay) in [
        ([255, 0, 0, 255], 50),
        ([0, 0, 255, 255], 100),
        ([0, 255, 0, 255], 200),
    ] {
        let frame = animation.next_frame().unwrap().unwrap();
        assert_eq!(frame.delay, Duration::from_millis(delay));
        assert_eq!((frame.image.width, pixel(&frame.image, 2, 2)), (4, colour));
    }
    assert!(animation.next_frame().unwrap().is_none());
}

#[test]
fn refuses_files_that_claim_a_huge_size() {
    let mut png = png_file(1, 1, png::ColorType::Rgba, &[0; 4]);
    png[16..24].copy_from_slice(&[0, 0, 0xea, 0x60, 0, 0, 0xea, 0x60]);
    // The checksum is fixed too, so that the size is the only thing wrong.
    let mut crc = flate2::Crc::new();
    crc.update(&png[12..29]);
    png[29..33].copy_from_slice(&crc.sum().to_be_bytes());
    let mut gif = gif_file(gif::DisposalMethod::Keep);
    gif[6..10].fill(0xff);
    let mut bmp = BMP.to_vec();
    bmp[18..26].copy_from_slice(&[0x60, 0xea, 0, 0, 0x60, 0xea, 0, 0]);
    let mut jpeg = BASELINE.to_vec();
    let frame = jpeg.windows(2).position(|w| w == [0xff, 0xc0]).unwrap();
    jpeg[frame + 5..frame + 9].fill(0xf0);
    for bytes in [png, gif, bmp, jpeg] {
        for target in [None, Some((10, 10))] {
            assert!(read_info(&bytes, &limits()).is_err());
            assert!(decode(&bytes, target, &limits()).is_err());
        }
    }

    // A GIF frame and a WebP frame that are larger than the image around them.
    let mut gif = gif_file(gif::DisposalMethod::Keep);
    let frame = gif.iter().rposition(|byte| *byte == 0x2c).unwrap();
    gif[frame + 5..frame + 9].fill(0xff);
    let mut animation = Animation::new(gif.into(), None, &limits()).unwrap();
    while let Ok(Some(_)) = animation.next_frame() {}
    let mut webp = ALPHA_WEBP.to_vec();
    let frame = webp.windows(4).position(|w| w == b"VP8 ").unwrap();
    webp[frame + 14..frame + 18].copy_from_slice(&[0xff, 0x3f, 0xff, 0x3f]);
    assert!(matches!(
        decode(&webp, None, &limits()),
        Err(Error::Broken(_))
    ));
}

#[test]
fn follows_the_limits_given() {
    let small = Limits {
        max_bytes: 4000,
        ..limits()
    };
    assert_eq!(decode(BASELINE, None, &small), Err(Error::TooLarge));
    assert!(decode(BASELINE, Some((30, 30)), &small).is_ok());
    // These need more than that while being decoded.
    assert_eq!(
        decode(PROGRESSIVE, Some((30, 30)), &small),
        Err(Error::TooLarge)
    );
    assert_eq!(
        decode(LOSSY_WEBP, Some((30, 30)), &small),
        Err(Error::TooLarge)
    );
    let narrow = Limits {
        max_width: 63,
        ..limits()
    };
    assert_eq!(read_info(BASELINE, &narrow), Err(Error::TooLarge));
}

#[test]
fn shows_the_part_that_arrived() {
    let data: Vec<u8> = (0..200 * 200 * 3)
        .map(|i| (i as u32).wrapping_mul(i as u32 + 7) as u8)
        .collect();
    let png = png_file(200, 200, png::ColorType::Rgb, &data);
    let image = full(&png[..png.len() / 2]);
    assert!(!image.complete);
    assert_eq!(image.pixels.len(), 200 * 200 * 4);
    assert_eq!(pixel(&image, 0, 0), pixel(&full(&png), 0, 0));
    assert_eq!(pixel(&image, 0, 199), [0; 4]);
    for jpeg in [BASELINE, PROGRESSIVE] {
        let image = full(&jpeg[..jpeg.len() - 60]);
        assert_eq!((image.width, image.height, image.complete), (64, 48, false));
    }
}

/// Raise this for a longer search.
const ROUNDS: usize = 400;

/// Every cut and many small changes: any result is fine, a panic is not.
#[test]
fn survives_damaged_files() {
    let limits = Limits {
        max_pixels: 1 << 20,
        max_bytes: 4 << 20,
        ..limits()
    };
    let check = |bytes: &[u8]| {
        let _ = read_info(bytes, &limits);
        let _ = decode(bytes, Some((5, 5)), &limits);
        if is_animated(bytes)
            && let Ok(mut animation) = Animation::new(bytes.into(), None, &limits)
        {
            while let Ok(Some(_)) = animation.next_frame() {}
        }
    };
    let mut seed = 0x9e37_79b9_u32;
    let mut random = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as usize
    };
    for sample in samples() {
        for end in (0..sample.len()).step_by(sample.len() / 150 + 1) {
            check(&sample[..end]);
        }
        for round in 0..ROUNDS {
            let mut bytes = sample.clone();
            // Headers are where most of the decisions are made, so half of the rounds stay there.
            let range = if round % 2 == 0 { 64 } else { bytes.len() };
            for _ in 0..=random() % 3 {
                let at = random() % range.min(bytes.len());
                bytes[at] = match random() % 3 {
                    0 => 0xff,
                    1 => 0,
                    _ => random() as u8,
                };
            }
            check(&bytes);
        }
    }
}

#[test]
fn cache_stays_in_its_budget() {
    let png = |shade: u8| png_file(100, 100, png::ColorType::Grayscale, &[shade; 10_000]);
    let mut cache = ImageCache::new(100_000, limits());
    for (key, shade) in [("a", 1), ("b", 2), ("c", 3)] {
        cache.insert(key, png(shade)).unwrap();
    }
    let compressed = cache.used();
    let a = cache.get("a", (100, 100)).unwrap().unwrap();
    assert_eq!(cache.used(), compressed + 40_000);
    cache.get("b", (100, 100)).unwrap().unwrap();
    // The same pixels are shared, not decoded again.
    assert!(Arc::ptr_eq(
        &a,
        &cache.get("a", (100, 100)).unwrap().unwrap()
    ));
    // The third one pushes out b, which was not used for the longest time.
    cache.get("c", (100, 100)).unwrap().unwrap();
    assert_eq!(cache.used(), compressed + 80_000);
    assert!(Arc::ptr_eq(
        &a,
        &cache.get("a", (100, 100)).unwrap().unwrap()
    ));
    assert_eq!(cache.get("b", (100, 100)).unwrap().unwrap().pixels[0], 2);

    // A much smaller size is decoded again, a slightly smaller one is not.
    assert_eq!(cache.get("b", (60, 60)).unwrap().unwrap().width, 100);
    assert_eq!(cache.get("b", (10, 10)).unwrap().unwrap().width, 10);
    assert_eq!(cache.get("b", (100, 100)).unwrap().unwrap().width, 100);

    cache.release_all();
    assert_eq!(cache.used(), compressed);
    cache.set_budget(compressed - 1);
    assert!(cache.used() < compressed && cache.used() > 0);
    assert!(cache.get("none", (1, 1)).is_none());
}

#[test]
fn cache_remembers_broken_images() {
    let mut cache = ImageCache::new(1 << 20, limits());
    let mut file = png_file(4, 4, png::ColorType::Grayscale, &[9; 16]);
    file.truncate(40);
    assert_eq!(cache.insert("x", file).unwrap().width, 4);
    let first = cache.get("x", (4, 4)).unwrap();
    assert!(first.is_err());
    assert_eq!(cache.get("x", (4, 4)).unwrap(), first);
    assert!(cache.insert("y", *b"not an image").is_err());
    assert!(cache.info("y").is_none());
}

#[cfg(feature = "svg")]
#[test]
fn draws_svg() {
    let file = br##"<?xml version="1.0"?><!-- x --><svg xmlns="http://www.w3.org/2000/svg"
        width="10" height="20"><rect width="10" height="10" fill="#f00" fill-opacity="0.5"/>
        <image href="C:/Windows/System32/@wlogo.png" width="9" height="9"/></svg>"##;
    let info = read_info(file, &limits()).unwrap();
    assert_eq!(
        (info.format, info.width, info.height),
        (Format::Svg, 10, 20)
    );
    let image = decode(file, Some((40, 80)), &limits()).unwrap();
    assert_eq!((image.width, image.height), (40, 80));
    near(pixel(&image, 5, 5), [128, 0, 0, 128]);
    assert_eq!(pixel(&image, 5, 60), [0; 4]);

    // Small file, ten million shapes.
    let mut bomb = String::from("<svg xmlns='http://www.w3.org/2000/svg'><g id='a0'><path/></g>");
    for level in 1..8 {
        let uses = format!("<use href='#a{}'/>", level - 1).repeat(10);
        bomb += &format!("<g id='a{level}'>{uses}</g>");
    }
    assert!(decode((bomb + "</svg>").as_bytes(), None, &limits()).is_err());
    let deep = "<g opacity='0.5'>".repeat(5000);
    let deep = format!("<svg xmlns='http://www.w3.org/2000/svg'>{deep}");
    assert!(decode(deep.as_bytes(), None, &limits()).is_err());
    assert!(read_info(b"<svg width='1e30' height='1e30'", &limits()).is_err());
}
