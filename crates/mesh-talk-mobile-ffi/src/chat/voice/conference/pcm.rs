//! G.711 PCMU, 20 ms at 8 kHz, matching groupAudioCodecWorklet.js.
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

pub const SAMPLES: usize = 160;
const MAX_PENDING: usize = 7;
const START: usize = 3;

fn encode(value: i16) -> u8 {
    let biased = u32::from(value.unsigned_abs()).min(32_635) + 132;
    let exponent = biased.ilog2() - 7;
    let mantissa = (biased >> (exponent + 3)) & 15;
    !(((u32::from(value < 0) << 7) | (exponent << 4) | mantissa) as u8)
}

fn decode(byte: u8) -> i32 {
    let bits = !byte;
    let magnitude = ((i32::from(bits & 15) * 8 + 132) << ((bits >> 4) & 7)) - 132;
    if bits & 128 != 0 {
        -magnitude
    } else {
        magnitude
    }
}

pub fn input(bytes: &[u8]) -> Option<[u8; SAMPLES]> {
    (bytes.len() == SAMPLES * 2).then(|| {
        std::array::from_fn(|i| encode(i16::from_le_bytes([bytes[2 * i], bytes[2 * i + 1]])))
    })
}

pub fn output(mix: [i32; SAMPLES]) -> Vec<u8> {
    mix.iter()
        .flat_map(|&s| (s.clamp(i16::MIN.into(), i16::MAX.into()) as i16).to_le_bytes())
        .collect()
}

#[derive(Default)]
pub struct Playout {
    buffer: BTreeMap<u32, [u8; SAMPLES]>,
    played: Option<u32>,
    received: Option<Instant>,
    primed: bool,
}

impl Playout {
    pub fn audible(&self) -> bool {
        self.received
            .is_some_and(|t| t.elapsed() < Duration::from_secs(6))
    }

    pub fn push(&mut self, sequence: u32, frame: [u8; SAMPLES]) {
        if self.played.is_some_and(|n| sequence <= n) || self.buffer.contains_key(&sequence) {
            return;
        }
        self.received = Some(Instant::now());
        self.buffer.insert(sequence, frame);
        if self.buffer.len() > MAX_PENDING {
            self.buffer.pop_first();
        }
    }

    pub fn play(&mut self, mix: &mut [i32; SAMPLES]) {
        if self
            .received
            .is_some_and(|t| t.elapsed() > Duration::from_millis(140))
        {
            self.buffer.clear();
        }
        if self.buffer.is_empty() {
            self.primed = false;
        }
        if !self.primed && self.buffer.len() < START {
            return;
        }
        if let Some((sequence, bytes)) = self.buffer.pop_first() {
            self.primed = true;
            self.played = Some(sequence);
            for (value, byte) in mix.iter_mut().zip(bytes) {
                *value += decode(byte);
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn telephone_codec_matches_the_desktop_worklet_and_quantizes_each_sign() {
        for (input, encoded, decoded) in [
            (0, 255, 0),
            (1, 255, 0),
            (-1, 127, 0),
            (i16::MAX, 128, 32124),
            (i16::MIN, 0, -32124),
            (1052, 205, 1052),
            (-1052, 77, -1052),
        ] {
            assert_eq!(encode(input), encoded);
            assert_eq!(decode(encoded), decoded);
        }
        assert_eq!(decode(0xff), 0);
    }

    #[test]
    fn playout_bounds_late_frames_and_never_replays_or_wraps_a_loud_mix() {
        let mut track = Playout::default();
        for sequence in (0..12).rev() {
            track.push(sequence, [encode(30000); SAMPLES]);
        }
        assert!(track.buffer.len() <= 7);
        let mut mix = [0i32; SAMPLES];
        track.play(&mut mix);
        let heard = track.played.unwrap();
        assert!(heard >= 5);
        track.push(heard, [0; SAMPLES]);
        track.play(&mut mix);
        assert!(track.played.unwrap() > heard);
        assert_eq!(output(mix)[0..2], i16::MAX.to_le_bytes());
        let mut quiet = [0; SAMPLES];
        for _ in 0..10 {
            track.play(&mut quiet);
        }
        quiet.fill(0);
        track.play(&mut quiet);
        assert_eq!(quiet, [0; SAMPLES]);
    }
}
