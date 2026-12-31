#[path = r"..\..\..\src\history.rs"]
pub mod history;
#[path = r"..\..\..\src\measurement.rs"]
pub mod measurement;
#[path = r"..\..\..\src\network.rs"]
pub mod network;

pub mod consent {
    use crate::measurement::Plan;
    use anyhow::{Context, Result, ensure};
    use std::time::{Duration, Instant};

    pub struct Confirmed(Plan);

    impl Confirmed {
        pub fn plan(&self) -> Plan {
            self.0
        }
    }

    #[derive(Default)]
    pub struct Gate {
        id: u64,
        pending: Option<(Plan, bool, Instant)>,
    }

    impl Gate {
        pub fn review(&mut self, plan: Plan, save: bool) -> u64 {
            self.id += 1;
            self.pending = Some((plan, save, Instant::now()));
            self.id
        }

        pub fn dismiss(&mut self) {
            self.pending = None;
        }

        pub fn accept(&mut self, id: u64) -> Result<(Confirmed, bool)> {
            let (plan, save, started) = self.pending.take().context("Review a test first.")?;
            ensure!(
                id == self.id && started.elapsed() < Duration::from_secs(300),
                "This review expired. Review your options again."
            );
            Ok((Confirmed(plan), save))
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn approval_is_bound_to_the_reviewed_plan_once() {
            let mut gate = Gate::default();
            let plan = Plan {
                upload: false,
                ..Default::default()
            };
            let old = gate.review(Plan::default(), true);
            gate.review(plan, false);
            assert!(gate.accept(old).is_err());
            let current = gate.review(plan, false);
            let (approved, save) = gate.accept(current).unwrap();
            assert_eq!(approved.plan(), plan);
            assert!(!save);
            assert!(gate.accept(current).is_err());
            let next = gate.review(plan, true);
            gate.dismiss();
            assert!(gate.accept(next).is_err());
        }
    }
}
