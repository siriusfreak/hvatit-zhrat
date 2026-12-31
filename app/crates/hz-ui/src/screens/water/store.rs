//! What «Вода» reads (S31): today's entries (`GetWater`) and the time the pace is measured at. The total is
//! «Сегодня»'s (`TodayStore.day.water`, one number for the card of S17 and this screen).
//!
//! The list follows the water the person adds or takes back in the app ([`WaterChange`] from S17's card, S19,
//! S31 and the toasts) at once, as entries «вручную»; when the total moves for any other reason (a meal's soup,
//! a Health import, a new day) it asks the server again (`LoadWater`) instead of guessing what came in.

use std::rc::Rc;

use gpui::{App, Context, Entity, SharedString, Subscription};

use super::model::{Poured, WaterEntry, WaterSource, manual_title};
use crate::{
    design::UNDO_ONE,
    fmt::{self, Clock},
    icons::Ic,
    stores::{Backend, Intent, ToastAction, Toasts, TodayStore, WaterChange},
};

pub struct WaterStore {
    entries: Vec<WaterEntry>,
    /// The server's list arrived (`GetWater`): until then the screen shows a skeleton.
    loaded: bool,
    /// `LoadWater` is on its way.
    loading: bool,
    /// The time of the day the screen measures the pace at.
    pub now: Clock,
    next_local: i64,
    backend: Rc<dyn Backend>,
    toasts: Entity<Toasts>,
    today: Entity<TodayStore>,
    _subs: Vec<Subscription>,
}

/// The time of day now in the device zone.
fn clock_now(cx: &App) -> Clock {
    let z = crate::platform::now(cx);
    Clock::hm(z.hour() as u16, z.minute() as u16)
}

impl WaterStore {
    pub fn new(
        backend: Rc<dyn Backend>,
        toasts: Entity<Toasts>,
        today: Entity<TodayStore>,
        cx: &mut Context<Self>,
    ) -> Self {
        let subs = vec![
            cx.subscribe(
                &today,
                |this: &mut WaterStore, _, change, cx| match change {
                    WaterChange::Added(ml, poured) => this.add_local(*ml, poured.clone(), cx),
                    WaterChange::Removed(ml) => this.remove_newest(*ml, cx),
                },
            ),
            cx.observe(&today, |this: &mut WaterStore, today, cx| {
                let total = today.read(cx).day.water.ml;
                this.check(total, cx);
            }),
        ];
        Self {
            entries: vec![],
            loaded: false,
            loading: false,
            now: clock_now(cx),
            next_local: -1,
            backend,
            toasts,
            today,
            _subs: subs,
        }
    }

    /// `GetWater`: the server's entries replace the list; `now` is when they were read.
    pub fn set_entries(&mut self, entries: Vec<WaterEntry>, now: Clock, cx: &mut Context<Self>) {
        self.entries = entries;
        self.now = now;
        self.loaded = true;
        self.loading = false;
        cx.notify();
    }

    /// S31 opened: asks for the list unless it is known.
    pub fn ensure(&mut self, cx: &mut Context<Self>) {
        if !self.loaded {
            self.request(cx);
        }
    }

    fn request(&mut self, cx: &mut Context<Self>) {
        if !self.loading {
            self.loading = true;
            cx.notify();
            self.backend.send(Intent::LoadWater, cx);
        }
    }

    /// The list is not known yet (the screen draws a skeleton instead of an empty list).
    pub fn is_loading(&self) -> bool {
        !self.loaded
    }

    /// Newest first.
    pub fn entries(&self) -> Vec<WaterEntry> {
        let mut v = self.entries.clone();
        // What was just poured has no number of the server's yet (its ids go down from −1): it is the newest of its
        // minute, and «Отменить» stands on it.
        v.sort_by_key(|e| {
            let id = if e.id < 0 { (1, -e.id) } else { (0, e.id) };
            std::cmp::Reverse((e.at, id))
        });
        v
    }

    fn known(&self) -> i64 {
        self.entries.iter().map(|e| e.ml).sum()
    }

    /// The total moved: water the app did not add or take back came in or went away, so the list is asked for
    /// again (once it was known; before that, opening the screen asks).
    fn check(&mut self, total: i64, cx: &mut Context<Self>) {
        if self.loaded && total != self.known() {
            self.request(cx);
        }
    }

    /// Water added in the app: an entry «вручную» now, until the server's list replaces it.
    fn add_local(&mut self, ml: i64, poured: Option<Poured>, cx: &mut Context<Self>) {
        let at = clock_now(cx);
        self.now = at;
        self.entries.push(WaterEntry {
            id: self.next_local,
            at,
            ml,
            title: poured
                .as_ref()
                .map(|p| p.name.clone())
                .unwrap_or_else(|| manual_title(ml)),
            source: WaterSource::Manual,
            meal: None,
            poured,
        });
        self.next_local -= 1;
        cx.notify();
    }

    /// An addition taken back (the toast's «Убрать»): the app's own entry for it (the last one added of that
    /// size, whatever the clocks say), else the newest removable entry of that size, else the newest removable
    /// ones down to the amount.
    fn remove_newest(&mut self, ml: i64, cx: &mut Context<Self>) {
        let own = self
            .entries
            .iter()
            .filter(|e| e.id < 0 && e.ml == ml)
            .min_by_key(|e| e.id)
            .map(|e| e.id);
        if let Some(id) = own {
            self.entries.retain(|x| x.id != id);
            cx.notify();
            return;
        }
        let order: Vec<WaterEntry> = self
            .entries()
            .into_iter()
            .filter(|e| e.removable())
            .collect();
        if let Some(e) = order.iter().find(|e| e.ml == ml) {
            let id = e.id;
            self.entries.retain(|x| x.id != id);
        } else {
            let mut over = ml;
            for e in order {
                if over <= 0 {
                    break;
                }
                if e.ml <= over {
                    self.entries.retain(|x| x.id != e.id);
                    over -= e.ml;
                } else if let Some(x) = self.entries.iter_mut().find(|x| x.id == e.id) {
                    x.ml -= over;
                    over = 0;
                }
            }
        }
        cx.notify();
    }

    /// «+250», «+330», «+500 мл», the custom amount: through «Сегодня» (its toast has «Убрать»).
    pub fn add(&mut self, ml: i32, cx: &mut Context<Self>) {
        let ml = ml.clamp(10, 5000);
        self.today.update(cx, |t, cx| t.add_water(ml, cx));
    }

    /// The entry «Убрать последний» would take: the newest one not linked to a meal.
    pub fn last_removable(&self) -> Option<WaterEntry> {
        self.entries().into_iter().find(|e| e.removable())
    }

    /// «Убрать последний» (`UndoLastWater`): the newest entry not linked to a meal; an undo toast «Вернуть»
    /// (6 s, never replaced by an info toast).
    pub fn undo_last(&mut self, cx: &mut Context<Self>) {
        let Some(e) = self.last_removable() else {
            return;
        };
        self.entries.retain(|x| x.id != e.id);
        self.backend.send(Intent::UndoLastWater, cx);
        let ml = e.ml;
        self.today.update(cx, |t, cx| {
            t.day.water.ml = (t.day.water.ml - ml).max(0);
            cx.notify();
        });
        let toast_id = self.toasts.update(cx, |t, _| t.reserve());
        let this = cx.entity().downgrade();
        let toasts = self.toasts.downgrade();
        let act = ToastAction {
            label: t!("Вернуть", "Undo").into(),
            run: Rc::new(move |_, cx| {
                let e = e.clone();
                let _ = this.update(cx, |s: &mut WaterStore, cx| {
                    s.entries.push(e.clone());
                    // Back with its container, when it had one (ADR-0005).
                    let again = match &e.poured {
                        Some(p) => Intent::Water(super::containers::WaterIntent::Pour {
                            ml: e.ml as i32,
                            container_id: p.container_id,
                            fraction: p.fraction,
                        }),
                        None => Intent::AddWater { ml: e.ml as i32 },
                    };
                    s.backend.send(again, cx);
                    s.today.update(cx, |t, cx| {
                        t.day.water.ml += e.ml;
                        cx.notify();
                    });
                    cx.notify();
                });
                let _ = toasts.update(cx, |t, cx| t.dismiss(toast_id, cx));
            }),
        };
        let text: SharedString = {
            let ml = fmt::ml(ml);
            tf!("Убрал {ml}", "Removed {ml}")
        }
        .into();
        self.toasts.update(cx, |t, cx| {
            t.show_as(
                toast_id,
                Ic::GlassWater,
                text,
                Some(act),
                Some(UNDO_ONE),
                true,
                cx,
            )
        });
        cx.notify();
    }

    /// A meal's water is deleted with the meal, not here: «Удалится вместе с обедом».
    pub fn explain_meal_water(&mut self, e: &WaterEntry, cx: &mut Context<Self>) {
        use crate::model::MealType::*;
        let text = match crate::i18n::current() {
            crate::i18n::Locale::Ru => {
                let with = match e.meal {
                    Some(Breakfast) => "завтраком",
                    Some(Lunch) => "обедом",
                    Some(Dinner) => "ужином",
                    Some(Snack) => "перекусом",
                    None => "приёмом пищи",
                };
                format!("Удалится вместе с {with}")
            }
            crate::i18n::Locale::En => match e.meal {
                Some(m) => format!("Goes away with the {}", m.word()),
                None => "Goes away with its meal".to_string(),
            },
        };
        self.toasts.update(cx, |t, cx| {
            t.info(Ic::Utensils, text, None, cx);
        });
    }
}
