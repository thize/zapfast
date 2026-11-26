//! The emoji panel over the composer: the emoji of Unicode's own list in its
//! groups, a search box (by English name or shortcode: the list has no other
//! language), and the ones used last. A click hands the emoji to the pane,
//! which puts it in the message box; the panel stays open for more.

use std::ops::Range;

use emojis::{Emoji, EmojiVersion, Group};
use gpui::{
    AnyElement, AppContext as _, Context, CursorStyle, Entity, EventEmitter, Global,
    InteractiveElement, IntoElement, ParentElement, Render, Role, ScrollStrategy, SharedString,
    StatefulInteractiveElement, Styled, Subscription, UniformListScrollHandle, Window, div, px,
    uniform_list,
};
use gpui_component::input::{Input, InputEvent, InputState};

use crate::ui::{icon, palette};

/// The newest emoji the system fonts are taken to draw: Segoe UI Emoji and
/// Apple Color Emoji have both had Emoji 15.0 for a while. A newer emoji would
/// show as an empty box, so it is left out until the app carries a font.
pub const MAX_VERSION: EmojiVersion = EmojiVersion::new(15, 0);
pub const COLUMNS: usize = 8;
pub const PANEL_HEIGHT: f32 = 320.0;
const CELL: f32 = 40.0;
/// Recent emoji kept.
const RECENT: usize = 16;

/// The emoji used last, newest first, shared by every chat.
#[derive(Default)]
pub struct RecentEmoji(pub Vec<String>);

impl Global for RecentEmoji {}

/// What the panel asks of the pane around it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EmojiEvent {
    Picked(String),
    Close,
}

impl EventEmitter<EmojiEvent> for EmojiPicker {}

/// One line of the panel's list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Row {
    Header(&'static str),
    Emoji(Vec<&'static str>),
}

fn offered(emoji: &Emoji) -> bool {
    emoji.emoji_version() <= MAX_VERSION
}

/// The name a group has in the panel.
pub fn group_name(group: Group) -> &'static str {
    match group {
        Group::SmileysAndEmotion => "Carinhas e emoções",
        Group::PeopleAndBody => "Pessoas e corpo",
        Group::AnimalsAndNature => "Animais e natureza",
        Group::FoodAndDrink => "Comidas e bebidas",
        Group::TravelAndPlaces => "Viagens e lugares",
        Group::Activities => "Atividades",
        Group::Objects => "Objetos",
        Group::Symbols => "Símbolos",
        Group::Flags => "Bandeiras",
    }
}

/// The emoji that stands for a group on its tab.
pub fn group_icon(group: Group) -> &'static str {
    match group {
        Group::SmileysAndEmotion => "😀",
        Group::PeopleAndBody => "👋",
        Group::AnimalsAndNature => "🐻",
        Group::FoodAndDrink => "🍔",
        Group::TravelAndPlaces => "🚗",
        Group::Activities => "⚽",
        Group::Objects => "💡",
        Group::Symbols => "❤",
        Group::Flags => "🏁",
    }
}

fn chunk(emojis: impl Iterator<Item = &'static str>) -> impl Iterator<Item = Row> {
    let mut emojis = emojis.peekable();
    std::iter::from_fn(move || {
        emojis.peek()?;
        Some(Row::Emoji(emojis.by_ref().take(COLUMNS).collect()))
    })
}

/// The lines of the list for `query` (empty for the whole list): with a
/// query one group of matches, without it the recent ones and then every group.
/// The second value is the line each group starts at, for the tabs.
pub fn rows(query: &str, recent: &[String]) -> (Vec<Row>, Vec<(Group, usize)>) {
    let needle = query.trim().to_lowercase();
    let mut rows = Vec::new();
    let mut starts = Vec::new();
    if !needle.is_empty() {
        let found = emojis::iter().filter(|e| offered(e)).filter(|e| {
            e.name().to_lowercase().contains(&needle)
                || e.shortcodes().any(|code| code.contains(&needle))
        });
        let found: Vec<Row> = chunk(found.map(Emoji::as_str)).collect();
        if !found.is_empty() {
            rows.push(Row::Header("Resultados"));
            rows.extend(found);
        }
        return (rows, starts);
    }
    let recent: Vec<&'static str> = recent
        .iter()
        .filter_map(|text| emojis::get(text))
        .filter(|e| offered(e))
        .map(Emoji::as_str)
        .collect();
    if !recent.is_empty() {
        rows.push(Row::Header("Recentes"));
        rows.extend(chunk(recent.into_iter()));
    }
    for group in Group::iter() {
        starts.push((group, rows.len()));
        rows.push(Row::Header(group_name(group)));
        rows.extend(chunk(
            group.emojis().filter(|e| offered(e)).map(Emoji::as_str),
        ));
    }
    (rows, starts)
}

pub struct EmojiPicker {
    input: Entity<InputState>,
    rows: Vec<Row>,
    starts: Vec<(Group, usize)>,
    scroll: UniformListScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl EmojiPicker {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Pesquisar emoji"));
        let on_input = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) {
                this.refresh(cx);
                cx.notify();
            }
        });
        let mut this = Self {
            input,
            rows: Vec::new(),
            starts: Vec::new(),
            scroll: UniformListScrollHandle::new(),
            _subscriptions: vec![on_input],
        };
        this.refresh(cx);
        this
    }

    fn recent(cx: &gpui::App) -> Vec<String> {
        cx.try_global::<RecentEmoji>()
            .map(|recent| recent.0.clone())
            .unwrap_or_default()
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let query = self.input.read(cx).value().to_string();
        (self.rows, self.starts) = rows(&query, &Self::recent(cx));
    }

    /// The lines shown (tests).
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    pub fn input(&self) -> &Entity<InputState> {
        &self.input
    }

    /// Hands `emoji` to the pane and remembers it as the newest recent one.
    pub fn pick(&mut self, emoji: &str, cx: &mut Context<Self>) {
        let recent = cx.default_global::<RecentEmoji>();
        recent.0.retain(|known| known != emoji);
        recent.0.insert(0, emoji.to_owned());
        recent.0.truncate(RECENT);
        cx.emit(EmojiEvent::Picked(emoji.to_owned()));
    }

    /// Scrolls the list to the start of `group`.
    pub fn show_group(&mut self, group: Group, cx: &mut Context<Self>) {
        if let Some(&(_, line)) = self.starts.iter().find(|(g, _)| *g == group) {
            self.scroll.scroll_to_item(line, ScrollStrategy::Top);
            cx.notify();
        }
    }

    fn lines(&mut self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let p = palette(cx);
        range
            .filter_map(|index| {
                let row = self.rows.get(index)?.clone();
                Some(match row {
                    Row::Header(title) => div()
                        .h(px(CELL))
                        .flex()
                        .items_end()
                        .pb(px(4.))
                        .px(px(14.))
                        .text_size(px(12.5))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(p.secondary)
                        .child(title)
                        .into_any_element(),
                    Row::Emoji(emojis) => div()
                        .h(px(CELL))
                        .flex()
                        .px(px(8.))
                        .children(emojis.into_iter().enumerate().map(|(column, text)| {
                            div()
                                .id(("emoji", index * COLUMNS + column))
                                .role(Role::Button)
                                .aria_label(
                                    emojis::get(text)
                                        .map_or(text, |emoji| emoji.name())
                                        .to_owned(),
                                )
                                .flex()
                                .flex_none()
                                .items_center()
                                .justify_center()
                                .size(px(CELL))
                                .rounded(px(8.))
                                .text_size(px(24.))
                                .cursor(CursorStyle::PointingHand)
                                .hover(|s| s.bg(p.surface_hover))
                                .on_click(cx.listener(move |this, _, _, cx| this.pick(text, cx)))
                                .child(text)
                        }))
                        .into_any_element(),
                })
            })
            .collect()
    }
}

impl Render for EmojiPicker {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let searching = !self.input.read(cx).value().trim().is_empty();
        let count = self.rows.len();
        div()
            .id("emoji-picker")
            .role(Role::Group)
            .aria_label("Emoji")
            .flex_none()
            .h(px(PANEL_HEIGHT))
            .flex()
            .flex_col()
            .bg(p.panel)
            .border_t_1()
            .border_color(p.outline)
            .on_key_down(cx.listener(|_, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.emit(EmojiEvent::Close);
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(12.))
                    .py(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .h(px(34.))
                            .px(px(12.))
                            .rounded(px(10.))
                            .bg(p.surface)
                            .text_color(p.text)
                            .text_size(px(14.))
                            .child(icon("icons/search.svg", 18., p.secondary))
                            .child(
                                div().flex_1().min_w_0().child(
                                    Input::new(&self.input).appearance(false).bordered(false),
                                ),
                            ),
                    )
                    .children((!searching).then(|| {
                        div()
                            .flex()
                            .gap(px(2.))
                            .children(Group::iter().map(|group| {
                                div()
                                    .id(("emoji-group", group as usize))
                                    .role(Role::Button)
                                    .aria_label(group_name(group))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(30.))
                                    .rounded_full()
                                    .text_size(px(16.))
                                    .cursor(CursorStyle::PointingHand)
                                    .hover(|s| s.bg(p.surface_hover))
                                    .on_click(
                                        cx.listener(move |this, _, _, cx| {
                                            this.show_group(group, cx)
                                        }),
                                    )
                                    .child(group_icon(group))
                            }))
                    })),
            )
            .child(div().flex_1().min_h_0().child(if count == 0 {
                div()
                    .flex()
                    .justify_center()
                    .pt(px(32.))
                    .text_size(px(14.))
                    .text_color(p.secondary)
                    .child(SharedString::from("Nenhum emoji encontrado"))
                    .into_any_element()
            } else {
                uniform_list(
                    "emoji-lines",
                    count,
                    cx.processor(|this, range: Range<usize>, _, cx| this.lines(range, cx)),
                )
                .track_scroll(&self.scroll)
                .size_full()
                .into_any_element()
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(rows: &[Row]) -> Vec<&'static str> {
        rows.iter()
            .flat_map(|row| match row {
                Row::Emoji(emojis) => emojis.clone(),
                Row::Header(_) => Vec::new(),
            })
            .collect()
    }

    #[test]
    fn the_whole_list_is_in_groups_and_leaves_out_what_fonts_may_lack() {
        let (rows, starts) = rows("", &[]);
        assert_eq!(starts.len(), 9, "a tab for each group");
        assert_eq!(rows[0], Row::Header("Carinhas e emoções"));
        assert!(starts.windows(2).all(|w| w[0].1 < w[1].1));
        let all = flat(&rows);
        assert!(all.contains(&"😀") && all.contains(&"🙏"));
        // Emoji 16 and later are out; skin tones other than the default too.
        assert!(
            all.iter()
                .all(|text| emojis::get(text).unwrap().emoji_version() <= MAX_VERSION)
        );
        assert!(!all.contains(&"👋🏽"));
        // Full lines of eight, but the last of a group.
        for row in &rows {
            if let Row::Emoji(line) = row {
                assert!(line.len() <= COLUMNS && !line.is_empty());
            }
        }
    }

    #[test]
    fn a_search_finds_by_name_or_shortcode_in_one_group() {
        let (rows, starts) = rows("heart", &[]);
        assert!(starts.is_empty());
        assert_eq!(rows[0], Row::Header("Resultados"));
        assert!(flat(&rows).contains(&"❤️"));
        let (by_code, _) = rows_for("thumbsup");
        assert!(flat(&by_code).contains(&"👍"));
        let (none, _) = rows_for("zzzzzzzz");
        assert!(none.is_empty());
    }

    fn rows_for(query: &str) -> (Vec<Row>, Vec<(Group, usize)>) {
        rows(query, &[])
    }

    #[test]
    fn recent_ones_come_first_and_unknown_ones_are_dropped() {
        let recent = vec!["🙏".to_owned(), "not an emoji".to_owned(), "😂".to_owned()];
        let (rows, starts) = rows("", &recent);
        assert_eq!(rows[0], Row::Header("Recentes"));
        assert_eq!(rows[1], Row::Emoji(vec!["🙏", "😂"]));
        // The tabs still point at their groups, below the recent ones.
        assert!(starts[0].1 > 1);
    }
}
