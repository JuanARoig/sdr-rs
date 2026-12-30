import Radio.Tracking

namespace Radio.Decoders26

/-- Distances are whole metres and elapsed time is in milliseconds. -/
def credible (ms metres : Nat) : Bool :=
  decide (ms ≤ 30000 ∧ metres ≤ 1000 + ms * 7 / 10)

theorem acceptedBound (ms metres : Nat) (h : credible ms metres) :
    ms ≤ 30000 ∧ metres ≤ 22000 := by
  simp [credible] at h
  omega

theorem rejectsJump (ms metres : Nat) (h : 1000 + ms * 7 / 10 < metres) :
    credible ms metres = false := by
  simp [credible]
  omega

/-- Clean reports in two four-second windows. -/
def improves (old new ppm : Nat) : Bool :=
  decide (12 ≤ old ∧ ppm < 1000 ∧ old + max (old / 8) 3 ≤ new)

theorem strictImprovement (o n p : Nat) (h : improves o n p) :
    12 ≤ o ∧ p < 1000 ∧ o + 3 ≤ n ∧ o + o / 8 ≤ n := by
  simp [improves] at h
  omega

def repair (df tc : Nat) (known weak : Bool) : Bool :=
  decide (df = 17 ∧ ((1 ≤ tc ∧ tc ≤ 4) ∨ tc = 19)) && known && weak

theorem neverRepairPosition (df tc : Nat) (k w : Bool)
    (h : 5 ≤ tc) (p : tc ≠ 19) : repair df tc k w = false := by
  have h' : ¬(1 ≤ tc ∧ tc ≤ 4) := by omega
  simp [repair, h', p]

theorem noUnknownRepair (df tc : Nat) (w : Bool) :
    repair df tc false w = false := by simp [repair]

def window (fast : Bool) : Nat := if fast then 288 else 240

theorem mirroredWindow (fast : Bool) (head : Nat) (h : head < window fast) :
    head + window fast < 576 := by
  cases fast <;> simp [window] at * <;> omega

/-- Only data cells (16 through 239) are interpolated. The final sample
    is clamped at the end of the mirrored window. -/
theorem timingWindow (fast : Bool) (i phase : Nat) (a : 16 ≤ i) (b : i < 240)
    (p : phase ≤ 10) :
    let x := i * (if fast then 12 else 10) + phase
    5 ≤ x ∧ (x - 5) / 10 < window fast := by
  cases fast <;> simp [window] <;> omega

def vote (a b c : Nat) : Option Nat :=
  if a = b ∨ a = c then some a else if b = c then some b else none

theorem twoCopies (a b c x : Nat) (h : vote a b c = some x) :
    (x = a ∧ x = b) ∨ (x = a ∧ x = c) ∨ (x = b ∧ x = c) := by
  unfold vote at h
  split at h
  · simp at h
    omega
  · split at h <;> simp at h <;> omega

theorem threeDifferent (a b c : Nat) (ab : a ≠ b) (ac : a ≠ c) (bc : b ≠ c) :
    vote a b c = none := by simp [vote, ab, ac, bc]

def meteorFits (input baud off : Nat) : Bool :=
  decide (baud ≤ input / 2 ∧ off ≤ input / 2 - baud)

theorem passbandFits (i b o : Nat) (h : meteorFits i b o) :
    2 * (b + o) ≤ i := by
  simp [meteorFits] at h
  omega

def sync (age : Nat) : Bool :=
  let n := (age + 832) / 1664
  decide (1 ≤ n ∧ n ≤ 4 ∧ age ≤ n * 1664 + 16 ∧ n * 1664 ≤ age + 16)

theorem boundedResync (age : Nat) (h : sync age) : 1648 ≤ age ∧ age ≤ 6672 := by
  simp [sync] at h
  omega

def pulse (ticks : Nat) : Nat :=
  if 2 ≤ ticks ∧ ticks ≤ 5 then 1 else if 6 ≤ ticks ∧ ticks ≤ 15 then 2 else 0

theorem rejectLongTone (t : Nat) (h : 15 < t) : pulse t = 0 := by
  have a : ¬ (2 ≤ t ∧ t ≤ 5) := by omega
  have b : ¬ (6 ≤ t ∧ t ≤ 15) := by omega
  simp [pulse,a,b]

def retained (stamp start finish now capacity : Nat) : Bool :=
  decide (stamp = start ∧ start ≤ finish ∧ finish ≤ now ∧ now - start ≤ capacity)

theorem stableSelection (stamp start finish now capacity : Nat)
    (h : retained stamp start finish now capacity) :
    stamp = start ∧ stamp ≤ now ∧ now ≤ stamp + capacity := by
  simp [retained] at h
  omega

def canAppend (length ones : Nat) : Bool :=
  decide (length < 240 ∧ ones % 2 = 1)

theorem frameBound (l n : Nat) (h : canAppend l n) : l + 3 ≤ 242 ∧ n % 2 = 1 := by
  simp [canAppend] at h
  omega

theorem shortenedUat (n : Nat) (h : n = 30 ∨ n = 48) :
    255 - n + n = 255 ∧ 207 ≤ 255 - n := by omega

theorem imageBounds (w row col channel : Nat) (hw : w = 160 ∨ w = 320)
    (hr : row < 256) (hc : col < w) (hk : channel < 3) :
    (row * w + col) * 3 + channel < w * 256 * 3 ∧ w * 256 * 3 ≤ 245760 := by
  rcases hw with rfl | rfl <;> omega

/-- One optional position timestamp per tracked target, in sample milliseconds.
    These are the age limits used to fade map symbols. -/
def recentPosition (air : Bool) (now : Nat) : Option Nat → Bool
  | none => false
  | some fix => Radio.Tracking.fresh now fix (if air then 12000 else 300000)

def recentPositions (air : Bool) (now : Nat) (tracks : List (Option Nat)) : Nat :=
  (tracks.filter (recentPosition air now)).length

theorem positionsBounded (air : Bool) (now : Nat) (tracks : List (Option Nat)) :
    recentPositions air now tracks ≤ tracks.length :=
  List.length_filter_le _ _

theorem missingPositionIgnored (air : Bool) (now : Nat) (tracks : List (Option Nat)) :
    recentPositions air now (none :: tracks) = recentPositions air now tracks := by
  simp [recentPositions, recentPosition]

theorem staleOrFutureIgnored (air : Bool) (now fix : Nat) (tracks : List (Option Nat))
    (h : now < fix ∨ fix + (if air then 12000 else 300000) ≤ now) :
    recentPositions air now (some fix :: tracks) = recentPositions air now tracks := by
  have skip : recentPosition air now (some fix) = false := by
    simp [recentPosition, Radio.Tracking.fresh]
    omega
  simp [recentPositions, skip]

theorem recentCountedOnce (air : Bool) (now fix : Nat) (tracks : List (Option Nat))
    (h : fix ≤ now ∧ now < fix + (if air then 12000 else 300000)) :
    recentPositions air now (some fix :: tracks) = recentPositions air now tracks + 1 := by
  have keep : recentPosition air now (some fix) = true := by
    simp [recentPosition, Radio.Tracking.fresh]
    omega
  simp [recentPositions, keep]

end Radio.Decoders26
