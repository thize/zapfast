//! The call flows through the whole window: the demo plays the worker, the
//! shell and its views are the real ones, headless.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{Entity, TestAppContext, VisualTestContext};
use zapfast::calls::CallPhase;

use crate::bench::Stats;
use crate::demo::{self, ANA, BRUNO, CAMILA, FAMILY};
use crate::shell::Shell;
use crate::state::StoreEvent;
use crate::views::call_log::Arrow;
use crate::views::testing::{Demo, launch};

fn window(cx: &mut TestAppContext) -> (Demo, Entity<Shell>, &mut VisualTestContext) {
    let demo = launch(cx, true);
    let store = demo.store.clone();
    let (shell, cx) = cx
        .add_window_view(move |window, cx| Shell::new(store, Stats::new(), Some(true), window, cx));
    (demo, shell, cx)
}

fn draw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
}

fn phase(demo: &Demo, cx: &mut VisualTestContext) -> Option<CallPhase> {
    demo.store.read_with(cx, |store, cx| {
        store.calls.read(cx).call().map(|call| call.phase)
    })
}

/// What the store says beyond a repaint, written down.
fn watch(
    demo: &Demo,
    cx: &mut VisualTestContext,
) -> (Rc<RefCell<Vec<String>>>, gpui::Subscription) {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let subscription = cx.update(|_, cx| {
        let seen = seen.clone();
        cx.subscribe(&demo.store, move |_, event: &StoreEvent, _| {
            seen.borrow_mut().push(format!("{event:?}"))
        })
    });
    (seen, subscription)
}

#[gpui::test]
fn a_call_from_the_header_is_placed_shown_muted_and_hung_up(cx: &mut TestAppContext) {
    let (demo, shell, cx) = window(cx);
    let store = demo.store.clone();
    store.update(cx, |store, cx| store.open_chat(Some(ANA.to_owned()), cx));
    draw(cx);
    let panel = shell
        .read_with(cx, |shell, _| shell.panel().cloned())
        .expect("the chat is open");
    assert!(!shell.read_with(cx, |shell, _| shell.call_visible()));

    // The header's voice button places the call: on screen at once, up once
    // the demo's worker says so.
    panel.update(cx, |panel, cx| panel.call(false, cx));
    assert_eq!(
        phase(&demo, cx),
        Some(CallPhase::Placing),
        "drawn this frame"
    );
    assert!(shell.read_with(cx, |shell, _| shell.call_visible()));
    draw(cx);
    assert_eq!(phase(&demo, cx), Some(CallPhase::Active));
    let screen = shell.read_with(cx, |shell, _| shell.call_screen().clone());
    assert!(
        screen.read_with(cx, |screen, _| screen.clock_running()),
        "the clock runs while the call is up"
    );

    // A second call is refused while one is up.
    let (notices, _watch) = watch(&demo, cx);
    store.update(cx, |store, cx| store.place_call(BRUNO, false, cx));
    assert!(notices.borrow().iter().any(|n| n.contains("Desligue")));

    // Muting reaches the worker and comes back in the call's state.
    store.update(cx, |store, _| store.set_call_muted(true));
    draw(cx);
    assert!(store.read_with(cx, |store, cx| store.calls.read(cx).call().unwrap().muted));

    // Hanging up takes the screen down at once, and the worker's last
    // snapshot does not bring it back.
    store.update(cx, |store, cx| store.hang_up(cx));
    assert_eq!(phase(&demo, cx), None);
    assert!(!shell.read_with(cx, |shell, _| shell.call_visible()));
    draw(cx);
    assert_eq!(phase(&demo, cx), None);
    assert!(
        !screen.read_with(cx, |screen, _| screen.clock_running()),
        "an idle window has no timer"
    );
}

#[gpui::test]
fn a_video_call_has_pictures_that_go_with_it(cx: &mut TestAppContext) {
    let (demo, shell, cx) = window(cx);
    let store = demo.store.clone();
    store.update(cx, |store, cx| store.place_call(ANA, true, cx));
    draw(cx);
    let pictures = store.read_with(cx, |store, _| store.call_pictures.clone());
    pictures.read_with(cx, |p, _| {
        assert!(p.local().is_some() && p.remote().is_some());
    });
    assert!(shell.read_with(cx, |shell, _| shell.call_visible()));

    store.update(cx, |store, cx| store.hang_up(cx));
    draw(cx);
    pictures.read_with(cx, |p, _| {
        assert!(p.local().is_none() && p.remote().is_none());
    });
}

#[gpui::test]
fn a_call_to_us_rings_with_a_card_and_is_answered_or_declined(cx: &mut TestAppContext) {
    let (demo, shell, cx) = window(cx);
    let store = demo.store.clone();
    let (seen, _watch) = watch(&demo, cx);
    let rings = |seen: &Rc<RefCell<Vec<String>>>| {
        seen.borrow()
            .iter()
            .filter(|event| event.starts_with("CallRinging"))
            .count()
    };

    demo::incoming_call(&demo.injector, BRUNO, true);
    draw(cx);
    assert_eq!(phase(&demo, cx), Some(CallPhase::Incoming));
    assert_eq!(rings(&seen), 1);
    assert!(shell.read_with(cx, |shell, _| shell.call_visible()));
    let tone = store.read_with(cx, |store, cx| store.calls.read(cx).tone());
    assert_eq!(tone, Some(zapfast::call_tones::Tone::Ringtone));

    // Answering sends one command; the worker puts the call up with video.
    store.update(cx, |store, cx| {
        store.answer_call(cx);
        store.answer_call(cx);
    });
    draw(cx);
    assert_eq!(phase(&demo, cx), Some(CallPhase::Active));
    let pictures = store.read_with(cx, |store, _| store.call_pictures.clone());
    assert!(pictures.read_with(cx, |p, _| p.remote().is_some()));
    let tone = store.read_with(cx, |store, cx| store.calls.read(cx).tone());
    assert_eq!(tone, None, "the ringtone stops");
    store.update(cx, |store, cx| store.hang_up(cx));
    draw(cx);

    // Declining takes the card away at once.
    demo::incoming_call(&demo.injector, ANA, false);
    draw(cx);
    assert_eq!(phase(&demo, cx), Some(CallPhase::Incoming));
    store.update(cx, |store, cx| store.decline_call(cx));
    assert_eq!(phase(&demo, cx), None);
    draw(cx);
    assert!(!shell.read_with(cx, |shell, _| shell.call_visible()));
    assert_eq!(rings(&seen), 2);
}

#[gpui::test]
fn a_group_call_shows_its_people(cx: &mut TestAppContext) {
    let (demo, _shell, cx) = window(cx);
    let store = demo.store.clone();
    assert!(zapfast::calls::group_calls_enabled());
    store.update(cx, |store, cx| store.place_call(FAMILY, false, cx));
    draw(cx);
    store.read_with(cx, |store, cx| {
        let call = store.calls.read(cx).call().unwrap();
        assert_eq!(call.group.as_ref().unwrap().participants.len(), 3);
    });
}

#[gpui::test]
fn the_call_history_lists_the_entries_opens_a_chat_and_calls_back(cx: &mut TestAppContext) {
    let (demo, shell, cx) = window(cx);
    let store = demo.store.clone();
    cx.update(|window, cx| shell.update(cx, |shell, cx| shell.open_call_log(window, cx)));
    draw(cx);
    let page = shell
        .read_with(cx, |shell, _| shell.call_log().cloned())
        .expect("the page opened");
    let lines = page.read_with(cx, |page, _| page.lines().to_vec());
    assert_eq!(lines.len(), demo::call_log().len());
    assert_eq!(lines[0].name, "Ana Souza");
    assert_eq!(lines[0].arrow, Arrow::Outgoing);
    assert!(lines[1].bad && lines[1].video, "Bruno's missed video call");

    // A call back goes out as the kind of call it was, and the page closes.
    page.update(cx, |page, cx| page.call_back(1, true, cx));
    draw(cx);
    assert!(shell.read_with(cx, |shell, _| shell.call_log().is_none()));
    store.read_with(cx, |store, cx| {
        let call = store.calls.read(cx).call().unwrap();
        assert_eq!((call.chat.as_str(), call.video), (BRUNO, true));
    });
    store.update(cx, |store, cx| store.hang_up(cx));

    // A click on a row opens its chat; Escape leaves without choosing.
    cx.update(|window, cx| shell.update(cx, |shell, cx| shell.open_call_log(window, cx)));
    draw(cx);
    let page = shell
        .read_with(cx, |shell, _| shell.call_log().cloned())
        .unwrap();
    page.update(cx, |page, cx| page.open(2, cx));
    draw(cx);
    assert_eq!(
        store.read_with(cx, |store, cx| store.chats.read(cx).open.clone()),
        Some(CAMILA.to_owned())
    );
    cx.update(|window, cx| shell.update(cx, |shell, cx| shell.open_call_log(window, cx)));
    draw(cx);
    cx.simulate_keystrokes("escape");
    draw(cx);
    assert!(shell.read_with(cx, |shell, _| shell.call_log().is_none()));
}
