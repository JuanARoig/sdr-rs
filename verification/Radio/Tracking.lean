import Std

namespace Radio.Tracking

/-- Sample time in milliseconds. Never substitute the last identity message for a fix. -/
def fresh (now stamp limit : Nat) := decide (stamp ≤ now ∧ now - stamp < limit)

def dot (now fix heard : Nat) :=
  fresh now heard 60000 && fresh now fix 30000

theorem identityCannotRefresh (now fix heard : Nat) (old : fix + 30000 ≤ now) :
    dot now fix heard = false := by
  simp [dot, fresh]
  omega

theorem projectionRequiresVelocity (now velocity : Nat) (h : fresh now velocity 10000) :
    velocity ≤ now ∧ now < velocity + 10000 := by
  simp [fresh] at h
  omega

theorem fadedBeforeRemoval (now fix heard : Nat) (visible : dot now fix heard)
    (faded : fresh now fix 12000 = false) :
    fix + 12000 ≤ now ∧ now < fix + 30000 := by
  simp [dot, fresh] at *
  omega

/-- Elapsed time in ms and distinct positions after the freshness and outlier checks. -/
def centerReady (now count : Nat) := decide (8000 ≤ now ∧ 3 ≤ count)

theorem sufficientTraffic (now count : Nat) (ready : centerReady now count) :
    now ≥ 8000 ∧ count ≥ 3 := by simpa [centerReady] using ready

theorem expiredFixCannotContribute (now fix : Nat) (old : fix + 12000 ≤ now) :
    fresh now fix 12000 = false := by simp [fresh]; omega

/-- Radial distances in thousandths of a nautical mile. -/
def nearCenter (distance radius : Nat) := decide (distance ≤ max 10000 (3 * radius))

theorem rejectIsolated (d r : Nat) (far : 10000 < d) (outside : 3*r < d) :
    nearCenter d r = false := by simp [nearCenter]; omega

theorem keepNearby (d r : Nat) (close : d ≤ 10000) :
    nearCenter d r := by simp [nearCenter]; omega

/-- Abstract position identifiers. Only a manual location enables receiver range. -/
def ringCenter (manual estimate first : Option Nat) := manual.or (estimate.or first)
def holdCenter (fixed candidate : Option Nat) := fixed.or candidate

theorem manualWins (p : Nat) (estimate first : Option Nat) :
    ringCenter (some p) estimate first = some p := by rfl

theorem stableEstimate (p : Nat) (candidate first : Option Nat) :
    ringCenter none (holdCenter (some p) candidate) first = some p := by rfl

theorem previewOnly (first : Option Nat) :
    ringCenter none none first = first := by rfl

/-- Predicted distance in sixtieths of a nautical mile, for whole knots. -/
def projected (knots minutes : Nat) := knots * min minutes 5

theorem boundedPrediction (knots minutes : Nat) :
    projected knots minutes ≤ knots * 5 := Nat.mul_le_mul_left _ (Nat.min_le_right _ _)

theorem noPrediction (knots : Nat) : projected knots 0 = 0 := by simp [projected]

/-- Both native map controls identify the setting even when its value is Off. -/
def dots : List Nat := [0, 4, 8, 12, 24]
def minutes : List Nat := [0, 1, 2, 3, 4, 5]

def historyTitle (n : Nat) :=
  "History dots (" ++ (if n = 0 then "Off" else toString n) ++ ")"

def predictionTitle (n : Nat) :=
  "Predicted track (" ++ (if n = 0 then "Off" else toString n ++ " min") ++ ")"

theorem uniqueMenuChoices :
    (dots.map historyTitle ++ minutes.map predictionTitle).Nodup := by decide

theorem menuBounds : (∀ n ∈ dots, n ≤ 24) ∧ (∀ n ∈ minutes, n ≤ 5) := by decide

/-- Strict gaps between a padded label and a track in integer screen units.
    Check the screen axes first, then the normal to the track. -/
def clearOfTrack (l t r b x y u v : Int) : Bool :=
  let nx := y - v
  let ny := u - x
  let k := nx*x + ny*y
  decide (max x u < l ∨ r < min x u ∨ max y v < t ∨ b < min y v ∨
          k < min (nx*l) (nx*r) + min (ny*t) (ny*b) ∨
          max (nx*l) (nx*r) + max (ny*t) (ny*b) < k)

private theorem scaledInterval (k l p r : Int) (lo : l ≤ p) (hi : p ≤ r) :
    min (k*l) (k*r) ≤ k*p ∧ k*p ≤ max (k*l) (k*r) := by
  by_cases pos : 0 ≤ k
  · have a := Int.mul_le_mul_of_nonneg_left lo pos
    have b := Int.mul_le_mul_of_nonneg_left hi pos
    omega
  · have neg : k ≤ 0 := by omega
    have a := Int.mul_le_mul_of_nonpos_left neg hi
    have b := Int.mul_le_mul_of_nonpos_left neg lo
    omega

/-- A point on the finite segment cannot lie in a label accepted by the test.
    Collinearity and both endpoint bounds also cover zero-length segments. -/
theorem acceptedLabelMissesSegment (l t r b x y u v px py : Int)
    (ok : clearOfTrack l t r b x y u v)
    (hx : min x u ≤ px ∧ px ≤ max x u) (hy : min y v ≤ py ∧ py ≤ max y v)
    (line : (y-v)*px + (u-x)*py = (y-v)*x + (u-x)*y) :
    ¬ (l ≤ px ∧ px ≤ r ∧ t ≤ py ∧ py ≤ b) := by
  rintro ⟨left, right, top, bottom⟩
  have h := scaledInterval (y-v) l px r left right
  have k := scaledInterval (u-x) t py b top bottom
  simp only [clearOfTrack, decide_eq_true_eq] at ok
  omega

def sector (deg : Nat) := ((deg % 360 + 22) / 45) % 8

theorem sectorBound (deg : Nat) : sector deg < 8 := Nat.mod_lt _ (by decide)

theorem wraps (deg : Nat) : sector (deg + 360) = sector deg := by
  unfold sector
  omega

def other (hz : Nat) : Nat :=
  if hz = 161975000 then 162025000 else if hz = 162025000 then 161975000 else 0

theorem dual (hz : Nat) (h : other hz ≠ 0) :
    other (other hz) = hz ∧ (other hz - hz) + (hz - other hz) = 50000 := by
  unfold other at h
  split at h
  · subst hz; decide
  · split at h
    · subst hz; decide
    · contradiction

def settled (n dwell elapsed : Nat) := n - (dwell / 4 - elapsed)

theorem noSettlingTime (n dwell elapsed : Nat) (h : elapsed + n ≤ dwell / 4) :
    settled n dwell elapsed = 0 := by unfold settled; omega

theorem occupancyBound (n dwell elapsed busy total : Nat) (h : busy ≤ total) :
    settled n dwell elapsed ≤ n ∧ busy + settled n dwell elapsed ≤ total + settled n dwell elapsed := by
  unfold settled
  omega

def area (sent wanted : Nat) :=
  decide (sent = 0 ∨ sent = wanted ∨ (sent / 1000 % 100 = wanted / 1000 % 100 ∧
    (sent % 1000 = 0 ∨ (sent % 1000 = wanted % 1000 ∧ (sent < 100000 ∨ wanted < 100000)))))

theorem exactArea (code : Nat) : area code code := by simp [area]
theorem nationwide (code : Nat) : area 0 code := by simp [area]

theorem otherState (s c : Nat) (localOnly : s ≠ 0) (diff : s / 1000 % 100 ≠ c / 1000 % 100) :
    area s c = false := by
  have ne : s ≠ c := by intro h; subst c; contradiction
  simp [area, localOnly, ne, diff]

/-- Bit-serial DCS check, least significant bit first. -/
def parity : Nat → Nat → Nat
  | 0, v => v
  | n+1, v => parity n (v / 2 ^^^ (if v % 2 = 1 then 0x63a else 0))

def word (code : Nat) :=
  let data := 2048 + code
  data + parity 12 data * 4096

theorem codeBits (code : Nat) (h : code < 512) : word code % 512 = code := by
  simp only [word]
  omega

theorem polarity (w : Nat) : (w ^^^ 0x7fffff) ^^^ 0x7fffff = w := by
  simp [Nat.xor_assoc]

def admit (ticks between first second : Nat) :=
  decide (368 ≤ ticks ∧ between ≤ 2 ∧ first ≤ 1 ∧ second ≤ 1)

theorem needTwoWords (ticks diff a b : Nat) (h : admit ticks diff a b) :
    2 * 23 * 8 ≤ ticks ∧ a + b ≤ 2 := by
  simp [admit] at h
  omega

/-- The rolling lists evict before inserting one more entry. -/
def pushSize (cap used : Nat) := min (used + 1) cap

theorem limits (tracks dots reports : Nat) :
    pushSize 128 tracks * pushSize 24 dots ≤ 3072 ∧ pushSize 2000 reports ≤ 2000 := by
  exact ⟨Nat.mul_le_mul (Nat.min_le_right _ 128) (Nat.min_le_right _ 24), Nat.min_le_right _ _⟩

end Radio.Tracking
