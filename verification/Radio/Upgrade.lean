import Radio.Clock
import Radio.Tables

namespace Radio.Upgrade
open Radio.Tables

/- USB routing uses the Java vendor/product table and Rust family IDs.
   The legacy HydraSDR ID is also an Airspy ID. The operator chooses the driver. -/
theorem driverIds : familyIds = [1,2,3,4] ∧ familyIds.Nodup ∧ 0 ∉ familyIds := by
  decide +kernel

theorem androidDevices : vendorUsb =
    [(1, 0x1d50, 0x604b), (1, 0x1d50, 0x6089), (1, 0x1d50, 0xcc15),
     (2, 0x1d50, 0x60a1), (3, 0x03eb, 0x800c), (4, 0x38af, 1)] := by
  decide +kernel

def accepts (family vid pid : Nat) : Prop :=
  (family,vid,pid) ∈ vendorUsb ∨ (family = 4 ∧ (2,vid,pid) ∈ vendorUsb) ∨
  (family = 0 ∧ vid = usbVendor ∧ pid ∈ usbProducts)

theorem knownFamily {f v p : Nat} (h : accepts f v p) : f = 0 ∨ f ∈ familyIds := by
  simp [accepts, vendorUsb, familyIds] at *
  rcases h with h | h | h
  · rcases h with h | h | h | h | h | h <;> simp [h.1]
  · simp [h.1]
  · simp [h.1]

theorem rtlIsSeparate {v p f : Nat} (rtl : accepts 0 v p) (other : accepts f v p) : f = 0 := by
  simp [accepts, vendorUsb, usbVendor] at rtl other
  simp [rtl.1] at other
  exact other.1

/- Metis has two 512-byte USB frames per datagram. Each 8-byte sample
   contains two signed 24-bit components followed by the microphone bytes. -/
theorem metisSample {frame i : Nat} (hf : frame < 2) (hi : i < 63) :
    let start := 8 + 512 * frame + 8 + 8 * i
    start + 5 < 1032 ∧ start + 7 < 8 + 512 * (frame+1) := by
  dsimp
  omega

theorem rfspacePair {size i : Nat} (h : 8 ≤ size) (hi : i < (size-4)/4) :
    4 + 4*i + 3 < size := by omega

theorem spectranChunk {n header i : Nat} (hn : n ≤ 16777216) (h : header < n)
    (hi : i < (n-header-1)/8) :
    header + 1 + i*8 + 7 < n ∧ n+2 < 2^32 := by omega

theorem perseusPair {bytes i : Nat} (hi : i < bytes/6) :
    i*6+2 < bytes ∧ i*6+5 < bytes := by omega

theorem callbackIndex {channel : Nat} (hc : channel < 8) :
    channel*8 + 7 < 64 ∧ channel*4 + 3 < 32 := by omega

theorem fobosBuffer {n : Nat} (h : n ≤ 16384) :
    2*n ≤ 32768 ∧ 8*n ≤ 131072 := by omega

/- An operator supplies the allowed source list. The remote action only
   supplies a numeric index while stopped. -/
def select {α : Type} (allowed : List α) (running : Bool) (index : Nat) : Option α :=
  if running then none else allowed[index]?

theorem authorized {α : Type} {allowed : List α} {running : Bool} {i : Nat} {c : α}
    (h : select allowed running i = some c) : running = false ∧ c ∈ allowed := by
  cases running
  · exact ⟨rfl,List.mem_of_getElem? h⟩
  · simp [select] at h

theorem canNeverSwitchLive {α : Type} (choices : List α) (i : Nat) :
    select choices true i = none := rfl

theorem packetWholeFrames {width cap used : Nat} (hw : 0 < width)
    (hc : width ≤ cap) (hp : cap ≤ 65507) (ha : width ∣ used) :
    let next := if used + width > cap then width else used + width
    next ≤ cap ∧ next ≤ 65507 ∧ width ∣ next := by
  dsimp
  split
  · exact ⟨hc, Nat.le_trans hc hp, Nat.dvd_refl width⟩
  · exact ⟨by omega, by omega, Nat.dvd_add ha (Nat.dvd_refl width)⟩

theorem audioCount {rate start n m carry : Nat}
    (run : Clock.Run 48000 rate start n m carry) :
    m = (start + n*rate) / 48000 ∧ carry = (start + n*rate) % 48000 :=
  Clock.driftFree run

theorem outputPerFrame {rate credit : Nat} (hr : rate ≤ 192000) (hc : credit < 48000) :
    (credit+rate)/48000 ≤ 4 ∧ credit+rate < 2^32 := by omega

theorem audioBlocks {rate start a b m n r t u v : Nat}
    (x : Clock.Run 48000 rate start a m r) (y : Clock.Run 48000 rate r b n t)
    (z : Clock.Run 48000 rate start (a+b) u v) :
    u = m+n ∧ v = t := Clock.splitInvariant x y z

def permitted (locked canMove inBand centerLocked : Bool) : Bool :=
  !locked && (inBand || (canMove && !centerLocked))

theorem rigFrequencyLock (canMove inBand c : Bool) :
    permitted true canMove inBand c = false := rfl

theorem rigCenterLock (canMove inBand : Bool) :
    permitted false canMove inBand true = inBand := by simp [permitted]

/- Profile snapshots store mode-dependent fields as a group. -/
def save {α : Type} (old : Mode → α) (key : Mode) (value : α) (m : Mode) :=
  if m = key then value else old m

theorem recalled {α : Type} (old : Mode → α) (a b : Mode) (x y : α) (h : a ≠ b) :
    save (save old a x) b y a = x := by simp [save,h]

theorem otherMode {α : Type} (old : Mode → α) (a b : Mode) (x : α) (h : b ≠ a) :
    save old a x b = old b := by simp [save,h]

theorem filterWidth (width limit : Nat) (h : 100 ≤ limit) :
    100 ≤ min (max 100 width) limit ∧ min (max 100 width) limit ≤ limit := by omega

theorem waterfallIndex {row col : Nat} (hr : row < waterfallH) (hc : col < waterfallW) :
    row * waterfallW + col < waterfallW * waterfallH ∧
    (row + waterfallH - 1) % waterfallH < waterfallH := by
  unfold waterfallH waterfallW at *
  omega

theorem waveformIndex {x y : Nat} (hx : x < 384) (hy : y < 128) :
    y*384+x < 49152 := by omega

theorem scatterIndex {x y : Nat} (hx : x < 160) (hy : y < 160) :
    y*160+x < 25600 := by omega

def quarter (p : Int × Int) : Int × Int := (-p.2,p.1)
theorem meteorCycle (p : Int × Int) :
    quarter (quarter (quarter (quarter p))) = p := by simp [quarter]

theorem m17Wrap : (0 + 32768 - (32767+1)) % 32768 = 0 := by decide +kernel

theorem m17Forward {prev n : Nat} (h : prev < n) (hn : n < 32768) :
    (n + 32768 - (prev+1)) % 32768 = n - prev - 1 := by omega

theorem instanceLimit {extra i : Nat} (h : extra ≤ 16) (hi : i < extra) :
    0 < i+1 ∧ i+1 ≤ 16 := by omega

theorem pluginComponents {pairs i : Nat} (hp : pairs ≤ 32768) (hi : i < pairs) :
    2*i+1 < pairs*2 ∧ (pairs*2)*4 < 2^32 := by omega

end Radio.Upgrade
