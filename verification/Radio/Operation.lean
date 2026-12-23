import Radio.Tables
import Radio.Tuning

namespace Radio.Operation
open Radio.Tables Radio.Tuning

/-- Occupied radii measured from the dial. Include carrier guard for SSB. -/
def radii (m : Mode) (bw : Nat) : Nat × Nat :=
  match m with
  | .USB => (0, bw + 150)
  | .LSB => (bw + 150, 0)
  | _ => ((bw+1)/2, (bw+1)/2)

theorem coversBandwidth (m : Mode) (bw : Nat) :
    let edges := radii m bw
    bw ≤ edges.1 + edges.2 ∧ edges.1 + edges.2 ≤ bw + 150 := by
  cases m <;> simp [radii] <;> omega

theorem exactUsbGuard (bw : Nat) :
    radii .USB bw = (0, bw+150) ∧ radii .LSB bw = (bw+150, 0) := by
  simp [radii]

theorem fullChannel (s : State) (hz rate : Int) (m : Mode) (bw : Nat) (can : Bool)
    (hf : 0 ≤ hz ∧ hz < 2^64) (hr : 0 ≤ rate ∧ rate < 2^32) :
    let e := radii m bw
    let ans := select s hz rate e.1 e.2 can
    ans.1 = true → displayed ans.2 = hz ∧
      -(rate/2) ≤ ans.2.offset - (e.1 : Int) ∧ ans.2.offset + (e.2 : Int) ≤ rate/2 := by
  intro e ans h
  have ok := (selectSpec s hz rate e.1 e.2 can hf hr (by omega) (by omega)).1 h
  exact ⟨ok.1,ok.2.2.2.1,ok.2.2.2.2.1⟩

theorem pixelStationFits :
    let radiiFM := radii .WFM (bandwidth .WFM)
    select ⟨99655000,245000⟩ 99900000 1024000 radiiFM.1 radiiFM.2 false =
      (true,⟨99655000,245000⟩) := by decide +kernel

theorem nextVfo (n i : Nat) (h : i < n) :
    (i+1) % n < n ∧ (i+n-1) % n < n := by
  exact ⟨Nat.mod_lt _ (by omega), Nat.mod_lt _ (by omega)⟩

theorem pageWrap (n : Nat) (h : 0 < n) :
    (n-1+1) % n = 0 ∧ (0+n-1) % n = n-1 := by
  rw [Nat.sub_add_cancel h, Nat.mod_self, Nat.zero_add, Nat.mod_eq_of_lt (by omega)]
  simp

theorem panWithinCapture (half view requested : Int)
    (h : 0 ≤ view ∧ view ≤ half) :
    let mid := max (view-half) (min (half-view) requested)
    (-half) ≤ mid - view ∧ mid + view ≤ half := by omega

def digit (hz place value : Nat) :=
  min 100000000000 (hz - hz / place % 10 * place + value * place)

theorem dialLimit (hz place value : Nat) : digit hz place value ≤ 100000000000 := by
  unfold digit
  omega

theorem digitExample : digit 99900000 100000 1 = 99100000 := by decide +kernel

theorem clearSuffix (hz unit : Nat) (h : 0 < unit) :
    hz / (unit * 10) * (unit * 10) ≤ hz ∧
    hz < hz / (unit * 10) * (unit * 10) + unit * 10 := by
  have hi := Nat.mod_lt hz (show 0 < unit * 10 by omega)
  have eq := Nat.mod_add_div hz (unit * 10)
  rw [Nat.mul_comm (unit * 10)] at eq
  omega

/-- The FM alias applies to selected and inactive mode settings. -/
def fm (saved fallback : Option Nat) := saved.orElse (fun _ => fallback)
theorem savedFm (v : Nat) (fallback : Option Nat) :
    fm (some v) fallback = some v := by rfl
theorem oldFm (fallback : Option Nat) : fm none fallback = fallback := by rfl

def sampleBits : Nat → Option (Nat × Bool)
  | 0 => some (8, false)
  | 1 => some (16, false)
  | 2 => some (32, false)
  | 3 => some (32, true)
  | _ => none
theorem floatRecorder (code : Nat) : sampleBits code = some (32,true) ↔ code = 3 := by
  unfold sampleBits
  split <;> simp_all <;> omega

theorem stereoInputRange (lo hi rate : Nat)
    (h : max 8000 lo ≤ rate ∧ rate ≤ min 64000000 hi) :
    8000 ≤ rate ∧ rate ≤ 64000000 ∧ lo ≤ rate ∧ rate ≤ hi := by omega

theorem discoveryIndex (count i : Nat) (h : count ≤ 16) (v : i < count) :
    i < 16 := by omega

theorem liveAppend (n : Nat) (room : n < MAX_INSTANCES) : n+1 ≤ MAX_INSTANCES := by omega

theorem liveRemove (n reserved i j : Nat) (valid : 1 ≤ i ∧ i ≤ n)
    (later : i < j ∧ j ≤ n) (lock : reserved < i) :
    reserved < j-1 ∧ j-1 ≤ n-1 ∧ reserved ≤ n-1 := by omega

/-- Recorder 0 is the main recorder. Extra recorder slots start at 1. -/
def remap (reserved removed : Nat) : Nat :=
  if reserved = removed then 0 else if removed < reserved then reserved - 1 else reserved

theorem remapBound (n reserved removed : Nat) (hr : reserved ≤ n)
    (h : 1 ≤ removed ∧ removed ≤ n) :
    remap reserved removed ≤ n - 1 ∧
    (remap reserved removed = 0 ↔ reserved = 0 ∨ reserved = removed) := by
  unfold remap
  split <;> simp_all <;> split <;> omega

theorem remapEarlierOnce (reserved removed : Nat) (h : removed < reserved) :
    remap reserved removed + 1 = reserved := by
  simp only [remap, if_neg (Nat.ne_of_gt h), if_pos h]
  omega

theorem liveKeepsTarget (reserved removed : Nat) (h : removed > reserved) :
    remap reserved removed = reserved := by
  simp [remap, Nat.ne_of_lt h, Nat.not_lt_of_ge (Nat.le_of_lt h)]

/-- A stream runs on the iteration with index vfo.saturating_sub(1).
    VFO 0 denotes full-band I/Q, VFOs 1 and up denote individual channels. -/
def sendsOn (channels route index : Nat) : Prop :=
  index < channels ∧ index = route - 1

theorem fullBandOnce (channels : Nat) (positive : 0 < channels) :
    ∀ i, sendsOn channels 0 i ↔ i = 0 := by
  intro i
  unfold sendsOn
  omega

theorem perChannelOnce (channels route : Nat) (h : 1 ≤ route ∧ route ≤ channels) :
    ∀ i, sendsOn channels route i ↔ i + 1 = route := by
  intro i
  unfold sendsOn
  omega

theorem audioReturnSlot (n id : Nat) (h : 1 ≤ id ∧ id ≤ n) :
    id - 1 < n ∧ id ≠ 0 := by omega

theorem uniqueAudioRoute (a b : Nat) (ha : 0 < a) (hb : 0 < b) (hne : a ≠ b) :
    a-1 ≠ b-1 := by omega

theorem bridgeCapacity (n : Nat) (h : n < MAX_RETURNS) :
    n+1 ≤ 33 := by unfold MAX_RETURNS at h; omega

theorem videoRange (n : Nat) (h : 965 ≤ n) :
    25 + 5*188 ≤ n ∧ 965 - 25 = 940 := by omega

theorem gpsPayload (n : Nat) (h : 27 ≤ n) :
    25 ≤ n-2 ∧ 25 + min 512 (n-2-25) ≤ n-2 := by omega

theorem recentMessages (n : Nat) (h : n ≤ 8) :
    (if n = 8 then n-1 else n) + 1 ≤ 8 := by split <;> omega

end Radio.Operation
