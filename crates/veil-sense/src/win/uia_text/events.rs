//! Change events from the windows being read. Handlers run on UIA's own
//! threads and only queue a note for the worker.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crossbeam_channel::Sender;
use veil_core::Rect;
use veil_core::scene::WindowId;
use windows::Win32::System::Com::SAFEARRAY;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    IUIAutomationElement, IUIAutomationEventHandler, IUIAutomationEventHandler_Impl,
    IUIAutomationFocusChangedEventHandler, IUIAutomationFocusChangedEventHandler_Impl,
    IUIAutomationPropertyChangedEventHandler, IUIAutomationPropertyChangedEventHandler_Impl,
    IUIAutomationStructureChangedEventHandler, IUIAutomationStructureChangedEventHandler_Impl,
    StructureChangeType, UIA_EVENT_ID, UIA_PROPERTY_ID,
};
use windows::core::{Ref, implement};

use super::super::util::rect_from;
use super::Mta;
use crate::apptext::Change;
use crate::shared::Shared;

#[derive(Debug, Clone, Copy)]
pub(super) enum Ev {
    Window(WindowId, Change),
    Focus { pid: u32, rect: Rect },
}

/// Gate shared by the event handlers: a full queue means "everything may
/// have changed".
pub(super) struct EventSink {
    pub(super) tx: Sender<Ev>,
    pub(super) overflow: Arc<AtomicBool>,
    pub(super) shared: Arc<Shared>,
}

impl EventSink {
    pub(super) fn send(&self, ev: Ev) {
        self.shared
            .stats
            .uia_text_events
            .fetch_add(1, Ordering::Relaxed);
        if self.tx.try_send(ev).is_err() {
            self.overflow.store(true, Ordering::Release);
        }
    }
}

/// Change events for one window. Called on UIA's threads: only sends a note.
#[implement(
    IUIAutomationEventHandler,
    IUIAutomationStructureChangedEventHandler,
    IUIAutomationPropertyChangedEventHandler
)]
pub(super) struct WindowEvents {
    pub(super) window: WindowId,
    pub(super) sink: EventSink,
}

impl IUIAutomationEventHandler_Impl for WindowEvents_Impl {
    fn HandleAutomationEvent(
        &self,
        _sender: Ref<IUIAutomationElement>,
        _eventid: UIA_EVENT_ID,
    ) -> windows::core::Result<()> {
        self.sink.send(Ev::Window(self.window, Change::Text));
        Ok(())
    }
}

impl IUIAutomationStructureChangedEventHandler_Impl for WindowEvents_Impl {
    fn HandleStructureChangedEvent(
        &self,
        _sender: Ref<IUIAutomationElement>,
        _changetype: StructureChangeType,
        _runtimeid: *const SAFEARRAY,
    ) -> windows::core::Result<()> {
        self.sink.send(Ev::Window(self.window, Change::Structure));
        Ok(())
    }
}

impl IUIAutomationPropertyChangedEventHandler_Impl for WindowEvents_Impl {
    fn HandlePropertyChangedEvent(
        &self,
        _sender: Ref<IUIAutomationElement>,
        _propertyid: UIA_PROPERTY_ID,
        _newvalue: &VARIANT,
    ) -> windows::core::Result<()> {
        self.sink.send(Ev::Window(self.window, Change::Scroll));
        Ok(())
    }
}

#[implement(IUIAutomationFocusChangedEventHandler)]
pub(super) struct FocusEvents {
    pub(super) sink: EventSink,
}

impl IUIAutomationFocusChangedEventHandler_Impl for FocusEvents_Impl {
    fn HandleFocusChangedEvent(
        &self,
        sender: Ref<IUIAutomationElement>,
    ) -> windows::core::Result<()> {
        // Cached reads only (the cache request carries pid and bounds).
        if let Some(e) = sender.as_ref() {
            let pid = unsafe { e.CachedProcessId() }.unwrap_or(0) as u32;
            let rect = unsafe { e.CachedBoundingRectangle() }
                .map(rect_from)
                .unwrap_or_default();
            self.sink.send(Ev::Focus { pid, rect });
        }
        Ok(())
    }
}

pub(super) struct Registration {
    pub(super) root: Mta<IUIAutomationElement>,
    pub(super) text: Mta<IUIAutomationEventHandler>,
    pub(super) structure: Mta<IUIAutomationStructureChangedEventHandler>,
    pub(super) property: Mta<IUIAutomationPropertyChangedEventHandler>,
}
