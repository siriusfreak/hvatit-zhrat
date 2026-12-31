//! «Что приготовить» (S41) over `RecipeService`: the remainder and the week's purchases when the screen opens,
//! then the suggestions (the AI's deadline: the server gives the model 2 min). A refused ask (the norm used up,
//! nothing edible in the receipts, no consent) shows the server's words under the thread; a lost connection says
//! so, and the words typed come back to nothing lost: the person sends them again.

use gpui::Context;
use hz_core::pb;

use super::{LiveApp, map};

impl LiveApp {
    pub(super) fn load_recipe_context(&mut self, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        let api = core.api.clone();
        let fut = async move { api.recipe_context().await };
        self.call(cx, fut, move |a, res, cx| match res {
            Ok(r) => {
                let ctx = map::recipe_context(r.remaining.as_ref(), &r.purchases, r.targets_set);
                a.stores.recipe.update(cx, |s, cx| s.set_context(ctx, cx));
            }
            Err(e) => {
                let err = map::load_error(&e);
                a.stores
                    .recipe
                    .update(cx, |s, cx| s.context_failed(err, cx));
            }
        });
    }

    pub(super) fn suggest_recipe(
        &mut self,
        pantry: String,
        use_purchases: bool,
        follow_up: String,
        previous: String,
        cx: &mut Context<Self>,
    ) {
        let Some(core) = self.core() else { return };
        let api = core.api.clone();
        let req = pb::SuggestRecipeRequest {
            pantry,
            use_purchases,
            follow_up,
            previous,
        };
        let fut = async move { api.suggest_recipe(req).await };
        self.call(cx, fut, move |a, res, cx| match res {
            Ok(r) => {
                let targets = a
                    .stores
                    .recipe
                    .read(cx)
                    .context()
                    .is_none_or(|c| c.targets_set);
                let remaining = r
                    .remaining
                    .as_ref()
                    .map(|m| map::recipe_context(Some(m), &[], targets));
                a.stores
                    .recipe
                    .update(cx, |s, cx| s.answered(r.text, remaining, cx));
            }
            Err(e) => {
                let msg = map::load_error(&e).message;
                a.stores.recipe.update(cx, |s, cx| s.failed(msg, cx));
            }
        });
    }
}
