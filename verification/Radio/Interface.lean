import Radio.Tables
import Radio.Tuning
namespace Radio.Interface
open Radio.Tables

theorem sharedConstants :
    AUDIO_RATE = 48000 ∧ MIN_VFOS = 1 ∧ W = 4096 ∧ H = 768 := by decide +kernel

theorem bandwidthAccepted (m : Mode) :
    100 ≤ bandwidth m ∧ bandwidth m ≤ 350000 := by cases m <;> decide +kernel

theorem rawPairFits (fmt : Encoding) :
    1 ≤ width fmt ∧ width fmt ≤ 8 ∧ width fmt % 2 = 0 := by
  cases fmt <;> decide +kernel

theorem tunableSources (kind : Input) :
    tunable kind = true ↔ kind = .RtlTcp ∨ kind = .Rtl ∨ kind = .Soapy ∨
    kind = .Sdrpp ∨ kind = .Spyserver ∨ kind = .Native := by cases kind <;> decide +kernel

theorem pacedSources (kind : Input) :
    paced kind = true ↔ kind = .Demo ∨ kind = .Wav ∨ kind = .Raw := by
  cases kind <;> decide +kernel

theorem cannotRetunePlayback (kind : Input) (h : paced kind = true) :
    tunable kind = false := by
  rcases (pacedSources kind).mp h with rfl|rfl|rfl <;> rfl

theorem palettes :
    planCount = 22 ∧ stops.length = 14 ∧
    stops.all (fun n => 2 ≤ n && n ≤ 256) = true := by decide +kernel

theorem restored (plan palette : Nat) :
    min plan (planCount - 1) < planCount ∧
    min palette (stops.length - 1) < stops.length := by
  have := palettes
  omega

/-- Floor and ceiling of the exact interpolation coordinate. -/
theorem interpolation {v count : Nat} (hv : v ≤ 255) (hc : count ∈ stops) :
    v*(count-1)/255 < count ∧ (v*(count-1)+254)/255 < count := by
  have hs := List.all_eq_true.mp palettes.2.2 count hc
  simp at hs
  have m := Nat.mul_le_mul_right (count-1) hv
  constructor <;> apply (Nat.div_lt_iff_lt_mul (by decide)).mpr <;> omega

theorem rowUpload {r x : Nat} (hr : r < H) (hx : x < W) :
    let next := (r+H-1)%H
    next < H ∧ (next+1)%H = r ∧ next*W+x < H*W ∧ H*W < 2^32 := by
  unfold H W at *
  dsimp
  omega

theorem traceTriangles {i px : Nat} (hi : i < px) (hp : px ≤ 4096)
    (hj : 2*i > 0) :
    let j := 2*i
    2 ≤ j ∧ j-2 < 2*(i+1) ∧ j-1 < 2*(i+1) ∧
    j < 2*(i+1) ∧ j+1 < 2*(i+1) ∧ j+1 < 2^32 := by dsimp; omega

theorem peakRange {start stop n : Nat} (ok : start ≤ stop) :
    min start n ≤ min stop n ∧ min stop n ≤ n := by omega

def selectAt (n i : Nat) (s : Radio.Tuning.State) (hz rate left right : Int) (tune : Bool) :=
  if i < n then Radio.Tuning.select s hz rate left right tune else (false, s)

theorem invalidIndex {n i : Nat} (h : n ≤ i) (s : Radio.Tuning.State) (hz rate left right : Int)
    (can : Bool) : selectAt n i s hz rate left right can = (false, s) := by
  simp [selectAt, Nat.not_lt.mpr h]

end Radio.Interface
