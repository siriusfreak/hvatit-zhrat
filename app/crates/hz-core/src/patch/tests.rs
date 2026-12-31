//! The golden vectors shared with the server (`internal/domain/testdata/patches.json`, protojson with the
//! proto field names) and a few cases of the app's own.

use serde_json::Value;

use super::*;

const GOLDEN: &str = include_str!("../../../../../internal/domain/testdata/patches.json");

fn num(v: &Value, k: &str) -> f64 {
    v.get(k).and_then(Value::as_f64).unwrap_or(0.)
}

fn text(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

fn ts(s: &str) -> prost_types::Timestamp {
    let t: jiff::Timestamp = s.parse().expect("an RFC 3339 time");
    crate::time::to_proto(t.as_millisecond())
}

fn macros(v: Option<&Value>) -> Option<pb::Macros> {
    let v = v?;
    Some(pb::Macros {
        kcal: num(v, "kcal"),
        protein_g: num(v, "protein_g"),
        fat_g: num(v, "fat_g"),
        carbs_g: num(v, "carbs_g"),
        fiber_g: num(v, "fiber_g"),
    })
}

fn source(v: &Value) -> i32 {
    v.get("source")
        .and_then(Value::as_str)
        .and_then(pb::ItemSource::from_str_name)
        .unwrap_or(pb::ItemSource::Unspecified) as i32
}

fn confidence(s: &str) -> i32 {
    pb::Confidence::from_str_name(s).unwrap_or(pb::Confidence::Unspecified) as i32
}

fn item(v: &Value) -> pb::MealItem {
    pb::MealItem {
        name: text(v, "name"),
        grams: num(v, "grams"),
        macros: macros(v.get("macros")),
        source: source(v),
        key: text(v, "key"),
    }
}

fn meal(v: &Value) -> pb::Meal {
    pb::Meal {
        eaten_at: v.get("eaten_at").and_then(Value::as_str).map(ts),
        description: text(v, "description"),
        totals: macros(v.get("totals")),
        items: v
            .get("items")
            .and_then(Value::as_array)
            .map(|a| a.iter().map(item).collect())
            .unwrap_or_default(),
        confidence: confidence(&text(v, "confidence")),
        water_ml: num(v, "water_ml") as i32,
        next_item_key: num(v, "next_item_key") as i32,
        ..Default::default()
    }
}

fn patch_op(v: &Value) -> pb::PatchOp {
    let (k, x) = v.as_object().unwrap().iter().next().unwrap();
    op(match k.as_str() {
        "set_grams" => Op::SetGrams(pb::ItemGrams {
            key: text(x, "key"),
            grams: num(x, "grams"),
        }),
        "scale" => Op::Scale(pb::ItemScale {
            keys: x
                .get("keys")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|s| s.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default(),
            factor: num(x, "factor"),
        }),
        "set_item" => Op::SetItem(item(x)),
        "remove_item" => Op::RemoveItem(x.as_str().unwrap().into()),
        "add_item" => Op::AddItem(item(x)),
        "set_water_ml" => Op::SetWaterMl(x.as_i64().unwrap() as i32),
        // ADR-0005: protojson writes the int64 container id as a string.
        "set_water" => Op::SetWater(pb::WaterPour {
            container_id: x
                .get("container_id")
                .and_then(|v| v.as_str().and_then(|s| s.parse().ok()).or(v.as_i64()))
                .unwrap_or(0),
            fraction: num(x, "fraction"),
            ml: num(x, "ml") as i32,
        }),
        "set_eaten_at" => Op::SetEatenAt(ts(x.as_str().unwrap())),
        "set_description" => Op::SetDescription(x.as_str().unwrap().into()),
        "set_confidence" => Op::SetConfidence(confidence(x.as_str().unwrap())),
        other => panic!("an op the test does not know: {other}"),
    })
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

fn same_macros(a: Option<pb::Macros>, b: Option<pb::Macros>) -> bool {
    let (a, b) = (a.unwrap_or_default(), b.unwrap_or_default());
    close(a.kcal, b.kcal)
        && close(a.protein_g, b.protein_g)
        && close(a.fat_g, b.fat_g)
        && close(a.carbs_g, b.carbs_g)
        && close(a.fiber_g, b.fiber_g)
}

fn same(got: &pb::Meal, want: &pb::Meal) -> Result<(), String> {
    if got.items.len() != want.items.len() {
        return Err(format!(
            "{} items, want {}",
            got.items.len(),
            want.items.len()
        ));
    }
    for (g, w) in got.items.iter().zip(&want.items) {
        if g.name != w.name
            || g.key != w.key
            || g.source != w.source
            || !close(g.grams, w.grams)
            || !same_macros(g.macros, w.macros)
        {
            return Err(format!("item {g:?}, want {w:?}"));
        }
    }
    if !same_macros(got.totals, want.totals) {
        return Err(format!("totals {:?}, want {:?}", got.totals, want.totals));
    }
    if got.description != want.description
        || got.confidence != want.confidence
        || got.water_ml != want.water_ml
        || got.eaten_at != want.eaten_at
        || got.next_item_key != want.next_item_key
    {
        return Err(format!("meal fields {got:?}, want {want:?}"));
    }
    Ok(())
}

#[test]
fn the_golden_vectors_of_the_server() {
    let cases: Vec<Value> = serde_json::from_str(GOLDEN).unwrap();
    assert!(cases.len() >= 30, "the shared file has its cases");
    let mut failed = vec![];
    for c in &cases {
        let name = text(c, "name");
        let m = meal(&c["meal"]);
        let p = pb::DraftPatch {
            ops: c["patch"]
                .get("ops")
                .and_then(Value::as_array)
                .map(|a| a.iter().map(patch_op).collect())
                .unwrap_or_default(),
            ..Default::default()
        };
        // ADR-0005: a water-only draft's proposal, and whether it still is one after.
        let water_only = c
            .get("water_only")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let got = apply_draft(&m, water_only, &p);
        match (c.get("error").and_then(Value::as_str), got) {
            (Some(code), Err(e)) if e.code() == code => {}
            (Some(code), other) => failed.push(format!("{name}: want {code}, got {other:?}")),
            (None, Ok((got, still))) => {
                if let Err(e) = same(&got, &meal(&c["want"])) {
                    failed.push(format!("{name}: {e}"));
                }
                let want_still = c.get("want_water_only").and_then(Value::as_bool);
                if water_only && want_still != Some(still) {
                    failed.push(format!("{name}: water_only {still}, want {want_still:?}"));
                }
            }
            (None, Err(e)) => failed.push(format!("{name}: {e}")),
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

fn lunch() -> pb::Meal {
    let it = |name: &str, grams: f64, kcal: f64, p: f64| pb::MealItem {
        name: name.into(),
        grams,
        macros: Some(pb::Macros {
            kcal,
            protein_g: p,
            ..Default::default()
        }),
        source: pb::ItemSource::Model as i32,
        key: String::new(),
    };
    pb::Meal {
        description: "Обед".into(),
        items: vec![it("Борщ", 350., 245., 12.), it("Сметана", 30., 48., 1.)],
        ..Default::default()
    }
}

#[test]
fn a_proposal_without_keys_gets_them_in_order_and_new_ones_after_the_largest() {
    let mut m = lunch();
    ensure_keys(&mut m);
    assert_eq!(m.items[0].key, "i1");
    assert_eq!(m.items[1].key, "i2");
    let added = apply(
        &m,
        &of(vec![
            remove("i1"),
            add(pb::MealItem {
                name: " Хлеб ".into(),
                grams: 60.,
                macros: Some(pb::Macros {
                    kcal: 125.,
                    ..Default::default()
                }),
                ..Default::default()
            }),
        ]),
    )
    .unwrap();
    assert_eq!(added.items[1].key, "i3", "a lower key is never reused");
    assert_eq!(added.items[1].name, "Хлеб");
    assert_eq!(added.items[1].source, pb::ItemSource::User as i32);
    assert_eq!(added.totals.unwrap().kcal, 173.);
}

#[test]
fn set_grams_scales_by_the_items_own_density() {
    let m = apply(&lunch(), &of(vec![set_grams("i2", 50.)])).unwrap();
    assert_eq!(m.items[1].grams, 50.);
    assert_eq!(m.items[1].macros.unwrap().kcal, 80.);
    assert_eq!(m.items[1].macros.unwrap().protein_g, 1.7);
    assert_eq!(m.totals.unwrap().kcal, 325.);
    assert_eq!(
        apply(&lunch(), &of(vec![set_grams("i9", 50.)])),
        Err(PatchError::UnknownKey)
    );
    assert_eq!(
        apply(&lunch(), &of(vec![remove("i1"), remove("i2")])),
        Err(PatchError::LastItem)
    );
    assert_eq!(apply(&lunch(), &of(vec![])), Err(PatchError::Empty));
    assert_eq!(round1(0.25), 0.3);
    assert_eq!(round1(-0.25), -0.3);
}
