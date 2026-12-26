//! Horizontal axis of the display: every conversion between a screen position and a frequency.
//! Full span: what the transform represents, nought to Nyquist on a real input and minus Nyquist to plus Nyquist on a complex one. Read only by the two consumers that index data laid out over it: the bin selection of the trace and the texture range of the waterfall.
//! View: the part of the full span currently drawn. Every other consumer reads the view, so magnification needs no change outside this type.
//! Direction: the frequency on the air ascends left to right. On the lower sideband a rising audio frequency is a falling one on the air, so the audio is drawn mirrored.

use crate::rig::{Mapping, Sideband};

#[derive(Debug, Clone, Copy)]
pub struct Axis {
    /// Whole span the transform represents.
    full_low_hz: f32,
    full_high_hz: f32,
    /// Part of it currently drawn.
    low_hz: f32,
    high_hz: f32,
    /// True when the audio has to be drawn right to left.
    mirrored: bool,
    /// Correspondence to the band, absent without a transceiver.
    mapping: Option<Mapping>,
    /// Offset of the receiver from the reference the transceiver states, in hertz. The mapping carries that reference as its zero point: nought for a sideband mode, the sidetone pitch for a keyed one. The sum of the two is the point the readout reports.
    /// Not the middle of the passband: that moves with either filter edge, so a readout built on it would change with the filter width.
    tuning_hz: f32,
}

impl Axis {
    /// Builds an axis.
    /// View: a magnification and a centre given as a fraction of the full span. The full span changes with the sample rate and with the quadrature setting; a fraction keeps the same relative window across both.
    /// Mirror: follows the sideband of the mapping and nothing else. Consumers apply it through this type: markers through fraction_of_audio, clicks through audio_of_fraction, the trace through its column order, the waterfall through its texture range. Decoders work in audio and are not affected.
    pub fn new(
        full_low_hz: f32,
        full_high_hz: f32,
        zoom: f32,
        centre: f32,
        mapping: Option<Mapping>,
    ) -> Axis {
        let full_high_hz = full_high_hz.max(full_low_hz + 1.0);
        let full_span = full_high_hz - full_low_hz;

        let zoom = zoom.clamp(1.0, 4096.0);
        let span = full_span / zoom;
        let half = 0.5 / zoom;
        let centre = centre.clamp(half, 1.0 - half);
        let low = full_low_hz + full_span * centre - span * 0.5;

        let mirrored = matches!(mapping.as_ref().map(|m| m.sideband), Some(Sideband::Lower));

        Axis {
            full_low_hz,
            full_high_hz,
            low_hz: low,
            high_hz: low + span,
            mirrored,
            mapping,
            tuning_hz: 0.0,
        }
    }

    /// States how far the receiver moved from the transceiver reference. Nought in the skimmer, where only the transceiver tunes.
    pub fn with_tuning(mut self, offset_hz: f32) -> Axis {
        self.tuning_hz = offset_hz;
        self
    }

    pub fn mirrored(&self) -> bool {
        self.mirrored
    }

    pub fn low_hz(&self) -> f32 {
        self.low_hz
    }

    pub fn high_hz(&self) -> f32 {
        self.high_hz
    }

    pub fn span_hz(&self) -> f32 {
        self.high_hz - self.low_hz
    }

    pub fn full_low_hz(&self) -> f32 {
        self.full_low_hz
    }

    pub fn full_span_hz(&self) -> f32 {
        self.full_high_hz - self.full_low_hz
    }

    /// True when the whole span is on screen.
    pub fn is_full(&self) -> bool {
        self.span_hz() >= self.full_span_hz() - 0.5
    }

    pub fn mapping(&self) -> Option<&Mapping> {
        self.mapping.as_ref()
    }

    /// Position of an audio frequency, nought at the left edge. Not clamped: a frequency outside the view yields a value outside nought to one, and the caller skips it.
    pub fn fraction_of_audio(&self, hz: f32) -> f32 {
        let t = (hz - self.low_hz) / self.span_hz();
        if self.mirrored {
            1.0 - t
        } else {
            t
        }
    }

    /// Audio frequency at a position.
    pub fn audio_of_fraction(&self, t: f32) -> f32 {
        let t = if self.mirrored { 1.0 - t } else { t };
        self.low_hz + t * self.span_hz()
    }

    /// Frequency on the air at a position.
    pub fn rf_of_fraction(&self, t: f32) -> Option<i64> {
        self.mapping.as_ref().map(|m| m.rf_of(self.audio_of_fraction(t)))
    }

    /// Position of a frequency on the air.
    pub fn fraction_of_rf(&self, hz: i64) -> Option<f32> {
        self.mapping
            .as_ref()
            .map(|m| self.fraction_of_audio(m.audio_of(hz)))
    }

    /// Range of frequencies on the air the view covers, ascending.
    pub fn rf_range(&self) -> Option<(i64, i64)> {
        let m = self.mapping.as_ref()?;
        let a = m.rf_of(self.low_hz);
        let b = m.rf_of(self.high_hz);
        Some(if a < b { (a, b) } else { (b, a) })
    }

    /// Audio frequency of the reference point: where a signal sits when the readout names its frequency. The suppressed carrier for a sideband mode, the tone for a keyed mode, the carrier for a double sideband mode.
    /// Not the view centre: on audio from a transceiver this is nought hertz, the left edge of the display.
    pub fn reference_audio_hz(&self) -> f32 {
        self.mapping.as_ref().map(|m| m.zero_hz).unwrap_or(0.0) + self.tuning_hz
    }

    /// Frequency on the air at the reference point, which is the value the readout shows. Taken through the mapping, so a correction that moves the grid moves the readout by the same amount.
    pub fn reference_rf(&self) -> Option<i64> {
        let m = self.mapping.as_ref()?;
        Some(m.rf_of(m.zero_hz + self.tuning_hz))
    }

    /// Bin range the view covers, for a spectrum of count bins laid out over the full span. Half open and never empty: a view narrower than one bin yields that one bin.
    pub fn bin_range(&self, count: usize) -> (usize, usize) {
        if count == 0 {
            return (0, 0);
        }
        let span = self.full_span_hz().max(1e-6);
        let t0 = ((self.low_hz - self.full_low_hz) / span).clamp(0.0, 1.0);
        let t1 = ((self.high_hz - self.full_low_hz) / span).clamp(0.0, 1.0);

        let lo = ((t0 * count as f32) as usize).min(count.saturating_sub(1));
        let hi = ((t1 * count as f32).ceil() as usize).clamp(lo + 1, count);
        (lo, hi)
    }

    /// Part of the full span in view, as two ascending fractions of it. The mirror is not applied: a consumer that splits the range at a wrap needs the range and the direction as separate facts.
    pub fn view_fraction(&self) -> (f32, f32) {
        let span = self.full_span_hz().max(1e-6);
        (
            (self.low_hz - self.full_low_hz) / span,
            (self.high_hz - self.full_low_hz) / span,
        )
    }
}