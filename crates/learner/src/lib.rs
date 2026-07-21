#![forbid(unsafe_code)]

mod belady;
mod hazard;
mod learner;
mod linalg;
mod periodogram;
mod regressor;
mod spectral;

pub use belady::BeladyLearner;
pub use hazard::hazard_score;
pub use learner::{Learner, LearnerConfig, SpectralMode};
pub use linalg::solve_spd;
pub use periodogram::detect_period;
pub use regressor::ReuseRegressor;
pub use spectral::SpectralForecaster;

pub const BUCKET_SIZE: usize = 256;

pub const WARMUP_BUCKETS: usize = 64;

pub const HARMONICS: usize = 3;

pub const RIDGE_LAMBDA: f64 = 1.0;
