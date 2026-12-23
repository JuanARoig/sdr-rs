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
inductive NrPreset where
  | Custom | Voice | Narrow | NoaaApt | Broadcast
  deriving DecidableEq
def strength : NrPreset → Nat
  | .Custom => 0
  | .Voice => 65
  | .Narrow => 90
  | .NoaaApt => 50
  | .Broadcast => 40
inductive Encoding where
  | Cu8 | Cs8 | Cs16 | Cs32 | Cf32
  deriving DecidableEq
def width : Encoding → Nat
  | .Cu8 => 2
  | .Cs8 => 2
  | .Cs16 => 4
  | .Cs32 => 8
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
  | Demo | Wav | Raw | RtlTcp | Tcp | Udp | Sdrpp | Spyserver | Rtl | Soapy | Soundcard | Native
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
  | .Native => false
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
  | .Native => true
def ipadOffset : Nat := 245000
def ipadRate : Nat := 1024000
def ipadFFT : Nat := 1024
def planCount : Nat := 22
def stops : List Nat := [15,13,4,256,2,256,256,256,8,22,256,256,23,5]
def W : Nat := 4096
def H : Nat := 768
def AUDIO_RATE : Nat := 48000
def MIN_VFOS : Nat := 1
def ATV_WIDTH : Nat := 768
def PLUTO_SAMPLES : Nat := 8192
def MAX_INSTANCES : Nat := 32
def MAX_IQ_RATE : Nat := 64000000
def MAX_BANDWIDTH : Nat := 52000000
def MAX_FFT : Nat := 524288
def MAX_FPS : Nat := 240
def PLOT_POINTS : Nat := 384
def AUDIO_PRIME : Nat := 2400
def IQ_PRIME : Nat := 32768
def MAX_TEXT_BYTES : Nat := 256
def PANEL_ITEMS : Nat := 64
def ANY_TONE : Nat := 65535
def DESKTOP_MIB : Nat := 64
def MOBILE_MIB : Nat := 16
def LAYOUT_DEPTH : Nat := 12
def AVHRR_BANDS : Nat := 5
def SPLIT_MIN_PERCENT : Nat := 10
def SPLIT_MAX_PERCENT : Nat := 90
def VIEW_WIDTH : Nat := 2048
def VIEW_HEIGHT : Nat := 1536
def RDS_TIMEOUT : Nat := 95000
def GROUP_GUARD : Nat := 1600
def MAX_PACKET : Nat := 16777216
def MAX_ACTION : Nat := 65524
def MAX_CONTROLS : Nat := 1024
def TCP_QUEUE : Nat := 8
def PERIOD : Nat := 1880
def BLANK_LIMIT : Nat := 16
def IF_WEIGHT : Nat := 24
def DECIMATION : Nat := 40
def IF_HZ : Nat := 3570000
def XTAL_HZ : Nat := 28800000
def LO_SHIFT : Nat := 125000
def tones : List Nat := [670, 693, 719, 744, 770, 797, 825, 854, 885, 915, 948, 974, 1000, 1035, 1072, 1109, 1148, 1188, 1230, 1273, 1318, 1365, 1413, 1462, 1514, 1567, 1598, 1622, 1655, 1679, 1713, 1738, 1773, 1799, 1835, 1862, 1899, 1928, 1966, 1995, 2035, 2065, 2107, 2181, 2257, 2291, 2336, 2418, 2503, 2541]
def serverRates : List Nat := [1024000, 1200000, 1536000, 1792000, 1920000, 2048000, 2160000, 2400000, 2560000, 2880000]
def gainSteps : List Nat := [0, 23, 35, 58, 70, 93, 105, 128, 140, 163, 175, 198, 210, 233, 245, 268, 280, 303, 315, 338, 350, 373, 385, 408, 420, 443, 455, 478, 490, 513, 525]
def bookmarkModes : List Mode := [.NFM, .WFM, .AM, .DSB, .USB, .CW, .LSB, .RAW]
def vendorRates : List Nat := [1920000, 8000000, 16000000, 5000000, 2500000, 768000, 8000000, 2000000, 2000000, 2000000, 2000000, 2000000, 2000000, 2000000, 8000000, 2500000, 2000000, 1228800, 192000, 1000000, 500000, 25000000, 1024000, 8000000, 2500000, 2000000, 1228800, 2000000]
def driverNames : List String := ["spectran-rtsa", "sddc", "harogic", "kcsdr", "airspy", "airspyhf", "hackrf", "bladerf", "limesdr", "pluto-ip", "plutosdr", "usrp", "sdrplay", "sdrplay-module", "fobossdr", "hydrasdr", "rfnm", "rfspace", "hermes", "spectran", "perseus", "dlcr", "rtlsdr", "fobossdr-module", "hydrasdr-module", "rfnm-module", "rfspace-module", "custom-module"]
def rspBandwidths : List Nat := [200000, 300000, 600000, 1536000, 5000000, 6000000, 7000000, 8000000]
def CAP : Nat := 262144
def MAX_RETURNS : Nat := 33
def FFT : Nat := 2048
def PREFIX : Nat := 504
def SENSITIVE : Nat := 0
def LINEAR : Nat := 1
def MANUAL : Nat := 2
def plutoModes : List String := ["manual", "fast_attack", "slow_attack", "hybrid"]
def bladeModes : List Nat := [1, 2, 3, 4]
def lowIf : List (Nat × Nat × Nat × Nat) := [(2048, 1536, 8000000, 2000000), (2048, 5000, 8000000, 2000000), (1620, 1536, 6000000, 2000000), (450, 600, 2000000, 1000000), (450, 300, 2000000, 500000), (450, 200, 2000000, 500000)]
def byteKnobs : List (Nat × Nat × Nat × Nat) := [(1, 0, 3, 1), (0, 0, 5, 1), (0, 0, 3, 1), (16, 0, 40, 8), (20, 0, 62, 2), (0, 0, 2, 1), (10, 0, 21, 1), (0, 0, 15, 1), (0, 0, 15, 1), (0, 0, 15, 1), (0, 0, 8, 1), (0, 0, 27, 1), (40, 20, 59, 1), (0, 0, 1, 1), (0, 0, 2, 1), (1, 1, 3, 1), (0, 0, 31, 1), (0, 0, 30, 10), (0, 0, 1, 1), (0, 0, 31, 1), (0, 0, 31, 1), (0, 0, 31, 1)]
def pagerRates : List Nat := [512, 1200, 2400]
def meteorRates : List Nat := [72000, 80000]
def IDLE : Nat := 2055848343
def SYNC : Nat := 2094142936
def USB_WAIT : Int := -1
def USB_NO_HOST : Int := -2
def USB_NO_DEVICE : Int := -3
def USB_DENIED : Int := -4
def USB_DETACHED : Int := -5
def USB_OPEN_FAILED : Int := -6
def familyIds : List Nat := [1, 2, 3, 4]
def vendorUsb : List (Nat × Nat × Nat) := [(1, 0x1d50, 0x604b), (1, 0x1d50, 0x6089), (1, 0x1d50, 0xcc15), (2, 0x1d50, 0x60a1), (3, 0x03eb, 0x800c), (4, 0x38af, 0x0001)]
def waterfallW : Nat := 4096
def waterfallH : Nat := 768
def usbVendor : Nat := 0x0bda
def usbProducts : List Nat := [0x2832, 0x2838]
end Radio.Tables
