//! A card an extension shows under an agent session's transcript
//! (`show-card`): a title, Markdown, a few lines of code with what was added
//! and removed marked, choices to click and a note after them. Kuana draws
//! it; the extension only says what's on it, hears which choice was clicked
//! (`card-answered`) or that the user closed it (`card-closed`), and answers
//! with another card or none. It never takes the keyboard: the user may be
//! typing their next prompt.

use std::{collections::HashSet, rc::Rc};

use gpui::{
    AnyElement, App, Div, FontWeight, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};

use crate::{
    assets::Icon,
    extensions::ui_host::Tone,
    markdown_preview::{self, Block, Draw},
    theme::Theme,
    ui::{HoverFill as _, icon_button, icon_el, one_line, tooltip_view},
};

/// The most lines of code and choices a card shows; the rest is left out.
pub const MAX_LINES: usize = 60;
pub const MAX_CHOICES: usize = 8;
pub const MAX_ACTIONS: usize = 6;
/// The most text (in bytes) one of its Markdown parts may be.
pub const MAX_TEXT: usize = 16 << 10;
/// How tall a card gets, in pixels and as a part of the window, so the
/// transcript stays in sight. In a taller one the text and code scroll, and
/// the choices stay where they can be seen and clicked.
const MAX_HEIGHT: f32 = 460.;
const MAX_PART: f32 = 0.55;
/// The most of a card its choices and note take, before they scroll too.
const MAX_ANSWERS: f32 = 0.7;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineChange {
    Same,
    Added,
    Removed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub id: String,
    pub label: String,
    /// `Success` and `Error` show an answer's right and wrong choices.
    pub tone: Tone,
}

/// What an extension puts on a card (`show-card`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Card {
    pub title: String,
    /// Dim text after the title.
    pub detail: Option<String>,
    /// Markdown.
    pub text: String,
    /// What the code is (a file's name), over its lines.
    pub code_title: Option<String>,
    pub code: Vec<(LineChange, String)>,
    pub choices: Vec<Choice>,
    /// Markdown after the choices.
    pub note: Option<String>,
    /// Small buttons in a row at the end.
    pub actions: Vec<Choice>,
    /// A small button beside the close button.
    pub corner: Option<Choice>,
}

impl Card {
    /// Refuses a card that couldn't be shown whole where that matters (its
    /// text, two choices by one id), and cuts its code to `MAX_LINES`.
    pub fn checked(mut self) -> Result<Card, String> {
        if self.title.trim().is_empty() {
            return Err("the card needs a title".into());
        }
        if self.text.len() > MAX_TEXT || self.note.as_ref().is_some_and(|n| n.len() > MAX_TEXT) {
            return Err(format!("the card's text is over {} KB", MAX_TEXT >> 10));
        }
        if self.choices.len() > MAX_CHOICES {
            return Err(format!("a card has at most {MAX_CHOICES} choices"));
        }
        if self.actions.len() > MAX_ACTIONS {
            return Err(format!("a card has at most {MAX_ACTIONS} actions"));
        }
        let mut ids = HashSet::new();
        if let Some(twice) = self.choices.iter().chain(&self.actions).chain(&self.corner).find(|c| !ids.insert(&c.id)) {
            return Err(format!("two of the card's choices have the id {}", twice.id));
        }
        self.code.truncate(MAX_LINES);
        Ok(self)
    }
}

/// A card as a session shows it: whose it is, and its Markdown read once.
pub struct ShownCard {
    pub extension: String,
    /// The extension's name, shown on the card: the words are its, not Kuana's.
    pub from: SharedString,
    pub card: Card,
    text: Vec<Block>,
    note: Vec<Block>,
}

/// Gives way before its neighbours when there isn't room for all.
fn cut_first(mut el: Div) -> Div {
    el.style().flex_shrink = Some(10_000.);
    el
}

/// The color of a small button's label.
fn label_color(tone: Tone, theme: &Theme) -> Hsla {
    match tone {
        Tone::Normal => theme.accent,
        Tone::Muted => theme.text_muted,
        Tone::Success => theme.success,
        Tone::Warning => theme.warning,
        Tone::Error => theme.error,
    }
    .into()
}

impl ShownCard {
    pub fn new(extension: String, from: SharedString, card: Card) -> Self {
        let text = markdown_preview::parse(&card.text, None);
        let note = card.note.as_deref().map(|n| markdown_preview::parse(n, None)).unwrap_or_default();
        ShownCard { extension, from, card, text, note }
    }

    /// `answer` hears the id of a clicked choice, or None for the close button.
    /// `zoom` is the Markdown's (`Draw`), `scale` the smaller labels', as in
    /// the transcript; `window_height` in pixels.
    pub fn render(&self, zoom: f32, scale: f32, window_height: f32, answer: Rc<dyn Fn(Option<String>, &mut Window, &mut App)>, cx: &App) -> AnyElement {
        let theme = Theme::get(cx);
        let draw = Draw { zoom, on_code: None, copied: None, selection: None, pieces: Default::default(), wrap_code: true };
        let (close, act, corner) = (answer.clone(), answer.clone(), answer.clone());
        let height = (window_height * MAX_PART).min(MAX_HEIGHT);
        // However little room there is, a line of the text stays, or two of a longer one.
        let lines = if self.card.code.is_empty() && self.card.text.chars().count() <= 30 { 1. } else { 2. };
        div()
            .debug_selector(|| "agent-card".into())
            .max_h(px(height))
            .overflow_hidden()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded(px(12.))
            .bg(theme.elevated)
            .border_1()
            .border_color(theme.border_subtle)
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .text_size(px(12.5 * scale))
                    .child(icon_el(Icon::Puzzle, px(14.), theme.accent.into()))
                    // In a narrow pane the labels are cut short, the title last,
                    // so the close button stays on the card.
                    .child(one_line(div().min_w_0()).font_weight(FontWeight::SEMIBOLD).text_color(theme.text).child(self.card.title.clone()))
                    .children(self.card.detail.clone().map(|d| cut_first(one_line(div().min_w_0())).text_color(theme.text_dim).child(d)))
                    .child(div().flex_1())
                    .child(cut_first(one_line(div().min_w_0())).text_size(px(11. * scale)).text_color(theme.text_dim).child(self.from.clone()))
                    .children(self.card.corner.clone().map(|c| {
                        let (id, label) = (c.id, SharedString::from(c.label));
                        // Cut along with the title, once the dim labels are.
                        one_line(div().min_w_0())
                            .id("agent-card-corner")
                            .debug_selector(|| "card-corner".into())
                            .px_1p5()
                            .py_0p5()
                            .rounded(px(6.))
                            .cursor_pointer()
                            .text_size(px(11. * scale))
                            .text_color(label_color(c.tone, theme))
                            .child(label.clone())
                            .hover_bg(theme.hover)
                            .tooltip(move |_, cx| tooltip_view(label.clone(), cx))
                            .on_click(move |_, window, cx| corner(Some(id.clone()), window, cx))
                    }))
                    .child(div().flex_shrink_0().debug_selector(|| "card-close".into()).child(
                        icon_button("agent-card-close", Icon::X, theme.text_dim.into(), cx)
                            .tooltip(|_, cx| tooltip_view("Close", cx))
                            .on_click(move |_, window, cx| close(None, window, cx)),
                    )),
            )
            .when(!self.text.is_empty() || !self.card.code.is_empty(), |el| {
                el.child(
                    cut_first(div())
                        .id("agent-card-text")
                        .debug_selector(|| "card-text".into())
                        .min_h(px(22. * zoom * lines))
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .when(!self.text.is_empty(), |el| el.child(div().flex_shrink_0().child(markdown_preview::render(&self.text, &draw, cx))))
                        .when(!self.card.code.is_empty(), |el| el.child(div().flex_shrink_0().child(self.render_code(scale, theme)))),
                )
            })
            .when(!self.card.choices.is_empty() || !self.note.is_empty(), |el| {
                let answers = div().id("agent-card-answers").min_h_0().max_h(px(height * MAX_ANSWERS)).overflow_y_scroll().flex().flex_col().gap_2();
                el.child(answers.child(div().flex_shrink_0().flex().flex_col().gap_1p5().children(self.card.choices.iter().enumerate().map(|(ix, choice)| {
                    let (id, answer) = (choice.id.clone(), answer.clone());
                    // The right answer and a wrong one, told apart without color too.
                    let mark = match choice.tone {
                        Tone::Success => Some(Icon::Check),
                        Tone::Error => Some(Icon::X),
                        _ => None,
                    };
                    let (color, fill) = match choice.tone {
                        Tone::Normal => (Hsla::from(theme.text), Hsla::from(theme.hover)),
                        Tone::Muted => (theme.text_dim.into(), theme.hover.into()),
                        Tone::Success => (theme.success.into(), Hsla::from(theme.success).alpha(0.14)),
                        Tone::Warning => (theme.warning.into(), Hsla::from(theme.warning).alpha(0.14)),
                        Tone::Error => (theme.error.into(), Hsla::from(theme.error).alpha(0.14)),
                    };
                    div()
                        .id(("agent-card-choice", ix))
                        .debug_selector(move || format!("card-choice-{ix}"))
                        .px_2p5()
                        .py_1p5()
                        .rounded(px(8.))
                        .cursor_pointer()
                        .text_size(px(12.5 * scale))
                        .text_color(color)
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .children(mark.map(|icon| icon_el(icon, px(14. * scale), color)))
                        .child(div().flex_1().min_w_0().whitespace_normal().child(choice.label.clone()))
                        .hover_fill(fill, theme.active)
                        .on_click(move |_, window, cx| answer(Some(id.clone()), window, cx))
                })))
                .when(!self.note.is_empty(), |el| el.child(div().flex_shrink_0().child(markdown_preview::render(&self.note, &draw, cx)))))
            })
            .when(!self.card.actions.is_empty(), |el| el.child(self.render_actions(scale, act, theme)))
            .into_any_element()
    }

    fn render_actions(&self, scale: f32, answer: Rc<dyn Fn(Option<String>, &mut Window, &mut App)>, theme: &Theme) -> AnyElement {
        let actions = self.card.actions.iter().enumerate().map(|(ix, action)| {
            let (id, answer) = (action.id.clone(), answer.clone());
            div()
                .id(("agent-card-action", ix))
                .debug_selector(move || format!("card-action-{ix}"))
                .px_2()
                .py_1()
                .rounded(px(6.))
                .cursor_pointer()
                .text_size(px(12. * scale))
                .text_color(label_color(action.tone, theme))
                .child(action.label.clone())
                .hover_bg(theme.hover)
                .on_click(move |_, window, cx| answer(Some(id.clone()), window, cx))
        });
        div().flex_shrink_0().flex().flex_wrap().gap_1().children(actions).into_any_element()
    }

    fn render_code(&self, scale: f32, theme: &Theme) -> AnyElement {
        div()
            .rounded(px(8.))
            .border_1()
            .border_color(theme.border_subtle)
            .children(self.card.code_title.clone().map(|title| {
                div().px_2().py_1().border_b_1().border_color(theme.border_subtle).text_size(px(11.5 * scale)).text_color(theme.text_muted).child(title)
            }))
            .child(
                div().px_2().py_1().font_family(theme.mono_font.clone()).text_size(px(11.5 * scale)).flex().flex_col().children(self.card.code.iter().map(|(change, line)| {
                    let (sign, color, bg): (char, Hsla, Hsla) = match change {
                        LineChange::Added => ('+', theme.git_added.into(), Hsla::from(theme.git_added).alpha(0.08)),
                        LineChange::Removed => ('-', theme.git_deleted.into(), Hsla::from(theme.git_deleted).alpha(0.08)),
                        LineChange::Same => (' ', theme.text_muted.into(), Hsla::transparent_black()),
                    };
                    div().bg(bg).text_color(color).whitespace_normal().child(format!("{sign} {line}"))
                })),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choice(id: &str) -> Choice {
        Choice { id: id.into(), label: id.to_uppercase(), tone: Tone::Normal }
    }

    #[test]
    fn a_card_is_checked_before_it_shows() {
        let card = Card { title: "Which one?".into(), choices: vec![choice("a"), choice("b")], ..Default::default() };
        assert_eq!(card.clone().checked(), Ok(card.clone()));
        assert!(Card { title: " ".into(), ..card.clone() }.checked().unwrap_err().contains("title"));
        assert!(Card { text: "x".repeat(MAX_TEXT + 1), ..card.clone() }.checked().unwrap_err().contains("over 16 KB"));
        assert!(Card { note: Some("x".repeat(MAX_TEXT + 1)), ..card.clone() }.checked().is_err());
        assert!(Card { choices: vec![choice("a"), choice("a")], ..card.clone() }.checked().unwrap_err().contains("the id a"));
        assert!(Card { actions: vec![choice("b")], ..card.clone() }.checked().unwrap_err().contains("the id b"), "clicks are told apart by id");
        assert!(Card { corner: Some(choice("a")), ..card.clone() }.checked().unwrap_err().contains("the id a"));
        let many = (0..=MAX_CHOICES).map(|i| choice(&i.to_string())).collect();
        assert!(Card { choices: many, ..card.clone() }.checked().is_err());
        let long = Card { code: vec![(LineChange::Added, "x".into()); MAX_LINES + 5], ..card };
        assert_eq!(long.checked().unwrap().code.len(), MAX_LINES);
    }
}
