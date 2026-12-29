//! The correction of a choice among many tried runs (docs/spec/qql.md §2.7b): the Deflated
//! Sharpe Ratio of Bailey & López de Prado (2014), "The Deflated Sharpe Ratio: Correcting
//! for Selection Bias, Backtest Overfitting and Non-Normality".
//!
//! The inputs are daily returns of non-overlapping stretches, never the returns of
//! windows that overlap each other (windows a month apart share about 98% of their days).

/// The standard normal distribution function (Hart's double-precision algorithm, as in
/// West, "Better approximations to cumulative normal functions", 2005).
pub fn normal_cdf(x: f64) -> f64 {
    let xabs = x.abs();
    let cumnorm = if xabs > 37.0 {
        0.0
    } else {
        let exponential = (-xabs * xabs / 2.0).exp();
        if xabs < 7.071_067_811_865_475 {
            let mut build = 3.526_249_659_989_11e-2 * xabs + 0.700_383_064_443_688;
            build = build * xabs + 6.373_962_203_531_65;
            build = build * xabs + 33.912_866_078_383;
            build = build * xabs + 112.079_291_497_871;
            build = build * xabs + 221.213_596_169_931;
            build = build * xabs + 220.206_867_912_376;
            let mut divisor = 8.838_834_764_831_84e-2 * xabs + 1.755_667_163_182_64;
            divisor = divisor * xabs + 16.064_177_579_207;
            divisor = divisor * xabs + 86.780_732_202_946_1;
            divisor = divisor * xabs + 296.564_248_779_674;
            divisor = divisor * xabs + 637.333_633_378_831;
            divisor = divisor * xabs + 793.826_512_519_948;
            divisor = divisor * xabs + 440.413_735_824_752;
            exponential * build / divisor
        } else {
            let mut build = xabs + 0.65;
            build = xabs + 4.0 / build;
            build = xabs + 3.0 / build;
            build = xabs + 2.0 / build;
            build = xabs + 1.0 / build;
            exponential / build / 2.506_628_274_631
        }
    };
    if x > 0.0 { 1.0 - cumnorm } else { cumnorm }
}

/// The inverse of [`normal_cdf`] on (0, 1) (Acklam's rational approximation and one step of
/// Halley's method); NaN outside.
pub fn normal_quantile(p: f64) -> f64 {
    if !(p > 0.0 && p < 1.0) {
        return f64::NAN;
    }
    const A: [f64; 6] = [
        -3.969_683_028_665_376e1,
        2.209_460_984_245_205e2,
        -2.759_285_104_469_687e2,
        1.383_577_518_672_69e2,
        -3.066_479_806_614_716e1,
        2.506_628_277_459_239,
    ];
    const B: [f64; 5] = [
        -5.447_609_879_822_406e1,
        1.615_858_368_580_409e2,
        -1.556_989_798_598_866e2,
        6.680_131_188_771_972e1,
        -1.328_068_155_288_572e1,
    ];
    const C: [f64; 6] = [
        -7.784_894_002_430_293e-3,
        -3.223_964_580_411_365e-1,
        -2.400_758_277_161_838,
        -2.549_732_539_343_734,
        4.374_664_141_464_968,
        2.938_163_982_698_783,
    ];
    const D: [f64; 4] = [
        7.784_695_709_041_462e-3,
        3.224_671_290_700_398e-1,
        2.445_134_137_142_996,
        3.754_408_661_907_416,
    ];
    let low = 0.02425;
    let x = if p < low {
        let q = (-2.0 * p.ln()).sqrt();
        (((((C[0] * q + C[1]) * q + C[2]) * q + C[3]) * q + C[4]) * q + C[5])
            / ((((D[0] * q + D[1]) * q + D[2]) * q + D[3]) * q + 1.0)
    } else if p <= 1.0 - low {
        let q = p - 0.5;
        let r = q * q;
        (((((A[0] * r + A[1]) * r + A[2]) * r + A[3]) * r + A[4]) * r + A[5]) * q
            / (((((B[0] * r + B[1]) * r + B[2]) * r + B[3]) * r + B[4]) * r + 1.0)
    } else {
        let q = (-2.0 * (1.0 - p).ln()).sqrt();
        -(((((C[0] * q + C[1]) * q + C[2]) * q + C[3]) * q + C[4]) * q + C[5])
            / ((((D[0] * q + D[1]) * q + D[2]) * q + D[3]) * q + 1.0)
    };
    // One Halley step.
    let e = normal_cdf(x) - p;
    let u = e * (2.0 * std::f64::consts::PI).sqrt() * (x * x / 2.0).exp();
    x - u / (1.0 + x * u / 2.0)
}

/// The Euler–Mascheroni constant.
const EULER_GAMMA: f64 = 0.577_215_664_901_532_9;

/// The moments of a return series: the number of returns, the mean, the standard deviation
/// (with `n - 1`), the skewness and the (non-excess) kurtosis. `None` below 3 returns or
/// with no variance.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Moments {
    pub n: usize,
    pub mean: f64,
    pub std: f64,
    pub skew: f64,
    pub kurtosis: f64,
}

impl Moments {
    pub fn of(returns: &[f64]) -> Option<Moments> {
        let n = returns.len();
        if n < 3 || returns.iter().any(|r| !r.is_finite()) {
            return None;
        }
        let nf = n as f64;
        let mean = returns.iter().sum::<f64>() / nf;
        let m2 = returns.iter().map(|r| (r - mean).powi(2)).sum::<f64>() / nf;
        if m2 <= 0.0 || !m2.is_finite() {
            return None;
        }
        let m3 = returns.iter().map(|r| (r - mean).powi(3)).sum::<f64>() / nf;
        let m4 = returns.iter().map(|r| (r - mean).powi(4)).sum::<f64>() / nf;
        Some(Moments {
            n,
            mean,
            std: (m2 * nf / (nf - 1.0)).sqrt(),
            skew: m3 / m2.powf(1.5),
            kurtosis: m4 / (m2 * m2),
        })
    }

    /// The Sharpe ratio per period (the mean over the standard deviation; no risk-free rate).
    pub fn sharpe(&self) -> f64 {
        self.mean / self.std
    }
}

/// The Sharpe ratio a choice among `trials` independent runs reaches by chance alone, when
/// the runs' Sharpe ratios vary with `variance`: `sqrt(variance) · ((1 - γ) Φ⁻¹(1 - 1/N)
/// + γ Φ⁻¹(1 - 1/(N e)))`. `None` below 2 trials.
pub fn expected_max_sharpe(trials: usize, variance: f64) -> Option<f64> {
    if trials < 2 || variance.is_nan() || variance < 0.0 {
        return None;
    }
    let n = trials as f64;
    Some(
        variance.sqrt()
            * ((1.0 - EULER_GAMMA) * normal_quantile(1.0 - 1.0 / n)
                + EULER_GAMMA * normal_quantile(1.0 - 1.0 / (n * std::f64::consts::E))),
    )
}

/// The probability that the true Sharpe ratio is above `benchmark` (per period), given the
/// observed `sharpe` of a series with the moments `m`:
/// `Φ((SR - SR0) sqrt(n - 1) / sqrt(1 - skew · SR + (kurtosis - 1)/4 · SR²))`.
/// With `benchmark` the [`expected_max_sharpe`] of the trials it is the Deflated Sharpe
/// Ratio. `None` when the denominator is not positive.
pub fn probabilistic_sharpe(sharpe: f64, benchmark: f64, m: &Moments) -> Option<f64> {
    let denominator = 1.0 - m.skew * sharpe + (m.kurtosis - 1.0) / 4.0 * sharpe * sharpe;
    if denominator.is_nan() || denominator <= 0.0 {
        return None;
    }
    Some(normal_cdf(
        (sharpe - benchmark) * ((m.n - 1) as f64).sqrt() / denominator.sqrt(),
    ))
}

/// What [`deflate`] finds of the tried runs.
#[derive(Clone, PartialEq, Debug)]
pub struct Deflation {
    /// The days of the returns each run is measured over (the same for every run that has
    /// them all).
    pub days: usize,
    /// Per run, in the order given: its daily Sharpe ratio, skewness and kurtosis; `None`
    /// when the returns have no variance (or fewer than three).
    pub runs: Vec<Option<RunMoments>>,
    /// The run with the largest Sharpe ratio, and what chance alone would reach.
    pub best: Option<Best>,
    /// Where the variance of the Sharpe ratios comes from.
    pub variance_source: VarianceSource,
    /// How many Sharpe ratios the variance is taken over (this query's runs and the earlier
    /// tries'). The fewer, the less the variance is to be trusted: two close ones give a chance
    /// bar near zero.
    pub variance_n: usize,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct RunMoments {
    pub sharpe: f64,
    pub skew: f64,
    pub kurtosis: f64,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Best {
    /// The index in the runs given.
    pub run: usize,
    pub sharpe: f64,
    /// The probability that its true Sharpe ratio is above zero, not deflated.
    pub psr: Option<f64>,
    /// The Sharpe ratio the best of the trials reaches by chance (`None` below two trials,
    /// or when the variance of the Sharpe ratios is not known).
    pub sr0: Option<f64>,
    /// The Deflated Sharpe Ratio: the probability that its true Sharpe ratio is above `sr0`
    /// (`None` when `sr0` is).
    pub dsr: Option<f64>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum VarianceSource {
    /// The sample variance of the runs' Sharpe ratios (two runs with a Sharpe ratio or more).
    Runs,
    /// The same, with the Sharpe ratios earlier tries had over the same sample.
    RunsAndHistory,
    /// Fewer than two runs have a Sharpe ratio, so the variance is not known and nothing is
    /// put in its place: no chance bar and no Deflated Sharpe Ratio.
    Unavailable,
}

/// The Deflated Sharpe Ratio of the best of `returns` (the daily returns of each tried run,
/// over the same days), given that `trials` runs were tried in all (`trials` is at least
/// the number of runs: the others were tried earlier and their returns are not at hand).
/// `earlier` are the Sharpe ratios of other tries over the same sample (their returns are not at
/// hand either, but their Sharpe ratios were kept): they join the variance among the tries, not
/// the choice of the best.
pub fn deflate(returns: &[Vec<f64>], trials: usize, earlier: &[f64]) -> Deflation {
    let days = returns.iter().map(Vec::len).max().unwrap_or(0);
    let moments: Vec<Option<Moments>> = returns.iter().map(|r| Moments::of(r)).collect();
    let runs: Vec<Option<RunMoments>> = moments
        .iter()
        .map(|m| {
            m.map(|m| RunMoments {
                sharpe: m.sharpe(),
                skew: m.skew,
                kurtosis: m.kurtosis,
            })
        })
        .collect();
    let mut sharpes: Vec<f64> = runs.iter().flatten().map(|r| r.sharpe).collect();
    sharpes.extend(earlier.iter().copied().filter(|s| s.is_finite()));
    let variance = (sharpes.len() >= 2).then(|| {
        let mean = sharpes.iter().sum::<f64>() / sharpes.len() as f64;
        sharpes.iter().map(|s| (s - mean).powi(2)).sum::<f64>() / (sharpes.len() - 1) as f64
    });
    let variance_source = if variance.is_some() {
        if earlier.is_empty() {
            VarianceSource::Runs
        } else {
            VarianceSource::RunsAndHistory
        }
    } else {
        VarianceSource::Unavailable
    };
    let best = runs
        .iter()
        .enumerate()
        .filter_map(|(i, r)| r.map(|r| (i, r)))
        .max_by(|a, b| a.1.sharpe.total_cmp(&b.1.sharpe))
        .map(|(run, r)| {
            let m = moments[run].expect("a run with moments");
            let sr0 = variance.and_then(|v| expected_max_sharpe(trials, v));
            Best {
                run,
                sharpe: r.sharpe,
                psr: probabilistic_sharpe(r.sharpe, 0.0, &m),
                sr0,
                dsr: sr0.and_then(|sr0| probabilistic_sharpe(r.sharpe, sr0, &m)),
            }
        });
    Deflation {
        days,
        runs,
        best,
        variance_source,
        variance_n: sharpes.len(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_normal_distribution_function_and_its_inverse() {
        assert!((normal_cdf(0.0) - 0.5).abs() < 1e-15);
        assert!((normal_cdf(1.959_963_984_540_054) - 0.975).abs() < 1e-12);
        assert!((normal_cdf(-1.0) - 0.158_655_253_931_457_05).abs() < 1e-12);
        assert!((normal_quantile(0.975) - 1.959_963_984_540_054).abs() < 1e-9);
        for p in [1e-6, 0.01, 0.2, 0.5, 0.9, 0.999] {
            assert!((normal_cdf(normal_quantile(p)) - p).abs() < 1e-12, "{p}");
        }
        assert!(normal_quantile(0.0).is_nan() && normal_quantile(1.0).is_nan());
    }

    #[test]
    fn the_expected_maximum_grows_with_the_trials() {
        // Bailey & López de Prado: with a unit variance, the maximum of 100 trials is
        // about 2.5 (E[max] of 100 standard normals is 2.5076).
        let at_100 = expected_max_sharpe(100, 1.0).unwrap();
        assert!((at_100 - 2.5).abs() < 0.1, "{at_100}");
        assert!(expected_max_sharpe(1000, 1.0).unwrap() > at_100);
        assert_eq!(expected_max_sharpe(1, 1.0), None);
        assert!((expected_max_sharpe(100, 0.04).unwrap() - at_100 * 0.2).abs() < 1e-12);
    }

    #[test]
    fn the_probabilistic_sharpe_of_a_normal_series() {
        // Normal returns (skew 0, kurtosis 3): the denominator is sqrt(1 + SR²/2).
        let m = Moments {
            n: 251,
            mean: 0.0,
            std: 1.0,
            skew: 0.0,
            kurtosis: 3.0,
        };
        let sr: f64 = 0.1;
        let want = normal_cdf((sr - 0.0) * 250f64.sqrt() / (1.0 + sr * sr / 2.0).sqrt());
        assert!((probabilistic_sharpe(sr, 0.0, &m).unwrap() - want).abs() < 1e-12);
        // Against a benchmark above the observed value it is below one half.
        assert!(probabilistic_sharpe(sr, 0.2, &m).unwrap() < 0.5);
    }

    #[test]
    fn the_moments_of_a_series() {
        let m = Moments::of(&[1.0, 2.0, 3.0, 4.0, 5.0]).unwrap();
        assert_eq!(m.n, 5);
        assert!((m.mean - 3.0).abs() < 1e-12);
        assert!((m.std - 2.5f64.sqrt()).abs() < 1e-12);
        assert!(m.skew.abs() < 1e-12);
        assert!((m.kurtosis - 1.7).abs() < 1e-12);
        assert!(Moments::of(&[1.0, 1.0, 1.0]).is_none());
        assert!(Moments::of(&[1.0, f64::NAN, 2.0, 3.0]).is_none());
    }

    #[test]
    fn the_best_of_many_trials_is_deflated() {
        // Two series of 250 days; the first has the larger Sharpe ratio.
        let a: Vec<f64> = (0..250)
            .map(|t| 0.001 + ((t * 7) % 11) as f64 * 0.001 - 0.005)
            .collect();
        let b: Vec<f64> = (0..250)
            .map(|t| ((t * 5) % 13) as f64 * 0.001 - 0.006)
            .collect();
        let few = deflate(&[a.clone(), b.clone()], 2, &[]);
        let many = deflate(&[a.clone(), b.clone()], 200, &[]);
        assert_eq!(few.days, 250);
        assert_eq!(few.variance_source, VarianceSource::Runs);
        // The variance is over the two Sharpe ratios: the count is told so that few can be seen.
        assert_eq!(few.variance_n, 2);
        let (few_best, many_best) = (few.best.unwrap(), many.best.unwrap());
        assert_eq!(few_best.run, many_best.run);
        // More trials: a larger bar by chance, and a smaller probability of beating it.
        assert!(many_best.sr0.unwrap() > few_best.sr0.unwrap());
        assert!(many_best.dsr.unwrap() < few_best.dsr.unwrap());
        // Not deflated: the same for both.
        assert_eq!(few_best.psr, many_best.psr);
        // One trial has no deflation.
        let one = deflate(std::slice::from_ref(&a), 1, &[]);
        assert_eq!(one.variance_source, VarianceSource::Unavailable);
        assert_eq!(one.best.unwrap().dsr, None);
        assert!(one.best.unwrap().psr.is_some());
        // A run with no variance is not a candidate.
        let flat = deflate(&[vec![0.0; 250]], 5, &[]);
        assert_eq!(flat.runs, vec![None]);
        assert_eq!(flat.best, None);
        // Several trials but one Sharpe ratio: the variance is not known, and nothing stands in
        // for it (not the variance of a single estimate): no bar, no deflated ratio.
        let lone = deflate(&[a.clone(), vec![0.0; 250]], 5, &[]);
        assert_eq!(lone.variance_source, VarianceSource::Unavailable);
        assert_eq!(lone.runs[1], None);
        let best = lone.best.unwrap();
        assert_eq!((best.run, best.sr0, best.dsr), (0, None, None));
        assert!(best.psr.is_some());
        // The same with trials counted from earlier queries around one run.
        assert_eq!(
            deflate(std::slice::from_ref(&a), 50, &[]).best.unwrap().dsr,
            None
        );
        // The Sharpe ratios earlier tries had over the same sample give the variance a lone
        // run lacks: now there is a bar, from the variance among all of them.
        let sharpe = deflate(std::slice::from_ref(&a), 1, &[])
            .best
            .unwrap()
            .sharpe;
        let with_history = deflate(std::slice::from_ref(&a), 3, &[sharpe - 0.02, sharpe - 0.05]);
        assert_eq!(with_history.variance_source, VarianceSource::RunsAndHistory);
        let best = with_history.best.unwrap();
        assert_eq!(best.run, 0);
        assert!(best.sr0.unwrap() > 0.0 && best.dsr.is_some());
        // They are not candidates for the best, whatever they are: the best is of this query.
        let strong = deflate(std::slice::from_ref(&a), 3, &[sharpe + 1.0, sharpe + 2.0]);
        assert_eq!(strong.best.unwrap().run, 0);
        // One run and one earlier Sharpe ratio make two: a variance. None of them: not.
        assert!(
            deflate(std::slice::from_ref(&a), 2, &[sharpe - 0.1])
                .best
                .unwrap()
                .dsr
                .is_some()
        );
        assert_eq!(
            deflate(std::slice::from_ref(&a), 2, &[]).best.unwrap().dsr,
            None
        );
        // A non-finite earlier value is not a Sharpe ratio.
        assert_eq!(
            deflate(std::slice::from_ref(&a), 2, &[f64::NAN]).variance_source,
            VarianceSource::Unavailable
        );
    }
}
