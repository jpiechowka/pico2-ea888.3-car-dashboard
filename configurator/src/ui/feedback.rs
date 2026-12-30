//! Shared actions and transient Studio feedback. Keep recovery actions usable while other work runs.
//!
//! [Status announcements](https://www.w3.org/WAI/WCAG22/Understanding/status-messages.html)
//! stay mounted and do not take focus. Only successful confirmations expire.

use super::idb::Deadline;
use super::{
    AnyView,
    AriaAttributes as _,
    ClassAttribute as _,
    ElementChild as _,
    GetUntracked as _,
    GetValue as _,
    GlobalAttributes as _,
    IntoAny as _,
    IsDisposed as _,
    LocalStorage,
    OnAttribute as _,
    RwSignal,
    Set as _,
    SetValue as _,
    StoredValue,
    With as _,
    WithUntracked as _,
    browser_warning,
    ev,
    html,
    untrack_with_diagnostics,
};

/// An action can wait for its own operation or be blocked by another owner.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Availability {
    /// An activation can run synchronously in the current user gesture.
    Ready,
    /// Another operation or a validation rule prevents activation.
    Blocked,
    /// This action owns an operation that has not settled.
    Busy,
}

impl Availability {
    /// Return the idle state for a control with a validation or ownership barrier `blocked`.
    pub(super) const fn idle(blocked: bool) -> Self { if blocked { Self::Blocked } else { Self::Ready } }
}

/// Return a native button with `class`, reactive `label` and an independent `pending` label.
///
/// Check `state` again on activation before invoking `run` synchronously. A queued
/// event can precede Leptos updating the DOM. Keep cancellation on its own gate.
pub(super) fn button(
    class: &'static str,
    label: impl Fn() -> &'static str + Send + Sync + 'static,
    pending: &'static str,
    state: impl Fn() -> Availability + Copy + Send + Sync + 'static,
    run: impl Fn() + 'static,
) -> AnyView {
    html::button()
        .r#type("button")
        .class(class)
        .disabled(move || state() != Availability::Ready)
        .aria_busy(move || if state() == Availability::Busy { "true" } else { "false" })
        .on(ev::click, move |_| {
            if untrack_with_diagnostics(state) == Availability::Ready {
                run();
            }
        })
        .child(move || {
            if state() == Availability::Busy {
                pending
            } else {
                label()
            }
        })
        .into_any()
}

/// Presentation intent, independent of debug log level. Messages are never parsed.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tone {
    /// Persistent context, including guidance for repairing a draft.
    Notice,
    /// Confirmed local action or explicitly qualified download initiation.
    Success,
    /// Failed operation with a persistent recovery message.
    Error,
}

impl Tone {
    /// Return the short visible status and its style for this intent.
    const fn label(self) -> &'static str {
        match self {
            Self::Notice => "Notice",
            Self::Success => "Done",
            Self::Error => "Error",
        }
    }
}

/// One notice owner per Studio mount. Replacement cancels the previous timer.
#[derive(Clone, Copy)]
pub(super) struct Toast {
    /// A single current message. Empty text hides the surface.
    current: RwSignal<(Tone, String)>,
    /// A focused or hovered toast stays available to read through replacements.
    hovered: StoredValue<bool>,
    /// Keyboard focus is independent of pointer movement.
    focused: StoredValue<bool>,
    /// Owned timeout, cleared on replacement, hover, focus and disposal.
    expiry: StoredValue<Option<Deadline>, LocalStorage>,
}

impl Toast {
    /// Return a fresh notification owner. Keep any startup `message` visible until dismissed.
    pub(super) fn new(message: String) -> Self {
        Self {
            current: RwSignal::new((Tone::Notice, message)),
            expiry: StoredValue::new_local(None),
            hovered: StoredValue::new(false),
            focused: StoredValue::new(false),
        }
    }

    /// Return whether the owning Studio has been unmounted.
    pub(super) fn is_disposed(self) -> bool { self.current.is_disposed() }

    /// Return whether the last action supplied no detail, without subscribing.
    pub(super) fn empty(self) -> bool { self.current.try_with_untracked(|item| item.1.is_empty()) == Some(true) }

    /// Return the current feedback text for the owning panel without subscribing to future messages.
    pub(super) fn get_untracked(self) -> String { self.current.get_untracked().1 }

    /// Cancel automatic dismissal without clearing the message. Keep the text available for reading.
    fn keep(self) {
        if !self.expiry.is_disposed() {
            self.expiry.set_value(None);
        }
    }

    /// Retire the last timeout before publishing `message` with `tone`. Ignore unmounted callbacks.
    fn show(
        self,
        tone: Tone,
        message: String,
    ) {
        self.keep();
        if !self.is_disposed() {
            if message.is_empty() {
                self.hovered.set_value(false);
                self.focused.set_value(false);
            }
            self.current.set((tone, message));
        }
    }

    /// Show persistent contextual `message`, or dismiss for an empty string.
    pub(super) fn set(
        self,
        message: String,
    ) {
        self.show(Tone::Notice, message);
    }

    /// Report a failure `message` without timing out the recovery guidance.
    pub(super) fn error(
        self,
        message: String,
    ) {
        self.show(Tone::Error, message);
    }

    /// Show `message` for six seconds of browser timer progress. A timer failure leaves a dismissible result.
    pub(super) fn success(
        self,
        message: String,
    ) {
        self.show(Tone::Success, message);
        if self.is_disposed() || self.hovered.get_value() || self.focused.get_value() {
            return;
        }
        match Deadline::new(6_000, move || {
            if !self.is_disposed() {
                self.current.set((Tone::Notice, String::new()));
            }
        }) {
            Ok(timer) => self.expiry.set_value(Some(timer)),
            Err(_timer) => browser_warning("Confirmation timer unavailable. Dismiss the notice manually."),
        }
    }

    /// Return the shared, dismissible toast. Keep speech separate from the close button.
    pub(super) fn view(self) -> AnyView {
        let live = html::div()
            .class("studio-announcement")
            .role("status")
            .aria_atomic("true")
            .child(move || {
                self.current.with(|item| {
                    if item.1.is_empty() {
                        String::new()
                    } else {
                        format!("{}. {}", item.0.label(), item.1)
                    }
                })
            });
        let surface = html::div()
            .class(move || {
                self.current.with(|item| {
                    match item.0 {
                        Tone::Notice => "notice",
                        Tone::Success => "notice notice-success",
                        Tone::Error => "notice notice-error",
                    }
                })
            })
            .hidden(move || self.current.with(|item| item.1.is_empty()))
            .on(ev::pointerenter, move |_| {
                self.keep();
                self.hovered.set_value(true);
            })
            .on(ev::focusin, move |_| {
                self.keep();
                self.focused.set_value(true);
            })
            .on(ev::pointerleave, move |_| self.hovered.set_value(false))
            .on(ev::focusout, move |_| self.focused.set_value(false))
            .child(
                html::div()
                    .aria_hidden("true")
                    .child(html::strong().child(move || self.current.with(|item| item.0.label())))
                    .child(html::span().child(move || self.current.with(|item| item.1.clone()))),
            )
            .child(
                html::button()
                    .r#type("button")
                    .aria_label("Dismiss notice")
                    .on(ev::click, move |_| self.set(String::new()))
                    .child("\u{d7}"),
            )
            .into_any();
        (live, surface).into_any()
    }
}
