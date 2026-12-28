//! Which elements are visible, for `IntersectionObserver`
//!
//! <https://w3c.github.io/IntersectionObserver/>

use std::collections::BTreeMap;

use blitz_traits::node_id::NodeId;
use kurbo::{Affine, Rect};

use crate::BaseDocument;
use crate::node::Node;

/// By how much one side of a rectangle is moved outwards
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Margin {
    #[default]
    Zero,
    Px(f64),
    /// Of the width or height of the rectangle
    Percent(f64),
}

impl Margin {
    fn resolve(self, size: f64) -> f64 {
        match self {
            Self::Zero => 0.0,
            Self::Px(px) => px,
            Self::Percent(percent) => size * percent / 100.0,
        }
    }
}

/// The margins at the top, right, bottom and left
pub type Margins = [Margin; 4];

fn grow(rect: Rect, [top, right, bottom, left]: Margins) -> Rect {
    let (width, height) = (rect.width(), rect.height());
    let mut result = Rect {
        x0: rect.x0 - left.resolve(width),
        y0: rect.y0 - top.resolve(height),
        x1: rect.x1 + right.resolve(width),
        y1: rect.y1 + bottom.resolve(height),
    };
    // Negative margins can leave nothing of it, but not less because of rounding.
    const ROUNDING: f64 = 1.0 / 64.0;
    for (start, end) in [(result.x0, &mut result.x1), (result.y0, &mut result.y1)] {
        if start > *end && start - *end < ROUNDING {
            *end = start;
        }
    }
    result
}

/// The part of `rect` that is in `clip`. Rectangles that only touch each other intersect too.
fn intersect(rect: Rect, clip: Rect) -> Option<Rect> {
    let result = Rect {
        x0: rect.x0.max(clip.x0),
        y0: rect.y0.max(clip.y0),
        x1: rect.x1.min(clip.x1),
        y1: rect.y1.min(clip.y1),
    };
    (result.x1 >= result.x0 && result.y1 >= result.y0).then_some(result)
}

/// How much of an element is visible
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Intersection {
    pub target: NodeId,
    pub target_rect: Rect,
    /// The part that is visible, or an empty rectangle
    pub visible_rect: Rect,
    /// What it can be visible in, including the margins
    pub root_rect: Rect,
    pub is_intersecting: bool,
    /// Which part of the area is visible, from 0 to 1
    pub ratio: f64,
}

#[derive(Clone, Debug, Default)]
pub struct IntersectionOptions {
    /// An element that contains the observed ones, instead of the viewport
    pub root: Option<NodeId>,
    pub root_margins: Margins,
    /// The margins of the scroll containers between the root and the observed elements
    pub scroll_margins: Margins,
    /// The ratios at which the observer wants to be told, in ascending order
    pub thresholds: Vec<f64>,
}

#[derive(Debug)]
struct Target {
    node_id: NodeId,
    /// How many thresholds had been reached, unless it is new
    last: Option<usize>,
}

#[derive(Debug)]
struct Observer {
    options: IntersectionOptions,
    targets: Vec<Target>,
}

/// The intersection observers of a document, which are identified by numbers
#[derive(Default)]
pub struct IntersectionObservers {
    observers: BTreeMap<u64, Observer>,
    changes: Vec<(u64, Intersection)>,
    /// Whether to look for changes when the layout is up to date the next time
    is_due: bool,
}

impl IntersectionObservers {
    /// Observers are told once per frame, however often the layout is brought up to date.
    pub(crate) fn start_frame(&mut self) {
        self.is_due = true;
    }

    pub fn observe(
        &mut self,
        id: u64,
        options: impl FnOnce() -> IntersectionOptions,
        node: NodeId,
    ) {
        let observer = self.observers.entry(id).or_insert_with(|| Observer {
            options: options(),
            targets: Vec::new(),
        });
        if !observer.targets.iter().any(|it| it.node_id == node) {
            observer.targets.push(Target {
                node_id: node,
                last: None,
            });
        }
    }

    pub fn unobserve(&mut self, id: u64, node_id: NodeId) {
        if let Some(observer) = self.observers.get_mut(&id) {
            observer.targets.retain(|it| it.node_id != node_id);
            if observer.targets.is_empty() {
                self.observers.remove(&id);
            }
        }
    }

    /// Whether elements haven't been looked at yet
    pub(crate) fn has_new_targets(&self) -> bool {
        let mut observers = self.observers.values();
        observers.any(|it| it.targets.iter().any(|target| target.last.is_none()))
    }

    pub fn has_changes(&self) -> bool {
        !self.changes.is_empty()
    }

    /// What has changed, with the number of the observer to tell
    pub fn take_changes(&mut self) -> Vec<(u64, Intersection)> {
        std::mem::take(&mut self.changes)
    }
}

impl BaseDocument {
    pub fn intersection_observers(&self) -> &IntersectionObservers {
        &self.intersection_observers
    }

    pub fn intersection_observers_mut(&mut self) -> &mut IntersectionObservers {
        &mut self.intersection_observers
    }

    /// Look for elements that have become visible or hidden.
    pub(crate) fn check_intersection_observers(&mut self) {
        if !std::mem::take(&mut self.intersection_observers.is_due)
            || self.intersection_observers.observers.is_empty()
        {
            return;
        }
        let mut observers = std::mem::take(&mut self.intersection_observers);
        for (id, observer) in &mut observers.observers {
            let options = &observer.options;
            observer.targets.retain_mut(|target| {
                if self.get_node(target.node_id).is_none() {
                    return false;
                }
                let mut current = self.intersection(target.node_id, options);
                let reached = match current.is_intersecting {
                    true => {
                        let mut thresholds = options.thresholds.iter();
                        let next = thresholds.position(|it| *it > current.ratio);
                        next.unwrap_or(options.thresholds.len())
                    }
                    false => 0,
                };
                // Less than what the observer is interested in doesn't count.
                current.is_intersecting = reached > 0;
                let state = Some(reached);
                if target.last != state {
                    target.last = state;
                    observers.changes.push((*id, current));
                }
                true
            });
        }
        observers.observers.retain(|_, it| !it.targets.is_empty());
        self.intersection_observers = observers;
    }

    /// Compute how much of an element is visible. The layout has to be up to date.
    pub fn intersection(&self, target: NodeId, options: &IntersectionOptions) -> Intersection {
        let root = options.root.and_then(|id| self.get_node(id));
        let root_rect = match root {
            Some(root) if !root.has_boxes() => Rect::ZERO,
            Some(root) if self.clips_content(root) => self.padding_rect(root),
            Some(root) => self.border_rect(root),
            None if options.root.is_some() => Rect::ZERO,
            None => {
                let size = self.stylist.device().viewport_size();
                Rect::new(0.0, 0.0, size.width.into(), size.height.into())
            }
        };
        let root_rect = grow(root_rect, options.root_margins);
        let mut result = Intersection {
            target,
            target_rect: Rect::ZERO,
            visible_rect: Rect::ZERO,
            root_rect,
            is_intersecting: false,
            ratio: 0.0,
        };
        let Some(node) = self.get_node(target).filter(|node| node.has_boxes()) else {
            result.root_rect = Rect::ZERO;
            return result;
        };
        result.target_rect = self.border_rect(node);

        // Everything around it that hides what is outside of it
        let root_element = self.root_element().id;
        let mut visible = Some(result.target_rect);
        let mut current = match node.is_non_atomic_inline() {
            true => node.inline_root_ancestor().map(|root| root.id),
            false => node.containing_block(),
        };
        let mut is_in_root = options.root.is_none();
        while let Some(ancestor) = current.and_then(|id| self.get_node(id)) {
            if options.root == Some(ancestor.id) {
                is_in_root = true;
                break;
            }
            // The root element's overflow is that of the viewport.
            if ancestor.id != root_element && self.clips_content(ancestor) {
                let clip = grow(self.padding_rect(ancestor), options.scroll_margins);
                visible = visible.and_then(|visible| intersect(visible, clip));
            }
            current = ancestor.containing_block();
        }
        let root_rect = match options.root {
            Some(_) => root_rect,
            // The viewport is a scroll container too.
            None => grow(root_rect, options.scroll_margins),
        };
        let visible = visible.and_then(|visible| intersect(visible, root_rect));
        let Some(visible) = visible.filter(|_| is_in_root) else {
            return result;
        };
        result.visible_rect = visible;
        result.is_intersecting = true;
        let area = result.target_rect.area();
        result.ratio = if area > 0.0 {
            (visible.area() / area).min(1.0)
        } else {
            1.0
        };
        result
    }

    /// Whether what overflows an element is hidden or has to be scrolled to
    fn clips_content(&self, node: &Node) -> bool {
        use style::values::computed::Overflow;
        if node.is_non_atomic_inline() {
            return false;
        }
        node.primary_styles().is_some_and(|style| {
            let style = style.get_box();
            style.overflow_x != Overflow::Visible || style.overflow_y != Overflow::Visible
        })
    }

    fn border_rect(&self, node: &Node) -> Rect {
        self.get_client_bounding_rect(node.id)
            .map_or(Rect::ZERO, |rect| {
                Rect::new(rect.x, rect.y, rect.x + rect.width, rect.y + rect.height)
            })
    }

    /// The part of an element that its content is visible in
    fn padding_rect(&self, node: &Node) -> Rect {
        let rect = self.border_rect(node);
        let layout = node.unrounded_layout();
        let (border, scrollbar) = (layout.border, layout.scrollbar_size);
        // Transforms can have changed the size.
        let scale = |size: f64, original: f32| match original > 0.0 {
            true => size / f64::from(original),
            false => 1.0,
        };
        let x_scale = scale(rect.width(), layout.size.width);
        let y_scale = scale(rect.height(), layout.size.height);
        let x1 = rect.x1 - f64::from(border.right + scrollbar.width) * x_scale;
        let y1 = rect.y1 - f64::from(border.bottom + scrollbar.height) * y_scale;
        let (x0, y0) = (
            rect.x0 + f64::from(border.left) * x_scale,
            rect.y0 + f64::from(border.top) * y_scale,
        );
        Rect::new(x0, y0, x1.max(x0), y1.max(y0))
    }

    /// The bounding box, relative to the document, of an element whose border box has this `size`
    /// before transforms. Returns `None` if neither it nor what is around it is transformed.
    pub(crate) fn transformed_rect(&self, node_id: NodeId, size: taffy::Size<f32>) -> Option<Rect> {
        let chain = || {
            std::iter::successors(self.get_node(node_id), |node| {
                self.get_node(node.containing_block()?)
            })
        };
        if chain().all(|node| node.transform().is_none()) {
            return None;
        }
        let scale = self.viewport.scale_f64();
        let mut matrix = Affine::IDENTITY;
        for node in chain() {
            if node.id != node_id {
                let scroll = node.scroll_offset();
                matrix = matrix.then_translate((-scroll.x, -scroll.y).into());
            }
            if let Some(transform) = node.transform().as_deref() {
                // It is in device pixels.
                let [a, b, c, d, x, y] = transform.as_coeffs();
                matrix = Affine::new([a, b, c, d, x / scale, y / scale]) * matrix;
            }
            let location = node.unrounded_layout().location;
            matrix = matrix.then_translate((location.x.into(), location.y.into()).into());
        }
        let rect = Rect::new(0.0, 0.0, size.width.into(), size.height.into());
        Some(matrix.transform_rect_bbox(rect))
    }
}
