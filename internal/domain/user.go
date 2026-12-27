package domain

import "time"

// Access is the moderation state of a user's bot access.
type Access string

const (
	AccessPending  Access = "pending"  // first contact, waiting for admin approval
	AccessApproved Access = "approved" // may use the bot
	AccessBlocked  Access = "blocked"  // admin rejected
)

// User is one Telegram user we know about. We key on tg_user_id everywhere —
// that's the stable Telegram identifier across DMs and groups.
type User struct {
	TGUserID  int64
	Username  string
	FirstName string
	Timezone  string // IANA name, e.g. "Europe/Moscow"
	Access    Access
	Profile   Profile
	Targets   DailyTargets
	CreatedAt time.Time
}

// Profile is the user-supplied baseline used to compute DailyTargets. All
// fields zero means the user hasn't filled it in; targets in that case come
// from the manual /profile <kcal protein fat carbs> path.
type Profile struct {
	HeightCM int
	WeightKG float64
	Age      int
	Gender   string  // "m" / "f"
	Goal     string  // "lose_mild" / "lose" / "lose_hard" / "maintain" / "gain"
	Activity float64 // physical activity multiplier (PAL), default 1.4 if zero
}

// IsSet returns true if the wizard finished at least once.
func (p Profile) IsSet() bool {
	return p.HeightCM > 0 && p.WeightKG > 0 && p.Age > 0 && p.Gender != "" && p.Goal != ""
}

// DailyTargets are the user's daily nutrition goals. Zero means "not set".
type DailyTargets struct {
	Kcal     int
	ProteinG int
	FatG     int
	CarbsG   int
}

// IsSet returns true if the user has filled in their daily targets at least once.
func (t DailyTargets) IsSet() bool {
	return t.Kcal > 0
}
