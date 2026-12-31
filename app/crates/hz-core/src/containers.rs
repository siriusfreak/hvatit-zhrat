//! The person's water containers (docs/app/ADR-0005-water-containers.md): «Зелёная бутылка, 750 мл» with a photo
//! and the features the AI recognises it by, the buttons of «Вода», «Что добавим?» and «Сегодня».
//!
//! The device keeps the server's list and a queue of its own writes in one state file ([`ContainerState`],
//! `containers.json`), so the buttons work and an edit made offline is not lost:
//!
//! - [`ContainerState::view`] is what the screens show: the server's list with the queued writes applied on top
//!   (a new container at the end, a rename, a delete, the new order, the new default);
//! - [`flush`] sends the queue in order once there is a network, through a [`Remote`] (the API, a fake in the
//!   tests). A container photographed offline waits as a file in `<data>/containers/` and is uploaded first.
//!   Every answer carries the whole list, which replaces the cached one (W3). A write the server refuses for good
//!   (a field out of bounds, the limit of 30, a container deleted elsewhere, changed elsewhere) leaves the queue
//!   with the server's words; offline and server hiccups keep it for the next try;
//! - a queued write names its container by server id, or by its `client_container_id` while that container is
//!   itself still queued ([`Ref`]): the create's answer rewrites the later writes to the new id.
//!
//! [`pour_ml`] is the water a tap logs: `round(volume × fraction)` within 10..5000 ml (the `AddWater` bounds).

use std::path::{Path, PathBuf};

use futures::future::BoxFuture;
use serde::{Deserialize, Serialize};

use crate::{
    api::{ApiError, Code},
    pb,
    storage::{StateFile, Store},
};

/// 1..40 characters after trimming (§1.2).
pub const MAX_NAME: usize = 40;
pub const MIN_VOLUME_ML: i32 = 30;
/// The server's bounds (`WaterContainer.volume_ml`, 30..5000: a glass to a 5 l jug).
pub const MAX_VOLUME_ML: i32 = 5000;
pub const MAX_FEATURES: usize = 400;
/// Live containers per person.
pub const MAX_CONTAINERS: usize = 30;
/// `AddWater`'s bounds.
pub const MIN_POUR_ML: i32 = 10;
pub const MAX_POUR_ML: i32 = 5000;
pub const MIN_FRACTION: f64 = 0.05;
pub const MAX_FRACTION: f64 = 5.;
/// The upload hint of a container photo (`PHOTO_HINT_CONTAINER`).
pub const PHOTO_HINT: pb::PhotoHint = pb::PhotoHint::Container;
/// A queued write that failed this many times for reasons of its own is dropped.
pub const MAX_ATTEMPTS: u32 = 8;

/// The water a tap on a container logs: `round(volume × fraction)` in 10..5000 ml.
pub fn pour_ml(volume_ml: i32, fraction: f64) -> i32 {
    let f = if fraction > 0. { fraction } else { 1. };
    ((volume_ml as f64 * f).round() as i64).clamp(MIN_POUR_ML as i64, MAX_POUR_ML as i64) as i32
}

/// A new `client_container_id` (a v4 UUID).
pub fn new_client_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// The share a typed amount is of a container (`ml / volume`), rounded to 0.001; 0 («not said») when it is unknown
/// or outside 0.05..5 (30 ml from a 750 ml bottle): `AddWater` logs the ml with the container's name either way.
pub fn fraction_of(ml: i32, volume_ml: i32) -> f64 {
    if volume_ml <= 0 || ml <= 0 {
        return 0.;
    }
    let f = ((ml as f64 / volume_ml as f64) * 1000.).round() / 1000.;
    if (MIN_FRACTION..=MAX_FRACTION).contains(&f) {
        f
    } else {
        0.
    }
}

/// What a container is (`ContainerKind`): the icon without a photo, a hint for the AI.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Bottle,
    Glass,
    Mug,
    Cup,
    Can,
    Flask,
    Jug,
    #[default]
    Other,
}

impl Kind {
    pub const ALL: [Kind; 8] = [
        Kind::Bottle,
        Kind::Glass,
        Kind::Mug,
        Kind::Cup,
        Kind::Can,
        Kind::Flask,
        Kind::Jug,
        Kind::Other,
    ];

    pub fn from_pb(v: i32) -> Self {
        use pb::ContainerKind as K;
        match K::try_from(v).unwrap_or(K::Unspecified) {
            K::Bottle => Kind::Bottle,
            K::Glass => Kind::Glass,
            K::Mug => Kind::Mug,
            K::Cup => Kind::Cup,
            K::Can => Kind::Can,
            K::Flask => Kind::Flask,
            K::Jug => Kind::Jug,
            K::Other | K::Unspecified => Kind::Other,
        }
    }

    pub fn to_pb(self) -> i32 {
        use pb::ContainerKind as K;
        (match self {
            Kind::Bottle => K::Bottle,
            Kind::Glass => K::Glass,
            Kind::Mug => K::Mug,
            Kind::Cup => K::Cup,
            Kind::Can => K::Can,
            Kind::Flask => K::Flask,
            Kind::Jug => K::Jug,
            Kind::Other => K::Other,
        }) as i32
    }

    /// «бутылка» / «bottle»: the word of a container without a name of its own.
    pub fn word(self) -> &'static str {
        match self {
            Kind::Bottle => t!("бутылка", "bottle"),
            Kind::Glass => t!("стакан", "glass"),
            Kind::Mug => t!("кружка", "mug"),
            Kind::Cup => t!("чашка", "cup"),
            Kind::Can => t!("банка", "can"),
            Kind::Flask => t!("термос", "flask"),
            Kind::Jug => t!("кувшин", "jug"),
            Kind::Other => t!("ёмкость", "container"),
        }
    }

    /// A kind's name guessed from the volume when the person typed only a number (a new container without the AI).
    pub fn guess(volume_ml: i32) -> Self {
        match volume_ml {
            0..=399 => Kind::Glass,
            400..=1500 => Kind::Bottle,
            _ => Kind::Jug,
        }
    }
}

/// The container within its photo, as shares of the upright photo (`NormRect`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Crop {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Crop {
    /// Within the photo (§1.2): `0 ≤ x, y`, `0 < w, h`, `x + w ≤ 1`, `y + h ≤ 1`.
    pub fn valid(&self) -> bool {
        let ok = |v: f32| v.is_finite();
        ok(self.x)
            && ok(self.y)
            && ok(self.w)
            && ok(self.h)
            && self.x >= 0.
            && self.y >= 0.
            && self.w > 0.
            && self.h > 0.
            && self.x + self.w <= 1.0001
            && self.y + self.h <= 1.0001
    }

    /// None for an unset, all-zero or out-of-bounds rectangle (= the whole photo).
    pub fn from_pb(r: Option<&pb::NormRect>) -> Option<Self> {
        let r = r?;
        let c = Crop {
            x: r.x,
            y: r.y,
            w: r.w,
            h: r.h,
        };
        c.valid().then_some(c)
    }

    pub fn to_pb(self) -> pb::NormRect {
        pb::NormRect {
            x: self.x,
            y: self.y,
            w: self.w,
            h: self.h,
        }
    }

    /// `#crop=x,y,w,h` after a photo key: the photo cache asks `GetPhoto` for that part.
    pub fn key_suffix(self) -> String {
        format!(
            "#crop={:.3},{:.3},{:.3},{:.3}",
            self.x, self.y, self.w, self.h
        )
    }

    /// The key and the crop of a key made with [`Crop::key_suffix`].
    pub fn split_key(key: &str) -> (&str, Option<Crop>) {
        let Some((k, c)) = key.split_once("#crop=") else {
            return (key, None);
        };
        let v: Vec<f32> = c.split(',').filter_map(|s| s.trim().parse().ok()).collect();
        let crop = (v.len() == 4).then(|| Crop {
            x: v[0],
            y: v[1],
            w: v[2],
            h: v[3],
        });
        (k, crop.filter(Crop::valid))
    }
}

/// The photo of a container: none, uploaded (a key), or a file on this device waiting for its upload.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PhotoRef {
    #[default]
    None,
    Key(String),
    Local(PathBuf),
}

impl PhotoRef {
    pub fn is_none(&self) -> bool {
        matches!(self, PhotoRef::None)
    }
}

/// One container as the device holds it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Container {
    /// The server's id; 0 while its creation is queued.
    pub id: i64,
    /// The `client_container_id` of a container created on this device and not sent yet ("" for the server's).
    pub client_id: String,
    pub name: String,
    pub volume_ml: i32,
    pub kind: Kind,
    pub photo: PhotoRef,
    pub crop: Option<Crop>,
    pub features: String,
    pub is_default: bool,
    pub sort: i32,
    pub change_seq: i64,
    /// A write of it is still queued (view only).
    #[serde(skip)]
    pub pending: bool,
}

impl Container {
    pub fn from_pb(c: &pb::WaterContainer) -> Self {
        let key = c.photo.as_ref().map(|p| p.key.clone()).unwrap_or_default();
        Self {
            id: c.id,
            client_id: String::new(),
            name: c.name.clone(),
            volume_ml: c.volume_ml,
            kind: Kind::from_pb(c.kind),
            photo: if key.is_empty() {
                PhotoRef::None
            } else {
                PhotoRef::Key(key)
            },
            crop: Crop::from_pb(c.crop.as_ref()),
            features: c.features.clone(),
            is_default: c.is_default,
            sort: c.sort,
            change_seq: c.change_seq,
            pending: false,
        }
    }

    /// The container a queued write names.
    pub fn is(&self, r: &Ref) -> bool {
        match r {
            Ref::Id(id) => self.id != 0 && self.id == *id,
            Ref::Client(c) => !c.is_empty() && self.client_id == *c,
        }
    }

    /// How a write names it: by id once the server has it.
    pub fn reference(&self) -> Ref {
        if self.id != 0 {
            Ref::Id(self.id)
        } else {
            Ref::Client(self.client_id.clone())
        }
    }

    /// The water of `fraction` of it.
    pub fn pour(&self, fraction: f64) -> i32 {
        pour_ml(self.volume_ml, fraction)
    }
}

/// Which container a queued write is about.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ref {
    Id(i64),
    /// Created on this device, its creation still queued.
    Client(String),
}

/// The fields of a new container or of an edit (the editor's «Сохранить»). `None` in an edit = unchanged.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Fields {
    pub name: Option<String>,
    pub volume_ml: Option<i32>,
    pub kind: Option<Kind>,
    pub features: Option<String>,
    pub is_default: Option<bool>,
    /// None = unchanged; `Some(PhotoRef::None)` removes the photo.
    pub photo: Option<PhotoRef>,
    pub crop: Option<Crop>,
}

/// A write of the queue.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Op {
    Create {
        client_id: String,
        fields: Fields,
    },
    Update {
        target: Ref,
        fields: Fields,
        /// The `change_seq` the person edited (0 = no check): another device's change in between is refused.
        expected_seq: i64,
    },
    Delete {
        target: Ref,
    },
    Reorder {
        order: Vec<Ref>,
    },
}

impl Op {
    fn refs_mut(&mut self) -> Vec<&mut Ref> {
        match self {
            Op::Create { .. } => vec![],
            Op::Update { target, .. } | Op::Delete { target } => vec![target],
            Op::Reorder { order } => order.iter_mut().collect(),
        }
    }

    fn photo_mut(&mut self) -> Option<&mut PhotoRef> {
        match self {
            Op::Create { fields, .. } | Op::Update { fields, .. } => fields.photo.as_mut(),
            _ => None,
        }
    }
}

/// A write waiting for the network.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Queued {
    pub op: Op,
    pub attempts: u32,
    pub last_error: String,
}

impl Default for Queued {
    fn default() -> Self {
        Self {
            op: Op::Reorder { order: vec![] },
            attempts: 0,
            last_error: String::new(),
        }
    }
}

/// `containers.json`: the server's list as last seen and the device's own writes not sent yet.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ContainerState {
    /// Live containers by `sort, id`, as the server last answered.
    pub list: Vec<Container>,
    /// `ListContainers.seq` of that list (0 = never read).
    pub seq: i64,
    /// The list was read from this server at least once.
    pub loaded: bool,
    pub outbox: Vec<Queued>,
    /// Containers created from this device: client id → server id (the newest 50), so a write the screens made
    /// before the creation's answer still finds its container.
    pub created: Vec<(String, i64)>,
    pub saved_ms: i64,
}

/// How many client ids [`ContainerState::created`] keeps.
const KEEP_CREATED: usize = 50;

impl StateFile for ContainerState {
    const NAME: &'static str = "containers";
}

/// Why a field of the editor is refused, in the person's language (§1.2).
pub fn check_name(name: &str) -> Result<String, &'static str> {
    let n = name.trim();
    let len = n.chars().count();
    if len == 0 {
        return Err(t!("Назови ёмкость", "Give the container a name"));
    }
    if len > MAX_NAME {
        return Err(t!("Не длиннее 40 знаков", "At most 40 characters"));
    }
    Ok(n.to_string())
}

/// What a volume out of bounds reads as.
pub fn volume_error() -> &'static str {
    t!("Объём — от 30 до 5000 мл", "Volume: 30 to 5000 ml")
}

pub fn check_volume(ml: i32) -> Result<i32, &'static str> {
    if (MIN_VOLUME_ML..=MAX_VOLUME_ML).contains(&ml) {
        Ok(ml)
    } else {
        Err(volume_error())
    }
}

pub fn check_features(s: &str) -> Result<String, &'static str> {
    let f = s.trim();
    if f.chars().count() > MAX_FEATURES {
        return Err(t!("Не длиннее 400 знаков", "At most 400 characters"));
    }
    Ok(f.to_string())
}

/// A name cut to 40 characters at a word (the AI's suggestion).
pub fn clip_name(s: &str) -> String {
    let s = s.trim();
    if s.chars().count() <= MAX_NAME {
        return s.to_string();
    }
    let cut: String = s.chars().take(MAX_NAME).collect();
    match cut.rfind(' ') {
        Some(i) if i > 0 => cut[..i].trim_end().to_string(),
        _ => cut,
    }
}

fn apply_fields(c: &mut Container, f: &Fields) {
    if let Some(n) = &f.name {
        c.name = n.clone();
    }
    if let Some(v) = f.volume_ml {
        c.volume_ml = v;
    }
    if let Some(k) = f.kind {
        c.kind = k;
    }
    if let Some(s) = &f.features {
        c.features = s.clone();
    }
    if let Some(p) = &f.photo {
        c.photo = p.clone();
        c.crop = if p.is_none() { None } else { f.crop };
    } else if f.crop.is_some() {
        c.crop = f.crop;
    }
    if let Some(d) = f.is_default {
        c.is_default = d;
    }
}

/// The default flag stays with one container at most: `chosen` keeps it, the others lose it.
fn single_default(list: &mut [Container], chosen: usize) {
    for (i, c) in list.iter_mut().enumerate() {
        if i != chosen {
            c.is_default = false;
        }
    }
}

/// A deleted default passes the flag to the first remaining one (§1.2).
fn pass_default(list: &mut [Container], had: bool) {
    if had
        && !list.iter().any(|c| c.is_default)
        && let Some(c) = list.first_mut()
    {
        c.is_default = true;
    }
}

impl ContainerState {
    /// The server id of a container created from this device, once it is known.
    pub fn resolve(&self, r: &Ref) -> Ref {
        match r {
            Ref::Client(c) => self
                .created
                .iter()
                .find(|(k, _)| k == c)
                .map(|(_, id)| Ref::Id(*id))
                .unwrap_or_else(|| r.clone()),
            Ref::Id(_) => r.clone(),
        }
    }

    /// A write with the client ids of containers created meanwhile turned into their server ids.
    fn mapped(&self, mut op: Op) -> Op {
        for r in op.refs_mut() {
            if let Ref::Client(c) = r
                && let Some((_, id)) = self.created.iter().find(|(k, _)| k == c)
            {
                *r = Ref::Id(*id);
            }
        }
        op
    }

    /// What the screens show: the server's list with the queued writes applied, in order.
    pub fn view(&self) -> Vec<Container> {
        let mut list = self.list.clone();
        for q in &self.outbox {
            let op = self.mapped(q.op.clone());
            match &op {
                Op::Create { client_id, fields } => {
                    let mut c = Container {
                        client_id: client_id.clone(),
                        sort: list.iter().map(|c| c.sort).max().unwrap_or(-1) + 1,
                        pending: true,
                        ..Default::default()
                    };
                    apply_fields(&mut c, fields);
                    // The first container of a person becomes the default one.
                    if list.is_empty() {
                        c.is_default = true;
                    }
                    let default = c.is_default;
                    list.push(c);
                    if default {
                        let i = list.len() - 1;
                        single_default(&mut list, i);
                    }
                }
                Op::Update { target, fields, .. } => {
                    if let Some(i) = list.iter().position(|c| c.is(target)) {
                        let had = list[i].is_default;
                        apply_fields(&mut list[i], fields);
                        list[i].pending = true;
                        if list[i].is_default {
                            single_default(&mut list, i);
                        } else if had && fields.is_default != Some(false) {
                            list[i].is_default = true;
                        }
                    }
                }
                Op::Delete { target } => {
                    if let Some(i) = list.iter().position(|c| c.is(target)) {
                        let had = list.remove(i).is_default;
                        pass_default(&mut list, had);
                    }
                }
                Op::Reorder { order } => {
                    let mut named = vec![];
                    for r in order {
                        if let Some(i) = list.iter().position(|c| c.is(r)) {
                            named.push(list.remove(i));
                        }
                    }
                    named.append(&mut list);
                    list = named;
                    for (i, c) in list.iter_mut().enumerate() {
                        c.sort = i as i32;
                    }
                }
            }
        }
        list
    }

    /// The default container of the view (the one «выпил бутылку» and S17's button mean).
    pub fn default_container(&self) -> Option<Container> {
        let v = self.view();
        v.iter().find(|c| c.is_default).cloned()
    }

    /// Queues a write; a delete of a container whose creation is still queued just drops that creation (and its
    /// other writes), a reorder replaces an earlier queued reorder. Returns the photo files of the writes it
    /// dropped (the caller removes them: the view of the screens queues on a copy and must not touch files).
    pub fn enqueue(&mut self, op: Op) -> Vec<PathBuf> {
        let op = self.mapped(op);
        let mut files = vec![];
        match &op {
            Op::Delete {
                target: Ref::Client(cid),
            } => {
                let cid = cid.clone();
                self.outbox.retain_mut(|q| {
                    let mine = match &mut q.op {
                        Op::Create { client_id, .. } => *client_id == cid,
                        Op::Update {
                            target: Ref::Client(c),
                            ..
                        } => *c == cid,
                        Op::Reorder { order } => {
                            order.retain(|r| *r != Ref::Client(cid.clone()));
                            false
                        }
                        _ => false,
                    };
                    if mine && let Some(PhotoRef::Local(p)) = q.op.photo_mut() {
                        files.push(p.clone());
                    }
                    !mine
                });
                return files;
            }
            Op::Reorder { .. } => self.outbox.retain(|q| !matches!(q.op, Op::Reorder { .. })),
            _ => {}
        }
        self.outbox.push(Queued {
            op,
            attempts: 0,
            last_error: String::new(),
        });
        files
    }

    /// An answer's list replaces the cached one (live ones only, by `sort, id`).
    pub fn set_list(&mut self, containers: &[pb::WaterContainer], seq: i64, now_ms: i64) {
        let mut list: Vec<Container> = containers
            .iter()
            .filter(|c| !c.deleted)
            .map(Container::from_pb)
            .collect();
        list.sort_by(|a, b| a.sort.cmp(&b.sort).then(a.id.cmp(&b.id)));
        self.list = list;
        self.seq = seq;
        self.loaded = true;
        self.saved_ms = now_ms;
    }

    /// The cached containers (id, `change_seq`) a write changes on the server: its target, the default it takes
    /// the flag from or passes it to, every row of a reorder.
    fn touched(&self, op: &Op) -> Vec<(i64, i64)> {
        let op = self.mapped(op.clone());
        let pick = |f: &dyn Fn(&Container) -> bool| -> Vec<(i64, i64)> {
            self.list
                .iter()
                .filter(|c| f(c))
                .map(|c| (c.id, c.change_seq))
                .collect()
        };
        match &op {
            Op::Create { fields, .. } => pick(&|c| c.is_default && fields.is_default == Some(true)),
            Op::Update { target, fields, .. } => {
                pick(&|c| c.is(target) || (c.is_default && fields.is_default == Some(true)))
            }
            Op::Delete { target } => {
                let was_default = self.list.iter().any(|c| c.is(target) && c.is_default);
                let heir = self.list.iter().find(|c| !c.is(target)).map(|c| c.id);
                pick(&|c| c.is(target) || (was_default && Some(c.id) == heir))
            }
            Op::Reorder { .. } => pick(&|_| true),
        }
    }

    /// After a write of this device went through (its answer's list is cached now): a queued edit made on the
    /// version of a container that write changed (`before`, from [`Self::touched`]) expects the version after it.
    /// This device's own writes bump other rows too (a new default clears the old one's flag, a reorder rewrites
    /// every `sort`) and must not make its later edits look like another device's. An edit of any other version
    /// keeps its seq and is refused as stale.
    fn rebase(&mut self, before: &[(i64, i64)]) {
        for q in &mut self.outbox {
            if let Op::Update {
                target: Ref::Id(id),
                expected_seq,
                ..
            } = &mut q.op
                && *expected_seq != 0
                && before.contains(&(*id, *expected_seq))
                && let Some(now) = self.list.iter().find(|c| c.id == *id)
            {
                *expected_seq = now.change_seq;
            }
        }
    }

    /// The container created on this device as `client_id` is the server's `id` now: later writes name it so.
    pub fn resolved(&mut self, client_id: &str, id: i64) {
        self.created.retain(|(c, _)| c != client_id);
        self.created.push((client_id.to_string(), id));
        if self.created.len() > KEEP_CREATED {
            self.created.remove(0);
        }
        for q in &mut self.outbox {
            for r in q.op.refs_mut() {
                if *r == Ref::Client(client_id.to_string()) {
                    *r = Ref::Id(id);
                }
            }
        }
    }

    /// A file photographed for a queued write was uploaded: the writes that carry it carry the key now.
    fn uploaded(&mut self, path: &Path, key: &str) {
        for q in &mut self.outbox {
            if let Some(p) = q.op.photo_mut()
                && matches!(p, PhotoRef::Local(l) if l == path)
            {
                *p = PhotoRef::Key(key.to_string());
            }
        }
    }

    /// Local photo files that no queued write refers to any more.
    pub fn local_files(&self) -> Vec<PathBuf> {
        let mut v = vec![];
        for q in &self.outbox {
            if let Op::Create { fields, .. } | Op::Update { fields, .. } = &q.op
                && let Some(PhotoRef::Local(p)) = &fields.photo
            {
                v.push(p.clone());
            }
        }
        v
    }
}

/// The folder of container photos waiting for their upload.
pub fn photo_dir(store: &Store) -> PathBuf {
    store.dir().join("containers")
}

/// Keeps a photo the camera or the picker gave (a temporary file) until its upload: copied into
/// [`photo_dir`] as `<uuid>.<ext>`.
pub fn keep_photo(store: &Store, from: &Path) -> std::io::Result<PathBuf> {
    let dir = photo_dir(store);
    std::fs::create_dir_all(&dir)?;
    let ext = from
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("jpg")
        .to_ascii_lowercase();
    let to = dir.join(format!("{}.{ext}", uuid::Uuid::new_v4()));
    std::fs::copy(from, &to)?;
    Ok(to)
}

/// What the device asks the server for (the API; a fake in the tests).
pub trait Remote: Send + Sync {
    /// `UploadPhoto` (hint CONTAINER): the photo's key.
    fn upload(&self, req: pb::UploadPhotoRequest) -> BoxFuture<'static, Result<String, ApiError>>;
    fn list(
        &self,
        req: pb::ListContainersRequest,
    ) -> BoxFuture<'static, Result<pb::ListContainersResponse, ApiError>>;
    fn create(
        &self,
        req: pb::CreateContainerRequest,
    ) -> BoxFuture<'static, Result<pb::CreateContainerResponse, ApiError>>;
    fn update(
        &self,
        req: pb::UpdateContainerRequest,
    ) -> BoxFuture<'static, Result<pb::UpdateContainerResponse, ApiError>>;
    fn delete(
        &self,
        req: pb::DeleteContainerRequest,
    ) -> BoxFuture<'static, Result<pb::DeleteContainerResponse, ApiError>>;
    fn reorder(
        &self,
        req: pb::ReorderContainersRequest,
    ) -> BoxFuture<'static, Result<pb::ReorderContainersResponse, ApiError>>;
}

impl Remote for crate::api::Api {
    fn upload(&self, req: pb::UploadPhotoRequest) -> BoxFuture<'static, Result<String, ApiError>> {
        let api = self.clone();
        Box::pin(async move {
            let r = api
                .upload(req, |c, r| async move { c.capture().upload_photo(r).await })
                .await?;
            Ok(r.photo.map(|p| p.key).unwrap_or_default())
        })
    }
    fn list(
        &self,
        req: pb::ListContainersRequest,
    ) -> BoxFuture<'static, Result<pb::ListContainersResponse, ApiError>> {
        let api = self.clone();
        Box::pin(async move {
            api.unary(
                req,
                |c, r| async move { c.water().list_containers(r).await },
            )
            .await
        })
    }
    fn create(
        &self,
        req: pb::CreateContainerRequest,
    ) -> BoxFuture<'static, Result<pb::CreateContainerResponse, ApiError>> {
        let api = self.clone();
        Box::pin(async move {
            api.unary(
                req,
                |c, r| async move { c.water().create_container(r).await },
            )
            .await
        })
    }
    fn update(
        &self,
        req: pb::UpdateContainerRequest,
    ) -> BoxFuture<'static, Result<pb::UpdateContainerResponse, ApiError>> {
        let api = self.clone();
        Box::pin(async move {
            api.unary(
                req,
                |c, r| async move { c.water().update_container(r).await },
            )
            .await
        })
    }
    fn delete(
        &self,
        req: pb::DeleteContainerRequest,
    ) -> BoxFuture<'static, Result<pb::DeleteContainerResponse, ApiError>> {
        let api = self.clone();
        Box::pin(async move {
            api.unary(
                req,
                |c, r| async move { c.water().delete_container(r).await },
            )
            .await
        })
    }
    fn reorder(
        &self,
        req: pb::ReorderContainersRequest,
    ) -> BoxFuture<'static, Result<pb::ReorderContainersResponse, ApiError>> {
        let api = self.clone();
        Box::pin(async move {
            api.unary(
                req,
                |c, r| async move { c.water().reorder_containers(r).await },
            )
            .await
        })
    }
}

/// What a [`flush`] did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FlushReport {
    /// Writes the server took.
    pub sent: usize,
    /// Writes it refused for good, with its words (shown once).
    pub refused: Vec<String>,
    /// A write was refused as changed on another device (STALE_VERSION): the editor shows the new state.
    pub stale: bool,
    /// The queue stopped here: no network, a server hiccup, a server without containers.
    pub stopped: Option<ApiError>,
    /// The new id of every container created by this flush (client id → id).
    pub created: Vec<(String, i64)>,
}

/// A write that cannot go through as it is: dropped with the server's words. Everything else waits.
fn refused_for_good(e: &ApiError) -> bool {
    matches!(
        e.code,
        Code::InvalidArgument
            | Code::NotFound
            | Code::AlreadyExists
            | Code::OutOfRange
            | Code::PermissionDenied
    ) || (e.code == Code::ResourceExhausted && e.has_reason(pb::Reason::Limit))
        || (e.code == Code::FailedPrecondition && e.has_reason(pb::Reason::StaleVersion))
}

/// `UploadPhoto` of a container photo file (`origin`: camera or gallery).
pub fn upload_request(
    path: &Path,
    origin: pb::DraftOrigin,
) -> std::io::Result<pb::UploadPhotoRequest> {
    let data = std::fs::read(path)?;
    Ok(pb::UploadPhotoRequest {
        client_photo_id: uuid::Uuid::new_v4().to_string(),
        mime: crate::photos::sniff_mime(&data).to_string(),
        data: data.into(),
        taken_at: None,
        width: 0,
        height: 0,
        origin: origin as i32,
        hint: PHOTO_HINT as i32,
        labels: String::new(),
    })
}

fn photo_key(p: &PhotoRef) -> String {
    match p {
        PhotoRef::Key(k) => k.clone(),
        _ => String::new(),
    }
}

/// The request of a queued write whose photo (if any) is uploaded; None when it names a container not created
/// yet (a create queued before it failed for good) or no container at all.
/// The list and seq of a write's answer, and the id of a container it created.
type Sent = BoxFuture<'static, Result<(Vec<pb::WaterContainer>, i64, Option<i64>), ApiError>>;

fn send_op(remote: &dyn Remote, op: &Op) -> Option<Sent> {
    match op {
        Op::Create { client_id, fields } => {
            let req = pb::CreateContainerRequest {
                client_container_id: client_id.clone(),
                name: fields.name.clone().unwrap_or_default(),
                volume_ml: fields.volume_ml.unwrap_or_default(),
                kind: fields.kind.unwrap_or_default().to_pb(),
                photo_key: fields.photo.as_ref().map(photo_key).unwrap_or_default(),
                crop: fields.crop.map(Crop::to_pb),
                features: fields.features.clone().unwrap_or_default(),
                make_default: fields.is_default.unwrap_or(false),
            };
            let f = remote.create(req);
            Some(Box::pin(async move {
                let r = f.await?;
                Ok((r.containers, r.seq, r.container.map(|c| c.id)))
            }))
        }
        Op::Update {
            target: Ref::Id(id),
            fields,
            expected_seq,
        } => {
            let req = pb::UpdateContainerRequest {
                container_id: *id,
                name: fields.name.clone(),
                volume_ml: fields.volume_ml,
                kind: fields.kind.map(Kind::to_pb),
                photo_key: fields.photo.as_ref().map(photo_key),
                crop: match &fields.photo {
                    Some(PhotoRef::None) => None,
                    _ => fields.crop.map(Crop::to_pb),
                },
                features: fields.features.clone(),
                is_default: fields.is_default,
                expected_seq: *expected_seq,
            };
            let f = remote.update(req);
            Some(Box::pin(async move {
                let r = f.await?;
                Ok((r.containers, r.seq, None))
            }))
        }
        Op::Delete {
            target: Ref::Id(id),
        } => {
            let f = remote.delete(pb::DeleteContainerRequest { container_id: *id });
            Some(Box::pin(async move {
                let r = f.await?;
                Ok((r.containers, r.seq, None))
            }))
        }
        Op::Reorder { order } => {
            let ids: Vec<i64> = order
                .iter()
                .filter_map(|r| match r {
                    Ref::Id(id) => Some(*id),
                    Ref::Client(_) => None,
                })
                .collect();
            if ids.is_empty() {
                return None;
            }
            let f = remote.reorder(pb::ReorderContainersRequest { container_ids: ids });
            Some(Box::pin(async move {
                let r = f.await?;
                Ok((r.containers, r.seq, None))
            }))
        }
        Op::Update { .. } | Op::Delete { .. } => None,
    }
}

/// Sends the queue in order: the photo files first, then each write; every answer's list replaces the cached
/// one. Stops at the first write that has to wait (offline, a hiccup) and leaves it and the rest queued.
pub async fn flush(remote: &dyn Remote, store: &Store, now_ms: i64) -> FlushReport {
    let mut report = FlushReport::default();
    loop {
        let state: ContainerState = store.load();
        let Some(q) = state.outbox.first().cloned() else {
            break;
        };
        // The photo of the write goes first.
        let local = match &q.op {
            Op::Create { fields, .. } | Op::Update { fields, .. } => match &fields.photo {
                Some(PhotoRef::Local(p)) => Some(p.clone()),
                _ => None,
            },
            _ => None,
        };
        if let Some(path) = local {
            let req = match upload_request(&path, pb::DraftOrigin::Camera) {
                Ok(r) => Some(r),
                Err(e) => {
                    // The file is gone: the write goes without its photo.
                    log::warn!("containers: the photo of a queued write is unreadable: {e}");
                    None
                }
            };
            let key = match req {
                Some(req) => match remote.upload(req).await {
                    Ok(k) => k,
                    Err(e) if refused_for_good(&e) => {
                        log::warn!(
                            "containers: the photo was refused ({:?}): sent without it",
                            e.code
                        );
                        String::new()
                    }
                    Err(e) => {
                        report.stopped = Some(e);
                        break;
                    }
                },
                None => String::new(),
            };
            let _ = store.update::<ContainerState, _>(|s| {
                if key.is_empty() {
                    for q in &mut s.outbox {
                        if let Some(p) = q.op.photo_mut()
                            && matches!(p, PhotoRef::Local(l) if *l == path)
                        {
                            *p = PhotoRef::None;
                        }
                    }
                } else {
                    s.uploaded(&path, &key);
                }
            });
            let _ = std::fs::remove_file(&path);
            continue;
        }
        let Some(call) = send_op(remote, &q.op) else {
            let _ = store.update::<ContainerState, _>(|s| {
                if s.outbox.first() == Some(&q) {
                    s.outbox.remove(0);
                }
            });
            continue;
        };
        match call.await {
            Ok((list, seq, new_id)) => {
                report.sent += 1;
                let _ = store.update::<ContainerState, _>(|s| {
                    if s.outbox.first() == Some(&q) {
                        s.outbox.remove(0);
                    }
                    if let (Op::Create { client_id, .. }, Some(id)) = (&q.op, new_id) {
                        s.resolved(client_id, id);
                        report.created.push((client_id.clone(), id));
                    }
                    let before = s.touched(&q.op);
                    s.set_list(&list, seq, now_ms);
                    s.rebase(&before);
                });
            }
            Err(e) if refused_for_good(&e) => {
                report.stale |= e.has_reason(pb::Reason::StaleVersion);
                report.refused.push(e.message.clone());
                let _ = store.update::<ContainerState, _>(|s| {
                    if s.outbox.first() == Some(&q) {
                        s.outbox.remove(0);
                    }
                });
            }
            Err(e) => {
                // A server hiccup that keeps coming back for this write ends it; offline never counts.
                let counted =
                    !e.is_offline() && e.code != Code::Unimplemented && !e.is_unauthenticated();
                let gave_up = store
                    .update::<ContainerState, _>(|s| {
                        let Some(first) = s.outbox.first_mut() else {
                            return false;
                        };
                        if *first != q {
                            return false;
                        }
                        if counted {
                            first.attempts += 1;
                        }
                        first.last_error = e.message.clone();
                        if first.attempts >= MAX_ATTEMPTS {
                            s.outbox.remove(0);
                            return true;
                        }
                        false
                    })
                    .unwrap_or(false);
                if gave_up {
                    report.refused.push(e.message.clone());
                    continue;
                }
                report.stopped = Some(e);
                break;
            }
        }
    }
    report
}

/// `ListContainers` after the cached seq: the list when it changed. The queue is flushed first by the caller.
pub async fn refresh(remote: &dyn Remote, store: &Store, now_ms: i64) -> Result<bool, ApiError> {
    let state: ContainerState = store.load();
    let r = remote
        .list(pb::ListContainersRequest {
            after_seq: if state.loaded { state.seq } else { 0 },
            include_deleted: false,
        })
        .await?;
    if r.unchanged && state.loaded {
        return Ok(false);
    }
    let _ = store.update::<ContainerState, _>(|s| s.set_list(&r.containers, r.seq, now_ms));
    Ok(true)
}

/// What the device's worker of containers is asked to do, in order.
#[derive(Clone, Debug, PartialEq)]
pub enum Job {
    /// The screens' write number `n`: queued in the file, then sent.
    Write(u64, Op),
    /// Send what is queued (the network is back, the app came to the foreground).
    Flush,
    /// Send what is queued, then read the list again when it changed (S31 or the list opened).
    Refresh,
}

/// What a batch of [`Job`]s left behind.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outcome {
    /// The file as it is now: the screens show its [`ContainerState::view`].
    pub state: ContainerState,
    /// The newest write number now in the file (0 = none in this batch).
    pub persisted: u64,
    pub report: FlushReport,
    /// The list could not be read (its error, unless the queue already stopped on one).
    pub error: Option<ApiError>,
}

/// Runs a batch of jobs: the writes go into the file first (in order), then one flush, then one read of the list
/// when a job asked for it and the queue went through.
pub async fn run(remote: &dyn Remote, store: &Store, jobs: Vec<Job>, now_ms: i64) -> Outcome {
    let mut out = Outcome::default();
    let (mut flush_it, mut read) = (false, false);
    for j in jobs {
        match j {
            Job::Write(n, op) => {
                let files = store
                    .update::<ContainerState, _>(|s| s.enqueue(op))
                    .unwrap_or_else(|e| {
                        log::warn!("containers: the queue was not written: {e}");
                        vec![]
                    });
                for f in files {
                    let _ = std::fs::remove_file(f);
                }
                out.persisted = out.persisted.max(n);
                flush_it = true;
            }
            Job::Flush => flush_it = true,
            Job::Refresh => {
                flush_it = true;
                read = true;
            }
        }
    }
    if flush_it {
        out.report = flush(remote, store, now_ms).await;
    }
    if read
        && out.report.stopped.is_none()
        && let Err(e) = refresh(remote, store, now_ms).await
    {
        out.error = Some(e);
    }
    out.state = store.load();
    sweep_photos(store, &out.state);
    out
}

/// Photos the editor kept for a container that was never saved (closed, retaken): a day later they go, unless a
/// queued write still carries them.
fn sweep_photos(store: &Store, state: &ContainerState) {
    let Ok(dir) = std::fs::read_dir(photo_dir(store)) else {
        return;
    };
    let keep = state.local_files();
    let day = std::time::Duration::from_secs(24 * 3600);
    for e in dir.flatten() {
        let path = e.path();
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > day);
        if old && !keep.contains(&path) {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests;
