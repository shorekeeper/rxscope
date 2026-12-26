<p align="center">
  <img src="assets/git_logo.svg" alt="RXScope" width="860">
</p>

# RXScope

RXScope is a native Windows receiver display, multi-channel decoder and signal classifier, developed for the Xiegu G90. It takes audio or a quadrature pair from a sound device, draws a spectrum and a waterfall, decodes CW, RTTY and PSK31, and keeps a list of the stations it heard. A second operating mode turns the same input into a single-signal receiver with a filter, a demodulator and a listening path.

Version v0.4. Platform support will be forever limited to 64-bit Windows.

![Overview](assets/overview.png)

## Features

- **Two operating modes:** a skimmer that leaves the signal unaltered and decodes several carriers at once, and a receiver that filters and demodulates one signal.
- **Input:** WASAPI shared and exclusive capture, loopback capture of a render endpoint, legacy waveIn; real audio or an I/Q pair with gain and phase correction.
- **Display:** spectrum trace with peak hold, long average and tracker trace; waterfall held on a GPU texture with the palette applied in the shader; magnification to 64 times; frequency axis on the air when a transceiver is attached.
- **Decoders:** a bank of independent CW detectors, an RTTY demodulator with asynchronous framing, a PSK31 demodulator, and a classifier that names the mode the band carries.
- **Receiver chain:** complex bandpass with independent edges, CW, USB, LSB, DIG-U, DIG-L, AM, SAM and FM detection, two impulse blankers, notch, two noise reduction methods, gain control with hang, squelch.
- **Stations:** call sign extraction from decoded text, offline country resolution, a spot list, a hand-maintained station list, a built-in band plan and a band stack.
- **Transceiver control:** dial frequency and mode through the Detent library, directly, through its sharing service, or from a script.
- **Recording:** cyclic segment recording with the reception state of every block, paced replay through the same chain, export to WAV, a lossless container and QOA.
- **Interface:** application-rendered window frame, per-monitor DPI scaling, composable side panel, keyboard traversal, numeric entry, translation files, settings kept in an INI file.

Transmission, QPSK31, SITOR-B and therefore NAVTEX message decoding, CAT control beyond frequency and mode, and online call sign lookup are not implemented.

## Requirements and launch

| Component | Use |
|---|---|
| 64-bit Windows | Window, WASAPI and waveIn audio, clipboard, serial ports |
| Rust toolchain, edition 2021 | Compilation and linkage |
| `glslc` or `glslangValidator` | Shader compilation at build time; part of the Vulkan SDK |
| Vulkan loader and a device driver | Rendering |
| Capture endpoint | Audio or I/Q input |

The executable takes one optional argument: the path of the configuration file. Without it, `rxscope.ini` beside the executable is used, which lets several profiles run side by side. A missing file is written with defaults. The file is rewritten on start and on clean exit from the settings in memory.

A release build has no console. The log goes to `logs/rxscope.log` and to the debugger.

## Operating modes

| | Skimmer | Receiver (`sdr`) |
|---|---|---|
| Signal path | Unaltered samples to the transform and the decoders | Receiver chain on the monitor thread |
| Decoders | Fed | Not fed |
| Left press on the display | Selects, places or moves a CW channel | Moves the tuning point |
| Right drag on the display | Width of the selected channel | A filter edge; with Shift, both edges |
| Area under the waterfall | Decoded text | Band panel with listed stations |
| Monitor | The selected channel, translated to a fixed pitch | Output of the receiver chain |

The receiver chain is not constructed in the skimmer mode. A filter that rounds keying edges, a noise reduction and a gain loop each alter the envelope the CW detectors measure.

![CW](assets/cw_overview.png)

## Interface

Tabs of the side panel: `RECEIVE`, `AUDIO`, `DECODE`, `DISPLAY`, `SETTINGS`, `REPLAY`. The first four are composed from sections listed per tab in the configuration and can be edited on the settings tab. The settings tab holds the application, appearance, data area and layout pages and a list of every setting that differs from the shipped value.

### Display gestures

| Gesture | Effect |
|---|---|
| Left press or drag | Skimmer: select, place or move a channel. Receiver: move the tuning point |
| Ctrl + left press | The other target: the transceiver dial, or the local one when `click_tunes` is on |
| Shift + left press | Places the measurement reference; the status bar then states the difference |
| Right drag | Skimmer: detector width. Receiver: nearest filter edge |
| Shift + right drag | Receiver: both filter edges together |
| Middle drag | Moves the view |
| Wheel | Magnifies about the pointer |

The frequency readout over the display is a control: the wheel steps the digit under the pointer, a right press steps it up and repeats while held, a left press clears everything below it. With independent tuning the software oscillator moves; Ctrl asks for the dial instead.

### Keys

Active while no text field has the focus. The arrow, Home and Page keys act only while no control has the focus.

| Key | Effect |
|---|---|
| F1 | Diagnostic overlay |
| F2 | VSync |
| F3 | Side panel |
| F5 | Restart capture |
| F6 | Next CW channel |
| 1 to 6 | Tab |
| Left, Right | One tune step; ten with Shift; the dial with Ctrl |
| Up, Down | Magnification about the pointer |
| Home | Whole span |
| Page Up, Page Down | Decoded text, ten lines |
| Space | Replay: play or pause |
| Escape | Removes the measurement reference |

Sliders accept dragging, the wheel, arrow keys and a typed value after a double click on the number. Shift is fine, Ctrl coarse, both together finest.

## Audio input

- **Backends:** WASAPI and waveIn. An endpoint identifier carries its direction: `in:` capture, `out:` render endpoint read through loopback, `wave:` legacy index. Exclusive mode falls back to shared mode on any refusal.
- **Conditioning:** per-channel single-pole high-pass with a corner at 20 Hz, operator gain, peak and RMS measurement.
- **Rate conversion:** windowed-sinc kernel in 64 phases with linear interpolation between phases, Blackman window, cutoff at 0.9 of the new Nyquist frequency. The target is `dsp_sample_rate` divided by `decimation`.
- **Channels:** both are carried to the consumers. A real input is reduced to left, right, mix or difference at the point of use.
- **Quadrature input:** channel swap, gain correction of -12 to +12 dB and phase correction of -45 to +45 degrees, applied to the quadrature channel. A real input gets its quadrature part from a 63-tap Hilbert transformer where a complex signal is needed.
- **Queues:** one lock-free queue each to the display and decoders, to the monitor and to the recorder. A block the display queue cannot take is counted as an overrun.
- **Recovery:** a failed capture device or transceiver link is reopened with a delay that doubles from 1 s to 30 s. The number of recoveries is shown.

A mono endpoint duplicates its one channel. The display then stays one-sided whatever `iq_input` says.

## Spectrum and waterfall

![Spectrum](assets/s1_overview.png)

- **Transform:** radix-2, 256 to 65536 points; the panel offers sizes to 32768. Windows: rectangular, Hann, Hamming, Blackman, Blackman-Harris, Nuttall, flat top, Kaiser with configurable beta.
- **Hop:** the smaller of the hop the requested line rate asks for and the hop the overlap setting allows. The panel shows the line rate that resulted.
- **Zoom resolution:** the transform widens with the magnification in powers of two, to four times the stated size and to a window of 1.5 s. The hop is planned against the stated size, so the line rate does not change.
- **Impulse blanker:** ahead of the transform, 0.6 ms window, threshold as a multiple of the running level. It serves the display and the decoders; the two blankers of the receiver chain serve the monitor.
- **Traces:** live, decayed peak hold, power average with a 4 s time constant, and the held surface the channel allocator searches.
- **Zero region:** the bins below the 20 Hz corner of the capture high-pass are replaced by a line between their neighbours.

### Waterfall storage

| Arrangement | Texture | Palette, range and gamma |
|---|---|---|
| `gpu_palette = true` | One byte per pixel: level above the line floor in steps of 0.5 dB | Applied in the fragment shader through a 256-entry palette; a change repaints the stored history |
| `gpu_palette = false` | RGBA | Applied when a line is written |

The texture is a ring in both directions. A new line advances the head row. A retune moves the horizontal origin and records the displacement per row; no pixel is copied or cleared, and a dial moved out and back restores the picture.

Level mapping: `classic` uses the configured floor, `auto_range` a slow estimate of the noise floor, `skimmer` the median of each line. Palettes: grayscale, blue steel, inferno, viridis, turbo.

`anchor` decides what follows the dial: `off`, `audio` (the record shifts, the view stays) or `band` (the view shifts with the record). It needs a dial frequency and `rf_axis`.

## Decoders

### CW

One detector per carrier. A detector evaluates three Goertzel bins over a Hann window and advances by a quarter of the window.

- **Width:** the equivalent noise bandwidth, 20 to 1000 Hz per channel. The window is shortened when the working speed needs finer time resolution, by a factor of 2.5 at most.
- **Envelope:** median filter of a quarter unit, noise floor as the 15th percentile of the recent envelope, on-level as the larger of a fast follower and the 90th percentile.
- **Threshold:** 45 % of the span between floor and on-level, with hysteresis. A change of state shorter than 0.3 unit is not counted.
- **Gate:** the reason the decision is held shut is shown: warm-up, level squelch, minimum SNR, or a flat envelope.
- **Timing:** mark durations are split into two groups in the logarithm. The centre of the shorter group is the unit; the dash length is tracked between 2.2 and 7 units, which admits semi-automatic keys. The boundary between element gaps and character gaps is measured from the gaps in the same way.
- **Word gap:** 1.8 times the observed character gap, which serves Farnsworth spacing.
- **Speed:** tracked within `wpm_min` to `wpm_max`, 5 to 60 by default.
- **Quality:** the share of patterns the alphabet could not have matched by chance. Every pattern of up to three elements is a letter, so a plain match rate reads 100 % on noise.

### Channel bank

| Rule | Value |
|---|---|
| Channels | 1 to 16; the panel offers 1 to 8 |
| Opening | A peak seen on three analysis passes that no channel covers |
| Same signal | Within the larger of `channel_spacing_hz` and 0.45 of the detector width |
| Closed, no traffic yet | Carrier absent for 6 s, or no element for 12 s |
| Closed, carried traffic | No element for 90 s |
| Barred frequency | 120 s after a channel closed without one element |
| Full bank | A waiting candidate takes the slot of a silent or idle channel |

A channel placed by the operator is pinned: it is not retired, displaced or moved. Detectors do not share state. An outer bin contributes no more than the centre bin, and the frequency correction of a detector is limited to 0.35 of the distance to its nearest neighbour.

### RTTY

- **Demodulation:** two matched filters one bit long, eight evaluations per bit. The slicing threshold follows the envelopes of the two tones; `atc` scales that correction.
- **Framing:** start bit confirmed at half a bit, 5 to 8 data bits, optional parity, stop bit tested as mark.
- **Alphabets:** ITA2 with optional unshift on space, and 7 or 8-bit ASCII.
- **Polarity:** reversed on a framing error rate above 40 % and kept only if the rate improves.
- **Figures:** framing over the last characters, eye opening at the data instants, and their product. Text is printed above a product of 0.35.

The baud rate is a setting, 10 to 1200. An estimate from the shortest transition interval is displayed; the `auto_baud` key has no effect. The tone pair is taken from the classifier when `auto_shift` is on.

### PSK31

Differential BPSK at 31.25 baud. A matched filter one symbol long is evaluated eight times per symbol; the sampling instant comes from the envelope component at the symbol rate; the frequency correction is read from the phase step between symbols and bounded at a quarter of the symbol rate. Varicode is decoded by table. Text is printed when the share of resolved codes and the phase clustering both pass their thresholds.

### Classifier

- **Peaks:** local maxima of a peak-hold spectrum that decays at 12 dB/s, at least 9 dB above its median, at most twelve.
- **Tone pair:** every two peaks whose spacing fits the search range are a candidate; standard shifts are tried first; each candidate is tried for 4 s; a pair that frames characters is kept.
- **Scores:** RTTY from tone balance and framing quality, CW from the detector with the best statistics once it holds non-chance patterns, PSK31 from phase clustering and resolved codes. The highest score above the minimum names the mode.
- **Stability:** three agreeing passes, then a hold time.

NAVTEX is a label for an RTTY-like signal near 100 baud and 170 Hz shift. Its text is not decoded.

With the classifier off the carrier search still runs, so CW channels are opened and tracked.

### Call signs and spots

A state machine over token structure finds call signs in decoded text: a prefix with a letter, a digit, a suffix of one to four letters, optional qualifiers behind a solidus. A call after `DE` and a line holding `CQ` are recorded as separate facts.

- **Resolution:** offline, from a `cty.dat` prefix file supplied by the operator: country, CQ and ITU zone, continent. Longest prefix wins; exact entries outrank prefixes.
- **Spot list:** call, frequency, SNR, speed, sightings, age. At most 400 entries; an entry is retired 30 minutes after its last sighting.
- **History:** first sightings are appended to a text file with a line limit.

## Receiver chain

Order: I/Q front end, wide blanker, complex bandpass, narrow blanker, detector, notch, noise reduction, squelch measurement, gain control.

- **Filter:** windowed-sinc lowpass of 15 to 511 taps applied after a mixer. Edges are stated separately and measured from the tuning point on a complex input, so moving both edges shifts the passband without changing the pitch.
- **Detectors:** the real part of the filtered baseband for CW, both sidebands and the data modes; envelope for AM; a second-order loop of 8 Hz bandwidth for SAM; phase difference for FM. CW on a complex input adds a beat oscillator of 200 to 1500 Hz.
- **Blankers:** 0.5 ms window ahead of the filter, 4 ms after it.
- **Notch:** one biquad, manual or moved onto the strongest steady tone in the passband. A tone whose long average sits more than 3 dB below its peak hold is treated as keyed and left alone.
- **Noise reduction:** an LMS predictor of 64 taps with a 1 ms delay, or spectral subtraction over a 256-point transform at 75 % overlap. `auto` selects the predictor for CW and data and subtraction otherwise.
- **Gain control:** attack, hang, release and target; gain limited to 60 dB.
- **Squelch:** measured ahead of the gain control, 3 dB hysteresis.

On a real input the tuning point is held at nought and the chain is a filter on audio a transceiver already demodulated. AM, SAM and FM need a carrier and therefore an I/Q input.

## Monitor

A second path out of the capture chain to a render endpoint. In the skimmer mode the selected channel is filtered to baseband and placed at `monitor_pitch_hz`, so it sounds the same anywhere in the span. In the receiver mode the output of the receiver chain is played. Clock drift between the two devices is absorbed by trimming the conversion ratio. A monitor endpoint equal to the loopback source is refused.

## Meter

S units at 6 dB per unit with a calibrated S9 reference, dBm with S9 at -73 dBm, or dBFS. `narrow_band_measure` limits the reading to the receiver filter or to the selected CW detector, as a ratio against the whole passband.

## Transceiver control

Control uses the Detent library, a workspace member. A transceiver is described by an INI file in the `rigs` directory; `g90-detent.ini` is the description corrected against a G90.

| Transport | Port holder |
|---|---|
| `direct` | This process |
| `shared` | The Detent service, so another application can address the same transceiver |
| `replay_path` | A script of exchanges; no hardware |

The dial frequency and mode produce the mapping between audio and the band: upper or lower sideband, the sidetone pitch as zero point in CW, and an operator offset. A complex input has no sideband; audio adds to the dial. `mode_link` couples the local detector and the transceiver mode: `independent`, `follow`, `drive` or `both`.

DTR and RTS are held low by default. On many interface cables one of them keys the transmitter.

## Stations and bands

`stations.ini` beside the executable lists frequencies with a label, mode and note. Entries inside the view are marked on the display and listed in the band panel; a press on a listed frequency tunes to it. The current frequency can be appended from the panel.

The band plan is built in. The band buttons return to the frequency and mode last used on each band; a typed band name does the same. A typed frequency is read by magnitude: below 100 as megahertz, below 1,000,000 as kilohertz, otherwise hertz; a stated unit overrides this.

## Recording and replay

![Replay](assets/r1_overview.png)

- **Source:** the capture chain at the decoder rate, through a queue four seconds deep. An I/Q pair is stored as two channels.
- **Segments:** `.rxr` files named by start time. A 64-byte header is followed by blocks of equal size, each a 32-byte marker and raw 16-bit or float samples.
- **Marker:** dial frequency, tuning offset, mode, sideband, peak and RMS level. Block length is 0.05 to 5 s.
- **Ring:** when the directory exceeds `budget_mb` the oldest segments are deleted.
- **Replay:** the directory is opened as one timeline. Blocks are paced at 0.25 to 8 times real time and fed through the same transform and decoders; the axis is labelled from the markers. Seeking is by block. The scrub bar is drawn from marker levels without reading samples.
- **Export:** per segment to WAV (16-bit PCM or 32-bit float), to `.rxl` (fixed predictors of order 0 to 4 with Rice coding, read back after writing), or to QOA.

Recording continues while a replay is open.

## Threads

| Thread | Work |
|---|---|
| Interface | Window, layout, transform, waterfall line, renderer, and the decoders of a small block |
| Capture | Device loop, conditioning, rate conversion, queue writes |
| Monitor | Render device loop, receiver chain or channel translation |
| Recorder | Segment writing and pruning |
| Replay | Block reading and pacing |
| Detent worker | Transceiver exchanges |
| Worker pool | Demodulators of one block |

`dsp.worker_threads` counts the interface thread. Nought takes the logical processors less two, eight at most; one disables the pool. The demodulators of a block are spread over the pool while the transform runs on the interface thread, and are joined before text is drained. A block whose sample count times demodulator count is below 8192 stays on the interface thread.

## Rendering and fonts

Vulkan renders the interface through one graphics pipeline. Draw commands are merged while the texture and the clip rectangle stay the same. Each frame slot owns a command pool, a fence and mapped vertex, index and staging buffers; texture updates are recorded at the head of the frame command buffer. Shaders are compiled to SPIR-V at build time.

| Presentation preference | Selection |
|---|---|
| `auto` with VSync | FIFO |
| `auto` without VSync | Mailbox, then Immediate, then FIFO |
| `fifo`, `fifo_relaxed`, `mailbox`, `immediate` | Explicit request, with the automatic choice as fallback |

TrueType outlines are parsed locally and rasterised by signed-area accumulation into a single-channel atlas. Supported character maps are formats 0, 4, 6 and 12; kerning is read from format 0 `kern` subtables. CFF outlines, hinting programs, GPOS and GSUB are unsupported.

## Configuration and storage

| Section | Contents |
|---|---|
| `rig` | Description, port, transport, sideband, pitch, readout |
| `receiver` | Operating mode, detector, tuning, filter, I/Q correction, receiver chain |
| `audio` | Device, rates, channel mode, monitor |
| `dsp` | Transform, passband, blanker, worker threads |
| `waterfall` | Palette, range, magnification, overlays |
| `meter` | Scale and calibration |
| `morse`, `rtty`, `psk`, `classifier` | Decoder settings |
| `callsign` | Prefix file, local list, history |
| `record` | Ring geometry and export |
| `bands`, `panel` | Band stack; composition of the side panel |
| `appearance`, `ui`, `render`, `log` | Style, window, renderer, logging |

```ini
[rig]
enabled = true
profile = g90-detent
port = COM5
baud = 19200
transport = direct
rf_axis = true

[receiver]
mode = skimmer
iq_input = false
detector = usb

[audio]
backend = wasapi
dsp_sample_rate = 12000
channel_mode = left

[dsp]
fft_size = 4096
worker_threads = 0
```

Relative paths for recordings, exports, the prefix file and translations are taken from the directory of the configuration file; `rigs` is taken from the directory of the executable.

| File | Contents |
|---|---|
| `rxscope.ini` | Settings |
| `stations.ini` | Station list, appended to and never rewritten |
| `rigs/*.ini` | Transceiver descriptions |
| `lang/<code>.lang` | Translations; `template.lang` is written when the directory is missing |
| `logs/rxscope.log` | Log, rotated once at the configured size |
| `logs/transcript.txt` | Decoded lines with UTC time, mode and frequency |
| `logs/callsigns.txt` | First sightings |
| `recordings/`, `exports/` | Segments and exported files |

## Building

```bash
git clone --recursive <repository>
cargo build --release
```

`detent` and `detent-omnirig` are Git submodules and workspace members. `build.rs` compiles the shaders under `src/render/shaders` and packs the icon into a resource file.

| Variable | Use |
|---|---|
| `RXSCOPE_GLSLC` | Path of `glslc` or `glslangValidator`; otherwise `PATH`, then `%VULKAN_SDK%\Bin` |
| `RXSCOPE_ICON` | Path of an alternative `.ico`; a missing icon is reported and skipped |

## Limits

| Quantity | Bound |
|---|---:|
| Processing rate | 4000 to 192000 Hz |
| Transform size | 256 to 65536 points |
| Magnification | 64 |
| CW channels | 16 |
| Classifier peaks per pass | 12 |
| Spots | 400 |
| Decoded lines kept | 2000 |
| Replay speed | 0.25 to 8 |
| Segment length | 5 to 3600 s |
| Worker threads | 64 |

## Verification

`cargo test` runs the embedded tests. They cover the transform against a strided reference, waterfall quantisation, the worker pool, the complex bandpass and Hilbert front end, a PSK31 round trip through a synthesised transmission, the Varicode table, call sign extraction, the prefix database, frequency mapping, the readout and typed-frequency parsing, and the Vulkan structure layouts. The tests open no window, audio device or Vulkan device.

Reception on air is not covered by the tests. It depends on the sound device, the receiver passband, signal level and band conditions.

## Licence

This software is released under the Zero-Clause BSD (0BSD) licence. Refer to the LICENSE file for details.