//! Velato 0.13 evaluates keyframes, precomps, paths and trims. Its RenderSink
//! keeps GPU/device dependencies and external image loading out of the worker.
mod raster;

use std::time::{Duration, Instant};

use peniko::kurbo::Affine;
use serde_json::{Value, json};
use velato::model::{Content, Geometry, Layer, LayerReference, Shape};
use velato::{Composition, EvaluatedLayer, Renderer};

use super::{Animation, MAX_DURATION_NS, Picture, Source, picture, size};

pub(super) struct Lottie {
    composition: Composition,
    size: [u32; 2],
    cached: Option<(usize, Picture)>,
}

pub(super) fn decode(data: &[u8], target: [u32; 2]) -> Option<Animation> {
    let start = Instant::now();
    // A compact JSON array can allocate many times its byte length. Bound
    // tokens before building a Value, then bound the typed model separately.
    let limit = if cfg!(target_pointer_width = "32") {
        60_000
    } else {
        150_000
    };
    if data
        .iter()
        .filter(|b| matches!(b, b'{' | b'[' | b',' | b':'))
        .nth(limit)
        .is_some()
    {
        return None;
    }
    let mut doc: Value =
        serde_json::from_slice(data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data)).ok()?;
    prepare(&mut doc, 0, &mut 2048)?;
    let composition = Composition::from_json(doc).ok()?;
    let count = (composition.frames.end - composition.frames.start).ceil() as usize;
    if !composition.images.is_empty()
        || composition.width.max(composition.height) > 16384
        || !(1..=3600).contains(&count)
        || !(0.1..=120.).contains(&composition.frame_rate)
    {
        return None;
    }
    let size = size(
        [composition.width as u32, composition.height as u32],
        target,
        1.,
    )?;
    let mut budget = Budget {
        layers: 512,
        shapes: 4096,
        draws: 0,
    };
    for layer in &composition.layers {
        budget.visit(&composition, &composition.layers, layer, 0)?;
    }
    if budget.draws == 0 || start.elapsed() > Duration::from_secs(2) {
        return None;
    }
    let times: Vec<_> = (0..=count)
        .map(|index| (index as f64 * 1e9 / composition.frame_rate).round() as u64)
        .collect();
    if *times.last()? > MAX_DURATION_NS {
        return None;
    }
    Some(Animation {
        times,
        source: Source::Lottie(Box::new(Lottie {
            composition,
            size,
            cached: None,
        })),
    })
}

// Validate before import: Velato may eagerly create even fixed geometry.
fn prepare(value: &mut Value, depth: usize, remaining: &mut usize) -> Option<()> {
    if depth > 32 {
        return None;
    }
    match value {
        Value::Object(object) => {
            if let Some(ty) = object.get("ty") {
                *remaining = remaining.checked_sub(1)?;
                match ty.as_str() {
                    Some("sr" | "rp") => {
                        let (key, max) = if ty == "sr" { ("pt", 128.) } else { ("c", 32.) };
                        if let Some(n) = object.get(key)?.get("k")?.as_f64()
                            && !(0.0..=max).contains(&n)
                        {
                            return None;
                        }
                    }
                    Some("gf" | "gs") if object.get("g")?.get("p")?.as_u64()? > 64 => return None,
                    Some("rc") => {
                        object.entry("r").or_insert_with(|| json!({"k":0}));
                    }
                    Some("fl" | "st") => {
                        object.entry("o").or_insert_with(|| json!({"k":100}));
                    }
                    _ => {}
                }
                // ES-DE 0b2897d external/rlottie/src/lottie/lottiemodel.h:
                // only 3 is counterclockwise. Older exports also use 2 for CW.
                if matches!(object["ty"].as_str(), Some("el" | "rc" | "sr" | "sh"))
                    && object.get("d").is_some_and(|d| d == 2)
                {
                    object.insert("d".into(), json!(1));
                }
                // Velato currently imports solid layers without their paint.
                if object["ty"] == 1 && object.contains_key("sc") {
                    let w = object.get("sw")?.as_f64()?;
                    let h = object.get("sh")?.as_f64()?;
                    let hex = object.get("sc")?.as_str()?.strip_prefix('#')?;
                    if hex.len() != 6 {
                        return None;
                    }
                    let rgb = u32::from_str_radix(hex, 16).ok()?;
                    let color = [16, 8, 0].map(|n| ((rgb >> n) & 255) as f64 / 255.);
                    object.insert("ty".into(), json!(4));
                    object.insert(
                        "shapes".into(),
                        json!([
                            {"ty":"rc","p":{"k":[w/2.,h/2.]},"s":{"k":[w,h]}},
                            {"ty":"fl","c":{"k":color}}
                        ]),
                    );
                }
                if object["ty"].is_number() && object.contains_key("ip") {
                    object.entry("st").or_insert_with(|| json!(0));
                    object
                        .entry("ks")
                        .or_insert_with(|| json!({}))
                        .as_object_mut()?
                        .entry("p")
                        .or_insert_with(|| json!({"k":[0,0]}));
                }
            }
            // Older Bodymovin exports put the last value in the preceding
            // keyframe's `e` and leave just a timestamp on the final key.
            if let Some(keys) = object.get_mut("k").and_then(Value::as_array_mut)
                && let Some((last, preceding)) = keys.split_last_mut()
                && last.get("t").is_some()
                && last.get("s").is_none()
                && let Some(end) = preceding.last_mut().and_then(|k| k.get_mut("e"))
            {
                last["s"] = end.take();
            }
            for child in object.values_mut() {
                prepare(child, depth + 1, remaining)?;
            }
        }
        Value::Array(array) => {
            if array.len() > 4096 {
                return None;
            }
            for child in array {
                prepare(child, depth + 1, remaining)?;
            }
        }
        Value::String(s) if s.len() > 4096 => return None,
        Value::Number(n) if n.as_f64()?.abs() > 1_000_000. => return None,
        _ => {}
    }
    Some(())
}

// Count expanded occurrences, not just asset definitions. A small DAG can
// otherwise expand exponentially before the sink sees the first draw.
struct Budget {
    layers: usize,
    shapes: usize,
    draws: usize,
}

impl Budget {
    fn visit(
        &mut self,
        composition: &Composition,
        siblings: &[Layer],
        layer: &Layer,
        depth: usize,
    ) -> Option<()> {
        if depth > 12 || layer.masks.len() > 6 {
            return None;
        }
        self.layers = self.layers.checked_sub(1)?;
        if let Some((_, LayerReference::Resolved(index))) = layer.matte {
            self.visit(composition, siblings, siblings.get(index)?, depth + 1)?;
        }
        match &layer.content {
            Content::Instance { name, .. } => {
                let children = composition.assets.get(name)?;
                for child in children {
                    self.visit(composition, children, child, depth + 1)?;
                }
            }
            Content::Shape(shapes) => {
                self.group(shapes)?;
            }
            Content::Image { .. } => return None,
            Content::None => {}
        }
        Some(())
    }

    fn group(&mut self, shapes: &[Shape]) -> Option<()> {
        for shape in shapes {
            self.shapes = self.shapes.checked_sub(1)?;
            match shape {
                Shape::Group(group, _) => self.group(group)?,
                Shape::Draw(_) => self.draws += 1,
                _ => {}
            }
        }
        Some(())
    }
}

// Velato expands modifiers before calling the sink. Check the actual eased
// counts at each instance's local time (including precomp time remapping).
fn frame_budget(layers: &[EvaluatedLayer<'_>], remaining: &mut usize) -> Option<()> {
    for node in layers {
        if let Content::Shape(shapes) = &node.layer.content {
            *remaining = remaining.checked_sub(group_cost(shapes, node.frame)?)?;
        }
        frame_budget(&node.children, remaining)?;
    }
    Some(())
}

fn group_cost(shapes: &[Shape], frame: f64) -> Option<usize> {
    let mut cost = 0;
    for shape in shapes {
        let charge = match shape {
            Shape::Group(children, _) => group_cost(children, frame)?,
            Shape::Geometry(Geometry::Fixed(elements)) => elements.len(),
            Shape::Geometry(Geometry::Spline(s)) => {
                s.values.iter().map(|k| k.start.len()).max().unwrap_or(0)
            }
            Shape::Geometry(Geometry::Star(s)) => {
                let points = s.points.evaluate(frame);
                if !(0.0..=128.).contains(&points) {
                    return None;
                }
                2 * points.ceil() as usize + 2
            }
            Shape::Repeater(r) => {
                let copies = r.evaluate(frame).as_ref().copies;
                if copies > 32 {
                    return None;
                }
                cost * copies
            }
            Shape::Trim(_) => cost + 1,
            _ => 16,
        };
        // Even an empty path creates a geometry entry for every copy.
        cost += charge.max(1);
        if cost > 16384 {
            return None;
        }
    }
    Some(cost)
}

impl Lottie {
    pub(super) fn render(&mut self, index: usize) -> Option<Picture> {
        if let Some((frame, picture)) = &self.cached
            && *frame == index
        {
            return Some(picture.clone());
        }
        // Each attempt borrows only the immutable model and owns its scratch surfaces.
        let image = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let c = &self.composition;
            let [w, h] = self.size;
            let scale =
                Affine::scale_non_uniform(w as f64 / c.width as f64, h as f64 / c.height as f64);
            let mut sink = raster::Sink::new(w, h)?;
            let evaluated = c.evaluate(c.frames.start + index as f64).ok()?;
            frame_budget(&evaluated.layers, &mut 32768)?;
            Renderer::new().append_evaluated(&evaluated, scale, 1., &mut sink);
            Some(picture(sink.finish()?))
        }))
        .ok()??;
        self.cached = Some((index, image.clone()));
        Some(image)
    }
}
