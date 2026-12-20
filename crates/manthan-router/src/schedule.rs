//! The order in which the requests waiting for one model get a slot. Pure bookkeeping: no time,
//! no locks.
//!
//! The highest priority class goes first, but a class that was passed over [`MAX_PASSED_OVER`]
//! times gets the next slot. Inside a class users take turns, one request each.

use std::collections::{BTreeMap, HashMap, VecDeque};

use manthan_protocol::ids::UserId;
use manthan_protocol::manthan::Priority;

/// Slots that may go to higher classes before a waiting lower class gets one.
pub const MAX_PASSED_OVER: u32 = 8;

const CLASSES: usize = 3;

/// The waiting requests, by id. Ids must grow with arrival.
#[derive(Clone, Debug, Default)]
pub struct Schedule {
    /// Highest priority first.
    classes: [Class; CLASSES],
}

#[derive(Clone, Debug, Default)]
struct Class {
    arrival: BTreeMap<u64, UserId>,
    by_user: HashMap<UserId, VecDeque<u64>>,
    /// Users with waiting requests; the first one is next. Newcomers join at the end.
    rotation: VecDeque<UserId>,
    passed_over: u32,
}

const fn index(priority: Priority) -> usize {
    match priority {
        Priority::Interactive => 0,
        Priority::Agent => 1,
        Priority::Batch => 2,
    }
}

impl Schedule {
    /// Adds a request.
    pub fn push(&mut self, id: u64, priority: Priority, user: UserId) {
        let class = &mut self.classes[index(priority)];
        class.arrival.insert(id, user);
        let waiting = class.by_user.entry(user).or_default();
        if waiting.is_empty() {
            class.rotation.push_back(user);
        }
        waiting.push_back(id);
    }

    /// Takes a request out. `false` = it was not waiting.
    pub fn remove(&mut self, id: u64) -> bool {
        self.classes.iter_mut().any(|c| c.remove(id).is_some())
    }

    /// Requests waiting.
    pub fn len(&self) -> usize {
        self.classes.iter().map(|c| c.arrival.len()).sum()
    }

    /// Takes the request that gets the next slot. `fair` = users take turns, else first come,
    /// first served inside a class.
    pub fn pop(&mut self, fair: bool) -> Option<u64> {
        let chosen = self.next_class()?;
        for (i, class) in self.classes.iter_mut().enumerate() {
            if i == chosen || class.arrival.is_empty() {
                class.passed_over = 0;
            } else if i > chosen {
                class.passed_over += 1;
            }
        }
        self.classes[chosen].pop(fair)
    }

    fn next_class(&self) -> Option<usize> {
        let waiting = || (0..CLASSES).filter(|&i| !self.classes[i].arrival.is_empty());
        let passed_over = |i: &usize| self.classes[*i].passed_over;
        waiting()
            .rev()
            .filter(|i| passed_over(i) >= MAX_PASSED_OVER)
            .max_by_key(passed_over)
            .or_else(|| waiting().next())
    }

    /// All waiting requests in the order `pop` would return them if nothing else arrived.
    pub fn order(&self, fair: bool) -> Vec<u64> {
        let mut rest = self.clone();
        std::iter::from_fn(|| rest.pop(fair)).collect()
    }
}

impl Class {
    fn remove(&mut self, id: u64) -> Option<UserId> {
        let user = self.arrival.remove(&id)?;
        if let Some(waiting) = self.by_user.get_mut(&user) {
            waiting.retain(|w| *w != id);
            if waiting.is_empty() {
                self.by_user.remove(&user);
                self.rotation.retain(|u| *u != user);
            }
        }
        Some(user)
    }

    fn pop(&mut self, fair: bool) -> Option<u64> {
        let id = if fair {
            *self.by_user.get(self.rotation.front()?)?.front()?
        } else {
            *self.arrival.first_key_value()?.0
        };
        let user = self.remove(id)?;
        if let Some(turn) = self.rotation.iter().position(|u| *u == user) {
            self.rotation.remove(turn);
            self.rotation.push_back(user);
        }
        Some(id)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use pretty_assertions::assert_eq;
    use proptest::prelude::*;
    use uuid::Uuid;

    use super::*;
    use Priority::{Agent, Batch, Interactive};

    fn user(n: u128) -> UserId {
        UserId::from_uuid(Uuid::from_u128(n))
    }

    fn schedule(requests: &[(Priority, u128)]) -> Schedule {
        let mut s = Schedule::default();
        for (id, (priority, who)) in (0..).zip(requests) {
            s.push(id, *priority, user(*who));
        }
        s
    }

    #[test]
    fn users_take_turns_or_first_come_first_served() {
        let i = Interactive;
        let s = schedule(&[(i, 1), (i, 1), (i, 1), (i, 2), (i, 3), (i, 2)]);
        assert_eq!(s.order(true), [0, 3, 4, 1, 5, 2]);
        assert_eq!(s.order(false), [0, 1, 2, 3, 4, 5]);
    }

    #[test]
    fn a_user_who_comes_back_joins_at_the_end() {
        let mut s = schedule(&[(Interactive, 1), (Interactive, 2), (Interactive, 2)]);
        assert_eq!(s.pop(true), Some(0));
        s.push(3, Interactive, user(1));
        assert_eq!(s.order(true), [1, 3, 2]);
        assert!(s.remove(3));
        assert!(!s.remove(3));
        assert_eq!((s.order(true), s.len()), (vec![1, 2], 2));
    }

    #[test]
    fn lower_classes_wait_but_do_not_starve() {
        let mut requests = vec![(Batch, 1), (Agent, 1)];
        requests.extend([(Interactive, 2); 30]);
        let order = schedule(&requests).order(true);
        let at = |id| order.iter().position(|o| *o == id).unwrap();
        let limit = MAX_PASSED_OVER as usize;
        assert_eq!((at(2), at(1), at(0)), (0, limit, limit + 1));
        let order = schedule(&[(Batch, 1), (Agent, 1), (Interactive, 1)]).order(true);
        assert_eq!(order, [2, 1, 0]);
    }

    fn priority() -> impl Strategy<Value = Priority> {
        prop_oneof![Just(Interactive), Just(Agent), Just(Batch)]
    }

    #[derive(Clone, Debug)]
    enum Op {
        Push(Priority, u128),
        Cancel(prop::sample::Index),
        Pop,
    }

    fn op() -> impl Strategy<Value = Op> {
        prop_oneof![
            4 => (priority(), 0..5_u128).prop_map(|(p, u)| Op::Push(p, u)),
            1 => any::<prop::sample::Index>().prop_map(Op::Cancel),
            3 => Just(Op::Pop),
        ]
    }

    proptest! {
        /// Against a plain list: nothing is lost or served twice, nobody in a class is served
        /// twice while somebody else there waits for a first turn, and no class waits too long.
        #[test]
        fn every_request_gets_a_fair_turn(ops in prop::collection::vec(op(), 1..200)) {
            let mut s = Schedule::default();
            // (id, class, user)
            let mut waiting: Vec<(u64, Priority, u128)> = Vec::new();
            // Who was served while this user waited for a turn.
            let mut served_since: HashMap<(Priority, u128), HashSet<u128>> = HashMap::new();
            let mut class_waits: HashMap<Priority, u32> = HashMap::new();
            for (id, op) in (0..).zip(ops) {
                match op {
                    Op::Push(p, u) => {
                        s.push(id, p, user(u));
                        waiting.push((id, p, u));
                    }
                    Op::Cancel(which) => if !waiting.is_empty() {
                        let (id, ..) = waiting.remove(which.index(waiting.len()));
                        prop_assert!(s.remove(id));
                    },
                    Op::Pop => {
                        let next = s.order(true).first().copied();
                        let got = s.pop(true);
                        prop_assert_eq!(got, next);
                        prop_assert_eq!(got.is_none(), waiting.is_empty());
                        let Some(got) = got else { continue };
                        let at = waiting.iter().position(|w| w.0 == got).unwrap();
                        let (_, class, who) = waiting.remove(at);
                        served_since.remove(&(class, who));
                        class_waits.remove(&class);
                        let others: HashSet<u128> = waiting
                            .iter()
                            .filter(|w| w.1 == class && w.2 != who)
                            .map(|w| w.2)
                            .collect();
                        for u in others {
                            let first = served_since.entry((class, u)).or_default().insert(who);
                            prop_assert!(first, "{who} had two turns while {u} waited");
                        }
                        for p in [Interactive, Agent, Batch] {
                            if p != class && waiting.iter().any(|w| w.1 == p) {
                                let n = class_waits.entry(p).or_default();
                                *n += 1;
                                prop_assert!(*n <= MAX_PASSED_OVER + 2, "{p:?} starves");
                            } else {
                                class_waits.remove(&p);
                            }
                        }
                    }
                }
                served_since.retain(|(p, u), _| waiting.iter().any(|w| w.1 == *p && w.2 == *u));
                prop_assert_eq!(s.len(), waiting.len());
            }
            let mut left = s.order(false);
            left.sort_unstable();
            prop_assert_eq!(left, waiting.iter().map(|w| w.0).collect::<Vec<_>>());
        }
    }
}
