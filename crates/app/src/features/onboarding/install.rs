//! Actions: looking at the machine again, running installs (one or the
//! "Install everything" queue) with a streamed log, and finishing.

use gpui_kit::*;

use super::checks::{install_plan, is_ok, push_lines, with_registry};
use super::{OnboardingEvent, OnboardingView, Probe, hold_setup};
use crate::features::setup::{self, CheckId, Fix};

impl OnboardingView {
    pub(super) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.pending_retry = None;
        self.checking = true;
        self.look(cx);
        cx.notify();
    }

    /// Retry on a failed row: look at the machine again first, installing
    /// only if the row still fails.
    pub(super) fn retry(&mut self, id: CheckId, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        self.checking = true;
        self.rechecking = Some(id);
        self.pending_retry = Some(id);
        self.look(cx);
        cx.notify();
    }

    fn look(&mut self, cx: &mut Context<Self>) {
        // Explicit recheck ("Check again"), Retry, or post-install refresh
        // must not reuse a stale cached `--version` answer (e.g. a PATH
        // wrapper whose underlying checkout or PATH `pi` changed).
        pi_rpc::forget_versions();
        let words = setup::Words::read(cx);
        #[cfg(test)]
        let fake = self.test_probe.clone();
        self._probe = cx.spawn(async move |this, cx| {
            let probe = cx
                .background_executor()
                .spawn(async move {
                    #[cfg(test)]
                    if let Some(fake) = fake {
                        return fake();
                    }
                    Probe::run(&words)
                })
                .await;
            let _ = this.update(cx, |this, cx| this.apply(probe, cx));
        });
    }

    pub(super) fn apply(&mut self, probe: Probe, cx: &mut Context<Self>) {
        self.checking = false;
        self.rechecking = None;
        self.platform = Some(probe.platform);
        self.first_run = probe.first_run;
        let mut checks = probe.checks;
        if let Some(answer) = &self.registry_sign_in {
            with_registry(&mut checks, answer);
        }
        self.checks = Some(checks);
        let mut recovered = false;
        if let Some(id) = self.pending_retry.take() {
            let still_needed = self.checks.as_deref().is_some_and(|checks| {
                checks
                    .iter()
                    .any(|c| c.id == id && c.fix == Fix::Auto && !is_ok(c))
            });
            if still_needed {
                self.install(id, cx);
            } else {
                // Retry found the row healthy without installing: the
                // workspace still needs to hear it, as when an install ends.
                recovered = self
                    .checks
                    .as_deref()
                    .is_some_and(|checks| checks.iter().any(|c| c.id == id && is_ok(c)));
                if self
                    .failure
                    .as_ref()
                    .is_some_and(|(failed, _)| *failed == id)
                {
                    self.failure = None;
                    if self.log_for == Some(id) {
                        self.log_for = None;
                    }
                }
            }
        }
        let announce = std::mem::take(&mut self.announce);
        if recovered || announce {
            cx.emit(OnboardingEvent::Installed);
        }
        self.next_queued(cx);
        if self.installing.is_none() {
            // The queue is done: agent backends may start now.
            self.hold = None;
        }
        cx.notify();
    }

    /// Start the next queued install that is still needed.
    fn next_queued(&mut self, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        while let Some(id) = self.queue.pop_front() {
            let needed = self.checks.as_deref().is_some_and(|checks| {
                checks
                    .iter()
                    .any(|c| c.id == id && c.fix == Fix::Auto && !is_ok(c))
            });
            if needed {
                self.install(id, cx);
                return;
            }
        }
    }

    pub(super) fn install_all(&mut self, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        let Some(checks) = &self.checks else { return };
        self.queue = install_plan(checks);
        self.failure = None;
        self.next_queued(cx);
    }

    /// Run `setup::install` on the background executor, streaming its output
    /// into the row, then look at the machine again.
    pub(super) fn install(&mut self, id: CheckId, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        self.installing = Some(id);
        self.log_for = Some(id);
        self.log.clear();
        self.failure = None;
        let (tx, rx) = async_channel::unbounded::<String>();
        let hold = self.hold.get_or_insert_with(|| hold_setup(cx)).clone();
        let words = setup::Words::read(cx);
        #[cfg(test)]
        let fake = self.test_install.clone();
        self._job = cx.spawn(async move |this, cx| {
            let work = cx.background_executor().spawn(async move {
                // Until the install returns, even if this screen closes.
                let _hold = hold;
                let log = move |line: String| {
                    let _ = tx.send_blocking(line);
                };
                #[cfg(test)]
                if let Some(fake) = fake {
                    return fake(id);
                }
                // `log` (and the sender) drops when this returns, which ends
                // the stream below.
                setup::install(id, &log, &words)
            });
            while let Ok(first) = rx.recv().await {
                let mut chunk = first;
                while let Ok(more) = rx.try_recv() {
                    chunk.push('\n');
                    chunk.push_str(&more);
                }
                let alive = this.update(cx, |this, cx| {
                    push_lines(&mut this.log, &chunk);
                    this.log_scroll.scroll_to_bottom();
                    cx.notify();
                });
                if alive.is_err() {
                    return;
                }
            }
            let result = work.await;
            let _ = this.update(cx, |this, cx| this.finished(id, result, cx));
        });
        cx.notify();
    }

    fn finished(&mut self, id: CheckId, result: Result<(), String>, cx: &mut Context<Self>) {
        self.installing = None;
        match result {
            Ok(()) => {
                self.announce = true;
                self.rechecking = Some(id);
            }
            Err(message) => {
                self.failure = Some((id, message));
                self.log_scroll.scroll_to_bottom();
                self.queue.clear();
            }
        }
        self.refresh(cx);
    }

    pub(super) fn finish(&mut self, cx: &mut Context<Self>) {
        setup::mark_done();
        cx.emit(OnboardingEvent::Close);
    }
}
