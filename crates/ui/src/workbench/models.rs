//! Model and effort choice per provider, and the model picker opened from the composer.
use super::*;
use crate::bridge;
use crate::widgets;
use agents::cursor::{self, Model};
use agents::models::{
    claude_model_name, is_valid_id, CLAUDE_EFFORTS, CLAUDE_MODELS, CODEX_EFFORTS, CODEX_MODELS,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::Input;
use store::Provider;

/// The model and effort chosen for one provider (`None` = the CLI's default).
#[derive(Debug, Default, Clone, PartialEq)]
pub(crate) struct Choice {
    pub(crate) model: Option<String>,
    pub(crate) effort: Option<String>,
}

/// The choices of every provider, saved as settings (`<provider>_model`, `<provider>_effort`).
#[derive(Debug, Default)]
pub(crate) struct Prefs {
    claude: Choice,
    cursor: Choice,
    codex: Choice,
}

fn setting_key(p: Provider, what: &str) -> String {
    let name = match p {
        Provider::Claude => "claude",
        Provider::Cursor => "cursor",
        Provider::Codex => "codex",
    };
    format!("{name}_{what}")
}

fn default_model_key(account_id: i64) -> String {
    format!("default_model_{account_id}")
}

/// Effort levels offered for a provider; empty when it has no effort setting.
pub(crate) fn efforts(p: Provider) -> &'static [&'static str] {
    match p {
        Provider::Claude => CLAUDE_EFFORTS,
        Provider::Codex => CODEX_EFFORTS,
        Provider::Cursor => &[],
    }
}

/// Suggested models of a provider whose CLI cannot list them.
fn suggestions(p: Provider) -> &'static [(&'static str, &'static str)] {
    match p {
        Provider::Claude => CLAUDE_MODELS,
        Provider::Codex => CODEX_MODELS,
        Provider::Cursor => &[],
    }
}

pub(crate) fn effort_label(effort: Option<&str>) -> String {
    match effort {
        None => "Default".into(),
        Some("xhigh") => "Extra high".into(),
        Some(e) => {
            let mut c = e.chars();
            c.next()
                .map(|f| f.to_uppercase().chain(c).collect())
                .unwrap_or_default()
        }
    }
}

impl Prefs {
    pub(crate) fn load(db: &store::Db) -> Self {
        let get = |p: Provider, what: &str| {
            db.get_setting(&setting_key(p, what))
                .ok()
                .flatten()
                .filter(|v| is_valid_id(v))
        };
        let choice = |p: Provider| Choice {
            model: get(p, "model"),
            effort: get(p, "effort").filter(|e| efforts(p).contains(&e.as_str())),
        };
        Self {
            claude: choice(Provider::Claude),
            cursor: choice(Provider::Cursor),
            codex: choice(Provider::Codex),
        }
    }

    pub(crate) fn get(&self, p: Provider) -> &Choice {
        match p {
            Provider::Claude => &self.claude,
            Provider::Cursor => &self.cursor,
            Provider::Codex => &self.codex,
        }
    }

    fn get_mut(&mut self, p: Provider) -> &mut Choice {
        match p {
            Provider::Claude => &mut self.claude,
            Provider::Cursor => &mut self.cursor,
            Provider::Codex => &mut self.codex,
        }
    }
}

/// One row of the model picker.
#[derive(Debug, PartialEq)]
pub(crate) struct Entry {
    /// What choosing it stores (`None` = the CLI's default).
    pub(crate) pick: Option<String>,
    pub(crate) label: String,
    pub(crate) detail: String,
}

/// Whether a model matches the typed filter (case-insensitive, on id and label).
pub(crate) fn matches_filter(m: &Model, filter: &str) -> bool {
    let f = filter.trim().to_lowercase();
    f.is_empty() || m.id.to_lowercase().contains(&f) || m.label.to_lowercase().contains(&f)
}

/// The picker rows for `p`: its models matching `filter`, and the typed text itself as a
/// custom model id when it is a valid one not already listed.
/// `default` is the model the CLI's default was last seen to be.
pub(crate) fn entries(
    p: Provider,
    cursor_models: &[Model],
    default: Option<&str>,
    filter: &str,
) -> Vec<Entry> {
    let models: Vec<Model> = match p {
        Provider::Cursor => cursor_models.to_vec(),
        _ => std::iter::once(("", "Default"))
            .chain(suggestions(p).iter().copied())
            .map(|(id, label)| Model {
                id: id.into(),
                label: label.into(),
            })
            .collect(),
    };
    let mut out: Vec<Entry> = models
        .iter()
        .filter(|m| matches_filter(m, filter))
        .map(|m| Entry {
            // Cursor's "auto" and our "Default" both mean: no `--model`.
            pick: (!m.id.is_empty() && m.id != "auto").then(|| m.id.clone()),
            label: m.label.clone(),
            detail: if m.id.is_empty() {
                default.map_or("CLI default".into(), |d| format!("now {d}"))
            } else {
                m.id.clone()
            },
        })
        .collect();
    let typed = filter.trim();
    if is_valid_id(typed) && !models.iter().any(|m| m.id == typed) {
        out.push(Entry {
            pick: Some(typed.to_string()),
            label: format!("Use \u{201c}{typed}\u{201d}"),
            detail: "other model id".into(),
        });
    }
    out
}

impl Workbench {
    /// Display name of the model chosen for `p`.
    pub(crate) fn model_label(&self, p: Provider) -> String {
        match &self.choice_for(self.current, p).model {
            None if p == Provider::Cursor => "Auto".to_string(),
            None => match self.default_model() {
                Some(name) => format!("Default ({name})"),
                None => "Default".to_string(),
            },
            Some(id) => self
                .cursor_models
                .iter()
                .filter(|_| p == Provider::Cursor)
                .find(|m| &m.id == id)
                .map(|m| m.label.clone())
                .or_else(|| {
                    suggestions(p)
                        .iter()
                        .find(|(s, _)| s == id)
                        .map(|(_, l)| l.to_string())
                })
                .unwrap_or_else(|| id.clone()),
        }
    }

    /// The model the selected Claude account ran on when it was last left on "Default". Which
    /// one that is depends on the plan and the CLI, so it is only known after a reply.
    fn default_model(&self) -> Option<String> {
        let id = self.selected?;
        let row = self.accounts.iter().find(|r| r.account.id == id)?;
        if row.account.provider != Provider::Claude {
            return None;
        }
        let model = self.db.get_setting(&default_model_key(id)).ok()??;
        Some(claude_model_name(&model))
    }

    /// Remembers the model a turn runs on, if the choice was left to the CLI.
    pub(crate) fn note_model(&self, chat_id: i64, account: &store::Account, model: &str) {
        let left_to_cli = self
            .choice_for(Some(chat_id), account.provider)
            .model
            .is_none();
        if account.provider == Provider::Claude && left_to_cli && is_valid_id(model) {
            let _ = self.db.set_setting(&default_model_key(account.id), model);
        }
    }

    pub(crate) fn open_model_picker(
        &mut self,
        p: Provider,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.model_picker = Some(p);
        self.model_error.clear();
        self.model_filter.update(cx, |s, cx| {
            s.set_value("", window, cx);
            s.focus(window, cx);
        });
        if p == Provider::Cursor && self.cursor_models.is_empty() {
            cx.spawn_in(window, async move |this, cx| {
                let res =
                    bridge::run(async { cursor::list_models().await.map_err(|e| e.to_string()) })
                        .await
                        .and_then(|r| r);
                this.update(cx, |this, cx| {
                    match res {
                        Ok(list) if !list.is_empty() => this.cursor_models = list,
                        Ok(_) => this.model_error = "The CLI returned no models.".into(),
                        Err(e) => this.model_error = e,
                    }
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
        cx.notify();
    }

    pub(crate) fn close_model_picker(&mut self, cx: &mut Context<Self>) {
        if self.model_picker.take().is_some() {
            cx.notify();
        }
    }

    fn pick_model(&mut self, p: Provider, id: Option<String>, cx: &mut Context<Self>) {
        let _ = self
            .db
            .set_setting(&setting_key(p, "model"), id.as_deref().unwrap_or(""));
        self.model_prefs.get_mut(p).model = id;
        self.drop_own_choice(|o| o.model = None);
        self.model_picker = None;
        cx.notify();
    }

    pub(crate) fn pick_effort(
        &mut self,
        p: Provider,
        effort: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let _ = self
            .db
            .set_setting(&setting_key(p, "effort"), effort.as_deref().unwrap_or(""));
        self.model_prefs.get_mut(p).effort = effort;
        self.drop_own_choice(|o| o.effort = None);
        cx.notify();
    }

    pub(crate) fn view_model_picker(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let p = self.model_picker?;
        let theme = cx.theme().clone();
        let filter = self.model_filter.read(cx).value().to_string();
        let mut list = div()
            .id("model-list")
            .flex()
            .flex_col()
            .max_h(px(340.))
            .overflow_y_scroll()
            .p_1();
        if p == Provider::Cursor && self.cursor_models.is_empty() && self.model_error.is_empty() {
            list = list.child(
                div()
                    .p_3()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child("Loading models…"),
            );
        }
        if !self.model_error.is_empty() {
            list = list.child(widgets::banner(self.model_error.clone(), theme.danger));
        }
        let current = self.choice_for(self.current, p).model;
        let default = self.default_model();
        for (i, e) in entries(p, &self.cursor_models, default.as_deref(), &filter)
            .into_iter()
            .enumerate()
        {
            let chosen = e.pick == current;
            let pick = e.pick.clone();
            list = list.child(
                div()
                    .id(("model", i))
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1p5()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|d| d.bg(theme.list_hover))
                    .child(div().w(px(16.)).children(
                        chosen.then(|| gpui_kit::component::Icon::new(IconName::Check).small()),
                    ))
                    .child(div().flex_1().truncate().text_sm().child(e.label))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(e.detail),
                    )
                    .on_click(cx.listener(move |this, _, _w, cx| {
                        this.pick_model(p, pick.clone(), cx);
                    })),
            );
        }
        let me = cx.entity().downgrade();
        Some(
            div()
                .id("model-overlay")
                .absolute()
                .inset_0()
                .flex()
                .justify_center()
                .items_start()
                .pt(px(90.))
                .bg(theme.overlay)
                .on_mouse_down(MouseButton::Left, move |_, _w, cx| {
                    me.update(cx, |this, cx| this.close_model_picker(cx)).ok();
                })
                .child(
                    div()
                        .w(px(560.))
                        .rounded_xl()
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.popover)
                        .overflow_hidden()
                        .on_mouse_down(MouseButton::Left, |_, _w, cx| cx.stop_propagation())
                        .child(
                            div()
                                .p_2()
                                .border_b_1()
                                .border_color(theme.border)
                                .child(Input::new(&self.model_filter)),
                        )
                        .child(list),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn filter_matches_id_or_label_case_insensitively() {
        let m = Model {
            id: "gpt-5.2".into(),
            label: "GPT-5.2".into(),
        };
        assert!(matches_filter(&m, ""));
        assert!(matches_filter(&m, " GPT"));
        assert!(matches_filter(&m, "5.2"));
        assert!(!matches_filter(&m, "claude"));
    }

    #[core::prelude::v1::test]
    fn claude_entries_start_with_default_and_offer_custom_ids() {
        let all = entries(Provider::Claude, &[], None, "");
        assert_eq!(all[0].pick, None);
        assert_eq!(all[0].label, "Default");
        assert_eq!(all[0].detail, "CLI default");
        let known = entries(Provider::Claude, &[], Some("Opus 5.5"), "");
        assert_eq!(known[0].detail, "now Opus 5.5");
        assert!(all.iter().any(|e| e.pick.as_deref() == Some("opus")));

        let typed = entries(Provider::Claude, &[], None, "claude-opus-5-5");
        assert_eq!(typed.len(), 1);
        assert_eq!(typed[0].pick.as_deref(), Some("claude-opus-5-5"));

        // A listed id is not offered twice, and invalid text is not offered at all.
        let opus = entries(Provider::Claude, &[], None, "opus");
        assert!(opus
            .iter()
            .any(|e| e.pick.as_deref() == Some("claude-opus-4-6")));
        assert!(!opus.iter().any(|e| e.label.starts_with("Use ")));
        assert!(entries(Provider::Claude, &[], None, "--help").is_empty());
    }

    #[core::prelude::v1::test]
    fn cursor_auto_means_no_model() {
        let list = [Model {
            id: "auto".into(),
            label: "Auto".into(),
        }];
        let e = entries(Provider::Cursor, &list, None, "");
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].pick, None);
    }

    #[core::prelude::v1::test]
    fn effort_labels() {
        assert_eq!(effort_label(None), "Default");
        assert_eq!(effort_label(Some("xhigh")), "Extra high");
        assert_eq!(effort_label(Some("max")), "Max");
        assert!(efforts(Provider::Cursor).is_empty());
    }
}
