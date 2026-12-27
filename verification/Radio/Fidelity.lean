import Std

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

end Radio.Fidelity
