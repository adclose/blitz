//! Playback of animated GIF, WebP and PNG images.
//!
//! Only one frame of an image is in memory at a time. The next one is decoded once it is due,
//! and only if the last one has been painted, so that images out of view take no time.

use blitz_traits::net::Bytes;
use blitz_traits::time::Timestamp;
use image::codecs::{gif::GifDecoder, png::PngDecoder, webp::WebPDecoder};
use image::metadata::LoopCount;
use image::{AnimationDecoder, Frames, ImageFormat};
use linebender_resource_handle::Blob;
use std::io::Cursor;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use crate::BaseDocument;

/// An image with more than one frame, shared by the elements that show it
pub struct AnimatedImage {
    encoded: Bytes,
    format: ImageFormat,
    /// The RGBA pixels of the frame to show, once it isn't the first any more
    frame: Mutex<Option<Blob<u8>>>,
    /// Whether the frame has been asked for since it was decoded
    is_shown: AtomicBool,
}

impl std::fmt::Debug for AnimatedImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "AnimatedImage({:?})", self.format)
    }
}

impl AnimatedImage {
    /// Returns `None` if the image has only one frame, or a format without animations.
    pub(crate) fn new(encoded: Bytes) -> Option<Arc<Self>> {
        let image = Self {
            format: image::guess_format(&encoded).ok()?,
            encoded,
            frame: Mutex::new(None),
            is_shown: AtomicBool::new(false),
        };
        let has_more_frames = image.decode()?.0.nth(1).is_some_and(|frame| frame.is_ok());
        has_more_frames.then(|| Arc::new(image))
    }

    /// The frames, and how many times to play them
    fn decode(&self) -> Option<(Frames<'static>, LoopCount)> {
        let encoded = Cursor::new(self.encoded.clone());
        fn play<'a>(decoder: impl AnimationDecoder<'a>) -> (Frames<'a>, LoopCount) {
            let count = decoder.loop_count();
            (decoder.into_frames(), count)
        }
        Some(match self.format {
            ImageFormat::Gif => play(GifDecoder::new(encoded).ok()?),
            ImageFormat::WebP => {
                let decoder = WebPDecoder::new(encoded).ok()?;
                if !decoder.has_animation() {
                    return None;
                }
                play(decoder)
            }
            ImageFormat::Png => {
                let decoder = PngDecoder::new(encoded).ok()?;
                if !decoder.is_apng().ok()? {
                    return None;
                }
                play(decoder.apng().ok()?)
            }
            _ => return None,
        })
    }

    /// The pixels to paint, or `None` for those of the first frame
    pub(crate) fn show(&self) -> Option<Blob<u8>> {
        self.is_shown.store(true, Ordering::Relaxed);
        self.frame.lock().unwrap().clone()
    }
}

/// The state of an [`AnimatedImage`] in the document that shows it
pub(crate) struct Playback {
    image: Weak<AnimatedImage>,
    frames: Option<Frames<'static>>,
    /// How many times to play it again, or `None` for an endless loop
    repeats: Option<u32>,
    /// When the next frame is due, once the current one has been painted
    next_frame: Option<Timestamp>,
    /// How long to show the current frame for
    delay: Duration,
}

fn delay_of(frame: &image::Frame) -> Duration {
    let delay = Duration::from(frame.delay());
    // Like other browsers, as many images without a sensible delay rely on this
    if delay <= Duration::from_millis(10) {
        Duration::from_millis(100)
    } else {
        delay
    }
}

impl Playback {
    fn new(image: &Arc<AnimatedImage>) -> Option<Self> {
        let (mut frames, count) = image.decode()?;
        // This one is shown already.
        let first = frames.next()?.ok()?;
        Some(Self {
            image: Arc::downgrade(image),
            delay: delay_of(&first),
            frames: Some(frames),
            repeats: match count {
                LoopCount::Infinite => None,
                LoopCount::Finite(count) => Some(count.get() - 1),
            },
            next_frame: None,
        })
    }

    /// Move on to the frame for `now`. Returns whether that is another one.
    fn advance(&mut self, now: Timestamp) -> bool {
        let Some(image) = self.image.upgrade() else {
            return false;
        };
        if self.frames.is_none() {
            return false;
        }
        let due = self.next_frame.unwrap_or(now);
        if !image.is_shown.load(Ordering::Relaxed) {
            // Wait until it is in view. If it is, it's about to be painted.
            if due <= now {
                self.next_frame = Some(now + self.delay);
            }
            return false;
        }
        if now < due {
            return false;
        }

        let next = |frames: &mut Option<Frames<'static>>| frames.as_mut()?.next()?.ok();
        let mut frame = next(&mut self.frames);
        if frame.is_none() && self.repeats != Some(0) {
            self.repeats = self.repeats.map(|repeats| repeats - 1);
            self.frames = image.decode().map(|(frames, _)| frames);
            frame = next(&mut self.frames);
        }
        let Some(frame) = frame else {
            // This was the last time, or the image is broken.
            self.frames = None;
            self.next_frame = None;
            return false;
        };

        self.delay = delay_of(&frame);
        // Keep to the schedule, but don't rush to make up for a pause.
        let next_due = due + self.delay;
        self.next_frame = Some(if next_due > now {
            next_due
        } else {
            now + self.delay
        });
        let pixels = frame.into_buffer().into_raw();
        *image.frame.lock().unwrap() = Some(Blob::new(Arc::new(pixels)));
        image.is_shown.store(false, Ordering::Relaxed);
        true
    }

    /// When the next frame is due, if the current one was painted
    fn due(&self) -> Option<Timestamp> {
        self.frames.as_ref()?;
        let is_shown = self.image.upgrade()?.is_shown.load(Ordering::Relaxed);
        self.next_frame.filter(|_| is_shown)
    }
}

impl BaseDocument {
    pub(crate) fn play_image(&mut self, image: &Arc<AnimatedImage>) {
        self.image_playbacks.extend(Playback::new(image));
    }

    /// Move the animated images that are in view on to their frames for `now`.
    pub(crate) fn advance_images(&mut self, now: Timestamp) {
        self.image_playbacks
            .retain(|playback| playback.image.strong_count() > 0);
        let mut changed = false;
        for playback in &mut self.image_playbacks {
            changed |= playback.advance(now);
        }
        if changed {
            self.shell_provider.request_redraw();
        }
    }

    /// When the next frame of an animated image is due
    pub(crate) fn next_image_frame_at(&self) -> Option<Timestamp> {
        let due = self.image_playbacks.iter();
        due.filter_map(|playback| playback.due()).min()
    }
}
