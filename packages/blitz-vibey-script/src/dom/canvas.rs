//! What `bootstrap/canvas.js` is built on: <https://html.spec.whatwg.org/#2dcontext>

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::{Rc, Weak};

use blitz_canvas::kurbo::{Affine, BezPath, Cap, Join, Point, Rect, Vec2};
use blitz_canvas::peniko::{self, Color, Fill, ImageData, ImageQuality};
use blitz_canvas::{
    Canvas, CanvasGradient, CanvasPattern, GlyphRun, GradientShape, PathBuilder, State, Style,
    parse_operation,
};
use blitz_dom::CopyStyleGetters as _;
use blitz_dom::canvas::{CanvasFont, CanvasText};
use blitz_dom::node::{ImageData as LoadedImage, SpecialElementData};
use boa_engine::object::JsObject;
use boa_engine::object::builtins::{AlignedVec, JsArray, JsArrayBuffer};
use boa_engine::{
    Context, Finalize, JsArgs, JsData, JsNativeError, JsResult, JsString, JsValue, Trace, js_string,
};
use url::Url;

use super::{
    NativeFnPtr, NodeId, dom_ctx, dom_exception, js_str, node_id_of_value, to_rust_string,
};
use crate::state::DomCtx;

/// Functions that the bootstrap script gets, in this order
pub(crate) const FUNCTIONS: &[NativeFnPtr] = &[
    create,
    resize,
    new_path,
    make_bitmap,
    decode_bitmap,
    close_bitmap,
    bitmap_size,
    encode,
    read_pixels,
    write_pixels,
    transfer,
];

/// The methods of a 2D context, with the number of arguments that they need
pub(crate) const METHODS: &[(&str, usize, NativeFnPtr)] = &[
    ("save", 0, save),
    ("restore", 0, restore),
    ("reset", 0, reset),
    ("isContextLost", 0, is_context_lost),
    ("scale", 2, scale),
    ("rotate", 1, rotate),
    ("translate", 2, translate),
    ("transform", 6, transform),
    ("setTransform", 0, set_transform),
    ("resetTransform", 0, reset_transform),
    ("beginPath", 0, begin_path),
    ("fill", 0, fill),
    ("stroke", 0, stroke),
    ("clip", 0, clip),
    ("isPointInPath", 2, is_point_in_path),
    ("isPointInStroke", 2, is_point_in_stroke),
    ("clearRect", 4, clear_rect),
    ("fillRect", 4, fill_rect),
    ("strokeRect", 4, stroke_rect),
    ("fillText", 3, fill_text),
    ("strokeText", 3, stroke_text),
    ("setLineDash", 1, set_line_dash),
    ("getLineDash", 0, get_line_dash),
    ("createLinearGradient", 4, create_linear_gradient),
    ("createRadialGradient", 6, create_radial_gradient),
    ("createConicGradient", 3, create_conic_gradient),
];

/// The methods that paths have as well
pub(crate) const PATH_METHODS: &[(&str, usize, NativeFnPtr)] = &[
    ("closePath", 0, close_path),
    ("moveTo", 2, move_to),
    ("lineTo", 2, line_to),
    ("quadraticCurveTo", 4, quad_to),
    ("bezierCurveTo", 6, curve_to),
    ("arcTo", 5, arc_to),
    ("arc", 5, arc),
    ("ellipse", 7, ellipse),
    ("rect", 4, rect),
    ("roundRect", 4, round_rect),
];

/// Methods that the bootstrap script wraps
pub(crate) const HELPERS: &[(&str, usize, NativeFnPtr)] = &[
    ("measureText", 1, measure_text),
    ("getTransform", 0, get_transform),
    ("drawImage", 3, draw_image),
    ("createPattern", 2, create_pattern),
    ("addPath", 1, add_path),
    ("addColorStop", 2, add_color_stop),
    ("setPatternTransform", 0, set_pattern_transform),
];

/// The attributes of a 2D context: name, getter, setter
pub(crate) const ATTRIBUTES: &[(&str, NativeFnPtr, NativeFnPtr)] = &[
    ("fillStyle", get_fill_style, set_fill_style),
    ("strokeStyle", get_stroke_style, set_stroke_style),
    ("globalAlpha", get_alpha, set_alpha),
    ("globalCompositeOperation", get_operation, set_operation),
    ("lineWidth", get_line_width, set_line_width),
    ("lineCap", get_line_cap, set_line_cap),
    ("lineJoin", get_line_join, set_line_join),
    ("miterLimit", get_miter_limit, set_miter_limit),
    ("lineDashOffset", get_dash_offset, set_dash_offset),
    ("shadowColor", get_shadow_color, set_shadow_color),
    ("shadowBlur", get_shadow_blur, set_shadow_blur),
    ("shadowOffsetX", get_shadow_x, set_shadow_x),
    ("shadowOffsetY", get_shadow_y, set_shadow_y),
    ("imageSmoothingEnabled", get_smoothing, set_smoothing),
    (
        "imageSmoothingQuality",
        get_smoothing_quality,
        set_smoothing_quality,
    ),
    ("font", get_font, set_font),
    ("textAlign", get_text_align, set_text_align),
    ("textBaseline", get_text_baseline, set_text_baseline),
    ("direction", get_direction, set_direction),
    ("fontKerning", get_font_kerning, set_font_kerning),
    ("fontStretch", get_font_stretch, set_font_stretch),
    ("fontVariantCaps", get_font_caps, set_font_caps),
    ("textRendering", get_text_rendering, set_text_rendering),
    ("filter", get_filter, set_filter),
    ("letterSpacing", get_letter_spacing, set_letter_spacing),
    ("wordSpacing", get_word_spacing, set_word_spacing),
];

/// What the state has besides [`State`]
#[derive(Clone)]
struct Extra {
    operation: &'static str,
    fill: JsValue,
    stroke: JsValue,
    quality: &'static str,
    font: Option<CanvasFont>,
    align: &'static str,
    baseline: &'static str,
    direction: &'static str,
    kerning: &'static str,
    stretch: &'static str,
    caps: &'static str,
    rendering: &'static str,
    letter_spacing: (f32, JsString),
    word_spacing: (f32, JsString),
}

impl Default for Extra {
    fn default() -> Self {
        Self {
            operation: "source-over",
            fill: js_string!("#000000").into(),
            stroke: js_string!("#000000").into(),
            quality: "low",
            font: None,
            align: "start",
            baseline: "alphabetic",
            direction: "inherit",
            kerning: "auto",
            stretch: "normal",
            caps: "normal",
            rendering: "auto",
            letter_spacing: (0.0, js_string!("0px")),
            word_spacing: (0.0, js_string!("0px")),
        }
    }
}

/// A canvas and what its context has
pub(crate) struct Surface {
    canvas: Canvas,
    extra: Extra,
    stack: Vec<(State, Extra)>,
    node: Option<NodeId>,
    /// Whether it shows something that scripts may not read
    is_tainted: bool,
    /// The generation that the document shows
    shown: Option<u64>,
}

/// The canvases of a document that can be seen
#[derive(Default)]
pub(crate) struct Surfaces(HashMap<NodeId, Weak<RefCell<Surface>>>);

/// The native part of a `CanvasRenderingContext2D`
#[derive(Trace, Finalize, JsData)]
struct ContextRef {
    #[unsafe_ignore_trace]
    surface: Rc<RefCell<Surface>>,
}

#[derive(Trace, Finalize, JsData)]
struct PathRef {
    #[unsafe_ignore_trace]
    path: RefCell<PathBuilder>,
}

#[derive(Trace, Finalize, JsData)]
struct GradientRef {
    #[unsafe_ignore_trace]
    gradient: CanvasGradient,
}

#[derive(Trace, Finalize, JsData)]
struct PatternRef {
    #[unsafe_ignore_trace]
    pattern: Rc<RefCell<CanvasPattern>>,
    is_tainted: bool,
}

#[derive(Trace, Finalize, JsData)]
struct BitmapRef {
    #[unsafe_ignore_trace]
    image: RefCell<Option<ImageData>>,
    is_tainted: bool,
}

fn illegal() -> JsNativeError {
    JsNativeError::typ().with_message("Illegal invocation")
}

fn surface_of(value: &JsValue) -> Option<Rc<RefCell<Surface>>> {
    let object = value.as_object()?;
    let context = object.downcast_ref::<ContextRef>()?;
    Some(Rc::clone(&context.surface))
}

/// Call `with` for the surface of the context `this`.
fn with_surface<T>(
    this: &JsValue,
    context: &mut Context,
    with: impl FnOnce(&mut Surface, &mut Context) -> JsResult<T>,
) -> JsResult<T> {
    let surface = surface_of(this).ok_or_else(illegal)?;
    let mut surface = surface.borrow_mut();
    with(&mut surface, context)
}

/// `N` numbers, or `None` if one isn't finite
fn numbers<const N: usize>(
    args: &[JsValue],
    from: usize,
    context: &mut Context,
) -> JsResult<Option<[f64; N]>> {
    let mut numbers = [0.0; N];
    for (index, number) in numbers.iter_mut().enumerate() {
        *number = args.get_or_undefined(from + index).to_number(context)?;
    }
    Ok(numbers.iter().all(|it| it.is_finite()).then_some(numbers))
}

const UNDEFINED: JsResult<JsValue> = Ok(JsValue::undefined());

// The context itself

/// `(canvas, width, height, isOpaque, prototype)`: a context. `canvas` can be `null`.
fn create(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let node = node_id_of_value(args.get_or_undefined(0));
    let width = args.get_or_undefined(1).to_u32(context)?;
    let height = args.get_or_undefined(2).to_u32(context)?;
    let mut canvas = Canvas::new(width, height);
    if args.get_or_undefined(3).to_boolean() {
        canvas.set_opaque();
    }
    let surface = Rc::new(RefCell::new(Surface {
        canvas,
        extra: Extra::default(),
        stack: Vec::new(),
        node,
        is_tainted: false,
        shown: None,
    }));
    if let Some(node) = node {
        let ctx = dom_ctx(context)?;
        let mut state = ctx.state.borrow_mut();
        state.canvases.0.insert(node, Rc::downgrade(&surface));
    }
    let prototype = args.get_or_undefined(4).as_object();
    Ok(JsObject::from_proto_and_data(prototype, ContextRef { surface }).into())
}

/// `(context, width, height)`: also resets everything
fn resize(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let width = args.get_or_undefined(1).to_u32(context)?;
    let height = args.get_or_undefined(2).to_u32(context)?;
    with_surface(args.get_or_undefined(0), context, |surface, _| {
        surface.canvas.resize(width, height);
        surface.reset();
        UNDEFINED
    })
}

impl Surface {
    fn reset(&mut self) {
        self.extra = Extra::default();
        self.stack.clear();
        self.is_tainted = false;
    }
}

fn save(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    with_surface(this, context, |surface, _| {
        let state = (surface.canvas.state.clone(), surface.extra.clone());
        surface.stack.push(state);
        UNDEFINED
    })
}

fn restore(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    with_surface(this, context, |surface, _| {
        if let Some((state, extra)) = surface.stack.pop() {
            surface.canvas.state = state;
            surface.extra = extra;
        }
        UNDEFINED
    })
}

fn reset(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    with_surface(this, context, |surface, _| {
        surface.canvas.reset();
        surface.reset();
        UNDEFINED
    })
}

fn is_context_lost(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    with_surface(this, context, |_, _| Ok(JsValue::from(false)))
}

// Transforms

/// A `DOMMatrixInit` or six numbers
fn matrix_arg(args: &[JsValue], context: &mut Context) -> JsResult<Option<Affine>> {
    let first = args.get_or_undefined(0);
    if args.len() < 2 {
        let Some(matrix) = first.as_object() else {
            return match first.is_null_or_undefined() {
                true => Ok(Some(Affine::IDENTITY)),
                false => Err(JsNativeError::typ()
                    .with_message("This isn't a matrix")
                    .into()),
            };
        };
        let mut numbers = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
        for (number, names) in numbers.iter_mut().zip([
            [js_string!("a"), js_string!("m11")],
            [js_string!("b"), js_string!("m12")],
            [js_string!("c"), js_string!("m21")],
            [js_string!("d"), js_string!("m22")],
            [js_string!("e"), js_string!("m41")],
            [js_string!("f"), js_string!("m42")],
        ]) {
            for name in names {
                let value = matrix.get(name, context)?;
                if !value.is_undefined() {
                    *number = value.to_number(context)?;
                    break;
                }
            }
        }
        let is_finite = numbers.iter().all(|it| it.is_finite());
        return Ok(is_finite.then(|| Affine::new(numbers)));
    }
    if args.len() < 6 {
        return Err(JsNativeError::typ()
            .with_message("6 arguments are required")
            .into());
    }
    Ok(numbers::<6>(args, 0, context)?.map(Affine::new))
}

fn change_transform(
    this: &JsValue,
    context: &mut Context,
    change: impl FnOnce(Affine) -> Affine,
) -> JsResult<JsValue> {
    with_surface(this, context, |surface, _| {
        let transform = &mut surface.canvas.state.transform;
        *transform = change(*transform);
        UNDEFINED
    })
}

fn scale(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let Some([x, y]) = numbers(args, 0, context)? else {
        return UNDEFINED;
    };
    change_transform(this, context, |it| it * Affine::scale_non_uniform(x, y))
}

fn rotate(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let Some([angle]) = numbers(args, 0, context)? else {
        return UNDEFINED;
    };
    change_transform(this, context, |it| it * Affine::rotate(angle))
}

fn translate(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let Some([x, y]) = numbers(args, 0, context)? else {
        return UNDEFINED;
    };
    change_transform(this, context, |it| it * Affine::translate((x, y)))
}

fn transform(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let Some(coefficients) = numbers::<6>(args, 0, context)? else {
        return UNDEFINED;
    };
    change_transform(this, context, |it| it * Affine::new(coefficients))
}

fn set_transform(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let Some(transform) = matrix_arg(args, context)? else {
        return UNDEFINED;
    };
    change_transform(this, context, |_| transform)
}

fn reset_transform(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    change_transform(this, context, |_| Affine::IDENTITY)
}

/// The six numbers of the transform
fn get_transform(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    with_surface(this, context, |surface, context| {
        let numbers = surface.canvas.state.transform.as_coeffs();
        Ok(JsArray::from_iter(numbers.map(JsValue::from), context).into())
    })
}

// Paths, of a context or a `Path2D`

/// `(path)`: the native part of a `Path2D`, a copy of another one or of a string
fn new_path(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let source = args.get_or_undefined(0);
    let path = if let Some(path) = path_of(source) {
        PathBuilder::from_path(path)
    } else if source.is_undefined() {
        PathBuilder::default()
    } else {
        let text = to_rust_string(source, context)?;
        PathBuilder::from_path(parse_path(&text))
    };
    let path = RefCell::new(path);
    Ok(JsObject::from_proto_and_data(this.as_object(), PathRef { path }).into())
}

/// The longest valid start of SVG path data
fn parse_path(text: &str) -> BezPath {
    if let Ok(path) = BezPath::from_svg(text) {
        return path;
    }
    let commands = text.char_indices();
    let commands = commands.filter(|(_, it)| it.is_ascii_alphabetic() && !matches!(it, 'e' | 'E'));
    let starts: Vec<usize> = commands.map(|(index, _)| index).collect();
    // Everything up to an error counts. Checking the end first would take long for long paths.
    let is_valid = |count: &usize| BezPath::from_svg(&text[..starts[*count]]).is_ok();
    let (mut valid, mut invalid) = (0, starts.len());
    while valid + 1 < invalid {
        let middle = (valid + invalid) / 2;
        match is_valid(&middle) {
            true => valid = middle,
            false => invalid = middle,
        }
    }
    let end = starts.get(valid).copied().unwrap_or(0);
    BezPath::from_svg(&text[..end]).unwrap_or_default()
}

fn path_of(value: &JsValue) -> Option<BezPath> {
    let object = value.as_object()?;
    let path = object.downcast_ref::<PathRef>()?;
    let path = path.path.borrow().path().clone();
    Some(path)
}

/// Add something to the path `this`, or to the current path of the context `this`.
fn with_path(this: &JsValue, add: impl FnOnce(&mut PathBuilder, Affine)) -> JsResult<JsValue> {
    let object = this.as_object().ok_or_else(illegal)?;
    if let Some(context) = object.downcast_ref::<ContextRef>() {
        let canvas = &mut context.surface.borrow_mut().canvas;
        let transform = canvas.state.transform;
        // Points can't be mapped back otherwise.
        if transform.determinant() != 0.0 {
            add(&mut canvas.path, transform);
        }
    } else if let Some(path) = object.downcast_ref::<PathRef>() {
        add(&mut path.path.borrow_mut(), Affine::IDENTITY);
    } else {
        return Err(illegal().into());
    }
    UNDEFINED
}

fn begin_path(this: &JsValue, _: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    with_path(this, |path, _| *path = PathBuilder::default())
}

fn close_path(this: &JsValue, _: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    with_path(this, |path, _| path.close())
}

fn move_to(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let Some([x, y]) = numbers(args, 0, context)? else {
        return UNDEFINED;
    };
    with_path(this, |path, transform| {
        path.move_to(Point::new(x, y), transform)
    })
}

fn line_to(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let Some([x, y]) = numbers(args, 0, context)? else {
        return UNDEFINED;
    };
    with_path(this, |path, transform| {
        path.line_to(Point::new(x, y), transform)
    })
}

fn quad_to(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let Some([a, b, x, y]) = numbers(args, 0, context)? else {
        return UNDEFINED;
    };
    with_path(this, |path, transform| {
        path.quad_to(Point::new(a, b), Point::new(x, y), transform);
    })
}

fn curve_to(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let Some([a, b, c, d, x, y]) = numbers(args, 0, context)? else {
        return UNDEFINED;
    };
    with_path(this, |path, transform| {
        path.curve_to(
            Point::new(a, b),
            Point::new(c, d),
            Point::new(x, y),
            transform,
        );
    })
}

fn negative_radius(context: &mut Context) -> boa_engine::JsError {
    dom_exception(context, "IndexSizeError", "The radius is negative")
}

fn arc_to(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let Some([a, b, x, y, radius]) = numbers(args, 0, context)? else {
        return UNDEFINED;
    };
    if radius < 0.0 {
        return Err(negative_radius(context));
    }
    with_path(this, |path, transform| {
        path.arc_to(Point::new(a, b), Point::new(x, y), radius, transform);
    })
}

fn arc(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let Some([x, y, radius, start, end]) = numbers(args, 0, context)? else {
        return UNDEFINED;
    };
    if radius < 0.0 {
        return Err(negative_radius(context));
    }
    let is_counterclockwise = args.get_or_undefined(5).to_boolean();
    with_path(this, |path, transform| {
        let (center, radii) = (Point::new(x, y), Vec2::new(radius, radius));
        path.ellipse(
            center,
            radii,
            0.0,
            start,
            end,
            is_counterclockwise,
            transform,
        );
    })
}

fn ellipse(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let Some([x, y, radius_x, radius_y, rotation, start, end]) = numbers(args, 0, context)? else {
        return UNDEFINED;
    };
    if radius_x < 0.0 || radius_y < 0.0 {
        return Err(negative_radius(context));
    }
    let is_counterclockwise = args.get_or_undefined(7).to_boolean();
    with_path(this, |path, transform| {
        let (center, radii) = (Point::new(x, y), Vec2::new(radius_x, radius_y));
        path.ellipse(
            center,
            radii,
            rotation,
            start,
            end,
            is_counterclockwise,
            transform,
        );
    })
}

fn rect_arg(args: &[JsValue], from: usize, context: &mut Context) -> JsResult<Option<Rect>> {
    let numbers = numbers(args, from, context)?;
    Ok(numbers.map(|[x, y, width, height]| Rect::new(x, y, x + width, y + height)))
}

fn rect(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let Some(rect) = rect_arg(args, 0, context)? else {
        return UNDEFINED;
    };
    with_path(this, |path, transform| path.rect(rect, transform))
}

/// A number or a `DOMPointInit`
fn radius_arg(value: &JsValue, context: &mut Context) -> JsResult<Vec2> {
    let radius = match value.as_object() {
        Some(point) => {
            let mut get = |name| {
                let value = point.get(name, context)?;
                match value.is_undefined() {
                    true => Ok(0.0),
                    false => value.to_number(context),
                }
            };
            Vec2::new(get(js_string!("x"))?, get(js_string!("y"))?)
        }
        None => {
            let radius = value.to_number(context)?;
            Vec2::new(radius, radius)
        }
    };
    if radius.is_finite() && (radius.x < 0.0 || radius.y < 0.0) {
        return Err(JsNativeError::range()
            .with_message("The radius is negative")
            .into());
    }
    Ok(radius)
}

fn round_rect(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let rect = rect_arg(args, 0, context)?;
    let value = args.get_or_undefined(4);
    let mut radii = Vec::new();
    let list = value.as_object();
    let iterator = match &list {
        Some(list) => list.get(boa_engine::JsSymbol::iterator(), context)?,
        None => JsValue::undefined(),
    };
    if let Some(list) = list.filter(|_| !iterator.is_undefined()) {
        let list = JsArray::from_object(list)?;
        for index in 0..list.length(context)? {
            let value = list.get(index, context)?;
            radii.push(radius_arg(&value, context)?);
        }
    } else if value.is_undefined() {
        radii.push(Vec2::ZERO);
    } else {
        radii.push(radius_arg(value, context)?);
    }
    let radii = match radii[..] {
        [all] => [all; 4],
        [a, b] => [a, b, a, b],
        [a, b, c] => [a, b, c, b],
        [a, b, c, d] => [a, b, c, d],
        _ => {
            return Err(JsNativeError::range()
                .with_message("There have to be 1 to 4 radii")
                .into());
        }
    };
    let Some(rect) = rect.filter(|_| radii.iter().all(|it| it.is_finite())) else {
        return UNDEFINED;
    };
    with_path(this, |path, transform| {
        path.round_rect(rect, radii, transform)
    })
}

/// `(path, transform)`, for a `Path2D`
fn add_path(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let other = path_of(args.get_or_undefined(0));
    let other = other.ok_or_else(|| JsNativeError::typ().with_message("This isn't a Path2D"))?;
    let Some(transform) = matrix_arg(args.get(1..).unwrap_or_default(), context)? else {
        return UNDEFINED;
    };
    with_path(this, |path, own| path.append(&other, own * transform))
}

/// The path and the fill rule at the start of the arguments, both of which can be missing
fn path_args(
    args: &[JsValue],
    has_path: bool,
    rule: usize,
    context: &mut Context,
) -> JsResult<(Option<BezPath>, Fill)> {
    let path = match has_path {
        true => path_of(args.get_or_undefined(0)),
        false => None,
    };
    let rule = match path {
        Some(_) => rule + 1,
        None => rule,
    };
    let rule = args.get_or_undefined(rule);
    let is_valid = path.is_some() || !args.get_or_undefined(0).is_object();
    let fill = match rule.is_undefined() {
        true => Some(Fill::NonZero),
        false => match to_rust_string(rule, context)?.as_str() {
            "nonzero" => Some(Fill::NonZero),
            "evenodd" => Some(Fill::EvenOdd),
            _ => None,
        },
    };
    match fill.filter(|_| is_valid) {
        Some(fill) => Ok((path, fill)),
        None => Err(JsNativeError::typ()
            .with_message("Invalid path or fill rule")
            .into()),
    }
}

fn fill(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let (path, rule) = path_args(args, true, 0, context)?;
    with_surface(this, context, |surface, _| {
        surface.canvas.fill(path.as_ref(), rule);
        UNDEFINED
    })
}

fn stroke(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let path = path_of(args.get_or_undefined(0));
    if !args.is_empty() && path.is_none() {
        return Err(JsNativeError::typ()
            .with_message("This isn't a Path2D")
            .into());
    }
    with_surface(this, context, |surface, _| {
        surface.canvas.stroke(path.as_ref());
        UNDEFINED
    })
}

fn clip(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let (path, rule) = path_args(args, true, 0, context)?;
    with_surface(this, context, |surface, _| {
        surface.canvas.clip(path.as_ref(), rule);
        UNDEFINED
    })
}

fn is_point_in_path(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let (path, rule) = path_args(args, true, 2, context)?;
    let point = numbers(args, usize::from(path.is_some()), context)?;
    with_surface(this, context, |surface, _| {
        let is_even_odd = rule == Fill::EvenOdd;
        let is_in_path = point.is_some_and(|[x, y]| {
            let point = Point::new(x, y);
            surface.canvas.is_in_path(path.as_ref(), point, is_even_odd)
        });
        Ok(JsValue::from(is_in_path))
    })
}

fn is_point_in_stroke(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let path = path_of(args.get_or_undefined(0));
    let point = numbers(args, usize::from(path.is_some()), context)?;
    with_surface(this, context, |surface, _| {
        let is_in_stroke = point
            .is_some_and(|[x, y]| surface.canvas.is_in_stroke(path.as_ref(), Point::new(x, y)));
        Ok(JsValue::from(is_in_stroke))
    })
}

fn clear_rect(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let Some(rect) = rect_arg(args, 0, context)? else {
        return UNDEFINED;
    };
    with_surface(this, context, |surface, _| {
        surface.canvas.clear_rect(rect);
        UNDEFINED
    })
}

fn fill_rect(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let Some(rect) = rect_arg(args, 0, context)? else {
        return UNDEFINED;
    };
    with_surface(this, context, |surface, _| {
        surface.canvas.fill_rect(rect);
        UNDEFINED
    })
}

fn stroke_rect(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let Some(rect) = rect_arg(args, 0, context)? else {
        return UNDEFINED;
    };
    with_surface(this, context, |surface, _| {
        surface.canvas.stroke_rect(rect);
        UNDEFINED
    })
}

// Styles

/// The color that `text` stands for in the canvas `node`
fn color_of(text: &str, node: Option<NodeId>, ctx: &DomCtx) -> Option<Color> {
    thread_local! {
        /// Pages use the same few colors again and again.
        static KNOWN: RefCell<HashMap<String, Color>> = RefCell::default();
    }
    let known = KNOWN.with_borrow(|known| known.get(text).copied());
    if known.is_some() {
        return known;
    }
    if text.to_ascii_lowercase().contains("currentcolor") {
        // A script may just have changed it.
        ctx.doc.borrow_mut().resolve_at_frame_time();
    }
    let color = Color::new(ctx.doc.borrow().canvas_color(node, text)?);
    // Others can depend on the element.
    let is_fixed = text.starts_with(['#', 'r', 'h']) && !text.contains("from");
    if is_fixed && text.len() < 64 {
        KNOWN.with_borrow_mut(|known| {
            if known.len() >= 1024 {
                known.clear();
            }
            known.insert(text.to_string(), color);
        });
    }
    Some(color)
}

/// <https://html.spec.whatwg.org/#serialisation-of-a-color>
fn color_to_js(color: Color) -> JsValue {
    let [red, green, blue, alpha] = color.to_rgba8().to_u8_array();
    if alpha == 255 {
        return js_str(&format!("#{red:02x}{green:02x}{blue:02x}"));
    }
    // As few digits as possible that give the same number of 255 again
    let opacity = f32::from(alpha) / 255.0;
    let short = (opacity * 100.0).round() / 100.0;
    let opacity = match (short * 255.0).round() as u8 == alpha {
        true => short,
        false => (opacity * 1000.0).round() / 1000.0,
    };
    js_str(&format!("rgba({red}, {green}, {blue}, {opacity})"))
}

fn set_style(
    this: &JsValue,
    args: &[JsValue],
    is_stroke: bool,
    context: &mut Context,
) -> JsResult<JsValue> {
    let value = args.get_or_undefined(0);
    let ctx = dom_ctx(context)?;
    let mut is_tainted = false;
    let style = match value.as_object() {
        Some(object) => {
            if let Some(gradient) = object.downcast_ref::<GradientRef>() {
                Some((Style::Gradient(gradient.gradient.clone()), value.clone()))
            } else if let Some(pattern) = object.downcast_ref::<PatternRef>() {
                is_tainted = pattern.is_tainted;
                Some((Style::Pattern(Rc::clone(&pattern.pattern)), value.clone()))
            } else {
                None
            }
        }
        None => None,
    };
    let text = match &style {
        Some(_) => String::new(),
        None => to_rust_string(value, context)?,
    };
    with_surface(this, context, |surface, _| {
        let style = style.or_else(|| {
            let color = color_of(&text, surface.node, &ctx)?;
            Some((Style::Color(color), color_to_js(color)))
        });
        let Some((style, value)) = style else {
            return UNDEFINED;
        };
        surface.is_tainted |= is_tainted;
        if is_stroke {
            surface.canvas.state.stroke = style;
            surface.extra.stroke = value;
        } else {
            surface.canvas.state.fill = style;
            surface.extra.fill = value;
        }
        UNDEFINED
    })
}

fn get_fill_style(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    with_surface(this, context, |surface, _| Ok(surface.extra.fill.clone()))
}

fn set_fill_style(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    set_style(this, args, false, context)
}

fn get_stroke_style(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    with_surface(this, context, |surface, _| Ok(surface.extra.stroke.clone()))
}

fn set_stroke_style(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    set_style(this, args, true, context)
}

/// An attribute that is a number. Values that aren't finite or not valid are ignored.
macro_rules! number_attribute {
    ($get:ident, $set:ident, $is_valid:expr, |$surface:ident| $place:expr, $type:ty) => {
        fn $get(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
            with_surface(this, context, |$surface, _| {
                // Without this, 0.1 would have other digits as a 64 bit number.
                let number = ($place).to_string().parse::<f64>().unwrap_or_default();
                Ok(JsValue::from(number))
            })
        }

        fn $set(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
            let value = args.get_or_undefined(0).to_number(context)?;
            let is_valid: fn(f64) -> bool = $is_valid;
            with_surface(this, context, |$surface, _| {
                if value.is_finite() && is_valid(value) {
                    $place = value as $type;
                }
                UNDEFINED
            })
        }
    };
}

number_attribute!(
    get_alpha,
    set_alpha,
    |it| (0.0..=1.0).contains(&it),
    |it| it.canvas.state.alpha,
    f32
);
number_attribute!(
    get_line_width,
    set_line_width,
    |it| it > 0.0,
    |it| it.canvas.state.line.width,
    f64
);
number_attribute!(
    get_miter_limit,
    set_miter_limit,
    |it| it > 0.0,
    |it| it.canvas.state.line.miter_limit,
    f64
);
number_attribute!(
    get_dash_offset,
    set_dash_offset,
    |_| true,
    |it| it.canvas.state.line.dash_offset,
    f64
);
number_attribute!(
    get_shadow_blur,
    set_shadow_blur,
    |it| it >= 0.0,
    |it| it.canvas.state.shadow.blur,
    f64
);
number_attribute!(
    get_shadow_x,
    set_shadow_x,
    |_| true,
    |it| it.canvas.state.shadow.offset.x,
    f64
);
number_attribute!(
    get_shadow_y,
    set_shadow_y,
    |_| true,
    |it| it.canvas.state.shadow.offset.y,
    f64
);

/// An attribute with one of some values
macro_rules! keyword_attribute {
    ($get:ident, $set:ident, $values:expr, |$surface:ident| $place:expr, |$value:ident| $apply:expr) => {
        fn $get(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
            with_surface(this, context, |$surface, _| Ok(js_str($place)))
        }

        fn $set(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
            let text = to_rust_string(args.get_or_undefined(0), context)?;
            with_surface(this, context, |$surface, _| {
                let values: &[&'static str] = $values;
                if let Some($value) = values.iter().copied().find(|it| *it == text) {
                    $apply;
                }
                UNDEFINED
            })
        }
    };
}

keyword_attribute!(
    get_operation,
    set_operation,
    &[
        "source-over",
        "source-in",
        "source-out",
        "source-atop",
        "destination-over",
        "destination-in",
        "destination-out",
        "destination-atop",
        "lighter",
        "copy",
        "xor",
        "multiply",
        "screen",
        "overlay",
        "darken",
        "lighten",
        "color-dodge",
        "color-burn",
        "hard-light",
        "soft-light",
        "difference",
        "exclusion",
        "hue",
        "saturation",
        "color",
        "luminosity",
    ],
    |it| it.extra.operation,
    |value| {
        it.extra.operation = value;
        it.canvas.state.operation = parse_operation(value).unwrap_or_default();
    }
);
keyword_attribute!(
    get_line_cap,
    set_line_cap,
    &["butt", "round", "square"],
    |it| match it.canvas.state.line.start_cap {
        Cap::Butt => "butt",
        Cap::Round => "round",
        Cap::Square => "square",
    },
    |value| {
        let cap = match value {
            "round" => Cap::Round,
            "square" => Cap::Square,
            _ => Cap::Butt,
        };
        it.canvas.state.line.start_cap = cap;
        it.canvas.state.line.end_cap = cap;
    }
);
keyword_attribute!(
    get_line_join,
    set_line_join,
    &["miter", "round", "bevel"],
    |it| match it.canvas.state.line.join {
        Join::Miter => "miter",
        Join::Round => "round",
        Join::Bevel => "bevel",
    },
    |value| {
        it.canvas.state.line.join = match value {
            "round" => Join::Round,
            "bevel" => Join::Bevel,
            _ => Join::Miter,
        };
    }
);
keyword_attribute!(
    get_smoothing_quality,
    set_smoothing_quality,
    &["low", "medium", "high"],
    |it| it.extra.quality,
    |value| {
        it.extra.quality = value;
        if let Some(quality) = &mut it.canvas.state.smoothing {
            *quality = smoothing(value);
        }
    }
);
keyword_attribute!(
    get_text_align,
    set_text_align,
    &["start", "end", "left", "right", "center"],
    |it| it.extra.align,
    |value| it.extra.align = value
);
keyword_attribute!(
    get_text_baseline,
    set_text_baseline,
    &[
        "alphabetic",
        "top",
        "hanging",
        "middle",
        "ideographic",
        "bottom"
    ],
    |it| it.extra.baseline,
    |value| it.extra.baseline = value
);
keyword_attribute!(
    get_direction,
    set_direction,
    &["inherit", "ltr", "rtl"],
    |it| it.extra.direction,
    |value| it.extra.direction = value
);

// These are only remembered at the moment.
keyword_attribute!(
    get_font_kerning,
    set_font_kerning,
    &["auto", "normal", "none"],
    |it| it.extra.kerning,
    |value| it.extra.kerning = value
);
keyword_attribute!(
    get_font_stretch,
    set_font_stretch,
    &[
        "normal",
        "ultra-condensed",
        "extra-condensed",
        "condensed",
        "semi-condensed",
        "semi-expanded",
        "expanded",
        "extra-expanded",
        "ultra-expanded",
    ],
    |it| it.extra.stretch,
    |value| it.extra.stretch = value
);
keyword_attribute!(
    get_font_caps,
    set_font_caps,
    &[
        "normal",
        "small-caps",
        "all-small-caps",
        "petite-caps",
        "all-petite-caps",
        "unicase",
        "titling-caps",
    ],
    |it| it.extra.caps,
    |value| it.extra.caps = value
);
keyword_attribute!(
    get_text_rendering,
    set_text_rendering,
    &[
        "auto",
        "optimizeSpeed",
        "optimizeLegibility",
        "geometricPrecision"
    ],
    |it| it.extra.rendering,
    |value| it.extra.rendering = value
);

/// Pages can tell that there are no filters.
fn get_filter(_: &JsValue, _: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    Ok(js_str("none"))
}

fn set_filter(_: &JsValue, _: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    UNDEFINED
}

/// `high` blurs less than the default when an image gets larger.
fn smoothing(quality: &str) -> ImageQuality {
    match quality {
        "high" => ImageQuality::High,
        _ => ImageQuality::Medium,
    }
}

fn get_smoothing(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    with_surface(this, context, |surface, _| {
        Ok(JsValue::from(surface.canvas.state.smoothing.is_some()))
    })
}

fn set_smoothing(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let is_smooth = args.get_or_undefined(0).to_boolean();
    with_surface(this, context, |surface, _| {
        let quality = smoothing(surface.extra.quality);
        surface.canvas.state.smoothing = is_smooth.then_some(quality);
        UNDEFINED
    })
}

fn get_shadow_color(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    with_surface(this, context, |surface, _| {
        Ok(color_to_js(surface.canvas.state.shadow.color))
    })
}

fn set_shadow_color(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let text = to_rust_string(args.get_or_undefined(0), context)?;
    let ctx = dom_ctx(context)?;
    with_surface(this, context, |surface, _| {
        if let Some(color) = color_of(&text, surface.node, &ctx) {
            surface.canvas.state.shadow.color = color;
        }
        UNDEFINED
    })
}

fn set_line_dash(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let list = args.get_or_undefined(0).to_object(context)?;
    let length = list
        .get(js_string!("length"), context)?
        .to_length(context)?;
    let mut dashes = Vec::new();
    for index in 0..length.min(100_000) {
        let dash = list.get(index, context)?.to_number(context)?;
        if !dash.is_finite() || dash < 0.0 {
            return UNDEFINED;
        }
        dashes.push(dash);
    }
    if dashes.len() % 2 == 1 {
        dashes.extend_from_within(..);
    }
    with_surface(this, context, |surface, _| {
        surface.canvas.state.line.dash_pattern = dashes.into_iter().collect();
        UNDEFINED
    })
}

fn get_line_dash(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    with_surface(this, context, |surface, context| {
        let dashes = surface.canvas.state.line.dash_pattern.iter();
        let dashes: Vec<JsValue> = dashes.map(|dash| JsValue::from(*dash)).collect();
        Ok(JsArray::from_iter(dashes, context).into())
    })
}

// Gradients and patterns, whose prototypes the bootstrap script sets

fn new_gradient(shape: GradientShape) -> JsResult<JsValue> {
    let gradient = CanvasGradient::new(shape);
    Ok(JsObject::from_proto_and_data(None, GradientRef { gradient }).into())
}

fn finite<const N: usize>(args: &[JsValue], context: &mut Context) -> JsResult<[f64; N]> {
    numbers(args, 0, context)?.ok_or_else(|| {
        JsNativeError::typ()
            .with_message("The numbers have to be finite")
            .into()
    })
}

fn create_linear_gradient(
    _: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let [a, b, c, d] = finite(args, context)?;
    new_gradient(GradientShape::Linear(Point::new(a, b), Point::new(c, d)))
}

fn create_radial_gradient(
    _: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let [a, b, r, c, d, s] = finite(args, context)?;
    if r < 0.0 || s < 0.0 {
        return Err(negative_radius(context));
    }
    let (start, end) = (Point::new(a, b), Point::new(c, d));
    new_gradient(GradientShape::Radial(start, r, end, s))
}

fn create_conic_gradient(
    _: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let [angle, x, y] = finite(args, context)?;
    new_gradient(GradientShape::Conic(Point::new(x, y), angle))
}

/// `(offset, color)`, for a gradient
fn add_color_stop(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let [offset] = finite(args, context)?;
    let text = to_rust_string(args.get_or_undefined(1), context)?;
    if !(0.0..=1.0).contains(&offset) {
        let message = "The offset has to be between 0 and 1";
        return Err(dom_exception(context, "IndexSizeError", message));
    }
    let ctx = dom_ctx(context)?;
    let Some(color) = color_of(&text, None, &ctx) else {
        let message = format!("\"{text}\" is not a color");
        return Err(dom_exception(context, "SyntaxError", &message));
    };
    let object = this.as_object().ok_or_else(illegal)?;
    let gradient = object.downcast_ref::<GradientRef>().ok_or_else(illegal)?;
    gradient.gradient.add_stop(offset as f32, color);
    UNDEFINED
}

/// `(image, repetition)`: a pattern, or `null` if the image isn't there yet
fn create_pattern(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let repetition = args.get_or_undefined(1);
    let text = match repetition.is_null() {
        true => String::new(),
        false => to_rust_string(repetition, context)?,
    };
    let (repeats_x, repeats_y) = match text.as_str() {
        "" | "repeat" => (true, true),
        "repeat-x" => (true, false),
        "repeat-y" => (false, true),
        "no-repeat" => (false, false),
        _ => {
            let message = "Invalid repetition";
            return Err(dom_exception(context, "SyntaxError", message));
        }
    };
    let Some(source) = source_image(args.get_or_undefined(0), context)? else {
        return Ok(JsValue::null());
    };
    let pattern = Rc::new(RefCell::new(CanvasPattern {
        image: source.image,
        repeats_x,
        repeats_y,
        transform: Affine::IDENTITY,
    }));
    let is_tainted = source.is_tainted;
    let pattern = PatternRef {
        pattern,
        is_tainted,
    };
    Ok(JsObject::from_proto_and_data(None, pattern).into())
}

fn set_pattern_transform(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let transform = matrix_arg(args.get(..1).unwrap_or_default(), context)?;
    let object = this.as_object().ok_or_else(illegal)?;
    let pattern = object.downcast_ref::<PatternRef>().ok_or_else(illegal)?;
    if let Some(transform) = transform {
        pattern.pattern.borrow_mut().transform = transform;
    }
    UNDEFINED
}

// Images

struct SourceImage {
    image: ImageData,
    /// Its size in CSS pixels
    size: (f64, f64),
    is_tainted: bool,
}

impl DomCtx {
    /// Whether scripts of the document may see what is at `url`
    fn may_read_image(&self, url: Option<&str>) -> bool {
        let Some(url) = url.and_then(|url| Url::parse(url).ok()) else {
            return false;
        };
        match url.scheme() {
            "data" => true,
            "file" => self.frame.may_read_files,
            _ => self.frame.origin.is_tuple() && url.origin() == self.frame.origin,
        }
    }
}

/// The pixels of an image, a canvas or a bitmap, or `None` if there are none yet
fn source_image(value: &JsValue, context: &mut Context) -> JsResult<Option<SourceImage>> {
    let of_size = |image: ImageData, is_tainted| {
        let size = (f64::from(image.width), f64::from(image.height));
        SourceImage {
            image,
            size,
            is_tainted,
        }
    };
    let detached = "The image has no pixels";
    if let Some(surface) = surface_of(value) {
        let mut surface = surface.borrow_mut();
        let is_tainted = surface.is_tainted;
        return match surface.canvas.image() {
            Some(image) => Ok(Some(of_size(image, is_tainted))),
            None => {
                drop(surface);
                Err(dom_exception(context, "InvalidStateError", detached))
            }
        };
    }
    let object = value.as_object();
    if let Some(bitmap) = object
        .as_ref()
        .and_then(|it| it.downcast_ref::<BitmapRef>())
    {
        let image = bitmap.image.borrow().clone();
        return match image {
            Some(image) => Ok(Some(of_size(image, bitmap.is_tainted))),
            None => Err(dom_exception(context, "InvalidStateError", detached)),
        };
    }
    let node_id = node_id_of_value(value)
        .ok_or_else(|| JsNativeError::typ().with_message("This isn't an image"))?;
    let ctx = dom_ctx(context)?;
    // An own canvas can have changed since it was shown last.
    let surface = ctx
        .state
        .borrow()
        .canvases
        .0
        .get(&node_id)
        .and_then(Weak::upgrade);
    if let Some(surface) = surface {
        let mut surface = surface.borrow_mut();
        let is_tainted = surface.is_tainted;
        let image = surface.canvas.image();
        return match image {
            Some(image) => Ok(Some(of_size(image, is_tainted))),
            None => {
                drop(surface);
                Err(dom_exception(context, "InvalidStateError", detached))
            }
        };
    }
    let doc = ctx.doc.borrow();
    let element = doc.get_node(node_id).and_then(|node| node.element_data());
    let Some(element) = element else {
        return Err(JsNativeError::typ()
            .with_message("This isn't an image")
            .into());
    };
    let SpecialElementData::Image(image) = &element.special_data else {
        if element.name.local != blitz_dom::local_name!("canvas") {
            return Ok(None);
        }
        // Nothing has been drawn to it.
        let size = |name, default| {
            let value = element.attr(name);
            value.map_or(default, |value| {
                blitz_dom::util::parse_dimension(value, default)
            })
        };
        let width = size(blitz_dom::local_name!("width"), 300);
        let height = size(blitz_dom::local_name!("height"), 150);
        drop(doc);
        return match Canvas::new(width, height).image() {
            Some(image) => Ok(Some(of_size(image, false))),
            None => Err(dom_exception(context, "InvalidStateError", detached)),
        };
    };
    match &**image {
        LoadedImage::Raster(image) => {
            let density = f64::from(image.density);
            let size = (
                f64::from(image.width) / density,
                f64::from(image.height) / density,
            );
            Ok(Some(SourceImage {
                image: ImageData {
                    data: image.current_frame(),
                    format: peniko::ImageFormat::Rgba8,
                    alpha_type: match image.is_premultiplied {
                        true => peniko::ImageAlphaType::AlphaPremultiplied,
                        false => peniko::ImageAlphaType::Alpha,
                    },
                    width: image.width,
                    height: image.height,
                },
                size,
                is_tainted: !ctx.may_read_image(image.source.as_deref()),
            }))
        }
        LoadedImage::Svg(image) => {
            let (_, width, height, _) = doc.image_state(node_id);
            let size = (f64::from(width), f64::from(height));
            let is_tainted = !ctx.may_read_image(image.source.as_deref());
            let image = blitz_canvas::draw_svg(&image.tree, width, height);
            Ok(image.map(|image| SourceImage {
                image,
                size,
                is_tainted,
            }))
        }
        LoadedImage::None => Ok(None),
    }
}

/// `(image, x, y, [width, height])` or `(image, source rectangle, target rectangle)`
fn draw_image(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let count = args.len();
    let numbers = match count {
        3 => numbers::<2>(args, 1, context)?.map(|it| it.to_vec()),
        5 => numbers::<4>(args, 1, context)?.map(|it| it.to_vec()),
        9 => numbers::<8>(args, 1, context)?.map(|it| it.to_vec()),
        _ => {
            return Err(JsNativeError::typ()
                .with_message("drawImage has 3, 5 or 9 arguments")
                .into());
        }
    };
    let Some(source) = source_image(args.get_or_undefined(0), context)? else {
        return UNDEFINED;
    };
    let Some(numbers) = numbers else {
        return UNDEFINED;
    };
    let (width, height) = source.size;
    let all = Rect::new(0.0, 0.0, width, height);
    let at = |x: f64, y: f64, width: f64, height: f64| Rect::new(x, y, x + width, y + height);
    let (from, to) = match numbers[..] {
        [x, y] => (all, at(x, y, width, height)),
        [x, y, width, height] => (all, at(x, y, width, height)),
        [a, b, c, d, x, y, width, height] => (at(a, b, c, d), at(x, y, width, height)),
        _ => return UNDEFINED,
    };
    if from.is_zero_area() || to.is_zero_area() {
        return UNDEFINED;
    }
    // From CSS pixels to those of the image
    let scale_x = f64::from(source.image.width) / width;
    let scale_y = f64::from(source.image.height) / height;
    let from = Rect::new(
        from.x0 * scale_x,
        from.y0 * scale_y,
        from.x1 * scale_x,
        from.y1 * scale_y,
    );
    // A negative size only moves the corner that it is measured from.
    let (from, to) = (from.abs(), to.abs());
    with_surface(this, context, |surface, _| {
        surface.is_tainted |= source.is_tainted;
        surface.canvas.draw_image(source.image, from, to);
        UNDEFINED
    })
}

/// `(image, [x, y, width, height])`: a bitmap, or `null` if the image isn't there
fn make_bitmap(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let Some(source) = source_image(args.get_or_undefined(0), context)? else {
        return Ok(JsValue::null());
    };
    let mut image = source.image;
    if args.len() > 1 {
        let [x, y, width, height] = finite(&args[1..], context)?;
        let (width, height) = (width.abs() as u32, height.abs() as u32);
        let mut canvas = Canvas::new(width, height);
        let all = Rect::new(0.0, 0.0, f64::from(image.width), f64::from(image.height));
        canvas.draw_image(image, all, all - Vec2::new(x, y));
        let Some(part) = canvas.image() else {
            return Ok(JsValue::null());
        };
        image = part;
    }
    Ok(new_bitmap(image, source.is_tainted))
}

fn new_bitmap(image: ImageData, is_tainted: bool) -> JsValue {
    let image = RefCell::new(Some(image));
    JsObject::from_proto_and_data(None, BitmapRef { image, is_tainted }).into()
}

/// `(buffer, width, height)`: a bitmap of the pixels, or of an image file without a size. `null`
/// if that isn't valid.
fn decode_bitmap(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let buffer = JsArrayBuffer::from_object(args.get_or_undefined(0).to_object(context)?)?;
    let bytes = buffer.to_vec().unwrap_or_default();
    let image = if args.len() > 1 {
        let width = args.get_or_undefined(1).to_u32(context)?;
        let height = args.get_or_undefined(2).to_u32(context)?;
        Some((width, height, bytes.into()))
    } else {
        let image = blitz_dom::canvas::decode_image(&bytes);
        image.map(|image| (image.width, image.height, image.data))
    };
    Ok(image.map_or(JsValue::null(), |(width, height, data)| {
        let image = ImageData {
            data,
            format: peniko::ImageFormat::Rgba8,
            alpha_type: peniko::ImageAlphaType::Alpha,
            width,
            height,
        };
        new_bitmap(image, false)
    }))
}

fn close_bitmap(_: &JsValue, args: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    let object = args.get_or_undefined(0).as_object();
    let bitmap = object
        .as_ref()
        .and_then(|it| it.downcast_ref::<BitmapRef>());
    if let Some(bitmap) = bitmap {
        *bitmap.image.borrow_mut() = None;
    }
    UNDEFINED
}

/// `(bitmap)`: `[width, height]`
fn bitmap_size(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let object = args.get_or_undefined(0).as_object();
    let bitmap = object
        .as_ref()
        .and_then(|it| it.downcast_ref::<BitmapRef>());
    let size = bitmap.and_then(|bitmap| {
        let image = bitmap.image.borrow();
        image.as_ref().map(|image| [image.width, image.height])
    });
    let size = size.unwrap_or_default().map(JsValue::from);
    Ok(JsArray::from_iter(size, context).into())
}

/// `(context)`: a bitmap of what has been drawn, which is removed from the context
fn transfer(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    with_surface(args.get_or_undefined(0), context, |surface, _| {
        let image = surface.canvas.image();
        let is_tainted = surface.is_tainted;
        surface.canvas.erase();
        Ok(image.map_or(JsValue::null(), |image| new_bitmap(image, is_tainted)))
    })
}

fn check_readable(surface: &Surface, context: &mut Context) -> JsResult<()> {
    if surface.is_tainted {
        let message = "The canvas has something of another origin";
        return Err(dom_exception(context, "SecurityError", message));
    }
    Ok(())
}

/// `(context, x, y, width, height)`: a buffer of RGBA
fn read_pixels(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let x = args.get_or_undefined(1).to_i32(context)?;
    let y = args.get_or_undefined(2).to_i32(context)?;
    let width = args.get_or_undefined(3).to_u32(context)?;
    let height = args.get_or_undefined(4).to_u32(context)?;
    with_surface(args.get_or_undefined(0), context, |surface, context| {
        check_readable(surface, context)?;
        let pixels = surface.canvas.read(x, y, width, height);
        let pixels = AlignedVec::from_slice(0, &pixels);
        Ok(JsArrayBuffer::from_byte_block(pixels, context)?.into())
    })
}

/// `(context, buffer, offset, width, x, y, partX, partY, partWidth, partHeight)`
fn write_pixels(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let buffer = JsArrayBuffer::from_object(args.get_or_undefined(1).to_object(context)?)?;
    let offset = args.get_or_undefined(2).to_u32(context)? as usize;
    let width = args.get_or_undefined(3).to_u32(context)?;
    let mut numbers = [0; 6];
    for (index, number) in numbers.iter_mut().enumerate() {
        *number = args.get_or_undefined(4 + index).to_i32(context)?;
    }
    let [x, y, part @ ..] = numbers;
    with_surface(args.get_or_undefined(0), context, |surface, _| {
        if let Some(data) = buffer.data() {
            let data = data.get(offset..).unwrap_or_default();
            surface.canvas.write(data, width, x, y, part);
        }
        UNDEFINED
    })
}

/// `(context, type, quality)`: `[type, buffer]`, or `null` if there are no pixels
fn encode(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let content_type = to_rust_string(args.get_or_undefined(1), context)?;
    let quality = args.get_or_undefined(2).as_number();
    with_surface(args.get_or_undefined(0), context, |surface, context| {
        check_readable(surface, context)?;
        let (width, height) = (surface.canvas.width(), surface.canvas.height());
        if !surface.canvas.has_pixels() {
            return Ok(JsValue::null());
        }
        let pixels = surface.canvas.read(0, 0, width, height);
        let (content_type, data) = match content_type.to_ascii_lowercase().as_str() {
            "image/jpeg" => {
                let quality = quality
                    .filter(|it| (0.0..=1.0).contains(it))
                    .unwrap_or(0.92);
                let data = blitz_canvas::encode_jpeg(&pixels, width, height, quality);
                ("image/jpeg", data)
            }
            _ => (
                "image/png",
                blitz_canvas::encode_png(&pixels, width, height),
            ),
        };
        let Some(data) = data else {
            return Ok(JsValue::null());
        };
        let data = AlignedVec::from_slice(0, &data);
        let data = JsArrayBuffer::from_byte_block(data, context)?;
        let result = [js_str(content_type), data.into()];
        Ok(JsArray::from_iter(result, context).into())
    })
}

// Text

const DEFAULT_FONT: &str = "10px sans-serif";

impl Surface {
    fn font(&self, ctx: &DomCtx) -> Option<CanvasFont> {
        let mut font = match &self.extra.font {
            Some(font) => font.clone(),
            None => ctx.doc.borrow().canvas_font(None, DEFAULT_FONT)?,
        };
        font.letter_spacing = self.extra.letter_spacing.0;
        font.word_spacing = self.extra.word_spacing.0;
        font.is_rtl = match self.extra.direction {
            "rtl" => true,
            "ltr" => false,
            _ => self.node.is_some_and(|id| {
                let doc = ctx.doc.borrow();
                let style = doc.get_node(id).and_then(|node| node.primary_styles());
                style.is_some_and(|style| {
                    style.clone_direction() == style::computed_values::direction::T::Rtl
                })
            }),
        };
        Some(font)
    }

    /// How far left of the given position the text starts, and how far below its baseline is
    fn text_offset(&self, font: &CanvasFont, text: &CanvasText) -> (f32, f32) {
        let x = match (self.extra.align, font.is_rtl) {
            ("center", _) => text.width / 2.0,
            ("right", _) | ("end", false) | ("start", true) => text.width,
            _ => 0.0,
        };
        let y = match self.extra.baseline {
            "top" => text.ascent,
            "hanging" => text.ascent * 0.8,
            "middle" => (text.ascent - text.descent) / 2.0,
            "bottom" | "ideographic" => -text.descent,
            _ => 0.0,
        };
        (x, y)
    }
}

fn draw_text(
    this: &JsValue,
    args: &[JsValue],
    is_stroke: bool,
    context: &mut Context,
) -> JsResult<JsValue> {
    let text = to_rust_string(args.get_or_undefined(0), context)?;
    let position = numbers::<2>(args, 1, context)?;
    let max_width = match args.get_or_undefined(3) {
        width if width.is_undefined() => None,
        width => Some(width.to_number(context)?),
    };
    let ctx = dom_ctx(context)?;
    with_surface(this, context, |surface, _| {
        let Some([x, y]) = position else {
            return UNDEFINED;
        };
        if max_width.is_some_and(|it| it.is_nan() || it <= 0.0) {
            return UNDEFINED;
        }
        let Some(font) = surface.font(&ctx) else {
            return UNDEFINED;
        };
        let text = ctx.doc.borrow_mut().canvas_text(&font, &text);
        let Some([left, top, right, bottom]) = text.ink else {
            return UNDEFINED;
        };
        let (left_offset, baseline) = surface.text_offset(&font, &text);
        let width = f64::from(text.width);
        let squeeze = max_width.map_or(1.0, |max| if width > max { max / width } else { 1.0 });
        let placement = Affine::translate((x, y + f64::from(baseline)))
            * Affine::scale_non_uniform(squeeze, 1.0)
            * Affine::translate((-f64::from(left_offset), 0.0));
        let runs: Vec<GlyphRun> = text
            .runs
            .into_iter()
            .map(|run| GlyphRun {
                font: run.font,
                size: run.size,
                coords: run.coords,
                skew: run
                    .skew
                    .map(|angle| Affine::skew(-f64::from(angle).to_radians().tan(), 0.0)),
                embolden: Vec2::ZERO,
                glyphs: run
                    .glyphs
                    .into_iter()
                    .map(|(id, x, y)| blitz_canvas::Glyph { id, x, y })
                    .collect(),
            })
            .collect();
        let bounds = [left, -top, right, bottom].map(f64::from);
        // Slanted and hinted glyphs can reach a bit further.
        let margin = f64::from(text.ascent) / 2.0;
        let bounds = Rect::new(bounds[0], bounds[1], bounds[2], bounds[3]).inflate(margin, margin);
        surface
            .canvas
            .draw_glyphs(&runs, placement, bounds, is_stroke);
        UNDEFINED
    })
}

fn fill_text(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    draw_text(this, args, false, context)
}

fn stroke_text(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    draw_text(this, args, true, context)
}

/// `(text)`: the numbers of a `TextMetrics`
fn measure_text(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let text = to_rust_string(args.get_or_undefined(0), context)?;
    let ctx = dom_ctx(context)?;
    with_surface(this, context, |surface, context| {
        let Some(font) = surface.font(&ctx) else {
            return Ok(JsArray::new(context)?.into());
        };
        let text = ctx.doc.borrow_mut().canvas_text(&font, &text);
        let (left_offset, below) = surface.text_offset(&font, &text);
        let [left, top, right, bottom] = text.ink.unwrap_or_default();
        let has_ink = text.ink.is_some();
        let relative = |value: f32| if has_ink { value } else { 0.0 };
        let numbers = [
            text.width,
            relative(left_offset - left),
            relative(right - left_offset),
            text.ascent - below,
            text.descent + below,
            relative(top - below),
            relative(bottom + below),
            text.ascent - below,
            text.descent + below,
            text.ascent * 0.8 - below,
            -below,
            -text.descent - below,
        ];
        let numbers = numbers.map(|it| JsValue::from(f64::from(it)));
        Ok(JsArray::from_iter(numbers, context).into())
    })
}

fn get_font(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    with_surface(this, context, |surface, _| {
        Ok(match &surface.extra.font {
            Some(font) => js_str(&font.css),
            None => js_str(DEFAULT_FONT),
        })
    })
}

fn set_font(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let text = to_rust_string(args.get_or_undefined(0), context)?;
    let ctx = dom_ctx(context)?;
    with_surface(this, context, |surface, _| {
        // Many pages set the same font again and again.
        let is_same = |font: &CanvasFont| *font.css == *text && !text.contains("em");
        if !surface.extra.font.as_ref().is_some_and(is_same) {
            let font = ctx.doc.borrow().canvas_font(surface.node, &text);
            if font.is_some() {
                surface.extra.font = font;
            }
        }
        UNDEFINED
    })
}

/// A length in pixels or relative to the font, like `2px`, and how it is written
fn parse_spacing(text: &str) -> Option<(f32, JsString)> {
    let text = text.trim();
    let split = text.find(|it: char| it.is_ascii_alphabetic())?;
    let (number, unit) = text.split_at(split);
    let number: f32 = number.trim_end().parse().ok()?;
    let scale = match unit.to_ascii_lowercase().as_str() {
        "px" => 1.0,
        "pt" => 4.0 / 3.0,
        "em" | "rem" => 10.0,
        _ => return None,
    };
    let text = format!("{number}{}", unit.to_ascii_lowercase());
    Some((number * scale, JsString::from(text.as_str())))
}

fn get_letter_spacing(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    with_surface(this, context, |surface, _| {
        Ok(surface.extra.letter_spacing.1.clone().into())
    })
}

fn set_letter_spacing(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let text = to_rust_string(args.get_or_undefined(0), context)?;
    with_surface(this, context, |surface, _| {
        if let Some(spacing) = parse_spacing(&text) {
            surface.extra.letter_spacing = spacing;
        }
        UNDEFINED
    })
}

fn get_word_spacing(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    with_surface(this, context, |surface, _| {
        Ok(surface.extra.word_spacing.1.clone().into())
    })
}

fn set_word_spacing(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let text = to_rust_string(args.get_or_undefined(0), context)?;
    with_surface(this, context, |surface, _| {
        if let Some(spacing) = parse_spacing(&text) {
            surface.extra.word_spacing = spacing;
        }
        UNDEFINED
    })
}

impl DomCtx {
    /// Let the document show what scripts have drawn since the last time.
    pub fn show_canvases(&self) {
        let surfaces: Vec<_> = {
            let mut state = self.state.borrow_mut();
            let canvases = &mut state.canvases.0;
            if canvases.is_empty() {
                return;
            }
            canvases.retain(|_, surface| surface.strong_count() > 0);
            canvases.iter().map(|(id, it)| (*id, it.clone())).collect()
        };
        for (node_id, surface) in surfaces {
            let Some(surface) = surface.upgrade() else {
                continue;
            };
            let mut surface = surface.borrow_mut();
            let generation = surface.canvas.generation();
            let is_shown = |node: &blitz_dom::Node| node.flags.is_in_document();
            let mut doc = self.doc.borrow_mut();
            if surface.shown == Some(generation) || !doc.get_node(node_id).is_some_and(is_shown) {
                continue;
            }
            surface.shown = Some(generation);
            if let Some(image) = surface.canvas.image() {
                doc.set_canvas_image(node_id, image.width, image.height, image.data);
            }
        }
    }
}
