import Std

namespace Radio.Listening

/-- Rewind cannot read unfilled frames or the part already overwritten. -/
def lag (request capacity filled : Nat) := min (min request capacity) filled
theorem available (r c n : Nat) : lag r c n ≤ c ∧ lag r c n ≤ n := by
  unfold lag
  omega

theorem safeCursor (r c n : Nat) (h : 0 < lag r c n) :
    n - lag r c n < n ∧ n - lag r c n + lag r c n = n := by
  have := available r c n
  omega

theorem goLive (c n : Nat) : lag 0 c n = 0 := by simp [lag]

def clip (a b n : Nat) : Nat × Nat :=
  (min a n, (if b = 0 then n else min b n) - min a n)

theorem clipEnd (a b n : Nat) : (clip a b n).1 + (clip a b n).2 ≤ n := by
  simp only [clip]
  split <;> omega

theorem remainder (a n : Nat) : (clip a 0 n).1 + (clip a 0 n).2 = n := by
  simp only [clip, if_true]
  omega

def earlier (same : Bool) (capacity : Nat) (frames : List α) :=
  if same then frames.drop (frames.length - capacity) else []

theorem cleanRetune (n : Nat) (xs : List α) : earlier false n xs = [] := by rfl

theorem preRollBound (n : Nat) (xs : List α) :
    (earlier true n xs).length ≤ n := by
  simp [earlier]
  omega

def af (code : Nat) := 87500000 + 100000 * code
theorem fmLimits (k : Nat) (h : 1 ≤ k ∧ k ≤ 204) :
    87600000 ≤ af k ∧ af k ≤ 107900000 := by unfold af; omega

theorem uniqueAlternative (a b : Nat) (h : af a = af b) : a = b := by
  unfold af at h
  omega

def symbol (tree : Nat) (dash : Bool) := min 63 (tree*2+1+dash.toNat)
theorem boundedMorse (tree : Nat) (dash : Bool) : symbol tree dash ≤ 63 := Nat.min_le_left _ _

def retry (attempt : Nat) := if attempt < 8 then 2 ^ min attempt 4 else 0
theorem finiteRetry (n : Nat) (h : 8 ≤ n) : retry n = 0 := by simp [retry, Nat.not_lt.mpr h]
theorem boundedRetry (n : Nat) : retry n ≤ 16 := by
  unfold retry
  split
  · have : min n 4 ≤ 4 := Nat.min_le_right _ _
    exact Nat.pow_le_pow_right (by decide) this
  · omega

def correction (hz : Int) := max (-100000) (min hz 100000)
theorem correctionBound (hz : Int) : -100000 ≤ correction hz ∧ correction hz ≤ 100000 := by
  unfold correction
  omega

theorem secondOffset (center dial delta : Int) : center + (dial - center + delta) = dial + delta := by omega

theorem separateRates (n t prior : Nat) :
    (n * t + prior) / 48000 * 48000 + (n * t + prior) % 48000 = n * t + prior ∧
    (n * t + prior) % 48000 < 48000 := by
  constructor
  · rw [Nat.mul_comm, Nat.div_add_mod]
  · exact Nat.mod_lt _ (by omega)

/-- Frequency attached to the received block, independent of the current GUI dial. -/
def currentSample (measured : Option Nat) (dial : Nat) : Bool :=
  measured == some dial

theorem acceptCurrent (hz : Nat) : currentSample (some hz) hz = true := by
  simp [currentSample]

theorem rejectQueued (old dial : Nat) (h : old ≠ dial) :
    currentSample (some old) dial = false := by
  simp [currentSample, h]

theorem rejectMissing (dial : Nat) : currentSample none dial = false := by
  simp [currentSample]

theorem attribution (sample : Option Nat) (a b : Nat)
    (ha : currentSample sample a = true) (hb : currentSample sample b = true) :
    a = b := by
  simp [currentSample] at ha hb
  exact Option.some.inj (ha.symm.trans hb)

/-- An armed trigger can spend time waiting with no open file. -/
def recordingVisible (live armed file : Bool) := live && armed && file

theorem visibleIffOpen (live armed file : Bool) :
    recordingVisible live armed file = true ↔ live = true ∧ armed = true ∧ file = true := by
  simp [recordingVisible, and_assoc]

theorem noFile (live armed : Bool) : recordingVisible live armed false = false := by
  simp [recordingVisible]

theorem disarmed (live file : Bool) : recordingVisible live false file = false := by
  simp [recordingVisible]

theorem stopped (armed file : Bool) : recordingVisible false armed file = false := by
  rfl

def tailDone (quiet seconds : Nat) : Bool := decide (quiet ≥ seconds * 48000)

theorem tailBoundary (seconds : Nat) : tailDone (seconds * 48000) seconds = true := by
  simp [tailDone]

theorem tailMonotone (a b seconds : Nat) (h : a ≤ b) (done : tailDone a seconds = true) :
    tailDone b seconds = true := by
  simp [tailDone] at *
  omega

end Radio.Listening
