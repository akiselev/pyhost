use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProgressKind {
    Validating,
    AcquiringLock,
    ReusingEnvironment,
    InstallingPython,
    CreatingEnvironment,
    ResolvingPackages,
    InstallingPackages,
    InspectingEnvironment,
    CommittingEnvironment,
    InitializingPython,
    Ready,
}

#[derive(Debug, Clone)]
pub struct ProgressEvent {
    pub kind: ProgressKind,
    pub message: String,
    pub path: Option<PathBuf>,
}

impl ProgressEvent {
    pub fn new(kind: ProgressKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            path: None,
        }
    }

    pub fn at(mut self, path: impl Into<PathBuf>) -> Self {
        self.path = Some(path.into());
        self
    }
}

pub trait ProgressReporter: Send + Sync + 'static {
    fn report(&self, event: ProgressEvent);
}

impl<F> ProgressReporter for F
where
    F: Fn(ProgressEvent) + Send + Sync + 'static,
{
    fn report(&self, event: ProgressEvent) {
        self(event);
    }
}

#[derive(Debug, Default)]
pub struct NoProgress;

impl ProgressReporter for NoProgress {
    fn report(&self, _event: ProgressEvent) {}
}
