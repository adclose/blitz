//! Integration with blitz-dom's event driver

use blitz_dom::{Document, EventHandler, NodeId};
use blitz_traits::events::{DomEvent, DomEventData, EventState};

use crate::runtime::ScriptRuntime;

/// An [`EventHandler`] which dispatches DOM events to JavaScript event listeners
/// before Blitz's default actions run.
pub(crate) struct ScriptEventHandler<'rt> {
    pub runtime: &'rt mut ScriptRuntime,
}

impl EventHandler for ScriptEventHandler<'_> {
    fn handle_event(
        &mut self,
        chain: &[NodeId],
        event: &mut DomEvent,
        _doc: &mut dyn Document,
        event_state: &mut EventState,
    ) {
        if let DomEventData::Resize(size) = &event.data {
            // Scripts have observers for this, and no event.
            let mut state = self.runtime.ctx.state.borrow_mut();
            state.resized.push((event.target, *size));
            return;
        }
        self.runtime.dispatch_dom_event(chain, event, event_state);
        if !event_state.is_cancelled() && self.runtime.edit(event) {
            event_state.prevent_default();
        }
    }
}
