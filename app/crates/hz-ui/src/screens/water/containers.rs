//! The person's water containers (ADR-0005; DESIGN.md S31, S43–S45): what the screens show of them, the one-tap
//! pours, the editor's photo and the AI's suggestion, the writes.
//!
//! The list is `hz_core::containers`' view: the server's list as last cached plus the device's queued writes
//! ([`ContainerState`]), with the writes the screens made a moment ago on top until the backend says they are in
//! its file (`set_state(state, persisted)`). So a button works and an edit shows at once, offline too; the core
//! sends the queue when there is a network. A deletion waits out its undo window («Вернуть», 6 s) before it is
//! written at all (there is no restore in the API).
//!
//! Nothing of this exists on a server without containers (`GetServerInfo.water_containers`): [`ContainerStore::
//! shown`] is false and every screen draws what it drew before.

use std::{rc::Rc, time::Instant};

use gpui::{Context, Entity, SharedString, Task};
use hz_core::containers::{
    self as core, Container, ContainerState, Crop, Fields, Kind, Op, PhotoRef, Ref,
};

use super::model::Poured;
use crate::{
    components::chips::Confidence,
    design::UNDO_ONE,
    fmt,
    icons::Ic,
    stores::{Backend, Intent, ToastAction, Toasts, TodayStore},
};

/// The shares of S45's chips: ¼, ⅓, ½, ¾, a full one, two.
pub const FRACTIONS: [f64; 6] = [0.25, 1. / 3., 0.5, 0.75, 1., 2.];

/// The label of a share chip: «¼» … «целая», «две» / «full», «two».
pub fn fraction_chip(f: f64) -> String {
    let near = |v: f64| (f - v).abs() < 0.02;
    if near(0.25) {
        "¼".into()
    } else if near(1. / 3.) {
        "⅓".into()
    } else if near(0.5) {
        "½".into()
    } else if near(0.75) {
        "¾".into()
    } else if near(1.) {
        t!("целая", "full").into()
    } else if near(2.) {
        t!("две", "two").into()
    } else {
        fmt::decimal(f, 2)
    }
}

/// The icon of a container without a photo, by its kind (DESIGN.md §6).
pub fn kind_icon(k: Kind) -> Ic {
    match k {
        Kind::Bottle | Kind::Jug => Ic::Milk,
        Kind::Mug | Kind::Cup => Ic::Coffee,
        Kind::Can | Kind::Flask => Ic::CupSoda,
        Kind::Glass | Kind::Other => Ic::GlassWater,
    }
}

/// The key of a container's thumbnail in the photo cache: a file on this device, or the server's photo with its
/// crop (`#crop=…`, `GetPhoto.crop`); "" without a photo (the kind's icon is drawn instead).
pub fn thumb_key(c: &Container) -> String {
    match &c.photo {
        PhotoRef::None => String::new(),
        PhotoRef::Local(p) => crate::live::photos::file_key(p),
        PhotoRef::Key(k) if k.starts_with("mock:") || k.starts_with("file:") => k.clone(),
        PhotoRef::Key(k) => match c.crop {
            Some(crop) => format!("{k}{}", crop.key_suffix()),
            None => k.clone(),
        },
    }
}

/// «750 мл · по умолчанию» / «750 ml · default».
pub fn volume_line(c: &Container) -> String {
    let ml = fmt::ml(c.volume_ml as i64);
    if c.is_default {
        tf!("{ml} · по умолчанию", "{ml} · default")
    } else {
        ml
    }
}

/// What the AI read on a container photo (`ContainerSuggestion`), as the editor fills its fields.
#[derive(Clone, Debug, PartialEq)]
pub struct Suggestion {
    pub name: String,
    /// 0 = could not tell.
    pub volume_ml: i32,
    pub kind: Kind,
    pub features: String,
    pub crop: Option<Crop>,
    pub confidence: Option<Confidence>,
    /// «на этикетке 0,75 L».
    pub basis: String,
    pub note: String,
    /// The photo shows one of the person's containers already (0 = a new one).
    pub same_as: i64,
}

/// The confidence tag's words of a volume (S44): «по этикетке», «известная модель», «на глаз».
pub fn basis_word(c: Confidence) -> &'static str {
    match c {
        Confidence::High => t!("по этикетке", "from the label"),
        Confidence::Medium => t!("известная модель", "known model"),
        Confidence::Low => t!("на глаз", "by eye"),
    }
}

/// Where the editor's look at the photo stands.
#[derive(Clone, Debug, PartialEq)]
pub enum Look {
    /// No photo yet, or the person fills the fields by hand.
    Idle,
    /// The photo is on its way to the server.
    Uploading,
    /// «Смотрю на ёмкость…».
    Looking,
    /// The suggestion arrived (and filled the untouched fields).
    Done,
    /// «Не вижу тут бутылку или стакан: <note>».
    NotContainer(String),
    /// «ИИ не ответил — заполни сам или попробуй ещё раз».
    Failed(String),
    /// No network: the photo goes with the container later, the fields are the person's.
    Offline,
    /// No AI consent: «ИИ не видит фото · Согласиться».
    NoConsent,
}

/// The editor of S44 (a new container, or one of the list).
#[derive(Clone, Debug, PartialEq)]
pub struct Editor {
    /// The container edited; None = a new one.
    pub target: Option<Container>,
    /// The `client_container_id` of a new one.
    pub client_id: String,
    /// The photo it will keep.
    pub photo: PhotoRef,
    /// The photo on screen (photo cache key; "" = none).
    pub preview: String,
    pub crop: Option<Crop>,
    pub photo_changed: bool,
    pub look: Look,
    pub suggestion: Option<Suggestion>,
    /// Bumped by every suggestion: the sheet fills its untouched fields once per value.
    pub filled: u64,
    /// The photo request on its way: a late answer of an older one is dropped.
    pub seq: u64,
    /// «Удалить «…»? Записи воды останутся.» is on screen.
    pub confirm_delete: bool,
}

impl Editor {
    pub fn is_new(&self) -> bool {
        self.target.is_none()
    }
}

/// What the screens tell the backend about water and containers (`Intent::Water`).
#[derive(Clone, Debug, PartialEq)]
pub enum WaterIntent {
    /// A tap on a container (or S45's amount): `AddWater(ml, container_id, fraction)`.
    Pour {
        ml: i32,
        container_id: i64,
        fraction: f64,
    },
    /// S31 or S43 opened: the queue is sent and the list read again when it changed.
    LoadContainers,
    /// A write of the screens, number `n` (answered with `ContainerStore::set_state(…, n)`).
    Write { n: u64, op: Op },
    /// S44 «Сфотографировать» / «Из галереи»: the camera or the picker, the upload, the AI's look (`seq` names
    /// the editor's request). `ai`: the person gave the AI consent.
    Photo { camera: bool, seq: u64, ai: bool },
    /// S44 «Повторить»: the AI's look at the photo again.
    Analyze { seq: u64, photo: PhotoRef },
}

impl WaterIntent {
    pub fn name(&self) -> &'static str {
        match self {
            WaterIntent::Pour { .. } => "Water::Pour",
            WaterIntent::LoadContainers => "Water::LoadContainers",
            WaterIntent::Write { op, .. } => match op {
                Op::Create { .. } => "Water::CreateContainer",
                Op::Update { .. } => "Water::UpdateContainer",
                Op::Delete { .. } => "Water::DeleteContainer",
                Op::Reorder { .. } => "Water::ReorderContainers",
            },
            WaterIntent::Photo { .. } => "Water::ContainerPhoto",
            WaterIntent::Analyze { .. } => "Water::AnalyzeContainerPhoto",
        }
    }
}

pub struct ContainerStore {
    /// The server has containers (`GetServerInfo.water_containers`).
    pub supported: bool,
    state: ContainerState,
    /// Writes sent to the backend that its file does not hold yet: (number, write).
    local: Vec<(u64, Op)>,
    next_write: u64,
    /// Deletions in their undo window.
    held: Vec<(Ref, Task<()>)>,
    /// S43's container being moved («Выше» / «Ниже»).
    pub moving: Option<Ref>,
    pub editor: Option<Editor>,
    next_seq: u64,
    /// A long press just opened S45: the tap that follows it is not a pour.
    held_at: Option<Instant>,
    backend: Rc<dyn Backend>,
    toasts: Entity<Toasts>,
    today: Entity<TodayStore>,
}

impl ContainerStore {
    pub fn new(
        backend: Rc<dyn Backend>,
        toasts: Entity<Toasts>,
        today: Entity<TodayStore>,
    ) -> Self {
        Self {
            supported: false,
            state: ContainerState::default(),
            local: vec![],
            next_write: 1,
            held: vec![],
            moving: None,
            editor: None,
            next_seq: 1,
            held_at: None,
            backend,
            toasts,
            today,
        }
    }

    // ------------------------------------------------ what the screens show

    /// Containers are offered at all (the server has them).
    pub fn shown(&self) -> bool {
        self.supported
    }

    /// The list was read from the server once (S43 shows a skeleton before that, unless something is cached).
    pub fn loaded(&self) -> bool {
        self.state.loaded || !self.list().is_empty()
    }

    /// The containers as the buttons show them: the default one is not moved, the order is the person's.
    pub fn list(&self) -> Vec<Container> {
        if !self.supported {
            return vec![];
        }
        let mut s = self.state.clone();
        for (_, op) in &self.local {
            // The copy only: files are the backend's.
            let _ = s.enqueue(op.clone());
        }
        let mut v = s.view();
        v.retain(|c| !self.held.iter().any(|(r, _)| c.is(r)));
        v
    }

    /// The buttons of S19 and S17: the default one first, then the rest in order.
    pub fn quick(&self, n: usize) -> Vec<Container> {
        let mut v = self.list();
        if let Some(i) = v.iter().position(|c| c.is_default) {
            let d = v.remove(i);
            v.insert(0, d);
        }
        v.truncate(n);
        v
    }

    pub fn default_container(&self) -> Option<Container> {
        self.list().into_iter().find(|c| c.is_default)
    }

    pub fn find(&self, r: &Ref) -> Option<Container> {
        let r = self.state.resolve(r);
        self.list().into_iter().find(|c| c.is(&r))
    }

    /// The limit of 30 is reached (S43's «Добавить ёмкость» is off).
    pub fn full(&self) -> bool {
        self.list().len() >= core::MAX_CONTAINERS
    }

    // ------------------------------------------------ what the backend tells

    /// `GetServerInfo.water_containers` of the server this device talks to.
    pub fn set_supported(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.supported != on {
            self.supported = on;
            cx.notify();
        }
    }

    /// The backend's file as it is now; `persisted`: the newest write of the screens it holds.
    pub fn set_state(&mut self, state: ContainerState, persisted: u64, cx: &mut Context<Self>) {
        self.state = state;
        self.local.retain(|(n, _)| *n > persisted);
        cx.notify();
    }

    /// The file of the backend (the mock server reads it).
    pub fn state(&self) -> &ContainerState {
        &self.state
    }

    /// Signed out: nothing of the person stays.
    pub fn forget(&mut self, cx: &mut Context<Self>) {
        self.state = ContainerState::default();
        self.local.clear();
        self.held.clear();
        self.editor = None;
        self.moving = None;
        cx.notify();
    }

    /// S31 or S43 opened.
    pub fn ensure(&mut self, cx: &mut Context<Self>) {
        if self.supported {
            self.backend
                .send(Intent::Water(WaterIntent::LoadContainers), cx);
        }
    }

    fn write(&mut self, op: Op, cx: &mut Context<Self>) {
        let n = self.next_write;
        self.next_write += 1;
        self.local.push((n, op.clone()));
        cx.notify();
        self.backend
            .send(Intent::Water(WaterIntent::Write { n, op }), cx);
    }

    // ------------------------------------------------ pours

    /// A tap on a container: `fraction` of it now, through «Сегодня» (its toast «Убрать» takes it back).
    pub fn pour(&mut self, c: &Container, fraction: f64, cx: &mut Context<Self>) {
        if self.just_held() {
            // The tap that ends the long press of S45.
            return;
        }
        self.pour_ml(c, c.pour(fraction), fraction, cx);
    }

    /// S45 «Добавить · 375 мл»: an amount of the container (its share computed from it when not a chip's).
    pub fn pour_ml(&mut self, c: &Container, ml: i32, fraction: f64, cx: &mut Context<Self>) {
        let ml = ml.clamp(core::MIN_POUR_ML, core::MAX_POUR_ML);
        let fraction = if fraction > 0. {
            fraction
        } else {
            core::fraction_of(ml, c.volume_ml)
        };
        let poured = Poured {
            container_id: c.id,
            name: c.name.clone(),
            fraction,
        };
        self.today
            .update(cx, |t, cx| t.add_water_from(ml, Some(poured), cx));
    }

    /// A long press opened S45 over the tile it came from.
    pub fn held(&mut self) {
        self.held_at = Some(Instant::now());
    }

    /// A long press ended a moment ago: the tap it ends with is not a pour (true once).
    pub fn just_held(&mut self) -> bool {
        self.held_at
            .take()
            .is_some_and(|t| t.elapsed().as_millis() < 700)
    }

    // ------------------------------------------------ the list (S43)

    /// «По умолчанию»: this one is what «выпил бутылку» means.
    pub fn make_default(&mut self, r: &Ref, cx: &mut Context<Self>) {
        self.write(
            Op::Update {
                target: r.clone(),
                fields: Fields {
                    is_default: Some(true),
                    ..Default::default()
                },
                expected_seq: 0,
            },
            cx,
        );
    }

    /// S43's grip: the row is picked up (or put down), «Выше» / «Ниже» move it.
    pub fn toggle_moving(&mut self, r: &Ref, cx: &mut Context<Self>) {
        self.moving = if self.moving.as_ref() == Some(r) {
            None
        } else {
            Some(r.clone())
        };
        cx.notify();
    }

    /// Moves a container one place up (`-1`) or down (`+1`): `ReorderContainers` with the whole new order.
    pub fn move_by(&mut self, r: &Ref, by: i32, cx: &mut Context<Self>) {
        let list = self.list();
        let Some(i) = list.iter().position(|c| c.is(r)) else {
            return;
        };
        let j = i as i32 + by;
        if j < 0 || j >= list.len() as i32 {
            return;
        }
        let mut order: Vec<Ref> = list.iter().map(Container::reference).collect();
        order.swap(i, j as usize);
        self.write(Op::Reorder { order }, cx);
    }

    /// «Удалить ёмкость»: gone from the screens at once, written after the undo window unless «Вернуть».
    pub fn delete(&mut self, r: &Ref, cx: &mut Context<Self>) {
        let Some(c) = self.find(r) else { return };
        let r = r.clone();
        let timer = cx.spawn({
            let r = r.clone();
            async move |this, cx| {
                cx.background_executor().timer(UNDO_ONE).await;
                let _ = this.update(cx, |s, cx| s.end_hold(&r, true, cx));
            }
        });
        self.held.push((r.clone(), timer));
        if self.moving.as_ref() == Some(&r) {
            self.moving = None;
        }
        cx.notify();
        let toast_id = self.toasts.update(cx, |t, _| t.reserve());
        let this = cx.entity().downgrade();
        let toasts = self.toasts.downgrade();
        let act = ToastAction {
            label: t!("Вернуть", "Undo").into(),
            run: Rc::new(move |_, cx| {
                let _ = this.update(cx, |s: &mut ContainerStore, cx| s.end_hold(&r, false, cx));
                let _ = toasts.update(cx, |t, cx| t.dismiss(toast_id, cx));
            }),
        };
        let name = c.name;
        let text: SharedString = tf!("Удалил «{name}»", "Deleted “{name}”").into();
        self.toasts.update(cx, |t, cx| {
            t.show_as(
                toast_id,
                Ic::Trash,
                text,
                Some(act),
                Some(UNDO_ONE),
                true,
                cx,
            )
        });
    }

    fn end_hold(&mut self, r: &Ref, delete: bool, cx: &mut Context<Self>) {
        let Some(i) = self.held.iter().position(|(h, _)| h == r) else {
            return;
        };
        // This may run inside the held task itself: let it finish instead of cancelling it.
        self.held.remove(i).1.detach();
        if delete {
            self.write(Op::Delete { target: r.clone() }, cx);
        }
        cx.notify();
    }

    /// Leaving the app or the screen: deletions in their window are written now.
    pub fn flush_held(&mut self, cx: &mut Context<Self>) {
        let refs: Vec<Ref> = self.held.iter().map(|(r, _)| r.clone()).collect();
        for r in refs {
            self.end_hold(&r, true, cx);
        }
    }

    // ------------------------------------------------ the editor (S44)

    /// Opens the editor: a new container (`None`) or one of the list.
    pub fn open_editor(&mut self, target: Option<&Ref>, cx: &mut Context<Self>) {
        let target = target.and_then(|r| self.find(r));
        let (photo, preview, crop) = match &target {
            Some(c) => (c.photo.clone(), thumb_key(c), c.crop),
            None => (PhotoRef::None, String::new(), None),
        };
        self.editor = Some(Editor {
            target,
            client_id: uuid_like(),
            photo,
            preview,
            crop,
            photo_changed: false,
            look: Look::Idle,
            suggestion: None,
            filled: 0,
            seq: 0,
            confirm_delete: false,
        });
        cx.notify();
    }

    /// «Сфотографировать» / «Из галереи» / «Переснять».
    pub fn take_photo(&mut self, camera: bool, ai: bool, cx: &mut Context<Self>) {
        let seq = self.next_seq;
        self.next_seq += 1;
        if let Some(e) = self.editor.as_mut() {
            e.seq = seq;
        }
        self.backend
            .send(Intent::Water(WaterIntent::Photo { camera, seq, ai }), cx);
    }

    /// «Повторить» after the AI did not answer.
    pub fn analyze_again(&mut self, cx: &mut Context<Self>) {
        let seq = self.next_seq;
        self.next_seq += 1;
        let Some(e) = self.editor.as_mut() else {
            return;
        };
        e.seq = seq;
        e.look = Look::Looking;
        let photo = e.photo.clone();
        cx.notify();
        self.backend
            .send(Intent::Water(WaterIntent::Analyze { seq, photo }), cx);
    }

    /// «Убрать фото».
    pub fn remove_photo(&mut self, cx: &mut Context<Self>) {
        if let Some(e) = self.editor.as_mut() {
            e.photo = PhotoRef::None;
            e.preview = String::new();
            e.crop = None;
            e.photo_changed = true;
            e.look = Look::Idle;
            e.seq = 0;
            cx.notify();
        }
    }

    /// The backend has the photo of request `seq`: on screen as `preview`, kept as `photo`; `look` says what
    /// happens next (uploading, the AI looking, offline …).
    pub fn photo_ready(
        &mut self,
        seq: u64,
        preview: String,
        photo: PhotoRef,
        look: Look,
        cx: &mut Context<Self>,
    ) {
        let Some(e) = self.editor.as_mut().filter(|e| e.seq == seq) else {
            return;
        };
        e.preview = preview;
        e.photo = photo;
        e.crop = None;
        e.photo_changed = true;
        e.look = look;
        cx.notify();
    }

    /// The photo of request `seq` is uploaded: the container keeps the key (the preview stays the local file).
    pub fn photo_uploaded(&mut self, seq: u64, key: String, cx: &mut Context<Self>) {
        if let Some(e) = self.editor.as_mut().filter(|e| e.seq == seq) {
            e.photo = PhotoRef::Key(key);
            cx.notify();
        }
    }

    /// Where the look of request `seq` stands; a suggestion fills the editor's untouched fields.
    pub fn analysis(
        &mut self,
        seq: u64,
        look: Look,
        suggestion: Option<Suggestion>,
        cx: &mut Context<Self>,
    ) {
        let Some(e) = self.editor.as_mut().filter(|e| e.seq == seq) else {
            return;
        };
        e.look = look;
        if let Some(s) = suggestion {
            if s.crop.is_some() {
                e.crop = s.crop;
            }
            e.suggestion = Some(s);
            e.filled += 1;
        }
        cx.notify();
    }

    /// «Похоже, это «Зелёная бутылка» · Открыть её»: the editor of that container, with the new photo.
    pub fn open_same(&mut self, cx: &mut Context<Self>) {
        let Some(e) = self.editor.clone() else { return };
        let Some(id) = e
            .suggestion
            .as_ref()
            .map(|s| s.same_as)
            .filter(|id| *id != 0)
        else {
            return;
        };
        self.open_editor(Some(&Ref::Id(id)), cx);
        if let Some(n) = self.editor.as_mut() {
            n.photo = e.photo;
            n.preview = e.preview;
            n.crop = e.crop;
            n.photo_changed = true;
            n.look = Look::Done;
        }
        cx.notify();
    }

    pub fn set_confirm_delete(&mut self, on: bool, cx: &mut Context<Self>) {
        if let Some(e) = self.editor.as_mut() {
            e.confirm_delete = on;
            cx.notify();
        }
    }

    /// «Сохранить»: the fields as checked by the sheet. A new container is queued with its client id, an edit
    /// with the fields that changed and the `change_seq` the person saw.
    pub fn save(
        &mut self,
        name: String,
        volume_ml: i32,
        features: String,
        default: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(e) = self.editor.take() else { return };
        let kind = e
            .suggestion
            .as_ref()
            .map(|s| s.kind)
            .filter(|k| *k != Kind::Other)
            .or(e.target.as_ref().map(|c| c.kind))
            .unwrap_or_else(|| Kind::guess(volume_ml));
        let op = match &e.target {
            None => Op::Create {
                client_id: e.client_id.clone(),
                fields: Fields {
                    name: Some(name),
                    volume_ml: Some(volume_ml),
                    kind: Some(kind),
                    features: Some(features),
                    is_default: Some(default),
                    photo: (!e.photo.is_none()).then(|| e.photo.clone()),
                    crop: e.crop,
                },
            },
            Some(c) => Op::Update {
                target: c.reference(),
                fields: Fields {
                    name: (name != c.name).then_some(name),
                    volume_ml: (volume_ml != c.volume_ml).then_some(volume_ml),
                    kind: (kind != c.kind).then_some(kind),
                    features: (features != c.features).then_some(features),
                    is_default: (default != c.is_default).then_some(default),
                    photo: e.photo_changed.then(|| e.photo.clone()),
                    crop: if e.photo_changed { e.crop } else { None },
                },
                expected_seq: c.change_seq,
            },
        };
        let empty = matches!(&op, Op::Update { fields, .. } if *fields == Fields::default());
        cx.notify();
        if !empty {
            self.write(op, cx);
        }
    }

    pub fn close_editor(&mut self, cx: &mut Context<Self>) {
        if self.editor.take().is_some() {
            cx.notify();
        }
    }
}

/// A `client_container_id`: a v4 UUID from the system's randomness.
fn uuid_like() -> String {
    hz_core::containers::new_client_id()
}

/// For tests and the mock: a store's list after it was read.
pub fn state_of(list: Vec<Container>) -> ContainerState {
    ContainerState {
        list,
        seq: 1,
        loaded: true,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{Locale, with_locale};

    fn green() -> Container {
        Container {
            id: 12,
            name: "Зелёная бутылка".into(),
            volume_ml: 750,
            kind: Kind::Bottle,
            photo: PhotoRef::Key("u/7/a.jpg".into()),
            crop: Some(Crop {
                x: 0.25,
                y: 0.,
                w: 0.5,
                h: 1.,
            }),
            is_default: true,
            ..Default::default()
        }
    }

    #[test]
    fn the_chips_and_lines_read_in_both_languages() {
        with_locale(Locale::Ru, || {
            let labels: Vec<String> = FRACTIONS.iter().map(|f| fraction_chip(*f)).collect();
            assert_eq!(labels, ["¼", "⅓", "½", "¾", "целая", "две"]);
            assert_eq!(volume_line(&green()), "750\u{a0}мл · по умолчанию");
            assert_eq!(basis_word(Confidence::Low), "на глаз");
        });
        with_locale(Locale::En, || {
            assert_eq!(fraction_chip(1.), "full");
            assert_eq!(fraction_chip(2.), "two");
            assert_eq!(volume_line(&green()), "750\u{a0}ml · default");
            assert_eq!(basis_word(Confidence::High), "from the label");
        });
    }

    #[test]
    fn a_thumbnail_asks_for_the_containers_part_of_its_photo() {
        assert_eq!(
            thumb_key(&green()),
            "u/7/a.jpg#crop=0.250,0.000,0.500,1.000"
        );
        let mut c = green();
        c.photo = PhotoRef::Local("/d/containers/x.jpg".into());
        assert_eq!(thumb_key(&c), "file:/d/containers/x.jpg");
        c.photo = PhotoRef::None;
        assert_eq!(thumb_key(&c), "", "the kind's icon instead");
        assert_eq!(kind_icon(Kind::Mug), Ic::Coffee);
        assert_eq!(kind_icon(Kind::Jug), Ic::Milk);
        assert_eq!(kind_icon(Kind::Flask), Ic::CupSoda);
    }
}
