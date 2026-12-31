//! Two sheets of S16's «…» menu (ADR-0004 §6): «Переименовать» (the draft's title, an instant edit) and
//! «Отделить фото» (the photos added by hand, each join with its photos, its time and «Отделить»).

use gpui::{
    AppContext as _, Context, ElementId, Entity, IntoElement, ParentElement as _, Render,
    Styled as _, Subscription, Window, div, px,
};
use hz_core::{patch, platform::KeyboardKind};

use crate::{
    components::{
        Btn, BtnKind, BtnSize, col,
        field::{FieldEvent, FieldNote, TextField},
        row, text,
    },
    design::{BODY_M, CAPTION, look},
    model::edit::DraftEdit,
    photo::PhotoTile,
    shell::Env,
    stores::Intent,
};

pub struct RenameSheet {
    env: Env,
    draft: i64,
    title: Entity<TextField>,
    _subs: Vec<Subscription>,
}

impl RenameSheet {
    pub fn new(env: Env, draft: i64, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let now = env
            .stores
            .inbox
            .read(cx)
            .shown_draft(draft)
            .and_then(|d| d.proposal.map(|p| p.title))
            .unwrap_or_default();
        let title = cx.new(|cx| {
            let mut f = TextField::new(
                t!("Как назвать приём", "What to call the meal"),
                KeyboardKind::Default,
                window,
                cx,
            );
            f.set_value(&now, window, cx);
            f
        });
        let subs = vec![
            cx.subscribe(&title, |this, f, ev: &FieldEvent, cx| match ev {
                FieldEvent::Submit(_) => this.save(cx),
                FieldEvent::Changed(_) => f.update(cx, |f, cx| f.set_note(FieldNote::None, cx)),
            }),
        ];
        let input = title.read(cx).input.clone();
        window.defer(cx, move |window, cx| {
            input.update(cx, |i, cx| i.focus(window, cx));
        });
        Self {
            env,
            draft,
            title,
            _subs: subs,
        }
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let t = self.title.read(cx).value(cx).trim().to_string();
        let n = t.chars().count();
        if n == 0 || n > patch::MAX_DESCRIPTION {
            self.title.update(cx, |f, cx| {
                f.set_note(
                    FieldNote::Error(
                        t!(
                            "Название — от 1 до 300 знаков.",
                            "A name of 1 to 300 characters."
                        )
                        .into(),
                    ),
                    cx,
                )
            });
            return;
        }
        let id = self.draft;
        let inbox = self.env.stores.inbox.read(cx);
        let (instant, version) = (
            inbox.instant,
            inbox.shown_draft(id).map(|d| d.version).unwrap_or_default(),
        );
        if instant {
            let what = tf!("«{t}»", "“{t}”");
            let ops = vec![patch::describe(&t)];
            let words = tf!("Назови приём: {t}", "Call the meal: {t}");
            self.env.stores.inbox.update(cx, |s, cx| {
                s.edit(id, DraftEdit::Ops { ops, words }, &what, cx)
            });
        } else {
            let words = tf!("Назови приём: {t}", "Call the meal: {t}");
            self.env
                .stores
                .capture
                .update(cx, |c, cx| c.amend(id, version, words, None, cx));
        }
        self.env.nav.update(cx, |n, cx| n.close_sheet(cx));
    }
}

impl Render for RenameSheet {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let me = cx.entity().downgrade();
        col()
            .gap(px(14.))
            .child(
                div()
                    .relative()
                    .child(self.title.clone())
                    .child(crate::marks::mark("S16-rename-field")),
            )
            .child(
                Btn::new("S16-rename-save", BtnKind::Primary, BtnSize::L)
                    .label(t!("Сохранить", "Save"))
                    .block()
                    .mark("S16-rename-save")
                    .on_click(move |_, _, cx| {
                        let _ = me.update(cx, |s, cx| s.save(cx));
                    }),
            )
            .child(text(
                &l,
                CAPTION,
                l.p.ink3,
                t!(
                    "Название видно в дневнике и в Здоровье.",
                    "The name shows in the diary and in Health."
                ),
            ))
    }
}

pub struct DetachSheet {
    env: Env,
    draft: i64,
    _subs: Vec<Subscription>,
}

impl DetachSheet {
    pub fn new(env: Env, draft: i64, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subs = vec![cx.observe(&env.stores.inbox, |_, _, cx| cx.notify())];
        Self {
            env,
            draft,
            _subs: subs,
        }
    }
}

impl Render for DetachSheet {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let joins = self
            .env
            .stores
            .inbox
            .read(cx)
            .shown_draft(self.draft)
            .map(|d| d.joins)
            .unwrap_or_default();
        let mut list = col().gap(px(12.)).child(text(
            &l,
            CAPTION,
            p.ink3,
            t!(
                "Эти фото ты добавил сам, и они присоединились по времени. Отдельные — станут своим черновиком.",
                "You added these photos yourself and they joined by time. Split off, they become a draft of their own."
            ),
        ));
        if joins.is_empty() {
            list = list.child(text(
                &l,
                BODY_M,
                p.ink2,
                t!("Отделять нечего.", "Nothing to split off."),
            ));
        }
        for (i, j) in joins.iter().enumerate() {
            let backend = self.env.stores.inbox.clone();
            let nav = self.env.nav.clone();
            let (id, join) = (self.draft, j.id.clone());
            let when = match j.at {
                Some(at) => tf!(
                    "добавлено в {} · {}",
                    "added at {} · {}",
                    at.list(),
                    crate::fmt::count(j.photos.len() as i64, crate::fmt::words::PHOTOS)
                ),
                None => crate::fmt::count(j.photos.len() as i64, crate::fmt::words::PHOTOS),
            };
            list = list.child(
                row()
                    .gap(px(10.))
                    .child(
                        row().flex_none().gap(px(4.)).children(
                            j.photos
                                .iter()
                                .take(3)
                                .map(|k| PhotoTile::new(k.clone(), 48.).radius(10.)),
                        ),
                    )
                    .child(text(&l, CAPTION, p.ink2, when).flex_1().min_w_0())
                    .child(
                        Btn::new(
                            ElementId::Name(format!("S16-detach-{i}").into()),
                            BtnKind::Secondary,
                            BtnSize::S,
                        )
                        .label(t!("Отделить", "Split off"))
                        .mark(format!("S16-detach-{i}"))
                        .on_click(move |_, _, cx| {
                            let join_id = join.clone();
                            backend.update(cx, |s, cx| {
                                s.send(Intent::DetachPhotos { id, join_id }, cx)
                            });
                            nav.update(cx, |n, cx| n.close_sheet(cx));
                        }),
                    ),
            );
        }
        list
    }
}
