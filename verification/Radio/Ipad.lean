namespace Radio.Ipad

/- Model the non-wrapping byte counters in RTLBridge. On reset Rust rejects
   a backwards counter. The ring holds 2^20 complete pairs. -/
def oldest (w : Nat) := (w - 2097152 + 1) / 2 * 2
def firstByte (c w : Nat) := max c (oldest w)
def pairs (c w k : Nat) := min ((w - firstByte c w) / 2) k
def next (c w k : Nat) := firstByte c w + 2 * pairs c w k
def offset (c w : Nat) := firstByte c w % 2097152
def front (c w k : Nat) := min (2 * pairs c w k) (2097152 - offset c w)
def back (c w k : Nat) := 2 * pairs c w k - front c w k

theorem oldestAlive (w : Nat) : oldest w ≤ w ∧ w ≤ oldest w + 2097152 := by
  unfold oldest
  omega

theorem skipMinimal (c w : Nat) (aligned : c % 2 = 0)
    (alive : w ≤ c + 2097152) : firstByte c w = c := by
  unfold firstByte oldest
  omega

theorem monotonic (c w : Nat) : c ≤ firstByte c w := Nat.le_max_left _ _

theorem pairBoundary (c w : Nat) (aligned : c % 2 = 0) :
    firstByte c w % 2 = 0 := by
  unfold firstByte oldest
  omega

theorem inRing (c w : Nat) (valid : c ≤ w) :
    firstByte c w ≤ w ∧ w ≤ firstByte c w + 2097152 := by
  have := oldestAlive w
  unfold firstByte
  omega

theorem boundedOutput (c w k : Nat) :
    pairs c w k ≤ k ∧ 2 * pairs c w k ≤ 2097152 := by
  have := oldestAlive w
  unfold pairs firstByte
  omega

theorem noFutureRead (c w k : Nat) (valid : c ≤ w) : next c w k ≤ w := by
  have := inRing c w valid
  unfold next pairs
  omega

theorem cursorAligned (c w k : Nat) (aligned : c % 2 = 0) :
    next c w k % 2 = 0 := by
  have := pairBoundary c w aligned
  unfold next
  omega

theorem noOverflow (c w k : Nat) (valid : c ≤ w) (fits : w < 2^64) :
    next c w k < 2^64 := Nat.lt_of_le_of_lt (noFutureRead c w k valid) fits

theorem fullOrPartialPair (c w k : Nat) :
    pairs c w k = k ∨ w ≤ next c w k + 1 := by
  unfold next pairs
  omega

theorem splitBounds (c w k : Nat) :
    offset c w + front c w k ≤ 2097152 ∧ back c w k ≤ offset c w := by
  have := boundedOutput c w k
  have h : offset c w < 2097152 := Nat.mod_lt _ (by decide)
  unfold back front
  omega

theorem splitLength (c w k : Nat) :
    front c w k + back c w k = 2 * pairs c w k := by
  unfold back front
  omega

theorem alignedSpans (c w k : Nat) (h : c % 2 = 0) :
    offset c w % 2 = 0 ∧ front c w k % 2 = 0 ∧ back c w k % 2 = 0 := by
  have even : offset c w % 2 = 0 := by
    unfold offset
    rw [Nat.mod_mod_of_dvd _ (by decide : 2 ∣ 2097152)]
    exact pairBoundary c w h
  unfold back front
  omega

def intact (start finish published : Nat) : Prop :=
  finish ≤ published ∧ published - start ≤ 2097152

theorem rejectLap (start finish published : Nat)
    (lap : start + 2097152 < published) : ¬ intact start finish published := by
  unfold intact
  omega

theorem rejectReset (start finish published : Nat) (reset : published < finish) :
    ¬ intact start finish published := by
  unfold intact
  omega

def shift (hz : Nat) := min 245000 (hz - 24000000)
def center (hz : Nat) := hz - shift hz

theorem tune (hz : Nat) (low : 24000000 ≤ hz) (high : hz ≤ 1766000000) :
    24000000 ≤ center hz ∧ center hz + shift hz = hz ∧ center hz < 2^32 := by
  unfold center shift
  omega

theorem fitsWFM (hz : Nat) : shift hz + 180000 / 2 ≤ 1024000 / 2 := by
  unfold shift
  omega

theorem station : center 99900000 = 99655000 ∧ shift 99900000 = 245000 := by decide

end Radio.Ipad
