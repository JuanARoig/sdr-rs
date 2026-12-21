import Radio.Clock
import Radio.Tables

namespace Radio.Release
open Radio.Tables

/- The driver list, pager speeds and Meteor speeds are taken from Rust.
   Hardware acceptance of an advertised rate is outside this model. -/
theorem driverDefaults :
    vendorRates.length = 28 ∧
    vendorRates.all (fun r => 8000 ≤ r && r ≤ 50000000) = true := by decide +kernel

theorem validHackSample {length valid i : Nat}
    (hv : valid ≤ length) (hi : i < valid / 2) :
    2*i < length ∧ 2*i+1 < length := by omega

theorem returnedBlock {count start wanted : Nat} (hs : start ≤ count) :
    let n := min wanted (count-start)
    start+n ≤ count ∧ n ≤ wanted ∧ (wanted > 0 → start < count → 0 < n) := by
  dsimp
  omega

/- Every stage consumes the output of its predecessor. -/
def execute (stages : List (Int → Int)) (x : Int) := stages.foldl (fun a f => f a) x

theorem pluginOrder (a b : List (Int → Int)) (x : Int) :
    execute (a ++ b) x = execute b (execute a x) := by
  simp [execute]

theorem disabledChain (x : Int) : execute [] x = x := by rfl

theorem pluginBuffer {n i : Nat} (hn : n ≤ 32768) (hi : i < n) :
    2*i+1 < 2*n ∧ 2*n*4 < 2^32 := by omega

theorem pagerClock {rate clock : Nat} (hr : rate ∈ pagerRates) (hc : clock < AUDIO_RATE) :
    clock+rate < 2*AUDIO_RATE ∧ (clock+rate)%AUDIO_RATE < AUDIO_RATE ∧
    clock+rate < 2^32 := by
  simp [pagerRates] at hr
  unfold AUDIO_RATE at *
  omega

theorem pagerSlot {word slot : Nat} (ha : word < 2^31) (hs : slot < 16) :
    let address := word / 8192 * 8 + slot / 2
    address < 2^21 ∧ address % 8 = slot / 2 ∧ address / 8 = word / 8192 := by
  dsimp
  omega

theorem syncIsNotIdle : SYNC ≠ IDLE ∧ SYNC < 2^32 ∧ IDLE < 2^32 := by decide +kernel

theorem meteorClocks :
    meteorRates.map (fun rate => 4 * rate) = [288000, 320000] := by decide +kernel

theorem softSymbols {symbols : Nat} (h : symbols ≤ 32768) :
    2*symbols % 2 = 0 ∧ 2*symbols ≤ 65536 := by omega

theorem fieldIndex {row col rows : Nat} (h : rows = 240 ∨ rows = 288)
    (hr : row < rows) (hc : col < 384) :
    row*384+col < rows*384 ∧ rows*384 < 2^32 := by omega

theorem lichBounds {i : Nat} (hi : i < 6) : 5*i+5 ≤ 30 := by omega

theorem voiceFrame :
    16 / 8 * 160 * 6 = AUDIO_RATE * 40 / 1000 ∧ 8000 * 6 = AUDIO_RATE := by
  decide +kernel

theorem voiceQueue (before : Nat) :
    (if before > 4800 then 0 else before) + 2*160*6 ≤ 6720 := by split <;> omega

def acceptsVoice (crc stream voice clear : Bool) := crc && stream && voice && clear

theorem voiceOnly {a b c d : Bool} (h : acceptsVoice a b c d = true) :
    a = true ∧ b = true ∧ c = true ∧ d = true := by
  simp [acceptsVoice] at h
  grind

def physical (dial offset fixed : Int) := if fixed > 0 then fixed else dial + offset

theorem panadapter (a b offset fixed : Int) (hf : 0 < fixed) :
    physical a offset fixed = physical b offset fixed := by simp [physical, hf]

theorem converter (dial offset : Int)
    (h : 0 ≤ dial + offset ∧ dial + offset < 2^64) :
    let hz := physical dial offset 0
    hz.toNat < 2^64 ∧ (hz.toNat : Int) - offset = dial := by
  simp [physical]
  omega

theorem remoteVfo {oneBased count : Nat} (h : 0 < oneBased ∧ oneBased ≤ count) :
    oneBased - 1 < count ∧ oneBased - 1 + 1 = oneBased := by omega

theorem remoteRecord {allowed busy : Bool} (h : (allowed && !busy) = true) :
    allowed = true ∧ busy = false := by simpa using h

/- Unlike the VFO's early-emitting half-band stages, Tap starts on
   the second tick. After k stages exactly floor(n / 2^k) remain. -/
def halves : Nat → Nat → Nat
  | 0, n => n
  | k+1, n => halves k n / 2

theorem decimation (k n : Nat) : halves k n = n / 2^k := by
  induction k with
  | zero => simp [halves]
  | succ k ih => rw [halves, ih, Nat.div_div_eq_div_mul, Nat.pow_succ]

theorem readCapacity {k n cap : Nat} (h : n ≤ cap * 2^k) :
    halves k n ≤ cap := by
  rw [decimation]
  exact Nat.div_le_of_le_mul (by simpa [Nat.mul_comm] using h)

theorem frontAllocation {n d : Nat} (h : n ≤ 32768) (hd : d ≤ 64) :
    n*d < 2^32 := by
  have := Nat.mul_le_mul h hd
  omega

theorem exportBand {rate out off : Int} (h : 0 < out ∧ out ≤ rate)
    (ho : off.natAbs ≤ (rate-out).toNat / 2) :
    -rate ≤ 2*off-out ∧ 2*off+out ≤ rate := by omega

theorem exportClock {i o k m r : Nat} (h : Clock.Run i o 0 k m r) (ho : o ≤ i) :
    m = k * o / i ∧ m ≤ k := by
  have eq := (Clock.driftFree h).1
  simp only [Nat.zero_add] at eq
  refine ⟨eq, ?_⟩
  rw [eq]
  apply Nat.div_le_of_le_mul
  simpa [Nat.mul_comm] using Nat.mul_le_mul_left k ho

theorem audioPassband {high low : Nat} (hh : high ≤ 20000) (hl : low ≤ 22000)
    (h : low = 0 ∨ high < low) :
    2*high < AUDIO_RATE ∧ 2*low < AUDIO_RATE ∧ (low ≠ 0 → 0 < low-high) := by
  unfold AUDIO_RATE
  omega

def displayText (incremental : Bool) (mask : Nat) (partialText complete : String) :=
  if incremental && mask != 0 then partialText else complete

theorem completeOnly (mask : Nat) (a b : String) :
    displayText false mask a b = b ∧ displayText true 0 a b = b := by simp [displayText]

theorem tuningStep {step offset : Int} (hs : 1 ≤ step ∧ step ≤ 1000000)
    (ho : -25000000 ≤ offset ∧ offset ≤ 25000000)
    (n : Int) (hr : offset-step ≤ n*step ∧ n*step ≤ offset+step) :
    -(2^31) ≤ n*step ∧ n*step < 2^31 := by omega

theorem menuMove {i : Nat} (hi : i < 9) :
    (0 < i → i-1 < 9) ∧ (i+1 < 9 → i+1 ≤ 8) := by omega

theorem menuSwap {α : Type} (a b : α) (l r : List α) :
    (l ++ [a,b] ++ r).Perm (l ++ [b,a] ++ r) := by
  simpa using (List.Perm.swap b a r).append_left l

theorem chartRoom {height : Nat} (h : 120 ≤ height) :
    0 < height-47 ∧ height-23-24 = height-47 ∧ 0 < height-24 := by omega

theorem profileLimit : 7 * (8*1024*1024+1) < 2^32 := by decide +kernel

theorem profileModes {i : Nat} (h : i < 8) :
    i < bookmarkModes.length := by simpa [bookmarkModes] using h

theorem portFrames {frames : Nat} (h : frames ≤ 196608) :
    frames < 2^32 ∧ frames*2*4 < 2^32 := by omega

theorem ipcPacket {bytes : Nat} (h : bytes ≤ 65536) :
    8+bytes < 2^32 ∧ 8+bytes-8 = bytes := by omega

end Radio.Release
