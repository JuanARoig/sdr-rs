import Radio.Clock

namespace Radio.Playback

/-- Frame counts for one callback with a fixed supply. A concurrent producer
    may provide more frames during a callback than this snapshot models. -/
def played (waiting draining : Bool) (reserve queued requested : Nat) : Nat :=
  if waiting && !draining && decide (queued < reserve) then 0
  else min queued requested

theorem capacity (rate : Nat) (lo : 4 ≤ rate) (hi : rate ≤ 4294919296) :
    let reserve := rate / 4
    0 < reserve ∧ reserve < 2 * reserve ∧ 2 * reserve < 2^32 := by
  dsimp
  omega

theorem retain {reserve queued : Nat} (h : queued < reserve) (requested : Nat) :
    played true false reserve queued requested = 0 := by
  simp [played, h]

theorem enough {reserve queued requested : Nat} (w d : Bool)
    (ready : reserve ≤ queued) (h : requested ≤ queued) :
    played w d reserve queued requested = requested := by
  simp [played, Nat.not_lt.mpr ready, Nat.min_eq_right h]

theorem shortDrain (w : Bool) (reserve : Nat) {queued requested : Nat}
    (h : queued ≤ requested) : played w true reserve queued requested = queued := by
  simp [played, Nat.min_eq_left h]

theorem accounting (w d : Bool) (reserve queued requested : Nat) :
    let n := played w d reserve queued requested
    n + (queued - n) = queued ∧ n + (requested - n) = requested := by
  unfold played
  split <;> omega

/-- Treat the rounded feedback signal as an arbitrary integer. Even a bad
    estimate is bounded before it is added to the nominal device rate. -/
def step (rate : Nat) (correction : Int) : Nat :=
  let limit : Int := ↑(rate / 100)
  min 4294919296 ((rate : Int) + max (-limit) (min limit correction)).toNat

theorem stepBounds {rate : Nat} (lo : 4 ≤ rate) (hi : rate ≤ 4294919296)
    (c : Int) :
    0 < step rate c ∧ rate - rate / 100 ≤ step rate c ∧
    step rate c ≤ rate + rate / 100 ∧ step rate c ≤ 4294919296 := by
  dsimp [step]
  omega

theorem additionFits {rate phase : Nat} (lo : 4 ≤ rate) (hi : rate ≤ 4294919296)
    (h : phase < 48000) (c : Int) : phase + step rate c < 2^32 :=
  Clock.speakerFits h (stepBounds lo hi c).2.2.2

/-- Each call to Speaker.write picks one step for its whole block. Track
    the sum of block lengths times steps, enqueue attempts and final phase. -/
inductive Blocks (start : Nat) : Nat → Nat → Nat → Prop
  | init (h : start < 48000) : Blocks start 0 0 start
  | push {credit count phase rate len n rest}
      (prev : Blocks start credit count phase)
      (block : Clock.Run 48000 rate phase len n rest) :
      Blocks start (credit + len * rate) (count + n) rest

theorem conservation {start credit count phase : Nat}
    (run : Blocks start credit count phase) :
    phase < 48000 ∧ start + credit = 48000 * count + phase := by
  induction run with
  | init h => exact ⟨h, by simp⟩
  | push _ block ih =>
    have eq := Clock.runInvariant block
    omega

theorem exactCount {start credit count phase : Nat}
    (run : Blocks start credit count phase) :
    (start + credit) / 48000 = count ∧ (start + credit) % 48000 = phase := by
  have h := conservation run
  omega

end Radio.Playback
