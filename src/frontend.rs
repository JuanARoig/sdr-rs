use crate::{
    dsp::Tap,
    source::{Source, SourceConfig, validate_rate},
};
use anyhow::{Context, Result, ensure};
use rustfft::num_complex::Complex32 as C;

pub fn hardware_hz(dial: u64, offset: i64) -> Result<u64> {
    dial.checked_add_signed(offset)
        .context("Converter offset puts the tuner frequency out of range")
}
pub fn effective_rate(input: u32, div: u32) -> Result<u32> {
    ensure!(
        div.is_power_of_two() && div <= 64,
        "Decimation must be a power of two through 64"
    );
    ensure!(
        input.is_multiple_of(div),
        "Sample rate must divide exactly by the decimation factor"
    );
    validate_rate(input / div)?;
    Ok(input / div)
}
pub struct Front {
    inner: Box<dyn Source>,
    converter: i64,
    rate: u32,
    tap: Option<Tap>,
    raw: Vec<C>,
    reduced: Vec<C>,
}
impl Front {
    pub fn new(inner: Box<dyn Source>, div: u32, converter: i64) -> Result<Self> {
        let rate = effective_rate(inner.rate(), div)?;
        let tap = if div == 1 {
            None
        } else {
            Some(Tap::new(inner.rate(), rate, 0)?)
        };
        Ok(Self {
            inner,
            converter,
            rate,
            tap,
            raw: vec![],
            reduced: vec![],
        })
    }
    // Gain decisions need ADC samples, before decimation removes strong neighbours.
    pub(crate) fn read_observed(
        &mut self,
        dst: &mut [C],
        mut observe: impl FnMut(&[C]),
    ) -> Result<usize> {
        let Some(tap) = &mut self.tap else {
            let n = self.inner.read(dst)?;
            observe(&dst[..n]);
            return Ok(n);
        };
        self.raw.resize(
            (dst.len() * (self.inner.rate() / self.rate) as usize).min(32768),
            C::ZERO,
        );
        loop {
            let n = self.inner.read(&mut self.raw)?;
            if n == 0 {
                return Ok(0);
            }
            for sample in &mut self.raw[..n] {
                if !sample.norm_sqr().is_finite() || sample.norm_sqr() > 1e12 {
                    *sample = C::ZERO;
                }
            }
            observe(&self.raw[..n]);
            tap.process(&self.raw[..n], &mut self.reduced);
            let count = self.reduced.len();
            if count > 0 {
                dst[..count].copy_from_slice(&self.reduced);
                return Ok(count);
            }
        }
    }
}
impl Source for Front {
    fn lost_samples(&self) -> u64 {
        self.inner.lost_samples()
    }
    fn rate(&self) -> u32 {
        self.rate
    }
    fn read(&mut self, dst: &mut [C]) -> Result<usize> {
        self.read_observed(dst, |_| {})
    }
    fn plugin_chain(&mut self) -> Option<&mut crate::plugins::Chain> {
        self.inner.plugin_chain()
    }
    fn transport(&mut self, fmt: crate::protocol::Pcm, compress: bool) -> Result<()> {
        self.inner.transport(fmt, compress)
    }
    fn throughput(&self) -> f64 {
        self.inner.throughput()
    }
    fn spy_info(&mut self) -> Option<crate::spyserver::Capabilities> {
        self.inner.spy_info()
    }
    fn menu(&mut self) -> Option<Vec<crate::remote::Widget>> {
        self.inner.menu()
    }
    fn action(&mut self, a: crate::remote::Action) -> Result<()> {
        self.inner.action(a)
    }
    fn tune(&mut self, hz: u64) -> Result<()> {
        self.inner.tune(hardware_hz(hz, self.converter)?)?;
        if self.tap.is_some() {
            self.tap = Some(Tap::new(self.inner.rate(), self.rate, 0)?);
        }
        Ok(())
    }
    fn configure_rtl(&mut self, c: &SourceConfig) -> Result<()> {
        self.configure_hardware(c)
    }
    fn configure_hardware(&mut self, c: &SourceConfig) -> Result<()> {
        let mut c = c.clone();
        c.center = hardware_hz(c.center, self.converter)?;
        self.inner.configure_hardware(&c)
    }
}
#[test]
fn offset_and_decimation() {
    assert_eq!(
        hardware_hz(11_700_000_000, -10_700_000_000).unwrap(),
        1_000_000_000
    );
    assert!(hardware_hz(50, -51).is_err());
    assert!(effective_rate(1024000, 3).is_err());
    assert!(effective_rate(48000, 64).is_err());
    for d in [1, 2, 4, 8, 16, 32, 64] {
        let mut front = Front::new(SourceConfig::default().open().unwrap(), d, 0).unwrap();
        let mut buf = vec![C::ZERO; 117];
        assert_eq!(front.read(&mut buf).unwrap(), 117);
        assert_eq!(front.rate(), 1024000 / d);
    }
}

#[test]
fn gain_observes_full_rate_before_decimation_without_changing_samples() {
    let cfg = SourceConfig::default();
    for divisor in [1, 4, 64] {
        let mut normal = Front::new(cfg.open().unwrap(), divisor, 0).unwrap();
        let mut watched = Front::new(cfg.open().unwrap(), divisor, 0).unwrap();
        let mut raw = cfg.open().unwrap();
        let mut a = [C::ZERO; 117];
        let mut b = [C::ZERO; 117];
        for _ in 0..4 {
            let mut observed = Vec::new();
            let n = watched
                .read_observed(&mut a, |iq| observed.extend_from_slice(iq))
                .unwrap();
            assert_eq!(n, normal.read(&mut b).unwrap());
            assert_eq!(&a[..n], &b[..n]);
            assert_eq!(observed.len(), n * divisor as usize);
            let mut expected = vec![C::ZERO; observed.len()];
            assert_eq!(raw.read(&mut expected).unwrap(), observed.len());
            assert_eq!(observed, expected);
        }
    }
}
