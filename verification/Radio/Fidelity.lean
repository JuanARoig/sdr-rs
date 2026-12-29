import Std
import Radio.Bindings

namespace Radio.Fidelity

/-- Round up the Blackman design length, cap work and keep one central tap. -/
def taps (rate transition : Nat) : Nat :=
  let t := max 1 transition
  let n := (6*rate + t - 1)/t
  2 * (min 767 (max 63 n) / 2) + 1

theorem oddBounded (rate width : Nat) :
    63 ≤ taps rate width ∧ taps rate width ≤ 767 ∧ taps rate width % 2 = 1 := by
  simp only [taps]
  omega

/-- The extra endpoint bank is valid even for the last fractional delay. -/
def phase (clock output count : Nat) : Nat × Nat :=
  (clock * count / output, clock * count % output)

theorem phasePair (clock output count : Nat) (hc : clock < output) (hn : 0 < count) :
    (phase clock output count).1 + 1 ≤ count ∧ (phase clock output count).2 < output := by
  have ho : 0 < output := by omega
  refine ⟨?_, Nat.mod_lt _ ho⟩
  change clock * count / output < count
  rw [Nat.div_lt_iff_lt_mul ho, Nat.mul_comm count output]
  exact Nat.mul_lt_mul_of_pos_right hc hn

theorem exactClock (clock output count : Nat) :
    (phase clock output count).2 + output * (phase clock output count).1 = clock * count :=
  Nat.mod_add_div _ _

/-- Limit the *total* correction, including room for the channel edges. -/
def bound (rate width offset : Nat) :=
  min (min (width * 3 / 10) 18000) ((rate - width) / 2 - offset)

theorem insideCapture (r w o n : Nat) (fits : 2*o+w ≤ r) (h : n ≤ bound r w o) :
    2*(o+n)+w ≤ r ∧ 10*n ≤ 3*w ∧ n ≤ 18000 := by
  unfold bound at h
  omega

def hold (old : Nat) (audio : Bool) := if audio then 385 else old - 1

theorem tailBound (old : Nat) (a : Bool) (h : old ≤ 385) : hold old a ≤ 385 := by
  cases a <;> simp [hold] <;> omega

def quiet : Nat → Nat
  | 0 => 385
  | n + 1 => hold (quiet n) false

theorem closes (n : Nat) : quiet n = 385 - n := by
  induction n with
  | zero => rfl
  | succ n ih => simp [quiet, ih, hold, Nat.sub_sub]

def age (a : Nat) (peak : Bool) := if peak then min (a+1) 120 else a-6

theorem ageBounds (a : Nat) (peak : Bool) (h : a ≤ 120) :
    age a peak ≤ 120 ∧ age a peak ≤ a+1 := by
  cases peak <;> simp [age] <;> omega

theorem notchNeighborhood (i : Nat) (a : 3 ≤ i) (b : i ≤ 40) :
    i - 1 < i ∧ i + 1 < 257 := by omega

theorem overlapIndex (pos : Nat) (h : pos < 256) : 256 + pos < 512 := by omega

/-- Ideal integer sum/difference matrix, before rounding and limiting. -/
theorem stereoIdentity (left right : Int) :
    (left + right) + (left - right) = 2 * left ∧
    (left + right) - (left - right) = 2 * right := by omega

/-- The previous and applied levels are in hundredths of an envelope unit. -/
def stableLevel (old envelope floor : Nat) : Nat :=
  let target := max envelope floor
  min (max old (max (100*floor) (97*target))) (103*target)

theorem levelBounds (old e f : Nat) :
    100*f ≤ stableLevel old e f ∧
    97*max e f ≤ stableLevel old e f ∧ stableLevel old e f ≤ 103*max e f := by
  simp only [stableLevel]
  omega

theorem noRipple (old e f : Nat) (safe : 100*f ≤ old)
    (lo : 97*max e f ≤ old) (hi : old ≤ 103*max e f) :
    stableLevel old e f = old := by
  simp only [stableLevel]
  omega

theorem steadyLevel (old e f : Nat) :
    stableLevel (stableLevel old e f) e f = stableLevel old e f := by
  obtain ⟨safe, lo, hi⟩ := levelBounds old e f
  exact noRipple _ _ _ safe lo hi

/-- Rapid changes in the energy of a 10 ms window start a voice hold.
The two comparisons are strict, including at the 16:1 boundary. -/
def voiceChanged (power low high : Nat) : Bool :=
  decide (power > 16 * low ∨ high > 16 * power)

theorem voiceSteady (p lo hi : Nat) (l : p ≤ 16 * lo) (h : hi ≤ 16 * p) :
    voiceChanged p lo hi = false := by
  simp [voiceChanged, Nat.not_lt.mpr l, Nat.not_lt.mpr h]

def voiceHold (old : Nat) (changed : Bool) :=
  if changed then 150 else old - 1

theorem voiceHoldBound (old : Nat) (h : old ≤ 150) (changed : Bool) :
    voiceHold old changed ≤ 150 := by
  cases changed <;> simp [voiceHold] <;> omega

def unrefreshed : Nat → Nat
  | 0 => voiceHold 0 true
  | n + 1 => voiceHold (unrefreshed n) false

theorem releaseWindows (n : Nat) : unrefreshed n = 150 - n := by
  induction n with
  | zero => rfl
  | succ n ih => simp [unrefreshed, ih, voiceHold, Nat.sub_sub]

theorem voiceClock : 480 * 1000 = 10 * 48000 ∧ 150 * 480 = 72000 := by decide

def voiceBlend (old : Nat) (active : Bool) :=
  if active then min 10000 (old + 50) else old - 1

theorem blendBounds (w : Nat) (h : w ≤ 10000) :
    w ≤ voiceBlend w true ∧ voiceBlend w true ≤ 10000 ∧
    voiceBlend w false ≤ w ∧ voiceBlend w false + 1 ≥ w := by
  simp only [voiceBlend, if_true, Bool.false_eq_true, if_false]
  omega

/-- Levels are in hundredths. This model covers the divisor before
interpolation. The floating-point gain and filter are tested in Rust. -/
def voiceTarget (fm : Bool) (anchor ordinary floor : Nat) :=
  max (100 * floor) (if fm then max (min (130 * anchor) 6500) (60 * ordinary)
                    else 85 * anchor)

theorem voiceFloor (fm : Bool) (a o f : Nat) (hf : 0 < f) :
    0 < voiceTarget fm a o f ∧ 100 * f ≤ voiceTarget fm a o f := by
  unfold voiceTarget
  omega

theorem nominalDeviation (a o : Nat) (ha : a ≥ 50) (ho : o ≤ 108) :
    voiceTarget true a o 4 = 6500 := by
  simp only [voiceTarget, if_true]
  omega

/-- The NFM three-tap aperture correction has unit gain at DC and
first moment 1/2 sample, using coefficients scaled by 40. -/
theorem apertureDelay :
    (17 + 26 - 3 : Int) = 40 ∧ (26 - 2*3 : Int) * 2 = 40 := by decide

/-- The detector uses the peak and mean *power* over 480 frames.
Ratio zero disables the crest trigger for other demodulators. -/
def crestWindows (old ratio peak mean : Nat) : Nat :=
  if 0 < ratio ∧ ratio * mean < peak then min 5 (old + 1) else 0

theorem crestBound (old ratio p m : Nat) : crestWindows old ratio p m ≤ 5 := by
  unfold crestWindows
  split <;> omega

theorem crestResets (old ratio p m : Nat) (h : p ≤ ratio * m) :
    crestWindows old ratio p m = 0 := by
  simp [crestWindows, Nat.not_lt.mpr h]

theorem crestTrigger (old ratio p m : Nat) :
    crestWindows old ratio p m = 5 ↔ 0 < ratio ∧ ratio * m < p ∧ 4 ≤ old := by
  unfold crestWindows
  split <;> omega

theorem crestClock : 5 * 480 * 1000 = 50 * 48000 := by decide

/-- Normalize level to one. Power and peak are percentages, so the
15-point fade and a trim of 5% of peak error use units of 1/30000. -/
def steadyWeight (power : Int) := min 15 (max 0 (power - 65))
def trimUnits (peak : Int) := min 10 (max (-10) (peak - 100))
def sidebandLevel (power peak floor : Int) :=
  max floor (30000 + steadyWeight power * trimUnits peak)

theorem trimBound (power peak floor : Int) (hf : floor ≤ 30000) :
    floor ≤ sidebandLevel power peak floor ∧
    29850 ≤ sidebandLevel power peak floor ∧ sidebandLevel power peak floor ≤ 30150 := by
  have hw : 0 ≤ steadyWeight power ∧ steadyWeight power ≤ 15 := by
    unfold steadyWeight
    omega
  have ht : -10 ≤ trimUnits peak ∧ trimUnits peak ≤ 10 := by
    unfold trimUnits
    omega
  have lo := Int.mul_le_mul_of_nonneg_left ht.1 hw.1
  have hi := Int.mul_le_mul_of_nonneg_left ht.2 hw.1
  unfold sidebandLevel
  omega

theorem trimBypass (power peak floor : Int) (hp : power ≤ 65) (hf : floor ≤ 30000) :
    sidebandLevel power peak floor = 30000 := by
  have hw : steadyWeight power = 0 := by unfold steadyWeight; omega
  simp [sidebandLevel, hw]
  omega

/-- Exact numerator of the time correction, in units of
1 / (input sample rate * audio rate) seconds. -/
def inputTicks (div taps : Nat) := 15 * (div - 1) + div * (taps / 2 + 1)

def sidebandOrigin (rate div taps phase : Nat) : Int :=
  (inputTicks div taps : Int) * 48000 + phase - rate

theorem halfBandCascade (div : Nat) (hd : div ≥ 1) :
    15 * (2 * div - 1) = 15 * (div - 1) + 15 * div := by omega

theorem firstFrame (r d n p : Nat) :
    sidebandOrigin r d n p + r - p = (inputTicks d n : Int) * 48000 := by
  unfold sidebandOrigin
  omega

theorem fractionalOrigin (r d n p : Nat) (hp : p < r) :
    sidebandOrigin r d n 0 ≤ sidebandOrigin r d n p ∧
    sidebandOrigin r d n p < sidebandOrigin r d n 0 + r := by
  unfold sidebandOrigin
  omega

/-- Opposite frequency shifts cancel the same filter delay in either sideband. -/
theorem sidebandCancellation (shift lag : Int) :
    shift * lag + (-shift) * lag = 0 := by
  rw [Int.neg_mul]
  omega

def keySpeed (wpm : Nat) := if wpm = 0 then 50 else min 50 (max 5 wpm)
def cwSpan (wpm : Nat) := min 240 (7200 / keySpeed wpm)

theorem speedBounds (wpm : Nat) : 5 ≤ keySpeed wpm ∧ keySpeed wpm ≤ 50 := by
  unfold keySpeed
  split <;> omega

theorem averagingSpan (wpm : Nat) : 144 ≤ cwSpan wpm ∧ cwSpan wpm ≤ 240 := by
  obtain ⟨lo, hi⟩ := speedBounds wpm
  have h : 144 ≤ 7200 / keySpeed wpm := by
    rw [Nat.le_div_iff_mul_le (by omega)]
    omega
  unfold cwSpan
  omega

/-- One Morse dot at 48 kHz lasts 57600 / WPM samples. -/
theorem withinDot (wpm : Nat) : 8 * cwSpan wpm * keySpeed wpm ≤ 57600 := by
  have h : cwSpan wpm * keySpeed wpm ≤ 7200 :=
    Nat.le_trans (Nat.mul_le_mul_right _ (Nat.min_le_right 240 (7200 / keySpeed wpm)))
      (Nat.div_mul_le_self _ _)
  rw [Nat.mul_assoc]
  omega

/-- Top speech bin of a 512-point DSB audio spectrum sampled at 48 kHz. -/
def dsbTop (width : Nat) := min (width/2) 3600 * 512 / 48000

theorem dsbBand (width : Nat) :
    dsbTop width ≤ 38 ∧ 2 * dsbTop width * 48000 ≤ width * 512 := by
  unfold dsbTop
  omega

/-- Integer control law after rounding the estimated SNR in dB. -/
def autoTarget (db : Nat) := min (39 - db) 13 * 5

def autoStrength (old db : Nat) :=
  let n := min old 65
  min (max (autoTarget db) (n - 5)) (n + 8)

theorem autoBound (old db : Nat) : autoStrength old db ≤ 65 := by
  simp only [autoStrength, autoTarget]
  omega

theorem autoSlew (old db : Nat) (valid : old ≤ 65) :
    autoStrength old db ≤ old + 8 ∧ old ≤ autoStrength old db + 5 := by
  simp only [autoStrength]
  omega

theorem cleanerNeverIncreases (old a b : Nat) (h : a ≤ b) :
    autoStrength old b ≤ autoStrength old a := by
  simp only [autoStrength, autoTarget]
  omega

theorem autoFixed (db : Nat) : autoStrength (autoTarget db) db = autoTarget db := by
  simp only [autoStrength, autoTarget]
  omega

theorem cleanRelease (old db : Nat) (h : 39 ≤ db) :
    autoStrength old db = min old 65 - 5 := by
  simp only [autoStrength, autoTarget]
  omega

theorem noisyAttack (old db : Nat) (h : db ≤ 26) :
    autoStrength old db = min (old + 8) 65 := by
  simp only [autoStrength, autoTarget]
  omega

/-- Count the two guard intervals from edge + 4 through bin 95.
    The median exists and its scratch array has room for all samples. -/
theorem noiseGuard (edge : Nat) (h : edge + 12 ≤ 96) :
    let n := 2 * (96 - (edge + 4))
    16 ≤ n ∧ n ≤ 256 ∧ n / 2 < n := by
  omega

/-- The three-bin window fits the mirrored, time-averaged FM guard. -/
theorem mirroredGuard (edge : Nat) (h : edge + 12 ≤ 96) :
    let pairs := (2 * (96 - (edge + 4))) / 2
    3 ≤ pairs ∧ pairs ≤ 96 := by
  omega

/-- Compare estimates in common units of power before conversion to dB. -/
def fmBackground (medianPower quietPower : Nat) :=
  if 8 * quietPower < medianPower then quietPower else medianPower

theorem fmBackgroundBound (m q : Nat) : fmBackground m q ≤ m := by
  unfold fmBackground
  split <;> omega

theorem keepFlatBackground (m q : Nat) (h : m ≤ 8 * q) :
    fmBackground m q = m := by
  simp [fmBackground, Nat.not_lt.mpr h]

theorem rejectOccupiedBackground (m q : Nat) (h : 8 * q < m) :
    fmBackground m q = q := by
  simp [fmBackground, h]

/-- The time constant is expressed in units of 1/130.
    The ideal pilot cutoff in Hz is 60 * 130 / pilotScale. -/
def pilotScale (n : Nat) := 130 + min n 65

theorem pilotRange (n : Nat) :
    40 * pilotScale n ≤ 60 * 130 ∧ 60 * 130 ≤ 60 * pilotScale n := by
  unfold pilotScale
  omega

theorem pilotMonotone (a b : Nat) (h : a ≤ b) : pilotScale a ≤ pilotScale b := by
  unfold pilotScale
  omega

/-- The estimator only uses past samples. The voice branch is centered
at frame 128. Broadcast FM reuses the last 171 frames of the output FIR. -/
def audioDelay : Nat := 85
def voiceDelay : Nat := 128
def audioLength : Nat := 257
def audioPair (d i : Nat) := (256 - d - i, 256 - d + i)
def advance (cursor : Nat) := (cursor + 1) % audioLength
def nextHop (pos : Nat) := (pos + 1) % 128

theorem support (d i : Nat) (hd : d ≤ voiceDelay) (hi : i ≤ d) :
    (audioPair d i).1 + (audioPair d i).2 = 2 * (256 - d) ∧
    (audioPair d i).2 < audioLength ∧ (audioPair d i).1 ≤ (audioPair d i).2 := by
  simp only [audioPair, audioLength]
  unfold voiceDelay at hd
  omega

theorem historyWindows (pos : Nat) (h : pos < 128) :
    512 - 128 + pos < 512 ∧ nextHop pos < 128 ∧ 0 < 128 - pos := by
  unfold nextHop
  omega

theorem mirroredHistory (c : Nat) (h : c < audioLength) :
    c + audioLength < 2 * audioLength ∧
    advance c + audioLength ≤ 2 * audioLength := by
  have hn := Nat.mod_lt (c + 1) (show 0 < audioLength by decide)
  unfold advance
  omega

theorem maskBins (i : Nat) (h : i < 150) :
    i < 257 ∧ (512 - i) % 512 < 512 ∧ i + 7 < 257 := by omega

theorem strengthFloor (strength : Nat) :
    35 ≤ 100 - min 65 strength ∧ 100 - min 65 strength ≤ 100 := by omega

/-- Exact polynomial before floating point rounding. The old and new
filter gains crossfade over one hop without overshoot. -/
def fadeScale : Int := 128 ^ 9

def fade (i : Int) : Int :=
  i ^ 5 * (126 * 128 ^ 4 + i * (-420 * 128 ^ 3 + i *
    (540 * 128 ^ 2 + i * (-315 * 128 + i * 70))))

set_option maxRecDepth 2048 in
set_option maxHeartbeats 1000000 in
theorem fadeSteps : ∀ i : Fin 128,
    0 ≤ fade i.val ∧ fade i.val ≤ fade (i.val + 1) ∧
    fade (i.val + 1) ≤ fadeScale := by decide +kernel

theorem fadeEndpoints : fade 0 = 0 ∧ fade 128 = fadeScale := by decide

theorem mixIdentity (sample i : Int) :
    (fadeScale - fade i) * sample + fade i * sample = fadeScale * sample := by
  rw [← Int.add_mul, Int.sub_add_cancel]

/-- Density and previous activity are in thousandths. Use denominators
11000 and 5060 to retain both ramps without rounding their ratios. -/
def voiceMemory (prior density : Nat) :=
  max (11 * (prior - 2)) (min 11000 (50 * (480 - density)))

def voiceWeight (density : Nat) :=
  min 5060 (max (92 * (90 - density)) (11 * (density - 580)))

theorem voiceBounds (prior density : Nat) (h : prior ≤ 1000) :
    voiceMemory prior density ≤ 11000 ∧ voiceWeight density ≤ 5060 := by
  unfold voiceMemory voiceWeight
  omega

theorem speechPasses (d : Nat) (lo : 90 ≤ d) (hi : d ≤ 580) :
    voiceWeight d = 0 := by
  unfold voiceWeight
  omega

theorem flatRelease (prior d : Nat) (h : 480 ≤ d) :
    voiceMemory prior d = 11 * (prior - 2) := by
  unfold voiceMemory
  omega

def reserve (rate iq : Nat) :=
  min (max (3 * rate / 50) (2 * (16384 * rate / max iq 1))) (rate / 8)

theorem boundedReserve (rate iq : Nat) :
    3 * rate / 50 ≤ reserve rate iq ∧ reserve rate iq ≤ rate / 8 ∧
    reserve rate iq ≤ rate / 4 := by
  unfold reserve
  omega

theorem transferCapacity :
    32768 * 32 = 131072 * 8 ∧ 32768 / 2 * 1000 = 16 * 1024000 ∧
    reserve 48000 1024000 = 2880 := by decide

/-- Actual filter taps from the generator, grouped modulo the pilot
period. Taps and quadrature references use a scale of 10^12. -/
def projection (reference : List Int) :=
  ((Radio.Bindings.pilotGroups.zip reference).map fun p => p.1 * p.2).sum

theorem pilotPeriod : (19000 * 48) % 48000 = 0 := by decide

theorem dcBound :
    Radio.Bindings.pilotGroups.length = 48 ∧
    (Radio.Bindings.pilotGroups.sum - 1000000000000).natAbs < 100 := by decide +kernel

def pilotCos : List Int :=
  [1000000000000, -793353340291, 258819045103, 382683432365, -866025403784, 991444861374,
   -707106781187, 130526192220, 500000000000, -923879532511, 965925826289, -608761429009,
   0, 608761429009, -965925826289, 923879532511, -500000000000, -130526192220,
   707106781187, -991444861374, 866025403784, -382683432365, -258819045103, 793353340291,
   -1000000000000, 793353340291, -258819045103, -382683432365, 866025403784, -991444861374,
   707106781187, -130526192220, -500000000000, 923879532511, -965925826289, 608761429009,
   0, -608761429009, 965925826289, -923879532511, 500000000000, 130526192220,
   -707106781187, 991444861374, -866025403784, 382683432365, 258819045103, -793353340291]

theorem boundCos : (projection pilotCos).natAbs < 100000000000000 := by
  decide +kernel

def pilotSin : List Int :=
  [0, 608761429009, -965925826289, 923879532511, -500000000000, -130526192220,
   707106781187, -991444861374, 866025403784, -382683432365, -258819045103, 793353340291,
   -1000000000000, 793353340291, -258819045103, -382683432365, 866025403784, -991444861374,
   707106781187, -130526192220, -500000000000, 923879532511, -965925826289, 608761429009,
   0, -608761429009, 965925826289, -923879532511, 500000000000, 130526192220,
   -707106781187, 991444861374, -866025403784, 382683432365, 258819045103, -793353340291,
   1000000000000, -793353340291, 258819045103, 382683432365, -866025403784, 991444861374,
   -707106781187, 130526192220, 500000000000, -923879532511, 965925826289, -608761429009]

theorem boundSin : (projection pilotSin).natAbs < 100000000000000 := by
  decide +kernel

end Radio.Fidelity
