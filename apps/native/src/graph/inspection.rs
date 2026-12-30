//! All editor preflights share one lane. Replacing or cancelling the
//! foreground handle invalidates queued work, even for identical drafts.
use super::*;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

pub(crate) struct Pending {
    _work: Task<()>,
    cancelled: Arc<AtomicBool>,
}
impl Drop for Pending {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

pub(crate) type Lane = Arc<async_lock::Mutex<()>>;

impl Studio {
    pub(crate) fn cancel_inspection(&mut self, cx: &mut Context<Self>) {
        if self.graph.checking.take().is_some() {
            self.notice.done("已取消检查，草稿和运行记录未更改");
            cx.notify();
        }
    }

    pub(crate) fn inspect_draft<T: Send + 'static>(
        &mut self,
        compute: impl FnOnce(&Workspace, &Workflow, &AtomicBool) -> T + Send + 'static,
        apply: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.graph.checking = None;
        let gate = self.graph.inspections.clone();
        let ws = self.ws.clone();
        let draft = self.graph.draft.clone();
        let page = self.page;
        let cancelled = Arc::new(AtomicBool::new(false));
        let token = cancelled.clone();
        let task = cx.spawn_in(w, async move |this, cx| {
            let active = token.clone();
            let done = cx
                .background_spawn(async move {
                    let _guard = gate.lock().await;
                    if active.load(Ordering::Acquire) {
                        return None;
                    }
                    let result = compute(&ws, &draft, &active);
                    Some((ws, draft, result))
                })
                .await;
            let Some((ws, draft, result)) = done else {
                return;
            };
            if token.load(Ordering::Acquire) {
                return;
            }
            let _ = this.update_in(cx, move |s, w, cx| {
                if !s
                    .graph
                    .checking
                    .as_ref()
                    .is_some_and(|pending| Arc::ptr_eq(&pending.cancelled, &token))
                {
                    return;
                }
                s.graph.checking = None;
                cx.notify();
                if s.page == page
                    && s.busy.is_none()
                    && s.editor.is_none()
                    && s.guide.is_none()
                    && s.find.is_none()
                    && s.files.is_none()
                    && s.monitor.panel.is_none()
                    && !s.confirm.active()
                    && Arc::ptr_eq(&ws, &s.ws)
                    && draft == s.graph.draft
                {
                    apply(s, result, w, cx);
                }
            });
        });
        self.graph.checking = Some(Pending {
            _work: task,
            cancelled,
        });
        cx.notify();
    }
}
