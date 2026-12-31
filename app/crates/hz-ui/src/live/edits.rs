//! Instant edits of drafts (docs/app/ADR-0004-instant-edits.md): the chips and answers that carry their
//! correction, the edits by hand of S16 / S22 / S42, «Отменить», and splitting photos off a draft.
//!
//! The inbox store shows an edit at once; here it goes to the server — one edit of a draft at a time, each with
//! the version the previous one produced and a `client_op_id` of its own (a repeat after a lost answer returns
//! the result again: no connection or no answer is retried a few times with that same id before the card falls
//! back to the server's copy). The answer replaces the guess. `STALE_VERSION` (the AI or another device changed the
//! draft) drops the edits still waiting and shows the draft as it is now; any other failure puts the card back
//! with the server's words. A server older than ADR-0004 answers `UNIMPLEMENTED`: remembered for this sign-in,
//! and the edits go the old way (a chip re-runs the AI, an edit by hand is sent as words).

use std::collections::VecDeque;

use gpui::Context;
use hz_core::{api::Code, patch, pb};

use super::{LiveApp, map, rpc};
use crate::{icons::Ic, model::edit::DraftEdit, stores::Intent};

/// One edit waiting for (or on) its way.
#[derive(Clone, Debug)]
pub(crate) struct Queued {
    pub op: u64,
    pub edit: DraftEdit,
    pub op_id: String,
    /// Sends that got no answer (offline, a timeout): the server may have applied it, so it goes again with
    /// the same `op_id` (the server answers a repeat with the draft as it is).
    pub tries: u32,
}

/// How often an edit is sent again with its `op_id` after no answer, and the first wait (doubled each time).
const EDIT_RETRIES: u32 = 3;
const EDIT_RETRY_MS: u64 = 1000;

/// The edits of each draft, oldest first; the first is on its way when `busy`.
#[derive(Default)]
pub(crate) struct EditQueues {
    pub queues: std::collections::HashMap<i64, VecDeque<Queued>>,
    pub busy: std::collections::HashSet<i64>,
    /// The versions this device's edits moved a draft through: (the version they started from, the version
    /// now). A confirm or a split asked with any of them goes with the newest.
    pub chain: std::collections::HashMap<i64, (i32, i32)>,
    /// A confirm asked while edits of the draft were on their way: sent once they are answered.
    pub confirm_after: std::collections::HashSet<i64>,
}

/// What an edit asks of the server.
enum Call {
    Patch(pb::apply_draft_patch_request::Which),
    Undo,
}

impl LiveApp {
    /// The newest version of draft `id` when `version` is one this device's edits moved it through.
    pub(super) fn fresh_version(&self, id: i64, version: i32) -> i32 {
        match self.edits.chain.get(&id) {
            Some((from, to)) if (*from..=*to).contains(&version) => *to,
            _ => version,
        }
    }

    /// Draft `id` is confirmed once its edits are answered; till then it is sent as far as the screens go: its card
    /// does not come back.
    pub(super) fn confirm_later(&mut self, id: i64) {
        self.edits.confirm_after.insert(id);
        self.inbox.sent.insert(id);
    }

    /// The confirm waiting for the edits of draft `id` is given up (it would confirm something else than the person
    /// saw): the card is back. False: there was none.
    fn cancel_later(&mut self, id: i64, cx: &mut Context<Self>) -> bool {
        if !self.edits.confirm_after.remove(&id) {
            return false;
        }
        self.inbox.sent.remove(&id);
        self.stores
            .today
            .update(cx, |t, cx| t.confirm_failed(id, cx));
        true
    }

    /// Edits of draft `id` are on their way.
    pub(super) fn edits_busy(&self, id: i64) -> bool {
        self.edits.busy.contains(&id) || self.edits.queues.get(&id).is_some_and(|q| !q.is_empty())
    }

    pub(super) fn edit_draft(&mut self, id: i64, op: u64, edit: DraftEdit, cx: &mut Context<Self>) {
        if self.no_instant {
            self.edit_the_old_way(id, &edit, cx);
            self.stores
                .inbox
                .update(cx, |s, cx| s.edit_failed(id, None, cx));
            return;
        }
        self.edits.queues.entry(id).or_default().push_back(Queued {
            op,
            edit,
            op_id: uuid::Uuid::new_v4().to_string(),
            tries: 0,
        });
        self.next_edit(id, cx);
    }

    /// What the edit asks of the server's copy `d`: a chip or an answer by its id when the server still has it
    /// at that place, else its ops.
    fn call_of(&self, d: &pb::Draft, edit: &DraftEdit) -> Option<Call> {
        use pb::apply_draft_patch_request::Which;
        let ops = |ops: Vec<pb::PatchOp>| Some(Call::Patch(Which::Patch(patch::of(ops))));
        match edit {
            DraftEdit::Chip { label, patch } => {
                let at = d
                    .refinements
                    .iter()
                    .position(|r| map::clean(r) == *label)
                    .and_then(|i| d.refinement_patches.get(i))
                    .filter(|p| !p.id.is_empty());
                match at {
                    Some(p) => Some(Call::Patch(Which::PatchId(p.id.clone()))),
                    None => ops(patch.ops.clone()),
                }
            }
            DraftEdit::Answer {
                option,
                label,
                patch,
            } => {
                let q = d.question.as_ref();
                let same = q
                    .and_then(|q| q.options.get(*option))
                    .is_some_and(|o| map::clean(o) == *label);
                let p = q
                    .and_then(|q| q.option_patches.get(*option))
                    .filter(|p| same && !p.id.is_empty());
                match p {
                    Some(p) => Some(Call::Patch(Which::PatchId(p.id.clone()))),
                    None if patch.ops.is_empty() => None,
                    None => ops(patch.ops.clone()),
                }
            }
            DraftEdit::Ops { ops: o, .. } => ops(o.clone()),
            DraftEdit::Time { day, at } => {
                let ms = map::instant(*day, *at, &self.tz())?;
                ops(vec![patch::eaten_at(ms)])
            }
            DraftEdit::Undo => Some(Call::Undo),
        }
    }

    /// Sends the next edit of draft `id` when none is on its way.
    fn next_edit(&mut self, id: i64, cx: &mut Context<Self>) {
        if self.edits.busy.contains(&id) {
            return;
        }
        let Some(core) = self.core() else { return };
        let Some(q) = self.edits.queues.get(&id).and_then(|q| q.front()).cloned() else {
            self.edits.queues.remove(&id);
            if self.edits.confirm_after.contains(&id) {
                match self.inbox.drafts.get(&id).map(|d| d.version) {
                    Some(v) => {
                        self.edits.confirm_after.remove(&id);
                        self.confirm_draft(id, v, cx);
                    }
                    // Gone on the server meanwhile.
                    None => {
                        self.cancel_later(id, cx);
                        self.publish(cx);
                    }
                }
            }
            return;
        };
        let Some(d) = self.inbox.drafts.get(&id).cloned() else {
            self.drop_edits(id, None, cx);
            return;
        };
        let version = d.version;
        let Some(call) = self.call_of(&d, &q.edit) else {
            // Nothing to send (the default answer): done as it is.
            self.edit_answered(id, q.op, version, Ok((None, false)), cx);
            return;
        };
        self.edits.busy.insert(id);
        let op = q.op;
        self.stores
            .inbox
            .update(cx, |s, _| s.edit_sent(op, version));
        log::info!("live: instant edit of a draft ({})", q.edit.name());
        match call {
            Call::Patch(which) => {
                let req = pb::ApplyDraftPatchRequest {
                    draft_id: id,
                    version,
                    client_op_id: q.op_id.clone(),
                    which: Some(which),
                };
                let fut = rpc!(core, capture.apply_draft_patch(req));
                self.call(cx, fut, move |a, res, cx| {
                    a.edit_answered(id, op, version, res.map(|r| (r.draft, r.duplicate)), cx)
                });
            }
            Call::Undo => {
                let req = pb::UndoDraftPatchRequest {
                    draft_id: id,
                    version,
                    client_op_id: q.op_id.clone(),
                };
                let fut = rpc!(core, capture.undo_draft_patch(req));
                self.call(cx, fut, move |a, res, cx| {
                    a.edit_answered(id, op, version, res.map(|r| (r.draft, false)), cx)
                });
            }
        }
    }

    fn edit_answered(
        &mut self,
        id: i64,
        op: u64,
        sent_with: i32,
        res: Result<(Option<pb::Draft>, bool), hz_core::api::ApiError>,
        cx: &mut Context<Self>,
    ) {
        self.edits.busy.remove(&id);
        match res {
            Ok((draft, _duplicate)) => {
                if let Some(q) = self.edits.queues.get_mut(&id) {
                    q.retain(|x| x.op != op);
                }
                if let Some(d) = draft {
                    let now = d.version;
                    let from = match self.edits.chain.get(&id) {
                        Some((from, to)) if *to == sent_with => *from,
                        _ => sent_with,
                    };
                    self.edits.chain.insert(id, (from, now));
                    // The time is in the proposal now: nothing to carry into the confirm.
                    self.eaten_at.remove(&id);
                    self.upsert(d);
                }
                self.publish(cx);
                self.stores.inbox.update(cx, |s, cx| s.edit_done(op, cx));
                self.next_edit(id, cx);
            }
            Err(e) if e.code == Code::Unimplemented => {
                // A server before ADR-0004: this edit and the ones waiting go the old way.
                log::info!("live: the server has no instant edits; corrections go to the AI");
                self.no_instant = true;
                self.stores.inbox.update(cx, |s, _| s.instant = false);
                let waiting: Vec<Queued> = self
                    .edits
                    .queues
                    .remove(&id)
                    .map(Vec::from)
                    .unwrap_or_default();
                self.cancel_later(id, cx);
                for q in waiting {
                    self.edit_the_old_way(id, &q.edit, cx);
                }
                self.stores
                    .inbox
                    .update(cx, |s, cx| s.edit_failed(id, None, cx));
                self.publish(cx);
            }
            Err(e) if e.has_reason(pb::Reason::StaleVersion) => {
                let before = self
                    .inbox
                    .drafts
                    .get(&id)
                    .and_then(|d| d.proposal.as_ref())
                    .and_then(|m| m.totals)
                    .map(|t| t.kcal.round() as i64)
                    .unwrap_or(0);
                self.drop_edits(id, None, cx);
                self.refetch_stale(id, before, cx);
            }
            Err(e) if e.has_reason(pb::Reason::NothingToUndo) => {
                self.drop_edits(id, Some(e.message), cx);
                self.refetch(id, cx);
            }
            Err(e) if e.is_offline() => {
                // No answer: the server may have applied it. Again with the same op id, then the server's copy.
                let tries = self
                    .edits
                    .queues
                    .get_mut(&id)
                    .and_then(|q| q.iter_mut().find(|x| x.op == op))
                    .map(|x| {
                        x.tries += 1;
                        x.tries
                    });
                match tries {
                    Some(n) if n <= EDIT_RETRIES => {
                        log::info!("live: an instant edit got no answer, try {n} again");
                        let wait = std::time::Duration::from_millis(EDIT_RETRY_MS << (n - 1));
                        cx.spawn(async move |this, cx| {
                            cx.background_executor().timer(wait).await;
                            let _ = this.update(cx, |a, cx| a.next_edit(id, cx));
                        })
                        .detach();
                    }
                    _ => {
                        self.drop_edits(
                            id,
                            Some(
                                t!(
                                    "нет связи — правка могла не дойти. Показываю черновик, как он на сервере.",
                                    "no connection — the edit may not have arrived. Showing the draft as the server has it."
                                )
                                .to_string(),
                            ),
                            cx,
                        );
                        self.refetch(id, cx);
                    }
                }
            }
            Err(e) => self.drop_edits(id, Some(e.message), cx),
        }
    }

    /// The edits of draft `id` waiting or on their way are given up; the card shows the server's copy.
    fn drop_edits(&mut self, id: i64, message: Option<String>, cx: &mut Context<Self>) {
        self.edits.queues.remove(&id);
        self.edits.busy.remove(&id);
        let confirm = self.cancel_later(id, cx);
        self.publish(cx);
        self.stores
            .inbox
            .update(cx, |s, cx| s.edit_failed(id, message, cx));
        if confirm {
            self.info(
                Ic::TriangleAlert,
                t!(
                    "Черновик не записан: проверь его ещё раз",
                    "The draft wasn't saved: check it again"
                ),
                cx,
            );
        }
    }

    /// The server's copy of draft `id`, read again.
    fn refetch(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        let fut = rpc!(
            core,
            capture.get_draft(pb::GetDraftRequest { draft_id: id })
        );
        self.call(cx, fut, move |a, res, cx| {
            if let Ok(r) = res
                && let Some(d) = r.draft
            {
                a.upsert(d);
            }
            a.publish(cx);
        });
    }

    /// An edit for a server without instant edits: a chip or an answer re-runs the AI with its words; an edit by
    /// hand goes to the AI as words; a time waits for the confirm (`ConfirmDraft.eaten_at`).
    fn edit_the_old_way(&mut self, id: i64, edit: &DraftEdit, cx: &mut Context<Self>) {
        let Some(d) = self.inbox.drafts.get(&id).cloned() else {
            return;
        };
        let version = d.version;
        match edit {
            DraftEdit::Chip { label, .. } => {
                match d.refinements.iter().position(|r| map::clean(r) == *label) {
                    Some(i) => self.apply_refinement(id, version, i, cx),
                    None => self.amend_draft(id, version, label.clone(), cx),
                }
            }
            DraftEdit::Answer { option, .. } => self.answer_question(id, version, *option, cx),
            DraftEdit::Ops { words, .. } if !words.trim().is_empty() => {
                self.amend_draft(id, version, words.clone(), cx);
            }
            DraftEdit::Ops { .. } | DraftEdit::Undo => {}
            DraftEdit::Time { day, at } => {
                if let Some(ms) = map::instant(*day, *at, &self.tz()) {
                    self.eaten_at.insert(id, ms);
                }
            }
        }
    }

    /// «Отдельно» / «Отделить фото»: the photos of a join leave the draft for one of their own.
    pub(super) fn detach_photos(&mut self, id: i64, join_id: String, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        let req = pb::DetachDraftPhotosRequest {
            draft_id: id,
            join_id,
            photo_keys: vec![],
            client_group_id: uuid::Uuid::new_v4().to_string(),
        };
        let fut = rpc!(core, capture.detach_draft_photos(req));
        self.call(cx, fut, move |a, res, cx| match res {
            Ok(r) => {
                for d in [r.draft, r.detached].into_iter().flatten() {
                    a.upsert(d);
                }
                a.publish(cx);
                a.info(
                    Ic::Images,
                    t!(
                        "Отделил фото — у них свой черновик",
                        "Split off — the photos have a draft of their own"
                    ),
                    cx,
                );
            }
            Err(e) if e.code == Code::Unimplemented => a.error(
                t!(
                    "Этот сервер пока не умеет отделять фото.",
                    "This server can't split photos off yet."
                ),
                cx,
            ),
            Err(e) => a.error(e.message, cx),
        });
    }

    /// S42: `SearchFoods`; a server without it gets «Ввести вручную» only.
    pub(super) fn search_foods(&mut self, query: String, seq: u64, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        if self.no_search {
            self.stores
                .meals
                .update(cx, |m, cx| m.set_foods(seq, Err(None), cx));
            return;
        }
        let req = pb::SearchFoodsRequest { query, limit: 20 };
        let fut = rpc!(core, diary.search_foods(req));
        self.call(cx, fut, move |a, res, cx| {
            let out = match res {
                Ok(r) => Ok(r.foods.iter().filter_map(map::food).collect()),
                Err(e) if e.code == Code::Unimplemented => {
                    a.no_search = true;
                    Err(None)
                }
                Err(e) => Err(Some(map::load_error(&e).message)),
            };
            a.stores.meals.update(cx, |m, cx| m.set_foods(seq, out, cx));
        });
    }

    /// The sign-in changed: what the last server could not do is asked again.
    pub(super) fn reset_capabilities(&mut self, cx: &mut Context<Self>) {
        self.no_instant = false;
        self.no_search = false;
        self.edits = EditQueues::default();
        self.stores.inbox.update(cx, |s, _| s.instant = true);
    }

    /// An intent of this module; false: not one of them.
    pub(super) fn edit_intent(&mut self, intent: &Intent, cx: &mut Context<Self>) -> bool {
        match intent {
            Intent::EditDraft { id, op, edit, .. } => self.edit_draft(*id, *op, edit.clone(), cx),
            Intent::DetachPhotos { id, join_id } => self.detach_photos(*id, join_id.clone(), cx),
            Intent::SearchFoods { query, seq } => self.search_foods(query.clone(), *seq, cx),
            _ => return false,
        }
        true
    }
}
