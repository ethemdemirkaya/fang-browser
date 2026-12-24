//! Animated GIF and WebP, one frame at a time.

use crate::{Error, Format, Image, Limits, Rows, broken, sniff, webp};
use gif::{DecodeOptions, Decoder, DisposalMethod, MemoryLimit, Repeat};
use image_webp::{LoopCount, WebPDecoder};
use std::io::Cursor;
use std::num::NonZeroU64;
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct Frame {
    pub image: Image,
    /// How long to show it.
    pub delay: Duration,
}

/// Plays an animation from its compressed bytes.
///
/// Only the current picture is kept, never all frames, because a short GIF can unpack to
/// hundreds of megabytes. Drop it when the image is off screen.
pub struct Animation {
    bytes: Arc<[u8]>,
    target: Option<(u32, u32)>,
    limits: Limits,
    player: Player,
}

enum Player {
    Gif(Box<GifPlayer<Arc<[u8]>>>),
    WebP(Box<WebPDecoder<Cursor<Arc<[u8]>>>>),
}

impl Animation {
    /// Opens a GIF or WebP file; `target` works as in [`crate::decode`].
    pub fn new(
        bytes: Arc<[u8]>,
        target: Option<(u32, u32)>,
        limits: &Limits,
    ) -> Result<Self, Error> {
        Ok(Self {
            player: Player::new(&bytes, limits)?,
            bytes,
            target,
            limits: *limits,
        })
    }

    /// How many times the animation plays; `None` means forever.
    pub fn plays(&self) -> Option<u32> {
        match &self.player {
            Player::Gif(player) => match player.decoder.repeat() {
                Repeat::Infinite => None,
                Repeat::Finite(again) => Some(u32::from(again) + 1),
            },
            Player::WebP(decoder) => match decoder.loop_count() {
                LoopCount::Forever => None,
                LoopCount::Times(times) => Some(u32::from(times.get())),
            },
        }
    }

    /// Decodes the next frame. `None` is the end of one play; call [`Self::restart`] to go on.
    /// After an error the animation should stay on the last good frame.
    pub fn next_frame(&mut self) -> Result<Option<Frame>, Error> {
        match &mut self.player {
            Player::Gif(player) => player.next_frame(self.target, &self.limits),
            Player::WebP(decoder) => webp_frame(decoder, self.target, &self.limits),
        }
    }

    pub fn restart(&mut self) -> Result<(), Error> {
        self.player = Player::new(&self.bytes, &self.limits)?;
        Ok(())
    }
}

impl Player {
    fn new(bytes: &Arc<[u8]>, limits: &Limits) -> Result<Self, Error> {
        match sniff(bytes) {
            Some(Format::Gif) => Ok(Self::Gif(Box::new(GifPlayer::new(bytes.clone(), limits)?))),
            Some(Format::WebP) => {
                let decoder = webp::open(bytes.clone(), limits)?;
                if !decoder.is_animated() {
                    return Err(broken("WebP is not animated"));
                }
                // The decoder keeps a picture of its own with 4 bytes per pixel.
                limits.buffer(decoder.dimensions(), 4)?;
                Ok(Self::WebP(Box::new(decoder)))
            }
            _ => Err(Error::UnknownFormat),
        }
    }
}

/// True when the file has more than one frame. Reads headers only.
pub fn is_animated(bytes: &[u8]) -> bool {
    match sniff(bytes) {
        Some(Format::Gif) => {
            let mut options = DecodeOptions::new();
            options.skip_frame_decoding(true);
            let Ok(mut decoder) = options.read_info(Cursor::new(bytes)) else {
                return false;
            };
            (0..2).all(|_| matches!(decoder.next_frame_info(), Ok(Some(_))))
        }
        Some(Format::WebP) => WebPDecoder::new(Cursor::new(bytes))
            .is_ok_and(|decoder| decoder.is_animated() && decoder.num_frames() > 1),
        _ => false,
    }
}

/// Like other browsers, treats delays of up to 10 ms as a mistake and uses 100 ms.
fn delay(milliseconds: u32) -> Duration {
    Duration::from_millis(match milliseconds {
        0..=10 => 100,
        other => u64::from(other),
    })
}

fn webp_frame(
    decoder: &mut WebPDecoder<Cursor<Arc<[u8]>>>,
    target: Option<(u32, u32)>,
    limits: &Limits,
) -> Result<Option<Frame>, Error> {
    let size = decoder.dimensions();
    let channels = if decoder.has_alpha() { 4 } else { 3 };
    let mut rows = Rows::new(size, target, limits)?;
    let mut buffer = limits.buffer(size, channels)?;
    let milliseconds = match decoder.read_frame(&mut buffer) {
        Ok(milliseconds) => milliseconds,
        Err(image_webp::DecodingError::NoMoreFrames) => return Ok(None),
        Err(error) => return Err(broken(error)),
    };
    for row in buffer.chunks_exact(size.0 as usize * channels) {
        rows.push(row, channels)?;
    }
    Ok(Some(Frame {
        image: rows.finish()?,
        delay: delay(milliseconds),
    }))
}

/// The size is right after the signature.
pub fn gif_size(bytes: &[u8]) -> Result<(u32, u32), Error> {
    match bytes.get(6..10) {
        Some(&[a, b, c, d]) => Ok((
            u32::from(u16::from_le_bytes([a, b])),
            u32::from(u16::from_le_bytes([c, d])),
        )),
        _ => Err(broken("GIF header is cut off")),
    }
}

pub fn gif_first_frame(
    bytes: &[u8],
    target: Option<(u32, u32)>,
    limits: &Limits,
) -> Result<Image, Error> {
    let frame = GifPlayer::new(bytes, limits)?.next_frame(target, limits)?;
    Ok(frame.ok_or_else(|| broken("GIF has no frames"))?.image)
}

/// What to do with the canvas before the next frame is drawn.
enum Cleanup {
    Nothing,
    Clear(Area),
    Restore(Vec<u8>),
}

#[derive(Clone, Copy)]
struct Area {
    left: usize,
    top: usize,
    width: usize,
    height: usize,
}

struct GifPlayer<T: AsRef<[u8]>> {
    decoder: Decoder<Cursor<T>>,
    size: (u32, u32),
    /// RGBA. GIF pixels are either solid or empty, so premultiplied is the same as plain.
    canvas: Vec<u8>,
    cleanup: Cleanup,
}

impl<T: AsRef<[u8]>> GifPlayer<T> {
    fn new(bytes: T, limits: &Limits) -> Result<Self, Error> {
        let size = gif_size(bytes.as_ref())?;
        limits.check_size(size)?;
        let mut options = DecodeOptions::new();
        if let Some(bytes) = NonZeroU64::new(limits.max_bytes as u64) {
            options.set_memory_limit(MemoryLimit::Bytes(bytes));
        }
        Ok(Self {
            decoder: options.read_info(Cursor::new(bytes)).map_err(broken)?,
            size,
            canvas: Vec::new(),
            cleanup: Cleanup::Nothing,
        })
    }

    fn next_frame(
        &mut self,
        target: Option<(u32, u32)>,
        limits: &Limits,
    ) -> Result<Option<Frame>, Error> {
        let mut rows = Rows::new(self.size, target, limits)?;
        self.decoder.read_next_frame().map_err(broken)?;
        let Some(frame) = self.decoder.current_frame_info() else {
            return Ok(None);
        };
        if self.canvas.is_empty() {
            self.canvas = limits.buffer(self.size, 4)?;
        }
        let stride = self.size.0 as usize * 4;
        match std::mem::replace(&mut self.cleanup, Cleanup::Nothing) {
            Cleanup::Nothing => {}
            Cleanup::Clear(area) => {
                for row in self
                    .canvas
                    .chunks_exact_mut(stride)
                    .skip(area.top)
                    .take(area.height)
                {
                    let right = stride.min((area.left + area.width) * 4);
                    if let Some(row) = row.get_mut(area.left * 4..right) {
                        row.fill(0);
                    }
                }
            }
            Cleanup::Restore(canvas) => self.canvas = canvas,
        }

        let area = Area {
            left: usize::from(frame.left),
            top: usize::from(frame.top),
            width: usize::from(frame.width),
            height: usize::from(frame.height),
        };
        self.cleanup = match frame.dispose {
            DisposalMethod::Background => Cleanup::Clear(area),
            DisposalMethod::Previous => Cleanup::Restore(self.canvas.clone()),
            DisposalMethod::Any | DisposalMethod::Keep => Cleanup::Nothing,
        };

        let milliseconds = u32::from(frame.delay) * 10;
        let transparent = frame.transparent;
        let own_palette = frame.palette.as_deref();
        let indexes = frame.buffer.as_ref();
        let palette = own_palette
            .or_else(|| self.decoder.global_palette())
            .unwrap_or_default();
        let canvas_rows = self.canvas.chunks_exact_mut(stride).skip(area.top);
        // Parts of the frame outside the canvas are left out by the two zips.
        for (row, source) in canvas_rows.zip(indexes.chunks_exact(area.width.max(1))) {
            let row = row.get_mut(area.left * 4..).unwrap_or_default();
            for (pixel, index) in row.as_chunks_mut::<4>().0.iter_mut().zip(source) {
                if Some(*index) == transparent {
                    continue;
                }
                let at = usize::from(*index) * 3;
                if let Some(colour) = palette.get(at..at + 3) {
                    pixel[..3].copy_from_slice(colour);
                    pixel[3] = 255;
                }
            }
        }

        for row in self.canvas.chunks_exact(stride) {
            rows.push(row, 4)?;
        }
        Ok(Some(Frame {
            image: rows.finish()?,
            delay: delay(milliseconds),
        }))
    }
}
