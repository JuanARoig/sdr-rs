//! Receive-only NFM Digital Coded Squelch. ETSI TS 103 236 §4.2.
//! Codes are octal on the dial. A negative value selects inverted polarity.
pub const CODES: &[i16] = &[
    0o023, 0o025, 0o026, 0o031, 0o032, 0o036, 0o043, 0o047, 0o051, 0o053, 0o054, 0o065, 0o071,
    0o072, 0o073, 0o074, 0o114, 0o115, 0o116, 0o122, 0o125, 0o131, 0o132, 0o134, 0o143, 0o145,
    0o152, 0o155, 0o156, 0o162, 0o165, 0o172, 0o174, 0o205, 0o212, 0o223, 0o225, 0o226, 0o243,
    0o244, 0o245, 0o246, 0o251, 0o252, 0o255, 0o261, 0o263, 0o265, 0o266, 0o271, 0o274, 0o306,
    0o311, 0o315, 0o325, 0o331, 0o332, 0o343, 0o346, 0o351, 0o356, 0o364, 0o365, 0o371, 0o411,
    0o412, 0o413, 0o423, 0o431, 0o432, 0o445, 0o446, 0o452, 0o454, 0o455, 0o462, 0o464, 0o465,
    0o466, 0o503, 0o506, 0o516, 0o523, 0o526, 0o532, 0o546, 0o565, 0o606, 0o612, 0o624, 0o627,
    0o631, 0o632, 0o654, 0o662, 0o664, 0o703, 0o712, 0o723, 0o731, 0o732, 0o734, 0o743, 0o754,
];
/// Monitor leaves audio open and reports both equivalent polarities.
pub const MONITOR: i16 = 512;
pub fn valid(code: i16) -> bool {
    if code == MONITOR {
        return true;
    }
    code.checked_abs().is_some_and(|c| CODES.contains(&c))
}
pub fn parse(s: &str) -> Result<i16, String> {
    let s = s.to_ascii_uppercase();
    if s == "MONITOR" {
        return Ok(MONITOR);
    }
    let digits = s.strip_suffix(['N', 'I']).unwrap_or(&s);
    if digits.len() == 3
        && digits.bytes().all(|c| matches!(c, b'0'..=b'7'))
        && let Ok(code) = i16::from_str_radix(digits, 8)
        && CODES.contains(&code)
    {
        return Ok(if s.ends_with('I') { -code } else { code });
    }
    Err("Expected a DCS code such as 023N or 023I".into())
}
pub fn label(code: i16) -> String {
    if code == MONITOR {
        return "Monitor".into();
    }
    format!(
        "{:03o}{}",
        code.unsigned_abs(),
        if code < 0 { 'I' } else { 'N' }
    )
}
const MASK: u32 = (1 << 23) - 1;
pub(crate) fn codeword(code: i16) -> u32 {
    let data = u32::from(code.unsigned_abs()) | 0x800;
    let mut check = data;
    for _ in 0..12 {
        check = (check >> 1) ^ if check & 1 == 1 { 0x63a } else { 0 };
    }
    (data | (check << 12)) ^ if code < 0 { MASK } else { 0 }
}
// A bit stream has no absolute word boundary. Each normal code also
// has a valid inverted alias at a different rotation. Never guess one.
fn identify(mut word: u32) -> Option<(i16, i16)> {
    let mut pair = (0, 0);
    for _ in 0..23 {
        for (w, sign) in [(word, 1), (word ^ MASK, -1)] {
            if w & 0xe00 != 0x800 {
                continue;
            }
            let c = (w & 511) as i16;
            if codeword(c) == w && CODES.binary_search(&c).is_ok() {
                if sign == 1 { pair.0 = c } else { pair.1 = -c }
            }
        }
        word = (word >> 1) | ((word & 1) << 22);
    }
    (pair.0 != 0 && pair.1 != 0).then_some(pair)
}
pub(crate) struct Gate {
    found: Option<(i16, i16)>,
    pattern: u32,
    dc: f32,
    low: [f32; 3],
    phase: u32,
    sums: [f32; 8],
    bits: [u64; 8],
    index: usize,
    ticks: u32,
    hold: u32,
}
impl Gate {
    pub fn new(code: i16) -> Self {
        Self {
            found: None,
            pattern: if code == MONITOR { 0 } else { codeword(code) },
            dc: 0.,
            low: [0.; 3],
            phase: 0,
            sums: [0.; 8],
            bits: [0; 8],
            index: 0,
            ticks: 0,
            hold: 0,
        }
    }
    pub fn open(&self) -> bool {
        self.pattern == 0 || self.hold != 0
    }
    pub fn monitor(&self) -> Option<String> {
        (self.pattern == 0).then(|| match self.found.filter(|_| self.hold != 0) {
            Some((a, b)) => format!("DCS {} / {}", label(a), label(b)),
            None => "DCS searching".to_string(),
        })
    }
    pub fn push(&mut self, mut x: f32) {
        self.dc += 0.00045 * (x - self.dc);
        x -= self.dc;
        for lp in &mut self.low {
            *lp += 0.024 * (x - *lp);
            x = *lp;
        }
        self.sums[self.index] += x;
        // Eight samples per symbol at 134.4 baud, with a fractional clock at 48 kHz.
        self.phase += 1344 * 8;
        if self.phase < 480000 {
            return;
        }
        self.phase -= 480000;
        self.hold = self.hold.saturating_sub(1);
        self.ticks = self.ticks.saturating_add(1);
        let sum = self.sums.iter().sum::<f32>();
        self.index = (self.index + 1) % 8;
        self.sums[self.index] = 0.;
        let seen = &mut self.bits[self.index];
        *seen = (*seen >> 1) | (u64::from(sum > 0.) << 45);
        if self.ticks >= 46 * 8 && sum.abs() > 0.01 {
            // Require two consecutive repeats at the same alignment. A single
            // coincidental word or an isolated impulse must not unmute audio.
            let a = (*seen as u32) & MASK;
            let b = (*seen >> 23) as u32;
            if (a ^ b).count_ones() > 2 {
                return;
            }
            if self.pattern == 0 {
                if a == b
                    && let Some(pair) = identify(a)
                {
                    self.found = Some(pair);
                    self.hold = 220;
                }
                return;
            }
            let mut w = self.pattern;
            for _ in 0..23 {
                if (w ^ a).count_ones() <= 1 && (w ^ b).count_ones() <= 1 {
                    self.hold = 220;
                    break;
                }
                w = (w >> 1) | ((w & 1) << 22);
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn aliases_and_live_monitor() {
        for &c in CODES {
            let (n, i) = identify(codeword(c)).unwrap();
            assert_eq!(n, c);
            assert_eq!(identify(codeword(i)), Some((n, i)));
        }
        assert_eq!(identify(codeword(0o023)), Some((0o023, -0o047)));
        let mut g = Gate::new(MONITOR);
        assert!(g.open());
        for k in 0u64..48000 {
            let bit = k * 1344 / 480000 % 23;
            g.push(if (codeword(-0o047) >> bit) & 1 != 0 {
                0.12
            } else {
                -0.12
            });
        }
        assert_eq!(g.monitor().unwrap(), "DCS 023N / 047I");
        for _ in 0..48000 {
            g.push(0.)
        }
        assert_eq!(g.monitor().unwrap(), "DCS searching");
    }
    #[test]
    fn standard_word_and_polarity() {
        assert_eq!(codeword(0o065), 0b10111010001100000110101);
        assert_eq!(codeword(0o023) ^ codeword(-0o023), MASK);
        assert_eq!(parse("023i"), Ok(-0o023));
        assert!(parse("008").is_err());
        for code in CODES {
            assert_eq!(parse(&label(*code)), Ok(*code))
        }
        for wanted in [0o023, -0o023, 0o754] {
            let mut g = Gate::new(wanted);
            for code in [-wanted, 0o065, wanted] {
                for i in 0u64..48000 {
                    let bit = ((i + 157) * 1344 / 480000) % 23;
                    let x = if (codeword(code) >> bit) & 1 != 0 {
                        0.12
                    } else {
                        -0.12
                    };
                    g.push(x + 0.2 * (i as f32 * 0.13).sin() + 0.04)
                }
                assert_eq!(g.open(), code == wanted)
            }
            for _ in 0..48000 {
                g.push(0.)
            }
            assert!(!g.open())
        }
    }
}
