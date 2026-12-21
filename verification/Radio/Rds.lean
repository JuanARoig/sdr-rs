import Std
namespace Radio.Rds

/-- Broadcast RDS checkword division in src/rds.rs. One iteration per
    payload bit, from the most significant transmitted bit downwards. -/
def divide : Nat → BitVec 32 → BitVec 32
  | 0, w => w
  | k+1, w =>
    let mask := (1 : BitVec 32) <<< (k+10)
    divide k (if (w &&& mask) != 0 then w ^^^ ((0x5b9 : BitVec 32) <<< k) else w)

def remainder (w : BitVec 32) := divide 16 w &&& 0x3ff

def block (data : BitVec 16) (offset : BitVec 10) : BitVec 32 :=
  let high := data.zeroExtend 32 <<< 10
  high ||| (remainder high ^^^ offset.zeroExtend 32)

set_option maxHeartbeats 4000000
private theorem xorAnd (x y z : BitVec 32) :
    (x ^^^ y) &&& z = (x &&& z) ^^^ (y &&& z) := by
  ext i
  simp [Bool.and_xor_distrib_right]

private theorem lowMask (k : Fin 16) :
    (0x3ff : BitVec 32) &&& ((1 : BitVec 32) <<< (k.val + 10)) = 0#32 := by
  revert k
  decide +kernel

/-- A change confined to the ten low bits cannot affect a division branch. -/
private theorem divideLow (k : Nat) (hk : k ≤ 16) (x z : BitVec 32)
    (h : z &&& 0x3ff = z) : divide k (x ^^^ z) = divide k x ^^^ z := by
  induction k generalizing x with
  | zero => rfl
  | succ k ih =>
    have skip : z &&& ((1 : BitVec 32) <<< (k+10)) = 0#32 := by
      have low : (0x3ff : BitVec 32) &&& ((1 : BitVec 32) <<< (k+10)) = 0#32 :=
        lowMask ⟨k, by omega⟩
      rw [← h, BitVec.and_assoc, low, BitVec.and_zero]
    simp only [divide, xorAnd, skip, BitVec.xor_zero]
    split
    · rw [BitVec.xor_assoc, BitVec.xor_comm z, ← BitVec.xor_assoc]
      exact ih (by omega) _
    · exact ih (by omega) _

private theorem remainderLow (x z : BitVec 32) (h : z &&& 0x3ff = z) :
    remainder (x ^^^ z) = remainder x ^^^ z := by
  unfold remainder
  rw [divideLow 16 (by decide) x z h, xorAnd, h]

private theorem offsetLow (offset : BitVec 10) :
    offset.zeroExtend 32 &&& 0x3ff = offset.zeroExtend 32 := by
  apply BitVec.eq_of_getLsbD_eq
  intro i hi
  iterate 32
    cases i
    · simp +decide [BitVec.zeroExtend, BitVec.getLsbD_of_ge]
    rename_i i
  omega

private theorem payload (data : BitVec 16) (z : BitVec 32) (h : z &&& 0x3ff = z) :
    let top := data.zeroExtend 32 <<< 10
    ((top ||| z) >>> 10).truncate 16 = data ∧ (top ||| z) = (top ^^^ z) := by
  dsimp only
  rw [← h]
  constructor
  · apply BitVec.eq_of_getLsbD_eq
    intro i hi
    iterate 16
      cases i
      · simp +decide [BitVec.zeroExtend,BitVec.truncate]
      rename_i i
    omega
  · apply BitVec.eq_of_getLsbD_eq
    intro i hi
    iterate 32
      cases i
      · simp +decide [BitVec.zeroExtend]
      rename_i i
    omega

theorem roundTrip (data : BitVec 16) (offset : BitVec 10) :
    (block data offset >>> 10).truncate 16 = data ∧
    remainder (block data offset) = offset.zeroExtend 32 := by
  let x := data.zeroExtend 32 <<< 10
  let z := remainder x ^^^ offset.zeroExtend 32
  have h : z &&& 0x3ff = z := by
    unfold z remainder
    rw [xorAnd, BitVec.and_assoc, BitVec.and_self, offsetLow]
  obtain ⟨decode, replace⟩ := payload data z h
  refine ⟨decode, ?_⟩
  change remainder (x ||| z) = _
  rw [show x ||| z = x ^^^ z from replace, remainderLow x z h]
  unfold z
  rw [← BitVec.xor_assoc, BitVec.xor_self, BitVec.zero_xor]

theorem checkOffsets :
    ([0x1b4, 0x168, 0x198, 0xfc, 0x350] : List Nat).Nodup ∧
    ([0x1b4, 0x168, 0x198, 0xfc, 0x350] : List Nat).all (· < 2^10) = true := by
  decide +kernel

theorem groupFields {i : Nat} (hi : i < 4) :
    26*i+25 < 128 ∧ 3-i < 4 ∧ 26*i+25 < 104 := by omega

theorem serviceAndText (b : Nat) :
    2*(b &&& 3)+2 ≤ 8 ∧ 4*(b &&& 15)+4 ≤ 64 ∧ 2*(b &&& 15)+2 ≤ 64 := by
  have m : b &&& 3 = b % 4 := Nat.and_two_pow_sub_one_eq_mod b 2
  have n : b &&& 15 = b % 16 := Nat.and_two_pow_sub_one_eq_mod b 4
  rw [m,n]
  omega

theorem symbolPair {p i : Nat} (hp : p < 16) (hi : i < 8) :
    (p+i)%16 < 16 ∧ (p+i+8)%16 < 16 ∧ (p+i)%16 ≠ (p+i+8)%16 ∧ p+i+8 < 32 := by
  omega

theorem rdsClock {c : Nat} (hc : c < 240) :
    (if c+19 < 240 then c+19 else c+19-240) = (c+19)%240 ∧
    (c+19)/240 ≤ 1 := by split <;> omega

theorem rdsOneSecond : 240000 * 19 / 240 = 19000 ∧ 240000 * 19 % 240 = 0 := by
  decide +kernel

theorem carrierPeriod (i : Nat) :
    (19*(i+80))%80 = (19*i)%80 ∧ (i+1)%80 < 80 := by omega
end Radio.Rds
