#![forbid(unsafe_code)]

mod next_use;
mod rng;
mod sim;
mod trace;

pub use learner::{BeladyLearner, LearnerConfig, SpectralMode};
pub use next_use::next_use;
pub use sim::{
    simulate, simulate_belady_learned, simulate_freaky, simulate_freaky_cfg,
    simulate_freaky_content, FreakyMode, Policy,
};
pub use trace::{load_u16_trace, load_u32_trace, synthetic_trace};
