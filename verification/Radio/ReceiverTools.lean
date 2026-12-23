import Radio.Listening

namespace Radio.ReceiverTools

/-- A delay is measured in I/Q pairs back from the newest complete pair. -/
def historySkip (bytes delay count : Nat) : Option Nat :=
  if 0 < count ∧ count ≤ delay ∧ delay ≤ bytes / 2 then
    some ((delay - count) * 2)
  else none

theorem insideHistory {b d n skip : Nat} (h : historySkip b d n = some skip) :
    0 < n ∧ skip % 2 = 0 ∧ skip + 2 * n = 2 * d ∧ skip + 2 * n ≤ b := by
  unfold historySkip at h
  split at h
  · simp only [Option.some.injEq] at h
    omega
  · contradiction

theorem rejectExpired (b d n : Nat) (h : b < d * 2) : historySkip b d n = none := by
  unfold historySkip
  split <;> first | rfl | omega

def historyTune (live requested : Nat) (valid : Bool) :=
  (live, if valid then some requested else none)

theorem previewKeepsLive (live requested : Nat) (valid : Bool) :
    (historyTune live requested valid).1 = live := rfl

def budget (mib : Nat) := min (mib * 1048576) 4294967199
def frames (mib bytes : Nat) := budget mib / max bytes 1

theorem noSplitDefault (bytes : Nat) : frames 0 bytes = 0 := by simp [frames, budget]
theorem fitsRiff (mib bytes : Nat) :
    frames mib bytes * max bytes 1 ≤ budget mib ∧
    frames mib bytes * max bytes 1 < 4294967200 := by
  have h := Nat.div_mul_le_self (budget mib) (max bytes 1)
  have h' : budget mib ≤ 4294967199 := Nat.min_le_right _ _
  exact ⟨h, Nat.lt_succ_of_le (Nat.le_trans h h')⟩

def writeNow (limit used pending : Nat) := min pending (limit - used)
theorem writeBound (limit used pending : Nat) (h : used ≤ limit) :
    used + writeNow limit used pending ≤ limit ∧
    writeNow limit used pending + (pending - writeNow limit used pending) = pending := by
  unfold writeNow
  omega

theorem splitProgress (limit used pending : Nat) (h : used < limit) (h' : 0 < pending) :
    0 < writeNow limit used pending := by unfold writeNow; omega

def squelch (enabled : Bool) (manual learned : Int) := if enabled then learned else manual
theorem manualUnchanged (manual a b : Int) : squelch false manual a = squelch false manual b := rfl
theorem autoSelected (manual learned : Int) : squelch true manual learned = learned := rfl

def leaveCarrier (adaptive openGate : Bool) (elapsed limit : Nat) :=
  adaptive && openGate && decide (limit ≤ elapsed)
theorem manualHold (openGate : Bool) (elapsed limit : Nat) :
    leaveCarrier false openGate elapsed limit = false := by simp [leaveCarrier]
theorem boundedHold (elapsed limit : Nat) (h : limit ≤ elapsed) :
    leaveCarrier true true elapsed limit = true := by simp [leaveCarrier, h]

def schedule (enabled received : Bool) (attempt : Nat) :=
  if enabled && (received || decide (0 < attempt)) then Listening.retry attempt else 0
theorem stopped (received : Bool) (a : Nat) : schedule false received a = 0 := by simp [schedule]
theorem noStartupLoop : schedule true false 0 = 0 := by decide
theorem finite (enabled received : Bool) (a : Nat) (h : 8 ≤ a) :
    schedule enabled received a = 0 := by simp [schedule, Listening.finiteRetry a h]
theorem bounded (enabled received : Bool) (a : Nat) : schedule enabled received a ≤ 16 := by
  unfold schedule
  split
  · exact Listening.boundedRetry a
  · decide

def readHealth (count longest ms : Nat) := (count + if 250 ≤ ms then 1 else 0, max longest ms)
theorem stallBound (count longest ms : Nat) :
    count ≤ (readHealth count longest ms).1 ∧
    (readHealth count longest ms).1 ≤ count + 1 ∧
    ms ≤ (readHealth count longest ms).2 ∧ longest ≤ (readHealth count longest ms).2 := by
  unfold readHealth
  split <;> simp <;> omega

end Radio.ReceiverTools
