package bot

import (
	"strconv"
	"strings"
	"sync"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
)

// wizardTTL — длительность жизни мастера. Если юзер забил — через 15 мин
// состояние сбрасывается, ничего критичного не остаётся в памяти.
const wizardTTL = 15 * time.Minute

// profileStep — стадия мастера. Полный мастер идёт: height → weight → age →
// gender (кнопки) → activity (кнопки) → goal (кнопки). Edit-only мастер
// арм-ится на ОДНУ стадию из этого набора и сразу завершается после её
// прохождения.
type profileStep int

const (
	stepHeight profileStep = iota
	stepWeight
	stepAge
	stepGender
	stepActivity
	stepGoal
)

type profileWizard struct {
	step    profileStep
	inputs  domain.Profile
	updated time.Time
	// editOnly = true: мастер закроется ПОСЛЕ единственного шага step.
	// Используется кнопками «✏️ Вес»/«🎯 Цель»/... из меню /profile.
	editOnly bool
}

// profileWizardRegistry — карта userID → состояние мастера.
type profileWizardRegistry struct {
	mu sync.Mutex
	m  map[int64]*profileWizard
}

func newProfileWizardRegistry() *profileWizardRegistry {
	return &profileWizardRegistry{m: make(map[int64]*profileWizard)}
}

// Start (или сбрасывает) полный мастер и возвращает первый prompt.
func (r *profileWizardRegistry) Start(userID int64) string {
	r.mu.Lock()
	defer r.mu.Unlock()
	r.m[userID] = &profileWizard{step: stepHeight, updated: time.Now()}
	return promptForStep(stepHeight)
}

// StartEdit арм-ит мастер на единственное поле, предзаполняя текущим
// профилем. Когда юзер ответит на этот один шаг — мастер закроется,
// бот пересчитает targets и сохранит.
func (r *profileWizardRegistry) StartEdit(userID int64, field string, current domain.Profile) (string, bool) {
	var step profileStep
	switch field {
	case "height":
		step = stepHeight
	case "weight":
		step = stepWeight
	case "age":
		step = stepAge
	case "gender":
		step = stepGender
	case "activity":
		step = stepActivity
	case "goal":
		step = stepGoal
	default:
		return "", false
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	r.m[userID] = &profileWizard{
		step:     step,
		inputs:   current,
		updated:  time.Now(),
		editOnly: true,
	}
	return promptForStep(step), true
}

// IsActive говорит, есть ли у юзера незавершённый мастер.
func (r *profileWizardRegistry) IsActive(userID int64) bool {
	r.mu.Lock()
	defer r.mu.Unlock()
	w, ok := r.m[userID]
	if !ok {
		return false
	}
	if time.Since(w.updated) > wizardTTL {
		delete(r.m, userID)
		return false
	}
	return true
}

// Cancel — забыть состояние мастера.
func (r *profileWizardRegistry) Cancel(userID int64) {
	r.mu.Lock()
	defer r.mu.Unlock()
	delete(r.m, userID)
}

// wizardAdvanceResult — что вернуть юзеру после одного хода ввода.
type wizardAdvanceResult struct {
	Prompt              string
	NeedGenderButtons   bool
	NeedActivityButtons bool
	NeedGoalButtons     bool
	Done                bool
	Inputs              domain.Profile
	ErrorMessage        string
}

// AdvanceText обрабатывает текстовый ответ юзера. Возвращает результат для бота.
// Не-активный wizard → возвращает Done=false, Prompt пустой (бот игнорирует).
func (r *profileWizardRegistry) AdvanceText(userID int64, text string) (wizardAdvanceResult, bool) {
	r.mu.Lock()
	defer r.mu.Unlock()
	w, ok := r.m[userID]
	if !ok {
		return wizardAdvanceResult{}, false
	}
	if time.Since(w.updated) > wizardTTL {
		delete(r.m, userID)
		return wizardAdvanceResult{}, false
	}
	w.updated = time.Now()

	text = strings.TrimSpace(text)
	switch w.step {
	case stepHeight:
		n, ok := parseRange(text, 100, 250)
		if !ok {
			return wizardAdvanceResult{ErrorMessage: "Не понял. Рост числом в сантиметрах (например, 178)."}, true
		}
		w.inputs.HeightCM = n
		return r.finishStepLocked(userID, w), true
	case stepWeight:
		f, ok := parseFloatRange(text, 30, 300)
		if !ok {
			return wizardAdvanceResult{ErrorMessage: "Не понял. Вес числом в кг (например, 78 или 78.5)."}, true
		}
		w.inputs.WeightKG = f
		return r.finishStepLocked(userID, w), true
	case stepAge:
		n, ok := parseRange(text, 10, 100)
		if !ok {
			return wizardAdvanceResult{ErrorMessage: "Не понял. Возраст числом (например, 35)."}, true
		}
		w.inputs.Age = n
		return r.finishStepLocked(userID, w), true
	case stepGender, stepActivity, stepGoal:
		// На этих шагах ждём callback от кнопки, текстом не отвечаем.
		return wizardAdvanceResult{
			ErrorMessage: "Жду нажатие кнопки выше. /cancel — выйти из мастера.",
		}, true
	}
	return wizardAdvanceResult{}, true
}

// finishStepLocked продвигает мастер в следующее состояние ИЛИ завершает
// его (если editOnly или это был последний шаг — stepGoal). Вызывается
// под lock; при Done сразу удаляет запись из реестра.
func (r *profileWizardRegistry) finishStepLocked(userID int64, w *profileWizard) wizardAdvanceResult {
	if w.editOnly || w.step == stepGoal {
		delete(r.m, userID)
		return wizardAdvanceResult{Done: true, Inputs: w.inputs}
	}
	w.step = nextStep(w.step)
	return wizardAdvanceResult{
		Prompt:              promptForStep(w.step),
		NeedGenderButtons:   w.step == stepGender,
		NeedActivityButtons: w.step == stepActivity,
		NeedGoalButtons:     w.step == stepGoal,
	}
}

func nextStep(s profileStep) profileStep {
	switch s {
	case stepHeight:
		return stepWeight
	case stepWeight:
		return stepAge
	case stepAge:
		return stepGender
	case stepGender:
		return stepActivity
	case stepActivity:
		return stepGoal
	}
	return s
}

// AdvanceGender — обработка нажатия inline-кнопки пола. value: "m" | "f".
func (r *profileWizardRegistry) AdvanceGender(userID int64, value string) (wizardAdvanceResult, bool) {
	r.mu.Lock()
	defer r.mu.Unlock()
	w, ok := r.m[userID]
	if !ok {
		return wizardAdvanceResult{}, false
	}
	if w.step != stepGender {
		return wizardAdvanceResult{}, true
	}
	if value != "m" && value != "f" {
		return wizardAdvanceResult{ErrorMessage: "Неизвестный пол."}, true
	}
	w.inputs.Gender = value
	w.updated = time.Now()
	return r.finishStepLocked(userID, w), true
}

// AdvanceActivity — обработка кнопки PAL. value: число вида "1.2".
func (r *profileWizardRegistry) AdvanceActivity(userID int64, value string) (wizardAdvanceResult, bool) {
	r.mu.Lock()
	defer r.mu.Unlock()
	w, ok := r.m[userID]
	if !ok {
		return wizardAdvanceResult{}, false
	}
	if w.step != stepActivity {
		return wizardAdvanceResult{}, true
	}
	f, ok := parseFloatRange(value, 1.0, 2.5)
	if !ok {
		return wizardAdvanceResult{ErrorMessage: "Неизвестный уровень активности."}, true
	}
	w.inputs.Activity = f
	w.updated = time.Now()
	return r.finishStepLocked(userID, w), true
}

// AdvanceGoal — обработка кнопки цели.
func (r *profileWizardRegistry) AdvanceGoal(userID int64, value string) (wizardAdvanceResult, bool) {
	r.mu.Lock()
	defer r.mu.Unlock()
	w, ok := r.m[userID]
	if !ok {
		return wizardAdvanceResult{}, false
	}
	if w.step != stepGoal {
		return wizardAdvanceResult{}, true
	}
	switch value {
	case "lose_mild", "lose", "lose_hard", "maintain", "gain":
	default:
		return wizardAdvanceResult{ErrorMessage: "Неизвестная цель."}, true
	}
	w.inputs.Goal = value
	w.updated = time.Now()
	return r.finishStepLocked(userID, w), true
}

func promptForStep(s profileStep) string {
	switch s {
	case stepHeight:
		return "Какой у тебя рост в см? (например, 178)"
	case stepWeight:
		return "Вес в кг? (например, 78 или 78.5)"
	case stepAge:
		return "Возраст?"
	case stepGender:
		return "Пол?"
	case stepActivity:
		return "Уровень физической активности?"
	case stepGoal:
		return "Что хочется?"
	}
	return ""
}

func parseRange(s string, lo, hi int) (int, bool) {
	s = strings.ReplaceAll(s, " ", "")
	n, err := strconv.Atoi(s)
	if err != nil || n < lo || n > hi {
		return 0, false
	}
	return n, true
}

func parseFloatRange(s string, lo, hi float64) (float64, bool) {
	s = strings.ReplaceAll(strings.ReplaceAll(s, ",", "."), " ", "")
	f, err := strconv.ParseFloat(s, 64)
	if err != nil || f < lo || f > hi {
		return 0, false
	}
	return f, true
}
