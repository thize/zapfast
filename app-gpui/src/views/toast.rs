//! The short notice at the bottom of the window: what `StoreEvent::Error`,
//! `Info` and `SendRefused` say to the reader. One at a time, the newest
//! replacing the one on screen, gone after [`LIFETIME`] (one sleeping timer
//! per notice, nothing runs while there is none) or at a click.

use std::time::Duration;

use gpui::{
    AnyElement, InteractiveElement, IntoElement, MouseButton, ParentElement, Role, SharedString,
    StatefulInteractiveElement, Styled, div, hsla, px,
};
use zapfast::backend::Refusal;

use crate::palette::Palette;
use crate::state::StoreEvent;

/// How long a notice stays.
pub const LIFETIME: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastKind {
    Info,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Toast {
    pub text: String,
    pub kind: ToastKind,
}

impl Toast {
    /// The notice a store event asks for, if it asks for one.
    pub fn from_event(event: &StoreEvent) -> Option<Self> {
        match event {
            StoreEvent::Error(text) if !text.trim().is_empty() => Some(Self {
                text: text.clone(),
                kind: ToastKind::Error,
            }),
            StoreEvent::Info(text) if !text.trim().is_empty() => Some(Self {
                text: text.clone(),
                kind: ToastKind::Info,
            }),
            StoreEvent::SendRefused { reason, .. } => Some(Self {
                text: refusal_text(*reason).to_owned(),
                kind: ToastKind::Error,
            }),
            _ => None,
        }
    }
}

/// What a refused send says.
pub fn refusal_text(reason: Refusal) -> &'static str {
    match reason {
        Refusal::Blocked => "Você bloqueou este contato. Desbloqueie para enviar.",
        Refusal::Offline => "Sem conexão com o WhatsApp. A mensagem não foi enviada.",
        Refusal::QuoteUnavailable => "Não foi possível responder a essa mensagem.",
        Refusal::UnsupportedViewOnce => "Uma mensagem de visualização única leva só uma foto.",
    }
}

/// The notice drawn over the bottom of the window; `on_dismiss` runs at a click.
pub fn element(
    toast: &Toast,
    palette: Palette,
    on_dismiss: impl Fn(&mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let bar = match toast.kind {
        ToastKind::Info => palette.accent,
        ToastKind::Error => hsla(0., 0.72, 0.52, 1.),
    };
    div()
        .absolute()
        .bottom(px(28.))
        .left_0()
        .right_0()
        .flex()
        .justify_center()
        .child(
            div()
                .id("toast")
                .role(Role::Alert)
                .aria_label(SharedString::from(toast.text.clone()))
                .max_w(px(520.))
                .flex()
                .overflow_hidden()
                .rounded(px(8.))
                .bg(palette.surface)
                .border_1()
                .border_color(palette.outline)
                .shadow_lg()
                .cursor(gpui::CursorStyle::PointingHand)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, window, cx| on_dismiss(window, cx))
                .child(div().w(px(4.)).flex_none().bg(bar))
                .child(
                    div()
                        .px(px(14.))
                        .py(px(10.))
                        .text_size(px(14.))
                        .line_height(px(19.))
                        .text_color(palette.text)
                        .child(SharedString::from(toast.text.clone())),
                ),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::StoreEvent;

    #[test]
    fn errors_and_infos_become_notices_and_blank_ones_do_not() {
        let error = Toast::from_event(&StoreEvent::Error("deu ruim".into())).unwrap();
        assert_eq!(error.kind, ToastKind::Error);
        assert_eq!(error.text, "deu ruim");
        let info = Toast::from_event(&StoreEvent::Info("pronto".into())).unwrap();
        assert_eq!(info.kind, ToastKind::Info);
        assert!(Toast::from_event(&StoreEvent::Error("  ".into())).is_none());
    }

    #[test]
    fn every_refusal_has_its_own_words() {
        let all = [
            Refusal::Blocked,
            Refusal::Offline,
            Refusal::QuoteUnavailable,
            Refusal::UnsupportedViewOnce,
        ];
        let texts: std::collections::HashSet<_> = all.into_iter().map(refusal_text).collect();
        assert_eq!(texts.len(), all.len());
    }
}
