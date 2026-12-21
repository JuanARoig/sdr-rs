import Radio.Controls

namespace Radio.Live
open Radio.Tables

/- Raw history uses four bytes per bin. Texture width and history height
   are independent limits. The ring is indexed with the actual height. -/
def rows (bytes bins : Nat) := min H (max 1 (bytes / (4*bins)))

theorem memoryLimit {bins bytes : Nat} (pos : 0 < bins) (fits : 4*bins ≤ bytes) :
    0 < rows bytes bins ∧ rows bytes bins ≤ H ∧ rows bytes bins * (4*bins) ≤ bytes := by
  have one := (Nat.le_div_iff_mul_le (show 0 < 4*bins by omega)).mpr
      (show 1 * (4*bins) ≤ bytes by omega)
  have bound : rows bytes bins ≤ bytes / (4*bins) := by unfold rows; omega
  have last := Nat.le_trans (Nat.mul_le_mul_right (4*bins) bound)
    (Nat.div_mul_le_self bytes (4*bins))
  refine ⟨?_, ?_, last⟩ <;> unfold rows H <;> omega

theorem platformLimits {bins : Nat} (ok : bins ≤ MAX_FFT) :
    4*bins ≤ MOBILE_MIB * 2^20 ∧ 4*bins ≤ DESKTOP_MIB * 2^20 ∧
    DESKTOP_MIB * 2^20 < 2^32 := by
  unfold MAX_FFT at ok
  unfold MOBILE_MIB DESKTOP_MIB
  omega

theorem largestFft :
    rows (MOBILE_MIB * 2^20) MAX_FFT = 8 ∧
    rows (DESKTOP_MIB * 2^20) MAX_FFT = 32 := by decide +kernel

theorem ring {height bins r x : Nat} (hr : r < height) (hx : x < bins) :
    let next := (r+height-1) % height
    next < height ∧ next*bins+x < height*bins := by
  dsimp
  have h := Nat.mod_lt (r+height-1) (show 0 < height by omega)
  have bound := Nat.mul_le_mul_right bins (Nat.succ_le_of_lt h)
  rw [Nat.succ_mul] at bound
  exact ⟨h, by omega⟩

theorem imageLimits {w h : Nat} (hw : w ≤ VIEW_WIDTH) (hh : h ≤ VIEW_HEIGHT) :
    8 + 4*w*h ≤ 12582920 ∧ 8 + 4*w*h < 2^31 := by
  have bound := Nat.mul_le_mul (Nat.mul_le_mul_left 4 hw) hh
  unfold VIEW_WIDTH VIEW_HEIGHT at bound
  omega

/- The upstream FM profile can store a tone rounded to whole Hz. Exact codes
   take priority. Check the mapping for every entry extracted from Rust. -/
def rounded (f : Nat) := ((f+5)/10)*10

def lookup (code : Nat) : Option Nat :=
  (tones.find? (fun f => f == code)).orElse fun _ =>
    tones.find? (fun f => rounded f == code)

set_option maxRecDepth 8000 in
set_option maxHeartbeats 2000000 in
theorem importedTones : tones.all (fun f =>
    lookup f == some f && lookup (rounded f) == some f && f != 0 && f != ANY_TONE) = true := by
  decide +kernel

def pass (req got : Option Nat) : Bool :=
  match req with
  | none | some 0 => true
  | some n => if n = ANY_TONE then got.isSome else got == some n

def validTone (f : Nat) := f = 0 ∨ f = ANY_TONE ∨ f ∈ tones

theorem validSettings : validTone 0 ∧ validTone ANY_TONE ∧ ¬validTone 65534 := by
  unfold validTone
  decide +kernel

theorem decodeOnly (got : Option Nat) : pass none got = true ∧ pass (some 0) got = true :=
  ⟨rfl,rfl⟩

theorem anyTone (got : Option Nat) : pass (some ANY_TONE) got = true ↔ got ≠ none := by
  cases got <;> simp [pass,ANY_TONE]

theorem specificTone {f : Nat} (mem : f ∈ tones) (got : Option Nat) :
    pass (some f) got = true ↔ got = some f := by
  have valid := List.all_eq_true.mp importedTones f mem
  simp at valid
  have nz : f ≠ 0 := by simp_all
  have different : f ≠ ANY_TONE := by simp_all
  cases f with
  | zero => contradiction
  | succ n => simp [pass,different]

theorem gainModes :
    bladeModes = [1,2,3,4] ∧ plutoModes = ["manual","fast_attack","slow_attack","hybrid"] := by
  decide +kernel

theorem duoSelection {ch : Nat} (ok : ch ≤ 1) :
    (1+ch = 1 ↔ ch = 0) ∧ (1+ch = 2 ↔ ch = 1) ∧ 1+ch ≤ 2 := by omega

theorem bladeRx {ch : Nat} (ok : ch ≤ 1) :
    2*ch ∈ [0,2] ∧ (2*ch)%2 = 0 := by simp; omega

/-- RTL-TCP sends the imported slider position as a big-endian u32.
    All valid positions occupy just the low byte. -/
theorem gainIndex {i : Nat} (ok : i ≤ 28) :
    i / 256 = 0 ∧ i % 256 = i := by omega

/- Per-recorder commands use one-based IDs. A rigctl reservation excludes
   local control of that slot only. -/
def localSlot (id count : Nat) (reserved : Option Nat) :=
  if 0 < id ∧ id ≤ count ∧ reserved ≠ some id then some (id-1) else none

theorem recorderBounds {id count slot : Nat} {r : Option Nat}
    (ok : localSlot id count r = some slot) :
    slot < count ∧ slot+1 = id ∧ r ≠ some id := by
  unfold localSlot at ok
  split at ok
  · rename_i h
    simp at ok
    exact ⟨by omega,by omega,h.2.2⟩
  · contradiction

theorem rigReserved (id count : Nat) : localSlot id count (some id) = none := by
  simp [localSlot]

theorem sourcePairs {n capacity : Nat} (ok : n ≤ capacity) (room : capacity ≤ (2^31-1)/8) :
    2*n ≤ 2*capacity ∧ 8*n < 2^31 := by omega

theorem panelSlot {index count : Nat} (ok : index < count) (limit : count ≤ PANEL_ITEMS) :
    index < 64 ∧ index < 2^32 := by unfold PANEL_ITEMS at limit; omega

theorem packetBytes {len : Nat} (ok : len+8 ≤ MAX_PACKET) :
    len+8 < 2^32 ∧ 8*(len+8) = 8*len+64 := by unfold MAX_PACKET at ok; omega

theorem symbolCount {old block : Nat} (ok : old+block < 2^64) :
    min (2^64-1) (old+block) = old+block ∧ old ≤ old+block := by omega

theorem elapsedAudio (frames : Nat) :
    (frames / AUDIO_RATE) * AUDIO_RATE ≤ frames ∧
    frames < (frames / AUDIO_RATE + 1) * AUDIO_RATE := by
  unfold AUDIO_RATE
  omega

end Radio.Live
