namespace Radio.Parity

/-- Slider numerators with a common positive denominator. The amplitude
    denominator is its square. This models the curve before dB conversion. -/
def amplitude (v scale : Nat) := min v scale * min v scale

theorem silent (s : Nat) : amplitude 0 s = 0 := by simp [amplitude]

theorem halfVolume : amplitude 50 100 * 4 = amplitude 100 100 := by decide

theorem bounded (v s : Nat) : amplitude v s ≤ s*s :=
  Nat.mul_le_mul (Nat.min_le_right _ _) (Nat.min_le_right _ _)

theorem increasing (a b s : Nat) (h : a ≤ b) : amplitude a s ≤ amplitude b s := by
  have step : min a s ≤ min b s := by omega
  exact Nat.mul_le_mul step step

def mutedSample (mute : Bool) (sample gain : Int) : Int :=
  if mute then 0 else sample * gain

theorem zeroRecording (x gain : Int) : mutedSample true x gain = 0 := rfl

/-- A route may inherit the global limit. Invalid explicit values are rejected. -/
def payload (fallback n : Nat) : Option Nat :=
  let size := if n = 0 then fallback else n
  if 8 ≤ size ∧ size ≤ 65507 then some size else none

theorem validPayload (fallback n size : Nat) (h : payload fallback n = some size) :
    8 ≤ size ∧ size ≤ 65507 := by
  simp only [payload] at h
  split at h <;> simp_all <;> omega

theorem independent (a b n : Nat) (h : n ≠ 0) :
    payload a n = payload b n := by simp [payload, h]

theorem frameFits (n width used : Nat) (w : 1 ≤ width ∧ width ≤ 8)
    (h : 8 ≤ n) :
    (if used + width > n then width else used + width) ≤ n := by
  split <;> omega

/-- A remote command owns only files that it successfully created. -/
inductive Event where
  | acquire (folder available opened : Bool)
  | loss | disconnect

def pass (owned : Bool) (event : Event) : Bool × Bool :=
  match event with
  | .acquire allowed free created =>
      (owned || (allowed && free && created), false)
  | .loss | .disconnect => (false, owned)

theorem noFolder (free created : Bool) :
    pass false (.acquire false free created) = (false, false) := rfl

theorem noTakeover (created : Bool) :
    pass false (.acquire true false created) = (false, false) := rfl

theorem noCloseUnowned (e : Event) : (pass false e).2 = false := by
  cases e <;> rfl

theorem passStops :
    pass (pass false (.acquire true true true)).1 .loss = (false,true) := rfl

theorem disconnectStops (active : Bool) :
    pass active .disconnect = (false,active) := rfl

def removeSlot (target deleted : Nat) : Option Nat :=
  if target = deleted then none else some (if target > deleted then target-1 else target)

theorem removeTarget (id : Nat) : removeSlot id id = none := by simp [removeSlot]

theorem preserveMain (deleted : Nat) (h : deleted > 0) :
    removeSlot 0 deleted = some 0 := by simp [removeSlot, Nat.ne_of_lt h]

theorem remainingIndex (n t d k : Nat) (ht : t ≤ n) (hd : 0 < d ∧ d ≤ n)
    (h : removeSlot t d = some k) : k < n := by
  unfold removeSlot at h
  split at h
  · contradiction
  · simp only [Option.some.injEq] at h
    split at h <;> omega

def pushCount (n cap : Nat) := (if n = cap then n-1 else n)+1

theorem boundedPush (n cap : Nat) (h : n ≤ cap) (p : 0 < cap) :
    pushCount n cap ≤ cap := by unfold pushCount; split <;> omega

theorem gpsHistory (n : Nat) (h : n ≤ 128) : pushCount n 128 ≤ 128 :=
  boundedPush n 128 h (by decide)

theorem falconSymbols (n : Nat) (h : n ≤ 256) : pushCount n 256 ≤ 256 :=
  boundedPush n 256 h (by decide)

theorem m17Window (n : Nat) (h : n ≤ 1920) : pushCount n 1920 ≤ 1920 :=
  boundedPush n 1920 h (by decide)

theorem m17Symbol (phase k : Nat) (hp : phase < 10) :
    phase + k * 10 < 1920 ↔ k < 192 := by omega

theorem pluginBounds (plugins sources : Nat) (hp : plugins ≤ 16) (hs : sources ≤ 1) :
    (plugins+sources)*8 ≤ 136 ∧ (plugins+sources)*16 ≤ 272 := by omega

theorem deliveryLimit (n : Nat) (h : n ≤ 17) : (n * 8) * (n-1) ≤ 2176 :=
  Nat.mul_le_mul (show n*8 ≤ 136 by omega) (show n-1 ≤ 16 by omega)

theorem rfnmRow (index size : Nat) (h : index < size) (hs : size ≤ 512) :
    100 * index + 99 < 51200 := by omega

theorem rfnmPort (slot channel path : Nat)
    (h : slot ≤ 1 ∧ channel < 8 ∧ path ≤ 8) :
    slot < 2 ∧ channel < 8 ∧ path < 9 := by omega

theorem htraSelection (port mode : Int) (h : -1 ≤ port ∧ port ≤ 5 ∧ -1 ≤ mode ∧ mode ≤ 3) :
    (port = -1 ∨ 0 ≤ port ∧ port < 6) ∧ (mode = -1 ∨ 0 ≤ mode ∧ mode < 4) := by omega

theorem speakerRate (r : Nat) (h : 8000 ≤ r ∧ r ≤ 384000) : r < 2^32 := by omega

end Radio.Parity
