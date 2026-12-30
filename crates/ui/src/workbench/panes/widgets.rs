//! Draws the widgets a program sent, and remembers what the user did in them for as long as
//! their ids stay in what it sends.
mod picture;

use super::super::Workbench;
use super::Running;
use ::panes::{TextStyle, ToProgram, Widget};
use gpui_kit::base::SelectableText;
use gpui_kit::component::button::Button;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::scroll::{Scrollbar, ScrollbarAxis, ScrollbarMode};
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::table::{Column, DataTable, TableDelegate, TableEvent, TableState};
use gpui_kit::component::text::TextView;
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
pub(super) use picture::to_png;
use std::collections::{HashMap, HashSet};
use std::time::Instant;

/// The most room a list or table takes when others are above and below it.
const MOST_HEIGHT: f32 = 320.;
/// What is left of a list or table that fills the pane before the pane itself scrolls.
const LEAST_HEIGHT: f32 = 200.;
/// Narrower than this, what is in a row goes below what was before it.
const LEAST_WIDTH: f32 = 120.;
const TABLE_ROW: f32 = 30.;

/// What the app remembers about the widgets.
#[derive(Default)]
pub(super) struct Kept {
    items: HashMap<String, Item>,
    /// By the place in the tree, as these have no ids.
    scrolls: HashMap<String, ScrollHandle>,
    /// The program sent a view that `items` does not follow yet.
    stale: bool,
}

/// One widget. The subscription passes its events to the program.
#[allow(dead_code)] // the subscriptions are only held
enum Item {
    Checkbox {
        sent: bool,
        on: bool,
    },
    Input(Entity<InputState>, String, Subscription),
    Slider {
        state: Entity<SliderState>,
        range: SliderRange,
        sent: f64,
        /// The user is moving it.
        held: bool,
        events: Subscription,
    },
    Select {
        state: Entity<SelectState<Vec<String>>>,
        options: Vec<String>,
        sent: String,
        events: Subscription,
    },
    Table(Entity<TableState<Rows>>, Subscription),
    Picture(picture::Shown),
}

impl Item {
    fn is_for(&self, w: &Widget) -> bool {
        matches!(
            (self, w),
            (Item::Checkbox { .. }, Widget::Checkbox { .. })
                | (Item::Input(..), Widget::Input { .. })
                | (Item::Slider { .. }, Widget::Slider { .. })
                | (Item::Select { .. }, Widget::Select { .. })
                | (Item::Table(..), Widget::Table { .. })
                | (Item::Picture(_), Widget::Image { .. })
        )
    }
}

pub(super) fn children(w: &Widget) -> &[Widget] {
    match w {
        Widget::Column { children } | Widget::Row { children } | Widget::Scroll { children } => {
            children
        }
        _ => &[],
    }
}

/// The id of a widget that the app remembers something about.
fn kept_id(w: &Widget) -> Option<&String> {
    match w {
        Widget::Checkbox { id, .. }
        | Widget::Input { id, .. }
        | Widget::Slider { id, .. }
        | Widget::Select { id, .. }
        | Widget::Table { id, .. }
        | Widget::Image { id, .. } => Some(id),
        _ => None,
    }
}

/// Calls `visit` with every widget and its place in the tree.
fn walk<'a>(w: &'a Widget, place: &str, visit: &mut impl FnMut(&'a Widget, &str)) {
    visit(w, place);
    for (i, child) in children(w).iter().enumerate() {
        walk(child, &format!("{place}.{i}"), visit);
    }
}

impl Kept {
    /// Forgets the widgets that are not in the new view. The rest is taken over when it is drawn,
    /// as that needs the window.
    pub(super) fn new_view(&mut self, root: &Widget) {
        let mut widgets = HashMap::new();
        let mut scrolls = HashSet::from([PAGE.to_string()]);
        walk(root, PAGE, &mut |w, place| {
            if let Some(id) = kept_id(w) {
                widgets.insert(id.as_str(), w);
            }
            if matches!(w, Widget::Scroll { .. }) {
                scrolls.insert(place.to_string());
            }
        });
        self.items
            .retain(|id, item| widgets.get(id.as_str()).is_some_and(|w| item.is_for(w)));
        self.scrolls.retain(|place, _| scrolls.contains(place));
        self.stale = true;
    }

    fn update(&mut self, root: &Widget, window: &mut Window, cx: &mut Context<Workbench>) {
        self.scrolls.entry(PAGE.into()).or_default();
        walk(root, PAGE, &mut |w, place| {
            if matches!(w, Widget::Scroll { .. }) {
                self.scrolls.entry(place.into()).or_default();
            }
            let Some(id) = kept_id(w) else {
                return;
            };
            match self.items.get_mut(id) {
                Some(item) => item.update(w, window, cx),
                None => {
                    if let Some(item) = Item::new(w, window, cx) {
                        self.items.insert(id.clone(), item);
                    }
                }
            }
        });
    }
}

impl Item {
    fn new(w: &Widget, window: &mut Window, cx: &mut Context<Workbench>) -> Option<Self> {
        Some(match w {
            Widget::Checkbox { on, .. } => Item::Checkbox { sent: *on, on: *on },
            Widget::Input {
                id,
                value,
                placeholder,
            } => {
                let state = cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder(placeholder.clone())
                        .default_value(value.clone())
                });
                let id = id.clone();
                let events = cx.subscribe(&state, move |this, state, e: &InputEvent, cx| {
                    let (id, value) = (id.clone(), state.read(cx).value().to_string().into());
                    match e {
                        InputEvent::Change => this.panes.send(ToProgram::Changed { id, value }),
                        InputEvent::PressEnter { .. } => {
                            this.panes.send(ToProgram::Submit { id, value })
                        }
                        _ => {}
                    }
                });
                Item::Input(state, placeholder.clone(), events)
            }
            Widget::Slider { id, value, .. } => {
                let range = SliderRange::of(w)?;
                let state = cx.new(|_| {
                    SliderState::new()
                        .min(range.min as f32)
                        .max(range.max as f32)
                        .step(range.step as f32)
                        .default_value(value.clamp(range.min, range.max) as f32)
                });
                let id = id.clone();
                let mut told = None;
                let events = cx.subscribe(&state, move |this, _, e: &SliderEvent, cx| {
                    let (value, done) = match e {
                        SliderEvent::Change(value) => (value, false),
                        SliderEvent::Release(value) => (value, true),
                    };
                    let id = id.clone();
                    let value = this.panes.slider_range(&id).exact(value.end());
                    this.panes.hold_slider(&id, !done);
                    // The mouse moves more often than the value.
                    if !done && told == Some(value) {
                        return;
                    }
                    told = (!done).then_some(value);
                    let value = value.into();
                    this.panes.send(if done {
                        ToProgram::Submit { id, value }
                    } else {
                        ToProgram::Changed { id, value }
                    });
                    cx.notify();
                });
                Item::Slider {
                    state,
                    range,
                    sent: *value,
                    held: false,
                    events,
                }
            }
            Widget::Select { id, options, value } => {
                let at = options.iter().position(|o| o == value);
                let state = cx.new(|cx| {
                    SelectState::new(
                        options.clone(),
                        at.map(|i| IndexPath::default().row(i)),
                        window,
                        cx,
                    )
                });
                let id = id.clone();
                let events =
                    cx.subscribe(&state, move |this, _, e: &SelectEvent<Vec<String>>, _| {
                        let SelectEvent::Confirm(Some(value)) = e else {
                            return;
                        };
                        // A choice of the user, unlike the changes of an input.
                        this.panes.input.set(Some(Instant::now()));
                        this.panes.send(ToProgram::Changed {
                            id: id.clone(),
                            value: value.clone().into(),
                        });
                    });
                Item::Select {
                    state,
                    options: options.clone(),
                    sent: value.clone(),
                    events,
                }
            }
            Widget::Table { id, columns, rows } => {
                let rows = Rows::new(columns, rows);
                let state = cx.new(|cx| {
                    TableState::new(rows, window, cx)
                        .col_movable(false)
                        .col_selectable(false)
                        .sortable(false)
                });
                let id = id.clone();
                let events = cx.subscribe(&state, move |this, _, e: &TableEvent, _| {
                    if let TableEvent::SelectRow(row) = e {
                        this.panes.send(ToProgram::Click {
                            id: id.clone(),
                            row: Some(*row),
                        });
                    }
                });
                Item::Table(state, events)
            }
            Widget::Image { .. } => Item::Picture(Default::default()),
            _ => return None,
        })
    }

    /// Takes over the values that the program changed since its last view. What it only repeats
    /// does not undo what the user did, and what they typed always stays.
    fn update(&mut self, w: &Widget, window: &mut Window, cx: &mut Context<Workbench>) {
        match (self, w) {
            (Item::Checkbox { sent, on }, Widget::Checkbox { on: new, .. }) => {
                // Not when it only repeats itself: then the user's click is newer.
                if sent != new {
                    (*sent, *on) = (*new, *new);
                }
            }
            (Item::Input(state, had, _), Widget::Input { placeholder, .. }) => {
                if had != placeholder {
                    had.clone_from(placeholder);
                    state.update(cx, |state, cx| {
                        state.set_placeholder(placeholder.clone(), window, cx)
                    });
                }
            }
            (
                Item::Slider {
                    state,
                    range,
                    sent,
                    held,
                    ..
                },
                Widget::Slider { value, .. },
            ) => {
                let Some(new) = SliderRange::of(w) else {
                    return;
                };
                let moved = std::mem::replace(sent, *value) != *value;
                // A program that repeats every value would pull the slider back out of the
                // user's hand.
                let moved = moved && !*held;
                if new == *range && !moved {
                    return;
                }
                *range = new;
                state.update(cx, |state, cx| {
                    let value = if moved {
                        *value
                    } else {
                        state.value().end().into()
                    };
                    state.set_min(new.min as f32, window, cx);
                    state.set_max(new.max as f32, window, cx);
                    state.set_step(new.step as f32, window, cx);
                    state.set_value(value.clamp(new.min, new.max) as f32, window, cx);
                });
            }
            (
                Item::Select {
                    state,
                    options: had,
                    sent,
                    ..
                },
                Widget::Select { options, value, .. },
            ) => {
                let changed = sent != value;
                let other_options = had != options;
                if !changed && !other_options {
                    return;
                }
                sent.clone_from(value);
                had.clone_from(options);
                state.update(cx, |state, cx| {
                    let picked = state
                        .selected_value()
                        .filter(|v| !changed && options.contains(v));
                    let picked = picked.unwrap_or(value).clone();
                    if other_options {
                        state.set_items(options.clone(), window, cx);
                    }
                    state.set_selected_value(&picked, window, cx);
                    cx.notify();
                });
            }
            (Item::Table(state, _), Widget::Table { columns, rows, .. }) => {
                let had = state.read(cx).delegate();
                if had.names == *columns && had.rows == *rows {
                    return;
                }
                let layout = had.names != *columns || had.rows.is_empty();
                state.update(cx, |state, cx| {
                    if layout {
                        *state.delegate_mut() = Rows::new(columns, rows);
                        state.refresh(cx);
                    } else {
                        // The columns keep the widths the user gave them.
                        state.delegate_mut().rows.clone_from(rows);
                    }
                    if state.selected_row().is_some_and(|row| row >= rows.len()) {
                        state.clear_selection(cx);
                    }
                    cx.notify();
                });
            }
            _ => {}
        }
    }
}

impl super::Panes {
    fn hold_slider(&mut self, id: &str, now: bool) {
        let items = self.running.as_mut().map(|r| &mut r.kept.items);
        if let Some(Item::Slider { held, .. }) = items.and_then(|items| items.get_mut(id)) {
            *held = now;
        }
    }

    fn slider_range(&self, id: &str) -> SliderRange {
        match self.running.as_ref().and_then(|r| r.kept.items.get(id)) {
            Some(Item::Slider { range, .. }) => *range,
            _ => SliderRange::default(),
        }
    }
}

/// The values a slider can have.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct SliderRange {
    min: f64,
    max: f64,
    step: f64,
}

impl SliderRange {
    /// Of a slider, with values that can be drawn whatever the program sent.
    fn of(w: &Widget) -> Option<Self> {
        let Widget::Slider { min, max, step, .. } = w else {
            return None;
        };
        // The slider counts in `f32`.
        let [a, b, step] = [min, max, step].map(|v| v.clamp(-1e30, 1e30));
        Some(Self {
            min: a.min(b),
            max: a.max(b),
            step: step.max(0.),
        })
    }

    /// The value the slider means: 0.3, where `f32` makes it 0.30000001192092896.
    fn exact(self, value: f32) -> f64 {
        let short = value.to_string().parse().unwrap_or(f64::from(value));
        if self.step <= 0. || short >= self.max || short <= self.min {
            return if self.min < self.max {
                short.clamp(self.min, self.max)
            } else {
                short
            };
        }
        let steps = ((short - self.min) / self.step).round();
        let value = (self.min + steps * self.step).min(self.max);
        let rounded = (value * 1e9).round() / 1e9;
        // Too small or too large to round like that.
        if (rounded - value).abs() < self.step * 1e-3 {
            rounded
        } else {
            value
        }
    }
}

/// What is in a table.
struct Rows {
    names: Vec<String>,
    columns: Vec<Column>,
    rows: Vec<Vec<String>>,
}

impl Rows {
    fn new(names: &[String], rows: &[Vec<String>]) -> Self {
        let columns = names
            .iter()
            .enumerate()
            .map(|(i, name)| {
                // Enough rows to go by; more would take long.
                let cells = || {
                    rows.iter()
                        .take(200)
                        .filter_map(move |r| r.get(i))
                        .map(String::as_str)
                };
                let column =
                    Column::new(i.to_string(), name.clone()).width(px(column_width(name, cells())));
                if is_numbers(cells()) {
                    column.text_right()
                } else {
                    column
                }
            })
            .collect();
        Self {
            names: names.to_vec(),
            columns,
            rows: rows.to_vec(),
        }
    }
}

/// About as wide as its longest text.
fn column_width<'a>(name: &'a str, cells: impl Iterator<Item = &'a str>) -> f32 {
    let longest = cells
        .chain([name])
        .map(|text| text.chars().count())
        .max()
        .unwrap_or(0);
    (longest as f32 * 7.5 + 28.).clamp(64., 320.)
}

fn is_numbers<'a>(cells: impl Iterator<Item = &'a str>) -> bool {
    let mut any = false;
    for cell in cells.map(str::trim).filter(|c| !c.is_empty()) {
        any = true;
        let digits = cell.trim_matches(|c: char| "+-−%$€£ ".contains(c));
        if digits.replace([',', '\''], "").parse::<f64>().is_err() {
            return false;
        }
    }
    any
}

impl TableDelegate for Rows {
    fn columns_count(&self, _: &App) -> usize {
        self.columns.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, i: usize, _: &App) -> Column {
        self.columns[i].clone()
    }

    fn render_td(
        &mut self,
        row: usize,
        column: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let text = self.cell_text(row, column, cx);
        // Whether something is right is to be seen at a glance, and the mark says it too.
        let color = match text.chars().next() {
            Some('✓') => cx.theme().success,
            Some('✗') => cx.theme().danger,
            _ => cx.theme().foreground,
        };
        div().w_full().truncate().text_color(color).child(text)
    }

    fn cell_label(&self, row: usize, column: usize, cx: &App) -> Option<SharedString> {
        Some(self.cell_text(row, column, cx).into())
    }

    /// Rows may be shorter than the table.
    fn cell_text(&self, row: usize, column: usize, _: &App) -> String {
        let cell = self.rows.get(row).and_then(|r| r.get(column));
        cell.cloned().unwrap_or_default()
    }

    fn render_empty(
        &mut self,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child("No rows")
    }
}

/// The place of the outermost widget, and of the scrolling around it.
const PAGE: &str = "0";

/// Whether a widget takes the height that is left in the pane, when it is directly in the
/// outermost column.
fn fills(w: &Widget) -> bool {
    matches!(w, Widget::Scroll { .. } | Widget::Table { .. })
}

/// A box for the height that is left. What is in it is absolute: otherwise the box would ask for
/// all of its height, and the pane would scroll instead.
fn filling(least: f32, content: impl IntoElement) -> Div {
    div()
        .flex_1()
        .min_h(px(least))
        .relative()
        .child(div().absolute().inset_0().child(content))
}

impl Workbench {
    pub(super) fn view_pane_widgets(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(r) = &mut self.panes.running else {
            return div().into_any_element();
        };
        let Some(root) = &r.view else {
            return div().into_any_element();
        };
        if std::mem::take(&mut r.kept.stale) {
            r.kept.update(root, window, cx);
        }
        let Some(r) = &self.panes.running else {
            return div().into_any_element();
        };
        let Some(root) = &r.view else {
            return div().into_any_element();
        };
        let mut view = View { r, window, cx };
        let content = match root {
            Widget::Column { children } => view.column(children, PAGE, true).min_h_full(),
            Widget::Scroll { children } => view.column(children, PAGE, false),
            _ => div().child(view.widget(root, PAGE, false)),
        }
        .p_3();
        view.scrolling(PAGE, content).size_full().into_any_element()
    }
}

struct View<'a, 'b> {
    r: &'a Running,
    window: &'a mut Window,
    cx: &'a mut Context<'b, Workbench>,
}

impl View<'_, '_> {
    /// An area that scrolls, with a bar while there is more than fits. Text is selected inside of
    /// it only: otherwise dragging over text above an area that is out of sight scrolls to it.
    fn scrolling(&mut self, place: &str, content: Div) -> Div {
        let handle = self.r.kept.scrolls.get(place).cloned().unwrap_or_default();
        let id = SharedString::from(format!("pane-scroll#{place}"));
        div()
            .relative()
            .child(
                div()
                    .id(id.clone())
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&handle)
                    .child(
                        content.contain_text_selection(SharedString::from(format!("{id}-text"))),
                    ),
            )
            .child(
                div().absolute().inset_0().child(
                    Scrollbar::new(&handle)
                        .id(SharedString::from(format!("{id}-bar")))
                        .axis(ScrollbarAxis::Vertical)
                        .mode(ScrollbarMode::Always)
                        .viewport_from_layout(),
                ),
            )
    }

    /// Widgets below each other. `fill`: in a box with a height of its own.
    fn column(&mut self, children: &[Widget], place: &str, fill: bool) -> Div {
        let children: Vec<_> = children
            .iter()
            .enumerate()
            .map(|(i, w)| self.widget(w, &format!("{place}.{i}"), fill && fills(w)))
            .collect();
        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_3()
            .children(children)
    }

    fn row(&mut self, children: &[Widget], place: &str) -> Div {
        // Next to something high, a button belongs at the top.
        let high = children.iter().any(|w| {
            matches!(
                w,
                Widget::Column { .. }
                    | Widget::Scroll { .. }
                    | Widget::Table { .. }
                    | Widget::Image { .. }
            )
        });
        let children: Vec<_> = children
            .iter()
            .enumerate()
            .map(|(i, w)| {
                if matches!(w, Widget::Divider) {
                    let color = self.cx.theme().border;
                    return div().flex_none().self_stretch().w(px(1.)).bg(color);
                }
                let own_width = matches!(
                    w,
                    Widget::Text { .. }
                        | Widget::Button { .. }
                        | Widget::Checkbox { .. }
                        | Widget::Unknown
                );
                let child = self.widget(w, &format!("{place}.{i}"), false);
                if own_width {
                    div().min_w_0().child(child)
                } else {
                    div().flex_1().min_w(px(LEAST_WIDTH)).child(child)
                }
            })
            .collect();
        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_wrap()
            .map(|d| {
                if high {
                    d.items_start()
                } else {
                    d.items_center()
                }
            })
            .gap_3()
            .children(children)
    }

    /// `fill`: it takes the height that is left in its column.
    fn widget(&mut self, w: &Widget, place: &str, fill: bool) -> AnyElement {
        let theme = self.cx.theme().clone();
        let item = kept_id(w).and_then(|id| self.r.kept.items.get(id));
        let by_place = SharedString::from(format!("pane#{place}"));
        let by_id = |id: &str| SharedString::from(format!("pane-{id}"));
        match (w, item) {
            (Widget::Column { children }, _) => {
                let column = self.column(children, place, false);
                column.flex_none().into_any_element()
            }
            (Widget::Row { children }, _) => {
                self.row(children, place).flex_none().into_any_element()
            }
            (Widget::Scroll { children }, _) => {
                // Room for the bar.
                let content = self.column(children, place, false).pr_3();
                let area = self.scrolling(place, content);
                if fill {
                    filling(LEAST_HEIGHT, area.size_full()).into_any_element()
                } else {
                    // The area takes its height from the content, up to a limit.
                    area.flex()
                        .flex_col()
                        .flex_none()
                        .max_h(px(MOST_HEIGHT))
                        .into_any_element()
                }
            }
            (Widget::Text { text, style }, _) => {
                if *style == TextStyle::Markdown {
                    return div()
                        .flex_none()
                        .min_w_0()
                        .child(TextView::markdown(by_place, text.clone()).selectable(true))
                        .into_any_element();
                }
                let d = div()
                    .flex_none()
                    .min_w_0()
                    .child(SelectableText::new(by_place, text.clone()));
                match style {
                    TextStyle::Title => d.text_lg().font_semibold(),
                    TextStyle::Muted => d.text_sm().text_color(theme.muted_foreground),
                    TextStyle::Code => d
                        .text_sm()
                        .font_family(theme.mono_font_family.clone())
                        .px_3()
                        .py_2()
                        .rounded(theme.radius)
                        .bg(theme.muted),
                    TextStyle::Body | TextStyle::Markdown => d,
                }
                .into_any_element()
            }
            (
                Widget::Button {
                    id,
                    label,
                    disabled,
                },
                _,
            ) => {
                let clicked = id.clone();
                let button = Button::new(by_id(id))
                    .label(label.clone())
                    .disabled(*disabled)
                    .on_click(self.cx.listener(move |this, _, _, _| {
                        this.panes.send(ToProgram::Click {
                            id: clicked.clone(),
                            row: None,
                        })
                    }));
                // As wide as its label, also in a column.
                div().flex().flex_none().child(button).into_any_element()
            }
            (
                Widget::Checkbox {
                    id,
                    label,
                    disabled,
                    ..
                },
                Some(Item::Checkbox { on, .. }),
            ) => {
                let clicked = id.clone();
                let checkbox = Checkbox::new(by_id(id))
                    .label(label.clone())
                    .checked(*on)
                    .disabled(*disabled)
                    .on_change(self.cx.listener(move |this, now: &bool, _, cx| {
                        let items = this.panes.running.as_mut().map(|r| &mut r.kept.items);
                        if let Some(Item::Checkbox { on, .. }) =
                            items.and_then(|items| items.get_mut(&clicked))
                        {
                            *on = *now;
                        }
                        this.panes.send(ToProgram::Toggle {
                            id: clicked.clone(),
                            on: *now,
                        });
                        cx.notify();
                    }));
                div().flex().flex_none().child(checkbox).into_any_element()
            }
            (Widget::Input { .. }, Some(Item::Input(state, ..))) => div()
                .flex_none()
                .child(Input::new(state))
                .into_any_element(),
            (Widget::Slider { id, .. }, Some(Item::Slider { state, range, .. })) => {
                let value = range.exact(state.read(self.cx).value().end());
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_3()
                    // The thumb reaches past the ends of the bar.
                    .pl_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Slider::new(state).accessibility_label(id.clone())),
                    )
                    .child(
                        div()
                            .flex_none()
                            .min_w(px(36.))
                            .text_sm()
                            .text_right()
                            .text_color(theme.muted_foreground)
                            .child(value.to_string()),
                    )
                    .into_any_element()
            }
            (Widget::Select { id, .. }, Some(Item::Select { state, .. })) => div()
                .flex_none()
                .child(Select::new(state).accessibility_label(id.clone()))
                .into_any_element(),
            (Widget::Table { id, rows, .. }, Some(Item::Table(state, _))) => {
                // With the header and the border. Without rows there is a line that says so.
                let height = (rows.len().max(2) + 1) as f32 * TABLE_ROW + 2.;
                let table = DataTable::new(state)
                    .small()
                    .accessibility_label(id.clone());
                if fill {
                    filling(height.min(LEAST_HEIGHT), table)
                        .max_h(px(height))
                        .into_any_element()
                } else {
                    div()
                        .flex_none()
                        .h(px(height.min(MOST_HEIGHT)))
                        .child(table)
                        .into_any_element()
                }
            }
            (Widget::Progress { value }, _) => div()
                .flex_none()
                .child(Progress::new(by_place).value(value.clamp(0., 1.) as f32 * 100.))
                .into_any_element(),
            (Widget::Image { id, hover }, Some(Item::Picture(shown))) => picture::view(
                &id.clone().into(),
                *hover,
                self.r.pictures.get(id),
                shown,
                self.window,
                self.cx,
            ),
            (Widget::Divider, _) => div()
                .flex_none()
                .h(px(1.))
                .bg(theme.border)
                .into_any_element(),
            _ => div().into_any_element(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(json: serde_json::Value) -> Widget {
        serde_json::from_value(json).unwrap()
    }

    #[core::prelude::v1::test]
    fn what_the_user_did_stays_while_the_id_does() {
        let mut kept = Kept::default();
        for id in ["map", "fees", "gone"] {
            kept.items
                .insert(id.into(), Item::Picture(Default::default()));
        }
        for place in ["0", "0.0", "0.1", "0.1.1"] {
            kept.scrolls.insert(place.into(), Default::default());
        }
        kept.new_view(&view(serde_json::json!({"type":"column","children":[
            {"type":"checkbox","id":"fees","label":"Fees"},
            {"type":"scroll","children":[{"type":"image","id":"map"}]}]})));
        // `fees` is something else now.
        assert_eq!(kept.items.keys().collect::<Vec<_>>(), ["map"]);
        let mut scrolls: Vec<_> = kept.scrolls.keys().cloned().collect();
        scrolls.sort();
        assert_eq!(scrolls, ["0", "0.1"]);
        assert!(kept.stale);
    }

    #[core::prelude::v1::test]
    fn slider_values_are_the_ones_the_program_meant() {
        let range = |min, max, step| {
            SliderRange::of(&view(
                serde_json::json!({"type":"slider","id":"s","min":min,"max":max,
                "step":step,"value":0}),
            ))
            .unwrap()
        };
        assert_eq!(range(0., 1., 0.1).exact(0.3), 0.3);
        assert_eq!(range(0., 1., 0.1).exact(0.1 + 0.2), 0.3);
        assert_eq!(range(0.5, 9.5, 1.).exact(2.4999), 2.5);
        assert_eq!(range(0., 50., 1.).exact(7.), 7.);
        assert_eq!(range(0., 1e-9, 1e-10).exact(3e-10), 3e-10);
        // The end counts, also when no step leads to it.
        assert_eq!(range(0., 10., 3.).exact(10.), 10.);
        // No steps.
        assert_eq!(range(0., 1., 0.).exact(0.123), 0.123);
        // The wrong way round, or without any room.
        assert_eq!(range(5., 1., 1.).exact(9.), 5.);
        assert_eq!(range(3., 3., 1.).exact(3.), 3.);
        assert!(range(-1e300, 1e300, 1.).max < f64::from(f32::MAX));
    }

    #[core::prelude::v1::test]
    fn columns_with_numbers_are_known() {
        let numbers = |cells: &[&str]| is_numbers(cells.iter().copied());
        assert!(numbers(&["1", "-2.5", "", "1,250.00", "12%", "$3"]));
        assert!(!numbers(&["1", "ES"]));
        assert!(!numbers(&["", " "]));
        assert!(!numbers(&["2026-01-05"]));
    }

    #[core::prelude::v1::test]
    fn columns_are_as_wide_as_their_text_within_limits() {
        assert_eq!(column_width("a", std::iter::empty()), 64.);
        assert_eq!(column_width("a", ["0123456789"].into_iter()), 103.);
        let long = "x".repeat(5000);
        assert_eq!(column_width("a", [long.as_str()].into_iter()), 320.);
    }
}
