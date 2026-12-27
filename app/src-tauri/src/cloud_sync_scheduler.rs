//! Native-only scheduler coordinator. Feature-gated by the app's module
//! registration. No network, account secrets, filesystem paths or writer
//! authority. The runner must still check its live native scope/lease before
//! every publication, and call `finish` only after the worker actually exits.
use ipixly_core::cloud_schedule::{Decision, Lane, Lease, Wait};
pub(crate) use ipixly_core::cloud_schedule::{Finish, Kind, Readiness};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
const MAX_BINDINGS: usize = 32;

/// Assembled by the trusted native registry, not deserialized from a WebView.
/// `scope` identifies the physical archive+source scope, not a display path.
#[derive(Clone)]
pub(crate) struct BindingPlan {
    pub(crate) binding: String,
    pub(crate) scope: [u8; 32],
    pub(crate) epoch: u64,
    pub(crate) enabled: bool,
    pub(crate) paused: bool,
    pub(crate) readiness: Readiness,
    /// Only a durable complete audit receipt for this exact current scope.
    pub(crate) last_complete_age_seconds: Option<u64>,
}
impl BindingPlan {
    fn valid(&self) -> bool {
        self.binding.len() == 64
            && self
                .binding
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            && self.binding.bytes().any(|b| b != b'0')
            && self.scope != [0; 32]
            && self.epoch > 0
    }
    fn same_identity(&self, other: &Self) -> bool {
        self.binding == other.binding && self.scope == other.scope && self.epoch == other.epoch
    }
    fn matches(&self, scope: [u8; 32], epoch: u64) -> bool {
        self.scope == scope && self.epoch == epoch
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ScheduleError {
    InvalidPlan,
    DuplicateBinding,
    Capacity,
    Exhausted,
    Unavailable,
}
/// Opaque native claim. Clone permits a worker/cancellation observer to retain
/// the same token, not mint another claim. No serde/debug payload.
#[derive(Clone)]
pub(crate) struct RunLease {
    binding: String,
    scope: [u8; 32],
    epoch: u64,
    serial: u64,
    generation: u64,
    kind: Kind,
    cancel: Arc<AtomicBool>,
}
impl RunLease {
    pub(crate) fn binding(&self) -> &str {
        &self.binding
    }
    pub(crate) fn scope(&self) -> [u8; 32] {
        self.scope
    }
    pub(crate) fn epoch(&self) -> u64 {
        self.epoch
    }
    pub(crate) fn kind(&self) -> Kind {
        self.kind
    }
    pub(crate) fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
    }
    fn same(&self, x: &Self) -> bool {
        self.serial == x.serial
            && self.generation == x.generation
            && self.binding == x.binding
            && self.scope == x.scope
            && self.epoch == x.epoch
            && Arc::ptr_eq(&self.cancel, &x.cancel)
    }
}
struct Entry {
    plan: BindingPlan,
    lane: Lane,
    generation: u64,
    manual_pending: bool,
    last_started: u64,
    last_wait: Wait,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum StopCause {
    Replaced,
    Removed,
    Disabled,
    Paused,
    Archive,
    Network,
    Reauthenticate,
}
struct Active {
    public: RunLease,
    policy: Lease,
    stop: Option<StopCause>,
}
impl Active {
    fn stop(&mut self, cause: StopCause) {
        // Cancellation is latched for the whole operation. Becoming ready
        // again before it exits never resurrects a stale transfer.
        if self.stop.is_none() {
            self.stop = Some(cause);
        }
        self.public.cancel.store(true, Ordering::Release);
    }
}
#[derive(Default)]
struct Inner {
    entries: BTreeMap<String, Entry>,
    active: Option<Active>,
    generation: u64,
    serial: u64,
    last_now: u64,
}
impl Inner {
    fn clock(&mut self, now: u64) -> u64 {
        self.last_now = self.last_now.max(now);
        self.last_now
    }
    fn generation(&mut self) -> Option<u64> {
        self.generation = self.generation.checked_add(1)?;
        Some(self.generation)
    }
    fn replace(
        &mut self,
        now: u64,
        plan: BindingPlan,
        was_present: bool,
    ) -> Result<(), ScheduleError> {
        let generation = self.generation().ok_or(ScheduleError::Exhausted)?;
        if let Some(a) = self
            .active
            .as_mut()
            .filter(|a| a.public.binding == plan.binding)
        {
            a.stop(StopCause::Replaced);
        }
        let mut lane = Lane::new(
            now,
            plan.epoch,
            plan.enabled,
            plan.last_complete_age_seconds,
        );
        lane.set_paused(plan.paused);
        // A changed native authorization is a new scope, not the old audit.
        // Start fresh as soon as its own readiness permits; initial startup
        // registrations retain Lane's sixty-second first-check delay.
        if was_present {
            lane.request_full();
        }
        let key = plan.binding.clone();
        self.entries.insert(
            key,
            Entry {
                plan,
                lane,
                generation,
                manual_pending: false,
                last_started: 0,
                last_wait: Wait::NotDue,
            },
        );
        Ok(())
    }
    fn upsert(&mut self, now: u64, plan: BindingPlan) -> Result<(), ScheduleError> {
        let key = plan.binding.clone();
        let Some(entry) = self.entries.get_mut(&key) else {
            return self.replace(now, plan, false);
        };
        if !entry.plan.same_identity(&plan) {
            return self.replace(now, plan, true);
        }
        let before = &entry.plan;
        let resume = (!before.enabled && plan.enabled)
            || (before.paused && !plan.paused)
            || (!before.readiness.archive_exact && plan.readiness.archive_exact);
        let regained_session =
            !before.readiness.session_available && plan.readiness.session_available;
        entry.lane.set_enabled(plan.enabled);
        entry.lane.set_paused(plan.paused);
        if regained_session {
            entry.lane.authenticated();
        }
        if resume || regained_session {
            entry.lane.request_full();
        }
        let cause = if !plan.enabled {
            Some(StopCause::Disabled)
        } else if plan.paused {
            Some(StopCause::Paused)
        } else if !plan.readiness.archive_exact {
            Some(StopCause::Archive)
        } else if !plan.readiness.session_available {
            Some(StopCause::Reauthenticate)
        } else if !plan.readiness.network_ready {
            Some(StopCause::Network)
        } else {
            None
        };
        entry.plan = plan;
        if let Some(a) = self.active.as_mut().filter(|a| a.public.binding == key) {
            if let Some(c) = cause {
                a.stop(c);
            }
        }
        Ok(())
    }
}
/// One global provider worker at a time (hence at most one per binding), to
/// avoid parallel native sessions/competing archive writers. Different idle
/// bindings keep independent policy lanes; explicitly requested work gets
/// priority followed by least-recently-served due background lanes.
#[derive(Default)]
pub(crate) struct CloudScheduler {
    inner: Mutex<Inner>,
}
impl CloudScheduler {
    pub(crate) fn register(&self, now: u64, plan: BindingPlan) -> Result<(), ScheduleError> {
        if !plan.valid() {
            return Err(ScheduleError::InvalidPlan);
        }
        let mut i = self.inner.lock().map_err(|_| ScheduleError::Unavailable)?;
        if !i.entries.contains_key(&plan.binding) && i.entries.len() >= MAX_BINDINGS {
            return Err(ScheduleError::Capacity);
        }
        let now = i.clock(now);
        i.upsert(now, plan)
    }
    /// Only call with a complete, successful native registry enumeration.
    /// Unreachable/failed registry reads must not masquerade as an empty list.
    /// All plans validate before any state changes; removed running operations
    /// retain the global slot until their actual worker exits.
    pub(crate) fn reconcile(&self, now: u64, plans: Vec<BindingPlan>) -> Result<(), ScheduleError> {
        if plans.len() > MAX_BINDINGS {
            return Err(ScheduleError::Capacity);
        }
        let mut keys = BTreeSet::new();
        for p in &plans {
            if !p.valid() {
                return Err(ScheduleError::InvalidPlan);
            }
            if !keys.insert(p.binding.clone()) {
                return Err(ScheduleError::DuplicateBinding);
            }
        }
        let mut i = self.inner.lock().map_err(|_| ScheduleError::Unavailable)?;
        let needed = plans
            .iter()
            .filter(|p| {
                i.entries
                    .get(&p.binding)
                    .is_none_or(|e| !e.plan.same_identity(p))
            })
            .count() as u64;
        i.generation
            .checked_add(needed)
            .ok_or(ScheduleError::Exhausted)?;
        let now = i.clock(now);
        if let Some(a) = i.active.as_mut() {
            if !keys.contains(&a.public.binding) {
                a.stop(StopCause::Removed);
            }
        }
        i.entries.retain(|id, _| keys.contains(id));
        for plan in plans {
            i.upsert(now, plan)?;
        }
        Ok(())
    }
    pub(crate) fn request_manual(&self, binding: &str, scope: [u8; 32], epoch: u64) -> bool {
        let Ok(mut i) = self.inner.lock() else {
            return false;
        };
        let Some(e) = i.entries.get_mut(binding) else {
            return false;
        };
        if !e.plan.matches(scope, epoch) || !e.plan.enabled || e.plan.paused {
            return false;
        }
        e.manual_pending = true;
        e.lane.request_full();
        true
    }
    /// Trusted native successful authentication event, not a UI checkbox.
    pub(crate) fn authenticated(&self, binding: &str, scope: [u8; 32], epoch: u64) -> bool {
        let Ok(mut i) = self.inner.lock() else {
            return false;
        };
        let Some(e) = i.entries.get_mut(binding) else {
            return false;
        };
        if !e.plan.matches(scope, epoch) {
            return false;
        }
        e.plan.readiness.session_available = true;
        e.lane.authenticated();
        e.lane.request_full();
        true
    }
    /// Atomic due+start: no two background callers can claim the same work.
    /// Call every five seconds with monotonic elapsed seconds. If spawning
    /// fails, explicitly finish this claim as Temporary; do not drop it.
    pub(crate) fn start_due(&self, now: u64) -> Option<RunLease> {
        let mut i = self.inner.lock().ok()?;
        let now = i.clock(now);
        if i.active.is_some() {
            return None;
        }
        let serial = i.serial.checked_add(1)?;
        let mut order: Vec<_> = i
            .entries
            .iter()
            .map(|(id, e)| (!e.manual_pending, e.last_started, id.clone()))
            .collect();
        order.sort();
        for (_, _, id) in order {
            let e = i.entries.get_mut(&id)?;
            match e.lane.poll(now, e.plan.readiness) {
                Decision::Wait(w) => e.last_wait = w,
                Decision::Start(policy) => {
                    let public = RunLease {
                        binding: id,
                        scope: e.plan.scope,
                        epoch: e.plan.epoch,
                        serial,
                        generation: e.generation,
                        kind: policy.kind,
                        cancel: Arc::new(AtomicBool::new(false)),
                    };
                    e.manual_pending = false;
                    e.last_started = serial;
                    e.last_wait = Wait::Running;
                    i.serial = serial;
                    i.active = Some(Active {
                        public: public.clone(),
                        policy,
                        stop: None,
                    });
                    return Some(public);
                }
            }
        }
        None
    }
    /// Most recently evaluated wait reason (not a persisted sync receipt).
    pub(crate) fn wait_reason(&self, binding: &str) -> Option<Wait> {
        let i = self.inner.lock().ok()?;
        let e = i.entries.get(binding)?;
        if !e.plan.enabled {
            return Some(Wait::Disabled);
        }
        if e.plan.paused {
            return Some(Wait::Paused);
        }
        if !e.plan.readiness.archive_exact {
            return Some(Wait::Archive);
        }
        if !e.plan.readiness.session_available {
            return Some(Wait::Reauthenticate);
        }
        if !e.plan.readiness.network_ready {
            return Some(Wait::Network);
        }
        if i.active
            .as_ref()
            .is_some_and(|a| a.public.binding == binding && a.public.generation == e.generation)
        {
            return Some(Wait::Running);
        }
        Some(e.last_wait)
    }
    /// Exact claim only. Clear the global slot once the worker has truly
    /// settled. An old/removed/replaced attempt never updates the new lane.
    /// True means the real worker result was accepted (not cancelled/stale);
    /// false on an exact cancelled claim still releases its settled slot.
    pub(crate) fn finish(&self, now: u64, claim: &RunLease, result: Finish) -> bool {
        let Ok(mut i) = self.inner.lock() else {
            return false;
        };
        let now = i.clock(now);
        if !i.active.as_ref().is_some_and(|a| a.public.same(claim)) {
            return false;
        }
        let a = i.active.take().expect("exact active claim");
        let Some(e) = i.entries.get_mut(claim.binding()) else {
            return false;
        };
        if e.generation != claim.generation || !e.plan.matches(claim.scope, claim.epoch) {
            return false;
        }
        let effective = match a.stop {
            Some(StopCause::Replaced | StopCause::Removed) => return false,
            Some(StopCause::Disabled | StopCause::Paused) => Finish::Cancelled,
            Some(StopCause::Archive) => Finish::ArchiveUnavailable,
            Some(StopCause::Network) => Finish::Temporary {
                retry_after_seconds: None,
            },
            Some(StopCause::Reauthenticate) => Finish::Reauthenticate,
            None => result,
        };
        let settled = e.lane.finish(now, a.policy, effective);
        // If a native session was explicitly restored while this cancelled
        // old worker was draining, do not re-mark the new session expired.
        if a.stop == Some(StopCause::Reauthenticate) && e.plan.readiness.session_available {
            e.lane.authenticated();
            e.lane.request_full();
        }
        e.last_wait = if !e.plan.enabled {
            Wait::Disabled
        } else if e.plan.paused {
            Wait::Paused
        } else if !e.plan.readiness.archive_exact {
            Wait::Archive
        } else if !e.plan.readiness.session_available
            || matches!(effective, Finish::Reauthenticate)
                && !(a.stop == Some(StopCause::Reauthenticate)
                    && e.plan.readiness.session_available)
        {
            Wait::Reauthenticate
        } else if !e.plan.readiness.network_ready {
            Wait::Network
        } else {
            Wait::NotDue
        };
        settled && a.stop.is_none()
    }
    /// Shutdown is not a completed receipt. Caller must wait for its worker.
    pub(crate) fn stop_all(&self) {
        if let Ok(mut i) = self.inner.lock() {
            if let Some(a) = i.active.as_mut() {
                a.stop(StopCause::Removed);
            }
            i.entries.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ready() -> Readiness {
        Readiness {
            archive_exact: true,
            network_ready: true,
            session_available: true,
        }
    }
    fn plan(id: char, epoch: u64) -> BindingPlan {
        BindingPlan {
            binding: id.to_string().repeat(64),
            scope: [id as u8; 32],
            epoch,
            enabled: true,
            paused: false,
            readiness: ready(),
            last_complete_age_seconds: None,
        }
    }
    fn begin(s: &CloudScheduler, t: u64, id: char, kind: Kind) -> RunLease {
        let a = s.start_due(t).unwrap();
        assert_eq!(a.binding(), id.to_string().repeat(64));
        assert_eq!(a.kind(), kind);
        a
    }
    #[test]
    fn startup_light_full_incomplete_and_continuation() {
        let s = CloudScheduler::default();
        let mut p = plan('a', 1);
        p.last_complete_age_seconds = Some(0);
        s.register(0, p.clone()).unwrap();
        assert!(s.start_due(59).is_none());
        let a = begin(&s, 60, 'a', Kind::Lightweight);
        assert!(s.finish(
            70,
            &a,
            Finish::Checked {
                full_complete: false
            }
        ));
        s.register(71, p.clone()).unwrap();
        assert!(s.start_due(669).is_none());
        let a = begin(&s, 670, 'a', Kind::Lightweight);
        assert!(s.finish(
            671,
            &a,
            Finish::Checked {
                full_complete: false
            }
        ));
        let a = begin(&s, 21600, 'a', Kind::Full);
        assert!(s.finish(21601, &a, Finish::More { advanced: true }));
        assert!(s.start_due(21602).is_none());
        let a = begin(&s, 21603, 'a', Kind::Full);
        assert!(s.finish(
            21604,
            &a,
            Finish::Checked {
                full_complete: false
            }
        ));
        let a = begin(&s, 23404, 'a', Kind::Full);
        assert!(s.finish(
            23405,
            &a,
            Finish::Checked {
                full_complete: true
            }
        ));
    }
    #[test]
    fn manual_priority_global_serial_and_fairness() {
        let s = CloudScheduler::default();
        let a = plan('a', 1);
        let b = plan('b', 1);
        s.reconcile(0, vec![a.clone(), b.clone()]).unwrap();
        assert!(s.request_manual(&b.binding, b.scope, b.epoch));
        let run = begin(&s, 60, 'b', Kind::Full);
        assert!(s.start_due(60).is_none());
        assert!(s.finish(
            61,
            &run,
            Finish::Checked {
                full_complete: true
            }
        ));
        let run = begin(&s, 61, 'a', Kind::Full);
        assert!(!s.finish(
            62,
            &run.clone_with_wrong_serial(),
            Finish::Checked {
                full_complete: true
            }
        ));
        assert!(s.start_due(62).is_none());
        assert!(s.finish(
            62,
            &run,
            Finish::Checked {
                full_complete: true
            }
        ));
        assert!(!s.finish(
            62,
            &run,
            Finish::Checked {
                full_complete: true
            }
        ));
    }
    #[test]
    fn archive_switch_same_epoch_latches_cancellation_and_old_worker_never_settles_new() {
        let s = CloudScheduler::default();
        let a = plan('a', 1);
        s.register(0, a.clone()).unwrap();
        let old = begin(&s, 60, 'a', Kind::Full);
        let mut changed = a.clone();
        changed.scope = [9; 32];
        s.register(61, changed).unwrap();
        assert!(old.cancelled());
        s.register(62, a.clone()).unwrap();
        assert!(s.start_due(62).is_none());
        assert!(!s.finish(
            63,
            &old,
            Finish::Checked {
                full_complete: true
            }
        ));
        let next = begin(&s, 63, 'a', Kind::Full);
        assert!(next.scope() == a.scope && next.epoch() == 1);
        assert!(!next.cancelled());
    }
    #[test]
    fn removal_pause_archive_loss_and_immutable_claim() {
        let s = CloudScheduler::default();
        let mut a = plan('a', 1);
        s.register(0, a.clone()).unwrap();
        let old = begin(&s, 60, 'a', Kind::Full);
        a.readiness.archive_exact = false;
        s.register(61, a.clone()).unwrap();
        assert!(old.cancelled());
        a.readiness.archive_exact = true;
        s.register(62, a.clone()).unwrap();
        assert!(s.start_due(62).is_none());
        assert!(!s.finish(
            63,
            &old,
            Finish::Checked {
                full_complete: true
            }
        ));
        assert!(s.start_due(122).is_none());
        let next = begin(&s, 123, 'a', Kind::Full);
        a.paused = true;
        s.register(124, a.clone()).unwrap();
        assert!(next.cancelled());
        assert!(!s.finish(
            125,
            &next,
            Finish::Checked {
                full_complete: true
            }
        ));
        assert!(!s.request_manual(&a.binding, a.scope, a.epoch));
        a.paused = false;
        s.register(126, a.clone()).unwrap();
        let run = begin(&s, 126, 'a', Kind::Full);
        s.reconcile(127, vec![]).unwrap();
        assert!(run.cancelled());
        s.register(128, a).unwrap();
        assert!(s.start_due(128).is_none());
        assert!(!s.finish(
            129,
            &run,
            Finish::Checked {
                full_complete: true
            }
        ));
        assert!(s.start_due(187).is_none());
        begin(&s, 188, 'a', Kind::Full);
    }
    #[test]
    fn auth_retry_and_monotonic_clock() {
        let s = CloudScheduler::default();
        let a = plan('a', 1);
        s.register(100, a.clone()).unwrap();
        let run = begin(&s, 160, 'a', Kind::Full);
        assert!(s.finish(161, &run, Finish::Reauthenticate));
        s.register(162, a.clone()).unwrap();
        assert!(s.start_due(1000).is_none());
        assert!(s.authenticated(&a.binding, a.scope, 1));
        let run = begin(&s, 1000, 'a', Kind::Full);
        assert!(s.finish(
            1001,
            &run,
            Finish::Temporary {
                retry_after_seconds: Some(60)
            }
        ));
        assert!(s.request_manual(&a.binding, a.scope, 1));
        assert!(s.start_due(1059).is_none());
        assert!(s.start_due(100).is_none());
        begin(&s, 1061, 'a', Kind::Full);
    }
    #[test]
    fn network_loss_latches_cancel_and_retries_without_false_completion() {
        let s = CloudScheduler::default();
        let mut a = plan('a', 1);
        s.register(0, a.clone()).unwrap();
        let run = begin(&s, 60, 'a', Kind::Full);
        a.readiness.network_ready = false;
        s.register(61, a.clone()).unwrap();
        assert!(run.cancelled());
        assert_eq!(s.wait_reason(&a.binding), Some(Wait::Network));
        a.readiness.network_ready = true;
        s.register(62, a.clone()).unwrap();
        assert!(s.start_due(62).is_none());
        assert!(!s.finish(
            63,
            &run,
            Finish::Checked {
                full_complete: true
            }
        ));
        assert!(s.start_due(67).is_none());
        begin(&s, 68, 'a', Kind::Full);
    }
    #[test]
    fn renewed_native_session_while_old_worker_drains_is_not_marked_expired() {
        let s = CloudScheduler::default();
        let mut a = plan('a', 1);
        s.register(0, a.clone()).unwrap();
        let run = begin(&s, 60, 'a', Kind::Full);
        a.readiness.session_available = false;
        s.register(61, a.clone()).unwrap();
        assert!(run.cancelled());
        assert_eq!(s.wait_reason(&a.binding), Some(Wait::Reauthenticate));
        assert!(s.authenticated(&a.binding, a.scope, a.epoch));
        assert!(!s.finish(
            62,
            &run,
            Finish::Checked {
                full_complete: true
            }
        ));
        begin(&s, 62, 'a', Kind::Full);
    }
    #[test]
    fn invalid_reconcile_does_not_cancel_running_and_concurrent_claim_is_unique() {
        let s = Arc::new(CloudScheduler::default());
        let a = plan('a', 1);
        s.register(0, a.clone()).unwrap();
        assert_eq!(
            s.reconcile(1, vec![a.clone(), a.clone()]),
            Err(ScheduleError::DuplicateBinding)
        );
        let threads: Vec<_> = (0..16)
            .map(|_| {
                let s = s.clone();
                std::thread::spawn(move || s.start_due(60))
            })
            .collect();
        let mut claims: Vec<_> = threads
            .into_iter()
            .filter_map(|t| t.join().unwrap())
            .collect();
        assert_eq!(claims.len(), 1);
        let claim = claims.pop().unwrap();
        assert!(!claim.cancelled());
        s.stop_all();
        assert!(claim.cancelled());
        assert!(!s.finish(61, &claim, Finish::Cancelled));
    }
    impl RunLease {
        fn clone_with_wrong_serial(&self) -> Self {
            let mut r = self.clone();
            r.serial += 1;
            r
        }
    }
}
