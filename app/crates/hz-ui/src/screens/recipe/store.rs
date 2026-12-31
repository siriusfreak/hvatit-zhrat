//! What «Что приготовить» holds (S41): the remainder and the purchases (`GetRecipeContext`, asked whenever the
//! screen opens: the day moves on) and the [`Thread`] of asks and answers. The core answers with
//! [`RecipeStore::set_context`], [`RecipeStore::answered`] and [`RecipeStore::failed`].

use std::rc::Rc;

use gpui::Context;

use super::model::{RecipeContext, Thread};
use crate::stores::{Backend, Intent, LoadError};

pub struct RecipeStore {
    context: Option<RecipeContext>,
    /// `GetRecipeContext` is on its way.
    loading: bool,
    load_error: Option<LoadError>,
    pub thread: Thread,
    backend: Rc<dyn Backend>,
}

impl RecipeStore {
    pub fn new(backend: Rc<dyn Backend>) -> Self {
        Self {
            context: None,
            loading: false,
            load_error: None,
            thread: Thread::default(),
            backend,
        }
    }

    pub fn context(&self) -> Option<&RecipeContext> {
        self.context.as_ref()
    }

    pub fn load_error(&self) -> Option<&LoadError> {
        self.load_error.as_ref()
    }

    /// Nothing is known yet: the screen shows a skeleton.
    pub fn is_loading(&self) -> bool {
        self.context.is_none() && self.load_error.is_none()
    }

    /// S41 opened (or «Повторить»): the remainder is asked for anew, unless it is on its way.
    pub fn open(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        self.loading = true;
        self.load_error = None;
        cx.notify();
        self.backend.send(Intent::LoadRecipeContext, cx);
    }

    pub fn set_context(&mut self, ctx: RecipeContext, cx: &mut Context<Self>) {
        self.loading = false;
        self.load_error = None;
        self.context = Some(ctx);
        cx.notify();
    }

    pub fn context_failed(&mut self, e: LoadError, cx: &mut Context<Self>) {
        self.loading = false;
        // What is known stays on screen; only nothing known shows the reason.
        if self.context.is_none() {
            self.load_error = Some(e);
        }
        cx.notify();
    }

    /// The composer: what is at home, or a follow-up once an answer is on screen.
    pub fn say(&mut self, text: &str, voice: Option<u32>, cx: &mut Context<Self>) {
        if let Some(i) = self.thread.say(text, voice) {
            cx.notify();
            self.backend.send(i, cx);
        }
    }

    /// «Из купленного».
    pub fn from_purchases(&mut self, cx: &mut Context<Self>) {
        if let Some(i) = self
            .thread
            .from_purchases(t!("Из того, что купил", "From what I bought"))
        {
            cx.notify();
            self.backend.send(i, cx);
        }
    }

    /// The AI's answer; `remaining` is today's remainder it was made for (the purchases stay as they were).
    pub fn answered(
        &mut self,
        text: String,
        remaining: Option<RecipeContext>,
        cx: &mut Context<Self>,
    ) {
        self.thread.answered(text);
        if let (Some(r), Some(c)) = (remaining, self.context.as_mut()) {
            let purchases = std::mem::take(&mut c.purchases);
            *c = RecipeContext { purchases, ..r };
        }
        cx.notify();
    }

    pub fn failed(&mut self, message: String, cx: &mut Context<Self>) {
        self.thread.failed(message);
        cx.notify();
    }

    /// «Другой запрос».
    pub fn restart(&mut self, cx: &mut Context<Self>) {
        self.thread.restart();
        cx.notify();
    }

    /// The gallery: a known remainder and a thread as it would be.
    pub fn stage(&mut self, ctx: Option<RecipeContext>, thread: Thread, cx: &mut Context<Self>) {
        self.context = ctx;
        self.loading = false;
        self.load_error = None;
        self.thread = thread;
        cx.notify();
    }
}
