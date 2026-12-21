import Std
namespace Radio.Tuning

/- Model of select_frequency, with exact Int arithmetic. The selected VFO
   must exist. Center and rate come from unsigned Rust fields. -/
structure State where
  center : Int
  offset : Int
  deriving DecidableEq

/-- left and right include the occupied bandwidth and carrier guard, in Hz. -/
def select (s : State) (hz rate left right : Int) (can : Bool) : Bool × State :=
  let lo := left - rate/2
  let hi := rate/2 - right
  let diff := hz - s.center
  let offset := max lo (min 0 hi)
  let center := hz - offset
  if hi < lo then (false, s)
  else if lo ≤ diff ∧ diff ≤ hi then (true, ⟨s.center, diff⟩)
  else if can = true ∧ 0 ≤ center ∧ center < 2^64 then (true, ⟨center, offset⟩)
  else (false, s)

def displayed (s : State) := min (2^64-1) (max 0 (s.center + s.offset))

theorem intermediates (c hz : Int) (hc : 0 ≤ c ∧ c < 2^64)
    (hf : 0 ≤ hz ∧ hz < 2^64) :
    -(2^127) < hz-c ∧ hz-c < 2^127 ∧ (hz-c).natAbs < 2^127 := by omega

theorem selectSpec (s : State) (hz rate left right : Int) (can : Bool)
    (hf : 0 ≤ hz ∧ hz < 2^64) (hr : 0 ≤ rate ∧ rate < 2^32)
    (hl : 0 ≤ left) (hu : 0 ≤ right) :
    let ans := select s hz rate left right can
    (ans.1 = true → displayed ans.2 = hz ∧
      -(2^31) ≤ ans.2.offset ∧ ans.2.offset < 2^31 ∧
      -(rate/2) ≤ ans.2.offset - left ∧ ans.2.offset + right ≤ rate/2 ∧
      2 * ans.2.offset.natAbs ≤ rate.toNat ∧
      (ans.2.center = s.center ∨ (can = true ∧ 0 ≤ ans.2.center ∧ ans.2.center < 2^64))) ∧
    (ans.1 = false → ans.2 = s) := by
  simp only [select, displayed]
  split
  · simp
  · split
    · simp; omega
    · split
      · rename_i h
        simp [h.1]
        omega
      · simp

theorem fixedSource (s : State) (hz rate left right : Int) :
    (select s hz rate left right false).1 = true ↔
      left - rate/2 ≤ hz - s.center ∧ hz - s.center ≤ rate/2 - right := by
  simp only [select]
  split
  · simp; omega
  · split <;> simp_all

theorem wideChannelRejected (s : State) (hz rate left right : Int) (can : Bool)
    (h : rate < left + right) :
    select s hz rate left right can = (false,s) := by
  simp only [select]
  rw [if_pos (by omega)]

theorem requestedStation :
    select ⟨100000000, 0⟩ 99900000 1024000 90000 90000 true = (true, ⟨100000000, -100000⟩) := by
  decide +kernel

theorem wfmEdge :
    select ⟨100000000, 0⟩ 100500000 1024000 90000 90000 true = (true, ⟨100500000, 0⟩) ∧
    select ⟨100000000, 0⟩ 100500000 1024000 90000 90000 false = (false, ⟨100000000, 0⟩) := by
  decide +kernel

theorem usbEdge :
    select ⟨100000000, 0⟩ 100509151 1024000 0 2850 true = (true, ⟨100509151, 0⟩) := by
  decide +kernel

/- offset_control starts from the stored offset on each redraw. Only a
   distinct request from the user is restricted to the effective band. -/
def offsetControl (s : State) (requested : Int) (rate : Nat) : State :=
  let half : Int := ↑(rate / 2)
  if requested = s.offset then s
  else { s with offset := max (-half) (min requested half) }

theorem rateChangesKeepStation (s : State) (rates : List Nat) :
    let result := rates.foldl (fun t r => offsetControl t t.offset r) s
    result = s ∧ displayed result = displayed s := by
  induction rates with
  | nil => exact ⟨rfl, rfl⟩
  | cons r rs ih => simpa only [List.foldl_cons, offsetControl, if_true] using ih

theorem editedOffsetInCapture (s : State) (requested : Int) (rate : Nat)
    (changed : requested ≠ s.offset) :
    let next := offsetControl s requested rate
    next.center = s.center ∧ 2 * next.offset.natAbs ≤ rate ∧
    (2 * requested.natAbs ≤ rate → next.offset = requested) := by
  simp [offsetControl, changed]
  omega

theorem captureBoundary (offset : Int) (rate : Nat) :
    offset.natAbs ≤ rate / 2 ↔ - (rate : Int) ≤ 2*offset ∧ 2*offset ≤ rate := by
  omega

theorem pixelRateEdit :
    let station : State := ⟨99655000, 245000⟩
    let rates := [1024000, 2048000, 2048000 / 2, 2048000 / 8, 1024000]
    displayed (rates.foldl (fun t r => offsetControl t t.offset r) station) = 99900000 ∧
    station.offset.natAbs > (2048000 / 8) / 2 ∧
    station.offset.natAbs ≤ (2048000 / 2) / 2 := by decide +kernel

theorem boundedRead (limit samples cap n : Nat) (hl : limit < 2^64)
    (hs : samples < limit) (hc : 64 ≤ cap ∧ cap ≤ 32768)
    (hn : n ≤ min (limit - samples) cap) :
    0 < min (limit-samples) cap ∧ min (limit-samples) cap < 2^32 ∧
    n ≤ cap ∧ samples+n ≤ limit ∧ samples+n < 2^64 := by omega

theorem cliReceivers (extra : Nat) : (1 ≤ 1+extra ∧ 1+extra ≤ 8) ↔ extra ≤ 7 := by omega

def selected (n active : Nat) := 1 ≤ n ∧ n ≤ 8 ∧ active < n

theorem selectionChanges {n i : Nat} (ok : selected n i) :
    (n < 8 → selected (n+1) n) ∧
    (n > 1 → selected (n-1) (i-1)) ∧
    (∀ m, 1 ≤ m → m ≤ 8 → selected m (min i (m-1))) ∧ 0 < n := by
  unfold selected at *
  refine ⟨by omega, by omega, ?_, by omega⟩
  intro m a b
  omega

theorem pollingLimit {pending read drained : Nat} (hp : pending ≤ 1024)
    (hr : read ≤ 512) : pending + read ≤ 1536 ∧
    (¬ (pending + read - drained > 1024) → pending + read - drained ≤ 1024) := by omega

theorem mutePolicy (muted below enabled : Bool) (gain : Int)
    (h : muted = true ∨ enabled = true ∧ below = true) :
    (if muted || (enabled && below) then 0 else gain) = 0 := by
  rcases h with h|⟨h,k⟩ <;> simp_all

/- CLI config override, GUI first launch. Bool flags represent presence
   of a persistent config and of each configured external endpoint. -/
def autoStart (demo udpAudioEmpty udpIqEmpty tcpAudioEmpty tcpIqEmpty rigEmpty extrasIdle config audio : Bool) :=
  demo && udpAudioEmpty && udpIqEmpty && tcpAudioEmpty && tcpIqEmpty && rigEmpty && extrasIdle && (!config || !audio)

theorem noExternalAutostart (d a i ta ti r x c sound : Bool)
    (h : autoStart d a i ta ti r x c sound = true) :
    d = true ∧ a = true ∧ i = true ∧ ta = true ∧ ti = true ∧ r = true ∧ x = true ∧ (c = true → sound = false) := by
  simp [autoStart] at h
  grind

end Radio.Tuning
