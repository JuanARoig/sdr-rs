import Std

namespace Radio.Mobile

/-- A complete label is retained while its next cycle is incomplete. -/
def prefixLength (incremental ready short : Bool) (consecutive : Nat) : Option Nat :=
  if incremental && !ready then some (consecutive * (if short then 2 else 4)) else none

theorem keepComplete (incremental short : Bool) (k : Nat) :
    prefixLength incremental true short k = none := by
  simp [prefixLength]

theorem neverUseFragment (ready short : Bool) (k : Nat) :
    prefixLength false ready short k = none := by rfl

theorem textBound (i r s : Bool) (k n : Nat) (hk : k ≤ 16)
    (h : prefixLength i r s k = some n) :
    n ≤ (if s then 32 else 64) := by
  cases i <;> cases r <;> cases s <;> simp [prefixLength] at * <;> omega

def canLimit (localUsb manual digital direct : Bool) : Bool :=
  localUsb && !manual && !digital && !direct

theorem manualUntouched (u d s : Bool) : canLimit u true d s = false := by
  simp [canLimit]

def limit (current : Option Nat) (severe : Bool) : Nat :=
  match current with
  | none => if severe then 77 else 197
  | some x => if x > 77 then 77 else 0

theorem neverRaise (x : Nat) (s : Bool) : limit (some x) s ≤ x := by
  simp only [limit]
  split <;> omega

theorem floorStable (s : Bool) : limit (some 0) s = 0 := by rfl

def canRestart (rate received : Nat) : Bool := decide (max 1 rate - received = 0)

theorem noRetryLoop (rate received : Nat) (h : received < rate) :
    canRestart rate received = false := by
  simp [canRestart]
  omega

theorem rearmed (rate received : Nat) (h : 0 < rate) (enough : rate ≤ received) :
    canRestart rate received = true := by
  simp [canRestart]
  omega

def liveEdge (written : Nat) := (written / 2) * 2

theorem startAtPair (w : Nat) :
    liveEdge w % 2 = 0 ∧ liveEdge w ≤ w ∧ w < liveEdge w + 2 := by
  unfold liveEdge
  omega

end Radio.Mobile
