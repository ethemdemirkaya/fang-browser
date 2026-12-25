//! SVG pictures, only with the cargo feature `svg`. Text, photos, animation, scripts and links
//! are not supported and are left out of the picture.

use crate::{Error, Image, Limits, broken};
use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg::{ImageHrefResolver, Options, Resolvers, Tree};

/// Every nested group can need a layer as large as the picture, so the depth is kept low.
const MAX_DEPTH: u32 = 64;

/// Looks for the root element, which can follow a declaration and comments.
pub fn is_svg(bytes: &[u8]) -> bool {
    let start = &bytes[..bytes.len().min(2048)];
    let start = start.strip_prefix(b"\xef\xbb\xbf").unwrap_or(start);
    let start = start.trim_ascii_start();
    let xml = [&b"<?xml"[..], b"<!--", b"<!DOCTYPE svg", b"<svg"];
    xml.iter().any(|begin| start.starts_with(begin)) && start.windows(4).any(|w| w == b"<svg")
}

fn parse(bytes: &[u8]) -> Result<Tree, Error> {
    let options = Options {
        max_depth: MAX_DEPTH,
        ..Options::default()
    };
    let resolvers = Resolvers {
        image_href: ImageHrefResolver {
            resolve_data: ImageHrefResolver::default_data_resolver(),
            // The default opens files on this computer, which a web page must never do.
            resolve_string: Box::new(|_, _, _| None),
        },
    };
    Tree::from_data(bytes, &options, &resolvers).map_err(broken)
}

fn natural_size(tree: &Tree) -> (u32, u32) {
    let size = tree.size();
    (size.width().ceil() as u32, size.height().ceil() as u32)
}

/// Whether the picture stays in the middle of a box with another shape. Without a `viewBox` it
/// is stretched.
fn keeps_shape(bytes: &[u8]) -> bool {
    let start = bytes.windows(4).position(|w| w == b"<svg").unwrap_or(0);
    let tag = bytes[start..].split(|byte| *byte == b'>').next();
    let tag = String::from_utf8_lossy(tag.unwrap_or_default());
    let is_free = tag
        .split_once("preserveAspectRatio")
        .is_some_and(|(_, value)| {
            value
                .trim_start_matches([' ', '=', '"', '\''])
                .starts_with("none")
        });
    tag.contains("viewBox") && !is_free
}

pub fn size(bytes: &[u8]) -> Result<(u32, u32), Error> {
    Ok(natural_size(&parse(bytes)?))
}

pub fn decode(bytes: &[u8], target: Option<(u32, u32)>, limits: &Limits) -> Result<Image, Error> {
    let tree = parse(bytes)?;
    let size = target.unwrap_or_else(|| natural_size(&tree));
    let size = (size.0.max(1), size.1.max(1));
    limits.check_size(size)?;
    if u64::from(size.0) * u64::from(size.1) * 4 > limits.max_bytes as u64 {
        return Err(Error::TooLarge);
    }
    let mut pixmap = Pixmap::new(size.0, size.1).ok_or(Error::TooLarge)?;
    let (width, height) = (size.0 as f32, size.1 as f32);
    let (mut across, mut down) = (width / tree.size().width(), height / tree.size().height());
    let (mut x, mut y) = (0.0, 0.0);
    if keeps_shape(bytes) {
        let scale = across.min(down);
        x = width * (1.0 - scale / across) / 2.0;
        y = height * (1.0 - scale / down) / 2.0;
        (across, down) = (scale, scale);
    }
    let scale = Transform::from_row(across, 0.0, 0.0, down, x, y);
    resvg::render(&tree, scale, &mut pixmap.as_mut());
    Ok(Image {
        width: size.0,
        height: size.1,
        pixels: pixmap.take(),
        complete: true,
    })
}
