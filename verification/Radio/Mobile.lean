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

theorem digitalUntouched (u m s : Bool) : canLimit u m true s = false := by
  simp [canLimit]

theorem bypassDirect (u m d : Bool) : canLimit u m d true = false := by
  simp [canLimit]

theorem localOnly (m d s : Bool) : canLimit false m d s = false := by rfl

/-- Both arguments use millionths. The four flags are hot, severe, weak and faded. -/
def pressure (rails power : Nat) : Bool × Bool × Bool × Bool :=
  let severe := decide (10000 ≤ rails)
  let hot := severe || (decide (100 ≤ rails) && decide (160000 ≤ power)) ||
    (decide (250 ≤ rails) && decide (40000 ≤ power))
  (hot, severe, !hot && decide (power < 8000), decide (power < 100))

theorem ignoreBursts (r p : Nat) (hr : r < 10000) (hp : p < 40000) :
    (pressure r p).1 = false := by
  simp [pressure, Nat.not_le.mpr hr, Nat.not_le.mpr hp, show p < 160000 by omega]

theorem rarePeaksUnaffected (r p : Nat) (hr : r < 100) :
    (pressure r p).1 = false := by
  simp [pressure, Nat.not_le.mpr hr, Nat.not_le.mpr (show r < 250 by omega), show r < 10000 by omega]

theorem moderatePeaksUnaffected (r p : Nat) (hr : r < 250) (hp : p < 160000) :
    (pressure r p).1 = false := by
  simp [pressure, Nat.not_le.mpr hr, Nat.not_le.mpr hp, show r < 10000 by omega]

theorem clippingTriggers (r p : Nat) (hr : 10000 ≤ r) :
    (pressure r p).1 = true ∧ (pressure r p).2.1 = true := by
  simp [pressure, hr]

theorem disjoint (r p : Nat) (h : (pressure r p).1 = true) :
    (pressure r p).2.2.1 = false := by
  unfold pressure at *
  simp only at *
  simp [h]

def limit (current : Option Nat) (severe : Bool) : Nat :=
  match current with
  | none => 144
  | some x => if x > 197 ∧ severe = false then 197
              else if x > 144 ∧ severe = false then 144 else if x > 77 then 77 else 0

theorem firstCut (severe : Bool) : limit none severe = 144 := by rfl

theorem neverRaise (x : Nat) (s : Bool) : limit (some x) s ≤ x := by
  simp only [limit]
  repeat' first | omega | split

theorem floorStable (s : Bool) : limit (some 0) s = 0 := by
  simp [limit]

def releaseGain (current : Option Nat) (faded : Bool) : Option Nat :=
  if faded then none else
  match current with
  | none => none
  | some x => if x < 77 then some 77 else if x < 144 then some 144
              else if x < 197 then some 197 else if x < 254 then some 254 else none

theorem recoverUp (x y : Nat) (f : Bool) (h : releaseGain (some x) f = some y) :
    x < y ∧ y ≤ 254 := by
  cases f <;> simp [releaseGain] at h
  repeat' split at h
  all_goals simp_all <;> omega

def decision (current : Option Nat) (hot weak : Nat) (severe faded : Bool) : Option Nat :=
  if hot ≥ 2 then some (limit current severe)
  else if weak ≥ 8 then releaseGain current faded else current

theorem noEarlyChange (c : Option Nat) (h w : Nat) (s f : Bool)
    (hh : h < 2) (hw : w < 8) : decision c h w s f = c := by
  simp [decision, Nat.not_le.mpr hh, Nat.not_le.mpr hw]

theorem fadeRestoresTuner (c : Option Nat) (w : Nat) (s : Bool) (hw : 8 ≤ w) :
    decision c 0 w s true = none := by
  simp [decision, releaseGain, hw]

theorem boundedGain (c : Option Nat) (h w g : Nat) (s f : Bool)
    (change : decision c h w s f ≠ c) (result : decision c h w s f = some g) :
    g ≤ 254 := by
  unfold decision at change result
  split at result
  · simp only [Option.some.injEq] at result
    subst g
    cases c <;> simp only [limit] <;> repeat' first | omega | split
  · split at result
    · cases c with
      | none => cases f <;> simp [releaseGain] at result
      | some x => exact (recoverUp x g f result).2
    · simp_all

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
