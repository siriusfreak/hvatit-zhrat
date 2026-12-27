//! S04 · Переезд из Telegram — `/onboarding/telegram` (step 2; also Settings → Telegram, S02 «Ввести ключ» and
//! `https://hvatit.siriusfrk.me/link?code=…`, which fills the key in) (DESIGN.md §10, §9.8).
//!
//! What moves and that the bot keeps working; a `subtle` panel imitating the chat («/app» and the bot's key); the
//! key field: upper-cased as typed, a dash after four symbols, spaces and dashes ignored, Crockford's aliases
//! folded (O→0, I/L→1) and so are the Cyrillic letters that look like the key's (a key typed on the Russian
//! layout: К, М, Р, Х…), «Вставить» from the clipboard; a complete key asks `LinkTelegram(code)` for its preview
//! at once. Under the field: the diary found («Нашёл дневник «Саша»: 412 приёмов пищи с 3 марта…»), what this
//! account moves there (`NEEDS_CONFIRM`), why the key did not work (the field in its error state, §9.8), or that
//! other letters cannot be in a key. «Перенести данные» (`LinkTelegram(code, confirm=true)`, busy «Переношу…»,
//! toast «Готово: 412 приёмов здесь»), «Начать с чистого листа».

use gpui::{
    AppContext as _, BoxShadow, ClickEvent, Context, ElementId, Entity, EventEmitter, FocusHandle,
    Focusable as _, InteractiveElement as _, IntoElement, ParentElement as _, Render, Role,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, point,
    prelude::FluentBuilder as _, px,
};
use gpui_component::input::{Input, InputEvent, InputState};
use hz_core::platform::KeyboardKind;

use crate::{
    components::{
        Btn, BtnKind, BtnSize, col,
        field::{key_complete, normalize_key},
        hit_pad, row, spinner, text,
    },
    design::{BODY, BUTTON_L, CAPTION, H1, LABEL, NUM_M, R_LG, R_XL, look, sh_btn},
    icons::{Ic, icon, icon_w},
    marks,
    platform::{keyboard, keyboard_down_on_release},
    screens::{
        onboarding::{
            flow,
            kit::{self, bottom, centred, dots, screen, top},
        },
        settings::account::{AccountEvent, AccountStore, Busy, LinkPhase, Step},
    },
    shell::{Env, routes::Route},
    stores::Gate,
};

/// Cyrillic letters that look like the key's Latin ones, as a key copied by eye on the Russian layout comes in
/// («7К3М-Q9РХ»): folded before [`normalize_key`] (which keeps only Crockford's symbols).
fn fold_lookalikes(raw: &str) -> String {
    raw.chars()
        .map(|c| match c {
            'А' | 'а' => 'A',
            'В' | 'в' => 'B',
            'Е' | 'е' | 'Ё' | 'ё' => 'E',
            'К' | 'к' => 'K',
            'М' | 'м' => 'M',
            'Н' | 'н' => 'H',
            'О' | 'о' => '0',
            'Р' | 'р' => 'P',
            'С' | 'с' => 'C',
            'Т' | 'т' => 'T',
            'У' | 'у' => 'Y',
            'Х' | 'х' => 'X',
            'З' | 'з' => '3',
            c => c,
        })
        .collect()
}

/// The key as typed or pasted: normalised, and whether letters that cannot be in a key were dropped (another
/// alphabet, not a look-alike).
pub fn read_key(raw: &str) -> (String, bool) {
    let folded = fold_lookalikes(raw);
    let foreign = folded
        .chars()
        .any(|c| c.is_alphabetic() && !c.is_ascii_alphabetic());
    (normalize_key(&folded), foreign)
}

/// An invite code (`XXXX-XXXX-XXXX`, ADR-0002) as typed or pasted, read as [`read_key`] reads the bot's key.
pub fn read_invite(raw: &str) -> (String, bool) {
    let folded = fold_lookalikes(raw);
    let foreign = folded
        .chars()
        .any(|c| c.is_alphabetic() && !c.is_ascii_alphabetic());
    (hz_core::server::normalize_invite(&folded), foreign)
}

/// What a [`KeyField`] reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodeFormat {
    /// The bot's import key: 8 symbols, `XXXX-XXXX` (S04).
    TelegramKey,
    /// An invite of a server in local mode: 12 symbols, `XXXX-XXXX-XXXX` (S01's invite entry).
    Invite,
}

impl CodeFormat {
    fn placeholder(self) -> &'static str {
        match self {
            CodeFormat::TelegramKey => "XXXX-XXXX",
            CodeFormat::Invite => "XXXX-XXXX-XXXX",
        }
    }

    pub fn read(self, raw: &str) -> (String, bool) {
        match self {
            CodeFormat::TelegramKey => read_key(raw),
            CodeFormat::Invite => read_invite(raw),
        }
    }

    pub fn complete(self, code: &str) -> bool {
        match self {
            CodeFormat::TelegramKey => key_complete(code),
            CodeFormat::Invite => hz_core::server::invite_complete(code),
        }
    }

    /// Symbols of a whole code.
    pub fn symbols(self) -> usize {
        match self {
            CodeFormat::TelegramKey => 8,
            CodeFormat::Invite => hz_core::server::INVITE_SYMBOLS,
        }
    }

    /// The code in a text pasted (or typed in one go), look-alike letters folded first: a link's `code=` (the
    /// administrator's message with the join link, the bot's `…/link?code=`), a code written out inside a message,
    /// or the text itself when it is only a code ([`hz_core::server::code_in_text`]). None: no code in it — the
    /// field keeps what it had and says so ([`Self::not_code`]).
    pub fn from_text(self, raw: &str) -> Option<String> {
        hz_core::server::code_in_text(&fold_lookalikes(raw), self.symbols())
    }

    /// Under the field when a pasted text holds no code.
    pub fn not_code(self) -> &'static str {
        match self {
            CodeFormat::TelegramKey => "Здесь нет ключа из бота — он выглядит так: 7K3M-Q9PX.",
            CodeFormat::Invite => "Здесь нет кода приглашения — он выглядит так: K7QM-3XPV-9DNA.",
        }
    }

    /// A pasted text read into the field: the code in it normalised, whether letters of another alphabet were
    /// dropped, and whether there was no code at all (then `kept` stays).
    fn paste(self, raw: &str, kept: &str) -> (String, bool, bool) {
        match self.from_text(raw) {
            Some(code) => {
                let (key, foreign) = self.read(&code);
                (key, foreign, false)
            }
            None => (kept.to_string(), false, true),
        }
    }

    /// The prefix of the field's ids and e2e marks: `telegram-field`, `redeem-paste`.
    fn prefix(self) -> &'static str {
        match self {
            CodeFormat::TelegramKey => "telegram",
            CodeFormat::Invite => "redeem",
        }
    }
}

/// The key field: a 56 field with the key in `NUM_M`, «Вставить» inside (its icon alone with large text); in the
/// error state (§9.8) a 2 px `bad` edge and a `circle-x` in place of «Вставить», which clears the field.
/// Normalises what is typed or pasted.
pub struct KeyField {
    pub input: Entity<InputState>,
    format: CodeFormat,
    /// The key as it stands (normalised): a paste without a code leaves it.
    value: String,
    focus: FocusHandle,
    /// The field has the focus (and raised the keyboard).
    focused: bool,
    failed: bool,
    _subs: Vec<Subscription>,
}

/// The key as it stands after an edit (normalised), whether letters of another alphabet were dropped from it, and
/// whether a pasted text held no code at all (the key stayed as it was).
#[derive(Clone, Debug, PartialEq)]
pub struct KeyChanged {
    pub key: String,
    pub foreign: bool,
    pub not_code: bool,
}

impl EventEmitter<KeyChanged> for KeyField {}

impl KeyField {
    /// The bot's key (S04).
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::with_format(CodeFormat::TelegramKey, window, cx)
    }

    pub fn with_format(format: CodeFormat, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(format.placeholder()));
        let focus = input.read(cx).focus_handle(cx);
        let sub = cx.subscribe_in(
            &input,
            window,
            |this, input, ev: &InputEvent, window, cx| match ev {
                InputEvent::Focus => {
                    this.focused = true;
                    keyboard(cx, true, KeyboardKind::Default);
                    cx.notify();
                }
                InputEvent::Blur => {
                    this.focused = false;
                    keyboard(cx, false, KeyboardKind::Default);
                    cx.notify();
                }
                InputEvent::Change => {
                    let raw = input.read(cx).value().to_string();
                    // More than one symbol at once is a paste (the system's, into the field): the code is looked
                    // for in it, as «Вставить» does — a whole message must not turn into a wrong code.
                    let pasted = raw.chars().count() > this.value.chars().count() + 1;
                    let (key, foreign, not_code) = if pasted {
                        this.format.paste(&raw, &this.value)
                    } else {
                        let (key, foreign) = this.format.read(&raw);
                        (key, foreign, false)
                    };
                    if key != raw {
                        // The typed text is rewritten (upper case, the dash); `set_value` raises no Change of its
                        // own and leaves the caret at the end.
                        this.input
                            .update(cx, |s, cx| s.set_value(key.clone(), window, cx));
                    }
                    this.value = key.clone();
                    cx.emit(KeyChanged {
                        key,
                        foreign,
                        not_code,
                    });
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {}
            },
        );
        keyboard_down_on_release(cx, |this: &Self| this.focused);
        Self {
            input,
            format,
            value: String::new(),
            focus,
            focused: false,
            failed: false,
            _subs: vec![sub],
        }
    }

    /// The key from outside (a deep link, «Вставить»): the code in the text normalised, the caret at its end. A
    /// complete key leaves the soft keyboard down (or puts it away), so «Перенести данные» stays in sight; an
    /// incomplete one focuses the field for the rest. A text without a code leaves the field as it was.
    pub fn put(&mut self, raw: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (key, foreign, not_code) = self.format.paste(raw, &self.value);
        self.value = key.clone();
        self.input
            .update(cx, |s, cx| s.set_value(key.clone(), window, cx));
        if self.format.complete(&key) {
            if self.focus.is_focused(window) {
                window.blur(cx);
            }
        } else {
            self.input.update(cx, |s, cx| s.focus(window, cx));
        }
        cx.emit(KeyChanged {
            key,
            foreign,
            not_code,
        });
        cx.notify();
    }

    pub fn set_failed(&mut self, failed: bool, cx: &mut Context<Self>) {
        if self.failed != failed {
            self.failed = failed;
            cx.notify();
        }
    }

    fn paste(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        let text = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .unwrap_or_default();
        if text.trim().is_empty() {
            self.input.update(cx, |s, cx| s.focus(window, cx));
            return;
        }
        self.put(&text, window, cx);
    }

    /// The `circle-x` of the error state: the field empties and takes the focus for a new key.
    fn clear(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.value.clear();
        self.input.update(cx, |s, cx| {
            s.set_value("", window, cx);
            s.focus(window, cx)
        });
        cx.emit(KeyChanged {
            key: String::new(),
            foreign: false,
            not_code: false,
        });
        cx.notify();
    }
}

impl Render for KeyField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let focused = self.focus.is_focused(window);
        let (edge_w, edge_c) = if self.failed {
            (2.0, p.bad)
        } else if focused {
            (2.0, p.focus)
        } else {
            (1.5, p.field)
        };
        let prefix = self.format.prefix();
        let end = if self.failed {
            // As the other fields' error (§9.8): `circle-x` 20 `bad_ink` inside, 8 from the edge, a 44 hit area.
            let pad = hit_pad(20.);
            div()
                .id(ElementId::Name(format!("{prefix}-clear").into()))
                .relative()
                .flex_none()
                .p(px(pad))
                .m(px(-pad))
                .mr(px(8. - pad))
                .cursor_pointer()
                .role(Role::Button)
                .aria_label(match self.format {
                    CodeFormat::TelegramKey => "Стереть ключ",
                    CodeFormat::Invite => "Стереть код",
                })
                .child(icon(Ic::CircleX, 20., p.bad_ink))
                .child(marks::mark(format!("{prefix}-clear")))
                .on_click(cx.listener(Self::clear))
                .into_any_element()
        } else {
            let paste = Btn::new(
                ElementId::Name(format!("{prefix}-paste").into()),
                BtnKind::Tint,
                BtnSize::S,
            )
            .icon(Ic::ClipboardPaste)
            .mark(format!("{prefix}-paste"))
            .on_click(cx.listener(Self::paste));
            // With large text the word would push the key out of the field: the icon alone, named for the screen
            // reader.
            if l.large_text() {
                paste.a11y("Вставить").into_any_element()
            } else {
                paste.label("Вставить").into_any_element()
            }
        };
        l.role(row(), NUM_M)
            .id(ElementId::Name(format!("{prefix}-field").into()))
            .relative()
            .min_h(px(56.))
            .pl(px(16. - edge_w))
            .pr(px(8. - edge_w))
            .gap(px(10.))
            .rounded(px(R_LG))
            .bg(p.surface)
            .border(px(edge_w))
            .border_color(edge_c)
            .text_color(p.ink)
            .when(focused && !self.failed, |d| {
                d.shadow(vec![BoxShadow {
                    color: p.accent_tint,
                    offset: point(px(0.), px(0.)),
                    blur_radius: px(0.),
                    spread_radius: px(4.),
                    inset: false,
                }])
            })
            .child(
                div().flex_1().min_w_0().child(
                    l.role(Input::new(&self.input).appearance(false), NUM_M)
                        .px_0()
                        .py_0()
                        .text_color(p.ink),
                ),
            )
            .child(end)
            .child(marks::mark(format!("{prefix}-field")))
    }
}

pub struct TelegramScreen {
    env: Env,
    account: Entity<AccountStore>,
    field: Entity<KeyField>,
    pub code: Option<String>,
    /// The last edit dropped letters of another alphabet: the hint to switch the layout.
    foreign: bool,
    /// The last paste held no key: said under the field.
    not_code: bool,
    _subs: Vec<Subscription>,
}

/// Under the key field when typed letters cannot be in a key (they were dropped).
pub const LATIN_ONLY: &str = "В ключе только латинские буквы и цифры — переключи раскладку.";

impl TelegramScreen {
    pub fn new(
        env: Env,
        code: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let account = kit::account(&env);
        let field = cx.new(|cx| KeyField::new(window, cx));
        let subs = vec![
            cx.observe(&account, |this, account, cx| {
                let failed = matches!(account.read(cx).link.phase, LinkPhase::Failed(_));
                this.field.update(cx, |f, cx| f.set_failed(failed, cx));
                cx.notify();
            }),
            cx.subscribe(&field, |this, _, ev: &KeyChanged, cx| {
                if (this.foreign, this.not_code) != (ev.foreign, ev.not_code) {
                    this.foreign = ev.foreign;
                    this.not_code = ev.not_code;
                    cx.notify();
                }
                this.account.update(cx, |a, cx| a.set_code(&ev.key, cx));
            }),
            cx.subscribe(&account, |this, _, ev: &AccountEvent, cx| {
                if *ev == AccountEvent::Linked {
                    this.done(cx);
                }
            }),
        ];
        // A key from the link (or the one already typed before the screen was left) is in the field at once.
        let start = code
            .clone()
            .or_else(|| Some(account.read(cx).link.code.clone()).filter(|c| !c.is_empty()));
        let (mut foreign, mut not_code) = (false, false);
        if let Some(c) = start {
            field.update(cx, |f, cx| f.put(&c, window, cx));
            // The field's event reaches this screen only once it exists: ask for the preview here.
            let (key, dropped, none) = CodeFormat::TelegramKey.paste(&c, "");
            (foreign, not_code) = (dropped, none);
            account.update(cx, |a, cx| a.set_code(&key, cx));
        }
        Self {
            env,
            account,
            field,
            code,
            foreign,
            not_code,
            _subs: subs,
        }
    }

    /// The transfer is done, or the person starts from scratch: the onboarding goes on, Settings gets its screen
    /// back, a key typed while waiting for access opens the app (the guard moves on).
    fn done(&mut self, cx: &mut Context<Self>) {
        let gate = self.env.stores.session.read(cx).gate;
        if flow::onboarding(&self.env, cx) || gate != Gate::Ready {
            flow::advance(&self.env, Step::Telegram, cx);
        } else {
            self.env.nav.update(cx, |n, cx| {
                n.back(cx);
            });
        }
    }

    fn fresh(&mut self, _: &ClickEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let gate = self.env.stores.session.read(cx).gate;
        if gate == Gate::Pending {
            // Waiting for access: the key was the shortcut; without it the wait goes on.
            self.env.nav.update(cx, |n, cx| {
                n.back(cx);
            });
            return;
        }
        self.done(cx);
    }
}

impl Render for TelegramScreen {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let (phase, today, moving) = {
            let a = self.account.read(cx);
            (a.link.phase.clone(), a.today, a.is_busy(Busy::Link))
        };
        let onboarding = flow::onboarding(&self.env, cx);
        let route = Route::Telegram {
            code: self.code.clone(),
        };
        let back = kit::back(&self.env, &route, cx);
        let top_bar = top(&l, back, "", onboarding.then(|| dots(&l, Step::Telegram)));

        // The chat as the bot answers /app.
        let chat = col()
            .mt(px(18.))
            .p(px(14.))
            .gap(px(8.))
            .rounded(px(R_LG))
            .bg(p.subtle)
            .child(
                row().justify_end().child(
                    text(&l, BODY, p.ink, "/app")
                        .px(px(12.))
                        .py(px(6.))
                        .bg(p.accent_tint)
                        .rounded_tl(px(16.))
                        .rounded_tr(px(4.))
                        .rounded_bl(px(16.))
                        .rounded_br(px(16.)),
                ),
            )
            .child(
                row()
                    .items_end()
                    .gap(px(8.))
                    .child(
                        div()
                            .size(px(30.))
                            .flex_none()
                            .rounded(px(15.))
                            .bg(p.surface)
                            .border_1()
                            .border_color(p.line)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon(Ic::ChefHat, 16., p.accent_ink)),
                    )
                    .child(
                        col()
                            .px(px(12.))
                            .py(px(10.))
                            .bg(p.surface)
                            .rounded_tl(px(4.))
                            .rounded_tr(px(16.))
                            .rounded_bl(px(16.))
                            .rounded_br(px(16.))
                            .child(text(&l, CAPTION, p.ink2, "Ключ для приложения:"))
                            .child(text(&l, NUM_M, p.ink, "7K3M-Q9PX").my(px(2.)))
                            .child(text(
                                &l,
                                CAPTION,
                                p.ink3,
                                "Действует 15\u{00A0}минут, один раз.",
                            )),
                    ),
            );

        let result = match &phase {
            LinkPhase::Ready(pv) | LinkPhase::Moving(pv) => Some(
                col()
                    .gap(px(8.))
                    .mt(px(10.))
                    .child(
                        row()
                            .items_start()
                            .gap(px(8.))
                            .child(icon_w(Ic::CircleCheck, 18., 2.2, p.good_ink))
                            .child(text(&l, LABEL, p.good_ink, pv.found(today)).flex_1()),
                    )
                    .children(pv.moving().map(|m| {
                        row()
                            .items_start()
                            .gap(px(8.))
                            .child(icon(Ic::Info, 18., p.ink2))
                            .child(text(&l, CAPTION, p.ink2, m).flex_1())
                    })),
            ),
            // The field carries the `circle-x`; under it the message alone, as under every field (§9.8).
            LinkPhase::Failed(e) => Some(col().mt(px(6.)).child(text(
                &l,
                LABEL,
                p.bad_ink,
                e.message(),
            ))),
            LinkPhase::Checking => Some(
                row()
                    .mt(px(10.))
                    .gap(px(8.))
                    .child(spinner(&l, "telegram-checking", 18., p.ink3))
                    .child(text(&l, CAPTION, p.ink3, "Ищу дневник…")),
            ),
            LinkPhase::Idle if self.not_code => Some(
                col().mt(px(6.)).child(
                    text(&l, CAPTION, p.ink2, CodeFormat::TelegramKey.not_code())
                        .relative()
                        .child(marks::mark("telegram-not-code")),
                ),
            ),
            LinkPhase::Idle if self.foreign => Some(
                col()
                    .mt(px(6.))
                    .child(text(&l, CAPTION, p.ink2, LATIN_ONLY)),
            ),
            LinkPhase::Idle => None,
        };

        let account = self.account.clone();
        let ready = matches!(phase, LinkPhase::Ready(_));
        let primary = if moving || matches!(phase, LinkPhase::Moving(_)) {
            // «Переношу…»: the label stays, a spinner in front, nothing to press.
            l.role(row(), BUTTON_L)
                .id("telegram-transfer")
                .h(px(56.))
                .w_full()
                .justify_center()
                .gap(px(8.))
                .rounded(px(R_XL))
                .bg(p.accent)
                .shadow(sh_btn(&p))
                .text_color(p.accent_on)
                .child(spinner(&l, "telegram-moving", 20., p.accent_on))
                .child("Переношу…")
                .into_any_element()
        } else {
            Btn::new("telegram-transfer", BtnKind::Primary, BtnSize::L)
                .label("Перенести данные")
                .block()
                .disabled(!ready)
                .mark("telegram-transfer")
                .on_click(move |_, _, cx| account.update(cx, |a, cx| a.transfer(cx)))
                .into_any_element()
        };
        let fresh = Btn::new("telegram-fresh", BtnKind::Tertiary, BtnSize::M)
            .label("Начать с чистого листа")
            .mark("telegram-fresh")
            .on_click(cx.listener(Self::fresh));

        let body = col()
            .flex_1()
            .px(px(20.))
            .pt(px(8.))
            .child(text(&l, H1, p.ink, "Переезд из Telegram"))
            .child(
                text(
                    &l,
                    BODY,
                    p.ink2,
                    "Всё, что записано в боте, переедет сюда: еда, норма, банк и чеки. Бот продолжит работать.",
                )
                .mt(px(8.)),
            )
            .child(chat)
            .child(text(&l, LABEL, p.ink2, "Ключ из бота").mt(px(18.)))
            .child(div().mt(px(6.)).child(self.field.clone()))
            .children(result)
            .child(
                text(
                    &l,
                    CAPTION,
                    p.ink3,
                    "Ключ одноразовый и живёт 15\u{00A0}минут. В боте ничего не удалится.",
                )
                .mt(px(10.)),
            )
            .child(
                bottom(cx, 20., 40.)
                    .child(primary)
                    .child(centred(fresh)),
            );
        screen("telegram", &l, top_bar, body, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_typed_on_the_russian_layout_keeps_its_letters() {
        // «7К3М-Q9РХ» copied by eye: К, М, Р, Х are Cyrillic.
        assert_eq!(read_key("7к3м q9рх"), ("7K3M-Q9PX".to_string(), false));
        assert_eq!(read_key("НZ7К-3МQ9"), ("HZ7K-3MQ9".to_string(), false));
        // О folds to the digit, as the Latin O does.
        assert_eq!(read_key("о1о1"), ("0101".to_string(), false));
        // Letters no key has are dropped, and said so.
        assert_eq!(read_key("7К3МЖ"), ("7K3M".to_string(), true));
        assert_eq!(read_key("7k3m-q9px"), ("7K3M-Q9PX".to_string(), false));
        assert!(key_complete(&read_key("7К3МQ9РХ").0));
    }

    #[test]
    fn an_invite_reads_the_same_way_with_twelve_symbols() {
        assert_eq!(
            read_invite("к7qм 3хрv 9dна"),
            ("K7QM-3XPV-9DHA".to_string(), false)
        );
        assert_eq!(
            read_invite("k7qm-3xpv-9dna"),
            ("K7QM-3XPV-9DNA".to_string(), false)
        );
        assert!(read_invite("k7qmЖ").1);
        assert!(CodeFormat::Invite.complete(&read_invite("k7qm3xpv9dna").0));
        assert!(!CodeFormat::Invite.complete("K7QM-3XPV"));
        assert!(CodeFormat::TelegramKey.complete("K7QM-3XPV"));
    }

    #[test]
    fn a_pasted_message_gives_its_code_or_nothing() {
        let invite = CodeFormat::Invite;
        // The administrator's message as a messenger copies it: the link's code, never its letters.
        let share = "Приглашение в «Семейный дневник»: https://dnevnik.example/join#code=K7QM-3XPV-9DNA\n\
                     Код: K7QM-3XPV-9DNA — действует до 2 января, один раз.";
        assert_eq!(
            invite.paste(share, ""),
            ("K7QM-3XPV-9DNA".to_string(), false, false)
        );
        assert_eq!(
            invite
                .paste("https://hvatit.example.org/join#code=K7QM-3XPV-9DNA", "")
                .0,
            "K7QM-3XPV-9DNA"
        );
        // A code copied by eye on the Russian layout, alone.
        assert_eq!(invite.paste("к7qм-3хрv-9dна", "").0, "K7QM-3XPV-9DHA");
        // No code in it: the field keeps what it had, and says so.
        assert_eq!(
            invite.paste("https://hvatit.example.org/privacy", "K7QM"),
            ("K7QM".to_string(), false, true)
        );
        assert!(invite.paste("Привет! Как дела?", "").2);
        assert!(invite.not_code().contains("K7QM-3XPV-9DNA"));
        // The bot's key: its link and its message.
        let key = CodeFormat::TelegramKey;
        assert_eq!(
            key.paste("https://hvatit.siriusfrk.me/link#code=HZ7K-3MQ9", "")
                .0,
            "HZ7K-3MQ9"
        );
        assert_eq!(
            key.paste("Ключ для приложения: 7К3М-Q9РХ. Действует 15 минут.", "")
                .0,
            "7K3M-Q9PX"
        );
        assert!(
            key.paste("K7QM-3XPV-9DNA", "").2,
            "an invite is not the bot's key"
        );
    }
}
