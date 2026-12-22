import Radio.Bindings
import Radio.Operation

namespace Radio.Consistency
open Radio.Tuning Radio.Tables Radio.Operation

/- File identifiers abstract paths. A new file may fail to open. Keeping an
   existing writer or closing it does not require another exclusive open. -/
abbrev Files := Option Nat × Option Nat

def prepare (old requested : Option Nat) (opened : Bool) : Option (Option Nat) :=
  if requested = old ∨ requested = none ∨ opened = true then some requested else none

def replace (old requested : Files) (audioOK iqOK : Bool) : Files :=
  match prepare old.1 requested.1 audioOK, prepare old.2 requested.2 iqOK with
  | some a, some q => (a, q)
  | _, _ => old

theorem noPartialPair (old requested : Files) (a q : Bool) :
    replace old requested a q = old ∨ replace old requested a q = requested := by
  unfold replace prepare
  by_cases ha : requested.1 = old.1 ∨ requested.1 = none ∨ a = true <;>
    by_cases hq : requested.2 = old.2 ∨ requested.2 = none ∨ q = true <;>
    simp [ha, hq]

theorem audioFailure (old requested : Files) (q : Bool)
    (changed : requested.1 ≠ old.1) (needed : requested.1 ≠ none) :
    replace old requested false q = old := by
  simp [replace, prepare, changed, needed]

theorem iqFailure (old requested : Files) (a : Bool)
    (changed : requested.2 ≠ old.2) (needed : requested.2 ≠ none) :
    replace old requested a false = old := by
  unfold replace
  rw [show prepare old.2 requested.2 false = none by simp [prepare, changed, needed]]
  cases prepare old.1 requested.1 a <;> rfl

theorem retryAfterFailure (old requested : Files) (a q : Bool) :
    replace (replace old requested a q) requested true true = requested := by
  simp [replace, prepare]

theorem stopBoth (old : Files) (a q : Bool) :
    replace old (none,none) a q = (none,none) := by
  simp [replace, prepare]

theorem keepWriter (old : Files) :
    replace old old false false = old := by
  simp [replace, prepare]

/- On a fixed input, every grid point between two accepted endpoints
   is selectable using the same asymmetric channel limits. -/
theorem scanInterior (s : State) (first last hz rate : Int) (m : Mode) (bw : Nat)
    (lo : (select s first rate (radii m bw).1 (radii m bw).2 false).1 = true)
    (hi : (select s last rate (radii m bw).1 (radii m bw).2 false).1 = true)
    (between : first ≤ hz ∧ hz ≤ last) :
    (select s hz rate (radii m bw).1 (radii m bw).2 false).1 = true := by
  rw [fixedSource] at lo hi ⊢
  omega

theorem usbEdge :
    (select ⟨99900000,0⟩ 99877000 48000 0 2850 false).1 = true := by decide

theorem lsbEdge :
    (select ⟨99900000,0⟩ 99923000 48000 2850 0 false).1 = true := by decide

-- Use twice the frequency to retain exact half-hertz edges.
def shiftTwice (m : Mode) (width : Int) : Int :=
  match m with
  | .USB => width + 300
  | .LSB => -(width + 300)
  | _ => 0

theorem sidebandOverlay (w : Int) :
    shiftTwice .USB w - w = 2 * 150 ∧ shiftTwice .USB w + w = 2 * (w + 150) ∧
    shiftTwice .LSB w + w = -2 * 150 ∧ shiftTwice .LSB w - w = -2 * (w + 150) := by
  simp only [shiftTwice]
  omega

def widthValid (m : Mode) (bw : Nat) : Prop :=
  Radio.Bindings.minBandwidth m ≤ bw ∧ bw ≤ Radio.Bindings.maxBandwidth m

theorem cwRange (bw : Nat) (ok : 50 ≤ bw ∧ bw ≤ 500) : widthValid .CW bw := by
  simp [widthValid, Radio.Bindings.minBandwidth, Radio.Bindings.maxBandwidth]
  omega

theorem noOversizeFilter (m : Mode) (bw : Nat) (large : Radio.Bindings.maxBandwidth m < bw) :
    ¬widthValid m bw := by
  exact fun h => Nat.not_le.mpr large h.2

theorem largestFilter (m : Mode) : widthValid m (Radio.Bindings.maxBandwidth m) := by
  cases m <;> unfold widthValid <;> decide +kernel

theorem narrowOnlyCW (m : Mode) (bw : Nat) (valid : widthValid m bw) (narrow : bw < 100) :
    m = .CW := by
  cases m <;> simp [widthValid, Radio.Bindings.minBandwidth] at * <;> omega

theorem captureName (hz : Nat) (low : 24000000 ≤ hz) :
    max 24000000 (hz - 245000) = Ipad.center hz ∧
    max 24000000 (hz - 245000) + Ipad.shift hz = hz := by
  unfold Ipad.center Ipad.shift
  omega

theorem recordingStation :
    max 24000000 (99900000 - 245000 : Nat) = 99655000 := by decide

-- Imported device IDs must be resolved against the connected receiver.
def decimation (matched : Bool) (minimum index : Nat) (available : List Nat) : Option Nat :=
  if matched && minimum + index < 2^32 && available.contains (minimum + index)
    then some (minimum + index) else none

theorem noOtherDevice (minimum index : Nat) (available : List Nat) :
    decimation false minimum index available = none := by simp [decimation]

theorem rateAvailable (matched : Bool) (minimum index d : Nat) (available : List Nat)
    (ok : decimation matched minimum index available = some d) :
    matched = true ∧ d = minimum + index ∧ d < 2^32 ∧ d ∈ available := by
  unfold decimation at ok
  split at ok
  · rename_i h
    simp at h ok
    subst d
    exact ⟨h.1.1, rfl, h.1.2, h.2⟩
  · contradiction

def endpoint (padded legacy : Option Nat) : Option Nat := padded.orElse fun _ => legacy

theorem preferPadded (device : Nat) (legacy : Option Nat) :
    endpoint (some device) legacy = some device := rfl

theorem legacyFallback (legacy : Option Nat) : endpoint none legacy = legacy := rfl

end Radio.Consistency
