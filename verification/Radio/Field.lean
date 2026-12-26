import Std

namespace Radio.Field

/-- Optional inclusive altitude bounds in feet. -/
def accepts (alt low high : Option Int) : Bool :=
  match alt with
  | none => low.isNone && high.isNone
  | some a => decide (low.getD a ≤ a ∧ a ≤ high.getD a)

theorem filteredNeedsAltitude (l h : Option Int)
    (active : l.isSome ∨ h.isSome) : accepts none l h = false := by
  cases l <;> cases h <;> simp_all [accepts]

theorem showOnlyInside (a l h : Int) :
    accepts (some a) (some l) (some h) ↔ l ≤ a ∧ a ≤ h := by simp [accepts]

/-- Mode A digit, with its three wires listed from most to least significant. -/
def digit (x a b c : Nat) := 4 * (x / a % 2) + 2 * (x / b % 2) + (x / c % 2)
def identityCode (x : Nat) := 1000 * digit x 128 512 2048 +
  100 * digit x 2 8 32 + 10 * digit x 256 1024 4096 + digit x 1 4 16

theorem octal (x a b c : Nat) : digit x a b c ≤ 7 := by unfold digit; omega

theorem maxIdentity (x : Nat) : identityCode x ≤ 7777 := by
  unfold identityCode
  have := octal x 128 512 2048
  have := octal x 2 8 32
  have := octal x 256 1024 4096
  have := octal x 1 4 16
  omega

theorem emergency : identityCode 0xaaa = 7700 := by decide

def unpack (a b c d : Nat) : Option Nat :=
  if 33 ≤ a ∧ a ≤ 123 ∧ 33 ≤ b ∧ b ≤ 123 ∧ 33 ≤ c ∧ c ≤ 123 ∧ 33 ≤ d ∧ d ≤ 123 then
    some ((a-33)*753571 + (b-33)*8281 + (c-33)*91 + d-33)
  else none

theorem compressedBound (a b c d n : Nat) (ok : unpack a b c d = some n) :
    n < 68574961 ∧ n < 2^32 := by
  unfold unpack at ok
  split at ok <;> simp_all <;> omega

/-- Before playback, allow at most one second of existing audio before the report. -/
def delay (now stamp available : Nat) : Option Nat :=
  if stamp ≤ now ∧ now - stamp < available then
    some (min (now - stamp + 1000) available)
  else none

theorem replayInside (now stamp available d : Nat)
    (ok : delay now stamp available = some d) :
    stamp ≤ now ∧ now - stamp < d ∧ d ≤ available ∧ d ≤ now - stamp + 1000 := by
  unfold delay at ok
  split at ok <;> simp_all <;> omega

theorem evicted (now stamp n : Nat) (old : stamp + n ≤ now) :
    delay now stamp n = none := by simp [delay]; omega

def marker (frames rate : Nat) :=
  if frames = 0 ∨ rate = 0 then none else some ((frames-1)*1000/rate)

theorem seekWithinPart (frames rate ms : Nat) (h : marker frames rate = some ms) :
    ms * rate / 1000 < frames := by
  unfold marker at h
  split at h
  · contradiction
  · rename_i valid
    have positive : 0 < rate := by omega
    have size : 0 < frames := by omega
    cases h
    have bound := Nat.div_mul_le_self ((frames-1)*1000) rate
    omega

def cell (age minutes : Nat) :=
  let width := 2000 * max 1 (min minutes 15)
  if age < 30 * width then some (29 - age / width) else none

theorem cellIndex (age minutes i : Nat) (h : cell age minutes = some i) :
    i < 30 ∧ age < 900000 := by
  simp only [cell] at h
  split at h
  · cases h
    exact ⟨Nat.lt_succ_of_le (Nat.sub_le 29 _), by omega⟩
  · contradiction

theorem newestCell (age minutes : Nat) (h : age < 2000) :
    cell age minutes = some 29 := by
  have z : age / (2000 * max 1 (min minutes 15)) = 0 := Nat.div_eq_of_lt (by omega)
  simp [cell, z]
  omega

def warning (clipped samples : Nat) (lost slow audio : Bool) : Nat :=
  if lost then 1 else if slow then 2 else if 1000 * clipped > samples then 3
  else if audio then 4 else 0

theorem quietMeansHealthy (clipped samples : Nat) (lost slow audio : Bool)
    (ok : warning clipped samples lost slow audio = 0) :
    lost = false ∧ slow = false ∧ 1000*clipped ≤ samples ∧ audio = false := by
  unfold warning at ok
  split at ok <;> simp_all
  split at ok <;> simp_all
  split at ok <;> simp_all

/-- Band selection precedes conversion to screen coordinates. -/
def intersects (left right start stop : Nat) :=
  decide (left < right ∧ start < stop ∧ left < stop ∧ start < right)

theorem touchingOnly (l r a b : Nat) (outside : r ≤ a ∨ b ≤ l) :
    intersects l r a b = false := by simp [intersects]; omega

end Radio.Field
