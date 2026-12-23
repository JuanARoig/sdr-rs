import Radio.Bindings
import Radio.Gestures

namespace Radio.Workspace
open Radio.Tables Radio.Bindings

def sidebar (window requested : Nat) := min (window - 250) (max 240 requested)

theorem twoPanes (window requested : Nat) (room : 540 ≤ window) :
    240 ≤ sidebar window requested ∧ sidebar window requested + 250 ≤ window := by
  unfold sidebar
  omega

theorem restoreWidth (window saved : Nat) (lo : 240 ≤ saved)
    (hi : saved + 250 ≤ window) : sidebar window saved = saved := by
  unfold sidebar
  omega

def insertAfter (a b : Nat) (xs ys zs : List Nat) :=
  xs ++ ys ++ [b,a] ++ zs

theorem dragKeepsPanels (a b : Nat) (xs ys zs : List Nat) :
    List.Perm (xs ++ a :: (ys ++ b :: zs)) (insertAfter a b xs ys zs) := by
  simp only [insertAfter, List.append_assoc, List.cons_append, List.nil_append]
  apply List.Perm.append_left
  exact List.Perm.trans (List.perm_middle.symm) (List.Perm.append_left ys (List.Perm.swap b a zs))

theorem recenter (center target other : Int) :
    (center + target) + (other - target) = center + other ∧ target - target = 0 := by
  omega

theorem dbWindow (floor top : Int) (lo : -160 ≤ floor) (hi : floor ≤ -10) :
    10 ≤ min 0 (max (floor + 10) top) - floor ∧
    min 0 (max (floor + 10) top) - floor ≤ 160 := by omega

theorem longHistory :
    65536 * H ≤ DESKTOP_MIB * 2^20 ∧
    16384 * H ≤ MOBILE_MIB * 2^20 := by decide +kernel

theorem fmIntermediate :
    maxBandwidth .NFM < 2 * AUDIO_RATE ∧
    maxBandwidth .WFM < 6 * AUDIO_RATE ∧
    57000 * 80 = 19 * (5 * AUDIO_RATE) ∧
    57000 * 96 = 19 * (6 * AUDIO_RATE) := by decide +kernel

theorem rawTiming :
    maxBandwidth .RAW = 4 * AUDIO_RATE ∧
    32000 * 2 > AUDIO_RATE ∧ 32000 * 2 < 96000 ∧ 32000 * 2 < 192000 := by decide +kernel

def receiving (elapsed dwell : Nat) (db threshold : Int) (tone : Bool) :=
  decide (dwell / 4 ≤ elapsed ∧ threshold ≤ db) && tone

theorem lowerThreshold (elapsed dwell : Nat) (db old next : Int) (tone : Bool)
    (h : receiving elapsed dwell db old tone = true) (lower : next ≤ old) :
    receiving elapsed dwell db next tone = true := by
  simp [receiving] at h ⊢
  exact ⟨⟨h.1.1, Int.le_trans lower h.1.2⟩, h.2⟩

def recordable (requested primed : Bool) (ageMs : Nat) :=
  !requested || (primed && decide (ageMs < 1000))

theorem delayedReturn (primed : Bool) (age : Nat) (late : 1000 ≤ age) :
    recordable true primed age = false := by
  simp [recordable, Nat.not_lt.mpr late]

theorem gainGrid (lo request hi step : Nat) (bound : lo ≤ request)
    (valid : request ≤ hi) (positive : 0 < step) :
    lo ≤ lo + (request - lo) / step * step ∧
    lo + (request - lo) / step * step ≤ hi ∧
    request < lo + (request - lo) / step * step + step := by
  have le := Nat.div_mul_le_self (request - lo) step
  have rem := Nat.mod_lt (request - lo) positive
  have eq := Nat.mod_add_div (request - lo) step
  rw [Nat.mul_comm step] at eq
  omega

theorem moduleBounds (extra index points : Nat) (cap : extra ≤ MAX_INSTANCES)
    (marker : index < 16) (plot : points ≤ 512) :
    1 + extra ≤ MAX_RETURNS ∧ index + 1 ≤ 16 ∧ 4 * points ≤ 2048 := by
  unfold MAX_INSTANCES at cap
  unfold MAX_RETURNS
  omega

end Radio.Workspace
