// springs keep their velocity when the target moves
use crate::geometry::{rect, Rect};

#[derive(Clone, Copy, Debug)]
pub struct Spring {
    pub value: f32,
    pub velocity: f32,
    pub target: f32,
}

impl Spring {
    pub const fn new(value: f32) -> Spring {
        Spring { value, velocity: 0.0, target: value }
    }

    /// stiffness is about 4 / settle time in seconds
    pub fn step(&mut self, elapsed: f32, stiffness: f32) {
        if elapsed <= 0.0 {
            return;
        }
        let offset = self.value - self.target;
        let start_velocity = self.velocity;
        let decay = (-stiffness * elapsed).exp();
        let slope = start_velocity + stiffness * offset;
        self.value = self.target + (offset + slope * elapsed) * decay;
        self.velocity = (start_velocity - stiffness * slope * elapsed) * decay;
        if self.settled() {
            self.value = self.target;
            self.velocity = 0.0;
        }
    }

    pub fn settled(&self) -> bool {
        const REST_DISTANCE: f32 = 1e-3;
        const REST_SPEED: f32 = 1e-2;
        let scale = self.target.abs().max(1.0);
        (self.value - self.target).abs() < REST_DISTANCE * scale && self.velocity.abs() < REST_SPEED * scale
    }

    pub fn set(&mut self, value: f32) {
        self.value = value;
        self.target = value;
        self.velocity = 0.0;
    }
}

// lens motion below ported from rustyfiles rf-glass

/// lead and trail differ to stretch the lens
pub const LEAD_STIFFNESS: f32 = 22.0;
pub const TRAIL_STIFFNESS: f32 = 15.0;
const DAMPING_RATIO: f32 = 0.82;
/// a stall continues the motion
pub const MAX_STEP: f32 = 0.05;
pub const MAX_FRAME_SECONDS: f32 = 0.1;
const TRAVEL_EPSILON: f32 = 0.5;

/// exact damped oscillator, stable for any step
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Edge {
    pub position: f32,
    pub velocity: f32,
    pub target: f32,
    pub stiffness: f32,
}

impl Edge {
    fn at(x: f32) -> Edge {
        Edge { position: x, velocity: 0.0, target: x, stiffness: LEAD_STIFFNESS }
    }

    fn step(&mut self, elapsed: f32, gain: f32) {
        if elapsed <= 0.0 {
            return;
        }
        let (frequency, damping) = (self.stiffness * gain, DAMPING_RATIO);
        let damped_frequency = frequency * (1.0 - damping * damping).sqrt();
        let offset = self.position - self.target;
        let start_velocity = self.velocity;
        let decay = (-damping * frequency * elapsed).exp();
        let (sine, cosine) = (damped_frequency * elapsed).sin_cos();
        let sine_weight = (start_velocity + damping * frequency * offset) / damped_frequency;
        self.position = self.target + decay * (offset * cosine + sine_weight * sine);
        self.velocity = decay
            * (start_velocity * cosine
                - (frequency * frequency * offset + damping * frequency * start_velocity) / damped_frequency * sine);
    }

    fn snap(&mut self, x: f32) {
        *self = Edge { position: x, velocity: 0.0, target: x, stiffness: self.stiffness };
    }
}

/// left, top, right, bottom
const SIDES: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RectSpring {
    pub edges: [Edge; SIDES],
}

fn edges(bounds: Rect) -> [f32; SIDES] {
    [bounds.x0, bounds.y0, bounds.x1, bounds.y1]
}

impl RectSpring {
    pub fn at(bounds: Rect) -> RectSpring {
        RectSpring { edges: edges(bounds).map(Edge::at) }
    }

    pub fn snap(&mut self, target: Rect) {
        for (edge, x) in self.edges.iter_mut().zip(edges(target)) {
            edge.snap(x);
        }
    }

    pub fn follow(&mut self, target: Rect) {
        for (edge, x) in self.edges.iter_mut().zip(edges(target)) {
            edge.target = x;
        }
    }

    pub fn slide_to(&mut self, target: Rect) {
        let old = self.target();
        let (travel_x, travel_y) = (target.center().x - old.center().x, target.center().y - old.center().y);
        let lead = |travel: f32| {
            if travel > TRAVEL_EPSILON {
                (TRAIL_STIFFNESS, LEAD_STIFFNESS)
            } else if travel < -TRAVEL_EPSILON {
                (LEAD_STIFFNESS, TRAIL_STIFFNESS)
            } else {
                (LEAD_STIFFNESS, LEAD_STIFFNESS)
            }
        };
        let ((left, right), (top, bottom)) = (lead(travel_x), lead(travel_y));
        for ((edge, x), stiffness) in self.edges.iter_mut().zip(edges(target)).zip([left, top, right, bottom]) {
            edge.target = x;
            edge.stiffness = stiffness;
        }
    }

    pub fn step(&mut self, elapsed: f32, gain: f32, rest: f32) {
        const STILL_SPEED: f32 = 4.0;
        let elapsed = if elapsed.is_finite() { elapsed.clamp(0.0, MAX_STEP) } else { 0.0 };
        if gain <= 0.0 {
            let target = self.target();
            self.snap(target);
            return;
        }
        for edge in &mut self.edges {
            edge.step(elapsed, gain);
        }
        if self
            .edges
            .iter()
            .all(|edge| (edge.position - edge.target).abs() < rest && edge.velocity.abs() < STILL_SPEED * rest)
        {
            let target = self.target();
            self.snap(target);
        }
    }

    pub fn settled(&self) -> bool {
        self.edges.iter().all(|edge| edge.position == edge.target && edge.velocity == 0.0)
    }

    pub fn rect(&self) -> Rect {
        let [left, top, right, bottom] = self.edges.map(|edge| edge.position);
        rect(left, top, right.max(left), bottom.max(top))
    }

    pub fn target(&self) -> Rect {
        let [left, top, right, bottom] = self.edges.map(|edge| edge.target);
        rect(left, top, right.max(left), bottom.max(top))
    }
}

pub const FADE_SECONDS: f32 = 0.12;
pub const GROW_FROM: f32 = 0.92;
pub const VISIBLE: f32 = 0.01;
const CUBE: i32 = 3;

pub mod speed {
    pub const SNAPPY: f32 = 38.0;
    pub const QUICK: f32 = 26.0;
    pub const SMOOTH: f32 = 17.0;
}

pub fn ease_out_cubic(progress: f32) -> f32 {
    let remaining = 1.0 - progress.clamp(0.0, 1.0);
    1.0 - remaining * remaining * remaining
}

pub fn ease_in_out(progress: f32) -> f32 {
    const FIRST_HALF_SCALE: f32 = 4.0;
    let progress = progress.clamp(0.0, 1.0);
    if progress < 0.5 {
        FIRST_HALF_SCALE * progress * progress * progress
    } else {
        1.0 - (-2.0 * progress + 2.0).powi(CUBE) * 0.5
    }
}

pub fn ease_out_back(progress: f32) -> f32 {
    const OVERSHOOT: f32 = 1.4;
    let progress = progress.clamp(0.0, 1.0);
    let cubic_weight = OVERSHOOT + 1.0;
    1.0 + cubic_weight * (progress - 1.0).powi(CUBE) + OVERSHOOT * (progress - 1.0).powi(2)
}
