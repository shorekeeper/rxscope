//! Impulse blankers.
//! Two instances run on two time scales, one on each side of the filter.
//! Wide: ahead of the filter an impulse is a few samples far above the surrounding level, and a short window covers it.
//! Narrow: after the filter the impulse has become the impulse response of the filter and lasts as long as the filter does, so it needs a longer window and a baseline of its own.
//! Delay line: detection happens at the sample that exceeds the threshold, after the leading edge has passed. The signal is delayed by half the window, so the window is centred on the detection.
//! Fill: blanked samples are replaced by the last value before the event. Zeros would add a discontinuity that rings in a narrow filter as the impulse did.

use super::iq::Complex;

/// Longest window either blanker will hold, in samples.
const MAX_WINDOW: usize = 64;

/// Time constant of the baseline, in seconds.
/// Two orders of magnitude above the length of a click, so a click does not lift it, and two below the length of a fade, so it follows one.
const BASELINE_TAU_S: f32 = 0.1;

pub struct Blanker {
    enabled: bool,
    /// Multiple of the baseline a sample must exceed.
    threshold: f32,
    /// Samples blanked around a detection.
    window: usize,

    baseline: f32,
    alpha: f32,

    /// Delayed signal, so the window can be centred on the event.
    delay: Vec<Complex>,
    pos: usize,
    /// Samples still to be replaced.
    remaining: usize,
    /// Value the hole is filled with.
    held: Complex,

    /// Events acted on, for a readout.
    events: u64,
}

impl Blanker {
    /// Builds a blanker with a window stated in milliseconds.
    /// The wide one wants a window of a fraction of a millisecond, which is the duration of the impulse itself. The narrow one wants a window of a few milliseconds, which is the duration of what the filter turned it into.
    pub fn new(rate: u32, window_ms: f32) -> Blanker {
        let fs = rate.max(1) as f32;
        let window = ((window_ms * 0.001 * fs).round() as usize).clamp(3, MAX_WINDOW);
        // Odd, so the delay is a whole number of samples and the window centres exactly on the detection rather than half a sample off.
        let window = if window % 2 == 0 { window + 1 } else { window };

        Blanker {
            enabled: false,
            threshold: 8.0,
            window,
            baseline: 0.0,
            alpha: (1.0 - (-1.0 / (BASELINE_TAU_S * fs)).exp()).clamp(1e-6, 1.0),
            delay: vec![Complex::default(); window],
            pos: 0,
            remaining: 0,
            held: Complex::default(),
            events: 0,
        }
    }

    pub fn configure(&mut self, enabled: bool, threshold: f32) {
        self.enabled = enabled;
        self.threshold = threshold.clamp(1.5, 40.0);
    }

    pub fn events(&self) -> u64 {
        self.events
    }

    /// Delay the stage introduces, in samples. Nought while it is off.
    pub fn delay(&self) -> usize {
        if self.enabled {
            self.window / 2
        } else {
            0
        }
    }

    pub fn reset(&mut self) {
        for v in self.delay.iter_mut() {
            *v = Complex::default();
        }
        self.pos = 0;
        self.remaining = 0;
        self.baseline = 0.0;
        self.held = Complex::default();
    }

    #[inline]
    pub fn sample(&mut self, z: Complex) -> Complex {
        if !self.enabled {
            return z;
        }

        let level = z.magnitude();
        let hit = self.baseline > 1e-9 && level > self.baseline * self.threshold;

        // The baseline is updated only on samples outside an event. An impulse admitted to the average raises the threshold under heavy interference until no click crosses it.
        if !hit {
            self.baseline += self.alpha * (level - self.baseline);
        }

        let out = self.delay[self.pos];
        self.delay[self.pos] = z;
        self.pos = (self.pos + 1) % self.window;

        if hit {
            if self.remaining == 0 {
                self.events += 1;
                // The value held is the one about to leave the delay line, which is the last sample before the event reached the input.
                self.held = out;
            }
            self.remaining = self.window;
        }

        if self.remaining > 0 {
            self.remaining -= 1;
            return self.held;
        }
        out
    }
}