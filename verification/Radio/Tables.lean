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
end Radio.Tables
