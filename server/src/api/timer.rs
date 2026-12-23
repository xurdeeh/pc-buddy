//! One in-memory timer per serving API. No background work or periodic polling when idle.
use super::{action_with_permit, Api, ACTION_GATE};
use serde::Serialize;
use std::{
    sync::{Arc, Mutex, Weak},
    time::{Duration, Instant},
};
use tokio::sync::oneshot;
use windows_sys::Win32::System::WindowsProgramming::{
    QueryInterruptTimePrecise, QueryUnbiasedInterruptTimePrecise,
};

#[derive(Debug, Serialize)]
pub struct PowerTimerView {
    pub action: String,
    pub remaining_seconds: u64,
}

/// Difference between Windows interrupt time (includes system sleep) and its unbiased
/// counterpart (excludes it). A wide sampling window is uncertain: fail closed.
fn suspend_epoch() -> Option<u64> {
    let (mut before, mut awake, mut after) = (0, 0, 0);
    unsafe {
        QueryInterruptTimePrecise(&mut before);
        QueryUnbiasedInterruptTimePrecise(&mut awake);
        QueryInterruptTimePrecise(&mut after);
    }
    (after.checked_sub(before)? <= 100_000)
        .then(|| (before + (after - before) / 2).saturating_sub(awake))
}
struct Pending {
    id: Arc<()>,
    action: String,
    due: Instant,
    epoch: u64,
    // Removing the timer wakes the sleeping task immediately, including on retirement.
    _cancel: oneshot::Sender<()>,
}
impl Pending {
    fn valid(&self, now: Instant, epoch: Option<u64>) -> bool {
        epoch.is_some_and(|e| self.epoch.abs_diff(e) <= 500_000)
            && now.saturating_duration_since(self.due) <= Duration::from_secs(3)
    }
}
#[derive(Default)]
pub(super) struct TimerSlot(Mutex<Option<Pending>>);

impl TimerSlot {
    pub(super) fn view(&self) -> Option<PowerTimerView> {
        let mut slot = self.0.lock().ok()?;
        let p = slot.as_ref()?;
        let now = Instant::now();
        if !p.valid(now, suspend_epoch()) {
            slot.take();
            return None;
        }
        let left = p.due.saturating_duration_since(now);
        Some(PowerTimerView {
            action: p.action.clone(),
            remaining_seconds: left.as_secs() + u64::from(left.subsec_nanos() != 0),
        })
    }
    pub(super) fn cancel(&self) -> bool {
        self.0.lock().is_ok_and(|mut s| s.take().is_some())
    }
    fn clear_if(&self, id: &Arc<()>) {
        if let Ok(mut s) = self.0.lock() {
            if s.as_ref().is_some_and(|p| Arc::ptr_eq(&p.id, id)) {
                s.take();
            }
        }
    }
    /// Linearization point against cancel/replacement. A canceled or stale timer never runs.
    fn claim(&self, id: &Arc<()>, now: Instant, epoch: Option<u64>) -> Option<String> {
        let mut s = self.0.lock().ok()?;
        let p = s.as_ref()?;
        if !Arc::ptr_eq(&p.id, id) || now < p.due {
            return None;
        }
        let p = s.take()?;
        p.valid(now, epoch).then_some(p.action)
    }
}
static LOCAL: Mutex<Option<Weak<Api>>> = Mutex::new(None);
pub(super) fn register_local(api: &Arc<Api>) {
    if let Ok(mut slot) = LOCAL.lock() {
        if let Some(old) = slot.replace(Arc::downgrade(api)).and_then(|w| w.upgrade()) {
            old.retire();
        }
    }
}
fn local() -> Option<Arc<Api>> {
    LOCAL.lock().ok()?.as_ref()?.upgrade().filter(|a| a.live())
}
pub fn active_power_timer() -> Option<PowerTimerView> {
    local()?.timer.view()
}
pub fn cancel_local_power_timer() -> bool {
    local().is_some_and(|api| api.timer.cancel())
}

impl Api {
    pub(super) fn schedule_timer(
        self: &Arc<Self>,
        name: String,
        seconds: u32,
        runtime: tokio::runtime::Handle,
        deadline: Instant,
    ) -> Result<(), String> {
        if !super::power_allowed(&name, Some(seconds)) {
            return Err("invalid_action".into());
        }
        let due = Instant::now() + Duration::from_secs(u64::from(seconds));
        self.arm_timer(name, due, runtime, deadline, crate::pc::power_before)
    }
    fn arm_timer<F>(
        self: &Arc<Self>,
        name: String,
        due: Instant,
        runtime: tokio::runtime::Handle,
        deadline: Instant,
        effect: F,
    ) -> Result<(), String>
    where
        F: FnOnce(&str, bool, Instant) -> Result<(), String> + Send + 'static,
    {
        let now = Instant::now();
        let epoch = suspend_epoch().ok_or("clock_unavailable")?;
        let (cancel, mut stopped) = oneshot::channel();
        let id = Arc::new(());
        {
            let mut slot = self.timer.0.lock().map_err(|_| "timer_unavailable")?;
            if !self.live() || Instant::now() >= deadline {
                return Err("action_unconfirmed".into());
            }
            if slot.as_ref().is_some_and(|p| p.valid(now, Some(epoch))) {
                return Err("timer_active".into());
            }
            *slot = Some(Pending {
                id: id.clone(),
                action: name,
                due,
                epoch,
                _cancel: cancel,
            });
        }
        let weak = Arc::downgrade(self);
        runtime.spawn(async move {
            tokio::select! { biased; _=&mut stopped=>return, _=tokio::time::sleep_until(due.into())=>{} }
            let Some(api) = weak.upgrade() else { return };
            let hard_deadline = due + Duration::from_secs(3);
            // Validate current LAN in the same bounded OS action worker as immediate requests.
            // Re-check the cancel token/epoch after this (potentially slow) validation.
            let ref_api = api.clone();
            let cookie = id.clone();
            // Only a due timer may wait for a busy gate; immediate API actions still fail fast.
            // Cancellation drops the waiter, and a delayed worker never outlives the original deadline.
            let permit = tokio::select! {
                biased;
                _ = &mut stopped => return,
                res = tokio::time::timeout_at(hard_deadline.into(), ACTION_GATE.acquire()) => match res {
                    Ok(Ok(permit)) => permit,
                    _ => { api.timer.clear_if(&id); return; }
                },
            };
            let origin = api.clone();
            let _ = action_with_permit(permit, api.clone(), hard_deadline, move || origin.valid_origin(), move || {
                if !ref_api.live() {
                    return Err("action_unconfirmed".into());
                }
                let op = ref_api
                    .timer
                    .claim(&cookie, Instant::now(), suspend_epoch())
                    .ok_or("timer_cancelled")?;
                if !ref_api.live() {
                    return Err("action_unconfirmed".into());
                }
                effect(&op, ref_api.mode == super::Mode::DryRun, hard_deadline)
            })
            .await;
            // No retries after dispatch, expiration, or failed origin/epoch validation.
            api.timer.clear_if(&id);
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cancellation_and_replacement_are_identity_bound() {
        let s = TimerSlot::default();
        let due = Instant::now();
        let mk = |id: Arc<()>| Pending {
            id,
            action: "sleep".into(),
            due,
            epoch: 7,
            _cancel: oneshot::channel().0,
        };
        let first = Arc::new(());
        let second = Arc::new(());
        *s.0.lock().unwrap() = Some(mk(first.clone()));
        assert!(s.cancel());
        assert!(s.claim(&first, due, Some(7)).is_none());
        *s.0.lock().unwrap() = Some(mk(second.clone()));
        s.clear_if(&first);
        assert!(s.claim(&first, due, Some(7)).is_none());
        assert_eq!(s.claim(&second, due, Some(7)).as_deref(), Some("sleep"));
        assert!(s.claim(&second, due, Some(7)).is_none());
    }
    #[test]
    fn suspend_late_or_unknown_clock_discards_pending_action() {
        let s = TimerSlot::default();
        let due = Instant::now();
        let id = Arc::new(());
        for (now, epoch) in [
            (due, Some(10_000_000)),
            (due + Duration::from_secs(4), Some(0)),
            (due, None),
        ] {
            *s.0.lock().unwrap() = Some(Pending {
                id: id.clone(),
                action: "restart".into(),
                due,
                epoch: 0,
                _cancel: oneshot::channel().0,
            });
            assert!(s.claim(&id, now, epoch).is_none());
            assert!(!s.cancel());
        }
    }
    #[test]
    fn short_fixture_expiry_calls_injected_device_once_and_cancel_calls_nothing() {
        let _isolated = super::super::CONTROL_TEST.lock().unwrap();
        let rt = crate::server::runtime().unwrap();
        rt.block_on(async {
            let a = Api::new("fixture", super::super::Mode::DryRun);
            for cancel in [true, false] {
                let (tx, rx) = oneshot::channel::<String>();
                let now = Instant::now();
                a.arm_timer(
                    "restart".into(),
                    now + Duration::from_millis(45),
                    rt.handle().clone(),
                    now + Duration::from_secs(2),
                    move |name, dry, _deadline| {
                        assert!(dry);
                        tx.send(name.to_owned())
                            .map_err(|_| "fixture closed".into())
                    },
                )
                .unwrap();
                if cancel {
                    assert!(a.timer.cancel());
                }
                let result = tokio::time::timeout(Duration::from_secs(2), rx)
                    .await
                    .unwrap();
                if cancel {
                    assert!(result.is_err())
                } else {
                    assert_eq!(result.unwrap(), "restart");
                }
                assert!(a.timer.view().is_none());
            }
        });
    }
    #[test]
    fn due_timer_waits_for_a_short_action_but_never_catches_up_after_deadline() {
        let _isolated = super::super::CONTROL_TEST.lock().unwrap();
        let rt = crate::server::runtime().unwrap();
        rt.block_on(async {
            let a = Api::new("fixture", super::super::Mode::DryRun);
            for release_gate_early in [true, false] {
                let held = super::super::ACTION_GATE.acquire().await.unwrap();
                let (tx, mut rx) = oneshot::channel::<()>();
                let now = Instant::now();
                a.arm_timer(
                    "sleep".into(),
                    now,
                    rt.handle().clone(),
                    now + Duration::from_secs(2),
                    move |_name, dry, _deadline| {
                        assert!(dry);
                        tx.send(()).map_err(|_| "closed".into())
                    },
                )
                .unwrap();
                if release_gate_early {
                    // The gate was already held before insertion and remains held beyond expiry.
                    assert!(tokio::time::timeout(Duration::from_millis(100), &mut rx)
                        .await
                        .is_err());
                    drop(held);
                    tokio::time::timeout(Duration::from_secs(2), rx)
                        .await
                        .unwrap()
                        .unwrap();
                } else {
                    // Sender is dropped when the hard deadline expires, without running effect.
                    let result = tokio::time::timeout(Duration::from_secs(5), rx)
                        .await
                        .unwrap();
                    assert!(result.is_err());
                    assert!(Instant::now() >= now + Duration::from_secs(3));
                    drop(held);
                }
                assert!(a.timer.view().is_none());
            }
        });
    }
    #[test]
    fn one_timer_retirement_and_fresh_status() {
        let rt = crate::server::runtime().unwrap();
        let a = Api::new("fixture", super::super::Mode::DryRun);
        let deadline = Instant::now() + Duration::from_secs(3);
        a.schedule_timer("shutdown".into(), 60, rt.handle().clone(), deadline)
            .unwrap();
        let v = a.metrics();
        assert_eq!(v["power_timer"]["action"], "shutdown");
        assert!(v["power_timer"]["remaining_seconds"]
            .as_u64()
            .is_some_and(|n| (59..=60).contains(&n)));
        assert_eq!(
            a.schedule_timer("restart".into(), 60, rt.handle().clone(), deadline)
                .unwrap_err(),
            "timer_active"
        );
        a.retire();
        assert!(a.metrics()["power_timer"].is_null());
        assert!(a
            .schedule_timer("shutdown".into(), 60, rt.handle().clone(), deadline)
            .is_err());
    }
}
