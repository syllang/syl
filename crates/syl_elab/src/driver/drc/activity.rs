use super::coverage::SignalCoverage;
use crate::{
    CompileError, DriverError,
    driver::place::DriverObjectTable,
    driver::{CreateFact, CreateKind, DriveFact},
    eir::EirSignalActivity,
};

#[non_exhaustive]
pub(super) struct DriverSignalActivityChecker<'a> {
    creates: &'a [CreateFact],
    drives: &'a [DriveFact],
    objects: &'a DriverObjectTable,
}

impl<'a> DriverSignalActivityChecker<'a> {
    pub(super) fn new(
        creates: &'a [CreateFact],
        drives: &'a [DriveFact],
        objects: &'a DriverObjectTable,
    ) -> Self {
        Self {
            creates,
            drives,
            objects,
        }
    }

    pub(super) fn collect_errors(&self) -> Vec<CompileError> {
        let mut errors = Vec::new();
        for create in self.creates {
            if !matches!(create.kind(), CreateKind::Signal) {
                continue;
            }
            if !matches!(create.activity(), EirSignalActivity::Required) {
                continue;
            }
            // A generated signal needs a driver on every path where its
            // declaration exists, including paths where it has no readers.
            if SignalCoverage::new(create, self.objects, self.drives)
                .is_complete_under(create.guard(), None)
            {
                continue;
            }
            errors.push(CompileError::driver_error(
                DriverError::UndrivenSignal {
                    name: create.name().to_string(),
                },
                create.origin().span(),
            ));
        }
        errors
    }
}
