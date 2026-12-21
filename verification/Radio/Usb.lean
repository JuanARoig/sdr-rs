import Radio.Tables
namespace Radio.Usb
open Radio.Tables

/- JNI returns a nonnegative duplicated descriptor or a negative status. -/
inductive Reply where
  | granted (fd : Nat)
  | waiting
  | failed
  deriving DecidableEq

def decode (n : Int) : Reply :=
  if n ≥ 0 then .granted n.toNat else if n = -1 then .waiting else .failed

theorem grantedIff (raw : Int) (fd : Nat) :
    decode raw = .granted fd ↔ raw = (fd : Int) := by
  unfold decode
  split
  · simp only [Reply.granted.injEq]
    omega
  · split <;> simp <;> omega

theorem statusContract :
    decode USB_WAIT = .waiting ∧
    [USB_NO_HOST, USB_NO_DEVICE, USB_DENIED, USB_DETACHED, USB_OPEN_FAILED].map decode =
      List.replicate 5 .failed := by decide +kernel

structure Device where
  id : Nat
  vendor : Nat
  product : Nat
  deriving DecidableEq

def supported (d : Device) : Prop :=
  d.vendor = usbVendor ∧ d.product ∈ usbProducts

theorem matchesDriver (d : Device) :
    supported d ↔ d.vendor = 0x0bda ∧ (d.product = 0x2832 ∨ d.product = 0x2838) := by
  simp [supported, usbVendor, usbProducts]

/- Poll one selected target. Android supplies the current device, the OS
   permission and the result of duplicating the connection. A callback alone
   can end a wait but can never authorize a transfer. -/
def poll (pending current : Option Device) (permission answered : Bool)
    (duplicate : Option Nat) : Option Device × Reply :=
  match pending with
  | none => (none, .failed)
  | some d =>
    if current ≠ some d then (none, .failed)
    else if permission then
      match duplicate with
      | some fd => (none, .granted fd)
      | none => (none, .failed)
    else if answered then (none, .failed) else (pending, .waiting)

theorem transferIff (pending current : Option Device) (permission answered : Bool)
    (duplicate : Option Nat) (fd : Nat) :
    (poll pending current permission answered duplicate).2 = .granted fd ↔
    (∃ d, pending = some d ∧ current = some d) ∧
      permission = true ∧ duplicate = some fd := by
  cases pending with
  | none => simp [poll]
  | some d =>
    by_cases h : current = some d
    · cases permission <;> cases answered <;> cases duplicate <;> simp [poll, h, eq_comm]
    · simp [poll, h]

theorem noReplay {p c : Option Device} {authorized answered : Bool}
    {dup : Option Nat} {fd : Nat}
    (success : (poll p c authorized answered dup).2 = .granted fd)
    (now : Option Device) (granted callback : Bool) (next : Option Nat) :
    poll (poll p c authorized answered dup).1 now granted callback next = (none, .failed) := by
  obtain ⟨⟨d, rfl, rfl⟩, rfl, rfl⟩ := (transferIff ..).mp success
  simp [poll]

def timedPoll (seconds : Nat) (p c : Option Device) (grant answer : Bool)
    (dup : Option Nat) : Option Device × Reply :=
  if seconds ≥ 60 then (none, .failed) else poll p c grant answer dup

theorem expired {t : Nat} (late : 60 ≤ t) (p c : Option Device) (grant answer : Bool)
    (dup : Option Nat) : timedPoll t p c grant answer dup = (none, .failed) := by
  simp [timedPoll, late]

theorem cancelled (t : Nat) (c : Option Device) (grant answer : Bool) (dup : Option Nat) :
    timedPoll t none c grant answer dup = (none, .failed) := by
  simp [timedPoll, poll]

/- Model exact equality of the two overlapping slices in repeating_buffer.
   The predicate is about one read and this specific period only. -/
def repeated {α : Type} (sample : Nat → α) (n : Nat) : Prop :=
  n ≥ 2 * PERIOD ∧ ∀ i, i < n - PERIOD → sample (PERIOD + i) = sample i

theorem sliceBounds {i n : Nat} (enough : n ≥ 2 * PERIOD) (inside : i < n - PERIOD) :
    PERIOD ≤ n ∧ i < n ∧ PERIOD + i < n ∧ n - PERIOD + PERIOD = n := by
  omega

theorem rejectRepeated {α : Type} (sample : Nat → α) (n : Nat) (enough : 3760 ≤ n)
    (h : ∀ i, 1880 + i < n → sample (1880 + i) = sample i) : repeated sample n := by
  unfold repeated PERIOD
  exact ⟨by omega, fun i hi => h i (by omega)⟩

theorem passChanging {α : Type} (sample : Nat → α) {n i : Nat}
    (inside : 1880 + i < n) (change : sample (1880 + i) ≠ sample i) :
    ¬repeated sample n := by
  unfold repeated PERIOD
  exact fun h => change (h.2 i (by omega))

end Radio.Usb
