import Std
namespace Radio.Wire

theorem handoff {size limit : Nat} (lo : 8 ≤ size) (hi : size ≤ limit)
    (maxLen : limit ≤ 16*1024*1024) :
    size-8+8 = size ∧ size-8 ≤ limit-8 ∧ size-8 < 2^32 := by omega

theorem serverPacket {n w : Nat} (hn : n ≤ 32768) (hw : w = 2 ∨ w = 4 ∨ w = 8) :
    8+(8+n*w) ≤ 16*1024*1024 ∧ 8+(8+n*w) < 2^32 ∧
    (8+n*w-8)/w = n := by
  rcases hw with rfl|rfl|rfl <;> omega

/-- UDP, SDR++ and SpyServer read a partially consumed I/Q buffer.
    Under the stored alignment invariant the new cursor remains aligned,
    every iteration has at least one complete pair, and the return count
    fits the supplied destination. -/
theorem boundedCursor {len pos w cap : Nat} (hp : pos ≤ len)
    (hw : 0 < w) (ha : (len-pos)%w = 0) :
    let n := min cap ((len-pos)/w)
    n ≤ cap ∧ pos+n*w ≤ len ∧ (len-(pos+n*w))%w = 0 ∧
      ∀ k, k < n → pos+k*w+w ≤ len := by
  let n := min cap ((len-pos)/w)
  have hn : n ≤ (len-pos)/w := Nat.min_le_right _ _
  have h := (Nat.le_div_iff_mul_le hw).mp hn
  have b : pos+n*w ≤ len := by omega
  refine ⟨Nat.min_le_left _ _, b, ?_, ?_⟩
  · have eq : len-(pos+n*w) = ((len-pos)/w-n)*w := by
      have sub := Nat.div_add_mod (len-pos) w
      rw [Nat.sub_mul, Nat.mul_comm ((len-pos)/w)]
      omega
    change (len-(pos+n*w))%w = 0
    rw [eq, Nat.mul_mod_left]
  · intro k hk
    have t := Nat.mul_le_mul_right w (show k+1 ≤ n from hk)
    rw [Nat.succ_mul] at t
    omega

theorem completePair {len pos w cap : Nat} (h : pos < len) (_hw : 0 < w)
    (ha : (len-pos)%w = 0) (hc : 0 < cap) : 0 < min cap ((len-pos)/w) := by
  have e := Nat.div_add_mod (len-pos) w
  by_cases z : (len-pos)/w = 0
  · rw [z, Nat.mul_zero] at e; omega
  · exact Nat.lt_min.mpr ⟨hc, Nat.pos_of_ne_zero z⟩

theorem spyHeader {j n : Nat} (hj : j ≤ 4) (hn : n ≤ 2^20) :
    4*j+4 ≤ 20 ∧ n < 2^32 := by omega

theorem spyInfo {j len d : Nat} (hj : j ≤ 11) (hl : 48 ≤ len) (hd : d ≤ 31) :
    4*j+4 ≤ len ∧ d < 32 ∧ d*3 < 2^32 := by omega

theorem spy24 {i : Nat} (hi : i = 0 ∨ i = 3) :
    i+1 < 6 ∧ i+2 < 6 := by omega

theorem udpChunks {audio iq : Nat} (ha : audio ≤ 320) (hi : iq ≤ 160) :
    audio*4 ≤ 1280 ∧ iq*8 ≤ 1280 ∧ audio*2 ≤ 1280/2 ∧ iq ≤ 1280/8 := by omega

theorem riffGuard {samples frames bytes : Nat} (h : bytes = 2 ∨ bytes = 4)
    (g : (samples+2*frames)*bytes < 4294967200) :
    (samples+2*frames)*bytes + 68 < 2^32 ∧ samples+2*frames < 2^32 := by
  rcases h with rfl|rfl <;> omega

theorem riffIntermediate {initial frames : Nat} (hi : initial < 2^32)
    (hf : frames < 2^32) : (initial+2*frames)*4 < 2^64 := by omega

set_option maxHeartbeats 8000000
def octet (x : BitVec 32) (s : Nat) := (x >>> s).truncate 8
def le (a b c d : BitVec 8) : BitVec 32 :=
  a.zeroExtend 32 ||| (b.zeroExtend 32 <<< 8) |||
  (c.zeroExtend 32 <<< 16) ||| (d.zeroExtend 32 <<< 24)

theorem littleEndian (x : BitVec 32) :
    le (octet x 0) (octet x 8) (octet x 16) (octet x 24) = x := by
  unfold le octet
  apply BitVec.eq_of_getLsbD_eq
  intro i hi
  iterate 32
    cases i
    · simp +decide [BitVec.truncate, BitVec.zeroExtend]
    rename_i i
  omega

def swap (x : BitVec 32) := le (octet x 24) (octet x 16) (octet x 8) (octet x 0)

theorem rtlNetworkOrder (x : BitVec 32) : swap (swap x) = x := by
  unfold swap le octet
  apply BitVec.eq_of_getLsbD_eq
  intro i hi
  iterate 32
    cases i
    · simp +decide [BitVec.truncate, BitVec.zeroExtend]
    rename_i i
  omega

theorem spySigned24 (word : BitVec 24) :
    le 0 (word.truncate 8) ((word >>> 8).truncate 8) ((word >>> 16).truncate 8)
    = (word.signExtend 32 <<< 8) := by
  unfold le
  apply BitVec.eq_of_getLsbD_eq
  intro i hi
  iterate 32
    cases i
    · simp +decide [BitVec.truncate, BitVec.zeroExtend, BitVec.getElem_signExtend]
    rename_i i
  omega
end Radio.Wire
