import Std
namespace Radio.Dsp

def ring (i delay : Nat) := (i+32-delay) &&& 31
def advance (i : Nat) := (i+1) &&& 31

theorem mask31 (x : Nat) : x &&& 31 = x % 32 :=
  Nat.and_two_pow_sub_one_eq_mod x 5

theorem halfBand {i k : Nat} (hi : i < 32) (hk : k < 8) :
    advance i < 32 ∧ 2*k < 15 ∧ 15 < 30 - 2*k ∧
    30 - 2*k ≤ i+32 ∧ ring i (2*k) < 32 ∧ ring i (30-2*k) < 32 ∧
    ring i 15 < 32 ∧ ring i (2*k) ≠ ring i (30-2*k) ∧
    ring i 15 ≠ ring i (2*k) ∧ ring i 15 ≠ ring i (30-2*k) := by
  simp only [advance, ring, mask31]
  omega

theorem alternating (i : Nat) :
    advance i &&& 1 = 0 ↔ i &&& 1 ≠ 0 := by
  have one : ∀ n : Nat, n &&& 1 = n%2 := fun n => Nat.and_two_pow_sub_one_eq_mod n 1
  simp only [one, advance, mask31]
  omega

theorem decimation (n : Nat) :
    (n+2)/2 = (n+1)/2 + (if n &&& 1 = 0 then 1 else 0) := by
  have one : n &&& 1 = n%2 := Nat.and_two_pow_sub_one_eq_mod n 1
  rw [one]
  split <;> omega

theorem mirroredHistory {i taps : Nat} (hi : i < taps) (ht : taps ≤ 385) :
    i+taps < 2*taps ∧ 2*taps < 2^32 ∧ (i+1)%taps < taps ∧
    (i+1)%taps + taps ≤ 2*taps := by
  have := Nat.mod_lt (i+1) (show 0<taps by omega)
  omega

theorem historyOrder {i n j : Nat} (hi : i < n) (hj : j < n) :
    (i+j)%n = if i+j < n then i+j else i+j-n := by
  split
  · exact Nat.mod_eq_of_lt (by omega)
  · rw [Nat.mod_eq_sub_mod (show n ≤ i+j by omega), Nat.mod_eq_of_lt (by omega)]

theorem shiftTwice {i half : Nat} (h : i < 2*half) :
    ((i+half)%(2*half)+half)%(2*half) = i := by
  rw [Nat.mod_add_mod, Nat.add_assoc, ← Nat.two_mul, Nat.add_mod_right, Nat.mod_eq_of_lt h]

theorem oscillator {i : Nat} (hi : i < 1024) :
    i+1 < 2^16 ∧ (if i+1 = 1024 then 0 else i+1) = (i+1)%1024 := by
  split <;> omega

/-- Sum/difference recombination before gain, ideal arithmetic at scale two. -/
theorem stereoMatrix (l r : Int) :
    (l+r)+(l-r) = 2*l ∧ (l+r)-(l-r) = 2*r := by omega

theorem callbackWrites {channels : Nat} (hc : 0 < channels) :
    (channels = 1 → 0 < channels) ∧ (channels ≠ 1 → 0 < channels ∧ 1 < channels) := by
  omega

theorem snapped {hz rate : Int} (hr : 8000 ≤ rate ∧ rate ≤ 61440000) :
    let off := max (-(rate/2)) (min hz (rate/2));
    -(2^31) ≤ off ∧ off < 2^31 ∧ 2*off.natAbs ≤ rate.toNat := by
  dsimp
  omega
end Radio.Dsp
