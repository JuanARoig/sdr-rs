import Std
namespace Radio.Tables
inductive Mode where
  | NFM | WFM | AM | USB | LSB | DSB | CW | RAW
  deriving DecidableEq
def bandwidth : Mode → Nat
  | .NFM => 12500
  | .WFM => 180000
  | .AM => 10000
  | .USB => 2700
  | .LSB => 2700
  | .DSB => 5400
  | .CW => 500
  | .RAW => 40000
inductive Encoding where
  | Cu8 | Cs8 | Cs16 | Cf32
  deriving DecidableEq
def width : Encoding → Nat
  | .Cu8 => 2
  | .Cs8 => 2
  | .Cs16 => 4
  | .Cf32 => 8
inductive WavEncoding where
  | Pcm8 | Pcm16 | Pcm24 | Pcm32 | Float32
  deriving DecidableEq
def bits : WavEncoding → Nat
  | .Pcm8 => 8
  | .Pcm16 => 16
  | .Pcm24 => 24
  | .Pcm32 => 32
  | .Float32 => 32
inductive Input where
  | Demo | Wav | Raw | RtlTcp | Tcp | Udp | Sdrpp | Spyserver | Rtl | Soapy | Soundcard
  deriving DecidableEq
def paced : Input → Bool
  | .Demo => true
  | .Wav => true
  | .Raw => true
  | .RtlTcp => false
  | .Tcp => false
  | .Udp => false
  | .Sdrpp => false
  | .Spyserver => false
  | .Rtl => false
  | .Soapy => false
  | .Soundcard => false
def tunable : Input → Bool
  | .Demo => false
  | .Wav => false
  | .Raw => false
  | .RtlTcp => true
  | .Tcp => false
  | .Udp => false
  | .Sdrpp => true
  | .Spyserver => true
  | .Rtl => true
  | .Soapy => true
  | .Soundcard => false
def planCount : Nat := 22
def stops : List Nat := [15,13,4,256,2,256,256,256,8,22,256,256,23,5]
def W : Nat := 1536
def H : Nat := 384
def AUDIO_RATE : Nat := 48000
def MAX_VFOS : Nat := 8
def PERIOD : Nat := 1880
def BLANK_LIMIT : Nat := 16
def IF_WEIGHT : Nat := 24
def DECIMATION : Nat := 40
def IF_HZ : Nat := 3570000
def XTAL_HZ : Nat := 28800000
def LO_SHIFT : Nat := 125000
def tones : List Nat := [670, 693, 719, 744, 770, 797, 825, 854, 885, 915, 948, 974, 1000, 1035, 1072, 1109, 1148, 1188, 1230, 1273, 1318, 1365, 1413, 1462, 1514, 1567, 1598, 1622, 1655, 1679, 1713, 1738, 1773, 1799, 1835, 1862, 1899, 1928, 1966, 1995, 2035, 2065, 2107, 2181, 2257, 2291, 2336, 2418, 2503, 2541]
def USB_WAIT : Int := -1
def USB_NO_HOST : Int := -2
def USB_NO_DEVICE : Int := -3
def USB_DENIED : Int := -4
def USB_DETACHED : Int := -5
def USB_OPEN_FAILED : Int := -6
def usbVendor : Nat := 0x0bda
def usbProducts : List Nat := [0x2832, 0x2838]
end Radio.Tables
