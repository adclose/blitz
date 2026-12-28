//! Drawing to `<canvas>` elements

use std::sync::Arc;
use std::time::Duration;

use blitz_dom::node::{ImageData, SpecialElementData};
use blitz_dom::{Document, DocumentConfig};
use blitz_traits::net::{Bytes, NetHandler, NetProvider, Request};
use blitz_vibey_script::ScriptDocument;

/// Has an image with a red pixel at every URL
struct Images;

/// The smallest PNG file with one red pixel
const RED_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8DwHwAFBQIAX8jx0gAAAABJRU5ErkJggg==";

impl NetProvider for Images {
    fn fetch(&self, _: usize, request: Request, handler: Box<dyn NetHandler>) {
        let url = request.url.to_string();
        let data = match url.split_once(";base64,") {
            Some((_, data)) => data.to_string(),
            None => RED_PNG.to_string(),
        };
        let data = data_url::forgiving_base64::decode_to_vec(data.as_bytes()).unwrap();
        // A redirect to another site
        let url = match url.contains("moved") {
            true => "http://other.test/red.png".to_string(),
            false => url,
        };
        handler.bytes(url, Bytes::from(data));
    }
}

fn load(html: &str) -> ScriptDocument {
    let html = html.replace(
        "<script>",
        "<script>
        const log = (...values) => __blitz_send_message(values.map((it) => typeof it === 'string' ? it : JSON.stringify(it)).join(' '));
        const failure = (run) => { try { run(); return 'none'; } catch (error) { return error.name; } };
        const pixel = (ctx, x, y) => [...ctx.getImageData(x, y, 1, 1).data];
        ",
    );
    let config = DocumentConfig {
        base_url: Some("http://example.test/dir/page.html".into()),
        net_provider: Some(Arc::new(Images)),
        ..Default::default()
    };
    let mut doc = ScriptDocument::from_html(&html, config);
    doc.execute_scripts();
    for _ in 0..10 {
        doc.inner_mut().resolve_at_frame_time();
        doc.poll(None);
        std::thread::sleep(Duration::from_millis(1));
    }
    let errors = doc.take_js_errors();
    assert!(errors.is_empty(), "{errors:?}");
    doc
}

fn run(html: &str) -> Vec<String> {
    load(html).take_messages()
}

/// What the document shows in the canvas: its size and the pixel at the start
fn shown(doc: &ScriptDocument, selector: &str) -> Option<(u32, u32, [u8; 4])> {
    let doc = doc.inner();
    let node_id = doc.query_selector(selector).unwrap().unwrap();
    let element = doc.get_node(node_id)?.element_data()?;
    let SpecialElementData::Image(image) = &element.special_data else {
        return None;
    };
    let ImageData::Raster(image) = &**image else {
        return None;
    };
    let pixel = image.data.as_ref()[..4].try_into().unwrap();
    Some((image.width, image.height, pixel))
}

#[test]
fn canvases_are_shown() {
    let doc = load(
        r#"
        <canvas id="a" width="40" height="30"></canvas><canvas id="b"></canvas><canvas id="c"></canvas>
        <script>
            const ctx = a.getContext("2d");
            log(ctx === a.getContext("2d"), a.getContext("webgl"), ctx.canvas === a, ctx instanceof CanvasRenderingContext2D);
            ctx.fillStyle = "blue";
            ctx.fillRect(0, 0, 10, 10);
            log(b.width, b.height, String(ctx));
            const other = b.getContext("2d");
            other.fillRect(0, 0, 10, 10);
            // This also clears it.
            b.width = 20;
            log(pixel(other, 0, 0), b.height);
            other.fillStyle = "red";
            other.fillRect(0, 0, 10, 10);
            requestAnimationFrame(() => { ctx.fillStyle = "lime"; ctx.fillRect(0, 0, 5, 5); });
        </script>"#,
    );
    let mut doc = doc;
    assert_eq!(
        doc.take_messages(),
        [
            "true null true true",
            "300 150 [object CanvasRenderingContext2D]",
            "[0,0,0,0] 150",
        ]
    );
    assert_eq!(shown(&doc, "#a"), Some((40, 30, [0, 255, 0, 255])));
    assert_eq!(shown(&doc, "#b"), Some((20, 150, [255, 0, 0, 255])));
    assert_eq!(shown(&doc, "#c"), None);
}

#[test]
fn states_and_styles() {
    let messages = run(r##"
        <canvas id="canvas"></canvas>
        <script>
            const ctx = canvas.getContext("2d");
            log(ctx.fillStyle, ctx.lineWidth, ctx.font, ctx.globalAlpha, ctx.textAlign, ctx.miterLimit, ctx.lineCap);
            ctx.fillStyle = "rgba(255, 0, 0, 0.5)";
            ctx.strokeStyle = "nonsense";
            ctx.lineWidth = -1;
            ctx.globalAlpha = 0.1;
            ctx.font = "italic bold 20px/2 Arial, 'Noto Sans'";
            ctx.save();
            ctx.font = "nonsense";
            ctx.fillStyle = "HotPink";
            ctx.lineCap = "round";
            ctx.lineCap = "ROUND";
            ctx.translate(10, 20);
            ctx.scale(2, 3);
            const { a, b, c, d, e, f } = ctx.getTransform();
            log(ctx.fillStyle, ctx.strokeStyle, ctx.lineWidth, ctx.globalAlpha, ctx.font, ctx.lineCap, [a, b, c, d, e, f]);
            ctx.restore();
            ctx.restore();
            log(ctx.fillStyle, ctx.lineCap, ctx.getTransform().isIdentity);
            ctx.setLineDash([1, 2, 3]);
            log(ctx.getLineDash(), failure(() => ctx.fillRect(1)), failure(() => ctx.arc(0, 0, -1, 0, 1)),
                failure(() => new CanvasGradient()));
            ctx.setTransform(new DOMMatrix([1, 0, 0, 1, 5, 6]));
            log(ctx.getTransform().e, ctx.getContextAttributes().alpha);
            const gradient = ctx.createLinearGradient(0, 0, 100, 0);
            gradient.addColorStop(0, "red");
            log(failure(() => gradient.addColorStop(2, "red")), failure(() => gradient.addColorStop(1, "x")), String(gradient));
            ctx.fillStyle = gradient;
            log(ctx.fillStyle === gradient);
            ctx.reset();
            log(ctx.fillStyle, ctx.font);
        </script>"##);
    assert_eq!(
        messages,
        [
            "#000000 1 10px sans-serif 1 start 10 butt",
            r##"#ff69b4 #000000 1 0.1 italic bold 20px Arial, Noto Sans round [2,0,0,3,10,20]"##,
            "rgba(255, 0, 0, 0.5) butt true",
            "[1,2,3,1,2,3] TypeError IndexSizeError TypeError",
            "5 true",
            "IndexSizeError SyntaxError [object CanvasGradient]",
            "true",
            "#000000 10px sans-serif",
        ]
    );
}

#[test]
fn paths() {
    let messages = run(r#"
        <canvas id="canvas" width="100" height="100"></canvas>
        <script>
            const ctx = canvas.getContext("2d");
            ctx.arc(50, 50, 20, 0, Math.PI * 2);
            log(ctx.isPointInPath(50, 50), ctx.isPointInPath(10, 10), ctx.isPointInStroke(70, 50));
            const path = new Path2D("M 0 0 H 10 V 10 H 0 Z M 20 0 h 10 v 10 h -10 z bad");
            const copy = new Path2D();
            copy.addPath(path, new DOMMatrix([1, 0, 0, 1, 50, 0]));
            copy.roundRect(80, 80, 20, 20, 5);
            ctx.fillStyle = "red";
            ctx.fill(copy);
            log(pixel(ctx, 5, 5), pixel(ctx, 55, 5), pixel(ctx, 65, 5), pixel(ctx, 75, 5), pixel(ctx, 80, 80), pixel(ctx, 90, 90));
            log(ctx.isPointInPath(path, 25, 5), path instanceof Path2D, String(path));
            ctx.beginPath();
            ctx.rect(0, 50, 20, 20);
            ctx.rect(5, 55, 10, 10);
            ctx.clip("evenodd");
            ctx.fillRect(0, 0, 100, 100);
            log(pixel(ctx, 2, 52), pixel(ctx, 10, 60), pixel(ctx, 30, 60));
        </script>"#);
    let (red, none) = ("[255,0,0,255]", "[0,0,0,0]");
    assert_eq!(
        messages,
        [
            "true false true".to_string(),
            format!("{none} {red} {none} {red} {none} {red}"),
            "true true [object Path2D]".to_string(),
            format!("{red} {none} {none}"),
        ]
    );
}

#[test]
fn images_and_pixels() {
    let messages = run(r#"
        <canvas id="canvas" width="20" height="20"></canvas><canvas id="tainted" width="20" height="20"></canvas>
        <img id="own" src="red.png"><img id="other" src="http://other.test/red.png"><img id="moved" src="moved.png">
        <script>
            const ctx = canvas.getContext("2d");
            const data = ctx.createImageData(2, 1);
            data.data.set([1, 2, 3, 255, 0, 0, 255, 255]);
            ctx.putImageData(data, 3, 4);
            log(pixel(ctx, 3, 4), pixel(ctx, 4, 4), data.width, data.data.constructor.name);
            log(failure(() => ctx.getImageData(0, 0, 0, 1)), failure(() => new ImageData(new Uint8ClampedArray(5), 1)));
            const url = canvas.toDataURL();
            log(url.slice(0, 30), canvas.toDataURL("image/jpeg").slice(0, 23));
            const small = new OffscreenCanvas(2, 2);
            const part = small.getContext("2d");
            part.fillStyle = "lime";
            part.fillRect(0, 0, 1, 2);
            ctx.imageSmoothingEnabled = false;
            ctx.drawImage(small, 0, 0, 1, 2, 10, 10, 10, 10);
            log(pixel(ctx, 10, 10), pixel(ctx, 19, 19), pixel(ctx, 9, 9));
            ctx.fillStyle = ctx.createPattern(small, "repeat");
            ctx.fillRect(0, 10, 4, 4);
            log(pixel(ctx, 0, 10), pixel(ctx, 1, 10), pixel(ctx, 2, 10));
            log(failure(() => ctx.drawImage({}, 0, 0)), failure(() => ctx.createPattern(small, "x")));

            onload = async () => {
                const again = new Image();
                again.src = url;
                await again.decode();
                ctx.clearRect(0, 0, 20, 20);
                ctx.drawImage(again, 1, 0);
                log("copy", pixel(ctx, 5, 4), again.width);
                ctx.drawImage(own, 0, 0, 5, 5);
                log(pixel(ctx, 2, 2));
                const bitmap = await createImageBitmap(await (await new Promise((done) => canvas.toBlob(done))).slice(), 1, 1, 3, 2);
                log(bitmap.width, bitmap.height, String(bitmap));
                ctx.drawImage(bitmap, 10, 0);
                log(pixel(ctx, 11, 1));
                bitmap.close();
                log(bitmap.width, failure(() => ctx.drawImage(bitmap, 0, 0)));
                for (const image of [other, moved]) {
                    tainted.width = 20;
                    const ctx = tainted.getContext("2d");
                    ctx.drawImage(image, 0, 0);
                    log(failure(() => ctx.getImageData(0, 0, 1, 1)), failure(() => tainted.toDataURL()));
                    // This is passed on.
                    canvas.width = 20;
                    canvas.getContext("2d").drawImage(tainted, 0, 0);
                    log(failure(() => canvas.toDataURL()));
                }
                canvas.width = 20;
                log(failure(() => canvas.toDataURL()));
            };
        </script>"#);
    let (lime, none, red) = ("[0,255,0,255]", "[0,0,0,0]", "[255,0,0,255]");
    assert_eq!(
        messages,
        [
            "[1,2,3,255] [0,0,255,255] 2 Uint8ClampedArray",
            "IndexSizeError InvalidStateError",
            "data:image/png;base64,iVBORw0K data:image/jpeg;base64,",
            &format!("{lime} {lime} {none}"),
            &format!("{lime} {none} {lime}"),
            "TypeError SyntaxError",
            "copy [0,0,255,255] 20",
            red,
            "3 2 [object ImageBitmap]",
            red,
            "0 InvalidStateError",
            "SecurityError SecurityError",
            "SecurityError",
            "SecurityError SecurityError",
            "SecurityError",
            "none",
        ]
    );
}

#[test]
fn text() {
    let messages = run(r#"
        <canvas id="canvas" width="200" height="60"></canvas>
        <script>
            const ctx = canvas.getContext("2d");
            ctx.font = "20px sans-serif";
            const metrics = ctx.measureText("Hello");
            log(metrics.width > 30 && metrics.width < 70, metrics.actualBoundingBoxAscent > 10, metrics.fontBoundingBoxDescent > 2,
                metrics.alphabeticBaseline === 0, ctx.measureText("").width);
            const covered = () => {
                const { data } = ctx.getImageData(0, 0, 200, 60);
                let [left, right, top, bottom, count] = [200, 0, 60, 0, 0];
                for (let i = 0; i < data.length; i += 4) {
                    if (data[i + 3] < 128) continue;
                    const [x, y] = [i / 4 % 200, Math.floor(i / 800)];
                    [left, right, top, bottom] = [Math.min(left, x), Math.max(right, x), Math.min(top, y), Math.max(bottom, y)];
                    count++;
                }
                ctx.clearRect(0, 0, 200, 60);
                return { left, right, top, bottom, count };
            };
            ctx.fillText("Hello", 50, 40);
            const start = covered();
            log(start.count > 50, start.left >= 49 && start.left < 54, start.bottom >= 38 && start.bottom <= 41);
            ctx.textAlign = "right";
            ctx.textBaseline = "top";
            ctx.fillText("Hello", 100, 0);
            const end = covered();
            log(end.right > 94 && end.right <= 100, end.top < 10);
            ctx.textAlign = "left";
            ctx.fillText("Hello", 0, 0, 20);
            log(covered().right <= 20);
            ctx.strokeText("Hello", 0, 0);
            const outline = covered();
            log(outline.count > 50 && outline.count !== start.count);
            const gradient = ctx.createLinearGradient(0, 0, 60, 0);
            gradient.addColorStop(0, "red");
            gradient.addColorStop(1, "red");
            ctx.fillStyle = gradient;
            ctx.fillText("Hello", 0, 0);
            const { data } = ctx.getImageData(0, 0, 60, 30);
            let reds = 0;
            for (let i = 0; i < data.length; i += 4) reds += data[i] > 200 && data[i + 1] === 0 && data[i + 3] > 200;
            log(reds > 50);
            covered();
            ctx.letterSpacing = "10px";
            log(ctx.letterSpacing, Math.round(ctx.measureText("Hello").width - metrics.width));
        </script>"#);
    assert_eq!(
        messages,
        [
            "true true true true 0",
            "true true true",
            "true true",
            "true",
            "true",
            "true",
            "10px 50",
        ]
    );
}
