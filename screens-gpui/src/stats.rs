//! What `--bench idle` counts: how often the views rendered. A render within a
//! moment of the window gaining or losing focus is the platform's doing (GPUI
//! redraws every view then), not idle repainting, and is not counted.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

const ACTIVATION_GRACE: Duration = Duration::from_millis(300);

#[derive(Default)]
pub struct Stats {
    renders: RefCell<Vec<Instant>>,
    activations: RefCell<Vec<Instant>>,
}

impl Stats {
    pub fn new() -> Rc<Self> {
        Rc::new(Self::default())
    }

    pub fn render(&self) {
        self.renders.borrow_mut().push(Instant::now());
    }

    pub fn activation_changed(&self) {
        self.activations.borrow_mut().push(Instant::now());
    }

    /// Renders at or after `since`, not counting those near an activation.
    pub fn renders_since(&self, since: Instant) -> usize {
        let activations = self.activations.borrow();
        self.renders
            .borrow()
            .iter()
            .filter(|t| **t >= since)
            .filter(|t| {
                !activations
                    .iter()
                    .any(|a| a.max(t).duration_since(*a.min(t)) < ACTIVATION_GRACE)
            })
            .count()
    }

    pub fn total_renders(&self) -> usize {
        self.renders.borrow().len()
    }
}

/// The `BENCH idle` line.
pub fn idle_line(renders: usize, seconds: u64) -> String {
    format!("BENCH idle renders={renders} seconds={seconds}")
}
