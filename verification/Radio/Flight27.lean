import Radio.Decoders26
import Radio.ReceiverState

namespace Radio.Flight27

def selected (code : Nat) : Option Nat :=
  if 0 < code ∧ code ≤ 2047 then some ((code - 1) * 32) else none

theorem selectedBound (n ft : Nat) (h : selected n = some ft) :
    1 ≤ n ∧ ft ≤ 65472 ∧ ft % 32 = 0 := by
  unfold selected at h
  split at h <;> simp at h <;> omega

def vertical (code : Nat) (down : Bool) : Option Int :=
  if 1 ≤ code ∧ code ≤ 511 then
    some (if down then -((Int.ofNat code - 1) * 64) else (Int.ofNat code - 1) * 64)
  else none

theorem verticalBound (c : Nat) (d : Bool) (v : Int) (h : vertical c d = some v) :
    -32640 ≤ v ∧ v ≤ 32640 ∧ v % 64 = 0 := by
  cases d <;> unfold vertical at h <;> split at h <;> simp at h <;> omega

def keep (o n ppm a b x y : Nat) : Bool :=
  Radio.Decoders26.improves o n ppm && decide (a ≤ b ∧ x ≤ y)

theorem keepCoverage (o n p a b x y : Nat) (h : keep o n p a b x y) :
    o + 3 ≤ n ∧ p < 1000 ∧ a ≤ b ∧ x ≤ y := by
  simp [keep, Radio.Decoders26.improves] at h
  omega

def cancel (strict repaired : Bool) (df : Nat) (strong : Bool) : Bool :=
  !strict && !repaired && decide (df = 17) && strong

theorem onePass (repaired strong : Bool) (df : Nat) :
    cancel true repaired df strong = false ∧ cancel false true df strong = false := by
  simp [cancel]

theorem phaseIndex (i : Nat) (h : i < 224) :
    i % 10 < 10 ∧ i / 10 < 23 ∧ (i % 10 + 16) * 12 + 120 * (i / 10) = (i + 16) * 12 := by
  omega

theorem binIndex (i phase : Nat) (h : i < 224) (hp : phase ≤ 10) :
    ((i + 16) * 12 + phase - 5) / 10 < 288 := by
  omega

theorem residualWindow (fast : Bool) (i : Nat) (h : i < Radio.Decoders26.window fast - 16) :
    i + 16 < Radio.Decoders26.window fast ∧ i + 16 < 288 := by
  cases fast <;> simp [Radio.Decoders26.window] at * <;> omega

def connected (n o : Nat) : Bool := decide (o < n ∧ n ≤ o + 6000)

theorem trailGap (n o : Nat) (h : connected n o) :
    1 ≤ n - o ∧ n - o ≤ 6000 := by
  simp [connected] at h
  omega

theorem boundedHistory (n cap : Nat) (ok : n ≤ cap) (positive : 0 < cap) :
    (if cap ≤ n then n - 1 else n) + 1 ≤ cap := by
  split <;> omega

/-- The channel suffix, in kHz, is a label for a carrier in a 25 kHz block. -/
def carrier (k : Nat) : Option Nat :=
  if k < 118000 ∨ 137000 ≤ k then none
  else
    let offset := k % 25
    let base := k / 25 * 25000
    if offset = 0 ∨ offset = 5 then some base
    else if offset = 10 then some (base + 8333)
    else if offset = 15 then some (base + 16667)
    else none

theorem speechTail (remaining : Nat) (h : remaining < 6144) :
    0 < 384 + 5760 - remaining ∧ 384 + 5760 - remaining ≤ 6144 := by
  omega

theorem carrierBand (k hz : Nat) (h : carrier k = some hz) :
    118000000 ≤ hz ∧ hz < 137000000 ∧ hz / 25000 = k / 25 := by
  unfold carrier at h
  dsimp only at h
  split at h
  · contradiction
  · split at h
    · simp at h; omega
    · split at h
      · simp at h; omega
      · split at h <;> simp at h <;> omega

/-- A mask selects one channel. The current talker wins ties within a class. -/
def pool (live am held : Nat) : Nat :=
  let preferred := live &&& am
  let candidates := if preferred = 0 then live else preferred
  let sticky := candidates &&& held
  if sticky = 0 then candidates else sticky

def one (bits : Nat) : Nat :=
  ([1,2,4,8,16,32].find? fun n => bits &&& n != 0).getD 0

def pick (live am held : Nat) : Nat := one (pool live am held)

theorem silent (am held : Nat) : pick 0 am held = 0 := by
  simp [pick, pool, one]

theorem priority (live am held : Nat) (h : live &&& am ≠ 0) :
    pick live am held = pick (live &&& am) 0 held := by
  simp [pick, pool, h]

theorem singleOutput : ∀ b : Fin 64,
    one b.val ∈ [0,1,2,4,8,16,32] := by decide

theorem activeOutput : ∀ b : Fin 64, b.val ≠ 0 →
    one b.val ≠ 0 ∧ b.val &&& one b.val = one b.val := by decide

/-- All levels are in millidecibels. A 3 dB broadband increase raises
    the floor immediately, leaving 1 dB for the bias of the peak probe.
    Elapsed microseconds give the release at 1 dB per millisecond. -/
def guardLevel (slow peak carry : Int) (elapsed : Nat) : Int × Int :=
  let current := if slow + 3000 ≤ peak then peak - 1000 else slow
  let level := max current carry
  (level, max current (level - (elapsed : Int)))

theorem riseBeforeGate (s p c : Int) (t : Nat) (h : s + 3000 ≤ p) :
    p - 1000 ≤ (guardLevel s p c t).1 ∧ p - 1000 ≤ (guardLevel s p c t).2 := by
  simp only [guardLevel, if_pos h]
  omega

theorem guardRelease (s p c : Int) (t : Nat) :
    let g := guardLevel s p c t
    s ≤ g.2 ∧ g.2 ≤ g.1 ∧ g.1 - g.2 ≤ (t : Int) := by
  unfold guardLevel
  dsimp only
  split <;> omega

theorem steadyFloor (s p c : Int) (t : Nat)
    (quiet : p < s + 3000) (released : c ≤ s) :
    guardLevel s p c t = (s,s) := by
  simp only [guardLevel, if_neg (by omega : ¬s + 3000 ≤ p), Prod.mk.injEq]
  omega

theorem returnsToFloor (s p c : Int) (t : Nat)
    (quiet : p < s + 3000) (elapsed : c ≤ s + (t : Int)) :
    (guardLevel s p c t).2 = s := by
  simp only [guardLevel, if_neg (by omega : ¬s + 3000 ≤ p)]
  omega

theorem squelchMonotone (s p c bw : Int) (t : Nat) :
    Radio.ReceiverState.threshold s bw ≤
      Radio.ReceiverState.threshold (guardLevel s p c t).1 bw := by
  have h := guardRelease s p c t
  dsimp only at h
  unfold Radio.ReceiverState.threshold
  omega

theorem stepMargin (s p c bw : Int) (t : Nat) (rise : s + 3000 ≤ p)
    (headroom : p + bw + 7000 ≤ 0) :
    p + bw + 7000 ≤ Radio.ReceiverState.threshold (guardLevel s p c t).1 bw := by
  have h := riseBeforeGate s p c t rise
  unfold Radio.ReceiverState.threshold
  omega

end Radio.Flight27
