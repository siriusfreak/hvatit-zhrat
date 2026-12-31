package postgres

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"time"

	"github.com/jackc/pgx/v5"
)

// The person's own water containers (table water_containers, schema_app.go; docs/app/ADR-0005-water-containers.md).
// Every write returns the whole list and its seq (the largest change_seq of the person's rows, deleted ones
// included), so a device replaces what it cached. Rows are never deleted but with the account.

// MaxLiveContainers is how many containers that are not deleted one person may have.
const MaxLiveContainers = 30

// Container kinds (water_containers.kind).
var ContainerKinds = []string{"bottle", "glass", "mug", "cup", "can", "flask", "jug", "other"}

var (
	// ErrContainerNotFound: no such live container of this person.
	ErrContainerNotFound = errors.New("container not found")
	// ErrContainerLimit: MaxLiveContainers live ones already.
	ErrContainerLimit = errors.New("container limit reached")
	// ErrContainerStale: UpdateContainer's expected seq is not the row's.
	ErrContainerStale = errors.New("container changed since")
	// ErrContainerOrder: ReorderContainers named an id that is not a live container of the person, or one twice.
	ErrContainerOrder = errors.New("container order names unknown or repeated ids")
)

// Rect is a part of a photo as shares of its upright width and height (0..1); the zero Rect is the whole photo.
type Rect struct {
	X float64 `json:"x"`
	Y float64 `json:"y"`
	W float64 `json:"w"`
	H float64 `json:"h"`
}

// IsZero reports whether the rect means «the whole photo».
func (r Rect) IsZero() bool { return r.X == 0 && r.Y == 0 && r.W == 0 && r.H == 0 }

// Container is one row of water_containers.
type Container struct {
	ID                int64
	UserID            int64
	ClientContainerID string
	Name              string
	VolumeML          int
	Kind              string
	PhotoKey          string // "" = no photo
	Crop              Rect
	Features          string
	Sort              int
	IsDefault         bool
	ChangeSeq         int64
	CreatedAt         time.Time
	UpdatedAt         time.Time
	DeletedAt         time.Time // zero = live
}

// Deleted reports whether the container was deleted.
func (c Container) Deleted() bool { return !c.DeletedAt.IsZero() }

const containerCols = `id, tg_user_id, client_container_id, name, volume_ml, kind, COALESCE(photo_key, ''), crop, features,
	sort, is_default, change_seq, created_at, updated_at, deleted_at`

func scanContainer(row pgx.Row) (Container, error) {
	var c Container
	var crop []byte
	var deleted *time.Time
	err := row.Scan(&c.ID, &c.UserID, &c.ClientContainerID, &c.Name, &c.VolumeML, &c.Kind, &c.PhotoKey, &crop, &c.Features,
		&c.Sort, &c.IsDefault, &c.ChangeSeq, &c.CreatedAt, &c.UpdatedAt, &deleted)
	if errors.Is(err, pgx.ErrNoRows) {
		return Container{}, ErrContainerNotFound
	}
	if err != nil {
		return Container{}, err
	}
	if err := decodeJSON(crop, &c.Crop); err != nil {
		return Container{}, fmt.Errorf("container %d crop: %w", c.ID, err)
	}
	c.DeletedAt = deref(deleted)
	return c, nil
}

func cropJSON(r Rect) any {
	if r.IsZero() {
		return nil
	}
	raw, _ := json.Marshal(r)
	return raw
}

type queryer interface {
	Query(context.Context, string, ...any) (pgx.Rows, error)
	QueryRow(context.Context, string, ...any) pgx.Row
}

// containerList is the person's containers: live ones by sort then id, then (includeDeleted) the deleted ones,
// newest deletion first; and the seq of the list.
func containerList(ctx context.Context, q queryer, userID int64, includeDeleted bool) ([]Container, int64, error) {
	rows, err := q.Query(ctx, `SELECT `+containerCols+` FROM water_containers
		WHERE tg_user_id = $1 AND ($2 OR deleted_at IS NULL)
		ORDER BY deleted_at IS NOT NULL, sort, id`, userID, includeDeleted)
	if err != nil {
		return nil, 0, fmt.Errorf("list containers: %w", err)
	}
	defer rows.Close()
	var out []Container
	for rows.Next() {
		c, err := scanContainer(rows)
		if err != nil {
			return nil, 0, fmt.Errorf("list containers: %w", err)
		}
		out = append(out, c)
	}
	if err := rows.Err(); err != nil {
		return nil, 0, fmt.Errorf("list containers: %w", err)
	}
	seq, err := containerSeq(ctx, q, userID)
	return out, seq, err
}

func containerSeq(ctx context.Context, q queryer, userID int64) (int64, error) {
	var seq int64
	if err := q.QueryRow(ctx, `SELECT COALESCE(MAX(change_seq), 0) FROM water_containers WHERE tg_user_id = $1`, userID).Scan(&seq); err != nil {
		return 0, fmt.Errorf("container seq: %w", err)
	}
	return seq, nil
}

// Containers lists the person's containers (see containerList) and the seq of the list.
func (s *Store) Containers(ctx context.Context, userID int64, includeDeleted bool) ([]Container, int64, error) {
	return containerList(ctx, s.pool, userID, includeDeleted)
}

// ContainerSeq is the seq of the person's list (0 = never had a container).
func (s *Store) ContainerSeq(ctx context.Context, userID int64) (int64, error) {
	return containerSeq(ctx, s.pool, userID)
}

// LiveContainer is one of the person's containers that is not deleted; ErrContainerNotFound otherwise.
func (s *Store) LiveContainer(ctx context.Context, userID, id int64) (Container, error) {
	c, err := scanContainer(s.pool.QueryRow(ctx, `SELECT `+containerCols+` FROM water_containers
		WHERE id = $1 AND tg_user_id = $2 AND deleted_at IS NULL`, id, userID))
	if err != nil && !errors.Is(err, ErrContainerNotFound) {
		return Container{}, fmt.Errorf("container: %w", err)
	}
	return c, err
}

// ContainersByID loads the person's containers with these ids, deleted ones included.
func (s *Store) ContainersByID(ctx context.Context, userID int64, ids []int64) (map[int64]Container, error) {
	out := make(map[int64]Container, len(ids))
	if len(ids) == 0 {
		return out, nil
	}
	rows, err := s.pool.Query(ctx, `SELECT `+containerCols+` FROM water_containers WHERE tg_user_id = $1 AND id = ANY($2)`, userID, ids)
	if err != nil {
		return nil, fmt.Errorf("containers by id: %w", err)
	}
	defer rows.Close()
	for rows.Next() {
		c, err := scanContainer(rows)
		if err != nil {
			return nil, fmt.Errorf("containers by id: %w", err)
		}
		out[c.ID] = c
	}
	return out, rows.Err()
}

// containerTx runs fn in a transaction with the person's row locked (writes of one person go one at a time:
// the limit, the default and the order stay consistent) and answers with the list after it.
func (s *Store) containerTx(ctx context.Context, userID int64, fn func(tx pgx.Tx) error) ([]Container, int64, error) {
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return nil, 0, fmt.Errorf("begin: %w", err)
	}
	defer tx.Rollback(ctx) //nolint:errcheck // no-op after commit
	var one int
	if err := tx.QueryRow(ctx, `SELECT 1 FROM users WHERE tg_user_id = $1 FOR UPDATE`, userID).Scan(&one); err != nil {
		if errors.Is(err, pgx.ErrNoRows) {
			return nil, 0, ErrUserNotFound
		}
		return nil, 0, fmt.Errorf("lock user: %w", err)
	}
	if err := fn(tx); err != nil {
		return nil, 0, err
	}
	list, seq, err := containerList(ctx, tx, userID, false)
	if err != nil {
		return nil, 0, err
	}
	if err := tx.Commit(ctx); err != nil {
		return nil, 0, fmt.Errorf("commit containers: %w", err)
	}
	return list, seq, nil
}

// NewContainer is what CreateContainer stores (checked by the caller).
type NewContainer struct {
	ClientContainerID string
	Name              string
	VolumeML          int
	Kind              string
	PhotoKey          string
	Crop              Rect
	Features          string
	MakeDefault       bool
}

// CreateContainer adds a container at the end of the list. The person's first live container becomes the
// default; MakeDefault takes the flag from the old one. A client id used before returns that row as it is now
// (duplicate = true, nothing written, also when it was deleted since). ErrContainerLimit at MaxLiveContainers.
func (s *Store) CreateContainer(ctx context.Context, userID int64, nc NewContainer) (c Container, duplicate bool, list []Container, seq int64, err error) {
	list, seq, err = s.containerTx(ctx, userID, func(tx pgx.Tx) error {
		duplicate = false
		old, err := scanContainer(tx.QueryRow(ctx, `SELECT `+containerCols+` FROM water_containers
			WHERE tg_user_id = $1 AND client_container_id = $2`, userID, nc.ClientContainerID))
		if err == nil {
			c, duplicate = old, true
			return nil
		}
		if !errors.Is(err, ErrContainerNotFound) {
			return fmt.Errorf("container by client id: %w", err)
		}
		var live int
		var hasDefault bool
		var nextSort int
		if err := tx.QueryRow(ctx, `SELECT COUNT(*), COALESCE(BOOL_OR(is_default), FALSE), COALESCE(MAX(sort) + 1, 0)
			FROM water_containers WHERE tg_user_id = $1 AND deleted_at IS NULL`, userID).Scan(&live, &hasDefault, &nextSort); err != nil {
			return fmt.Errorf("count containers: %w", err)
		}
		if live >= MaxLiveContainers {
			return ErrContainerLimit
		}
		makeDefault := nc.MakeDefault || !hasDefault && live == 0
		if makeDefault && hasDefault {
			if _, err := tx.Exec(ctx, `UPDATE water_containers SET is_default = FALSE
				WHERE tg_user_id = $1 AND is_default AND deleted_at IS NULL`, userID); err != nil {
				return fmt.Errorf("clear default: %w", err)
			}
		}
		c, err = scanContainer(tx.QueryRow(ctx, `
			INSERT INTO water_containers (tg_user_id, client_container_id, name, volume_ml, kind, photo_key, crop, features, sort, is_default)
			VALUES ($1, $2, $3, $4, $5, NULLIF($6, ''), $7, $8, $9, $10)
			RETURNING `+containerCols,
			userID, nc.ClientContainerID, nc.Name, nc.VolumeML, nc.Kind, nc.PhotoKey, cropJSON(nc.Crop), nc.Features, nextSort, makeDefault))
		if err != nil {
			return fmt.Errorf("insert container: %w", err)
		}
		return nil
	})
	if err != nil {
		return Container{}, false, nil, 0, err
	}
	return c, duplicate, list, seq, nil
}

// ContainerChange is what UpdateContainer changes: nil = keep.
type ContainerChange struct {
	Name      *string
	VolumeML  *int
	Kind      *string
	PhotoKey  *string // "" = remove the photo and its crop
	Crop      *Rect   // the zero Rect = the whole photo
	Features  *string
	IsDefault *bool
	// ExpectedSeq > 0 must be the row's change_seq (ErrContainerStale otherwise).
	ExpectedSeq int64
}

// UpdateContainer changes a live container of the person (ErrContainerNotFound otherwise). Making it the
// default takes the flag from the old one; taking the flag off leaves the person without a default.
func (s *Store) UpdateContainer(ctx context.Context, userID, id int64, ch ContainerChange) (c Container, list []Container, seq int64, err error) {
	list, seq, err = s.containerTx(ctx, userID, func(tx pgx.Tx) error {
		cur, err := scanContainer(tx.QueryRow(ctx, `SELECT `+containerCols+` FROM water_containers
			WHERE id = $1 AND tg_user_id = $2 AND deleted_at IS NULL FOR UPDATE`, id, userID))
		if err != nil {
			if errors.Is(err, ErrContainerNotFound) {
				return err
			}
			return fmt.Errorf("lock container: %w", err)
		}
		if ch.ExpectedSeq > 0 && ch.ExpectedSeq != cur.ChangeSeq {
			return ErrContainerStale
		}
		next := cur
		if ch.Name != nil {
			next.Name = *ch.Name
		}
		if ch.VolumeML != nil {
			next.VolumeML = *ch.VolumeML
		}
		if ch.Kind != nil {
			next.Kind = *ch.Kind
		}
		if ch.PhotoKey != nil {
			if next.PhotoKey != *ch.PhotoKey {
				next.Crop = Rect{} // a crop of another photo means nothing
			}
			next.PhotoKey = *ch.PhotoKey
		}
		if ch.Crop != nil {
			next.Crop = *ch.Crop
		}
		if next.PhotoKey == "" {
			next.Crop = Rect{}
		}
		if ch.Features != nil {
			next.Features = *ch.Features
		}
		if ch.IsDefault != nil {
			next.IsDefault = *ch.IsDefault
		}
		if next.IsDefault && !cur.IsDefault {
			if _, err := tx.Exec(ctx, `UPDATE water_containers SET is_default = FALSE
				WHERE tg_user_id = $1 AND is_default AND deleted_at IS NULL AND id <> $2`, userID, id); err != nil {
				return fmt.Errorf("clear default: %w", err)
			}
		}
		if next == cur {
			c = cur
			return nil // nothing to write: the seq stays
		}
		c, err = scanContainer(tx.QueryRow(ctx, `
			UPDATE water_containers SET name = $3, volume_ml = $4, kind = $5, photo_key = NULLIF($6, ''), crop = $7,
				features = $8, is_default = $9
			WHERE id = $1 AND tg_user_id = $2
			RETURNING `+containerCols,
			id, userID, next.Name, next.VolumeML, next.Kind, next.PhotoKey, cropJSON(next.Crop), next.Features, next.IsDefault))
		if err != nil {
			return fmt.Errorf("update container: %w", err)
		}
		return nil
	})
	if err != nil {
		return Container{}, nil, 0, err
	}
	return c, list, seq, nil
}

// DeleteContainer soft-deletes a container of the person; the default passes to the first remaining one (by
// sort, id). Deleting a deleted one changes nothing; someone else's or no such id is ErrContainerNotFound.
func (s *Store) DeleteContainer(ctx context.Context, userID, id int64) ([]Container, int64, error) {
	return s.containerTx(ctx, userID, func(tx pgx.Tx) error {
		cur, err := scanContainer(tx.QueryRow(ctx, `SELECT `+containerCols+` FROM water_containers
			WHERE id = $1 AND tg_user_id = $2 FOR UPDATE`, id, userID))
		if err != nil {
			if errors.Is(err, ErrContainerNotFound) {
				return err
			}
			return fmt.Errorf("lock container: %w", err)
		}
		if cur.Deleted() {
			return nil
		}
		// Its photo and features go with it (ReleaseUpload then removes the photo); the name stays for the
		// water already logged from it.
		if _, err := tx.Exec(ctx, `UPDATE water_containers SET deleted_at = NOW(), is_default = FALSE, photo_key = NULL, crop = NULL,
			features = '' WHERE id = $1`, id); err != nil {
			return fmt.Errorf("delete container: %w", err)
		}
		if cur.IsDefault {
			if _, err := tx.Exec(ctx, `UPDATE water_containers SET is_default = TRUE WHERE id = (
				SELECT id FROM water_containers WHERE tg_user_id = $1 AND deleted_at IS NULL ORDER BY sort, id LIMIT 1)`, userID); err != nil {
				return fmt.Errorf("pass the default on: %w", err)
			}
		}
		return nil
	})
}

// ReleaseUpload forgets a photo of the person that the row which named it no longer does: a container's photo
// (deleted, or replaced by another), the screenshot of a removed report (ADR-0006). When nothing refers to key
// any more — no container or report of anyone, no meal, receipt, draft or thread — the person's uploads row of it
// goes and purge reports whether the object itself may go too (no other person's upload of it is left; keys are
// opaque here, never assumed per person). A key still in use changes nothing.
func (s *Store) ReleaseUpload(ctx context.Context, userID int64, key string) (purge bool, err error) {
	if key == "" {
		return false, nil
	}
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return false, fmt.Errorf("begin: %w", err)
	}
	defer func() { _ = tx.Rollback(ctx) }()
	var used bool
	if err := tx.QueryRow(ctx, `
		SELECT EXISTS (SELECT 1 FROM water_containers WHERE photo_key = $1)
		    OR EXISTS (SELECT 1 FROM feedback WHERE screenshot_key = $1)
		    OR EXISTS (SELECT 1 FROM meal_entries WHERE image_keys @> jsonb_build_array($1::text))
		    OR EXISTS (SELECT 1 FROM receipts WHERE image_keys @> jsonb_build_array($1::text))
		    OR EXISTS (SELECT 1 FROM meal_drafts WHERE image_keys @> jsonb_build_array($1::text))
		    OR EXISTS (SELECT 1 FROM meal_threads WHERE image_keys @> jsonb_build_array($1::text))`, key).Scan(&used); err != nil {
		return false, fmt.Errorf("photo in use: %w", err)
	}
	if used {
		return false, nil
	}
	if _, err := tx.Exec(ctx, `DELETE FROM uploads WHERE tg_user_id = $1 AND object_key = $2`, userID, key); err != nil {
		return false, fmt.Errorf("delete upload: %w", err)
	}
	var others bool
	if err := tx.QueryRow(ctx, `SELECT EXISTS (SELECT 1 FROM uploads WHERE object_key = $1)`, key).Scan(&others); err != nil {
		return false, fmt.Errorf("other uploads: %w", err)
	}
	if err := tx.Commit(ctx); err != nil {
		return false, fmt.Errorf("commit: %w", err)
	}
	return !others, nil
}

// ReorderContainers puts the named live containers first, in that order, and the others after them in their
// old order; sort becomes 0..N-1. ErrContainerOrder for an id that is not a live container of the person or
// one named twice.
func (s *Store) ReorderContainers(ctx context.Context, userID int64, ids []int64) ([]Container, int64, error) {
	return s.containerTx(ctx, userID, func(tx pgx.Tx) error {
		live, _, err := containerList(ctx, tx, userID, false)
		if err != nil {
			return err
		}
		pos := make(map[int64]int, len(live))
		for i, c := range live {
			pos[c.ID] = i
		}
		seen := make(map[int64]bool, len(ids))
		order := make([]int64, 0, len(live))
		for _, id := range ids {
			if _, ok := pos[id]; !ok || seen[id] {
				return ErrContainerOrder
			}
			seen[id] = true
			order = append(order, id)
		}
		for _, c := range live {
			if !seen[c.ID] {
				order = append(order, c.ID)
			}
		}
		if _, err := tx.Exec(ctx, `
			UPDATE water_containers c SET sort = o.n - 1
			FROM unnest($2::bigint[]) WITH ORDINALITY AS o(id, n)
			WHERE c.id = o.id AND c.tg_user_id = $1 AND c.sort IS DISTINCT FROM (o.n - 1)::int`, userID, order); err != nil {
			return fmt.Errorf("reorder containers: %w", err)
		}
		return nil
	})
}
