# ADR-0005. Свои ёмкости для воды: бутылка по фото, кнопка в одно касание, ИИ узнаёт её на снимках

**Статус:** принято · 2026-12-29 (просьба владельца). Сервер реализован (данные, RPC, ИИ, черновики, бот;
`water_containers = true`, `apiRevision = 3`), приложение — следующий шаг (§10.5). Отступления реализации от
первоначального текста отмечены «**Реализация:**».
**Дополняет:** [ADR-0001](ADR-0001-app.md) (черновики, A11 автопоиск фото), [ADR-0003](ADR-0003-i18n.md) (каждая новая
строка — ru и en), [ADR-0004](ADR-0004-instant-edits.md) (патчи черновика, `set_water_ml`).
**Контракт:** `proto/hvatit/v1/activity.proto` (WaterService), `common.proto`, `capture.proto`, `account.proto`
(изменения перечислены в §9; `buf lint` и `buf breaking` против прежней версии — чисто, Go сгенерирован `make proto`).

## Контекст

1. Вода сейчас — это мл без происхождения: кнопки «+250 / +330 / +500 мл» на «Сегодня» (S17), в «Что добавим?» (S19) и
   на «Воде» (S31), лист с шагом 10 мл, `/water 300` и кнопки в боте, `log_water` агента в боте («бутылка ≈ 500»), вода
   приёма пищи (`Meal.water_ml`, чай и суп) и импорт из Здоровья. Название записи приложение придумывает по объёму
   (`manual_title`: 401–750 мл — «Бутылка»).
2. У человека свои ёмкости: зелёная бутылка на 750 мл, стакан на 300, кружка на 350. Нажимать «+500» за бутылку на
   750 — неправда в дневнике; набирать 750 листом — долго.
3. Фото бутылки сегодня либо проходит как «еда» (метка Vision `drink`), и ИИ делает 0-ккал «приём пищи» с
   `water_ml`, либо уходит в «Не еда». В приложении агент воду не записывает вовсе («это делается на экране «Вода»»).
4. Владелец: сфотографировал ёмкость — ИИ сказал, что это, сколько в ней мл, дал короткое имя («Зелёная бутылка») и
   приметы; ёмкость запомнилась (с фото, имя и объём правятся, порядок, удаление, одна по умолчанию). На «Воде» и в «+»
   — кнопки его ёмкостей (целиком в одно касание, половина и другая доля рядом). ИИ узнаёт их на фото (бутылка на
   снимке → черновик воды 750 мл вместо еды, или вода вдобавок к еде) и в тексте («выпил бутылку» → его бутылка по
   умолчанию).

## Решения

| # | Решение |
|---|---|
| W1 | **Ёмкость** — строка `water_containers` человека: имя, объём, вид, фото (ключ `uploads`) с рамкой обрезки, приметы для ИИ, порядок, «по умолчанию», мягкое удаление, свой `change_seq` для нескольких устройств. Не больше 30 живых |
| W2 | **Из фото — в два шага.** `AnalyzeContainerPhoto(photo_key)` — синхронный вызов vision (согласие на ИИ, квота ИИ, ≤ 45 с), ничего не хранит, возвращает предложение. Приложение заполняет им редактор, человек правит и сохраняет `CreateContainer` (идемпотентно по `client_container_id`). Без согласия или при ошибке ИИ ёмкость создаётся руками |
| W3 | Все записи ёмкостей отвечают **всем списком и `seq`**: устройство просто заменяет кэш. `ListContainers(after_seq)` — `unchanged`, если ничего не менялось. Стрима нет: список перечитывается при открытии «Воды», при возврате приложения на экран и после ответа на любую запись |
| W4 | **Вода из ёмкости** — та же запись `water_entries` со ссылкой `container_id` и долей `fraction`. `AddWater.ml` остаётся главным (что человек видел на кнопке; старый сервер пишет только его), `container_id`/`fraction` — подпись. Чужая или удалённая ёмкость — вода пишется без ссылки, касание не теряется |
| W5 | **Агент знает ёмкости** из контекста хода (текстовый блок: id, имя, объём, вид, приметы, «по умолчанию»; ≤ 20 штук), vision получает имена и приметы в своём промпте, а для спорных случаев — инструмент `match_container` с эталонными фото (≤ 2 вызова за ход, ≤ 3 кандидата) |
| W6 | **Черновик воды** — обычный READY-черновик: `Draft.water` (ёмкость, доля, мл, `water_only`) и параллельно `proposal.water_ml`. Только вода (`water_only`) — предложение из одной позиции «Вода · Зелёная бутылка», 0 ккал, граммы = мл: старые приложения показывают и подтверждают его как приём, а сервер при подтверждении пишет **только воду** (без приёма пищи). Вода к еде — приём + вода приёма со ссылкой на ёмкость |
| W7 | Новая операция патча `set_water {container_id, fraction, ml}` — кнопки «Половина · 375 мл», «Синий стакан · 300 мл», «Две бутылки» применяются мгновенно (ADR-0004) |
| W8 | **Текст:** в приложении «выпил бутылку» → `propose_water_entry` → черновик воды из ёмкости по умолчанию (уверенный — подтвердится сам, если включено). В боте `log_water` получает `container_id` + `fraction` и пишет сразу, как раньше; у `/water` — кнопки первых трёх ёмкостей |
| W9 | **Автопоиск в галерее в v1 не расширяется:** наружу уходит только то, что классификатор и так зовёт едой (сюда уже входят напитки: `drink`, `soda`, `juice`, `tea_drink`, …). Отдельный вид `drink` (бутылки и стаканы без еды) — v1.1, только у тех, у кого есть ёмкость с фото, после замеров на реальных снимках (§7). В proto уже есть `PHOTO_HINT_DRINK` |
| W10 | Совместимость в обе стороны (§8): все новые поля необязательны, старые RPC не меняют смысла; новое приложение узнаёт ёмкости по `GetServerInfoResponse.water_containers` и без них показывает нынешнюю «Воду» |

## 1. Модель данных

### 1.1 Таблица (`internal/store/postgres/schema_app.go`, только идемпотентные `IF NOT EXISTS`)

```sql
CREATE SEQUENCE IF NOT EXISTS hz_container_seq;
CREATE TABLE IF NOT EXISTS water_containers (
    id                  BIGSERIAL PRIMARY KEY,
    tg_user_id          BIGINT NOT NULL REFERENCES users(tg_user_id) ON DELETE CASCADE,
    client_container_id TEXT NOT NULL,
    name                TEXT NOT NULL,                      -- 1..40 рун после trim
    volume_ml           INT NOT NULL CHECK (volume_ml BETWEEN 30 AND 5000),
    kind                TEXT NOT NULL DEFAULT 'other',      -- bottle|glass|mug|cup|can|flask|jug|other
    photo_key           TEXT,                               -- uploads.object_key; NULL = без фото
    crop                JSONB,                              -- {"x":…,"y":…,"w":…,"h":…}, доли 0..1; NULL = всё фото
    features            TEXT NOT NULL DEFAULT '',           -- ≤ 400 рун
    sort                INT NOT NULL DEFAULT 0,
    is_default          BOOLEAN NOT NULL DEFAULT FALSE,
    change_seq          BIGINT NOT NULL DEFAULT 0,
    created_at          TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at          TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    deleted_at          TIMESTAMPTZ,
    UNIQUE (tg_user_id, client_container_id)
);
CREATE INDEX IF NOT EXISTS idx_containers_user ON water_containers (tg_user_id, sort, id) WHERE deleted_at IS NULL;
CREATE UNIQUE INDEX IF NOT EXISTS ux_container_default ON water_containers (tg_user_id)
    WHERE is_default AND deleted_at IS NULL;
-- триггер: BEFORE INSERT OR UPDATE → change_seq := nextval('hz_container_seq'), updated_at := NOW()

ALTER TABLE water_entries ADD COLUMN IF NOT EXISTS container_id BIGINT REFERENCES water_containers(id) ON DELETE SET NULL;
ALTER TABLE water_entries ADD COLUMN IF NOT EXISTS fraction NUMERIC(5,3);  -- NULL = не сказано
ALTER TABLE meal_drafts   ADD COLUMN IF NOT EXISTS water_ids JSONB NOT NULL DEFAULT '[]'::jsonb;
```

**Реализация:** отдельной колонки `meal_drafts.water` нет — вода предложения лежит в самом предложении
(`entry`, `domain.MealEntry.Water`, §4.1): так её несут мгновенные правки, снимок отмены (`undo`) и повторы хода без
отдельного кода. Объём — до **5000 мл** (кувшин или канистра на 5 л — тоже ёмкость; это и верхняя граница `AddWater`).

- Своя последовательность, не `hz_sync_seq`: ёмкости не входят в ленту Здоровья (`ListChanges`), и ей незачем видеть
  их номера. `ListContainers.seq` = `MAX(change_seq)` по всем строкам человека, удалённые включительно (мягкое
  удаление само поднимает номер). Строки не удаляются физически, кроме удаления аккаунта (каскад), так что максимум не
  уменьшается.
- Запись воды берёт имя ёмкости соединением при чтении (`LEFT JOIN water_containers`), а не копией: переименование
  видно и в старых записях; у удалённой ёмкости имя остаётся.
- Фото — обычная загрузка (`UploadPhoto`, `hint = CONTAINER`, `origin` CAMERA/GALLERY): владение проверяет то же
  `PhotoKeyOwned`, миниатюры — тот же `GetPhoto` (новое поле `crop`, §5.3). `CreateContainer`/`UpdateContainer`
  принимают только ключ загрузки этого же человека (`INVALID_ARGUMENT` иначе).
- Перенос из Telegram (`accounts.go`, слияние): `UPDATE water_containers SET tg_user_id = $2 WHERE tg_user_id = $1`
  после строки «uploads»; перед ним «container default collisions»: если по умолчанию есть с обеих сторон, у
  переносимой стороны флаг снимается; `client_container_id` с обеих сторон — UUID, столкновение снимается так же, как у
  загрузок (`client_container_id = client_container_id || '-moved'`). Удаление аккаунта: каскад + строка в списке
  таблиц `DeleteAccount` (`accounts.go`, рядом с `uploads`) ради отчёта.

### 1.2 Правила

| Поле | Правило |
|---|---|
| `name` | trim, 1..40 рун; не обязано быть уникальным, но ИИ предлагает имя, которого у человека ещё нет |
| `volume_ml` | 30..5000 |
| `features` | ≤ 400 рун, trim; пусто можно (тогда ИИ узнаёт только по имени, виду и эталонному фото) |
| `crop` | `0 ≤ x, y`; `0 < w, h`; `x + w ≤ 1`, `y + h ≤ 1`; всё нули = всё фото; иначе `INVALID_ARGUMENT` |
| `is_default` | у первой ёмкости человека ставится сам; `make_default` / `is_default = true` снимает флаг у прежней в той же транзакции; удалённая по умолчанию передаёт флаг первой оставшейся по `sort, id`; `is_default = false` у текущей оставляет человека без ёмкости по умолчанию (тогда «бутылка» без имени — по виду или вопрос, §3.3) |
| `sort` | новая — в конец (`MAX(sort) + 1`); `ReorderContainers` переписывает `sort = 0..N-1` |
| лимит | 30 живых: `RESOURCE_EXHAUSTED` + `REASON_LIMIT` «Ёмкостей уже 30 — удалите ненужную» / «You already have 30 containers — delete one you don't use» |
| `expected_seq` | `UpdateContainer` с ненулевым и не совпавшим — `FAILED_PRECONDITION` + `STALE_VERSION` |
| доля | `fraction` 0.05..5 (1 — целая, 0.5 — половина, 2 — две); `ml` = `round(volume_ml × fraction)` до 1 мл, затем в 10..5000 |

## 2. RPC (`WaterService`, `internal/rpc/water.go` + новый `internal/rpc/containers.go`)

| RPC | Что делает | Ошибки |
|---|---|---|
| `ListContainers(after_seq, include_deleted)` | живые по `sort, id`, затем удалённые (по запросу); `unchanged = true` и пустой список, если `after_seq == seq` | — |
| `AnalyzeContainerPhoto(photo_key)` | vision по фото (§3.1); `ContainerSuggestion`. В базу не пишет ничего; предложение и его время — в журнал сервера (диагностика узнавания) | `beginAI`: согласие (`CONSENT_REQUIRED`); `spendAI` + `inlineAI` (как чек и рецепт); чужой ключ — `NOT_FOUND`; хранилище фото недоступно — `UNAVAILABLE` + `STORAGE_UNAVAILABLE`; ИИ не ответил — `UNAVAILABLE` «ИИ не ответил — заполните сами или попробуйте ещё раз» / «The AI didn't answer — fill it in yourself or try again» |
| `CreateContainer(...)` | вставка; повтор `client_container_id` → `duplicate = true` и текущее состояние | лимит, правила §1.2 |
| `UpdateContainer(container_id, optional поля, expected_seq)` | меняет только заданные поля; `photo_key = ""` убирает фото и рамку | `NOT_FOUND` (чужая или удалённая), `STALE_VERSION`, правила |
| `DeleteContainer(container_id)` | `deleted_at = NOW()`, флаг по умолчанию переходит дальше; фото, рамка и приметы стираются (имя остаётся старым записям); повтор — тот же ответ | чужая — `NOT_FOUND` |
| `ReorderContainers(container_ids)` | названные — первыми в этом порядке, остальные следом в прежнем | неизвестный id, повтор id — `INVALID_ARGUMENT` |
| `AddWater(ml, …, container_id, fraction)` | как раньше; ссылка ставится, если ёмкость своя и живая. Доля вне 0.05..5 (30 мл из бутылки на 750) отбрасывается — вода и ссылка остаются (ёмкость — только подпись, W4). Без внешнего id идемпотентности нет (как раньше: кнопка = запись) | как раньше |

**Фото удалённой или заменённой ёмкости** (реализация): после `DeleteContainer` и `UpdateContainer` с новым
`photo_key` сервер отпускает прежнее фото (`Store.ReleaseContainerPhoto`): если на ключ больше не ссылается ничто —
ни одна ёмкость, приём, чек, черновик или ветка, — уходит строка `uploads` человека, а когда загрузок этого ключа не
осталось ни у кого, и объект в хранилище (лучшее усилие, ошибка — в журнал). Фото, общее с приёмом (та же загрузка по
`sha256`), остаётся. Слияние аккаунтов этого не меняет: перенесённая ёмкость может указывать на ключ, чья строка
`uploads` снята как столкновение, — миниатюра тогда без размеров, объект живёт до удаления аккаунта.

Записи ёмкостей не требуют согласия на ИИ: это данные человека, как его вес. Квота ИИ тратится только на
`AnalyzeContainerPhoto`. `GetWater`, `DeleteWater`, `UndoLastWater`, `ListChanges` отдают новые поля `WaterEntry`
(`container_id`, `container_name`, `fraction`) — `scanWater` читает их соединением.

`GetServerInfoResponse.water_containers = true` и `apiRevision = 3` (`internal/rpc/authsvc.go`) — в том же изменении,
что и реализация, не раньше.

## 3. ИИ

### 3.1 Разбор фото ёмкости (`internal/agent/containers.go`, `Nutritionist.AnalyzeContainer`)

Один вызов `Vision.Describe` с фото (как его отдаёт `photos.Load`) и промптом на языке человека (`i18n.From(ctx)`),
ответ — JSON (тот же разбор `completeJSON`, что у чеков):

```json
{"is_container": true, "kind": "bottle", "name": "Зелёная бутылка", "volume_ml": 750,
 "volume_confidence": "high", "volume_basis": "на дне выбито 750 ml",
 "features": "матовая тёмно-зелёная сталь, бамбуковая крышка с петлёй, наклейка с котом сбоку",
 "crop": {"x": 0.31, "y": 0.08, "w": 0.36, "h": 0.86}, "note": "", "same_as": 0}
```

Промпт требует: одна ёмкость (несколько — самая крупная по центру, `note` говорит какая); объём — сперва напечатанный
или выбитый (high), затем узнанная модель (medium), иначе на глаз по пропорциям и предметам рядом (low); имя — цвет +
вид, 2–3 слова, не из списка уже имеющихся имён (список передаётся); приметы — то, что отличает её от похожих (цвет,
материал, форма, крышка, рисунок, вмятины, надписи), без объёма и без «бутылка для воды»; `same_as` — id ёмкости
человека, если на фото, похоже, она (имена и приметы передаются; без эталонных фото — это лишь подсказка, приложение
спрашивает). `is_container = false` для всего, из чего не пьют. Сервер проверяет числа (§1.2): объём вне 30..5000 →
0, рамка вне границ → пусто, имя длиннее 40 → обрезка по слову. Таймаут 45 с. Ход не сохраняется в сессиях агента.

### 3.2 Ёмкости в ходе агента (`ProcessInput.Containers`, `buildUserContent`)

**Реализация:** `diary` передаёт ёмкости сам (и `ContainerPhoto` — эталон, обрезанный до 512 px, для
`match_container`); у бота `ProcessInput.Containers = nil`, и `Process` читает их из базы сам. Правила работы с
ёмкостями стоят в этом блоке сообщения, а не в системном промпте: промпт бота не меняется, а у кого ёмкостей нет, тот
ничего нового не видит.

`diary` (черновики приложения) и бот кладут в `ProcessInput` живые ёмкости человека: по умолчанию первой, потом по
`sort`, не больше 20, приметы обрезаны до 300 рун. Блок в сообщении пользователя (только если ёмкости есть):

```
Ёмкости человека (вода из них — в норму воды):
- #12 «Зелёная бутылка», 750 мл, бутылка, по умолчанию; приметы: матовая тёмно-зелёная сталь, бамбуковая крышка…; есть эталонное фото
- #13 «Синий стакан», 300 мл, стакан; приметы: …
```

Правила в промпте (общая часть, ru; англ. ход получает ту же часть через `langInstruction` как сейчас):

- «выпил бутылку / стакан / кружку» без имени — ёмкость по умолчанию того же вида, иначе единственная этого вида; не
  нашлось — обычные объёмы (стакан ≈ 250, кружка ≈ 300, бутылка ≈ 500) и вопрос с вариантами-ёмкостями.
  **Реализация:** ёмкость другого вида не подставляется никогда: «выпил стакан», когда есть только бутылка на 750, —
  250 мл, а не бутылка (бот пишет `log_water` сразу, без подтверждения). Так же выбирает и `fake.go`.
- «полбутылки», «две бутылки», «треть стакана» → `fraction` 0.5 / 2 / 0.33.
- Ёмкость на фото — вода (или напиток) из неё: только вода → `propose_water_entry`; вода к еде → `propose_meal_entry`
  с `water_container_id` и `water_fraction`; калорийный напиток в своей кружке → обычный приём, а объём кружки — мерка
  для граммов («латте в кружке 350 мл»), `water_ml` по прежним правилам.
- Видна ли выпитая часть, по фото не понять: по умолчанию целая (`fraction = 1`), если ёмкость не явно полупустая;
  кнопки «Половина · 375 мл», «Две · 1,5 л» и, если похожа на другую ёмкость, «Это «Синий стакан» · 300 мл».
  Автоматически найденное фото (`DRAFT_ORIGIN_AUTO`) никогда не `confident` (без самоподтверждения: фото бутылки ещё не
  значит, что её выпили); снятое в приложении — `confident` при уверенном узнавании.

### 3.3 Инструменты (`internal/agent/tools.go`)

| Инструмент | Где | Вход | Что делает |
|---|---|---|---|
| `analyze_images` (есть) | везде | — | к промпту vision после `visionPolicy` добавляется «Ёмкости человека: …» (имена, приметы, без id) и просьба назвать совпадение и уровень наполнения |
| `match_container` (новый) | ход с фото и хотя бы одной ёмкостью с фото | `image_id`, `container_ids` (1..3) | один вызов vision: фото хода + эталонные фото кандидатов (рамка, 512 px) → по каждому `yes / no / unsure` и наполненность. ≤ 2 вызова за ход (третий — ошибка инструмента «уже сравнивал дважды») |
| `propose_water_entry` (новый) | приложение (`draftOnly`) | `container_id?`, `fraction?`, `ml?`, `drunk_at?`, `confidence`, `refinements[]` (патчи `set_water`, ADR-0004 E2), `question?` | готовит черновик «только вода»; без `container_id` нужен `ml` 10..5000. Сервер считает мл, проверяет ёмкость (чужая/удалённая → ошибка инструмента со списком своих) |
| `propose_meal_entry` (есть) | приложение | + `water_container_id?`, `water_fraction?` | вода приёма из ёмкости: `water_ml = round(volume × fraction)`, `Draft.water` без `water_only` |
| `log_water` (есть) | бот | + `container_id?`, `fraction?`; `ml` необязателен при ёмкости | пишет сразу (бот без черновиков), ответ — итог дня и имя ёмкости |

Схемы новых полей — с описаниями на русском, как у прочих; разбор допускает старую форму (`ml` без ёмкости).
`toolAllowed`: `propose_water_entry` — только `ChannelApp`; `log_water` — по-прежнему не в `draftOnly`.

## 4. Черновики (`internal/diary`)

### 4.1 Хранение и выдача

**Реализация:** `domain.MealEntry.Water *MealWater` (внутри `meal_drafts.entry`, мл — это `WaterML` самого
предложения), `postgres.Draft.WaterIDs []int64` (`meal_drafts.water_ids`):

```go
type MealWater struct {
    ContainerID int64   `json:"container_id,omitempty"`
    Name        string  `json:"name,omitempty"`     // имя на момент хода; при выдаче — текущее, если ёмкость жива
    Fraction    float64 `json:"fraction,omitempty"`
    WaterOnly   bool    `json:"water_only,omitempty"`
}
```

- `normalize` держит инвариант: `Entry.WaterML == Water.ML`; у `water_only` — ровно одна позиция `{key "i1", name
  "Вода · <имя>" (en «Water · <name>»; без ёмкости «Вода» / «Water»), grams = ML, 0 ккал, source MODEL}`, описание —
  «Вода · Зелёная бутылка · 750 мл».
- `draftToProto` отдаёт `Draft.water` и `water_ids`; `proposal` как обычно (старые приложения).
- Повтор хода (`AmendDraft`, ответ на вопрос) видит черновик воды в `draftSnapshot` строкой `water: #12 «Зелёная
  бутылка» × 0.5 = 375 мл (только вода)`.

### 4.2 Патч `set_water` (`internal/domain/patch.go`, `internal/diary/patch.go`)

`domain.PatchOp{Op: "pour", ContainerID, Fraction, WaterML, Text}`. **Реализация:** `domain.ApplyPatch` не получает
словаря объёмов: мл доли считает тот, кто знает ёмкости, до применения — сервер для правок приложения
(`diary.resolvePours`: объём и имя из базы, чужая или удалённая ёмкость — `INVALID_ARGUMENT` «Этой ёмкости больше
нет — выбери другую» / «That container is gone — pick another one»), агент для кнопок ИИ (`resolvePours` в
`agent/patches.go`: хранимый патч уже несёт `ml`). Поэтому сервер и Rust (`hz-core::patch`) применяют один и тот
же патч одинаково, а золотые векторы (`internal/domain/testdata/patches.json`) проверяют `set_water` с `ml` и без
него (`bounds`). `Text` — имя ёмкости, которое ставит сервер (в proto его нет). Семантика:

| Вход | Результат |
|---|---|
| `ml > 0` | `water_ml = ml`; `Water = {container_id, fraction = 0 или как дано, ml}` |
| `ml = 0`, `container_id > 0`, `fraction` 0.05..5 | `ml = round(volume × fraction)` в 10..5000 |
| `container_id` чужой или удалённый | `bounds` (кнопка становится «словесной», ADR-0004 E2) |
| `water_only` | ещё и `items[0].grams = ml`; для черновика с едой позиции не трогаются |
| черновик без `Draft.water` | создаёт его (`water_only = false`): «а ещё выпил бутылку» к обеду одной кнопкой |

`set_water_ml` у черновика с `Draft.water` обнуляет `fraction` и (у `water_only`) меняет граммы позиции.

**Правки руками у `water_only`** (реализация, `domain.waterEdit` и `hz-core::patch::apply_draft`, золотые векторы
`water-only: …`): единственная позиция черновика — вода, и правки старого приложения (оно рисует её обычной позицией
со всеми кнопками) не теряются молча:

| Операция | Результат |
|---|---|
| `set_grams` позиции воды, `scale` её или всего | количество воды (10..5000 мл, иначе `bounds`); доля масштабируется или сбрасывается; имя позиции — воды |
| `set_item` позиции воды без энергии (0 ккал и БЖУ) | то же: граммы — мл воды, имя остаётся «Вода · …» |
| `set_item` позиции воды с энергией («Сок», 112 ккал) | это была не вода: позиция — написанная, воды нет (`Draft.water` пропадает) |
| `add_item` («печенье») | черновик становится приёмом: позиция воды уходит, вода остаётся водой приёма (из ёмкости) |
| `remove_item` позиции воды | `last_item`, как у любой единственной позиции |

Выйдя из `water_only`, черновик получает название по позициям («Печенье»), если патч не задал своё. Rust
(`hz-core::patch`) применяет `set_water` только с `ml` (доля без объёма у себя не считается: приложение само
подставляет `ml` из своего списка ёмкостей, когда собирает патч); золотые тесты Go/Rust дополняются.

### 4.3 Подтверждение (`diary.save`)

- `water_only`: `tx.AddWaterEntry(user, ml, eaten_at, source 'manual', container_id, fraction, meal_id NULL)`; ни
  приёма, ни ветки (thread) — ветка черновика пишется в `meal_drafts.thread` и остаётся там. `meal_ids = []`,
  `water_ids = [id]`. `ConfirmDraftResponse.day` — день записи, `.water` — запись.
- Вода к еде из ёмкости: как сейчас `AddWaterAt(..., mealID)` + `container_id`/`fraction`; при делении на дни
  (`SplitMeal`) ссылка остаётся на каждой части, доля делится.
- Самоподтверждение (`DraftAutoConfirmCandidates`) — без изменений: решает `confident`.
- Отказ (`RejectDraft`) — как у еды; «Не еда» для черновика воды называется «Не пил» (§6.5).
- Старое приложение, подтвердившее черновик воды, получает пустой `meals` — оно и сейчас это переносит: перечитывает
  день (`load_today`), а уборка фото галереи (`photos/cleanup.rs`) пропускает черновики с пустым `meal_ids`.

## 5. Бот (`internal/bot`)

1. Текст и голос идут к агенту, как сейчас; `ProcessInput.Containers` — те же ёмкости (человек с Telegram и
   приложением — одна запись `users`). «выпил бутылку» → `log_water(container_id = по умолчанию)` → «➕ 750 мл ·
   Зелёная бутылка записал.» (строка бота, только ru, как весь бот).
2. `/water`: под статусом — до трёх первых ёмкостей одной строкой кнопок `«Зелёная бутылка · 750»` (`water:c:<id>`),
   и `«½»` у первой (`water:c:<id>:0.5`); дальше нынешние +250 / +330 / +500 и «Убрать последний». Без ёмкостей
   клавиатура прежняя. Колбэк проверяет, что ёмкость своя и жива; иначе «Ёмкости больше нет» и обновлённая клавиатура.
3. Новые ёмкости бот не создаёт (фото в боте по-прежнему еда): создание — в приложении. Список в боте — только кнопки.

## 6. Интерфейс (DESIGN.md обновляется в том же изменении)

Новые иконки Lucide в `icons.rs`: `milk` (бутылка, кувшин), `coffee` (кружка), `cup-soda` (стакан с крышкой, банка,
термос), `grip-vertical` (перетаскивание); `glass-water` уже есть (стакан). Вид без фото рисуется иконкой вида в
круге `water_tint`. Миниатюра ёмкости: `GetPhoto(key, max_edge 160, crop)`, круг, кэш как у §9.21.

### 6.1 S31 · Вода (`screens/water/water.rs`)

Между карточкой итога и кнопками — блок «Мои ёмкости» (только при `water_containers` сервера):

- Сетка плиток в 2 колонки (gap 8; от ×1,2 текста — одна колонка). Плитка — кнопка вида Water (§9.1) высотой 64,
  радиус 14, отступы 0 8 0 10: миниатюра 40, `BODY_M` `water_ink` имя в одну строку с многоточием, `CAPTION` `ink2`
  «750 мл»; справа отдельная цель 44 × 44 «½» (`LABEL` `water_ink` на `surface` с 1,5 px `water` внутренней рамкой,
  радиус 12). Касание плитки — `AddWater(ml = volume, container_id, fraction 1)`, тост «+750 мл · Зелёная бутылка ·
  Убрать» (как сейчас: undo = `UndoLastWater`); «½» — то же с 0,5. Долгое нажатие — лист «Сколько выпил» (S44).
  a11y: «Добавить Зелёная бутылка, 750 мл»; «½» — «Половину: 375 мл»; действие доступности «Другая доля».
- Последняя плитка — «Ёмкость» с иконкой `camera` (Secondary, §9.1) → редактор S43 (новая). Без ёмкостей вместо сетки —
  одна карточка `water_tint` (§9.19): `camera` + `BODY_M` «Сфотографируй свою бутылку или стакан» + `CAPTION`
  «Запомню объём и буду узнавать её на фото» + Tint S «Добавить ёмкость».
- Нынешние «+250 · +330 · +500 мл · ✎» остаются под сеткой (стакан без ёмкости).
- Строки «Сегодня выпито»: у записи с ёмкостью — миниатюра 28 вместо иконки, заголовок — имя ёмкости (`container_name`),
  к подписи добавляется доля: «13:05 · половина» / «13:05 · half»; без доли — как сейчас.

### 6.2 S42 · Ёмкости — `/settings/containers` (из S32 и из «…» в заголовке S31)

Верхняя панель «‹ Настройки» · «Ёмкости»; группа (§9.5) строк 56: миниатюра 44, имя `BODY`, `CAPTION` `ink3` «750 мл ·
по умолчанию» (или «750 мл»), справа `grip-vertical` 20 `ink3` (перетаскивание долгим нажатием; a11y-действия «Выше» /
«Ниже», каждое — `ReorderContainers`) и `chevron-right` → S43. Под группой Secondary M «Добавить ёмкость» (`plus`) и
`CAPTION` «По умолчанию — та, что я беру, когда пишешь «выпил бутылку». Порядок — как на экране «Вода».». Пусто — пустое
состояние (§9.19) с тарелкой и `milk`: «Ёмкостей пока нет» / «Сфотографируй бутылку, стакан или кружку — запомню объём».
Лимит: при 30 кнопка неактивна с подписью «Не больше 30».

S32 · Настройки: в группе «фото и черновики» после «Подтверждать уверенные сами» строка `milk` «Ёмкости для воды» /
«3 · по умолчанию Зелёная бутылка» (пусто: «сфотографируй свою бутылку») → S42.

### 6.3 S43 · Ёмкость — лист (новая и правка)

Лист §9.10, заголовок `H2` «Новая ёмкость» / имя ёмкости.

1. **Фото** 180 высотой, радиус 16, `ObjectFit::Cover` по рамке; без фото — блок `subtle` с двумя Secondary M
   «Сфотографировать» (`camera`, системная камера) и «Из галереи» (`images`, `photos.pick(max 1)`); с фото — плавающие
   44 `surface` кнопки «Переснять» (`camera`) и «Убрать фото» (`trash`, только в правке). Загрузка — `UploadPhoto(hint
   CONTAINER)`, затем, если есть согласие на ИИ, `AnalyzeContainerPhoto`.
2. **Пока ИИ смотрит:** поля — скелетоны (§9.19), над ними строка `loader-circle` + `CAPTION` «Смотрю на ёмкость…».
   Ответ заполняет пустые поля и поля, которые человек не трогал (тронутые не перезаписываются). `is_container = false`
   — баннер `warn_tint` «Не вижу тут бутылку или стакан: <note>» + «Переснять». `same_as_container_id` — баннер
   `water_tint` «Похоже, это «Зелёная бутылка» · Открыть её» (переход в правку той ёмкости с новым фото).
   Ошибка ИИ — `bad_tint` «ИИ не ответил — заполни сам или попробуй ещё раз · Повторить».
3. **Поля** (§9.8): «Название» (40 знаков); «Объём» — числовое поле с единицей «мл» и чипы 250 / 330 / 500 / 750 / 1000
   (§9.6, ответные чипы); под полем тег уверенности (§9.6) с основанием: «по этикетке» (HIGH), «известная модель»
   (MEDIUM), «на глаз» (LOW) + `CAPTION` `volume_basis`; «Приметы» — многострочное поле (3 строки) с подсказкой
   `CAPTION` «По ним я узнаю её на фото: цвет, крышка, рисунок». Переключатель (§9.7) «По умолчанию» / «для «выпил
   бутылку»».
4. Без согласия на ИИ — сверху баннер `warn_tint` «ИИ не видит фото · Согласиться» (как в S19); фото сохраняется, поля
   руками. Сервер без ёмкостей — экрана нет.
5. Кнопки: Primary L «Сохранить» (`CreateContainer` / `UpdateContainer(expected_seq)`; занятость — §9.1 busy);
   в правке последним — Danger text «Удалить ёмкость» → диалог (§9.10) «Удалить «Зелёная бутылка»? Записи воды
   останутся.» → тост «Удалил ёмкость · Вернуть»; `DeleteContainer` уходит через 6 с, если не нажали «Вернуть» (как удаление
   приёма в S21: восстановления в API нет).
   `STALE_VERSION` — тост «Ёмкость поменяли на другом устройстве — показываю новую» и перечитанные поля.
   **Реализация:** записи уходят очередью (`hz-core::containers`, офлайн тоже); свои же записи этого устройства
   поднимают `change_seq` и других строк (новая «по умолчанию» снимает флаг прежней, порядок переписывает все), поэтому
   после каждого прошедшего вызова очередь переносит `expected_seq` следующих правок тех строк, которые этот вызов
   менял, на их новый номер (`ContainerState::rebase`). Правка версии, которую поменяло другое устройство, остаётся
   устаревшей и отклоняется.

### 6.4 S44 · Сколько выпил — лист над S31 / S19

`H2` имя ёмкости + миниатюра 40; чипы долей (§9.6, ответные, одна строка с переносом): «¼», «⅓», «½», «¾», «целая»,
«две»; под ними степпер (§9.7) в мл, шаг 10, предзаполнен по выбранной доле (правка мл снимает выбор чипа, доля
считается как ml / volume, вне 0.05..5 — без доли, мл пишутся всё равно); `CAPTION` «из 750 мл»; Primary L «Добавить · 375 мл» → `AddWater(ml, container_id,
fraction)`; Tertiary «Изменить ёмкость» → S43.

### 6.5 S19 «Что добавим?», S17 «Сегодня», черновик

- **S19:** строка «Вода» получает перед кнопками до трёх ёмкостей (по умолчанию первой) кнопками Water S с миниатюрой
  24 и объёмом «750» (имя — в a11y и в тосте); долгое нажатие — S44. Остальное (+250 / +330 / +500) — вторая строка.
- **S17:** кнопка карточки воды (§9.17) — ёмкость по умолчанию «+750 мл» с миниатюрой 20, если она есть; иначе «+250 мл».
- **Черновик воды** (§9.12, вариант `water_only`): вместо полоски фото и «тарелки» — заголовок `glass-water` +
  `H3` «Зелёная бутылка · 750 мл», тег `water` «вода», миниатюра ёмкости 44 рядом с фото снимка; уточнения — чипы
  патчей (`set_water`); Primary S «Записать воду · 750 мл», Tertiary «Не пил» (`RejectDraft(OTHER)`). У черновика еды с
  водой из ёмкости в списке позиций — строка `glass-water` «Зелёная бутылка · 750 мл · в воду» (не позиция; правка —
  S44 над черновиком, патч `set_water`).
  **Реализация (галерея S14b):** карточка `water_only` — `glass-water` + `H3` «Зелёная бутылка · 750 мл» (без ёмкости
  «Вода · 750 мл»), тег `water` «вода» вместо уверенности, без позиций и ккал; чипы `set_water`; «Записать воду ·
  750 мл» и «Не пил» (`RejectDraft(OTHER)`, тост «Убрал черновик»). Приложение читает `Draft.water` и применяет правки
  тем же `apply_draft`, что и сервер (§4.2). **Отложено:** миниатюра ёмкости 44 рядом с фото снимка и строка «… · в
  воду» у черновика еды с водой из ёмкости — у такого черновика вода пока видна только в итогах, как `water_ml`.
- **Строки ввода** (ADR-0003, `t!`/`tf!`, ru + en): «Мои ёмкости» / «My containers», «Ёмкость» / «Container», «Новая
  ёмкость» / «New container», «Ёмкости для воды» / «Water containers», «Смотрю на ёмкость…» / «Looking at the
  container…», «По умолчанию» / «Default», «для «выпил бутылку»» / «for “drank a bottle”», «Приметы» / «Features»,
  «По ним я узнаю её на фото: цвет, крышка, рисунок» / «I'll recognise it in photos by these: colour, lid, print», «по
  этикетке» / «from the label», «известная модель» / «known model», «на глаз» / «by eye», «Сколько выпил» / «How
  much», «целая» / «full», «две» / «two», «половина» / «half», «Половину: {ml}» / «Half: {ml}», «Другая доля» / «Other
  amount», «Записать воду · {ml}» / «Log water · {ml}», «Не пил» / «Didn't drink», «Удалить ёмкость» / «Delete
  container», «Удалить «{name}»? Записи воды останутся.» / «Delete “{name}”? Logged water stays.», «Удалил ёмкость» /
  «Container deleted», «Ёмкостей пока нет» / «No containers yet», «Сфотографируй свою бутылку или стакан» / «Take a
  photo of your bottle or glass», «Запомню объём и буду узнавать её на фото» / «I'll remember its volume and recognise
  it in photos», «Не вижу тут бутылку или стакан» / «I don't see a bottle or a glass here», «Похоже, это «{name}»» /
  «Looks like “{name}”», «Открыть её» / «Open it», «Не больше 30» / «At most 30», «Ёмкость поменяли на другом
  устройстве — показываю новую» / «The container was changed on another device — showing the new one»; серверные
  (`i18n.T`): сообщения лимита, ИИ и проверки полей (§1.2, §2), имя позиции «Вода · …» / «Water · …».

## 7. Автопоиск фото (`hz-core/src/photos.rs`, `PhotoClassifier.swift`, `FoodRules.kt`)

**v1 — без изменений на телефоне.** Наружу уходит только то, что уже уходит: еда, чеки, весы. Напитки iOS и сейчас
считает едой (`drink`, `soda`, `juice`, `tea_drink`, `coffee`, …; Android — `juice`, `cola`, `coffee`, `cup` ≥ 0,75),
и такие черновики теперь получают ёмкости в контексте (§3.2): стакан воды из «Синего стакана» станет водой, а не «Не
едой». Ничего нового не загружается без согласия и не мимо классификатора.

**v1.1 — вид `drink`, после замеров.** Только при трёх условиях: автопоиск включён (как сейчас), согласие на ИИ дано,
у человека есть хотя бы одна ёмкость **с фото** (сервер отдаёт это в `Me`/кэше списка; без ёмкостей правило выключено).
Правило: метки ёмкостей без еды (iOS: кандидаты `bottle`, `water_bottle`, `drinking_glass`, `mug`, `cup` — точные
имена и порог ≥ 0,5 подбираются `tools/classify` на реальных снимках ёмкостей и на выборке «не еды», где бутылка стоит
на столе) и никакой метки еды; Android — `Bottle` ≥ 0,8. Группировка как у весов (снимки ≤ 2 мин), подсказка
`PHOTO_HINT_DRINK`; сервер ставит ход с подсказкой «напиток или ёмкость; не еда — `report_not_food`», черновики
никогда не `confident`. Цель замера: ≤ 1 ложного черновика в неделю у владельца. Без замера правило не включается.

Фото ёмкости (S43) — ручной путь (камера, пикер), как ручные фото еды; в группы автопоиска не попадает и уборкой
галереи не удаляется (у него нет черновика).

## 8. Совместимость

| Кто с кем | Что происходит |
|---|---|
| Старое приложение, новый сервер | Ёмкостей не видит. `AddWater` как был. Черновик воды выглядит приёмом из одной позиции «Вода · Зелёная бутылка» 750 г 0 ккал с водой 750 мл; «Подтвердить» пишет воду (не приём) — приложение перечитывает день и видит воду; уборка фото пропускает (пустой `meal_ids`). Правки его граммов — это мл воды, добавленная позиция делает черновик приёмом с этой водой (§4.2). **Кнопки-патчи `set_water`:** старое приложение (prost) выбросило бы неизвестный вариант `oneof`, получило пустую операцию и отказало бы в кнопке целиком («Так не получится»), а `ApplyRefinement` не зовёт. Поэтому новое приложение называет свою ревизию в метаданных каждого вызова (`hz-api: 3`, `hz-core::API_REVISION`), и приложению без неё (или ниже 3) сервер отдаёт операцию кнопки как `set_water_ml` того же количества (`rpc.knowsPours`). Её старое приложение применяет у себя, а по `id` кнопки сервер применяет сохранённый патч целиком — с ёмкостью и долей. `WaterEntry` с новыми полями — без изменений в показе (название по объёму) |
| Новое приложение, старый сервер | `GetServerInfoResponse.water_containers = false` (поля нет) — блок ёмкостей, S42–S44 и строка в настройках скрыты; `ListContainers` и прочие не зовутся (а позванные отвечают `UNIMPLEMENTED` — то же поведение). `AddWater` всегда несёт `ml`; `GetPhotoRequest.crop` старый сервер игнорирует (миниатюра — всё фото) |
| Бот | Меняется только на сервере, клиента нет |
| Здоровье | Вода из ёмкостей — обычные записи `water_entries` с тем же `hz_sync_seq`; HealthKit / Health Connect получают мл, как раньше |

## 9. Изменения proto (сделаны в этом изменении; Go сгенерирован `make proto`, Rust собирает при сборке)

`activity.proto`, `WaterService`:

```proto
rpc ListContainers(ListContainersRequest) returns (ListContainersResponse);
rpc AnalyzeContainerPhoto(AnalyzeContainerPhotoRequest) returns (AnalyzeContainerPhotoResponse);
rpc CreateContainer(CreateContainerRequest) returns (CreateContainerResponse);
rpc UpdateContainer(UpdateContainerRequest) returns (UpdateContainerResponse);
rpc DeleteContainer(DeleteContainerRequest) returns (DeleteContainerResponse);
rpc ReorderContainers(ReorderContainersRequest) returns (ReorderContainersResponse);

message AddWaterRequest { …; int64 container_id = 5; double fraction = 6; }
enum ContainerKind { UNSPECIFIED = 0; BOTTLE = 1; GLASS = 2; MUG = 3; CUP = 4; CAN = 5; FLASK = 6; JUG = 7; OTHER = 8; } // CONTAINER_KIND_*
message WaterContainer { int64 id = 1; string name = 2; int32 volume_ml = 3; ContainerKind kind = 4; Photo photo = 5;
  NormRect crop = 6; string features = 7; bool is_default = 8; int32 sort = 9; int64 change_seq = 10;
  Timestamp created_at = 11; Timestamp updated_at = 12; bool deleted = 13; }
message ListContainersRequest { int64 after_seq = 1; bool include_deleted = 2; }
message ListContainersResponse { repeated WaterContainer containers = 1; int64 seq = 2; bool unchanged = 3; }
message AnalyzeContainerPhotoRequest { string photo_key = 1; }
message ContainerSuggestion { bool is_container = 1; string name = 2; int32 volume_ml = 3; ContainerKind kind = 4;
  string features = 5; NormRect crop = 6; Confidence volume_confidence = 7; string volume_basis = 8; string note = 9;
  int64 same_as_container_id = 10; }
message AnalyzeContainerPhotoResponse { ContainerSuggestion suggestion = 1; }
message CreateContainerRequest { string client_container_id = 1; string name = 2; int32 volume_ml = 3; ContainerKind kind = 4;
  string photo_key = 5; NormRect crop = 6; string features = 7; bool make_default = 8; }
message CreateContainerResponse { WaterContainer container = 1; bool duplicate = 2; repeated WaterContainer containers = 3; int64 seq = 4; }
message UpdateContainerRequest { int64 container_id = 1; optional string name = 2; optional int32 volume_ml = 3;
  optional ContainerKind kind = 4; optional string photo_key = 5; NormRect crop = 6; optional string features = 7;
  optional bool is_default = 8; int64 expected_seq = 9; }
message UpdateContainerResponse { WaterContainer container = 1; repeated WaterContainer containers = 2; int64 seq = 3; }
message DeleteContainerRequest { int64 container_id = 1; }
message DeleteContainerResponse { repeated WaterContainer containers = 1; int64 seq = 2; }
message ReorderContainersRequest { repeated int64 container_ids = 1; }
message ReorderContainersResponse { repeated WaterContainer containers = 1; int64 seq = 2; }
```

`common.proto`: `WaterEntry` + `int64 container_id = 7; string container_name = 8; double fraction = 9;`; новое
`message NormRect { float x = 1; float y = 2; float w = 3; float h = 4; }`.

`capture.proto`: `PhotoHint` + `PHOTO_HINT_DRINK = 4`, `PHOTO_HINT_CONTAINER = 5`; `PatchOp.op` + `WaterPour set_water = 10`;
`message WaterPour { int64 container_id = 1; double fraction = 2; int32 ml = 3; }`;
`message DraftWater { int64 container_id = 1; string container_name = 2; double fraction = 3; int32 ml = 4; bool water_only = 5; }`;
`Draft` + `DraftWater water = 29; repeated int64 water_ids = 30;`; `GetPhotoRequest` + `NormRect crop = 3;`;
`ConfirmDraftResponse` + `repeated WaterEntry water = 4;`; `ConfirmDraftResult` + `repeated int64 water_ids = 5;`.

`account.proto`: `GetServerInfoResponse` + `bool water_containers = 14;`.

Правки ради сборки клиента, без нового поведения: `hz-core::patch` принимает `set_water` с `ml` (доля без `ml` —
`Bounds`), `MIN_POUR_ML = 10`; литералы `AddWaterRequest`, `GetPhotoRequest`, `ConfirmDraftResult` получили новые
поля пустыми (`hz-ui/src/live/{day,inbox,photos}.rs`, `hz-core/src/testing.rs`). Сервер реализует всё
это и выставляет `water_containers = true` и `apiRevision = 3` (§2).

## 10. Разделение работы

1. **Сервер, данные и RPC:** схема §1.1, `postgres/containers.go` (CRUD, сортировка, по умолчанию, слияние,
   удаление аккаунта), `scanWater` с соединением, `AddWater` со ссылкой, `rpc/containers.go`, `GetPhoto.crop`
   (`photos.Get`: обрезка до масштаба, ключ кэша `key@edge#crop`; рамка округляется до сетки 1/1000 и при хранении, и
   при выдаче, так что ключ кэша — ровно та рамка, по которой резали), `water_containers` + `apiRevision = 3`. Тесты с
   Postgres (`make test-db`): лимит, идемпотентность, по умолчанию, `STALE_VERSION`, слияние.
2. **ИИ:** `AnalyzeContainer` (§3.1) + тест разбора JSON и границ; ёмкости в `ProcessInput` и промпте; `match_container`,
   `propose_water_entry`, новые поля `propose_meal_entry` и `log_water`; `fake.go` (самостоятельные серверы без ИИ):
   «бутылк»/«стакан» в тексте + ёмкость по умолчанию → черновик воды.
3. **Черновики:** `DraftWater` в хранении/выдаче, `set_water` в `domain.ApplyPatch` (+ золотые тесты с Rust),
   `save` для `water_only`, `ConfirmDraftResponse.water`.
4. **Бот:** `log_water` с ёмкостью, клавиатура `/water`, колбэки `water:c:`.
5. **Приложение:** `hz-core` — кэш списка (`storage.rs`, файл состояния `containers`), вызовы; `hz-ui` — S31 блок,
   S42, S43, S44, S19, S17, вариант черновика, строки записей; иконки; DESIGN.md (§9.17, §10 S31, S19, S32, новые
   S42–S44); тесты моделей (доли, имена записей, ru + en).
6. **v1.1:** замеры `tools/classify`, вид `drink` (§7).

## Открытые вопросы

- Нужна ли ёмкости «своя» жидкость (кружка — всегда чай, 2 ккал + вода)? Пока нет: ёмкость — только вода; калорийное в
  своей кружке остаётся приёмом пищи, кружка даёт объём.
- Отмена удаления ёмкости: задержка вызова на 6 с (как у приёма) или `RestoreContainer`. Предложено первое.
- Показывать ли ёмкость в истории воды за прошлые дни (S24) — да, теми же строками, когда S24 получит список воды.
