//! Gradient background layers with many small tiles.

use anyrender::render_to_buffer;
use anyrender_vello_cpu::VelloCpuImageRenderer;
use blitz_paint::paint_scene;
use blitz_test_harness::{Harness, HarnessOptions};

const SIZE: u32 = 200;

fn paint(background: &str) -> Vec<u8> {
    let mut harness = Harness::from_html_with(
        &format!(
            r#"<body style="margin:0;background:white">
                <div style="width:{SIZE}px;height:{SIZE}px;background:{background}"></div>
            </body>"#
        ),
        HarnessOptions {
            width: SIZE,
            height: SIZE,
            ..Default::default()
        },
    );
    render_to_buffer::<VelloCpuImageRenderer, _>(
        |scene| paint_scene(scene, &mut harness.base_mut(), 1.0, SIZE, SIZE, 0, 0),
        SIZE,
        SIZE,
    )
}

fn pixel(pixels: &[u8], x: u32, y: u32) -> [u8; 4] {
    let i = ((y * SIZE + x) * 4) as usize;
    pixels[i..i + 4].try_into().unwrap()
}

#[test]
fn many_small_radial_and_conic_tiles_are_painted() {
    for gradient in [
        "radial-gradient(circle, black 1.5px, white 1.5px)",
        "conic-gradient(black 50%, white 50%)",
    ] {
        // 2500 tiles, compared with the same pattern in few enough to paint one by one.
        let many = paint(&format!("{gradient} 0 0 / 4px 4px"));
        let few = paint(&format!("{gradient} 0 0 / 4px 4px no-repeat"));
        assert!(
            (0..4).any(|i| pixel(&few, i % 2 + 1, i / 2 + 1)[0] < 128),
            "{gradient}: the reference tile is empty"
        );
        for y in 0..SIZE {
            for x in 0..SIZE {
                assert_eq!(
                    pixel(&many, x, y),
                    pixel(&few, x % 4, y % 4),
                    "{gradient}: pixel ({x}, {y})"
                );
            }
        }
    }
}
