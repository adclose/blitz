//! Playback of images with more than one frame.

use std::sync::Arc;
use std::time::Duration;

use anyrender::render_to_buffer;
use anyrender_vello_cpu::VelloCpuImageRenderer;
use blitz_dom::DocumentConfig;
use blitz_html::HtmlDocument;
use blitz_paint::paint_scene;
use blitz_traits::net::{Bytes, NetHandler, NetProvider, Request};
use blitz_traits::shell::{ColorScheme, Viewport};

struct OneImage(&'static [u8]);

impl NetProvider for OneImage {
    fn fetch(&self, _doc_id: usize, request: Request, handler: Box<dyn NetHandler>) {
        handler.bytes(request.url.to_string(), Bytes::from_static(self.0));
    }
}

const RED: [u8; 3] = [255, 0, 0];
const GREEN: [u8; 3] = [0, 255, 0];
const BLUE: [u8; 3] = [0, 0, 255];

/// The colors that an image has at the given times in milliseconds, and when the document asks
/// to be drawn again.
fn play(image: &'static [u8], style: &str, times: &[u64]) -> Vec<([u8; 3], Option<u64>)> {
    let mut doc = HtmlDocument::from_html(
        &format!(
            "<body style='margin:0;height:2000px'><img src='https://a.test/b' style='{style}'>"
        ),
        DocumentConfig {
            net_provider: Some(Arc::new(OneImage(image))),
            viewport: Some(Viewport::new(8, 8, 1.0, ColorScheme::Light)),
            ..Default::default()
        },
    );
    let start = doc.time_origin();
    let frame = |time| {
        doc.resolve_frame(start + Duration::from_millis(time));
        let pixels = render_to_buffer::<VelloCpuImageRenderer, _>(
            |scene| paint_scene(scene, &mut doc, 1.0, 8, 8, 0, 0),
            8,
            8,
        );
        let wakeup = doc.needs_wakeup_at();
        let wakeup = wakeup.map(|at| (at - start).as_millis() as u64);
        ([pixels[36], pixels[37], pixels[38]], wakeup)
    };
    times.iter().copied().map(frame).collect()
}

#[test]
fn frames_follow_their_delays() {
    for image in [
        include_bytes!("../assets/animated.gif").as_slice(),
        include_bytes!("../assets/animated.webp"),
    ] {
        assert_eq!(
            play(image, "display:block", &[0, 50, 100, 250, 300, 400, 500]),
            [
                (RED, Some(100)),
                (RED, Some(100)),
                (GREEN, Some(300)),
                (GREEN, Some(300)),
                (BLUE, Some(400)),
                (RED, Some(500)),
                (GREEN, Some(700)),
            ]
        );
    }
}

#[test]
fn images_stop_after_their_last_repetition() {
    assert_eq!(
        play(
            include_bytes!("../assets/animated.png"),
            "display:block",
            &[0, 100, 300, 400, 900]
        ),
        [
            (RED, Some(100)),
            (GREEN, Some(300)),
            (BLUE, Some(400)),
            (BLUE, None),
            (BLUE, None),
        ]
    );
}

#[test]
fn images_out_of_view_need_no_frames() {
    let image = include_bytes!("../assets/animated.gif");
    let frames = play(image, "position:absolute;top:1000px", &[0, 100]);
    assert!(frames.iter().all(|(_, wakeup)| wakeup.is_none()));
}
