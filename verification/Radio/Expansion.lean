import Radio.Tables
import Radio.Dsp
import Radio.Wire

namespace Radio.Expansion
open Radio.Tables
set_option maxRecDepth 4096
set_option maxHeartbeats 1200000

/- RDS at 16 phases per bit. The age gate must reject a second
   phase of a group but admit the earliest phase of the next one. -/
theorem distinctGroups {phase nextPhase : Nat} (p : phase < 16) (q : nextPhase < 16) :
    nextPhase - phase < GROUP_GUARD ∧
    GROUP_GUARD ≤ 104 * 16 + nextPhase - phase ∧
    104 * 16 + nextPhase - phase < RDS_TIMEOUT := by
  unfold GROUP_GUARD RDS_TIMEOUT
  omega

theorem groupAge {ticks : Nat} (fresh : ticks < RDS_TIMEOUT) :
    ticks / 19 < 5000 ∧ ticks + 1 < 2^32 := by
  unfold RDS_TIMEOUT at fresh
  omega

theorem ptyIndex (b : Nat) : (b / 32) &&& 31 < 32 := by
  rw [Radio.Dsp.mask31]
  omega

theorem ptyNameSlot (b : Nat) :
    let start := 4 * (b &&& 1)
    start + 4 ≤ 8 ∧ start + 2 ≤ start + 4 := by
  rw [show b &&& 1 = b % 2 from Nat.and_two_pow_sub_one_eq_mod b 1]
  dsimp
  omega

theorem rbdsLetters {pi : Nat} (lo : 0x1000 ≤ pi) (hi : pi ≤ 0x994f) :
    let n := pi - 0x1000
    n / 17576 < 2 ∧ n % 17576 =
      ((n / 676) % 26) * 676 + ((n / 26) % 26) * 26 + n % 26 ∧
    65 + (n / 676) % 26 ≤ 90 ∧ 65 + (n / 26) % 26 ≤ 90 ∧ 65 + n % 26 ≤ 90 := by
  dsimp
  omega

/- Export is the index in the extracted SDR++ mode table. -/
theorem stationModeRoundtrip (m : Mode) :
    bookmarkModes[bookmarkModes.idxOf m]? = some m ∧ bookmarkModes.idxOf m < 8 := by
  cases m <;> decide +kernel

theorem stationWireOrder :
    bookmarkModes = [.NFM, .WFM, .AM, .DSB, .USB, .CW, .LSB, .RAW] := by rfl

theorem nonemptyLibrary (oldCount selected : Nat) :
    let count := if oldCount = 0 then 1 else oldCount
    min selected (count-1) < count ∧
    (count > 1 → 0 < count - 1) := by
  split <;> omega

theorem selectedImport {old count chosen : Nat} (valid : chosen < count) :
    old ≤ old + chosen ∧ old + chosen < old + count := by omega

/- The reverse scanner uses the highest aligned grid point even when
   the stop is between channels. The subtraction is guarded before use. -/
def last (lo hi step : Nat) := hi - (hi - lo) % step

def previous (lo hi step f : Nat) :=
  if f - lo < step then last lo hi step else f - step

theorem alignedLast {lo hi step : Nat} (h : lo ≤ hi) (pos : step > 0) :
    last lo hi step = lo + ((hi-lo)/step)*step ∧
    last lo hi step ≤ hi ∧ hi < last lo hi step + step := by
  have r := Nat.mod_lt (hi-lo) pos
  have e := Nat.div_add_mod (hi-lo) step
  rw [Nat.mul_comm step] at e
  unfold last
  omega

theorem previousBounds {lo hi step f : Nat} (a : lo ≤ f) (b : f ≤ hi)
    (pos : step > 0) (limit : hi < 2^64) :
    lo ≤ previous lo hi step f ∧ previous lo hi step f ≤ hi ∧
    previous lo hi step f < 2^64 := by
  have := alignedLast (Nat.le_trans a b) pos
  unfold previous
  split <;> omega

theorem previousGrid (lo hi step n : Nat) :
    previous lo hi step (lo + (n+1)*step) = lo + n*step := by
  unfold previous
  rw [Nat.succ_mul]
  split <;> omega

theorem wrapDown {lo hi step : Nat} (pos : 0 < step) :
    previous lo hi step lo = last lo hi step := by simp [previous, pos]

theorem fftSearchBudget {low high budget length : Nat}
    (inside : high ≤ length) (nonempty : low < high)
    (fits : high-low ≤ budget) (bound : budget ≤ length*3) (len : length ≤ MAX_FFT) :
    low < length ∧ budget-(high-low) < budget ∧ budget < 2^32 := by
  unfold MAX_FFT at len
  omega

theorem displayBounds {length cursor i : Nat} (hi : i < length) (hc : cursor < length)
    (len : length ≤ MAX_FFT) :
    (i + cursor) % length < length ∧ i + cursor < 2^32 ∧
    0 < (length+1023)/1024 ∧ (length+1023)/1024 ≤ 512 := by
  have := Nat.mod_lt (i+cursor) (show 0 < length by omega)
  unfold MAX_FFT at len
  omega

theorem waterfallSkip {stride : Nat} (lo : 1 ≤ stride) (hi : stride ≤ 10) :
    stride - 1 < 10 ∧ stride - 1 + 1 = stride := by omega

/- Times are modeled in tenths of a millisecond. The smoothing fraction
   is 10 / (48 * time), including the fastest permitted attack. -/
theorem agcCoefficient {time : Nat} (lo : 1 ≤ time) (hi : time ≤ 50000) :
    0 < 48*time ∧ 10 ≤ 48*time ∧ 48*time < 2^32 := by omega

theorem ifHistory {i taps : Nat} (hi : i < taps)
    (preset : taps = 9 ∨ taps = 15 ∨ taps = 31) :
    i+taps < 2*taps ∧ (i+1)%taps + taps ≤ 2*taps ∧
    taps/2 < taps ∧ 2*(taps/2)+1 = taps := by
  have := Radio.Dsp.mirroredHistory hi (by omega)
  omega

theorem ifMix (strength : Nat) :
    let k := min strength 100
    k + (100-k) = 100 ∧ k ≤ 100 ∧ 100-k ≤ 100 := by dsimp; omega

/- Check every nominal step against the tuner driver's LNA and mixer rule. -/
def gainPair (tenths : Nat) : Nat × Nat :=
  let m := min (tenths / 35) 15
  (m + if m < 15 ∧ tenths % 35 ≥ 23 then 1 else 0, m)

theorem gainStepsMatch :
    gainSteps.length = 31 ∧
    ((List.range 31).all fun i =>
      gainPair (gainSteps[i]?.getD 0) == ((i+1)/2, i/2)) = true ∧
    ((List.range 30).all fun i =>
      decide (gainSteps[i]?.getD 0 < gainSteps[i+1]?.getD 0)) = true := by
  decide +kernel

theorem gainRegisters (tenths : Nat) :
    (gainPair tenths).1 ≤ 15 ∧ (gainPair tenths).2 ≤ 15 ∧
    (gainPair tenths).2 ≤ (gainPair tenths).1 := by
  unfold gainPair
  dsimp
  split <;> omega

theorem discoveryIndex {index count : Nat} (picked : index < count) (limit : count ≤ 2^31) :
    index < 2^31 ∧ (0 : Int) ≤ (index : Int) := by omega

/- TCP payloads have integral frames. Backpressure can discard a whole
   block, preserving alignment of the next block on this connection. -/
theorem tcpBlock {n bytes channels : Nat} (frames : n ≤ 32768)
    (encoding : bytes = 1 ∨ bytes = 2 ∨ bytes = 4)
    (layout : channels = 1 ∨ channels = 2) :
    n*(channels*bytes) ≤ n*8 ∧ TCP_QUEUE * (n*8) ≤ 2097152 ∧
    (n*(channels*bytes)) % (channels*bytes) = 0 := by
  unfold TCP_QUEUE
  rcases encoding with rfl|rfl|rfl <;> rcases layout with rfl|rfl <;> omega

theorem queueDrop {previous size width : Nat} (old : previous % width = 0)
    (block : size % width = 0) (sent : Bool) :
    (previous + if sent then size else 0) % width = 0 := by
  cases sent <;> simp [Nat.add_mod, old, block]

theorem supportedRates :
    serverRates.length = 10 ∧ serverRates[0]? = some 1024000 ∧
    (serverRates.all fun r => 900001 ≤ r && r ≤ 3200000) = true := by
  decide +kernel

theorem serverBlock {rate : Nat} (member : rate ∈ serverRates) :
    0 < min (rate / 100) 32768 ∧ min (rate / 100) 32768 * 8 + 8 < MAX_PACKET := by
  have bounds := (List.all_eq_true.mp supportedRates.2.2) rate member
  simp at bounds
  unfold MAX_PACKET
  omega

theorem actionFrame {payload : Nat} (ok : payload ≤ MAX_ACTION) :
    8 + 4 + payload ≤ 65536 ∧ 8 + 4 + payload < 2^32 := by
  unfold MAX_ACTION at ok
  omega

theorem menuBudget {count : Nat} (room : count < MAX_CONTROLS) :
    count+1 ≤ 1024 ∧ count+1 < 2^32 := by unfold MAX_CONTROLS at room; omega

theorem menuSlice {len n : Nat} (fits : n ≤ len) (limit : len ≤ 1024 * 1024) :
    n + (len - n) = len ∧ n < 2^32 ∧ (0 < n → len - n < len) := by omega

theorem decompressedPairs {len width : Nat}
    (nonempty : 8 < len) (cap : len ≤ MAX_PACKET)
    (unitWidth : width = 2 ∨ width = 4 ∨ width = 8)
    (aligned : (len-8)%width = 0) :
    1 ≤ (len-8)/width ∧ 8 + ((len-8)/width)*width = len ∧
    (len-8)/width < 2^24 := by
  unfold MAX_PACKET at cap
  rcases unitWidth with rfl|rfl|rfl <;> omega

/- Names are rendered from a timestamp and an optional VFO. -/
theorem clockFields {ms : Nat} (day : ms < 86400000) :
    ms/3600000 < 24 ∧ (ms/60000)%60 < 60 ∧ (ms/1000)%60 < 60 ∧ ms%1000 < 1000 := by
  omega

theorem dialSaturation {center positive negative : Nat}
    (valid : negative ≤ center) (fits : center + positive < 2^64) :
    min (2^64-1) (center + positive - negative) = center + positive - negative ∧
    center + positive - negative < 2^64 := by omega

def safeChars (s : List Char) :=
  s.all fun c => !(c == '/' || c == '\\' || c == '{' || c == '}')

theorem filenameComponent {s : List Char} (valid : safeChars s = true) (c : Char) (mem : c ∈ s) :
    c ≠ '/' ∧ c ≠ '\\' ∧ c ≠ '{' ∧ c ≠ '}' := by
  have h := List.all_eq_true.mp valid c mem
  simp at h
  exact ⟨h.1.1.1, h.1.1.2, h.1.2, h.2⟩

end Radio.Expansion
