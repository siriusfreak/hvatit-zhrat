//! The water containers on the mock (ADR-0005), with real taps (`HZ_E2E=water hvatit --e2e <dir>`, in Russian or
//! with `HZ_LOCALE=en` in English).
//!
//! S17's water card logs the default container; S31: a tile logs a full one, «½» half, a long press opens S45
//! where «две» logs two; «Ёмкость» opens S44, the camera's photo gets the AI's suggestion, which fills the
//! fields (skeletons meanwhile); the person renames it and «Сохранить» adds it with the AI's volume and features
//! (the mock server numbers it 201). S43: the grip picks a row up and «Выше» moves it; a container opened from the list is renamed,
//! then deleted through its dialog with an undo window, «Вернуть» brings it back and a second delete goes through.
//! S19 offers the containers and logs one.

use gpui::{AppContext as _, AsyncApp};
use hz_core::{containers::Ref, t};
use hz_ui::{marks, screens::water::containers::Look, shell::routes::Route};

use crate::{e2e::Run, e2e_food::long_press};

/// Selects everything in the focused field (⌘A) so the next keystrokes replace it.
async fn select_all(r: &mut Run, cx: &mut AsyncApp) {
    let h = r.handle;
    cx.update(|cx| {
        let _ = cx.update_window(h, |_, window, cx| {
            window.dispatch_keystroke(gpui::Keystroke::parse("cmd-a").expect("cmd-a"), cx)
        });
    });
    r.pause(30, cx).await;
}

/// Types `text` into the field under `mark`, its earlier text replaced.
async fn type_into(r: &mut Run, mark: &str, text: &str, cx: &mut AsyncApp) {
    r.scroll_into_view(mark, cx).await;
    r.click(mark, cx).await;
    select_all(r, cx).await;
    r.type_text(text, cx).await;
    r.pause(60, cx).await;
}

fn water_ml(r: &Run, cx: &mut AsyncApp) -> i64 {
    r.read(cx, |env, cx| env.stores.today.read(cx).day.water.ml)
}

fn toast(r: &Run, cx: &mut AsyncApp) -> Option<String> {
    r.read(cx, |env, cx| {
        env.stores
            .toasts
            .read(cx)
            .current()
            .map(|t| t.text.to_string())
    })
}

fn names(r: &Run, cx: &mut AsyncApp) -> Vec<(i64, String)> {
    r.read(cx, |env, cx| {
        env.stores
            .containers
            .read(cx)
            .list()
            .into_iter()
            .map(|c| (c.id, c.name))
            .collect()
    })
}

fn route(r: &Run, cx: &mut AsyncApp) -> Route {
    r.read(cx, |env, cx| {
        let gate = env.stores.session.read(cx).gate;
        env.nav.read(cx).current(gate)
    })
}

/// A tap that logs `ml` more water, its toast naming `what`.
async fn pour(r: &mut Run, mark: &str, ml: i64, what: &str, cx: &mut AsyncApp) {
    r.scroll_into_view(mark, cx).await;
    let before = water_ml(r, cx);
    r.click(mark, cx).await;
    r.pause(100, cx).await;
    let after = water_ml(r, cx);
    let t = toast(r, cx).unwrap_or_default();
    r.check(
        &format!("{mark}: +{ml} · {what}"),
        after == before + ml && t.contains(what),
        format!("{before} → {after}, toast {t:?}"),
    );
}

async fn s17_and_s31(r: &mut Run, cx: &mut AsyncApp) {
    let bottle = t!("Зелёная бутылка", "Green bottle");
    r.scroll_into_view("today-water-add", cx).await;
    r.shot("s17-water-default-container", cx);
    pour(r, "today-water-add", 750, bottle, cx).await;
    r.click("today-water", cx).await;
    r.settle(2, cx).await;
    r.check(
        "S17 → S31",
        route(r, cx) == Route::Water,
        format!("{:?}", route(r, cx)),
    );
    r.shot("s31-containers", cx);
    pour(r, "S31-container-12", 750, bottle, cx).await;
    // «Половина» halves the next pour, and only that one.
    r.click("S31-half", cx).await;
    pour(
        r,
        "S31-container-13",
        125,
        t!("Синий стакан", "Blue glass"),
        cx,
    )
    .await;
    // The newest entry is named after its container.
    let newest = r.read(cx, |env, cx| {
        env.stores
            .water
            .read(cx)
            .entries()
            .into_iter()
            .filter(|e| e.id < 0)
            .min_by_key(|e| e.id)
            .map(|e| (e.title.clone(), e.sub()))
    });
    r.check(
        "S31: the entry is the container's, «половина»",
        newest.as_ref().is_some_and(|(title, sub)| {
            title == t!("Синий стакан", "Blue glass") && sub.ends_with(t!("половина", "half"))
        }),
        format!("{newest:?}"),
    );
    // A long press: S45, «две» = 700 мл of the mug.
    long_press(r, "S31-container-14", 600, cx).await;
    r.settle(1, cx).await;
    let sheet = r.read(cx, |env, cx| env.nav.read(cx).sheet().cloned());
    r.check(
        "S31: a long press opens «Сколько выпил»",
        matches!(
            sheet,
            Some(hz_ui::shell::routes::Sheet::ContainerAmount {
                target: Ref::Id(14)
            })
        ),
        format!("{sheet:?}"),
    );
    r.click(&format!("chip-{}", t!("две", "two")), cx).await;
    r.shot("s45-two-mugs", cx);
    pour(r, "S45-add", 700, t!("Кружка", "Mug"), cx).await;
}

async fn new_container(r: &mut Run, cx: &mut AsyncApp) {
    r.scroll_into_view("S31-new-container", cx).await;
    r.click("S31-new-container", cx).await;
    r.settle(1, cx).await;
    r.shot("s44-new", cx);
    r.click("S44-camera", cx).await;
    r.wait("the photo", 4, cx, |env, cx| {
        env.stores
            .containers
            .read(cx)
            .editor
            .as_ref()
            .is_some_and(|e| e.look == Look::Looking)
    })
    .await;
    r.shot("s44-looking", cx);
    r.wait("the suggestion", 6, cx, |env, cx| {
        env.stores
            .containers
            .read(cx)
            .editor
            .as_ref()
            .is_some_and(|e| e.look == Look::Done)
    })
    .await;
    r.settle(1, cx).await;
    r.shot("s44-suggested", cx);
    let mine = t!("Бутылка из зала", "Gym bottle");
    type_into(r, "S44-name", mine, cx).await;
    r.click("S44-save", cx).await;
    r.wait("the new container", 4, cx, |env, cx| {
        env.stores
            .containers
            .read(cx)
            .list()
            .iter()
            .any(|c| c.id == 201)
    })
    .await;
    let made = r.read(cx, |env, cx| {
        env.stores
            .containers
            .read(cx)
            .list()
            .into_iter()
            .find(|c| c.id == 201)
            .map(|c| (c.name, c.volume_ml, c.features.is_empty()))
    });
    r.check(
        "S44: saved with the typed name and the AI's volume and features",
        made.as_ref()
            .is_some_and(|(n, v, empty)| n == mine && *v == 750 && !empty),
        format!("{made:?}"),
    );
    r.settle(1, cx).await;
    r.shot("s31-with-new", cx);
}

async fn list(r: &mut Run, cx: &mut AsyncApp) {
    r.click("S31-containers", cx).await;
    r.settle(2, cx).await;
    r.check(
        "S31 «…» → S43",
        route(r, cx) == Route::Containers,
        format!("{:?}", route(r, cx)),
    );
    r.shot("s43-list", cx);
    // The new one up to second place.
    r.click("S43-row-201-grip", cx).await;
    r.click("S43-row-201-up", cx).await;
    r.shot("s43-moving", cx);
    r.click("S43-row-201-grip", cx).await;
    r.wait("the new order", 3, cx, |env, cx| {
        let l = env.stores.containers.read(cx).list();
        l.len() == 4 && l[2].id == 201
    })
    .await;
    let order: Vec<i64> = names(r, cx).into_iter().map(|(id, _)| id).collect();
    r.check(
        "S43: «Выше» moved it",
        order == [12, 13, 201, 14],
        format!("{order:?}"),
    );
    // Rename the mug.
    r.click("S43-row-14", cx).await;
    r.settle(1, cx).await;
    let cup = t!("Кружка с котом", "Cat mug");
    type_into(r, "S44-name", cup, cx).await;
    r.click("S44-save", cx).await;
    r.wait("the rename", 3, cx, |env, cx| {
        env.stores
            .containers
            .read(cx)
            .find(&Ref::Id(14))
            .is_some_and(|c| c.name == cup && !c.pending)
    })
    .await;
    // Delete the blue glass: the dialog, the undo window, «Вернуть».
    r.click("S43-row-13", cx).await;
    r.settle(1, cx).await;
    r.scroll_into_view("S44-delete", cx).await;
    r.click("S44-delete", cx).await;
    r.scroll_into_view("S44-delete-yes", cx).await;
    r.shot("s44-delete-dialog", cx);
    r.click("S44-delete-yes", cx).await;
    r.pause(100, cx).await;
    let gone = !names(r, cx).iter().any(|(id, _)| *id == 13);
    let t = toast(r, cx).unwrap_or_default();
    r.check(
        "S44: deleted at once, with «Вернуть»",
        gone && t.contains(t!("Синий стакан", "Blue glass")),
        format!("{t:?}"),
    );
    r.shot("s43-deleted-undo", cx);
    r.click("toast-action", cx).await;
    r.pause(100, cx).await;
    r.check(
        "«Вернуть» brings it back",
        names(r, cx).iter().any(|(id, _)| *id == 13),
        format!("{:?}", names(r, cx)),
    );
    r.click("S43-row-13", cx).await;
    r.settle(1, cx).await;
    r.scroll_into_view("S44-delete", cx).await;
    r.click("S44-delete", cx).await;
    r.scroll_into_view("S44-delete-yes", cx).await;
    r.click("S44-delete-yes", cx).await;
    r.wait("the deletion written", 10, cx, |env, cx| {
        let s = env.stores.containers.read(cx);
        !s.state().list.iter().any(|c| c.id == 13)
    })
    .await;
    r.check(
        "the deletion is written after its window",
        !names(r, cx).iter().any(|(id, _)| *id == 13),
        format!("{:?}", names(r, cx)),
    );
    r.shot("s43-after", cx);
    let nav = r.env.nav.clone();
    cx.update(|cx| {
        nav.update(cx, |n, cx| {
            n.back(cx);
            n.back(cx);
        })
    });
    r.settle(2, cx).await;
}

async fn add_sheet(r: &mut Run, cx: &mut AsyncApp) {
    r.click("tab-add", cx).await;
    r.settle(2, cx).await;
    r.check(
        "S19 offers the containers",
        marks::bounds("S19-container-12").is_some(),
        marks::names().join(","),
    );
    r.shot("s19-containers", cx);
    let before = water_ml(r, cx);
    r.click("S19-container-12", cx).await;
    let after = water_ml(r, cx);
    let closed = r.read(cx, |env, cx| env.nav.read(cx).sheet().is_none());
    r.check(
        "S19: a container logs and closes the sheet",
        after == before + 750 && closed,
        format!("{before} → {after}"),
    );
}

/// The scenario of `HZ_E2E=water`.
pub async fn scenario(mut r: Run, cx: &mut AsyncApp) -> bool {
    r.settle(5, cx).await;
    if r.click("login", cx).await {
        r.wait("signed in", 10, cx, |env, cx| {
            env.stores.session.read(cx).gate == hz_ui::stores::Gate::Ready
        })
        .await;
    }
    r.settle(3, cx).await;
    s17_and_s31(&mut r, cx).await;
    new_container(&mut r, cx).await;
    list(&mut r, cx).await;
    add_sheet(&mut r, cx).await;
    r.report();
    println!("e2e water: {}", if r.failed { "FAILED" } else { "PASSED" });
    !r.failed
}
