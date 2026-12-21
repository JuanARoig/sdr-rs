import Radio.Tables
import Radio.Clock

namespace Radio.Channels
open Radio.Tables

/- A route is configured by a one-based number. Removal is refused when
   the chosen VFO has a route. Other routes follow their original channels. -/
def valid (n r : Nat) : Prop := 1 ≤ r ∧ r ≤ n

theorem routeIndex {n r : Nat} (h : valid n r) :
    r - 1 < n ∧ r - 1 + 1 = r := by
  unfold valid at h
  omega

theorem extend {n r : Nat} (h : valid n r) : valid (n+1) r ∧ valid (n+1) (n+1) := by
  unfold valid at *
  omega

def shift (removed r : Nat) := if r > removed then r - 1 else r

theorem shiftedRoute {n r k : Nat} (h : valid n r) (del : valid n k)
    (survives : r ≠ k) : valid (n-1) (shift k r) := by
  unfold valid at *
  unfold shift
  split <;> omega

theorem noRouteCollision {i j k : Nat} (a : i ≠ k) (b : j ≠ k)
    (same : shift k i = shift k j) : i = j := by
  unfold shift at same
  split at same <;> split at same <;> omega

theorem selectedAfterRemoval {i n : Nat} (h : i < n) (keep : 1 < n) :
    i - 1 < n - 1 := by omega

theorem colorCount (stored channels : Nat) :
    min stored channels + (channels - min stored channels) = channels := by omega

theorem colorSlot (i : Nat) : i % 8 < 8 := by omega

/- A plugin sees the two samples of a stereo frame. Each stream's
   rational resampler retains its own remainder across input blocks. -/
theorem stereoOffset {frames i : Nat} (hi : i < frames) (size : frames ≤ (2^31-1)/8) :
    2*i+1 < 2*frames ∧ 4*(2*i+2) < 2^31 := by omega

theorem independentClocks {n ra rb a b m k ca cb : Nat}
    (x : Clock.Run 48000 ra a n m ca) (y : Clock.Run 48000 rb b n k cb) :
    m = (a + n * ra) / 48000 ∧ k = (b + n * rb) / 48000 :=
  ⟨(Clock.driftFree x).1, (Clock.driftFree y).1⟩

/- Extract the actual field! declarations, including bounds on narrowing
   to u8 and nonzero step sizes used by both GUI and remote actions. -/
def validKnob (v : Nat × Nat × Nat × Nat) : Bool :=
  let (initial, lo, hi, step) := v
  lo ≤ initial && initial ≤ hi && hi ≤ 255 && 0 < step &&
    (initial - lo) % step == 0 && (hi - lo) % step == 0

theorem knobTable : byteKnobs ≠ [] ∧ byteKnobs.all validKnob = true := by decide +kernel

theorem validSetting {lo hi step v : Nat} (bounds : lo ≤ v ∧ v ≤ hi)
    (width : hi ≤ 255) (aligned : (v - lo) % step = 0) :
    v < 256 ∧ ∃ n, v = lo + step * n := by
  obtain ⟨n,hn⟩ := Nat.dvd_of_mod_eq_zero aligned
  exact ⟨by omega,n,by omega⟩

theorem selectionRange {lo hi step i : Nat} (h : lo ≤ hi) (pos : 0 < step)
    (validIndex : i ≤ (hi - lo) / step) :
    lo ≤ lo + i * step ∧ lo + i * step ≤ hi ∧ (lo + i * step - lo) % step = 0 := by
  have bound := (Nat.le_div_iff_mul_le pos).mp validIndex
  refine ⟨by omega, by omega, ?_⟩
  rw [Nat.add_sub_cancel_left, Nat.mul_mod_left]

theorem biasExcludesHighZ {model : Nat} {bias highZ : Bool}
    (h : highZ = true → (model = 2 ∨ model = 3) ∧ bias = false)
    (on : bias = true) : highZ = false := by
  cases highZ
  · rfl
  · have := (h rfl).2
    simp [on] at this

theorem driverTable : driverNames.length = vendorRates.length ∧
    "pluto-ip" ∈ driverNames ∧ "harogic" ∈ driverNames ∧ "kcsdr" ∈ driverNames := by
  decide +kernel

/- Pluto sends bounded chunks of interleaved 16-bit I/Q. -/
theorem openSize : 4 * PLUTO_SAMPLES = 32768 := by decide +kernel

theorem refillProgress {used count : Nat} (within : used < 4 * PLUTO_SAMPLES)
    (positive : 0 < count) (fits : count ≤ 4 * PLUTO_SAMPLES - used)
    (start : used % 4 = 0) (whole : count % 4 = 0) :
    used + count ≤ 4 * PLUTO_SAMPLES ∧ (used + count) % 4 = 0 ∧
    4 * PLUTO_SAMPLES - (used + count) < 4 * PLUTO_SAMPLES - used := by omega

theorem plutoRead {pos wanted : Nat} (fits : pos ≤ 4 * PLUTO_SAMPLES)
    (aligned : pos % 4 = 0) :
    let n := min wanted ((4 * PLUTO_SAMPLES - pos) / 4)
    n ≤ wanted ∧ pos + 4 * n ≤ 4 * PLUTO_SAMPLES ∧ (pos + 4 * n) % 4 = 0 ∧
      (n < wanted → pos + 4 * n = 4 * PLUTO_SAMPLES) := by
  dsimp
  omega

theorem contextTerminator {n : Nat} (h : n ≤ 4194304) :
    n < n + 1 ∧ n + 1 < 2^32 := by omega

theorem adapterRead {wanted reported i : Nat} (h : reported ≤ min wanted (8192/2))
    (hi : i < reported) : i < wanted ∧ 2*i + 1 < 8192 := by omega

theorem htraPacket {remaining cap : Nat} (r : 0 < remaining)
    (size : remaining ≤ 4194304) (c : 0 < cap) :
    let n := min cap remaining
    remaining - n < remaining ∧ 2*n ≤ 8388608 ∧ n ≤ cap := by
  dsimp
  omega

/- Two consecutive equal fields interleave even and odd rows. -/
def row (line parity : Nat) : Nat := 2*line + parity

theorem wovenBounds {line parity height : Nat} (i : line < height) (p : parity < 2) :
    row line parity < 2*height ∧ row line parity % 2 = parity ∧
    row line parity / 2 = line := by unfold row; omega

theorem wovenDistinct {a b p q : Nat} (hp : p < 2) (hq : q < 2)
    (eq : row a p = row b q) : a = b ∧ p = q := by unfold row at eq; omega

theorem wovenComplete {r height : Nat} (h : r < 2*height) :
    r/2 < height ∧ row (r/2) (r%2) = r := by unfold row; omega

theorem wovenIndex {r x : Nat} (hr : r < 576) (hx : x < ATV_WIDTH) :
    r * ATV_WIDTH + x < 442368 := by
  unfold ATV_WIDTH at *
  omega

/- Integer phase ticks model nearest-reference wrapping in a full turn.
   This does not model floating-point roundoff or the PLL's convergence. -/
def wrap (ticks : Int) := (ticks + 180) % 360 - 180

theorem phaseInterval (ticks : Int) : -180 ≤ wrap ticks ∧ wrap ticks < 180 := by
  unfold wrap
  omega

theorem fullTurn (ticks : Int) : wrap (ticks + 360) = wrap ticks := by
  unfold wrap
  omega

/- A present but invalid canonical file propagates its error. Only absence
   permits the older filename to supply bookmark data. -/
def bookmarks {α : Type} (canonical : Option (Except String α))
    (legacy : Except String α) := canonical.getD legacy

theorem preferred {α : Type} (a b : Except String α) : bookmarks (some a) b = a := rfl
theorem fallback {α : Type} (b : Except String α) : bookmarks none b = b := rfl
theorem badFile {α : Type} (e : String) (b : Except String α) :
    bookmarks (some (.error e)) b = .error e := rfl

end Radio.Channels
