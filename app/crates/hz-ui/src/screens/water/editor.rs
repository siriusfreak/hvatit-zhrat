//! S44 · Ёмкость (ADR-0005 §6.3; DESIGN.md S44): a new container from a photo, or one of the list; and S45 ·
//! Сколько выпил (§6.4).
//!
//! S44: the photo (the camera or the gallery; «Переснять», «Убрать фото»), what the AI is doing with it («Смотрю на
//! ёмкость…», not a container, no answer, no network, no consent), the fields «Название», «Объём» with its chips
//! and the AI's confidence, «Приметы», «По умолчанию», «Сохранить» and, for one of the list, «Удалить ёмкость»
//! with its confirmation. The AI's answer fills the fields the person has not touched; touched ones stay.
//!
//! S45: the shares ¼ ⅓ ½ ¾ «целая» «две», the amount in steps of 10 (a typed amount drops the chip), «из 750 мл»,
//! «Добавить · 375 мл», «Изменить ёмкость».

use std::rc::Rc;

use gpui::{
    AppContext as _, Context, Entity, Focusable as _, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Role, StatefulInteractiveElement as _, Styled as _, Subscription,
    Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::input::{InputEvent, Textarea, TextareaState};
use hz_core::{
    containers::{self as core, Container, Ref},
    platform::KeyboardKind,
};

use super::{
    containers::{FRACTIONS, Look, basis_word, fraction_chip},
    list::{editor_action, pic},
};
use crate::{
    components::{
        Action, Btn, BtnKind, BtnSize,
        chips::{TagKind, answer_chip, tag},
        col,
        controls::{Amount, amount_row, toggle},
        field::{FieldEvent, FieldNote, TextField},
        overlay::dialog,
        row,
        surface::{BannerKind, banner},
        text,
    },
    design::{BODY, BODY_M, CAPTION, LABEL, Look as DLook, R_LG, look},
    fmt,
    icons::{Ic, icon},
    keyboard::{SoftField as _, pinned_sheet, show_field},
    marks,
    photo::PhotoTile,
    screens::{
        bank::stepper::{Repeat, Stepping, round_button, spin_value, stop_on_blur},
        capture::parts::{HeaderEnd, sheet_header},
    },
    shell::{Env, routes::Route},
};

/// The volume chips under «Объём».
const VOLUMES: [i32; 5] = [250, 330, 500, 750, 1000];

pub struct ContainerSheet {
    env: Env,
    target: Option<Ref>,
    name: Entity<TextField>,
    volume: Entity<TextField>,
    features: Entity<TextareaState>,
    default: bool,
    /// The fields the person typed in (the AI's answer leaves them alone).
    touched: (bool, bool, bool),
    /// The suggestion already put into the fields (`Editor::filled`).
    applied: u64,
    /// The fields are being filled from code: their change events are not the person's.
    filling: bool,
    _subs: Vec<Subscription>,
}

impl ContainerSheet {
    pub fn new(env: Env, target: Option<Ref>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = env.stores.containers.clone();
        // Opened by a route (a link, the gallery) rather than a button: the editor starts here.
        let fresh = store
            .read(cx)
            .editor
            .as_ref()
            .is_none_or(|e| match (&target, &e.target) {
                (None, None) => false,
                (Some(r), Some(c)) => !c.is(r) && c.reference() != *r,
                _ => true,
            });
        if fresh {
            store.update(cx, |s, cx| s.open_editor(target.as_ref(), cx));
        }
        let editing = store
            .read(cx)
            .editor
            .as_ref()
            .and_then(|e| e.target.clone());
        let first = store.read(cx).list().is_empty();
        let name = cx.new(|cx| {
            let mut f = TextField::new(
                t!("Зелёная бутылка", "Green bottle"),
                KeyboardKind::Default,
                window,
                cx,
            );
            if let Some(c) = &editing {
                f.set_value(&c.name, window, cx);
            }
            f
        });
        let volume = cx.new(|cx| {
            let mut f =
                TextField::new("750", KeyboardKind::Number, window, cx).with_unit(fmt::units::ml());
            if let Some(c) = &editing {
                f.set_value(&c.volume_ml.to_string(), window, cx);
            }
            f
        });
        let start = editing
            .as_ref()
            .map(|c| c.features.clone())
            .unwrap_or_default();
        let features = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder(t!(
                    "цвет, крышка, рисунок, вмятины",
                    "colour, lid, print, dents"
                ))
                .auto_grow(3, 5)
                .default_value(start)
        });
        let subs = vec![
            cx.observe_in(&store, window, |this: &mut Self, _, window, cx| {
                this.fill(window, cx);
                cx.notify();
            }),
            cx.subscribe(&name, |this: &mut Self, f, ev: &FieldEvent, cx| {
                if let FieldEvent::Changed(_) = ev {
                    if !this.filling {
                        this.touched.0 = true;
                    }
                    f.update(cx, |f, cx| f.set_note(FieldNote::None, cx));
                }
            }),
            cx.subscribe(&volume, |this: &mut Self, f, ev: &FieldEvent, cx| {
                if let FieldEvent::Changed(_) = ev {
                    if !this.filling {
                        this.touched.1 = true;
                    }
                    f.update(cx, |f, cx| f.set_note(FieldNote::None, cx));
                    cx.notify();
                }
            }),
            cx.subscribe_in(
                &features,
                window,
                |this: &mut Self, _, ev: &InputEvent, _, _| match ev {
                    InputEvent::Change => {
                        if !this.filling {
                            this.touched.2 = true;
                        }
                    }
                    InputEvent::Focus | InputEvent::Blur | InputEvent::PressEnter { .. } => {}
                },
            ),
        ];
        let mut me = Self {
            env,
            target,
            name,
            volume,
            features,
            default: editing.as_ref().map(|c| c.is_default).unwrap_or(first),
            touched: (editing.is_some(), editing.is_some(), editing.is_some()),
            applied: 0,
            filling: false,
            _subs: subs,
        };
        me.fill(window, cx);
        me
    }

    /// Puts a new suggestion of the AI into the fields the person has not touched.
    fn fill(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((filled, s)) = self
            .env
            .stores
            .containers
            .read(cx)
            .editor
            .as_ref()
            .and_then(|e| e.suggestion.clone().map(|s| (e.filled, s)))
        else {
            return;
        };
        if filled == self.applied {
            return;
        }
        self.applied = filled;
        self.filling = true;
        if !self.touched.0 && !s.name.is_empty() {
            let n = core::clip_name(&s.name);
            self.name.update(cx, |f, cx| f.set_value(&n, window, cx));
        }
        if !self.touched.1 && s.volume_ml > 0 {
            let v = s.volume_ml.to_string();
            self.volume.update(cx, |f, cx| f.set_value(&v, window, cx));
        }
        if !self.touched.2 && !s.features.is_empty() {
            let f = s.features.clone();
            self.features.update(cx, |i, cx| i.set_value(f, window, cx));
        }
        self.filling = false;
    }

    fn volume_value(&self, cx: &gpui::App) -> Option<i32> {
        let v = self.volume.read(cx).value(cx);
        let digits: String = v.chars().filter(|c| c.is_ascii_digit()).collect();
        digits.parse().ok()
    }

    fn close(&self, cx: &mut gpui::App) {
        self.env
            .stores
            .containers
            .update(cx, |s, cx| s.close_editor(cx));
        self.env.nav.update(cx, |n, cx| n.close_sheet(cx));
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = core::check_name(&self.name.read(cx).value(cx));
        let volume = self
            .volume_value(cx)
            .ok_or(core::volume_error())
            .and_then(core::check_volume);
        let features = core::check_features(&self.features.read(cx).value());
        // «Сохранить» stays in place while the fields scroll: the first wrong one comes to the person.
        let mut wrong: Option<Entity<TextField>> = None;
        if let Err(m) = &name {
            let m = *m;
            self.name
                .update(cx, |f, cx| f.set_note(FieldNote::Error(m.into()), cx));
            wrong = Some(self.name.clone());
        }
        if let Err(m) = &volume {
            let m = *m;
            self.volume
                .update(cx, |f, cx| f.set_note(FieldNote::Error(m.into()), cx));
            wrong.get_or_insert(self.volume.clone());
        }
        let (Ok(name), Ok(volume), Ok(features)) = (name, volume, features) else {
            if let Some(field) = wrong {
                field.update(cx, |f, cx| f.show(window, cx));
            } else {
                show_field(&self.features, window, cx);
                self.env.stores.toasts.update(cx, |t, cx| {
                    t.info(
                        Ic::TriangleAlert,
                        t!(
                            "Приметы — не длиннее 400 знаков",
                            "Features: at most 400 characters"
                        ),
                        None,
                        cx,
                    );
                });
            }
            return;
        };
        let default = self.default;
        self.env
            .stores
            .containers
            .update(cx, |s, cx| s.save(name, volume, features, default, cx));
        self.env.nav.update(cx, |n, cx| n.close_sheet(cx));
    }

    fn photo_block(
        &self,
        l: &DLook,
        editor: &super::containers::Editor,
        ai: bool,
    ) -> gpui::AnyElement {
        let p = l.p;
        let store = self.env.stores.containers.clone();
        let take = |camera: bool| {
            let store = store.clone();
            move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut gpui::App| {
                store.update(cx, |s, cx| s.take_photo(camera, ai, cx))
            }
        };
        if editor.preview.is_empty() {
            return col()
                .h(px(180.))
                .rounded(px(R_LG))
                .bg(p.subtle)
                .items_center()
                .justify_center()
                .gap(px(10.))
                .px(px(16.))
                .child(icon(Ic::Camera, 28., p.ink3))
                .child(
                    row()
                        .flex_wrap()
                        .justify_center()
                        .gap(px(8.))
                        .child(
                            Btn::new("S44-camera", BtnKind::Secondary, BtnSize::M)
                                .icon(Ic::Camera)
                                .label(t!("Сфотографировать", "Take a photo"))
                                .nowrap()
                                .mark("S44-camera")
                                .on_click(take(true)),
                        )
                        .child(
                            Btn::new("S44-gallery", BtnKind::Secondary, BtnSize::M)
                                .icon(Ic::Images)
                                .label(t!("Из галереи", "From gallery"))
                                .nowrap()
                                .mark("S44-gallery")
                                .on_click(take(false)),
                        ),
                )
                .into_any_element();
        }
        let float = |id: &'static str, ic: Ic, label: &'static str| {
            div()
                .id(id)
                .relative()
                .size(px(44.))
                .rounded(px(22.))
                .bg(p.surface)
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .role(Role::Button)
                .aria_label(label)
                .child(icon(ic, 20., p.ink))
                .child(marks::mark(id))
        };
        let remove = {
            let store = store.clone();
            float(
                "S44-remove-photo",
                Ic::Trash,
                t!("Убрать фото", "Remove photo"),
            )
            .on_click(move |_, _, cx| store.update(cx, |s, cx| s.remove_photo(cx)))
        };
        div()
            .relative()
            .h(px(180.))
            .child(
                PhotoTile::new(editor.preview.clone(), 180.)
                    .grow(180.)
                    .radius(16.)
                    .edge(640),
            )
            .child(
                row()
                    .absolute()
                    .right(px(10.))
                    .bottom(px(10.))
                    .gap(px(8.))
                    .child(
                        float("S44-retake", Ic::Camera, t!("Переснять", "Retake"))
                            .on_click(take(true)),
                    )
                    .child(remove),
            )
            .into_any_element()
    }
}

/// A field the AI is still filling in: its shape, breathing.
fn field_ghost(l: &DLook, id: &'static str, share: f32, height: f32) -> gpui::AnyElement {
    crate::components::pulse(
        l,
        id,
        div()
            .w(gpui::relative(share))
            .h(px(height))
            .rounded(px(R_LG))
            .bg(l.p.subtle),
    )
    .into_any_element()
}

impl Render for ContainerSheet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let ai = self.env.stores.account.read(cx).me.ai_consent;
        let Some(editor) = self.env.stores.containers.read(cx).editor.clone() else {
            // Saved or closed: the sheet is on its way out.
            return col().into_any_element();
        };
        let same = editor
            .suggestion
            .as_ref()
            .filter(|s| s.same_as != 0)
            .and_then(|s| {
                self.env
                    .stores
                    .containers
                    .read(cx)
                    .find(&Ref::Id(s.same_as))
            })
            .filter(|c| editor.target.as_ref().is_none_or(|t| t.id != c.id));
        let title = match &editor.target {
            None => t!("Новая ёмкость", "New container").to_string(),
            Some(c) => c.name.clone(),
        };
        let me = cx.entity().downgrade();
        let close: Action = {
            let me = me.clone();
            Rc::new(move |_, cx| {
                let _ = me.update(cx, |s, cx| s.close(cx));
            })
        };
        let store = self.env.stores.containers.clone();
        let header = sheet_header(&l, "S44", &title, HeaderEnd::Close(close), 14.);
        let mut sheet = col().gap(px(14.));

        // What the AI is doing with the photo.
        let consent_banner = !ai && !editor.preview.is_empty() || editor.look == Look::NoConsent;
        if consent_banner {
            let nav = self.env.nav.clone();
            let store = store.clone();
            sheet = sheet.child(banner(
                &l,
                "S44-no-consent",
                BannerKind::Attention,
                Ic::ScanEye,
                None,
                t!(
                    "ИИ не видит фото — заполни поля сам",
                    "The AI doesn't see photos — fill in the fields yourself"
                ),
                Some((
                    t!("Согласиться", "Agree"),
                    Box::new(move |_, _, cx| {
                        store.update(cx, |s, cx| s.close_editor(cx));
                        nav.update(cx, |n, cx| {
                            n.close_sheet(cx);
                            n.push(Route::Consent, cx)
                        })
                    }),
                )),
            ));
        }
        sheet = sheet.child(self.photo_block(&l, &editor, ai));
        let looking = matches!(editor.look, Look::Looking | Look::Uploading);
        sheet = match &editor.look {
            Look::Looking | Look::Uploading => sheet.child(
                row()
                    .gap(px(8.))
                    .child(icon(Ic::LoaderCircle, 16., p.water_ink))
                    .child(text(
                        &l,
                        CAPTION,
                        p.ink2,
                        if editor.look == Look::Uploading {
                            t!("Загружаю фото…", "Uploading the photo…")
                        } else {
                            t!("Смотрю на ёмкость…", "Looking at the container…")
                        },
                    ))
                    .child(marks::mark("S44-looking")),
            ),
            Look::NotContainer(note) => {
                let body = if note.is_empty() {
                    t!(
                        "Не вижу тут бутылку или стакан",
                        "I don't see a bottle or a glass here"
                    )
                    .to_string()
                } else {
                    tf!(
                        "Не вижу тут бутылку или стакан: {note}",
                        "I don't see a bottle or a glass here: {note}"
                    )
                };
                let store = store.clone();
                sheet.child(banner(
                    &l,
                    "S44-not-container",
                    BannerKind::Attention,
                    Ic::TriangleAlert,
                    None,
                    &body,
                    Some((
                        t!("Переснять", "Retake"),
                        Box::new(move |_, _, cx| {
                            store.update(cx, |s, cx| s.take_photo(true, ai, cx))
                        }),
                    )),
                ))
            }
            Look::Failed(_) => {
                let store = store.clone();
                sheet.child(banner(
                    &l,
                    "S44-failed",
                    BannerKind::Error,
                    Ic::CircleX,
                    None,
                    t!(
                        "ИИ не ответил — заполни сам или попробуй ещё раз",
                        "The AI didn't answer — fill it in yourself or try again"
                    ),
                    Some((
                        t!("Повторить", "Retry"),
                        Box::new(move |_, _, cx| store.update(cx, |s, cx| s.analyze_again(cx))),
                    )),
                ))
            }
            Look::Offline => sheet.child(banner(
                &l,
                "S44-offline",
                BannerKind::Quiet,
                Ic::WifiOff,
                None,
                t!(
                    "Нет связи — заполни сам, фото уйдёт, как появится сеть",
                    "No connection — fill it in yourself, the photo goes once it's back"
                ),
                None,
            )),
            _ => sheet,
        };
        if let Some(c) = &same {
            let store = store.clone();
            let name = c.name.clone();
            sheet = sheet.child(banner(
                &l,
                "S44-same",
                BannerKind::Water,
                Ic::GlassWater,
                None,
                &tf!("Похоже, это «{name}»", "Looks like “{name}”"),
                Some((
                    t!("Открыть её", "Open it"),
                    Box::new(move |_, _, cx| store.update(cx, |s, cx| s.open_same(cx))),
                )),
            ));
        }

        // The fields: skeletons while the AI looks at a photo of a new container.
        let label = |s: &str| text(&l, LABEL, p.ink2, s.to_string()).px(px(4.));
        if looking && editor.is_new() && !self.touched.0 && !self.touched.1 {
            sheet = sheet.child(
                col()
                    .gap(px(12.))
                    .child(field_ghost(&l, "S44-skeleton-name", 0.7, 56.))
                    .child(field_ghost(&l, "S44-skeleton-volume", 0.45, 56.))
                    .child(field_ghost(&l, "S44-skeleton-features", 1., 92.)),
            );
        } else {
            let vol = self.volume_value(cx);
            let chips = row()
                .flex_wrap()
                .gap(px(8.))
                .children(VOLUMES.iter().map(|&v| {
                    let volume = self.volume.clone();
                    let me = me.clone();
                    answer_chip(
                        &l,
                        gpui::ElementId::Name(format!("S44-volume-{v}").into()),
                        &fmt::int(v as i64),
                        vol == Some(v),
                        move |_, window, cx| {
                            volume.update(cx, |f, cx| f.set_value(&v.to_string(), window, cx));
                            let _ = me.update(cx, |s, cx| {
                                s.touched.1 = true;
                                cx.notify()
                            });
                        },
                    )
                }));
            let basis = editor.suggestion.as_ref().and_then(|s| {
                let c = s.confidence?;
                (s.volume_ml > 0 && vol == Some(s.volume_ml)).then(|| {
                    let kind = match c {
                        crate::components::chips::Confidence::High => TagKind::Good,
                        crate::components::chips::Confidence::Medium => TagKind::Warn,
                        crate::components::chips::Confidence::Low => TagKind::Bad,
                    };
                    row()
                        .flex_wrap()
                        .gap(px(8.))
                        .items_center()
                        .child(tag(&l, kind, Some(Ic::ScanEye), basis_word(c)))
                        .when(!s.basis.is_empty(), |r| {
                            r.child(text(&l, CAPTION, p.ink3, s.basis.clone()).flex_1())
                        })
                })
            });
            let focus = self.features.read(cx).focus_handle(cx);
            let focused = focus.is_focused(window);
            let edge = if focused { p.focus } else { p.field };
            sheet = sheet
                .child(
                    col()
                        .gap(px(6.))
                        .child(label(t!("Название", "Name")))
                        .child(
                            div()
                                .relative()
                                .child(self.name.clone())
                                .child(marks::mark("S44-name")),
                        ),
                )
                .child(
                    col()
                        .gap(px(6.))
                        .child(label(t!("Объём", "Volume")))
                        .child(
                            div()
                                .relative()
                                .child(self.volume.clone())
                                .child(marks::mark("S44-volume")),
                        )
                        .child(chips.pt(px(2.)))
                        .children(basis),
                )
                .child(
                    col()
                        .gap(px(6.))
                        .child(label(t!("Приметы", "Features")))
                        .child(
                            l.role(row(), BODY)
                                .relative()
                                .items_start()
                                .min_h(px(72.))
                                .px(px(4.))
                                .py(px(2.))
                                .rounded(px(R_LG))
                                .bg(p.surface)
                                .border(px(if focused { 2. } else { 1.5 }))
                                .border_color(edge)
                                .child(
                                    div().flex_1().min_w_0().child(
                                        l.role(
                                            Textarea::new(&self.features).appearance(false),
                                            BODY,
                                        )
                                        .px_0()
                                        .py_0()
                                        .text_color(p.ink),
                                    ),
                                )
                                .child(marks::mark("S44-features"))
                                .soft_field(&self.features, KeyboardKind::Default),
                        )
                        .child(
                            text(
                                &l,
                                CAPTION,
                                p.ink3,
                                t!(
                                    "По ним я узнаю её на фото: цвет, крышка, рисунок",
                                    "I'll recognise it in photos by these: colour, lid, print"
                                ),
                            )
                            .px(px(4.)),
                        ),
                );
        }
        let on = self.default;
        sheet = sheet.child(
            row()
                .gap(px(12.))
                .px(px(4.))
                .child(
                    col()
                        .flex_1()
                        .min_w_0()
                        .child(text(&l, BODY_M, p.ink, t!("По умолчанию", "Default")))
                        .child(text(
                            &l,
                            CAPTION,
                            p.ink3,
                            t!("для «выпил бутылку»", "for “drank a bottle”"),
                        )),
                )
                .child(
                    div()
                        .relative()
                        .child(toggle(
                            &l,
                            "S44-default-toggle",
                            t!("По умолчанию", "Default"),
                            on,
                            false,
                            {
                                let me = me.clone();
                                move |_, _, cx| {
                                    let _ = me.update(cx, |s, cx| {
                                        s.default = !on;
                                        cx.notify()
                                    });
                                }
                            },
                        ))
                        .child(marks::mark("S44-default")),
                ),
        );
        let mut action = col().gap(px(14.)).pt(px(14.)).child(
            Btn::new("S44-save", BtnKind::Primary, BtnSize::L)
                .label(t!("Сохранить", "Save"))
                .block()
                .mark("S44-save")
                .on_click({
                    let me = me.clone();
                    move |_, window, cx| {
                        let _ = me.update(cx, |s, cx| s.save(window, cx));
                    }
                }),
        );
        let mut question = None;
        if let Some(c) = &editor.target {
            if editor.confirm_delete {
                let (store2, store3, nav) = (store.clone(), store.clone(), self.env.nav.clone());
                let r = c.reference();
                let name = c.name.clone();
                question = Some(dialog(
                    &l,
                    &tf!("Удалить «{name}»?", "Delete “{name}”?"),
                    t!("Записи воды останутся.", "Logged water stays."),
                    vec![
                        Btn::new("S44-delete-yes", BtnKind::DangerOutline, BtnSize::M)
                            .label(t!("Удалить", "Delete"))
                            .block()
                            .mark("S44-delete-yes")
                            .on_click(move |_, _, cx| {
                                store2.update(cx, |s, cx| {
                                    s.close_editor(cx);
                                    s.delete(&r, cx)
                                });
                                nav.update(cx, |n, cx| n.close_sheet(cx));
                            })
                            .into_any_element(),
                        Btn::new("S44-delete-no", BtnKind::Tertiary, BtnSize::M)
                            .label(t!("Отмена", "Cancel"))
                            .block()
                            .mark("S44-delete-no")
                            .on_click(move |_, _, cx| {
                                store3.update(cx, |s, cx| s.set_confirm_delete(false, cx))
                            })
                            .into_any_element(),
                    ],
                ));
            } else {
                let store = store.clone();
                action = action.child(
                    Btn::new("S44-delete", BtnKind::DangerText, BtnSize::M)
                        .label(t!("Удалить ёмкость", "Delete container"))
                        .icon(Ic::Trash)
                        .block()
                        .mark("S44-delete")
                        .on_click(move |_, _, cx| {
                            store.update(cx, |s, cx| s.set_confirm_delete(true, cx))
                        }),
                );
            }
        }
        let _ = &self.target;
        pinned_sheet(
            &l,
            "S44-body",
            Some(header.into_any_element()),
            sheet,
            action,
            window,
            cx,
        )
        .children(question)
        .into_any_element()
    }
}

// ---------------------------------------------------------------- S45

/// S45 «Сколько выпил»: a share or an amount of one container.
pub struct ContainerAmountSheet {
    env: Env,
    target: Ref,
    ml: i64,
    /// The chip chosen (None once the amount was typed).
    fraction: Option<f64>,
    repeat: Repeat,
    _subs: Vec<Subscription>,
}

impl ContainerAmountSheet {
    pub fn new(env: Env, target: Ref, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let ml = env
            .stores
            .containers
            .read(cx)
            .find(&target)
            .map(|c| c.pour(0.5) as i64)
            .unwrap_or(250);
        Self {
            env,
            target,
            ml,
            fraction: Some(0.5),
            repeat: Repeat::default(),
            _subs: vec![stop_on_blur(window, cx)],
        }
    }

    fn container(&self, cx: &gpui::App) -> Option<Container> {
        self.env.stores.containers.read(cx).find(&self.target)
    }
}

impl Stepping for ContainerAmountSheet {
    fn step(&mut self, sign: f64, times: f64, cx: &mut Context<Self>) {
        let d = (sign * 10. * times) as i64;
        self.ml = (self.ml + d).clamp(core::MIN_POUR_ML as i64, core::MAX_POUR_ML as i64);
        self.fraction = None;
        cx.notify();
    }

    fn repeat(&mut self) -> &mut Repeat {
        &mut self.repeat
    }
}

impl Render for ContainerAmountSheet {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let Some(c) = self.container(cx) else {
            // Deleted meanwhile.
            return col()
                .gap(px(14.))
                .child(text(
                    &l,
                    BODY,
                    p.ink2,
                    t!("Ёмкости больше нет", "The container is gone"),
                ))
                .into_any_element();
        };
        let me = cx.entity().downgrade();
        let close: Action = {
            let nav = self.env.nav.clone();
            Rc::new(move |_, cx| nav.update(cx, |n, cx| n.close_sheet(cx)))
        };
        let ml = self.ml;
        let chips = row()
            .flex_wrap()
            .gap(px(8.))
            .children(FRACTIONS.iter().map(|&f| {
                let me = me.clone();
                let label = fraction_chip(f);
                let pour = c.pour(f) as i64;
                answer_chip(
                    &l,
                    gpui::ElementId::Name(
                        format!("S45-share-{}", (f * 100.).round() as i64).into(),
                    ),
                    &label,
                    self.fraction.is_some_and(|x| (x - f).abs() < 1e-6),
                    move |_, _, cx| {
                        let _ = me.update(cx, |s, cx| {
                            s.fraction = Some(f);
                            s.ml = pour;
                            cx.notify();
                        });
                    },
                )
            }));
        let add = {
            let (store, nav, c, fraction) = (
                self.env.stores.containers.clone(),
                self.env.nav.clone(),
                c.clone(),
                self.fraction.unwrap_or(0.),
            );
            Btn::new("S45-add", BtnKind::Primary, BtnSize::L)
                .label({
                    let ml = fmt::ml(ml);
                    tf!("Добавить · {ml}", "Add · {ml}")
                })
                .block()
                .mark("S45-add")
                .on_click(move |_, _, cx| {
                    store.update(cx, |s, cx| s.pour_ml(&c, ml as i32, fraction, cx));
                    nav.update(cx, |n, cx| n.close_sheet(cx));
                })
        };
        let edit = {
            let open = editor_action(&self.env, Some(c.reference()));
            Btn::new("S45-edit", BtnKind::Tertiary, BtnSize::M)
                .label(t!("Изменить ёмкость", "Edit container"))
                .block()
                .mark("S45-edit")
                .on_click(move |_, window, cx| open(window, cx))
        };
        col()
            .gap(px(14.))
            .child(
                row()
                    .gap(px(14.))
                    .pt(px(12.))
                    .pl(px(5.))
                    .child(pic(&l, &c, 40.))
                    .child(
                        sheet_header(&l, "S45", &c.name, HeaderEnd::Close(close), 0.)
                            .flex_1()
                            .min_w_0()
                            .pt(px(0.)),
                    ),
            )
            .child(chips)
            .child(
                amount_row(
                    round_button(&l, "S45-minus", Ic::Minus, t!("Меньше", "Less"), -1., cx),
                    spin_value(
                        div()
                            .id("S45-value")
                            .child(Amount::new(fmt::int(ml)).unit(fmt::units::ml())),
                        fmt::ml(ml),
                        ml as f64,
                        core::MIN_POUR_ML as f64,
                        core::MAX_POUR_ML as f64,
                        10.,
                        cx,
                    ),
                    round_button(&l, "S45-plus", Ic::Plus, t!("Больше", "More"), 1., cx),
                )
                .pt(px(4.)),
            )
            .child(
                text(&l, CAPTION, p.ink3, {
                    let v = fmt::ml(c.volume_ml as i64);
                    tf!("из {v}", "of {v}")
                })
                .w_full()
                .text_center(),
            )
            .child(add)
            .child(edit)
            .into_any_element()
    }
}
