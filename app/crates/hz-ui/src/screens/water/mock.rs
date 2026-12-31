//! The water of the design's afternoon (S31 at 13:46): 1 250 of 2 700 мл — tea at 08:40, a bottle from Apple
//! Health at 09:40, the blue glass at 11:15, the borscht's water at 13:05. The morning of S18 has none yet.
//!
//! The person's containers (ADR-0005): «Зелёная бутылка» 750 мл (the default one, with its photo), «Синий стакан»
//! 250 мл (photo) and «Кружка» 350 мл (no photo). The mock server takes every write at once, gives new ones ids
//! from 201, and its camera «takes» the green bottle: the AI's suggestion comes 1,5 s later.

use gpui::App;

use hz_core::containers::{Container, ContainerState, Kind, Op, PhotoRef, Ref};

use super::{
    containers::{ContainerStore, Look, Suggestion, WaterIntent, state_of},
    model::{WaterEntry, WaterSource, manual_title},
};
use crate::{
    components::chips::Confidence,
    fmt::Clock,
    mock::Moment,
    model::MealType,
    shell::routes::ScreenId,
    stores::{Intent, Stores, WeakStores},
};

pub fn afternoon() -> Vec<WaterEntry> {
    let e = |id, h, m, ml, title: &str, source, meal| WaterEntry {
        id,
        at: Clock::hm(h, m),
        ml,
        title: title.into(),
        source,
        meal,
        poured: None,
    };
    vec![
        e(
            404,
            13,
            5,
            250,
            t!("С борщом", "With the borscht"),
            WaterSource::Meal,
            Some(MealType::Lunch),
        ),
        WaterEntry {
            poured: Some(super::model::Poured {
                container_id: BLUE,
                name: t!("Синий стакан", "Blue glass").into(),
                fraction: 1.,
            }),
            ..e(
                403,
                11,
                15,
                250,
                t!("Синий стакан", "Blue glass"),
                WaterSource::Manual,
                None,
            )
        },
        e(
            402,
            9,
            40,
            500,
            t!("Бутылка", "Bottle"),
            WaterSource::Health,
            None,
        ),
        e(401, 8, 40, 250, t!("Чай", "Tea"), WaterSource::Manual, None),
    ]
}

pub fn apply(moment: Moment, stores: &Stores, cx: &mut App) {
    let (entries, now) = match moment {
        Moment::Morning => (vec![], Clock::hm(8, 5)),
        _ => (afternoon(), Clock::hm(13, 46)),
    };
    stores
        .water
        .update(cx, |w, cx| w.set_entries(entries, now, cx));
    stores.containers.update(cx, |c, cx| {
        c.forget(cx);
        c.set_supported(true, cx);
        c.set_state(state_of(containers()), u64::MAX, cx);
    });
}

/// The ids of the design's containers.
pub const GREEN: i64 = 12;
pub const BLUE: i64 = 13;
pub const MUG: i64 = 14;

/// The person's containers of the design.
pub fn containers() -> Vec<Container> {
    let c = |id, name: &str, ml, kind, photo: &str, features: &str, sort, default| Container {
        id,
        name: name.into(),
        volume_ml: ml,
        kind,
        photo: if photo.is_empty() {
            PhotoRef::None
        } else {
            PhotoRef::Key(crate::photo::mock_key(photo).to_string())
        },
        features: features.into(),
        sort,
        is_default: default,
        change_seq: 100 + id,
        ..Default::default()
    };
    vec![
        c(
            GREEN,
            t!("Зелёная бутылка", "Green bottle"),
            750,
            Kind::Bottle,
            "bottle",
            t!(
                "матовая тёмно-зелёная сталь, бамбуковая крышка с петлёй, наклейка с котом",
                "matte dark green steel, bamboo lid with a loop, a cat sticker"
            ),
            0,
            true,
        ),
        c(
            BLUE,
            t!("Синий стакан", "Blue glass"),
            250,
            Kind::Glass,
            "glass",
            t!(
                "синее стекло, две риски снизу",
                "blue glass, two lines near the bottom"
            ),
            1,
            false,
        ),
        c(MUG, t!("Кружка", "Mug"), 350, Kind::Mug, "", "", 2, false),
    ]
}

/// What the AI of the mock reads on its camera's photo (the green bottle of a second person: a new one).
pub fn suggestion() -> Suggestion {
    Suggestion {
        name: t!("Зелёная бутылка", "Green bottle").into(),
        volume_ml: 750,
        kind: Kind::Bottle,
        features: t!(
            "матовая тёмно-зелёная сталь, бамбуковая крышка с петлёй, наклейка с котом",
            "matte dark green steel, bamboo lid with a loop, a cat sticker"
        )
        .into(),
        crop: None,
        confidence: Some(Confidence::High),
        basis: t!("на дне выбито 750 ml", "750 ml embossed on the bottom").into(),
        note: String::new(),
        same_as: 0,
    }
}

/// The mock server's answer to a write: the queue applied, new containers numbered from 201.
pub fn serve(state: &ContainerState, op: Op) -> ContainerState {
    let mut s = state.clone();
    let _ = s.enqueue(op);
    let mut list = s.view();
    let mut next = list.iter().map(|c| c.id).max().unwrap_or(0).max(200) + 1;
    let mut created = s.created.clone();
    for (i, c) in list.iter_mut().enumerate() {
        if c.id == 0 {
            c.id = next;
            next += 1;
            created.push((std::mem::take(&mut c.client_id), c.id));
        }
        if c.pending {
            c.change_seq += 1;
        }
        c.pending = false;
        c.sort = i as i32;
    }
    ContainerState {
        list,
        seq: s.seq + 1,
        loaded: true,
        outbox: vec![],
        created,
        saved_ms: s.saved_ms,
    }
}

/// Puts the containers and the editor where the gallery shows `screen`.
pub fn stage(screen: ScreenId, stores: &Stores, cx: &mut App) {
    use ScreenId::*;
    stores.containers.update(cx, |c, cx| match screen {
        S31b | S43c => c.set_state(state_of(vec![]), u64::MAX, cx),
        S43b => {
            let r = Ref::Id(BLUE);
            c.toggle_moving(&r, cx);
        }
        S44 | S44e => c.open_editor(None, cx),
        S44b | S44c => {
            // The photo as the camera gave it (request 0: nothing goes to the mock server).
            c.open_editor(None, cx);
            let seq = 0;
            let key = crate::photo::mock_key("bottle").to_string();
            c.photo_ready(seq, key.clone(), PhotoRef::Key(key), Look::Looking, cx);
            if screen == S44c {
                c.analysis(seq, Look::Done, Some(suggestion()), cx);
            }
        }
        S44d => c.open_editor(Some(&Ref::Id(GREEN)), cx),
        _ => {}
    });
    if screen == S14b {
        // A water-only draft before the dessert (ADR-0005 §6.5).
        stores.inbox.update(cx, |s, cx| {
            let mut drafts = vec![crate::mock::water_bottle()];
            drafts.extend(s.drafts.iter().cloned());
            let open = drafts.iter().filter(|d| d.open()).count() as u32;
            let id = drafts[0].id;
            s.set_drafts(drafts, open, cx);
            s.focus(id);
        });
    }
    if screen == S44e {
        stores.account.update(cx, |a, cx| {
            a.me.ai_consent = false;
            cx.notify();
        });
        stores.containers.update(cx, |c, cx| {
            let seq = 0;
            let key = crate::photo::mock_key("glass").to_string();
            c.photo_ready(seq, key.clone(), PhotoRef::Key(key), Look::NoConsent, cx);
        });
    }
}

/// The mock server's `GetWater`: what the app holds, with server ids, and what came from elsewhere since
/// (`total` above the entries: a Health import at the time of the answer; below: the newest removable ones
/// went away), the way the real list would read.
pub fn server_list(mut entries: Vec<WaterEntry>, total: i64, now: Clock) -> Vec<WaterEntry> {
    let mut next = entries.iter().map(|e| e.id).max().unwrap_or(400).max(400) + 1;
    for e in entries.iter_mut().filter(|e| e.id < 0) {
        e.id = next;
        next += 1;
    }
    let known: i64 = entries.iter().map(|e| e.ml).sum();
    if total > known {
        let ml = total - known;
        entries.push(WaterEntry {
            id: next,
            at: now,
            ml,
            title: manual_title(ml),
            source: WaterSource::Health,
            meal: None,
            poured: None,
        });
    } else if total < known {
        let mut over = known - total;
        entries.sort_by(|a, b| b.at.cmp(&a.at).then(b.id.cmp(&a.id)));
        let mut kept = vec![];
        for mut e in entries {
            if over > 0 && e.removable() {
                let take = e.ml.min(over);
                e.ml -= take;
                over -= take;
            }
            if e.ml > 0 {
                kept.push(e);
            }
        }
        entries = kept;
    }
    entries
}

/// The mock server's answers to «Вода».
pub fn answer(intent: &Intent, stores: &WeakStores, cx: &mut App) -> bool {
    match intent {
        Intent::LoadWater => {
            let (water, today) = (stores.water.clone(), stores.today.clone());
            crate::screens::history::mock::later(cx, move |cx| {
                let total = today.read_with(cx, |t, _| t.day.water.ml).unwrap_or(0);
                let _ = water.update(cx, |w, cx| {
                    let list = server_list(w.entries(), total, w.now);
                    let now = w.now;
                    w.set_entries(list, now, cx)
                });
            });
            true
        }
        Intent::UndoLastWater => true,
        Intent::Water(w) => {
            answer_containers(w, stores, cx);
            true
        }
        _ => false,
    }
}

/// The mock server's answers to the containers' intents.
fn answer_containers(w: &WaterIntent, stores: &WeakStores, cx: &mut App) {
    let containers = stores.containers.clone();
    match w.clone() {
        // The pour went through «Сегодня» already.
        WaterIntent::Pour { .. } | WaterIntent::LoadContainers => {}
        WaterIntent::Write { n, op } => {
            crate::screens::history::mock::later(cx, move |cx| {
                let _ = containers.update(cx, |c, cx| {
                    let next = serve(c.state(), op);
                    c.set_state(next, n, cx)
                });
            });
        }
        WaterIntent::Photo { seq, ai, camera } => {
            crate::screens::history::mock::later(cx, move |cx| {
                let key =
                    crate::photo::mock_key(if camera { "bottle" } else { "glass" }).to_string();
                let look = if ai { Look::Looking } else { Look::NoConsent };
                let _ = containers.update(cx, |c, cx| {
                    c.photo_ready(seq, key.clone(), PhotoRef::Key(key), look, cx)
                });
                if ai {
                    look_later(containers, seq, cx);
                }
            });
        }
        WaterIntent::Analyze { seq, .. } => look_later(containers, seq, cx),
    }
}

/// The AI of the mock answers after 1,5 s.
fn look_later(containers: gpui::WeakEntity<ContainerStore>, seq: u64, cx: &mut App) {
    cx.spawn(async move |cx| {
        cx.background_executor()
            .timer(std::time::Duration::from_millis(1500))
            .await;
        let _ = containers.update(cx, |c, cx| {
            c.analysis(seq, Look::Done, Some(suggestion()), cx)
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_entries_add_up_to_the_card() {
        let total: i64 = afternoon().iter().map(|e| e.ml).sum();
        assert_eq!(total, 1250);
    }

    #[test]
    fn the_mock_server_numbers_new_containers_and_keeps_the_order() {
        let s = state_of(containers());
        let next = serve(
            &s,
            Op::Create {
                client_id: "n".into(),
                fields: hz_core::containers::Fields {
                    name: Some("Термос".into()),
                    volume_ml: Some(500),
                    ..Default::default()
                },
            },
        );
        let names: Vec<_> = next.list.iter().map(|c| (c.id, c.sort)).collect();
        assert_eq!(names, [(GREEN, 0), (BLUE, 1), (MUG, 2), (201, 3)]);
        assert!(next.outbox.is_empty() && next.list.iter().all(|c| !c.pending));
        let moved = serve(
            &next,
            Op::Reorder {
                order: vec![Ref::Client("n".into())],
            },
        );
        assert_eq!(moved.list[0].id, 201, "the client id is known as 201 now");
    }

    #[test]
    fn the_server_tells_what_came_from_elsewhere() {
        let now = Clock::hm(14, 10);
        let more = server_list(afternoon(), 2750, now);
        assert_eq!(more.iter().map(|e| e.ml).sum::<i64>(), 2750);
        let health = more.last().unwrap();
        assert_eq!(
            (health.source, health.ml, health.at),
            (WaterSource::Health, 1500, now)
        );
        let less = server_list(afternoon(), 1000, now);
        assert_eq!(less.iter().map(|e| e.ml).sum::<i64>(), 1000);
        assert!(
            less.iter()
                .any(|e| e.source == WaterSource::Meal && e.ml == 250),
            "a meal's water stays"
        );
    }
}
