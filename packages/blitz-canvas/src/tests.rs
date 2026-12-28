use super::*;

const RED: Color = Color::from_rgb8(255, 0, 0);
const BLUE: Color = Color::from_rgb8(0, 0, 255);

fn pixel(canvas: &mut Canvas, x: i32, y: i32) -> [u8; 4] {
    canvas.read(x, y, 1, 1).try_into().unwrap()
}

fn canvas() -> Canvas {
    let mut canvas = Canvas::new(100, 50);
    canvas.state.fill = Style::Color(RED);
    canvas
}

#[test]
fn rectangles() {
    let mut canvas = canvas();
    assert_eq!(pixel(&mut canvas, 5, 5), [0; 4]);
    canvas.fill_rect(Rect::new(0.0, 0.0, 50.0, 50.0));
    assert_eq!(pixel(&mut canvas, 5, 5), [255, 0, 0, 255]);
    assert_eq!(pixel(&mut canvas, 60, 5), [0; 4]);
    // What was drawn before stays there.
    canvas.state.fill = Style::Color(BLUE);
    canvas.state.alpha = 0.5;
    canvas.fill_rect(Rect::new(40.0, 0.0, 60.0, 50.0));
    let [r, g, b, a] = pixel(&mut canvas, 45, 5);
    assert!(r.abs_diff(127) < 3 && g == 0 && b.abs_diff(127) < 3 && a == 255);
    assert_eq!(pixel(&mut canvas, 5, 5), [255, 0, 0, 255]);
    let [r, _, b, a] = pixel(&mut canvas, 55, 5);
    assert!(r == 0 && b == 255 && a.abs_diff(127) < 3);
    canvas.clear_rect(Rect::new(0.0, 0.0, 20.0, 20.0));
    assert_eq!(pixel(&mut canvas, 5, 5), [0; 4]);
    assert_eq!(pixel(&mut canvas, 25, 25), [255, 0, 0, 255]);
    canvas.clear_rect(Rect::new(0.0, 0.0, 100.0, 50.0));
    assert_eq!(pixel(&mut canvas, 25, 25), [0; 4]);
}

#[test]
fn operations_and_clips() {
    let all = Rect::new(0.0, 0.0, 100.0, 50.0);
    let left = Rect::new(0.0, 0.0, 50.0, 50.0);
    let after = |name: &str, clip: Option<Rect>| {
        let mut canvas = canvas();
        canvas.fill_rect(left);
        if let Some(clip) = clip {
            canvas.path.rect(clip, Affine::IDENTITY);
            canvas.clip(None, Fill::NonZero);
        }
        canvas.state.fill = Style::Color(BLUE);
        canvas.state.operation = parse_operation(name).unwrap();
        canvas.fill_rect(Rect::new(25.0, 0.0, 75.0, 50.0));
        [10, 30, 60, 90].map(|x| match pixel(&mut canvas, x, 25) {
            [255, 0, 0, 255] => 'r',
            [0, 0, 255, 255] => 'b',
            [255, 0, 255, 255] => 'm',
            [_, _, _, 0] => '-',
            _ => '?',
        })
    };
    for (name, expected) in [
        ("source-over", "rbb-"),
        ("source-in", "-b--"),
        ("source-out", "--b-"),
        ("source-atop", "rb--"),
        ("destination-over", "rrb-"),
        ("destination-in", "-r--"),
        ("destination-out", "r---"),
        ("destination-atop", "-rb-"),
        ("lighter", "rmb-"),
        ("copy", "-bb-"),
        ("xor", "r-b-"),
        ("screen", "rmb-"),
    ] {
        let result: String = after(name, None).into_iter().collect();
        assert_eq!(result, expected, "{name}");
        let result: String = after(name, Some(all)).into_iter().collect();
        assert_eq!(result, expected, "{name} with a clip");
    }
    // Nothing happens outside of the clip.
    let right = Rect::new(50.0, 0.0, 100.0, 50.0);
    for name in ["source-over", "copy", "destination-out", "source-in"] {
        let [a, b, ..] = after(name, Some(right));
        assert_eq!([a, b], ['r', 'r'], "{name}");
    }
}

#[test]
fn paths_and_styles() {
    let mut canvas = canvas();
    canvas.state.transform = Affine::translate((50.0, 25.0));
    let transform = canvas.state.transform;
    let (center, radii) = (Point::ZERO, Vec2::new(20.0, 20.0));
    let tau = std::f64::consts::TAU;
    canvas
        .path
        .ellipse(center, radii, 0.0, 0.0, tau, false, transform);
    canvas.fill(None, Fill::NonZero);
    assert_eq!(pixel(&mut canvas, 50, 25), [255, 0, 0, 255]);
    assert_eq!(pixel(&mut canvas, 50, 8), [255, 0, 0, 255]);
    assert_eq!(pixel(&mut canvas, 34, 10), [0; 4]);
    assert!(canvas.is_in_path(None, Point::new(50.0, 8.0), false));
    assert!(!canvas.is_in_path(None, Point::new(34.0, 10.0), false));
    canvas.state.line.width = 4.0;
    assert!(canvas.is_in_stroke(None, Point::new(50.0, 4.0)));
    assert!(!canvas.is_in_stroke(None, Point::new(50.0, 25.0)));

    canvas.reset();
    let shape = GradientShape::Linear(Point::ZERO, Point::new(100.0, 0.0));
    let gradient = CanvasGradient::new(shape);
    canvas.state.fill = Style::Gradient(gradient.clone());
    canvas.fill_rect(Rect::new(0.0, 0.0, 100.0, 50.0));
    assert_eq!(pixel(&mut canvas, 50, 5), [0; 4]);
    gradient.add_stop(1.0, BLUE);
    gradient.add_stop(0.0, RED);
    canvas.fill_rect(Rect::new(0.0, 0.0, 100.0, 50.0));
    let [r, _, b, a] = pixel(&mut canvas, 50, 5);
    assert!(r.abs_diff(127) < 4 && b.abs_diff(127) < 4 && a == 255);

    let mut tile = Canvas::new(10, 10);
    tile.state.fill = Style::Color(BLUE);
    tile.fill_rect(Rect::new(0.0, 0.0, 5.0, 10.0));
    let image = tile.image().unwrap();
    for (repeats_x, expected) in [(true, 255), (false, 0)] {
        canvas.reset();
        canvas.state.fill = Style::Pattern(Rc::new(RefCell::new(CanvasPattern {
            image: image.clone(),
            repeats_x,
            repeats_y: true,
            transform: Affine::IDENTITY,
        })));
        canvas.fill_rect(Rect::new(0.0, 0.0, 100.0, 50.0));
        assert_eq!(pixel(&mut canvas, 2, 45), [0, 0, 255, 255]);
        assert_eq!(pixel(&mut canvas, 7, 45), [0; 4]);
        assert_eq!(pixel(&mut canvas, 32, 45)[3], expected);
    }
}

#[test]
fn shadows() {
    let mut canvas = canvas();
    canvas.state.shadow = Shadow {
        color: BLUE,
        offset: Vec2::new(30.0, 0.0),
        blur: 0.0,
    };
    canvas.fill_rect(Rect::new(10.0, 10.0, 30.0, 30.0));
    assert_eq!(pixel(&mut canvas, 20, 20), [255, 0, 0, 255]);
    assert_eq!(pixel(&mut canvas, 50, 20), [0, 0, 255, 255]);
    assert_eq!(pixel(&mut canvas, 80, 20), [0; 4]);

    canvas.clear_rect(Rect::new(0.0, 0.0, 100.0, 50.0));
    canvas.state.shadow.blur = 10.0;
    canvas.fill_rect(Rect::new(-90.0, 0.0, 20.0, 50.0));
    let edge = [40, 45, 50, 55, 60, 68].map(|x| pixel(&mut canvas, x, 25)[3]);
    assert!(edge.is_sorted_by(|a, b| a >= b), "{edge:?}");
    assert!(
        edge[0] > 240 && edge[2].abs_diff(127) < 12 && edge[5] < 5,
        "{edge:?}"
    );
}

#[test]
fn pixels_and_images() {
    let mut canvas = canvas();
    let data = [[10, 20, 30, 255], [200, 100, 50, 128]]
        .as_flattened()
        .repeat(2);
    canvas.write(&data, 2, -1, 3, [0, 0, 2, 2]);
    let read = pixel(&mut canvas, 0, 3);
    assert!(read[0].abs_diff(200) <= 1 && read[3] == 128, "{read:?}");
    assert_eq!(pixel(&mut canvas, 1, 3), [0; 4]);
    // Reading beyond the edges gives nothing.
    assert_eq!(canvas.read(-1, 2, 2, 1), [0; 8]);

    let mut small = Canvas::new(2, 1);
    small.write(&[255, 0, 0, 255, 0, 0, 255, 255], 2, 0, 0, [0, 0, 2, 1]);
    let image = small.image().unwrap();
    canvas.state.smoothing = None;
    let source = Rect::new(1.0, 0.0, 2.0, 1.0);
    canvas.draw_image(image.clone(), source, Rect::new(50.0, 10.0, 70.0, 30.0));
    assert_eq!(pixel(&mut canvas, 51, 20), [0, 0, 255, 255]);
    assert_eq!(pixel(&mut canvas, 69, 20), [0, 0, 255, 255]);
    canvas.draw_image(
        image,
        Rect::new(0.0, 0.0, 2.0, 1.0),
        Rect::new(0.0, 0.0, 100.0, 50.0),
    );
    assert_eq!(pixel(&mut canvas, 20, 20), [255, 0, 0, 255]);
    assert_eq!(pixel(&mut canvas, 80, 20), [0, 0, 255, 255]);

    canvas.set_opaque();
    assert_eq!(pixel(&mut canvas, 5, 5), [0, 0, 0, 255]);
    // This is too large to have any pixels.
    let mut huge = Canvas::new(40_000, 40_000);
    huge.fill_rect(Rect::new(0.0, 0.0, 10.0, 10.0));
    assert!(huge.image().is_none());
}
