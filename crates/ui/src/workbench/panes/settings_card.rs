//! The list of pane programs in Settings > Panes. What the buttons do is in `card.rs`.
use super::super::Workbench;
use super::command::shown_command;
use crate::shape::Corners as _;
use crate::widgets::{card, icon_button, section_label};
use ::panes::{Saved, Source};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::*;
use gpui_kit::component::input::Input;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::path::Path;

/// The Flatpak sandbox has none of the user's programs.
fn unavailable() -> bool {
    cfg!(target_os = "linux") && Path::new("/.flatpak-info").exists()
}

impl Workbench {
    fn program_row(&self, i: usize, s: &Saved, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let act = |f: fn(&mut Self, String, &mut Window, &mut Context<Self>)| {
            let name = s.name.clone();
            cx.listener(move |this, _: &ClickEvent, window, cx| f(this, name.clone(), window, cx))
        };
        let from = match &s.source {
            Source::Folder(folder) => format!("From {}", folder.display()),
            Source::Command(_) => "Added by hand".into(),
            Source::Extension { id, .. } => format!("From the extension {id}"),
        };
        let line = |text: String| {
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .truncate()
                .child(text)
        };
        let folders: Vec<_> = (s.folders.iter().enumerate())
            .map(|(n, (id, folder))| {
                let (name, id) = (s.name.clone(), id.clone());
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(line(format!("Folder “{id}”: {}", folder.display())).min_w_0())
                    .child(
                        icon_button(
                            ("pane-folder-rm", i * 100 + n),
                            IconName::Close,
                            "Take away",
                        )
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.set_pane_folder(&name, id.clone(), None, window, cx)
                            },
                        )),
                    )
            })
            .collect();
        let name = s.name.clone();
        div()
            .flex()
            .items_center()
            .gap_3()
            .p_2()
            .corners_md()
            .border_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .truncate()
                            .child(s.title.clone()),
                    )
                    .child(line(shown_command(
                        s.approved.as_deref().unwrap_or_default(),
                    )))
                    .child(line(from))
                    .children(folders),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_1p5()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("Start with project")
                    .child(
                        Switch::new(("pane-on", i))
                            .checked(s.on)
                            .on_click(cx.listener(move |this, on: &bool, _, cx| {
                                this.start_with_project(&name, *on);
                                cx.notify();
                            })),
                    ),
            )
            .child(
                Button::new(("pane-start", i))
                    .small()
                    .label(if self.program_runs(&s.name) {
                        "Show"
                    } else {
                        "Start"
                    })
                    .on_click(act(Self::open_program)),
            )
            .child(
                icon_button(("pane-edit", i), IconName::Pencil, "Edit").on_click(act(
                    |this, name, window, cx| this.edit_program(&name, window, cx),
                )),
            )
            // One of an extension goes with it, on the Extensions page.
            .when(!matches!(s.source, Source::Extension { .. }), |d| {
                d.child(
                    icon_button(("pane-rm", i), IconName::Trash, "Remove")
                        .on_click(act(|this, name, _, cx| this.remove_program(&name, cx))),
                )
            })
    }

    fn view_form(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<Div> {
        let programs = &self.panes.programs;
        let form = programs.form.as_ref()?;
        let old = form.editing.as_ref();
        let from_folder = old.is_some_and(|s| !matches!(s.source, Source::Command(_)));
        let heading = if old.is_some() {
            "Edit program"
        } else {
            "Add by hand"
        };
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(section_label(heading, theme))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            div()
                                .when_else(from_folder, |d| d.flex_1(), |d| d.w(px(200.)))
                                .child(Input::new(&form.title)),
                        )
                        .when(!from_folder, |d| {
                            d.child(div().flex_1().child(Input::new(&form.command)))
                        }),
                )
                .when(from_folder, |d| {
                    d.child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("The command is in the pane.toml of its folder."),
                    )
                })
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            Button::new("pane-form-ok")
                                .small()
                                .primary()
                                .label(if old.is_some() { "Save" } else { "Continue" })
                                .on_click(cx.listener(|this, _, _, cx| this.submit_form(cx))),
                        )
                        .child(
                            Button::new("pane-form-no")
                                .small()
                                .label("Cancel")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.panes.programs.form = None;
                                    this.panes.programs.notice.clear();
                                    cx.notify();
                                })),
                        ),
                ),
        )
    }

    /// The card in Settings > Panes.
    pub(crate) fn panes_card(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let programs = &self.panes.programs;
        let small = |text: String| {
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(text)
        };
        let page = card(&theme)
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .child("Programs for the pane"),
            )
            .child(small(
                "Your own programs can show their content in a pane beside the editor or the chat. \
                 They have no internet. A project never adds or starts one by itself. Start with project opens a program again in the projects where you \
                 used it last."
                    .into(),
            ));
        if unavailable() {
            return page
                .child(small("Not available in the Flatpak version.".into()))
                .into_any_element();
        }
        let rows: Vec<_> = programs
            .list
            .iter()
            .enumerate()
            .map(|(i, s)| self.program_row(i, s, &theme, cx))
            .collect();
        let lost = programs.unread.len();
        let notice = programs.notice.clone();
        let unknown = (!self.ext.panes.known()).then(|| {
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(small(
                    "Claude does not know about the pane. For that it needs the extension Panes."
                        .into(),
                ))
                .child(
                    Button::new("pane-get-ext")
                        .small()
                        .label("Show extensions")
                        .on_click(cx.listener(|this, _, _, cx| this.show_extensions(cx))),
                )
        });
        // One thing at a time: the question takes the place of the boxes and buttons.
        let below = self
            .view_ask(false, &theme, cx)
            .or_else(|| self.view_form(&theme, cx))
            .unwrap_or_else(|| {
                div()
                    .flex()
                    .gap_2()
                    .child(
                        Button::new("pane-add-folder")
                            .small()
                            .icon(Icon::new(IconName::FolderOpen))
                            .label("Add from folder")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.pick_program_folder(window, cx)
                            })),
                    )
                    .child(
                        Button::new("pane-add-hand")
                            .small()
                            .icon(Icon::new(IconName::Plus))
                            .label("Add by hand")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.open_form(None, window, cx)),
                            ),
                    )
            });
        page.when(rows.is_empty(), |d| {
            d.child(small(
                "No programs yet. A folder with a pane.toml says by itself how to start.".into(),
            ))
        })
        .children(rows)
        .children(unknown)
        .when(lost > 0, |d| {
            d.child(small(format!(
                "{lost} saved program(s) could not be read and are left out."
            )))
        })
        .child(below)
        .when(!notice.is_empty(), |d| d.child(small(notice)))
        .into_any_element()
    }
}
