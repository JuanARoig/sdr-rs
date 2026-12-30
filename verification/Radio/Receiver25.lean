import Std

namespace Radio.Receiver25

/-- Targets are expressed in output samples. This models a completed stable
    observation interval. An underrun selects the original ceiling. -/
def reserve (ceiling target low : Nat) : Nat :=
  max (ceiling * 2 / 3) (target - min (low - ceiling / 3) (ceiling / 20))

theorem withinReserve (c t low : Nat) (ht : t ≤ c) :
    c * 2 / 3 ≤ reserve c t low ∧ reserve c t low ≤ c := by
  unfold reserve
  omega

theorem stableDoesNotGrow (c t low : Nat) (hr : c * 2 / 3 ≤ t) :
    reserve c t low ≤ t ∧ t ≤ reserve c t low + c / 20 := by
  unfold reserve
  omega

def rewind (age available : Nat) : Option Nat :=
  if age ≤ available then some (min (age + 100) available) else none

theorem noExpiredCall (a n : Nat) (h : n < a) : rewind a n = none := by
  simp [rewind, Nat.not_le.mpr h]

theorem boundedPrelude (a n d : Nat) (h : rewind a n = some d) :
    a ≤ d ∧ d ≤ n ∧ d ≤ a + 100 := by
  unfold rewind at h
  split at h <;> simp at h <;> omega

theorem returnToLive (age endAge n d : Nat) (h : rewind age n = some d)
    (complete : 250 ≤ endAge) (ordered : endAge ≤ age) :
    0 < d - endAge + 100 ∧ d - endAge + 100 ≤ d := by
  have := boundedPrelude _ _ _ h
  omega

def validRate (hz : Nat) : Bool :=
  hz == 1024000 || hz == 2000000 || hz == 2048000 || hz == 2400000

theorem rateRange (hz : Nat) (ok : validRate hz = true) :
    1024000 ≤ hz ∧ hz ≤ 2400000 := by
  simp [validRate] at ok
  omega

/-- A byte-for-byte test needs two whole hardware periods. -/
def stalled (bytes : Nat) (same : Bool) : Bool := decide (7520 ≤ bytes) && same

theorem shortTransfer (n : Nat) (same : Bool) (h : n < 7520) : stalled n same = false := by
  simp [stalled, Nat.not_le.mpr h]

theorem changingTransfer (n : Nat) : stalled n false = false := by simp [stalled]

/-- One client at a time. Release only for a matching connection. -/
def claim (owner : Option Nat) (who : Nat) : Option Nat := owner.or (some who)
def close (owner : Option Nat) (who : Nat) : Option Nat :=
  if owner = some who then none else owner

theorem exclusive (a b : Nat) : claim (some a) b = some a := rfl
theorem noForeignClose (a b : Nat) (h : a ≠ b) : close (some a) b = some a := by
  simp [close,h]
theorem reopen (a b : Nat) : claim (close (some a) a) b = some b := by
  simp [claim,close]

inductive Wake where | stopped | ready | armed deriving DecidableEq

def arm (live : Bool) (produced cursor : Nat) : Wake :=
  if !live then .stopped else if produced = cursor then .armed else .ready

theorem neverSleepPastPublication (p c : Nat) (progress : c < p) :
    arm true p c = .ready := by
  simp [arm, Nat.ne_of_gt progress]

theorem onlyEmptyWaits (l : Bool) (p c : Nat) (h : arm l p c = .armed) :
    l = true ∧ p = c := by
  cases l <;> simp [arm] at * <;> exact h

def publishes (active complete : Bool) (bytes : Nat) : Bool :=
  active && complete && decide (0 < bytes ∧ bytes ≤ 8192 ∧ bytes % 2 = 0)

theorem noStalePublication (ok : Bool) (n : Nat) : publishes false ok n = false := by
  simp [publishes]

theorem wholePairs (n : Nat) (run ok : Bool) (h : publishes run ok n = true) :
    n / 2 ≤ 4096 ∧ n = 2 * (n / 2) := by
  simp [publishes] at h
  omega

theorem boundedHistory (n : Nat) : min 60 (n+1) ≤ 60 ∧ min 32 (n+1) ≤ 32 := by omega

end Radio.Receiver25
