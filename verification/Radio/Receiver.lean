import Radio.Tables

namespace Radio.Receiver
open Radio.Tables

/- Scan steps use subtraction to test the upper bound before adding.
   Natural-number addition is safe to realize in u64 under the bound below. -/
def advance (lo hi step f : Nat) : Nat :=
  if step > hi - f then lo else f + step

theorem scanBounds {lo hi step f : Nat} (hl : lo ≤ f) (hh : f ≤ hi)
    (limit : hi < 2^64) :
    lo ≤ advance lo hi step f ∧ advance lo hi step f ≤ hi ∧
    advance lo hi step f < 2^64 := by
  unfold advance
  split <;> omega

theorem scanProgress {lo hi step f : Nat} (positive : step > 0) (h : f ≤ hi) :
    (advance lo hi step f = lo ∧ hi < f + step) ∨
    (advance lo hi step f = f + step ∧ f < f + step ∧ f + step ≤ hi) := by
  unfold advance
  split <;> omega

def visit (lo hi step : Nat) : Nat → Nat
  | 0 => lo
  | n+1 => advance lo hi step (visit lo hi step n)

theorem visitsEveryStep {lo hi step n : Nat} (h : lo + n*step ≤ hi) :
    visit lo hi step n = lo + n*step := by
  induction n with
  | zero => simp [visit]
  | succ n ih =>
    rw [Nat.succ_mul] at h
    rw [visit, ih (by omega), Nat.succ_mul]
    unfold advance
    split <;> omega

theorem wrapsAfterLast {lo hi step n : Nat}
    (inside : lo + n*step ≤ hi) (outside : hi < lo + (n+1)*step) :
    visit lo hi step (n+1) = lo := by
  rw [visit, visitsEveryStep inside]
  rw [Nat.succ_mul] at outside
  unfold advance
  split <;> omega

theorem sampleDeadline {rate ms : Nat} (r : rate ≤ 50000000) (t : ms ≤ 60000) :
    let ticks := ms * rate
    ticks + 999 < 2^64 ∧ ticks ≤ ((ticks+999)/1000)*1000 ∧
      ((ticks+999)/1000)*1000 < ticks + 1000 := by
  have ht := Nat.mul_le_mul t r
  dsimp
  omega

theorem holdUntil (dwell elapsed linger : Nat) :
    let stop := max dwell (min (2^64 - 1) (elapsed + linger))
    dwell ≤ stop ∧ (elapsed + linger < 2^64 → elapsed + linger ≤ stop) := by
  dsimp
  omega

/- Direct sampling and tuner mode make mutually exclusive use of the ADC.
   The analog LO identity is before synthesizer quantization. -/
def direct (hz : Nat) (selected : Bool) : Bool := selected && decide (hz < XTAL_HZ)

theorem tunerReturn (hz : Nat) (h : 28800000 ≤ hz) (selected : Bool) :
    direct hz selected = false := by
  simp [direct, XTAL_HZ, Nat.not_lt.mpr h]

theorem directOnlyWithSelection {hz : Nat} {selected : Bool}
    (h : direct hz selected = true) : selected = true ∧ hz < 28800000 := by
  have b := Bool.and_eq_true_iff.mp h
  exact ⟨b.1, of_decide_eq_true b.2⟩

def intermediate (offset : Bool) := IF_HZ + if offset then LO_SHIFT else 0

theorem offsetPreservesCenter (hz up : Nat) (offset : Bool) :
    let freq := intermediate offset
    hz + up + freq - (freq + up) = hz ∧ freq < XTAL_HZ := by
  have h : intermediate offset < XTAL_HZ := by cases offset <;> decide +kernel
  dsimp
  omega

theorem loFits {hz up : Nat} (hf : hz ≤ 1766000000) (hu : up ≤ XTAL_HZ)
    (offset : Bool) : hz + up + intermediate offset < 2^32 := by
  unfold intermediate IF_HZ LO_SHIFT
  unfold XTAL_HZ at hu
  cases offset <;> simp <;> omega

def agcRegister (enabled : Bool) : Nat := if enabled then 0x25 else 0x05

theorem digitalAgcBit (enabled : Bool) :
    agcRegister enabled % 32 = 5 ∧ (agcRegister enabled / 32 = 1 ↔ enabled = true) := by
  cases enabled <;> decide +kernel

/-- GPIO 0 shares a latch with other tuner controls. -/
def bias (latch : Nat) (on : Bool) := if on then latch ||| 1 else latch &&& 254

theorem biasIsolated :
    (List.range 256).all (fun n =>
      bias n true % 2 == 1 && bias n false % 2 == 0 &&
      bias n true / 2 == n / 2 && bias n false / 2 == n / 2 &&
      bias (bias n true) false == bias n false) = true := by
  decide +kernel

/- Blanking and the symmetric filter, using integer coefficients in
   ten-thousandths. These statements concern the decision and weights. -/
def blankRun (run : Nat) (impulse : Bool) :=
  if impulse && decide (run < BLANK_LIMIT) then run+1 else 0

theorem blankLimit (run : Nat) (impulse : Bool) :
    blankRun run impulse ≤ 16 ∧ (run ≥ 16 → blankRun run impulse = 0) := by
  unfold blankRun BLANK_LIMIT
  split <;> simp_all <;> omega

theorem reacquire (impulse : Bool) : blankRun 16 impulse = 0 := by
  cases impulse <;> decide +kernel

theorem symmetricWeights (strength : Nat) :
    let side := min 100 strength * IF_WEIGHT
    let center := 10000 - 2*side
    center + side + side = 10000 ∧ side + side < center := by
  unfold IF_WEIGHT
  dsimp
  omega

theorem toneWindow :
    AUDIO_RATE % DECIMATION = 0 ∧
    AUDIO_RATE / DECIMATION / 2 = 600 ∧
    600 * DECIMATION = AUDIO_RATE / 2 := by decide +kernel

def separated : List Nat → Bool
  | [] | [_] => true
  | a::b::xs => decide (a+20 ≤ b) && separated (b::xs)

theorem toneTable :
    tones.length = 50 ∧ separated tones = true ∧
    tones.all (fun f => decide (670 ≤ f ∧ f ≤ 2541 ∧ 2*f < 10*(AUDIO_RATE/DECIMATION))) = true := by
  decide +kernel

def gate (selected detected : Option Nat) : Bool :=
  match selected with
  | none => true
  | some t => t == 0 || detected == some t

theorem monitor (detected : Option Nat) :
    gate none detected = true ∧ gate (some 0) detected = true := by simp [gate]

theorem squelch {tone : Nat} (positive : 0 < tone) (detected : Option Nat) :
    gate (some tone) detected = true ↔ detected = some tone := by
  simp [gate, Nat.ne_of_gt positive]

/- Silence suppression emits exactly the remaining tail during an
   uninterrupted run of quiet frames, even across write boundaries. -/
def quiet : Nat → Nat → Nat
  | 0, _ => 0
  | _+1, 0 => 0
  | n+1, h+1 => quiet n h + 1

theorem exactTail (n h : Nat) : quiet n h = min n h := by
  induction n generalizing h with
  | zero => simp [quiet]
  | succ n ih => cases h <;> simp [quiet, ih] <;> omega

theorem splitTail (a b h : Nat) :
    quiet a h + quiet b (h-a) = quiet (a+b) h := by
  simp only [exactTail]
  omega

theorem hangFits {ms : Nat} (h : ms ≤ 60000) :
    ms * (AUDIO_RATE / 1000) ≤ 2880000 ∧ ms * (AUDIO_RATE / 1000) < 2^32 := by
  unfold AUDIO_RATE
  omega

theorem wavWidths (enc : WavEncoding) :
    bits enc % 8 = 0 ∧ 1 ≤ bits enc / 8 ∧ bits enc / 8 ≤ 4 := by
  cases enc <;> decide +kernel

theorem riffFits (count : Nat) (enc : WavEncoding)
    (limit : count * (bits enc / 8) < 4294967200) :
    count * (bits enc / 8) + 96 < 2^32 := by omega

inductive Route where | stereo | left | right | silent

def route (r : Route) (l h : Int) : Int × Int :=
  match r with
  | .stereo => (l,h)
  | .left => ((l+h)/2,0)
  | .right => (0,(l+h)/2)
  | .silent => (0,0)

theorem isolation (l h : Int) :
    (route .left l h).2 = 0 ∧ (route .right l h).1 = 0 ∧
    route .silent l h = (0,0) ∧ route .stereo l h = (l,h) := by
  simp [route]

theorem recordIndex {i n : Nat} (index : i < n) (count : n ≤ MAX_VFOS) :
    1 ≤ i+1 ∧ i+1 ≤ 8 := by
  unfold MAX_VFOS at count
  omega

end Radio.Receiver
