//! Impulse blanker for the display and the decoders.
//! Scope: the samples that reach the transform and the keying detectors. The two blankers of the receiver chain run on the monitor thread and do not see these samples.
//! Placement: ahead of the transform. After it an impulse is spread over every bin of one line and cannot be separated from signals.
//! Threshold: a multiple of the running level of the reduced signal over the whole passband. An impulse concentrates the energy of the whole spectrum in a few samples and exceeds that level by a large factor. A keying edge of a signal that dominates the passband can exceed it as well; a threshold set too low clips such edges, and the decoders then report elements shorter than sent.
//! Delay line: detection happens at the sample that crosses the threshold, after the leading edge has passed. The signal is delayed by half the window, so the window is centred on the detection.
//! Fill: blanked samples are replaced by the last value before the event. Zeros would add a discontinuity of their own.

use crate::audio::convert::Converter;
use crate::config::settings::ChannelMode;

/// Longest window the blanker will hold, in samples.
const MAX_WINDOW: usize = 64;

/// Duration of the blanking window, in milliseconds. An unfiltered impulse occupies a few samples; a longer window removes signal on both sides of it.
const WINDOW_MS: f32 = 0.6;

/// Time constant of the level the threshold is measured against, in seconds. Two orders above the length of a click and two below the length of a fade.
const BASELINE_S: f32 = 0.1;

pub struct Blanker {
    enabled: bool,
    /// Multiple of the running level a sample must exceed.
    threshold: f32,
    /// How the pair is reduced to the one signal that is measured.
    mode: ChannelMode,
    rate: u32,

    window: usize,
    baseline: f32,
    alpha: f32,

    /// Delayed signal, so the window can be centred on the detection.
    delay: Vec<[f32; 2]>,
    pos: usize,
    /// Samples still to be replaced.
    remaining: usize,
    /// Value the hole is filled with.
    held: [f32; 2],

    /// Impulses acted on, for a readout.
    events: u64,
}

impl Blanker {
    pub fn new(rate: u32) -> Blanker {
        let mut blanker = Blanker {
            enabled: false,
            threshold: 6.0,
            mode: ChannelMode::Left,
            rate: 0,
            window: 3,
            baseline: 0.0,
            alpha: 1.0,
            delay: Vec::new(),
            pos: 0,
            remaining: 0,
            held: [0.0, 0.0],
            events: 0,
        };
        blanker.set_rate(rate);
        blanker
    }

    /// Replans the window for a new sample rate. The delay line is discarded, which loses one window of samples.
    pub fn set_rate(&mut self, rate: u32) {
        let rate = rate.max(1);
        if rate == self.rate {
            return;
        }
        self.rate = rate;

        let fs = rate as f32;
        let mut window = ((WINDOW_MS * 0.001 * fs).round() as usize).clamp(3, MAX_WINDOW);
        // Odd, so the delay is a whole number of samples and the window is centred on the detection.
        if window % 2 == 0 {
            window += 1;
        }
        self.window = window;
        self.alpha = (1.0 - (-1.0 / (BASELINE_S * fs)).exp()).clamp(1e-6, 1.0);

        self.delay.clear();
        self.delay.resize(window, [0.0, 0.0]);
        self.pos = 0;
        self.remaining = 0;
        self.baseline = 0.0;
    }

    pub fn configure(&mut self, enabled: bool, threshold: f32, mode: ChannelMode) {
        self.enabled = enabled;
        self.threshold = threshold.clamp(1.5, 40.0);
        self.mode = mode;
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
        for slot in self.delay.iter_mut() {
            *slot = [0.0, 0.0];
        }
        self.pos = 0;
        self.remaining = 0;
        self.baseline = 0.0;
        self.held = [0.0, 0.0];
    }

    /// Removes impulses from one block, in place.
    /// Channels: both are blanked on a detection. On a quadrature pair an impulse is on both; on a real pair the second channel is not read downstream.
    pub fn process(&mut self, frames: &mut [[f32; 2]]) {
        if !self.enabled || self.delay.is_empty() {
            return;
        }
        let window = self.window;

        for frame in frames.iter_mut() {
            // Measured on the reduction, which is the signal the display and the decoders read.
            let level = Converter::reduce(self.mode, *frame).abs();
            let hit = self.baseline > 1e-9 && level > self.baseline * self.threshold;

            // The level is updated only on samples outside an event. An impulse admitted to the average raises the threshold under heavy interference until no click crosses it.
            if !hit {
                self.baseline += self.alpha * (level - self.baseline);
            }

            let out = self.delay[self.pos];
            self.delay[self.pos] = *frame;
            self.pos = (self.pos + 1) % window;

            if hit {
                if self.remaining == 0 {
                    self.events += 1;
                    // The held value is the one leaving the delay line: the last sample before the event reached the input.
                    self.held = out;
                }
                self.remaining = window;
            }

            if self.remaining > 0 {
                self.remaining -= 1;
                *frame = self.held;
            } else {
                *frame = out;
            }
        }
    }
}