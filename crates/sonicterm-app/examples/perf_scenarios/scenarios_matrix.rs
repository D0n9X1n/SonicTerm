//! Explicit hosted cells built from the full S2, S3 and S13 plans, outside the catalog.

use super::{plan, Driver, Plan, Step, Workload};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MatrixCell {
    panes: usize,
    load: &'static str,
}

impl MatrixCell {
    pub(crate) fn parse(name: &str) -> Option<Self> {
        let (count, load) = name.split_once(':')?;
        let panes = [1, 2, 4, 8, 16, 32].into_iter().find(|value| value.to_string() == count)?;
        let load = match load {
            "quiet" => "quiet",
            "one" if panes > 1 => "one",
            "multiple" if panes > 2 => "multiple",
            "all" => "all",
            "control-S2" if panes == 1 => "control-S2",
            "control-S3" if panes == 1 => "control-S3",
            _ => return None,
        };
        Some(Self { panes, load })
    }

    pub(crate) fn name(self) -> String {
        format!("{}:{}", self.panes, self.load)
    }

    pub(crate) fn foreground(self) -> usize {
        usize::from(self.panes > 1)
    }

    pub(crate) fn inputs(self) -> usize {
        match self.load {
            "control-S2" => 200,
            "control-S3" => 0,
            _ => 600,
        }
    }

    pub(crate) fn duplex(self) -> bool {
        self.load == "all"
    }

    pub(crate) fn plan(self) -> Plan {
        let mut selected = match self.load {
            "control-S2" => plan("S2", "default", false).unwrap(),
            "control-S3" => plan("S3", "default", false).unwrap(),
            _ => {
                let variant = match self.panes {
                    4 => "sustained-4",
                    8 => "wide-8",
                    16 => "wide-16",
                    32 => "wide-32",
                    _ => "default",
                };
                let mut selected = plan("S13", variant, false).unwrap();
                if self.panes == 1 {
                    // When: there is no split, the original pane owns the typing driver.
                    selected.setup.clear();
                    selected.roles.truncate(1);
                    let Step::Phase(phase) = &mut selected.steps[0] else { unreachable!() };
                    let Driver::Typing { role, .. } = &mut phase.driver else { unreachable!() };
                    *role = 0;
                }
                for (role, workload) in selected.roles.iter_mut().enumerate() {
                    let flood = match self.load {
                        "one" => role == 0,
                        "multiple" => role == 0 || role == 2,
                        "all" => true,
                        _ => false,
                    };
                    *workload = if flood { Workload::SustainedFlood } else { Workload::IdleShell };
                }
                selected
            }
        };
        selected.matrix = Some(self);
        selected
    }
}
