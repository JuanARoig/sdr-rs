import Radio.Live

namespace Radio.Reception
open Radio.Tables

/- The names, filter widths and frame limits are read from the receiver. -/
theorem widebandDrivers :
    "spectran-rtsa" ∈ driverNames ∧ "sddc" ∈ driverNames ∧ "spectran" ∈ driverNames := by
  decide +kernel

theorem rspFilters : rspBandwidths.length = 8 ∧ rspBandwidths.Nodup ∧
    rspBandwidths.all (fun n => n % 1000 == 0 && 200000 ≤ n && n ≤ 8000000) = true := by
  decide +kernel

theorem rspIndex (i : Nat) : i < rspBandwidths.length ↔ i < 8 := by
  rw [rspFilters.1]

def channel (request maxId : Nat) : Nat := if request ≤ maxId then request else 0

theorem dualRx (request : Nat) :
    channel request 1 < 2 ∧ (channel request 1 = 1 ↔ request = 1) := by
  unfold channel
  split <;> omega

theorem bladeAddress (request : Nat) :
    let addr := 2 * channel request 1
    addr = 0 ∨ addr = 2 := by
  have := (dualRx request).1
  dsimp
  omega

theorem limeGain (gain : Nat) :
    min gain 73 ≤ 73 ∧ (gain ≤ 73 → min gain 73 = gain) := by omega

/-- SDR++ menu entries between the two endpoints use a 1 or 2 MHz step. -/
def interior (high : Nat) (lime : Bool) :=
  if lime then (high - 2000000 + 999999) / 1000000
  else (high - 2000000 + 1999999) / 2000000

theorem manualFilter {high index : Nat} (lime : Bool)
    (positive : 0 < index) (valid : index ≤ interior high lime) (fits : high < 2^32) :
    let width := 2000000 + (index - 1) * (if lime then 1000000 else 2000000)
    2000000 ≤ width ∧ width < high ∧ width < 2^32 := by
  cases lime <;> simp [interior] at * <;> omega

theorem filterEndpoints {low high : Nat} (ordered : low ≤ high) (width : Nat) :
    let clamped := max low (min high width)
    low ≤ clamped ∧ clamped ≤ high ∧ (low ≤ width ∧ width ≤ high → clamped = width) := by
  dsimp
  omega

theorem autoFilter {rate low high : Nat} (ordered : low ≤ high) (lime : Bool)
    (fits : rate < 2^32) :
    let x := max rate 2000000
    let rounded := if lime then (x+999999)/1000000*1000000 else (x+1999999)/2000000*2000000
    let width := if rate ≤ low then low else min high rounded
    min rate high ≤ width ∧ width ≤ high ∧ rounded < 2^64 := by
  cases lime <;> simp <;> split <;> omega

def selected (nested : Option Nat) (fallback : Nat) := nested.getD fallback

theorem namedChannel (value first fallback : Nat) :
    selected (some value) first = selected (some value) fallback ∧
    selected (some value) first = value := by exact ⟨rfl, rfl⟩

theorem sddcClock (rate hz : Nat) (range : rate ≤ 32000000) (center : hz ≤ rate) :
    2 * rate < 2^32 ∧ hz < 2^31 ∧ hz ≤ (rate*2)/2 := by omega

theorem spyRateShift (d : Nat) (accepted : d ≤ min 31 d) : d < 32 ∧ d*3 ≤ 93 := by omega

theorem spyGain (requested limit : Nat) :
    let g := min requested limit
    g ≤ limit ∧ g + (limit - g) = limit ∧ (requested ≤ limit → g = requested) := by
  dsimp
  omega

def interval (base : Nat) (shift alt : Bool) :=
  if shift then 10 * max 1 base else if alt then max 1 (base / 10) else max 1 base

theorem stepBounds (base : Nat) (hb : base ≤ 1000000) (s a : Bool) :
    1 ≤ interval base s a ∧ interval base s a ≤ 10000000 := by
  cases s <;> cases a <;> simp [interval] <;> omega

theorem stepPriority (n : Nat) :
    interval n true true = interval n true false ∧ interval n false true ≤ interval n false false := by
  simp [interval]
  omega

theorem saturatingTuning (hz : Int) :
    0 ≤ max 0 (min hz (2^64 - 1)) ∧ max 0 (min hz (2^64 - 1)) < 2^64 := by omega

structure Rig where
  server : Bool
  client : Bool
  target : Nat

theorem independentStarts (r : Rig) (a b : Bool) :
    let s := {r with server := a}
    let t := {r with client := b}
    s.client = r.client ∧ t.server = r.server ∧
      {s with client := b} = {t with server := a} := by exact ⟨rfl,rfl,rfl⟩

theorem rigIndex {vfo channels : Nat} (valid : 1 ≤ vfo ∧ vfo ≤ channels) :
    vfo - 1 < channels := by omega

def replacement {α : Type} (active : List α) (candidate : Option (List α)) :=
  candidate.getD active

theorem failedPluginUpdate {α : Type} (old : List α) :
    replacement old none = old := rfl

theorem stopAllPlugins {α : Type} (old : List α) :
    replacement old (some []) = [] := rfl

theorem selectedOnly (stations : List Nat) (keep : Nat → Bool) (i : Nat) :
    i ∈ stations.filter keep ↔ i ∈ stations ∧ keep i = true := by simp

def admits (current received count : Nat) :=
  current = received ∧ 1 ≤ count ∧ count ≤ CAP

theorem staleReturn {now old n : Nat} (different : now ≠ old) : ¬ admits now old n := by
  intro h
  exact different h.1

theorem bridgeFrame {tag n i : Nat} (frame : admits tag tag n) (index : i < n) :
    8 + 8*i + 7 < 8 + 8*n ∧ 8 + 8*n < 2^31 := by
  unfold admits CAP at frame
  omega

theorem queueAfterDrop (size cap : Nat) : size - (size - cap) = min cap size := by omega

theorem differentialSymbol {j k : Nat} (sym : 0 < j ∧ j < 4) (bin : k < 1536) :
    (j-1)*3072 + 1536 + k < 9216 ∧
    j*(FFT+PREFIX) + 320 + FFT ≤ 4*(FFT+PREFIX) := by
  unfold FFT PREFIX
  omega

theorem ficLayout :
    21*4*24 + 3*4*23 + 12 = 2304 ∧ 3096 = (96*8+6)*4 ∧
    9216/2304*(96/32) = 12 := by decide

theorem viterbiTrace {state high : Nat} (s : state < 64) (h : high ≤ 1) :
    state/2 + high*32 < 64 ∧ state/2 + 32 < 64 := by omega

theorem rsIndex {i j : Nat} (iok : i < 255) :
    (j < 4 → i*4+j < 1020) ∧ (j < 5 → i*5+j < 1275) := by omega

theorem falconVideo {size i : Nat} (enough : 965 ≤ size) (byte : i < 940) :
    25+i < size ∧ 940 = 5*188 := by omega

theorem kgHeader : 108 = 2*(6*8+6) := by decide

theorem avhrrFrame {pixel band : Nat} (x : pixel < 2048) (y : band < 5) :
    (750-6 + 5*pixel + band)*10 + 9 < (11090-6)*10 := by omega

theorem vorCycle (samples : Nat) : samples % 1600 < 1600 ∧ 332 * 30 = 9960 := by omega

end Radio.Reception
