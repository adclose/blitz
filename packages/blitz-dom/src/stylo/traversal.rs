//! Running Stylo's style traversal over a document.

use blitz_traits::node_id::NodeId;
use std::sync::Mutex;
use std::sync::atomic::Ordering;

use crate::StyleThreading;
use crate::node::Node;
use markup5ever::local_name;
use style::global_style_data::STYLE_THREAD_POOL;
use style::invalidation::element::restyle_hints::RestyleHint;
use style::properties::ComputedValues;
use style::selector_parser::{PseudoElement, RestyleDamage};
use style::{
    Atom,
    context::{
        RegisteredSpeculativePainter, RegisteredSpeculativePainters, SharedStyleContext,
        StyleContext, ThreadLocalStyleContext,
    },
    dom::{TElement, TNode},
    global_style_data::GLOBAL_STYLE_DATA,
    servo_arc::Arc,
    shared_lock::StylesheetGuards,
    stylist::RuleInclusion,
    thread_state::ThreadState,
    traversal::{DomTraversal, recalc_style_at, resolve_style},
    traversal_flags::TraversalFlags,
};

use super::animations::AnimationDriver;
use super::dom::BlitzNode;

/// Serialises `Parallel` style traversals across documents. Stylo's per-worker
/// caches (`StyleSharingCache`, `StyleBloom`) live in native thread-locals that
/// a traversal borrows mutably for its whole duration, so two traversals in
/// flight on the shared pool at once panic with `already mutably borrowed`
/// (<https://github.com/DioxusLabs/blitz/issues/430>).
static PARALLEL_TRAVERSAL_LOCK: Mutex<()> = Mutex::new(());

/// How deeply elements can be nested and still be rendered. Layout and painting are recursive, so a
/// page could overflow the stack otherwise. The most expensive kinds of layout need less than 8 MiB
/// for this many levels. The HTML parser stops nesting before that, like in other browsers.
pub const MAX_RENDERED_DEPTH: usize = 600;

impl crate::document::BaseDocument {
    pub fn resolve_stylist(&mut self, now: f64) {
        self.tick_script_animations(now);
        self.restyle(now);
        // What scripts animate can depend on the new styles, and the other way around.
        style::thread_state::enter(ThreadState::LAYOUT);
        let needs_restyle = self.apply_script_animations(now);
        style::thread_state::exit(ThreadState::LAYOUT);
        if needs_restyle {
            self.restyle(now);
        }
    }

    fn restyle(&mut self, now: f64) {
        style::thread_state::enter(ThreadState::LAYOUT);

        {
            let guards = StylesheetGuards {
                author: &self.guard.read(),
                ua_or_user: &self.guard.read(),
            };
            let root = BlitzNode(self.nodes[self.root_node_id].first_element_child().unwrap());
            self.stylist
                .flush(&guards)
                .process_style(root, Some(&self.snapshots));
        }
        self.invalidate_relative_selectors();
        self.apply_script_animations(now);

        let guard = &self.guard;
        let author = guard.read();
        let ua_or_user = guard.read();
        let guards = StylesheetGuards {
            author: &author,
            ua_or_user: &ua_or_user,
        };

        let mut animation_driver = AnimationDriver::new(now, self.frame_time);
        animation_driver.advance(&self.animations, &mut self.nodes);

        // Build the style context used by the style traversal
        let context = SharedStyleContext {
            traversal_flags: TraversalFlags::empty(),
            stylist: &self.stylist,
            options: GLOBAL_STYLE_DATA.options.clone(),
            guards,
            visited_styles_enabled: false,
            animations: self.animations.clone(),
            current_time_for_animations: now,
            snapshot_map: &self.snapshots,
            registered_speculative_painters: &RegisteredPaintersImpl,
        };

        // components/layout_2020/lib.rs:983
        let root = BlitzNode(self.root_element());
        // dbg!(root);
        let token = RecalcStyle::pre_traverse(root, &context);

        let mut nodes_needing_style_image_flush = Vec::new();
        let mut restyled_inputs = Vec::new();
        if token.should_traverse() {
            // Style the elements, resolving their data
            let mut traverser = RecalcStyle::new(context);
            // `Sequential` bypasses Stylo's global pool. See `StyleThreading`.
            let parallel = matches!(self.style_threading, StyleThreading::Parallel);
            let _traversal_lock = parallel.then(|| {
                PARALLEL_TRAVERSAL_LOCK
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
            });
            let pool_guard = parallel.then(|| STYLE_THREAD_POOL.pool());
            let rayon_pool = pool_guard.as_ref().and_then(|g| g.as_ref());
            style::driver::traverse_dom(&traverser, token, rayon_pool);
            nodes_needing_style_image_flush =
                std::mem::take(traverser.nodes_needing_style_image_flush.get_mut().unwrap());
            restyled_inputs = std::mem::take(traverser.restyled_inputs.get_mut().unwrap());
            // A subtree that becomes `display: none` skips box construction and the
            // out-of-flow pass. Clear the lists they build so that nothing visits
            // boxes from the last visible layout that have lost their styles or
            // been removed. They are rebuilt when the subtree is shown again.
            for node_id in traverser.newly_hidden_nodes.into_inner().unwrap() {
                self.clear_subtree_box_lists(node_id);
            }
        }
        self.pending_style_image_nodes
            .extend(nodes_needing_style_image_flush);

        for opaque in self.snapshots.keys() {
            let id = NodeId::from_u64(opaque.id() as u64);
            if let Some(node) = self.nodes.get_mut(id) {
                node.set_has_snapshot(false);
            }
        }
        self.snapshots.clear();
        drop(ua_or_user);
        drop(author);

        for input in restyled_inputs {
            self.update_placeholder(input);
        }

        for event in animation_driver.finish(self) {
            self.queue_event(event);
        }
        let sets = self.animations.sets.read();
        self.has_active_animations = sets.values().any(|state| state.needs_animation_ticks());
        drop(sets);

        // Garbage collect the rule tree if Stylo's free-count heuristic says it is worthwhile.
        //
        // SAFETY: `maybe_gc` must be called on the rule tree's root and only while no other
        // thread is accessing the tree. `root()` returns the root node, the rule tree is owned
        // by this document's `Stylist` (we hold `&mut self`), and `traverse_dom` has returned,
        // so no style traversal threads still hold references into it.
        unsafe { self.stylist.rule_tree().root().maybe_gc() };

        style::thread_state::exit(ThreadState::LAYOUT);
    }

    /// Compute the style of an element which the regular style traversal
    /// skipped because it lives inside a `display: none` subtree.
    ///
    /// The style traversal culls `display: none` subtrees, so such elements
    /// never have styles stored on them, but `getComputedStyle()` must still
    /// return their computed values. This resolves the style on demand
    /// (styling any unstyled ancestors along the way) without storing it on the
    /// node. Returns `None` for non-elements and elements outside the document.
    pub fn resolve_undisplayed_style(&self, node_id: NodeId) -> Option<Arc<ComputedValues>> {
        let node = self.nodes.get(node_id)?;
        if !node.is_element() || !node.flags.is_in_document() {
            return None;
        }

        style::thread_state::enter(ThreadState::LAYOUT);

        let guard = &self.guard;
        let guards = StylesheetGuards {
            author: &guard.read(),
            ua_or_user: &guard.read(),
        };
        let shared = SharedStyleContext {
            traversal_flags: TraversalFlags::empty(),
            stylist: &self.stylist,
            options: GLOBAL_STYLE_DATA.options.clone(),
            guards,
            visited_styles_enabled: false,
            animations: self.animations.clone(),
            current_time_for_animations: self.animation_time(),
            snapshot_map: &self.snapshots,
            registered_speculative_painters: &RegisteredPaintersImpl,
        };
        // The thread-local context's sequential task list asserts the LAYOUT state when dropped
        let styles = {
            let mut thread_local = ThreadLocalStyleContext::new();
            let mut context = StyleContext {
                shared: &shared,
                thread_local: &mut thread_local,
            };
            resolve_style(
                &mut context,
                BlitzNode(node),
                RuleInclusion::All,
                None,
                None,
            )
        };

        style::thread_state::exit(ThreadState::LAYOUT);

        Some(styles.primary().clone())
    }
}

/// Handle custom painters like images for layouting
///
/// todo: actually implement this
pub struct RegisteredPaintersImpl;
impl RegisteredSpeculativePainters for RegisteredPaintersImpl {
    fn get(&self, _name: &Atom) -> Option<&dyn RegisteredSpeculativePainter> {
        None
    }
}

pub struct RecalcStyle<'a> {
    context: SharedStyleContext<'a>,
    /// Nodes whose `background-image`/`mask-image` layers need flushing to
    /// dedicated storage on the node (see `flush_image_layers_from_style`)
    /// because their style changed during this traversal.
    nodes_needing_style_image_flush: Mutex<Vec<NodeId>>,
    newly_hidden_nodes: Mutex<Vec<NodeId>>,
    /// Text inputs with a placeholder, whose `::placeholder` may look different now
    restyled_inputs: Mutex<Vec<NodeId>>,
}

impl<'a> RecalcStyle<'a> {
    pub fn new(context: SharedStyleContext<'a>) -> Self {
        RecalcStyle {
            context,
            nodes_needing_style_image_flush: Mutex::new(Vec::new()),
            newly_hidden_nodes: Mutex::new(Vec::new()),
            restyled_inputs: Mutex::new(Vec::new()),
        }
    }
}

#[allow(unsafe_code)]
impl<'dom> DomTraversal<BlitzNode<'dom>> for RecalcStyle<'_> {
    fn process_preorder<F: FnMut(BlitzNode<'dom>)>(
        &self,
        context: &mut StyleContext<BlitzNode<'dom>>,
        node: BlitzNode<'dom>,
        note_child: F,
    ) {
        if let Some(el) = node.as_element() {
            // let mut data = el.mutate_data().unwrap();
            let mut data = unsafe { el.ensure_data() };
            let was_displayed =
                data.styles.get_primary().is_some() && !data.styles.is_display_none();
            if let Some(element) = el.0.element_data() {
                let is_too_deep = context.thread_local.current_dom_depth >= MAX_RENDERED_DEPTH;
                if element.is_too_deep.swap(is_too_deep, Ordering::Relaxed) != is_too_deep {
                    // The rules of the element are different now, whatever else has changed.
                    data.hint.insert(RestyleHint::RESTYLE_SELF);
                }
                if is_too_deep {
                    // It must not get the style of a similar element that is less deep.
                    context.thread_local.sharing_cache.clear();
                }
            }
            let has_placeholder = el.0.element_data().is_some_and(|el| {
                el.text_input_data().is_some() && el.has_attr(local_name!("placeholder"))
            });
            let old_style = has_placeholder
                .then(|| data.styles.get_primary().map(|style| style.raw_ptr()))
                .flatten();
            recalc_style_at(self, context, el, &mut data, note_child);
            if has_placeholder && old_style != data.styles.get_primary().map(|it| it.raw_ptr()) {
                self.restyled_inputs.lock().unwrap().push(el.id);
            }

            if was_displayed && data.styles.is_display_none() {
                self.newly_hidden_nodes.lock().unwrap().push(el.id);
            }
            sync_pseudo_element_styles(
                el.0,
                &data,
                &self.nodes_needing_style_image_flush,
                &self.newly_hidden_nodes,
            );
            let first_line = el.0.element_data().and_then(|element| {
                let text = element.inline_layout_data.as_ref()?;
                text.first_line.as_ref()
            });
            let new_first_line = data.styles.pseudos.get(&PseudoElement::FirstLine);
            if first_line.map(|style| style.raw_ptr()) != new_first_line.map(|it| it.raw_ptr()) {
                data.damage.insert(crate::layout::damage::ALL_DAMAGE);
            }
            if let Some(style) = data.styles.get_primary() {
                el.record_out_of_flow(style);
            }

            if !data.damage.is_empty() {
                // Mark the ancestor chain so that the damage propagation pass
                // visits this element.
                el.mark_damaged();

                if data
                    .styles
                    .get_primary()
                    .is_some_and(|style| needs_style_image_flush(el.0, style))
                {
                    self.nodes_needing_style_image_flush
                        .lock()
                        .unwrap()
                        .push(el.id);
                }
            }

            // Gets set later on
            el.0.unset_dirty_descendants();
        }
    }

    #[inline]
    fn needs_postorder_traversal() -> bool {
        false
    }

    fn process_postorder(
        &self,
        _style_context: &mut StyleContext<BlitzNode<'dom>>,
        _node: BlitzNode<'dom>,
    ) {
        panic!("this should never be called")
    }

    #[inline]
    fn shared_context(&self) -> &SharedStyleContext<'_> {
        &self.context
    }
}

/// Like [`sync_pseudo_element_styles`] for the `::first-letter`. Its box is made anew if the style
/// is another one.
#[allow(unsafe_code)]
fn sync_first_letter_style(el: &Node, data: &style::data::ElementData) {
    let letter = el.element_data().and_then(|element| element.first_letter);
    let Some(letter) = letter.and_then(|(_, letter)| el.tree().get(letter)) else {
        return;
    };
    let Some(stylo_data) = letter.try_stylo_element_data() else {
        return;
    };
    // SAFETY: as in `sync_pseudo_element_styles`
    let Some(mut letter_data) = (unsafe { stylo_data.unsafe_stylo_only_mut() }) else {
        return;
    };
    let new = data.styles.pseudos.get(&PseudoElement::FirstLetter);
    let is_same = match (&letter_data.styles.primary, new) {
        (Some(old), Some(new)) => std::ptr::eq(&**old, &**new),
        _ => false,
    };
    if !is_same {
        letter_data.damage.insert(crate::layout::damage::ALL_DAMAGE);
        letter.mark_damaged();
    }
}

/// Flush updated pseudo-element (`::before`/`::after`) styles from the owning
/// element's freshly-computed stylo data to the pseudo-element's anonymous node.
///
/// Pseudo-element styles are normally flushed to the pseudo-element's node
/// during box construction (see `flush_pseudo_elements`), but in incremental
/// mode box construction only runs for nodes with construction damage.
/// Pseudo-element style changes which don't require reconstruction (e.g.
/// animations/transitions of repaint- or relayout-only properties) must still
/// be flushed to the pseudo-element's node - along with the damage they imply -
/// so that layout and paint see the new style.
///
/// This runs during the style traversal, immediately after the owning element
/// has been restyled, because that is where the old and new pseudo styles can
/// be diffed precisely (the pseudo node's stored primary style is the "old"
/// style; the owner's just-computed pseudo styles are the "new" ones).
///
/// SAFETY: the style traversal has exclusive access to the tree, and each
/// pseudo-element node is only ever accessed from its owning element's
/// `process_preorder` (pseudo nodes are not part of the DOM child list and are
/// not themselves visited by the traversal), so mutating the pseudo node's
/// stylo data here cannot race with any other traversal thread.
#[allow(unsafe_code)]
fn sync_pseudo_element_styles(
    el: &Node,
    data: &style::data::ElementData,
    nodes_needing_style_image_flush: &Mutex<Vec<NodeId>>,
    newly_hidden_nodes: &Mutex<Vec<NodeId>>,
) {
    sync_first_letter_style(el, data);
    let before_node_id = el.before();
    let after_node_id = el.after();
    if before_node_id.is_none() && after_node_id.is_none() {
        return;
    }

    // Note: yes these are kinda backwards (see `flush_pseudo_elements`)
    let pseudos = data.styles.pseudos.as_array();
    let before_style = pseudos[1].clone();
    let after_style = pseudos[0].clone();

    // Creation and removal of pseudo-elements is handled during box construction
    // (Stylo generates construction damage for those cases), so only the case
    // where the pseudo-element both was and remains present is handled here.
    for (pe_node_id, pe_style) in [(before_node_id, before_style), (after_node_id, after_style)] {
        let (Some(pe_node_id), Some(pe_style)) = (pe_node_id, pe_style) else {
            continue;
        };
        let pe_node = el.with(pe_node_id);
        let Some(stylo_data) = pe_node.try_stylo_element_data() else {
            continue;
        };
        let mut pe_data = match unsafe { stylo_data.unsafe_stylo_only_mut() } {
            Some(data) => data,
            None => continue,
        };
        let Some(old_style) = pe_data.styles.primary.clone() else {
            continue;
        };
        if std::ptr::eq(&*old_style, &*pe_style) {
            continue;
        }

        let diff = RestyleDamage::compute_style_difference::<BlitzNode>(&old_style, &pe_style);
        if !old_style.get_box().get_display().is_none()
            && pe_style.get_box().get_display().is_none()
        {
            newly_hidden_nodes.lock().unwrap().push(pe_node_id);
        }
        if !diff.damage.is_empty() {
            pe_data.damage.insert(diff.damage);
            pe_node.mark_damaged();

            if needs_style_image_flush(pe_node, &pe_style) {
                nodes_needing_style_image_flush
                    .lock()
                    .unwrap()
                    .push(pe_node_id);
            }
        }
        pe_node.record_out_of_flow(&pe_style);
        pe_data.styles.primary = Some(pe_style);
        pe_data.set_restyled();
    }
}

/// Whether a node's `background-image`/`mask-image` layers need flushing to
/// dedicated storage on the node: the URLs referenced by the new style differ
/// from the image data currently stored on the node.
pub(crate) fn needs_style_image_flush(node: &Node, style: &ComputedValues) -> bool {
    use crate::node::ImageResourceData;
    use style::url::ComputedUrl;
    use style::values::computed::image::Image;

    fn out_of_sync(style_images: &[Image], stored: &[Option<ImageResourceData>]) -> bool {
        if style_images.len() != stored.len() {
            // Differing lengths only matter if either side references an image
            // (a style list of `none` layers and empty storage are in sync).
            return style_images
                .iter()
                .any(|image| matches!(image, Image::Url(_)))
                || stored.iter().any(Option::is_some);
        }
        std::iter::zip(style_images, stored).any(|(style_image, stored)| {
            match (style_image, stored) {
                (Image::Url(ComputedUrl::Valid(url)), Some(data)) => **url != *data.url,
                (Image::Url(ComputedUrl::Valid(_)), None) => true,
                (_, Some(_)) => true,
                (_, None) => false,
            }
        })
    }

    node.data.downcast_element().is_some_and(|el| {
        out_of_sync(
            &style.get_background().background_image.0,
            &el.background_images,
        ) || out_of_sync(&style.get_svg().mask_image.0, &el.mask_images)
    })
}
