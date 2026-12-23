import Radio.Clock
import Radio.Dsp
namespace Radio.Mixer

def groups (n d : Nat) : Nat := if n = 0 then 0 else (n-1)/d + 1

theorem pairs (n : Nat) : groups n 2 = (n+1)/2 := by
  unfold groups
  split <;> omega

theorem cascade (n d : Nat) : groups (groups n d) 2 = groups n (d*2) := by
  by_cases hn : n = 0
  · simp [groups, hn]
  · simp [groups, hn, Nat.div_div_eq_div_mul]

theorem coarseBounds (n d : Nat) (hd : 0 < d) :
    n ≤ groups n d * d ∧ groups n d * d < n + d := by
  unfold groups
  split
  · simp_all
  · have h := Nat.mod_add_div (n-1) d
    have r := Nat.mod_lt (n-1) hd
    rw [Nat.succ_mul, Nat.mul_comm ((n-1)/d)]
    omega

/-- A new channel with phase s uses a channel clock (f*s)%rate and
    f*s/rate intermediate samples of credit at the second filter.
    f=5 in WFM and f=1 otherwise. x counts 48 kHz ticks. -/
theorem twoStages (s x rate f : Nat) (hr : 0 < rate) (hf : 0 < f) :
    (f*s/rate + (f*s%rate + f*x)/rate)/f = (s+x)/rate := by
  rw [Nat.add_comm (f*s/rate), ← Nat.add_mul_div_left _ _ hr,
      Nat.add_right_comm, Nat.mod_add_div, ← Nat.mul_add,
      Nat.div_div_eq_div_mul, Nat.mul_comm rate, Nat.mul_div_mul_left _ _ hf]

theorem audioFilter (samples initial f : Nat) :
    (initial*48000 + samples*48000)/(f*48000) = (initial+samples)/f := by
  rw [← Nat.add_mul, Nat.mul_div_mul_right _ _ (by decide)]

def frames (s n rate : Nat) := (s + n*48000)/rate
def produced (s n rate d : Nat) := frames s (groups n d * d) rate

theorem oneSlot (s n rate d : Nat) (hr : 0 < rate) (hd : 0 < d)
    (valid : d = 1 ∨ d*48000 ≤ rate) :
    frames s n rate ≤ produced s n rate d ∧ produced s n rate d ≤ frames s n rate + 1 := by
  obtain ⟨lo,hi⟩ := coarseBounds n d hd
  unfold produced frames
  constructor
  · apply Nat.div_le_div_right
    omega
  · rw [← Nat.add_div_right _ hr]
    apply Nat.div_le_div_right
    rcases valid with h|h
    · subst d; simp at lo hi ⊢; omega
    · omega

/-- At a block boundary the pending count is P(a)-F(a). The current block
    generates P(a+b)-P(a) new frames. A single conditional pop leaves
    exactly the session's due count; there is no truncation in zip. -/
theorem mixStep (s a b rate d : Nat) (hr : 0 < rate) (hd : 0 < d)
    (valid : d = 1 ∨ d*48000 ≤ rate) :
    let pending := produced s a rate d - frames s a rate
    let fresh := produced s (a+b) rate d - produced s a rate d
    let due := frames ((s+a*48000)%rate) b rate
    let total := pending + fresh
    (if total > due then total-1 else total) = due ∧
    (if total > due then 1 else 0) = produced s (a+b) rate d - frames s (a+b) rate := by
  have start := oneSlot s a rate d hr hd valid
  have finish := oneSlot s (a+b) rate d hr hd valid
  have gm : groups a d ≤ groups (a+b) d := by
    unfold groups
    have hm : (a-1)/d ≤ (a+b-1)/d := Nat.div_le_div_right (by omega)
    split
    · exact Nat.zero_le _
    · split
      · omega
      · exact Nat.add_le_add_right hm _
  have pm : produced s a rate d ≤ produced s (a+b) rate d := by
    unfold produced frames
    exact Nat.div_le_div_right (Nat.add_le_add_left (Nat.mul_le_mul_right _ (Nat.mul_le_mul_right _ gm)) _)
  have splitClock : frames ((s+a*48000)%rate) b rate + frames s a rate = frames s (a+b) rate := by
    unfold frames
    rw [← Nat.add_mul_div_left _ _ hr, Nat.add_right_comm, Nat.mod_add_div, Nat.add_mul, Nat.add_assoc]
  dsimp only
  split <;> omega

theorem engineTicks {s rate n : Nat} (hs : s < rate) (hu : rate ≤ 61440000)
    (hl : rate ≥ 8000) (hn : n ≤ 32768) :
    s+n*48000 < 2^64 ∧ frames s n rate < 2^32 ∧ (s+n*48000)%rate < rate := by
  unfold frames
  exact ⟨by omega, (Nat.div_lt_iff_lt_mul (by omega)).mpr (by omega), Nat.mod_lt _ (by omega)⟩

theorem regression :
    frames 0 22 1024000 = 1 ∧ produced 0 22 1024000 16 = 1 ∧
    produced 0 22 1024000 2 = 1 := by decide +kernel
end Radio.Mixer
