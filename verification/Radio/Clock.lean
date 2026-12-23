import Std
namespace Radio.Clock

/-- One iteration of the repeated-subtraction loop, with an arbitrary
    initial credit. The other constructor is the actual loop exit. -/
inductive Drain (input : Nat) : Nat → Nat → Nat → Prop
  | done {t} (h : t < input) : Drain input t 0 t
  | emit {t count rest} (h : input ≤ t) (rec : Drain input (t - input) count rest) :
      Drain input t (count + 1) rest

theorem total (input t : Nat) (hi : 0 < input) : ∃ n r, Drain input t n r := by
  induction t using Nat.strongRecOn with
  | ind t ih =>
    by_cases h : t < input
    · exact ⟨0, t, .done h⟩
    · obtain ⟨n, r, u⟩ := ih (t - input) (by omega)
      exact ⟨_, _, .emit (by omega) u⟩

theorem conservation {i t n r : Nat} (p : Drain i t n r) : r < i ∧ t = i*n+r := by
  induction p with
  | done h => exact ⟨h, by simp⟩
  | emit h _ ih => rw [Nat.mul_succ]; omega

theorem exactCount {i t n r : Nat} (p : Drain i t n r) : t / i = n ∧ t % i = r := by
  have h := conservation p
  apply (Nat.div_mod_unique (by omega)).mpr
  omega

/-- A run consumes k post-decimation samples. A tick adds output to the
    credit, then runs Drain. Applies to constant-step spans of the CPAL
    interpolator. The count includes attempts rejected by a full queue.
    Radio.Playback composes spans with different steps. -/
inductive Run (i o start : Nat) : Nat → Nat → Nat → Prop
  | init (h : start < i) : Run i o start 0 0 start
  | push {k m r n u} (prev : Run i o start k m r) (d : Drain i (r+o) n u) :
      Run i o start (k+1) (m+n) u

theorem runInvariant {i o s k m r : Nat} (p : Run i o s k m r) :
    r < i ∧ s + k*o = i*m+r := by
  induction p with
  | init h => exact ⟨h, by simp⟩
  | push _ d ih =>
    have e := conservation d
    rw [Nat.succ_mul, Nat.mul_add]
    omega

theorem driftFree {i o s k m r : Nat} (p : Run i o s k m r) :
    m = (s+k*o)/i ∧ r = (s+k*o)%i := by
  have h := runInvariant p
  have e : (s+k*o)/i = m ∧ (s+k*o)%i = r :=
    (Nat.div_mod_unique (by omega)).mpr (by omega)
  exact ⟨e.1.symm,e.2.symm⟩

theorem splitInvariant {i o s a b m n r t u v : Nat}
    (x : Run i o s a m r) (y : Run i o r b n t) (z : Run i o s (a+b) u v) :
    u = m+n ∧ v = t := by
  have hx := runInvariant x
  have hy := runInvariant y
  have hz := driftFree z
  rw [Nat.add_mul] at hz
  have h : (s+(a*o+b*o))/i = m+n ∧ (s+(a*o+b*o))%i = t := by
    apply (Nat.div_mod_unique (by omega)).mpr
    rw [Nat.mul_add]
    omega
  omega

/-- At each emit, including the first one in an upsampling burst, the
    post-subtraction phase is a valid numerator for interpolation. -/
theorem phaseIndex {t i o phases : Nat} (cap : t < i + o)
    (enough : i ≤ t) (hp : phases > 0) :
    t - i < o ∧ (t-i)*phases/o < phases ∧ t-i < i+o := by
  have h : t-i < o := by omega
  refine ⟨h, (Nat.div_lt_iff_lt_mul (by omega)).mpr ?_, by omega⟩
  rw [Nat.mul_comm phases]
  exact Nat.mul_lt_mul_of_pos_right h hp

theorem dividerStep {sample d target : Nat} (ht : target ≥ 48000)
    (hs : sample ≤ 64000000) (guard : sample/(d*2) ≥ target) : d*2 ≤ 1333 := by
  have e := Nat.div_mul_le_self sample (d*2)
  have w := Nat.mul_le_mul_right (d*2) (show 48000 ≤ sample/(d*2) by omega)
  omega

theorem clockFits {d o i r p : Nat} (hd : d ≤ 1333) (ho : o ≤ 240000)
    (hi : i ≤ 64000000) (hr : r < i) (hp : p ≤ 64) :
    o*d < 2^32 ∧ r+o*d < 2^64 ∧ (r+o*d)*p < 2^64 := by
  have bound := Nat.mul_le_mul ho hd
  have w := Nat.mul_le_mul (show r+o*d ≤ 384000000 by omega) hp
  omega

theorem speakerFits {r rate : Nat} (hr : r < 48000) (hd : rate ≤ 4294919296) :
    r + rate < 2^32 := by omega

theorem wfmDownsample (n : Nat) : (n * 48000) / 240000 = n / 5 := by omega

/-- Regression model of the old floor-decimating WFM and NFM settings.
    Each HalfBand produces on odd indices, starting at index zero. -/
def narrow (n : Nat) := ((n / 16) * (48000 * 16)) / 1024000
def wide (n : Nat) := (((n / 2) * (240000 * 2)) / 1024000) / 5

theorem shortBlock : narrow 22 = 0 ∧ wide 22 = 1 := by decide +kernel
theorem firstLengthZip : min (narrow 22) (wide 22) < wide 22 := by decide +kernel
theorem balanced (k : Nat) : narrow (64*k) = 3*k ∧ wide (64*k) = 3*k := by
  unfold narrow wide
  omega
end Radio.Clock
