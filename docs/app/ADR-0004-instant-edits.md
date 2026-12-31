# ADR-0004. Мгновенные правки черновика, ручное редактирование, фото вручную к соседнему черновику

**Статус:** принято · 2026-12-28 (владелец, отзывы TestFlight).
**Дополняет:** [ADR-0001](ADR-0001-app.md) («Черновик: один ход»), [ADR-0003](ADR-0003-i18n.md) (каждая новая строка — ru и en).
**Контракт:** `proto/hvatit/v1/capture.proto`, `common.proto`, `diary.proto` (изменения перечислены в §8; `buf breaking`
против прежней версии — чисто).

## Контекст

1. Кнопки уточнений под черновиком («Со сметаной +50 г», «Порция 300 г») и варианты ответа на вопрос ИИ («Все 8
   (~790 ккал)», «4 штуки») сейчас запускают ИИ заново: `ApplyRefinement` / `AnswerDraftQuestion` → `requeue` → полный
   прогон агента, 20–60 с и деньги, ради поправки, которую модель могла посчитать сразу. Владелец: каждая кнопка
   должна уже нести свою поправку, нажатие — применять её мгновенно (детерминированно на сервере, оптимистично в
   приложении); поправка словами по-прежнему идёт к ИИ.
2. Править руками почти нельзя: у черновика лист «Граммы» (S22) отправляет ИИ фразу «Сметана — 50 г, а не 30 г»,
   удалить позицию — тоже фраза; переименовать, ввести ккал/БЖУ, добавить продукт, сменить время — нельзя вовсе.
   У сохранённого приёма есть `DiaryService.UpdateMeal(items)`, но нет поиска продуктов.
3. Фото, снятые/выбранные/присланные вручную (камера, галерея, «Поделиться»), всегда делают новый черновик, даже если
   это добавка к обеду, который уже лежит черновиком (или уже записан). Автосканер умеет `AddPhotosToDraft` в пределах
   25 мин — ручной путь нет.

Реальные данные (прод, 30 дней): уточнения почти всегда — масса/доля («Съел треть упаковки (~91 г)», «Порция
больше, 450 г», «Half a bag, 50 g»), удаление («Без бекона», «Без сливочного соуса»), добавка («Cherry tomatoes too,
120 g»), замена («Растительное молоко», «Golden milk instead of juice»); варианты вопроса — доля целого или выбор
продукта. Всё это выражается пятью операциями над позициями.

## Решения

| # | Решение |
|---|---|
| E1 | **Патч** (`DraftPatch`) — упорядоченный список операций над предложением черновика: `set_grams`, `scale`, `set_item`, `remove_item`, `add_item`, `set_water_ml`, `set_eaten_at`, `set_description`, `set_confidence`. Позиции адресуются стабильным ключом `MealItem.key` («i1», «i2», …), не индексом. Итоги всегда пересчитываются из позиций |
| E2 | Модель считает патч **вместе с предложением**: `propose_meal_entry.refinements[]` и `question_options[]` становятся объектами «подпись + операции» (индексы позиций того же вызова). Сервер переводит индексы в ключи, проверяет каждый патч пробным применением; негодный патч молча становится прежней «словесной» кнопкой (ИИ) |
| E3 | Нажатие кнопки с патчем = детерминированное применение на сервере, без ИИ: новый `ApplyDraftPatch(patch_id)`, а также **старые** `ApplyRefinement(index)` / `AnswerDraftQuestion(option)`, если у выбранной кнопки есть патч (старые приложения ускоряются сами). Ответ — READY, version + 1 |
| E4 | Ручная правка = патч, собранный приложением (`ApplyDraftPatch(patch)`), тем же движком и с теми же проверками. Приложение применяет патч у себя тем же алгоритмом (оптимистично, `hz-core::patch`), сервер — источник истины. Общие золотые тесты Go/Rust |
| E5 | Идемпотентность — `client_op_id` (UUID на действие): повтор после потерянного ответа возвращает текущий черновик (`duplicate`). Версия — как у `ConfirmDraft`: `version` обязана совпасть (`STALE_VERSION`). Один уровень отмены: `UndoDraftPatch`, пока черновик не менялся иначе (`Draft.can_undo`) |
| E6 | Сохранённый приём правится как раньше через `UpdateMeal(items, eaten_at, description)`; новое — общий лист позиции (S22) и добавление продукта из `DiaryService.SearchFoods` (история человека → покупки из чеков → Open Food Facts) |
| E7 | Фото вручную с `join_nearby` присоединяются к открытому черновику того же приёма (±45 мин по времени съёмки) или, если такого нет, к записанному приёму того времени — как EDIT-черновик. Присоединённый черновик перепроверяется ИИ (новые фото — новая информация). Человек видит, к чему присоединилось (тост «Добавил к обеду · 13:05 — Отдельно»), и может отделить (`DetachDraftPhotos`) |
| E8 | Бот не меняется: он берёт из результата агента только подписи (`ProcessResult.Refinements`) и по-прежнему зовёт ИИ. Схема инструмента общая; новые поля необязательны, строка вместо объекта принимается |
| E9 | Совместимость в обе стороны (§7): все новые поля proto необязательны, старые RPC сохраняют смысл; новое приложение со старым сервером откатывается на нынешнее поведение по `UNIMPLEMENTED` / пустым спискам |

## 1. Модель данных патча

### 1.1 Ключи позиций

- `domain.MealItem.Key string \`json:"key,omitempty"\`` и `MealItem.key` (proto, поле 5).
- `domain.EnsureItemKeys(*MealEntry)`: позициям без ключа даёт «i<N>», где N — следующий свободный номер (у
  предложения без ключей это просто «i1..iN» по порядку — детерминированно, так что ключи старых черновиков
  совпадают при каждом чтении). Зовут: `diary.normalize` (новое предложение), применение патча (до и после `add_item`),
  выдача черновика (`draftToProto`). Ключ не переиспользуется внутри черновика: у предложения есть «высшая отметка»
  `MealEntry.NextKey` (proto `Meal.next_item_key`, только у предложения черновика), её держит `ApplyPatch`: новый ключ
  = max(отметка, max(номер) + 1), так что после удаления «i3» новая позиция станет «i4», а сохранённый патч кнопки,
  назвавший «i3», перестанет подходить, а не попадёт в новую позицию. Приложение применяет патчи к присланному `Meal`
  с той же отметкой.
- В сохранённый приём ключи попадают вместе с items JSON — безвредно; `MealItemFromProto` ключ игнорирует,
  `UpdateMeal` их не требует.

### 1.2 Патч (Go, `internal/domain/patch.go` — пакет без зависимостей, его читают `postgres`, `diary`, `rpc`)

```go
type Patch struct {
	ID    string    `json:"id,omitempty"`    // "r0".."r2", "q0".."q3"; "" — патч приложения
	Label string    `json:"label,omitempty"` // текст кнопки на языке человека
	Ops   []PatchOp `json:"ops"`
}

type PatchOp struct {
	Op         string     `json:"op"` // set_grams | scale | set_item | remove | add | water | eaten_at | description | confidence
	Key        string     `json:"key,omitempty"`
	Keys       []string   `json:"keys,omitempty"`   // scale: пусто = все позиции на момент операции
	Grams      float64    `json:"grams,omitempty"`
	Factor     float64    `json:"factor,omitempty"`
	Item       *MealItem  `json:"item,omitempty"`   // set_item, add
	WaterML    int        `json:"water_ml,omitempty"`
	EatenAt    time.Time  `json:"eaten_at,omitempty"`
	Text       string     `json:"text,omitempty"`   // description
	Confidence Confidence `json:"confidence,omitempty"`
}

// ApplyPatch применяет операции по порядку к копии e и возвращает результат с пересчитанными итогами.
// Чистая функция: никаких часов, БД, языка. Ошибка — ErrPatch с кодом (unknown_key, no_mass, bounds,
// last_item, too_many_items, empty) для логов; человеку — общий текст (§3.6).
func ApplyPatch(e MealEntry, p Patch) (MealEntry, error)
```

Семантика операций (одинакова в Go и Rust, §4.2):

| Операция | Действие | Ограничения |
|---|---|---|
| `set_grams {key, grams}` | `f = grams / item.grams`; ккал, Б, Ж, У, Кл умножаются на `f`; `grams` = новое | позиция есть; `item.grams > 0` (иначе `no_mass`); `0 < grams ≤ 5000` |
| `scale {keys, factor}` | масса и все числа позиций ×`factor`; `keys` пусто — все текущие позиции | `0.1 ≤ factor ≤ 5`; все ключи есть; числа после умножения в границах `set_item` (иначе `bounds`; так же у `set_grams`) |
| `set_item {key, item}` | позиция заменяется `item` целиком (имя, масса, числа, источник; UNSPECIFIED → USER), ключ остаётся | границы как у `UpdateMeal` (`mealItemsFromProto`: имя 1..120 рун, граммы ≤ 5000, ккал ≤ 10000, Б/Ж/У ≤ 1000, Кл ≤ 500, не отрицательные, не NaN) |
| `remove {key}` | позиция удаляется | последнюю удалить нельзя (`last_item`) — для этого «Не еда»/«Удалить черновик» |
| `add {item}` | позиция в конец, новый ключ; источник UNSPECIFIED → USER | те же границы; всего позиций ≤ 50 |
| `water {water_ml}` | `entry.WaterML` | 0..5000 |
| `eaten_at {eaten_at}` | `entry.EatenAt` | границы `checkEatenAt` проверяет `diary` до вызова |
| `description {text}` | `entry.Description` | 1..300 рун после trim |
| `confidence` | `entry.Confidence` | high/medium/low |

Округление (обязательно одинаковое в обоих языках): после `set_grams`/`scale` каждое число позиции и масса =
`round1(x) = math.Round(x*10)/10` (Rust `(x*10.0).round()/10.0` — оба «от нуля» на половине); `set_grams` берёт
граммы как даны, тоже через `round1`. Итоги — `SumTotals` (сумма без округления). Источник позиции: операции
приложения — USER; `set_grams` из патча модели — USER (массу выбрал человек); `add`/`set_item` из патча модели —
MODEL. Пустой патч (нет операций) допустим только как вариант-по-умолчанию вопроса.

### 1.3 Хранение (`meal_drafts`, `schema_app.go`, только `ADD COLUMN IF NOT EXISTS`)

| Колонка | Тип | Что |
|---|---|---|
| `refinement_patches` | `JSONB NOT NULL DEFAULT '[]'` | `[]domain.Patch`, параллельно `refinements` (та же длина; у кнопки без патча `ops` пусто и `id` "") |
| `question.option_patches` | внутри `question` JSONB | `DraftQuestion.OptionPatches []domain.Patch`, параллельно `options` |
| `undo` | `JSONB` (NULL) | снимок для `UndoDraftPatch` (§3.4) |
| `last_op_id` | `TEXT NOT NULL DEFAULT ''` | `client_op_id` последней мгновенной правки (идемпотентность) |
| `joins` | `JSONB NOT NULL DEFAULT '[]'` | `[]DraftJoin{ClientGroupID, Keys, Origin, At}` (§5) |

Новая таблица — алиасы групп, присоединённых к чужому черновику (чтобы повтор `SubmitPhotoGroup` с тем же
`client_group_id` вернул тот же черновик):

```sql
CREATE TABLE IF NOT EXISTS meal_draft_groups (
	tg_user_id      BIGINT NOT NULL REFERENCES users(tg_user_id) ON DELETE CASCADE,
	client_group_id TEXT NOT NULL,
	draft_id        BIGINT NOT NULL REFERENCES meal_drafts(id) ON DELETE CASCADE,
	joined_at       TIMESTAMPTZ NOT NULL DEFAULT NOW(),
	PRIMARY KEY (tg_user_id, client_group_id)
)
```

`postgres.Draft` получает `RefinementPatches []domain.Patch`, `Undo *DraftUndo`, `LastOpID string`,
`Joins []DraftJoin`; `scanDraft`, `encodeDraft`, `draftCols`, `DraftInsert` и `UPDATE` в `DraftMutate` — с ними.
`DraftByClientGroup` ищет сначала свою колонку, затем `meal_draft_groups`. `DraftTx` получает `InsertDraft`
(для `DetachDraftPhotos`, без дневных лимитов) и `SetGroupAlias(userID, cgid, draftID)` (upsert).

## 2. Как модель делает патчи

### 2.1 Схема `propose_meal_entry` (internal/agent/tools.go)

`SaveMealInput.Refinements` и `QuestionOptions` меняют тип на `[]PatchInput` (в JSON — массив объектов). У
`PatchInput` свой `UnmarshalJSON`: строка → `{label: строка}` без операций (старые ответы модели, бот, модели, которые
поленились), объект — как есть.

```go
type PatchInput struct {
	Label        string         `json:"label"`                    // ≤ 40 рун (варианты вопроса ≤ 48)
	ScaleAll     float64        `json:"scale_all,omitempty"`      // множитель всего приёма («Двойная порция» = 2)
	ReplaceItems []ItemAtInput  `json:"replace_items,omitempty"`  // {item, name, grams, kcal, protein_g, fat_g, carbs_g, fiber_g}
	SetGrams     []ItemGramsIn  `json:"set_grams,omitempty"`      // {item, grams}
	ScaleItems   []ItemFactorIn `json:"scale_items,omitempty"`    // {item, factor}
	RemoveItems  []int          `json:"remove_items,omitempty"`   // индексы
	AddItems     []SaveMealItem `json:"add_items,omitempty"`      // как items, КБЖУ на указанную массу
	WaterML      *int           `json:"water_ml,omitempty"`
	Confidence   string         `json:"confidence,omitempty"`     // уверенность ПОСЛЕ этой поправки
}
```

`item` — индекс в `items` этого же вызова (с 0). Порядок операций при переводе: `scale_all` → `replace_items` →
`set_grams` → `scale_items` → `remove_items` → `add_items` → `water_ml` → `confidence`. Индекс может встречаться
не более одного раза среди replace/set_grams/scale_items/remove.

Описание инструмента и аддендум приложения (`appAddendum`, только канал приложения — промпт бота не трогаем)
получают правило (дословно по-русски в коде, пример ниже — суть):

> Каждое уточнение в `refinements` и каждый вариант в `question_options` — это готовая поправка, которую приложение
> применит без тебя. Кроме `label` укажи, что именно меняется: `set_grams` (масса позиции, КБЖУ пересчитаются по ней),
> `scale_all`/`scale_items`, `remove_items`, `add_items` (с КБЖУ на массу), `replace_items` (другой продукт),
> `water_ml`, и `confidence` — уверенность после поправки. В `label` пиши итог с цифрами: «Со сметаной +50 г»,
> «Порция 300 г», «Все 8 (~790 ккал)». Первый вариант вопроса — тот, из которого посчитан черновик: операций у него
> нет (можно только `confidence`). Пример: `{"label": "4 штуки (~395 ккал)", "scale_items": [{"item": 0, "factor": 0.5}],
> "confidence": "high"}`.

Агент возвращает `ProcessResult.Refinements []string` (подписи, как раньше — их читает бот) и новое
`ProcessResult.RefinementPatches []agent.Patch` (параллельно); `agent.Question` получает `OptionPatches []agent.Patch`.
`agent.Patch` — индексная форма (`Label`, `Ops` с `Item int`), ключей агент не знает. Ответ инструмента получает поле
`warnings []string` («refinement 2: item 5 is out of range — this chip will ask you again»): модель видит, но ошибки
нет, чтобы не провоцировать повторный вызов.

### 2.2 Проверка и лимиты (diary, при `normalize`, после `EnsureItemKeys`)

- Уточнений ≤ 3, вариантов ≤ 4 (как сейчас); операций в патче ≤ 6; `add_items` ≤ 3 в патче.
- Индексы → ключи «i<k+1>»; индекс вне диапазона → патч негоден.
- Добавляемая/заменяющая позиция модели: границы §1.2, плюс правдоподобие: `kcal ≤ 9.5·grams + 5`,
  `protein+fat+carbs ≤ 1.05·grams + 1`. Расхождение `kcal` с `4Б + 4У + 9Ж + 2Кл` больше чем на max(30, 25 %) — только
  `slog.Warn` (алкоголь, полиолы), не отказ.
- Пробное `ApplyPatch` к предложению должно пройти; результат должен отличаться от предложения (позиции, вода или
  уверенность), кроме варианта по умолчанию.
- Вариант по умолчанию (индекс 0 при наличии предложения, `default_option = 0`): операции, кроме `confidence`,
  отбрасываются.
- Негодный патч не роняет черновик: кнопка остаётся с подписью и `id` "" (нажатие — ИИ, как сегодня), строка в лог
  (`draft_id`, номер, код ошибки).
- Предложения EDIT-черновиков (`update_meal_entry`) патчей не получают (уточнений там нет и сейчас); ручные правки
  EDIT-черновиков разрешены.
- `diary/fake.go` (HZ_FAKE_AGENT) выдаёт патчи: «Порция больше» = `scale_all 1.5`, «Без соуса» = `remove` позиции
  соуса; вопрос фейка — с вариантами-патчами. На них стоят e2e.

## 3. Применение на сервере (`internal/diary/patch.go`)

### 3.1 Вход

```go
// PatchRef: ровно одно из ID (сохранённый патч "r<i>"/"q<i>") и Custom (патч приложения).
func (s *Service) ApplyPatch(ctx context.Context, userID, draftID int64, version int, opID string, ref PatchRef) (View, bool /*duplicate*/, error)
func (s *Service) UndoPatch(ctx context.Context, userID, draftID int64, version int, opID string) (View, error)
```

Под `mutate` (строковая блокировка, version + 1, NOTIFY — как всё остальное):

1. `opID != "" && d.LastOpID == opID` → `ErrDraftUnchanged`, вернуть как есть, `duplicate = true` (до проверки версии:
   ответ потерялся, версия уже ушла вперёд).
2. `d.Version != version` → `KindStale` (`STALE_VERSION`).
3. Статус: `READY` с предложением — любой патч. `NEEDS_ANSWER`, `NOT_FOOD`, `FAILED` без предложения — только патч
   приложения из одних `add` (+ `description`/`eaten_at`/`confidence`): «заполнить руками»; описание по умолчанию —
   имена позиций через запятую, уверенность по умолчанию medium, источник приёма — TEXT (PHOTO, если есть фото).
   `QUEUED`/`PROCESSING` → `msgBusy`; `CONFIRMED`/`REJECTED`/`RECEIPT` → как `stateError`.
4. `set_eaten_at` проверяется `checkEatenAt`.
5. Снимок для отмены (§3.4), затем `domain.ApplyPatch` → `d.Entry`.
6. Последствия:
   - патч уточнения `r<i>`: кнопка `i` уходит из `refinements` и `refinement_patches`; остальные остаются (их ключи
     проверяются при выдаче, §3.5) и сдвигаются на её место вместе с id: id = «r» + новое место (приложение называет
     кнопку id, который выдача дала на её месте; `storedPatch` берёт патч на месте и сверяет id);
   - заполнение пустого черновика руками снимает и его вопрос, и слова ИИ (приложение так же); отмена возвращает их
     (`DraftUndo` хранит `AgentText` и `StatusLine`);
   - патч варианта `q<i>`: вопрос снимается целиком (`d.Question = nil`);
   - `d.Thread += {user, label}` для `r`/`q` (подпись уже на языке человека); для патча приложения реплики нет;
   - `d.Inputs += {kind: "patch", text: <по-русски для модели: «Уточнение без ИИ: Со сметаной +50 г» / «Правка вручную:
     Сметана 30 → 50 г; удалено: Хлеб»>, done: true}` — следующий прогон ИИ (поправка словами) видит историю, а
     актуальные числа берёт из `draftSnapshot` предложения;
   - `d.Status = READY`, `d.Error = ""`, `d.Confident = high && question == nil`, `d.ReadyAt = now` (окно автоподтверждения
     начинается заново: человек только что трогал черновик), `d.LastOpID = opID`.
7. Сплит (`split_days`) не трогается: патч меняет весь объём.

`ApplyRefinement(index)`: если у кнопки есть патч (`id != ""`) — тот же путь с `ID = "r<index>"` и пустым opID, иначе
как сейчас (`inputRefine` + `requeue`). `AnswerQuestion(option ≥ 0)` на READY-черновике с патчем варианта — тот же путь
с `"q<option>"`; на NEEDS_ANSWER (предложения нет) и для свободного текста — как сейчас.

### 3.2 Идемпотентность и версии

- `client_op_id` — UUID v4 приложения на каждое действие; повтор того же вызова (сеть) → `duplicate = true` и текущий
  черновик. Старые `ApplyRefinement`/`AnswerDraftQuestion` без него: повтор получает `STALE_VERSION`, приложение
  перечитывает черновик (как сегодня).
- Нет связи или нет ответа (`UNAVAILABLE`/`DEADLINE_EXCEEDED`): приложение шлёт ту же правку с тем же `client_op_id`
  ещё до 3 раз (1, 2, 4 с; сервер сверяет `client_op_id` раньше версии), потом бросает очередь и перечитывает черновик,
  а не утверждает, что ничего не изменилось. «Подтвердить все» откладывает черновики с правками в пути и подтверждает
  каждый после них отдельно (как одиночное «Подтвердить»).
- Приложение шлёт правки одного черновика **строго по очереди**: следующая — с версией из ответа на предыдущую
  (оптимистичная картинка уже показывает обе). `STALE_VERSION` — версия ушла (ИИ, другое устройство): локальные
  неотправленные правки сбрасываются, черновик перечитывается, карточка STALE (§9.12) показывает, что изменилось.

### 3.3 Ошибки (`internal/diary/errors.go`, `i18n.T`)

| Ключ | ru | en |
|---|---|---|
| `msgPatchGone` (KindInvalid) | «Эта поправка уже не подходит: черновик изменился. Обнови его и попробуй ещё раз.» | «This correction no longer fits: the draft has changed. Refresh it and try again.» |
| `msgPatchInvalid` (KindInvalid) | «Так не получится: проверь граммы и числа.» | «That won't work: check the grams and numbers.» |
| `msgPatchLastItem` (KindInvalid) | «Последнюю позицию не убрать — если ничего не ели, удали черновик.» | «The last item can't go — if nothing was eaten, delete the draft.» |
| `msgNothingToUndo` (KindState, причина `NOTHING_TO_UNDO`) | «Отменить уже нечего: черновик изменился.» | «Nothing to undo: the draft has changed.» |
| `msgDetachNothing` (KindInvalid) | «Отделять нечего: в черновике останется пусто.» | «Nothing to split off: the draft would be empty.» |

`rpc` отображает `KindStale` → `FAILED_PRECONDITION` + `STALE_VERSION` (как сейчас), `msgNothingToUndo` →
`FAILED_PRECONDITION` + `NOTHING_TO_UNDO` (новое значение `Reason` 14).

### 3.4 Отмена (`UndoDraftPatch`)

Снимок `DraftUndo{Entry, Refinements, RefinementPatches, Question, Confident, ReadyAt, ThreadLen, InputsLen,
ToVersion}` пишется каждой мгновенной правкой (`ToVersion = d.Version + 1` — версия, которую правка произведёт).
Отмена возможна, пока `d.Version == d.Undo.ToVersion` (любое другое изменение подняло версию — снимок устарел сам,
чистить его в других путях не нужно). Отмена восстанавливает поля, обрезает `Thread`/`Inputs` до длин снимка,
`Undo = nil`, `LastOpID = opID`. `Draft.can_undo = Undo != nil && Version == Undo.ToVersion`. Отмена отмены нет.

### 3.5 Выдача (`capture_convert.go`)

- `EnsureItemKeys` на копии предложения → `proposal.items[].key`.
- `refinement_patches`: для каждого сохранённого патча пробное `ApplyPatch` к текущему предложению; удалось →
  `DraftPatch{id, label, ops, totals = итоги результата}`; нет (ключ убран руками) → `{id: "", label}` — кнопка
  остаётся «словесной». Длина = `len(refinements)`; если патчей нет вовсе (старый черновик) — пустой список.
- То же для `question.option_patches`.
- `joins`, `can_undo` — из строки.

## 4. Ручное редактирование

### 4.1 Черновик

Всё — `ApplyDraftPatch` с патчем приложения:

| Действие (экран) | Операции |
|---|---|
| Граммы (S22, степпер/пресеты), КБЖУ «по массе» | `set_grams {key, grams}` |
| Имя, ккал/Б/Ж/У/Кл вручную (S22) | `set_item {key, item}` (масса + все числа, как на листе) |
| «Убрать из приёма» (S22, свайп строки) | `remove {key}` |
| Добавить продукт (S42 → S22 в режиме «новый») | `add {item}` |
| Название (S16 «…» → «Переименовать») | `set_description` |
| Время, приём пищи (S16 «Изменить время») | `set_eaten_at` |
| Вода приёма (S22 у напитка — позже) | `set_water_ml` |

Приём пищи (завтрак/обед/ужин/перекус) сервер выводит из часа `eaten_at` (`MealType`), своего поля нет. Лист времени
предлагает часы и чипы «Завтрак 08:30 · Обед 13:00 · Ужин 19:00» (день тот же); «Перекус» — это время вне этих окон,
отдельным чипом не даётся. Хранимый тип приёма — открытый вопрос O1.

`ConfirmDraft.eaten_at` остаётся (старые приложения, автоподтверждение); новое приложение меняет время патчем сразу.

### 4.2 Приложение применяет то же (`app/crates/hz-core/src/patch.rs`)

`pub fn apply(meal: &pb::Meal, patch: &pb::DraftPatch) -> Result<pb::Meal, PatchError>` и `ensure_keys` — порт §1.2
один в один (порядок, округление, границы, источники). Золотые векторы — один файл
`internal/domain/testdata/patches.json` (`[{name, meal, patch, want | error}]`, `meal`/`want` в виде protojson `Meal`),
читают его `domain/patch_test.go` и `hz-core` (`include_str!("../../../../internal/domain/testdata/patches.json")`).
Кейсы: каждая операция, округление 0.05, `no_mass`, `last_item`, неизвестный ключ, `scale` без ключей после `add`,
порядок `set_grams`→`scale` одной позиции, 50 позиций.

### 4.3 Сохранённый приём

`UpdateMeal(items | eaten_at | description)` как есть. Лист S22 для приёма получает те же поля (имя, КБЖУ), добавление
продукта — S42 → `UpdateMeal(items + новая)`. Правка приёма сразу пишет дневник; отмена — тост с повтором
`UpdateMeal` прежних items (клиент держит прежнее состояние 6 с).

### 4.4 Поиск продуктов `DiaryService.SearchFoods` (`internal/rpc/diary.go`, `internal/store/postgres/foods.go`)

- **История**: `jsonb_array_elements(items)` по `meal_entries` человека за 180 дней; группировка по `lower(trim(name))`;
  на 100 г — из последнего вхождения с `grams > 0`; `grams` — масса последнего; `uses` — число приёмов; `last_used`.
  Запрос: `name ILIKE '%q%'` (и каждое слово запроса, порядок любой). Пустой запрос — топ по `uses` за 60 дней.
- **Покупки**: `receipt_items` с заполненными на 100 г (`FindPurchases` ищет по категории/названию — расширить на
  `name`), `grams` = `pack_g` или 100, `detail` «REWE, 22 дек».
- **Open Food Facts**: `off.Search(q, 5)` только при `len([]rune(q)) ≥ 3` и если локальных меньше `limit`; таймаут 3 с;
  ошибка/таймаут — просто без них (лог).
- Дедупликация по нормализованному имени (история главнее), `limit` по умолчанию 20, максимум 50. Без ИИ, без квот ИИ.
  `detail` — на языке вызова (`i18n.Trf`).

## 5. Фото вручную к соседнему черновику

### 5.1 Когда приложение просит присоединить

`SubmitPhotoGroupRequest.join_nearby = true` для ручных групп (`ManualJob`) с настоящим временем съёмки: CAMERA всегда
(время = снимок), GALLERY — если у каждого выбранного фото есть дата из библиотеки, SHARE — если дата прочитана из EXIF
(`kamadak-exif` уже в hz-core; иначе — нет, время отправки не годится: можно поделиться старым фото). AUTO — никогда
(у автосканера своё правило 25 мин, не меняется). `ManualJob.join: bool` хранится в очереди (`serde(default)`), повтор
отправки идёт с тем же `client_group_id` и тем же флагом.

### 5.2 Правило на сервере (`diary.SubmitPhotoGroup`)

Интервал новой группы `[t0, t1]` — известные времена её фото. Кандидаты, по порядку:

1. **Открытый черновик** человека: статус `queued`, `processing`, `ready`, `needs_answer` или `failed`; `hint` не
   `receipt`/`scale`; создан не раньше 3 суток назад. Его интервал: `[captured_from, captured_to]` у фото-черновиков,
   точка `captured_from` (или `created_at`) у текстовых, голосовых и EDIT. Подходит, если **зазор между интервалами
   ≤ 45 мин** (`JoinWindow`), **общий охват ≤ 3 ч** (`JoinMaxSpan`) и фото вместе ≤ `MaxPhotos` (10).
2. Если открытых нет — **записанный приём** с `|eaten_at − [t0, t1]| ≤ 45 мин` (ближайший). Тогда создаётся
   EDIT-черновик этого приёма (как `EditMealWithText`: `origin = edit`, `edit_meal_id`, фото приёма + новые), вход —
   фото группы с подписью или текстом по умолчанию (§5.3). Если у приёма уже есть открытый EDIT-черновик — он
   кандидат шага 1 и выигрывает.

Из нескольких подходящих — наименьший зазор, затем более поздний `captured_to`. Нет подходящих — новый черновик, как
сейчас. Присоединение — внутри `mutate` целевого черновика: те же действия, что `AddPhotos` (ключи, времена,
`captured_*`, `requeue`, если не идёт прогон), плюс вход `{kind: photos, join: <cgid>, text: caption}`,
`d.Joins += {cgid, keys, origin, at}`, `SetGroupAlias(cgid → draft)`; новые дневные лимиты черновиков не тратятся.
Ответ: `draft` = целевой, `joined = true`, `joined_meal_id` = приём (шаг 2). Повтор с тем же `client_group_id`
(алиас) → тот же черновик, `duplicate = true`, `joined = true`.

### 5.3 Перепроверка ИИ

Присоединение ставит черновик в очередь (новые фото — новая информация; предложение остаётся контекстом).
`turnText` для входа с `join` начинает с (по-русски, для модели):

> Человек сам добавил к этому приёму ещё фото (снято в 13:20) — приложение присоединило их по времени. Это может быть
> тот же приём с другого ракурса, добавка, напиток или вторая порция: учти в том же черновике, не считая дважды то, что
> уже есть. Если это явно другая еда в другое время — оставь предложение как было и одной фразой скажи, что фото, похоже,
> от другого приёма.

Для EDIT-черновика из шага 2 текст по умолчанию: «Человек добавил фото к этому записанному приёму. Уточни запись по
новым фото: добавка или другой ракурс того же — правь, ничего не удаляй без причины.»

К обоим добавляется: чек — не еда, сохранить его как обычно и оставить предложение; экран весов — вес для подходящей
позиции. Приложение не знает, что снято руками (подсказка `UNSPECIFIED`), поэтому **чек, присоединившийся по времени,
выносит сервер** (`receiptJoin` в `finish`): если прогон сохранил новый чек, а новые фото этого прогона — только фото
одного присоединения, они уходят в собственный черновик `RECEIPT` с этим чеком (`DraftTx.SettleReceiptDraft`, без нового
прогона; алиас группы — на него), исходный остаётся без них и без `receipt_id` (EDIT из одного такого присоединения —
`REJECTED`, приём не тронут).

### 5.4 Отделить (`DetachDraftPhotos`)

Под `mutate` исходного черновика:

- Что отделяем: фото присоединения `join_id` (его ключи), иначе `photo_keys`. Фото записанного приёма EDIT-черновика
  не двигаются (`msgDetachNothing`).
- Исходный: ключи уходят из `ImageKeys`/`PhotoTimes`/входов (входы без фото и текста удаляются), из предложения
  (`Entry.ImageKeys`), запись `joins` удаляется; `VisionNotes = ""` и `Described = false` у всех входов (описание общее
  на все фото — честнее описать оставшиеся заново); вход `{kind: detach, text: «Фото … убраны: человек сказал, что это
  отдельный приём. Пересчитай без них.»}`; `requeue`. Если у черновика не осталось своих фото и текстов (EDIT из
  присоединения) — `REJECTED` (вход `reject`, причина `other`), приём не тронут. Фото-черновик, у которого ушли бы все
  фото, — `msgDetachNothing`; текстовый и голосовой остаются со своими словами.
- Новый черновик (`DraftTx.InsertDraft`): фото, их времена, `origin` присоединения (или `gallery`), подпись
  присоединения, `client_group_id` запроса (повтор → тот же), никогда не присоединяется сам; алиас `join_id`
  перенаправляется на него. Поиск по группе идёт сначала по алиасу (EDIT-черновик из присоединения носит её id как
  свой и после отделения), повтор отвечает `joined = false`, если фото уже в своём черновике.
- Ответ: оба черновика; оба публикуются в WatchDrafts.

## 6. Интерфейс (DESIGN.md обновляется в том же изменении)

- **§9.6 чип уточнения** — два вида. *Мгновенный* (есть патч): `plus` 14 + подпись + `CAPTION` `ink3` дельта итога
  «+60» (из `patch.totals.kcal − proposal.totals.kcal`, «−» для уменьшения); нажатие — оптимистично применить, числа
  карточки подсвечиваются `accent_tint` 600 мс (§7 motion, как «ИИ пересчитал»), чип уходит, тост undo (§9.18, 6 с)
  «Учёл: со сметаной · 612 ккал — Отменить» → `UndoDraftPatch`. *Словесный* (патча нет — старый сервер или негодный
  патч): `sparkles` 14 вместо `plus`, нажатие — как сейчас (`ApplyRefinement` → PROCESSING).
- **§9.12 п. 7 панель вопроса**: вариант с патчем — мгновенно: чип выбран, панель сворачивается, тост «Учёл: все 8 ·
  790 ккал — Отменить»; по умолчанию — по-прежнему no-op (подтверждение без ответа оставляет его); без патча — как
  сейчас (PROCESSING). Подпись под чипами без изменений.
- **§9.12 таблица состояний**: строка «+1 фото» дополняется присоединением вручную: тег `acc` «+1 фото» и в
  оверлайне «добавил вручную»; новая строка «мгновенная правка»: без PROCESSING, числа с подсветкой.
- **S16**: строки позиций (42) — тап → S22 (полный, с Б/Ж/У: они есть в `proposal.items`), свайп влево → «Убрать»
  (мгновенно, undo-тост); последняя строка группы «+ Добавить продукт» (`plus` 18 `accent_ink`, 44) → S42; оверлайн со
  временем нажимается → лист времени (`screens/capture/when.rs`) → `set_eaten_at`; меню «…» дополняется
  «Переименовать» (лист с полем → `set_description`) и «Отделить фото» (если есть `joins`: лист с миниатюрами и временем
  каждого присоединения, «Отделить» → `DetachDraftPhotos`); у присоединённых фото в полосе — `photo_chip` «добавлено».
  Пока ИИ пересчитывает (`PROCESSING`) — ручные правки недоступны (строки 55 %, как сейчас).
- **S22 «Граммы» → «Позиция»** (лист для приёма и для черновика): поле имени (§9.8) вместо `H2`; степпер и пресеты как
  есть; блок «ккал · Б · Ж · У · Кл» — пять числовых полей; переключатель «по массе / вручную» (по умолчанию «по массе»:
  граммы масштабируют числа; правка любого числа включает «вручную», источник «поправлено тобой»); карточка было/станет;
  «Убрать из приёма» + «Сохранить». Режим «Новый продукт» (из S42): заголовок «Новый продукт», кнопка «Добавить», без
  «Убрать». Черновик → `ApplyDraftPatch` (`set_grams`, если менялась только масса «по массе», иначе `set_item`; `add`),
  приём → `UpdateMeal(items)`.
- **S42 «Добавить продукт»** (новый лист над S16 / S21): `H2` + закрыть; поле поиска с фокусом «Что добавить? Творог,
  хлеб…»; без запроса — «Часто» (`SearchFoods("")`); строки 56: имя `BODY_M`, вторая строка `CAPTION` `ink3` «150 г ·
  180 ккал · REWE, 22 дек»; значок источника 16 (`history` — история, `receipt` — чек, `globe` — Open Food Facts);
  задержка 300 мс; последняя строка «Ввести вручную: «<запрос>»» → S22 «новый» с именем. Нажатие результата → S22
  «новый», граммы = `grams`, числа = на 100 г × граммы / 100. Сервер без `SearchFoods` (`UNIMPLEMENTED`) — только
  «Ввести вручную».
- **S19 / камера / галерея / «Поделиться»**: при `joined` вместо «Отправил — черновик появится в «Нашлось»» тост undo
  (6 с) «Добавил к обеду · 13:05 — Отдельно» (к записанному: «Добавил к записанному обеду · 13:05 — Отдельно») →
  `DetachDraftPhotos(join_id = client_group_id)`.
- **§9.11 / STALE**: без изменений, но теперь срабатывает и когда мгновенную правку обогнал ИИ или другое устройство.
- **S21**: S22 полный для позиций, «+ Добавить продукт» → S42 → `UpdateMeal`.

Тексты (ru / en) — по ADR-0003, `t!`/`tf!`: «Учёл: {label} · {kcal}» / «Applied: {label} · {kcal}», «Отменить» / «Undo»,
«Добавить продукт» / «Add food», «Что добавить? Творог, хлеб…» / «What to add? Cottage cheese, bread…», «Часто» /
«Frequent», «Ввести вручную: «{q}»» / «Enter by hand: “{q}”», «Новый продукт» / «New item», «Добавить» / «Add»,
«по массе» / «by weight», «вручную» / «by hand», «Переименовать» / «Rename», «Отделить фото» / «Split off photos»,
«Отделить» / «Split off», «добавлено» / «added», «Добавил к {meal} · {time} — Отдельно» / «Added to {meal} · {time} —
Separate», «Добавил к записанному {meal} · {time}» / «Added to the saved {meal} · {time}», «Отменить уже нечего» /
«Nothing to undo».

## 7. Совместимость

| | Новый сервер | Старый сервер |
|---|---|---|
| **Старое приложение** | Подписи `refinements` как раньше; нажатие `ApplyRefinement` с патчем отвечает READY сразу (приложение ставит карточку в PROCESSING и тут же получает новую версию — `upsert`). То же `AnswerDraftQuestion`. `join_nearby` не шлёт — ничего не присоединяется. Новые поля Draft/MealItem игнорирует | — |
| **Новое приложение** | Всё по этому ADR | `refinement_patches`/`option_patches` пусты → все чипы «словесные» (ИИ). `ApplyDraftPatch`/`UndoDraftPatch`/`DetachDraftPhotos`/`SearchFoods` → `UNIMPLEMENTED`: приложение запоминает это для сервера (флаг в сессии `live/session.rs`) и делает ручные правки черновика по-старому (`AmendDraft` с фразой, как сейчас в S22), добавление — только «Ввести вручную» → фраза ИИ. `join_nearby` игнорируется → `joined = false` → новый черновик, как сейчас |
| **Бот** | Без изменений: подписи из `ProcessResult.Refinements`, кнопка → ИИ | — |

## 8. Изменения proto (сделаны в этом коммите; Go сгенерирован `make proto`, Rust собирает при сборке)

`common.proto`
- `MealItem.key = 5` (string).
- `Reason.REASON_NOTHING_TO_UNDO = 14`.

`capture.proto`
- RPC: `ApplyDraftPatch`, `UndoDraftPatch`, `DetachDraftPhotos`; уточнён смысл `ApplyRefinement` /
  `AnswerDraftQuestion` (мгновенно при наличии патча).
- `DraftQuestion.option_patches = 4` (repeated `DraftPatch`).
- Новые сообщения: `DraftPatch {id=1, label=2, ops=3, totals=4}`, `PatchOp {oneof op: set_grams=1 ItemGrams, scale=2
  ItemScale, set_item=3 MealItem, remove_item=4 string, add_item=5 MealItem, set_water_ml=6 int32, set_eaten_at=7
  Timestamp, set_description=8 string, set_confidence=9 Confidence}`, `ItemGrams {key=1, grams=2}`, `ItemScale
  {keys=1, factor=2}`, `DraftJoin {client_group_id=1, photo_keys=2, origin=3, at=4}`.
- `Draft.refinement_patches = 26`, `Draft.joins = 27`, `Draft.can_undo = 28`.
- `SubmitPhotoGroupRequest.join_nearby = 6`; `SubmitPhotoGroupResponse.joined = 3`, `.joined_meal_id = 4`.
- `ApplyDraftPatchRequest {draft_id=1, version=2, client_op_id=3, oneof which {patch_id=4, patch=5}}` →
  `ApplyDraftPatchResponse {draft=1, duplicate=2}`; `UndoDraftPatchRequest {draft_id=1, version=2, client_op_id=3}` →
  `{draft=1}`; `DetachDraftPhotosRequest {draft_id=1, join_id=2, photo_keys=3, client_group_id=4}` →
  `{draft=1, detached=2}`.

`diary.proto`
- RPC `SearchFoods`; `SearchFoodsRequest {query=1, limit=2}`, `enum FoodSource {UNSPECIFIED, HISTORY, PURCHASE,
  OPENFOODFACTS}`, `FoodSuggestion {name=1, brand=2, per_100g=3, grams=4, source=5, uses=6, last_used=7, detail=8}`,
  `SearchFoodsResponse {foods=1}`.

Rust: литералы `pb::*` без `..Default::default()` дополнены новыми полями (`join_nearby: false`, `key: String::new()`,
`option_patches: vec![]`, `joined`/`joined_meal_id`); `cargo check -p hz-core -p hz-ui --tests` и `go vet ./internal/...`
чистые.

## 9. Разделение работы

**Сервер (Go):** `domain/patch.go` (+ тесты, `testdata/patches.json`), ключи позиций; агент (`PatchInput`, схема,
описание и аддендум приложения, `warnings`, `ProcessResult.RefinementPatches`, `Question.OptionPatches`; бот не
трогать); `diary` (normalize → патчи с проверкой §2.2, `ApplyPatch`/`UndoPatch`, мгновенные `ApplyRefinement` и
`AnswerQuestion`, присоединение §5.2, `DetachPhotos`, тексты входов для модели, фейк-агент); `postgres` (колонки,
таблица алиасов, `DraftTx.InsertDraft`/`SetGroupAlias`, поиск продуктов); `rpc` (новые методы, конвертеры §3.5,
`SearchFoods`, причины ошибок, тесты в `capture_test.go`/`diary_test.go`). Квота ИИ: сейчас `ApplyRefinement` и
`AnswerDraftQuestion` берут `beginAIRun` (согласие + одна единица квоты) до вызова — теперь `beginAI`, а единица
списывается (`spendAI`) только если `diary` пошёл по пути ИИ (сервис возвращает, был ли прогон поставлен в очередь).
`ApplyDraftPatch`, `UndoDraftPatch`, `SearchFoods` — обычный `begin`: ничего не уходит к ИИ, согласие не нужно.
`DetachDraftPhotos` и присоединение в `SubmitPhotoGroup` — `beginAIRun`, как сейчас `AddPhotosToDraft`.

**Приложение (Rust):** `hz-core/patch.rs` (+ золотые тесты), `photos.rs` (`ManualJob.join`, `join_nearby`, EXIF у
«Поделиться», результат с `joined`), `api.rs` при необходимости; hz-ui: модель черновика (ключи, полные БЖУ позиций,
чипы с патчами), очередь правок на черновик и оптимистичное применение (`live/inbox.rs`, `stores.rs`), откат по
`UNIMPLEMENTED`, `components/draft.rs` (чипы, вопрос), S16, S22 «Позиция», S42 (новый экран — маршрут листа в
`shell/routes.rs`), тосты присоединения, моки и галерея состояний, e2e (`hz-desktop/e2e_food.rs`: чип → мгновенно,
ручная граммовка, добавление продукта, присоединение и отделение фото), DESIGN.md (§9.6, §9.12, S16, S19, S21, S22,
новый S42, §14).

## Открытые вопросы

- **O1.** Тип приёма отдельно от времени («перекус в 15:00»): нужен столбец `meal_entries.meal_type` и правка синка
  Здоровья. Пока тип — функция часа.
- **O2.** Бот может применять те же патчи без ИИ (кнопки уточнений в Telegram) — следующий шаг, когда приложение
  обкатает формат.
- **O3.** Если ИИ при перепроверке решит, что присоединённые фото — другой приём, он пока только говорит об этом;
  инструмент «отделить сам» (`detach_photos`) — позже, по данным.
- **O4.** Настройка «Присоединять фото к черновику рядом по времени» не вводится: отделение в один тап из тоста
  считается достаточным; вернуться, если отделять придётся часто (метрика: доля `DetachDraftPhotos` от присоединений).
