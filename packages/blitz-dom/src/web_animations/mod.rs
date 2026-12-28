//! Animations that scripts create, such as with `Element.animate()`
//!
//! Stylo runs the CSS animations and transitions of a document, but knows nothing of these. Their
//! values are applied by replacing the styles of the elements directly, without matching selectors
//! again. Stylo gets to see them as the element's animation rule whenever it styles one of the
//! elements itself.
//!
//! <https://drafts.csswg.org/web-animations-1/>

mod playback;
mod timing;

use std::collections::{BTreeMap, HashMap};

use blitz_traits::node_id::NodeId;
use selectors::matching::QuirksMode;
use style::computed_value_flags::ComputedValueFlags;
use style::context::{CascadeInputs, SharedStyleContext, StyleContext, ThreadLocalStyleContext};
use style::dom::TNode;
use style::global_style_data::GLOBAL_STYLE_DATA;
use style::invalidation::element::restyle_hints::RestyleHint;
use style::properties::animated_properties::{AnimationValue, AnimationValueMap};
use style::properties::declaration_block::Importance;
use style::properties::{
    ComputedValues, OwnedPropertyDeclarationId, PropertyDeclaration, PropertyDeclarationBlock,
    PropertyDeclarationId, PropertyId, SourcePropertyDeclaration, parse_one_declaration_into,
};
use style::rule_tree::{CascadeLevel, CascadeOrigin, RuleCascadeFlags, StrongRuleNode};
use style::servo_arc::Arc;
use style::shared_lock::{Locked, StylesheetGuards};
use style::style_resolver::{PseudoElementResolution, StyleResolverForElement};
use style::stylesheets::layer_rule::LayerOrder;
use style::stylesheets::{CssRuleType, Origin};
use style::stylist::RuleInclusion;
use style::traversal_flags::TraversalFlags;
use style::values::animated::{Animate, Procedure};
use style::values::computed::easing::TimingFunction;
use style::values::specified::animation::AnimationComposition;
use style_traits::{CssWriter, ParsingMode, ToCss};

use crate::BaseDocument;
use crate::layout::damage::compute_layout_damage;
use crate::node::Node;
use crate::stylo::{BlitzNode, RegisteredPaintersImpl, needs_style_image_flush};

pub use playback::{Action, Animation, Error, EventKind, PlayState};
pub use timing::{ComputedTiming, EffectTiming};
use timing::{Phase, ease};

pub type AnimationId = u64;

/// A keyframe as a script has specified it
#[derive(Debug)]
pub struct Keyframe {
    /// Between 0 and 1
    pub offset: f64,
    /// From this keyframe to the next one
    pub easing: TimingFunction,
    /// Instead of the composite operation of the effect
    pub composite: Option<AnimationComposition>,
    pub declarations: PropertyDeclarationBlock,
}

#[derive(Debug)]
pub struct KeyframeEffect {
    pub timing: EffectTiming,
    pub composite: AnimationComposition,
    /// Whether each iteration builds on the values of the one before
    pub is_accumulating: bool,
    /// In the order of their offsets
    pub keyframes: Vec<Keyframe>,
}

impl KeyframeEffect {
    fn properties(&self) -> impl Iterator<Item = PropertyDeclarationId<'_>> {
        let blocks = self.keyframes.iter().map(|it| &it.declarations);
        blocks.flat_map(|block| block.declarations().iter().map(|it| it.id()))
    }
}

/// Whether an animation still has an effect after others have replaced its values
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ReplaceState {
    Active,
    Removed,
    Persisted,
}

/// The value of a property in a keyframe
#[derive(Debug)]
struct PropertyKeyframe {
    offset: f64,
    easing: TimingFunction,
    composite: AnimationComposition,
    /// `None` for what the value would be without the animation
    value: Option<AnimationValue>,
}

#[derive(Debug)]
struct Entry {
    animation: Animation,
    has_timeline: bool,
    target: Option<NodeId>,
    effect: Option<KeyframeEffect>,
    /// The keyframes of each property, which depend on the style of the target
    computed: Option<Vec<(OwnedPropertyDeclarationId, Vec<PropertyKeyframe>)>>,
    replace_state: ReplaceState,
}

impl Entry {
    fn timeline_time(&self, now: f64) -> Option<f64> {
        self.has_timeline.then_some(now)
    }

    fn timing(&self, now: f64) -> Option<ComputedTiming> {
        let local_time = self.animation.current_time(self.timeline_time(now))?;
        let timing = &self.effect.as_ref()?.timing;
        Some(timing.at(local_time, self.animation.playback_rate()))
    }

    fn is_in_effect(&self, now: f64) -> bool {
        self.replace_state != ReplaceState::Removed
            && self.timing(now).is_some_and(|it| it.progress.is_some())
    }

    /// Whether it has an effect now or will have one
    fn is_relevant(&self, now: f64) -> bool {
        let is_current = self.timing(now).is_some_and(|timing| match timing.phase {
            Phase::Before => self.animation.playback_rate() > 0.0,
            Phase::Active => true,
            Phase::After => self.animation.playback_rate() < 0.0,
        });
        (is_current && self.replace_state != ReplaceState::Removed) || self.is_in_effect(now)
    }

    fn is_replaceable(&self, now: f64) -> bool {
        self.replace_state == ReplaceState::Active
            && self.has_timeline
            && self.target.is_some()
            && self.animation.play_state(Some(now)) == PlayState::Finished
            && self.is_in_effect(now)
    }

    fn needs_ticks(&self, now: f64) -> bool {
        self.has_timeline
            && (self.animation.pending()
                || self.animation.play_state(Some(now)) == PlayState::Running)
    }
}

/// What the animations of an element do to it
#[derive(Default)]
struct TargetStyle {
    /// The style that it would have without them
    base: Option<BaseStyle>,
    values: AnimationValueMap,
}

struct BaseStyle {
    /// What the style depends on
    rules: StrongRuleNode,
    parent: Option<Arc<ComputedValues>>,
    device: (u32, u32, f32),
    style: Arc<ComputedValues>,
}

/// The animations that scripts have created, by the order of their creation, which is also the one
/// that they are applied in
#[derive(Default)]
pub struct ScriptAnimations {
    entries: BTreeMap<AnimationId, Entry>,
    targets: HashMap<NodeId, TargetStyle>,
    last_id: AnimationId,
    /// The time of the timeline in milliseconds
    now: f64,
    /// Whether a new frame has started since the last time that styles were resolved
    is_new_frame: bool,
    actions: Vec<(AnimationId, Action)>,
}

impl ScriptAnimations {
    pub fn timeline_time(&self) -> f64 {
        self.now
    }

    pub(crate) fn start_frame(&mut self) {
        self.is_new_frame = true;
    }

    pub(crate) fn needs_ticks(&self) -> bool {
        self.entries.values().any(|it| it.needs_ticks(self.now))
    }

    /// Whether scripts have to be told something
    pub fn has_actions(&self) -> bool {
        !self.actions.is_empty()
    }

    pub fn take_actions(&mut self) -> Vec<(AnimationId, Action)> {
        std::mem::take(&mut self.actions)
    }

    /// Create an idle animation without an effect.
    pub fn create(&mut self) -> AnimationId {
        self.last_id += 1;
        let entry = Entry {
            animation: Animation::new(0.0),
            has_timeline: true,
            target: None,
            effect: None,
            computed: None,
            replace_state: ReplaceState::Active,
        };
        self.entries.insert(self.last_id, entry);
        self.last_id
    }

    /// Forget about an animation that no script can access any more, unless it still does something.
    pub fn release(&mut self, id: AnimationId) {
        let now = self.now;
        if self.entries.get(&id).is_some_and(|it| !it.is_relevant(now)) {
            self.entries.remove(&id);
        }
    }

    pub fn get(&self, id: AnimationId) -> Option<(&Animation, Option<f64>)> {
        let entry = self.entries.get(&id)?;
        Some((&entry.animation, entry.timeline_time(self.now)))
    }

    /// Change the state of an animation. The function gets the time of its timeline.
    pub fn update<R>(
        &mut self,
        id: AnimationId,
        update: impl FnOnce(&mut Animation, Option<f64>, &mut Vec<Action>) -> R,
    ) -> Option<R> {
        let entry = self.entries.get_mut(&id)?;
        let mut actions = Vec::new();
        let time = entry.timeline_time(self.now);
        let result = update(&mut entry.animation, time, &mut actions);
        // It may do something again.
        if entry.animation.play_state(time) != PlayState::Finished
            && entry.replace_state == ReplaceState::Removed
        {
            entry.replace_state = ReplaceState::Active;
        }
        self.queue(id, actions);
        Some(result)
    }

    fn queue(&mut self, id: AnimationId, actions: Vec<Action>) {
        self.actions
            .extend(actions.into_iter().map(|action| (id, action)));
    }

    pub fn set_effect(
        &mut self,
        id: AnimationId,
        target: Option<NodeId>,
        effect: Option<KeyframeEffect>,
    ) {
        let Some(entry) = self.entries.get_mut(&id) else {
            return;
        };
        let end = effect.as_ref().map_or(0.0, |it| it.timing.end_time());
        entry.target = target;
        entry.effect = effect;
        entry.computed = None;
        if entry.replace_state == ReplaceState::Removed {
            entry.replace_state = ReplaceState::Active;
        }
        self.update(id, |animation, time, actions| {
            animation.set_effect_end(end, time, actions)
        });
    }

    pub fn set_has_timeline(&mut self, id: AnimationId, has_timeline: bool) {
        if let Some(entry) = self.entries.get_mut(&id) {
            entry.has_timeline = has_timeline;
        }
    }

    pub fn computed_timing(&self, id: AnimationId) -> Option<ComputedTiming> {
        self.entries.get(&id)?.timing(self.now)
    }

    pub fn replace_state(&self, id: AnimationId) -> Option<ReplaceState> {
        Some(self.entries.get(&id)?.replace_state)
    }

    pub fn persist(&mut self, id: AnimationId) {
        if let Some(entry) = self.entries.get_mut(&id) {
            entry.replace_state = ReplaceState::Persisted;
        }
    }

    /// Whether it does something now or will do so
    pub fn is_relevant(&self, id: AnimationId) -> bool {
        let entry = self.entries.get(&id);
        entry.is_some_and(|it| it.is_relevant(self.now) || it.animation.pending())
    }

    /// Those that have an effect on an element, or will have one
    fn relevant(&self) -> impl Iterator<Item = (AnimationId, NodeId)> + '_ {
        let entries = self.entries.iter();
        entries.filter_map(|(id, it)| Some((*id, it.is_relevant(self.now).then_some(it.target?)?)))
    }

    fn tick(&mut self, now: f64) {
        self.now = self.now.max(now);
        if !std::mem::take(&mut self.is_new_frame) {
            return;
        }
        let now = self.now;
        for (id, entry) in &mut self.entries {
            // Those that have finished by now haven't told so yet.
            let state = entry.animation.play_state(Some(now));
            let is_still = matches!(state, PlayState::Idle | PlayState::Paused);
            if !entry.has_timeline || (is_still && !entry.animation.pending()) {
                continue;
            }
            let mut actions = Vec::new();
            entry.animation.run_pending_task(now, &mut actions);
            entry.animation.tick(Some(now), &mut actions);
            self.actions
                .extend(actions.into_iter().map(|action| (*id, action)));
        }
        self.remove_replaced();
    }

    /// Finished animations that keep their last values would pile up otherwise.
    ///
    /// See <https://drafts.csswg.org/web-animations-1/#replacing-animations>
    fn remove_replaced(&mut self) {
        let now = self.now;
        let mut replaced = Vec::new();
        let mut later: HashMap<NodeId, Vec<OwnedPropertyDeclarationId>> = HashMap::new();
        for (id, entry) in self.entries.iter_mut().rev() {
            if !entry.is_replaceable(now) {
                continue;
            }
            let (Some(target), Some(effect)) = (entry.target, &entry.effect) else {
                continue;
            };
            let later = later.entry(target).or_default();
            let mut properties = effect.properties().peekable();
            let has_properties = properties.peek().is_some();
            if has_properties && properties.all(|it| later.iter().any(|id| id.as_borrowed() == it))
            {
                entry.replace_state = ReplaceState::Removed;
                replaced.push(*id);
            } else {
                later.extend(effect.properties().map(|it| it.to_owned()));
            }
        }
        for id in replaced {
            let time = Some(now);
            let current_time = self.entries[&id].animation.current_time(time);
            let event = Action::QueueEvent {
                kind: EventKind::Remove,
                current_time,
                timeline_time: time,
            };
            self.queue(id, vec![event]);
        }
    }

    /// Apply the animations of an element up to `last`, in their order.
    fn compose(
        &self,
        target: NodeId,
        base: &ComputedValues,
        last: Option<AnimationId>,
    ) -> AnimationValueMap {
        let mut values = AnimationValueMap::default();
        for (id, entry) in &self.entries {
            if entry.target != Some(target) || last.is_some_and(|last| *id > last) {
                continue;
            }
            // Styles can be committed even if later animations have replaced this one.
            if !entry.is_in_effect(self.now) && last != Some(*id) {
                continue;
            }
            let (Some(effect), Some(timing), Some(properties)) =
                (&entry.effect, entry.timing(self.now), &entry.computed)
            else {
                continue;
            };
            let Some(progress) = timing.progress else {
                continue;
            };
            for (property, keyframes) in properties {
                let underlying = match values.get(property) {
                    Some(value) => value.clone(),
                    None => {
                        let value =
                            AnimationValue::from_computed_values(property.as_borrowed(), base);
                        let Some(value) = value else { continue };
                        value
                    }
                };
                let value = value_at(keyframes, progress, &timing, effect, &underlying);
                values.insert(property.clone(), value);
            }
        }
        values
    }
}

/// See <https://drafts.csswg.org/web-animations-1/#the-effect-value-of-a-keyframe-animation-effect>
fn value_at(
    keyframes: &[PropertyKeyframe],
    progress: f64,
    timing: &ComputedTiming,
    effect: &KeyframeEffect,
    underlying: &AnimationValue,
) -> AnimationValue {
    let last = keyframes.len() - 1;
    let count = |offset| keyframes.iter().filter(|it| it.offset == offset).count();
    let (from, to) = if progress < 0.0 && count(0.0) > 1 {
        (0, 0)
    } else if progress >= 1.0 && count(1.0) > 1 {
        (last, last)
    } else {
        let before = keyframes
            .iter()
            .rposition(|it| it.offset <= progress && it.offset < 1.0);
        let from = before.unwrap_or(0);
        (from, (from + 1).min(last))
    };

    let resolve = |keyframe: &PropertyKeyframe| {
        let Some(value) = &keyframe.value else {
            return underlying.clone();
        };
        let mut value = value.clone();
        let iteration = timing.current_iteration.unwrap_or(0.0);
        if effect.is_accumulating && iteration >= 1.0 {
            let end = keyframes[last].value.as_ref().unwrap_or(underlying);
            let count = iteration.min(u32::MAX.into()) as u64;
            if let Ok(accumulated) = end.animate(&value, Procedure::Accumulate { count }) {
                value = accumulated;
            }
        }
        let procedure = match keyframe.composite {
            AnimationComposition::Replace => return value,
            AnimationComposition::Add => Procedure::Add,
            AnimationComposition::Accumulate => Procedure::Accumulate { count: 1 },
        };
        underlying.animate(&value, procedure).unwrap_or(value)
    };
    let start = resolve(&keyframes[from]);
    if from == to {
        return start;
    }
    let end = resolve(&keyframes[to]);
    let distance = keyframes[to].offset - keyframes[from].offset;
    let progress = (progress - keyframes[from].offset) / distance;
    let duration = effect.timing.duration;
    let progress = ease(
        &keyframes[from].easing,
        progress,
        timing.is_before,
        duration,
    );
    let procedure = Procedure::Interpolate { progress };
    start
        .animate(&end, procedure)
        .unwrap_or(if progress < 0.5 { start } else { end })
}

/// The styles of elements, for as long as nothing changes
struct Resolver<'a> {
    context: &'a SharedStyleContext<'a>,
    guard: &'a style::shared_lock::SharedRwLock,
}

impl Resolver<'_> {
    /// Set the rule of an element at the level of CSS animations.
    fn with_animation_rule(
        &self,
        rules: &StrongRuleNode,
        block: Option<&Arc<Locked<PropertyDeclarationBlock>>>,
    ) -> StrongRuleNode {
        let mut rules = rules.clone();
        self.context
            .stylist
            .rule_tree()
            .replace_single_rule_at_level(
                CascadeLevel::new(CascadeOrigin::Animations),
                LayerOrder::root(),
                block.map(|block| block.borrow_arc()),
                &mut rules,
            );
        rules
    }

    /// The style that an element gets from other rules than it has now
    fn cascade(
        &self,
        node: &Node,
        style: &ComputedValues,
        rules: StrongRuleNode,
    ) -> Arc<ComputedValues> {
        let inputs = CascadeInputs {
            rules: Some(rules),
            visited_rules: style.visited_rules().cloned(),
            flags: style.flags.for_cascade_inputs(),
            included_cascade_flags: RuleCascadeFlags::empty(),
        };
        let mut thread_local = ThreadLocalStyleContext::new();
        thread_local.current_dom_depth = TNode::depth(&BlitzNode(node));
        let mut context = StyleContext {
            shared: self.context,
            thread_local: &mut thread_local,
        };
        StyleResolverForElement::new(
            BlitzNode(node),
            &mut context,
            RuleInclusion::All,
            PseudoElementResolution::IfApplicable,
        )
        .cascade_style_and_visited_with_default_parents(inputs)
        .0
    }

    fn compute_keyframes(
        &self,
        node: &Node,
        base: &Arc<ComputedValues>,
        effect: &KeyframeEffect,
    ) -> Vec<(OwnedPropertyDeclarationId, Vec<PropertyKeyframe>)> {
        let mut properties: Vec<(OwnedPropertyDeclarationId, Vec<PropertyKeyframe>)> = Vec::new();
        for keyframe in &effect.keyframes {
            let mut block = PropertyDeclarationBlock::new();
            for declaration in keyframe.declarations.declarations() {
                block.push(
                    declaration.to_physical(base.writing_mode),
                    Importance::Normal,
                );
            }
            let ids = block.property_ids().clone();
            let block = Arc::new(self.guard.wrap(block));
            let rules = self.with_animation_rule(base.rules(), Some(&block));
            let style = self.cascade(node, base, rules);
            for id in ids.iter() {
                let Some(value) = AnimationValue::from_computed_values(id, &style) else {
                    continue;
                };
                let index = properties.iter().position(|(it, _)| it.as_borrowed() == id);
                let index = index.unwrap_or_else(|| {
                    properties.push((id.to_owned(), Vec::new()));
                    properties.len() - 1
                });
                properties[index].1.push(PropertyKeyframe {
                    offset: keyframe.offset,
                    easing: keyframe.easing.clone(),
                    composite: keyframe.composite.unwrap_or(effect.composite),
                    value: Some(value),
                });
            }
        }
        // Where the first or last keyframe is missing, the value starts from or returns to what it
        // is without the animation.
        let neutral = |offset| PropertyKeyframe {
            offset,
            easing: TimingFunction::Keyword(style::values::generics::easing::TimingKeyword::Linear),
            composite: AnimationComposition::Replace,
            value: None,
        };
        for (_, keyframes) in &mut properties {
            if keyframes[0].offset != 0.0 {
                keyframes.insert(0, neutral(0.0));
            }
            if keyframes[keyframes.len() - 1].offset != 1.0 {
                keyframes.push(neutral(1.0));
            }
        }
        properties
    }
}

fn is_inherited_part_equal(old: &ComputedValues, new: &ComputedValues) -> bool {
    old.custom_properties() == new.custom_properties()
        && old.get_font() == new.get_font()
        && old.get_inherited_text() == new.get_inherited_text()
        && old.get_inherited_box() == new.get_inherited_box()
        && old.get_inherited_ui() == new.get_inherited_ui()
        && old.get_inherited_svg() == new.get_inherited_svg()
        && old.get_inherited_table() == new.get_inherited_table()
        && old.get_list() == new.get_list()
}

impl BaseDocument {
    pub fn script_animations(&self) -> &ScriptAnimations {
        &self.script_animations
    }

    /// Changes take effect when styles are resolved the next time.
    pub fn script_animations_mut(&mut self) -> &mut ScriptAnimations {
        &mut self.script_animations
    }

    /// Advance the animations of scripts to `now` (in seconds).
    pub(crate) fn tick_script_animations(&mut self, now: f64) {
        self.script_animations.tick(now * 1000.0);
    }

    /// Bring the styles of the elements that scripts animate up to date with their animations.
    /// Returns whether other elements have to be restyled as a result.
    pub(crate) fn apply_script_animations(&mut self, now: f64) -> bool {
        if self.script_animations.entries.is_empty() && self.script_animations.targets.is_empty() {
            return false;
        }
        let mut animations = std::mem::take(&mut self.script_animations);
        let mut changed = Vec::new();
        {
            let guard = &self.guard;
            let context = SharedStyleContext {
                traversal_flags: TraversalFlags::empty(),
                stylist: &self.stylist,
                options: GLOBAL_STYLE_DATA.options.clone(),
                guards: StylesheetGuards {
                    author: &guard.read(),
                    ua_or_user: &guard.read(),
                },
                visited_styles_enabled: false,
                animations: self.animations.clone(),
                current_time_for_animations: now,
                snapshot_map: &self.snapshots,
                registered_speculative_painters: &RegisteredPaintersImpl,
            };
            let resolver = Resolver {
                context: &context,
                guard,
            };

            let mut ids: Vec<NodeId> = animations.targets.keys().copied().collect();
            for entry in animations.entries.values() {
                if let Some(target) = entry.target
                    && !ids.contains(&target)
                    && entry.is_in_effect(animations.now)
                {
                    ids.push(target);
                }
            }
            // The styles of parents come first, as those of their children depend on them.
            if ids.len() > 1 {
                ids.sort_by_cached_key(|id| match self.get_node(*id) {
                    Some(node) => TNode::depth(&BlitzNode(node)),
                    None => 0,
                });
            }
            for id in ids {
                let style = self
                    .get_node(id)
                    .filter(|node| node.flags.is_in_document())
                    .and_then(|node| Some((node, node.primary_styles()?.clone())));
                let Some((node, style)) = style else {
                    animations.targets.remove(&id);
                    self.nodes.script_rules.remove(&id);
                    continue;
                };
                let rule = self.update_target(&mut animations, &resolver, node, &style);
                match rule {
                    Some(rule) => self.nodes.script_rules.insert(id, rule),
                    None => self.nodes.script_rules.remove(&id),
                };

                // CSS animations are at the same level.
                let node = &self.nodes[id];
                let block = style::dom::TElement::animation_rule(&BlitzNode(node), &context);
                let rules = resolver.with_animation_rule(style.rules(), block.as_ref());
                if rules != *style.rules() {
                    changed.push((id, resolver.cascade(node, &style, rules)));
                }
            }
        }
        self.script_animations = animations;

        let mut needs_restyle = false;
        for (id, style) in changed {
            needs_restyle |= self.replace_style(id, style);
        }
        needs_restyle
    }

    /// Compute what the animations of an element do to it. Returns the rule for that.
    fn update_target(
        &self,
        animations: &mut ScriptAnimations,
        resolver: &Resolver,
        node: &Node,
        style: &Arc<ComputedValues>,
    ) -> Option<Arc<Locked<PropertyDeclarationBlock>>> {
        let now = animations.now;
        let is_animated = animations
            .entries
            .values()
            .any(|it| it.target == Some(node.id) && it.is_in_effect(now));
        if !is_animated || style.get_box().display.is_none() {
            animations.targets.remove(&node.id);
            return None;
        }

        let rule_tree = resolver.context.stylist.rule_tree();
        let base_rules = rule_tree
            .remove_animation_rules(style.rules())
            .unwrap_or_else(|| style.rules().clone());
        let parent = node.flat_parent().and_then(|id| self.get_node(id));
        let parent = parent.and_then(|parent| Some(parent.primary_styles()?.clone()));
        let (width, height) = self.viewport.window_size;
        let device = (width, height, self.viewport.scale());

        let mut target = animations.targets.remove(&node.id).unwrap_or_default();
        let is_base_current = target.base.as_ref().is_some_and(|base| {
            let is_same_parent = match (&base.parent, &parent) {
                (Some(old), Some(new)) => Arc::ptr_eq(old, new),
                (old, new) => old.is_none() && new.is_none(),
            };
            is_same_parent && base.rules == base_rules && base.device == device
        });
        if !is_base_current {
            let style = if base_rules == *style.rules() {
                style.clone()
            } else {
                resolver.cascade(node, style, base_rules.clone())
            };
            target.base = Some(BaseStyle {
                rules: base_rules,
                parent,
                device,
                style,
            });
        }
        let base = &target.base.as_ref()?.style;

        for entry in animations.entries.values_mut() {
            if entry.target != Some(node.id) || !(entry.computed.is_none() || !is_base_current) {
                continue;
            }
            if let Some(effect) = &entry.effect {
                entry.computed = Some(resolver.compute_keyframes(node, base, effect));
            }
        }
        let values = animations.compose(node.id, base, None);
        let old_rule = self.nodes.script_rules.get(&node.id);
        let rule = match old_rule {
            Some(rule) if values == target.values => rule.clone(),
            _ => {
                let block = PropertyDeclarationBlock::from_animation_value_map(&values);
                Arc::new(self.guard.wrap(block))
            }
        };
        target.values = values;
        animations.targets.insert(node.id, target);
        Some(rule)
    }

    /// Give an element another style, and do what a restyle would do then. Returns whether other
    /// elements have to be restyled.
    fn replace_style(&mut self, node_id: NodeId, style: Arc<ComputedValues>) -> bool {
        let node = &mut self.nodes[node_id];
        let Some(old_style) = node.primary_styles().map(|style| style.clone()) else {
            return false;
        };
        let damage = compute_layout_damage(&old_style, &style);
        if let Some(mut data) = node
            .try_stylo_element_data_mut()
            .and_then(|data| data.get_mut())
        {
            data.styles.primary = Some(style.clone());
        }
        node.insert_damage(damage);
        node.record_out_of_flow(&style);
        if needs_style_image_flush(node, &style) {
            self.pending_style_image_nodes.push(node_id);
        }

        if !is_inherited_part_equal(&old_style, &style) {
            node.set_restyle_hint(RestyleHint::restyle_subtree());
            return true;
        }
        // Children can ask for properties that aren't inherited normally.
        let mut needs_restyle = false;
        for index in 0..self.nodes[node_id].children.len() {
            let child_id = self.nodes[node_id].children[index];
            let child = &mut self.nodes[child_id];
            let flag = ComputedValueFlags::INHERITS_RESET_STYLE;
            let inherits = child
                .primary_styles()
                .is_some_and(|it| it.flags.contains(flag));
            if inherits {
                child.set_restyle_hint(RestyleHint::restyle_subtree());
                needs_restyle = true;
            }
        }
        needs_restyle
    }

    /// The animations with an effect on `root`, and with `subtree` those on its descendants, in the
    /// order that they are applied in
    pub fn animations_of(&self, root: NodeId, subtree: bool) -> Vec<AnimationId> {
        let relevant = self.script_animations.relevant();
        relevant
            .filter(|(_, target)| {
                let parent_of = |id: &NodeId| self.get_node(*id)?.parent;
                *target == root
                    || (subtree
                        && std::iter::successors(parent_of(target), parent_of).any(|id| id == root))
            })
            .map(|(id, _)| id)
            .collect()
    }

    /// The names and values of the properties that `commitStyles()` writes to the `style` attribute
    /// of the target. Styles have to be up to date. Returns `None` if it isn't rendered.
    pub fn styles_to_commit(&self, id: AnimationId) -> Option<Vec<(String, String)>> {
        let animations = &self.script_animations;
        let target = animations.entries.get(&id)?.target?;
        self.get_node(target)?.primary_styles()?;
        let base = animations
            .targets
            .get(&target)
            .and_then(|it| it.base.as_ref());
        let Some(base) = base else {
            return Some(Vec::new());
        };
        let values = animations.compose(target, &base.style, Some(id));
        let mut declarations = Vec::with_capacity(values.len());
        for value in values.values() {
            let declaration = value.uncompute();
            let (mut name, mut text) = (String::new(), String::new());
            let _ = declaration.id().to_css(&mut CssWriter::new(&mut name));
            let _ = declaration.to_css(&mut text);
            declarations.push((name, text));
        }
        Some(declarations)
    }

    /// Parse a property of a keyframe. Returns `None` if its value is invalid.
    pub fn parse_keyframe_declaration(
        &self,
        property: &str,
        value: &str,
    ) -> Option<PropertyDeclarationBlock> {
        let property = PropertyId::parse_enabled_for_all_content(property).ok()?;
        let mut source = SourcePropertyDeclaration::default();
        parse_one_declaration_into(
            &mut source,
            property,
            value,
            Origin::Author,
            &self.url.url_extra_data(),
            None,
            ParsingMode::DEFAULT,
            QuirksMode::NoQuirks,
            CssRuleType::Keyframe,
        )
        .ok()?;
        let mut block = PropertyDeclarationBlock::new();
        block.extend(source.drain(), Importance::Normal);
        Some(block)
    }

    pub fn parse_easing(&self, easing: &str) -> Option<TimingFunction> {
        let block = self.parse_keyframe_declaration("animation-timing-function", easing)?;
        match block.declarations() {
            [PropertyDeclaration::AnimationTimingFunction(list)] => match &*list.0 {
                [easing] => Some(easing.to_computed_value_without_context()),
                _ => None,
            },
            _ => None,
        }
    }

    /// Whether animations can change a property
    pub fn is_animatable_property(property: &str) -> bool {
        match PropertyId::parse_enabled_for_all_content(property) {
            Ok(PropertyId::NonCustom(id)) => match id.longhand_or_shorthand() {
                Ok(longhand) => longhand.is_animatable(),
                Err(shorthand) => shorthand.longhands().any(|it| it.is_animatable()),
            },
            Ok(PropertyId::Custom(_)) => true,
            Err(()) => false,
        }
    }
}
