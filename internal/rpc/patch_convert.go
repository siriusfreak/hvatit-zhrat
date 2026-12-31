package rpc

import (
	"context"
	"strconv"
	"strings"

	"google.golang.org/grpc/metadata"

	hzv1 "github.com/siriusfreak/hvatit-zhrat/gen/go/hvatit/v1"
	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
)

// Conversions of the instant edits of a draft (ADR-0004): DraftPatch <-> domain.Patch.

func ConfidenceFromProto(c hzv1.Confidence) domain.Confidence {
	switch c {
	case hzv1.Confidence_CONFIDENCE_HIGH:
		return domain.ConfidenceHigh
	case hzv1.Confidence_CONFIDENCE_MEDIUM:
		return domain.ConfidenceMedium
	case hzv1.Confidence_CONFIDENCE_LOW:
		return domain.ConfidenceLow
	}
	return ""
}

// PatchItemFromProto is an item a patch writes: like MealItemFromProto, but with the key, and an
// unspecified source left empty (ApplyPatch makes it USER).
func PatchItemFromProto(it *hzv1.MealItem) domain.MealItem {
	out := MealItemFromProto(it)
	out.Key = strings.TrimSpace(it.GetKey())
	if it.GetSource() == hzv1.ItemSource_ITEM_SOURCE_UNSPECIFIED {
		out.Source = ""
	}
	return out
}

// PatchFromProto is a patch as the app sends it; ok = false when an op is empty (an op of a newer app
// this server does not know).
func PatchFromProto(p *hzv1.DraftPatch) (domain.Patch, bool) {
	out := domain.Patch{ID: p.GetId(), Label: p.GetLabel(), Ops: make([]domain.PatchOp, 0, len(p.GetOps()))}
	for _, op := range p.GetOps() {
		var o domain.PatchOp
		switch v := op.GetOp().(type) {
		case *hzv1.PatchOp_SetGrams:
			o = domain.PatchOp{Op: domain.OpSetGrams, Key: v.SetGrams.GetKey(), Grams: v.SetGrams.GetGrams()}
		case *hzv1.PatchOp_Scale:
			o = domain.PatchOp{Op: domain.OpScale, Keys: append([]string(nil), v.Scale.GetKeys()...), Factor: v.Scale.GetFactor()}
		case *hzv1.PatchOp_SetItem:
			it := PatchItemFromProto(v.SetItem)
			o = domain.PatchOp{Op: domain.OpSetItem, Key: it.Key, Item: &it}
		case *hzv1.PatchOp_RemoveItem:
			o = domain.PatchOp{Op: domain.OpRemove, Key: v.RemoveItem}
		case *hzv1.PatchOp_AddItem:
			it := PatchItemFromProto(v.AddItem)
			it.Key = ""
			o = domain.PatchOp{Op: domain.OpAdd, Item: &it}
		case *hzv1.PatchOp_SetWaterMl:
			o = domain.PatchOp{Op: domain.OpWater, WaterML: int(v.SetWaterMl)}
		case *hzv1.PatchOp_SetWater:
			w := v.SetWater
			if w == nil {
				return domain.Patch{}, false
			}
			o = domain.PatchOp{Op: domain.OpPour, ContainerID: w.GetContainerId(), Fraction: w.GetFraction(), WaterML: int(w.GetMl())}
		case *hzv1.PatchOp_SetEatenAt:
			o = domain.PatchOp{Op: domain.OpEatenAt, EatenAt: TimeOf(v.SetEatenAt)}
		case *hzv1.PatchOp_SetDescription:
			o = domain.PatchOp{Op: domain.OpDescription, Text: v.SetDescription}
		case *hzv1.PatchOp_SetConfidence:
			o = domain.PatchOp{Op: domain.OpConfidence, Confidence: ConfidenceFromProto(v.SetConfidence)}
		default:
			return domain.Patch{}, false
		}
		out.Ops = append(out.Ops, o)
	}
	return out, true
}

// apiRevisionKey is the metadata of every call of an app that names its API revision (hz-core sends
// `hz-api: <API_REVISION>`); apps before ADR-0005 send none.
const apiRevisionKey = "hz-api"

// poursRevision is the first app revision that applies PatchOp.set_water (ADR-0005).
const poursRevision = 3

// clientRevision is the API revision the calling app names in its metadata; 0 = an app that names none (every
// app before ADR-0005).
func clientRevision(ctx context.Context) int {
	md, ok := metadata.FromIncomingContext(ctx)
	if !ok {
		return 0
	}
	best := 0
	for _, v := range md.Get(apiRevisionKey) {
		if n, err := strconv.Atoi(strings.TrimSpace(v)); err == nil && n > best {
			best = n
		}
	}
	return best
}

// knowsPours reports whether the calling app applies set_water itself. An older one drops the unknown oneof
// variant, gets an op it cannot apply and refuses the whole chip (hz-core answers Bounds), so it gets the pour
// as set_water_ml of the same amount instead: that it applies, and the chip's id still makes the server apply
// the stored pour, container and all (ADR-0005 §8).
func knowsPours(ctx context.Context) bool { return clientRevision(ctx) >= poursRevision }

// PatchOpsToProto is the ops of a patch in the API's form.
func PatchOpsToProto(ops []domain.PatchOp) []*hzv1.PatchOp { return patchOpsToProto(ops, true) }

// patchOpsToProto is PatchOpsToProto for an app that applies set_water (pours) or one that does not (a pour
// becomes set_water_ml of its amount).
func patchOpsToProto(ops []domain.PatchOp, pours bool) []*hzv1.PatchOp {
	out := make([]*hzv1.PatchOp, 0, len(ops))
	for _, o := range ops {
		var op *hzv1.PatchOp
		switch o.Op {
		case domain.OpSetGrams:
			op = &hzv1.PatchOp{Op: &hzv1.PatchOp_SetGrams{SetGrams: &hzv1.ItemGrams{Key: o.Key, Grams: o.Grams}}}
		case domain.OpScale:
			op = &hzv1.PatchOp{Op: &hzv1.PatchOp_Scale{Scale: &hzv1.ItemScale{Keys: append([]string(nil), o.Keys...), Factor: o.Factor}}}
		case domain.OpSetItem:
			if o.Item == nil {
				continue
			}
			it := MealItemToProto(*o.Item)
			it.Key = o.Key
			op = &hzv1.PatchOp{Op: &hzv1.PatchOp_SetItem{SetItem: it}}
		case domain.OpRemove:
			op = &hzv1.PatchOp{Op: &hzv1.PatchOp_RemoveItem{RemoveItem: o.Key}}
		case domain.OpAdd:
			if o.Item == nil {
				continue
			}
			op = &hzv1.PatchOp{Op: &hzv1.PatchOp_AddItem{AddItem: MealItemToProto(*o.Item)}}
		case domain.OpWater:
			op = &hzv1.PatchOp{Op: &hzv1.PatchOp_SetWaterMl{SetWaterMl: int32(o.WaterML)}}
		case domain.OpPour:
			if !pours {
				op = &hzv1.PatchOp{Op: &hzv1.PatchOp_SetWaterMl{SetWaterMl: int32(o.WaterML)}}
				break
			}
			op = &hzv1.PatchOp{Op: &hzv1.PatchOp_SetWater{SetWater: &hzv1.WaterPour{ContainerId: o.ContainerID, Fraction: o.Fraction, Ml: int32(o.WaterML)}}}
		case domain.OpEatenAt:
			op = &hzv1.PatchOp{Op: &hzv1.PatchOp_SetEatenAt{SetEatenAt: Ts(o.EatenAt)}}
		case domain.OpDescription:
			op = &hzv1.PatchOp{Op: &hzv1.PatchOp_SetDescription{SetDescription: o.Text}}
		case domain.OpConfidence:
			op = &hzv1.PatchOp{Op: &hzv1.PatchOp_SetConfidence{SetConfidence: ConfidenceToProto(o.Confidence)}}
		default:
			continue
		}
		out = append(out, op)
	}
	return out
}

// patchesToProto is the stored patches of the chips of a proposal as the app gets them, parallel to labels:
// each one tried on the proposal as it is now; one that fits carries its id, ops and the totals after it,
// one that does not (an item it names was removed by hand since, or there was none) only its label, id ""
// (that chip asks the AI). No stored patches at all (a draft from before ADR-0004) = an empty list. pours: the
// app applies set_water (knowsPours); else a pour goes as set_water_ml.
func patchesToProto(labels []string, patches []domain.Patch, proposal *domain.MealEntry, pours bool) []*hzv1.DraftPatch {
	if len(patches) == 0 || proposal == nil {
		return nil
	}
	out := make([]*hzv1.DraftPatch, 0, len(labels))
	for i, label := range labels {
		dp := &hzv1.DraftPatch{Label: label}
		if i < len(patches) && patches[i].Usable() {
			p := patches[i]
			if len(p.Ops) == 0 {
				// The default option of a question: answering it changes nothing.
				dp.Id = p.ID
				dp.Totals = MacrosOf(proposal.TotalKcal, proposal.TotalProteinG, proposal.TotalFatG, proposal.TotalCarbsG, proposal.TotalFiberG)
			} else if after, err := domain.ApplyPatch(*proposal, p); err == nil {
				dp.Id = p.ID
				dp.Ops = patchOpsToProto(p.Ops, pours)
				dp.Totals = MacrosOf(after.TotalKcal, after.TotalProteinG, after.TotalFatG, after.TotalCarbsG, after.TotalFiberG)
			}
		}
		out = append(out, dp)
	}
	return out
}
