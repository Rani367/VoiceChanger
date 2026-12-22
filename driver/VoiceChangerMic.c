// "Voice Changer Mic": a virtual microphone for macOS (AudioServerPlugIn).
//
// It publishes two devices that share one clock and one ring buffer:
//
//   Voice Changer Sink (hidden output) --ring--> Voice Changer Mic (visible input)
//
// The app plays converted speech into the sink; Discord, Zoom and others record the mic. No other
// connection between app and driver exists: no files, sockets, shared memory or settings.
//
// Rules for this file, because a crash here takes down sound for the whole Mac:
//  * the IO path never locks, allocates, logs or calls the system, and never indexes unmasked;
//  * every property answer goes through one function, so size and data cannot disagree;
//  * when nobody plays into the sink the mic is exactly silent.

#include <CoreAudio/AudioServerPlugIn.h>
#include <mach/mach_time.h>
#include <math.h>
#include <stdatomic.h>
#include <string.h>

// Other apps remember these. Never change them.
#define MIC_UID CFSTR("dev.voicechanger.audio.mic")
#define SINK_UID CFSTR("dev.voicechanger.audio.sink")
#define MODEL_UID CFSTR("dev.voicechanger.audio.model")

#define RATE 48000.0
#define CHANNELS 2u
// Ring length and distance of the clock's zero timestamps, in frames. At least 10923 by the header.
#define RING 16384u
#define CLOCK_DOMAIN 0x56434D43u // 'VCMC': any non-zero value shared by both devices

enum { kPlugIn = kAudioObjectPlugInObject, kMic = 2, kMicStream = 3, kSink = 4, kSinkStream = 5 };

typedef const AudioObjectPropertyAddress *Address;
typedef struct { float ch[CHANNELS]; } Frame;
_Static_assert(sizeof(Frame) == sizeof(uint64_t), "a frame must fit one atomic word");

static uint64_t gAnchor; // host time of sample 0
static double gTicksPerFrame;

// Sequence lock as in the app's ring: `reserve` rises before frames change, `end` after.
static _Atomic uint64_t gRing[RING];
static _Atomic int64_t gReserve, gEnd;
static _Atomic uint32_t gRunning[2]; // clients doing IO: mic, sink
static _Atomic uint32_t gReferences = 1;

static AudioServerPlugInDriverInterface gInterface;
static AudioServerPlugInDriverInterface *gInterfacePtr = &gInterface;
#define DRIVER ((AudioServerPlugInDriverRef)&gInterfacePtr)

static int IsDevice(AudioObjectID o) { return o == kMic || o == kSink; }

// ---- COM ----------------------------------------------------------------------------------------

static HRESULT QueryInterface(void *self, REFIID iid, LPVOID *out) {
  if (!out) return kAudioHardwareIllegalOperationError;
  *out = NULL;
  if (self != DRIVER) return kAudioHardwareBadObjectError;
  CFUUIDRef u = CFUUIDCreateFromUUIDBytes(NULL, iid);
  Boolean ok = u && (CFEqual(u, IUnknownUUID) || CFEqual(u, kAudioServerPlugInDriverInterfaceUUID));
  if (u) CFRelease(u);
  if (!ok) return E_NOINTERFACE;
  atomic_fetch_add(&gReferences, 1);
  *out = DRIVER;
  return S_OK;
}

static ULONG AddRef(void *self) { return self == DRIVER ? atomic_fetch_add(&gReferences, 1) + 1 : 0; }

static ULONG Release(void *self) {
  if (self != DRIVER) return 0;
  uint32_t n = atomic_load(&gReferences);
  while (n > 0 && !atomic_compare_exchange_weak(&gReferences, &n, n - 1)) {}
  return n > 0 ? n - 1 : 0; // everything is static: nothing to free
}

// ---- life cycle ---------------------------------------------------------------------------------

static OSStatus Initialize(AudioServerPlugInDriverRef self, AudioServerPlugInHostRef host) {
  (void)host; // needed only by drivers whose properties change
  if (self != DRIVER) return kAudioHardwareBadObjectError;
  struct mach_timebase_info tb;
  if (mach_timebase_info(&tb) != 0 || tb.numer == 0) return kAudioHardwareUnspecifiedError;
  gTicksPerFrame = 1e9 / RATE * tb.denom / tb.numer;
  // Set here and not in StartIO: a device without a running clock may count as not ready.
  gAnchor = mach_absolute_time();
  return 0;
}

static OSStatus CreateDevice(AudioServerPlugInDriverRef self, CFDictionaryRef d, const AudioServerPlugInClientInfo *c, AudioObjectID *o) {
  (void)self, (void)d, (void)c, (void)o;
  return kAudioHardwareUnsupportedOperationError;
}

static OSStatus DestroyDevice(AudioServerPlugInDriverRef self, AudioObjectID o) {
  (void)self, (void)o;
  return kAudioHardwareUnsupportedOperationError;
}

static OSStatus DeviceClient(AudioServerPlugInDriverRef self, AudioObjectID o, const AudioServerPlugInClientInfo *c) {
  (void)c;
  return self == DRIVER && IsDevice(o) ? 0 : kAudioHardwareBadObjectError;
}

static OSStatus ConfigurationChange(AudioServerPlugInDriverRef self, AudioObjectID o, UInt64 action, void *info) {
  (void)action, (void)info; // we never ask for one
  return self == DRIVER && IsDevice(o) ? 0 : kAudioHardwareBadObjectError;
}

// ---- properties ---------------------------------------------------------------------------------

// Where an answer goes. `out` NULL asks only for the size.
typedef struct { UInt32 capacity; UInt32 *size; void *out; } Reply;

static OSStatus Put(Reply r, const void *p, UInt32 n) {
  if (r.out) {
    if (r.capacity < n) return kAudioHardwareBadPropertySizeError;
    memcpy(r.out, p, n);
  }
  if (r.size) *r.size = n;
  return 0;
}
static OSStatus PutU32(Reply r, UInt32 v) { return Put(r, &v, sizeof v); }
static OSStatus PutString(Reply r, CFStringRef s) {
  OSStatus e = Put(r, &s, sizeof s);
  if (!e && r.out) CFRetain(s); // the caller releases it
  return e;
}
// A list may be cut to what the caller has room for.
static OSStatus PutList(Reply r, const void *p, UInt32 item, UInt32 count) {
  if (r.out && r.capacity / item < count) count = r.capacity / item;
  if (r.out && count) memcpy(r.out, p, (size_t)count * item);
  if (r.size) *r.size = count * item;
  return 0;
}

static AudioStreamBasicDescription Format(void) {
  return (AudioStreamBasicDescription){
      .mSampleRate = RATE,
      .mFormatID = kAudioFormatLinearPCM,
      .mFormatFlags = kAudioFormatFlagIsFloat | kAudioFormatFlagsNativeEndian | kAudioFormatFlagIsPacked,
      .mBytesPerPacket = sizeof(Frame),
      .mFramesPerPacket = 1,
      .mBytesPerFrame = sizeof(Frame),
      .mChannelsPerFrame = CHANNELS,
      .mBitsPerChannel = 32,
  };
}

// Does the qualifier of OwnedObjects (a list of classes, empty for all) include `cls`?
static int Wanted(AudioClassID cls, UInt32 qualifierSize, const void *qualifier) {
  UInt32 n = qualifier ? qualifierSize / sizeof(AudioClassID) : 0;
  if (n == 0) return 1;
  for (UInt32 i = 0; i < n; i++) {
    AudioClassID q;
    memcpy(&q, (const char *)qualifier + i * sizeof q, sizeof q);
    if (q == cls || q == kAudioObjectClassID) return 1;
  }
  return 0;
}

static OSStatus PlugInProperty(Address a, UInt32 qs, const void *q, Reply r) {
  static const AudioObjectID devices[] = {kMic, kSink};
  switch (a->mSelector) {
    case kAudioObjectPropertyBaseClass: return PutU32(r, kAudioObjectClassID);
    case kAudioObjectPropertyClass: return PutU32(r, kAudioPlugInClassID);
    case kAudioObjectPropertyOwner: return PutU32(r, kAudioObjectUnknown);
    case kAudioObjectPropertyManufacturer: return PutString(r, CFSTR("Voice Changer"));
    case kAudioObjectPropertyOwnedObjects: return PutList(r, devices, sizeof *devices, Wanted(kAudioDeviceClassID, qs, q) ? 2 : 0);
    case kAudioPlugInPropertyDeviceList: return PutList(r, devices, sizeof *devices, 2);
    case kAudioPlugInPropertyBoxList:
    case kAudioPlugInPropertyClockDeviceList: return PutList(r, NULL, sizeof(AudioObjectID), 0);
    case kAudioPlugInPropertyTranslateUIDToDevice: {
      CFStringRef u = NULL;
      if (q && qs == sizeof u) memcpy(&u, q, sizeof u);
      if (u && CFGetTypeID(u) != CFStringGetTypeID()) u = NULL;
      return PutU32(r, u && CFEqual(u, MIC_UID) ? kMic : u && CFEqual(u, SINK_UID) ? kSink : kAudioObjectUnknown);
    }
    case kAudioPlugInPropertyResourceBundle: return PutString(r, CFSTR(""));
    default: return kAudioHardwareUnknownPropertyError;
  }
}

static OSStatus DeviceProperty(AudioObjectID o, Address a, UInt32 qs, const void *q, Reply r) {
  const int mic = o == kMic;
  const AudioObjectPropertyScope own = mic ? kAudioObjectPropertyScopeInput : kAudioObjectPropertyScopeOutput;
  // The other direction has no streams, so apps never see phantom channels there.
  const int here = a->mScope == own || a->mScope == kAudioObjectPropertyScopeGlobal;
  const AudioObjectID stream = mic ? kMicStream : kSinkStream;
  static const AudioObjectID related[] = {kMic, kSink};
  switch (a->mSelector) {
    case kAudioObjectPropertyBaseClass: return PutU32(r, kAudioObjectClassID);
    case kAudioObjectPropertyClass: return PutU32(r, kAudioDeviceClassID);
    case kAudioObjectPropertyOwner: return PutU32(r, kPlugIn);
    case kAudioObjectPropertyName: return PutString(r, mic ? CFSTR("Voice Changer Mic") : CFSTR("Voice Changer Sink"));
    case kAudioObjectPropertyManufacturer: return PutString(r, CFSTR("Voice Changer"));
    case kAudioObjectPropertyOwnedObjects: return PutList(r, &stream, sizeof stream, here && Wanted(kAudioStreamClassID, qs, q));
    case kAudioDevicePropertyStreams: return PutList(r, &stream, sizeof stream, here);
    case kAudioObjectPropertyControlList: return PutList(r, NULL, sizeof(AudioObjectID), 0);
    case kAudioDevicePropertyDeviceUID: return PutString(r, mic ? MIC_UID : SINK_UID);
    case kAudioDevicePropertyModelUID: return PutString(r, MODEL_UID);
    case kAudioDevicePropertyTransportType: return PutU32(r, kAudioDeviceTransportTypeVirtual);
    case kAudioDevicePropertyRelatedDevices: return PutList(r, related, sizeof *related, 2);
    case kAudioDevicePropertyClockDomain: return PutU32(r, CLOCK_DOMAIN);
    case kAudioDevicePropertyDeviceIsAlive: return PutU32(r, 1);
    case kAudioDevicePropertyDeviceIsRunning: return PutU32(r, atomic_load(&gRunning[!mic]) > 0);
    // The mic may become the default input. The sink must never be picked for playback.
    case kAudioDevicePropertyDeviceCanBeDefaultDevice: return PutU32(r, mic && here);
    case kAudioDevicePropertyDeviceCanBeDefaultSystemDevice: return PutU32(r, 0);
    case kAudioDevicePropertyLatency:
    case kAudioDevicePropertySafetyOffset: return PutU32(r, 0);
    case kAudioDevicePropertyNominalSampleRate: return Put(r, &(Float64){RATE}, sizeof(Float64));
    case kAudioDevicePropertyAvailableNominalSampleRates: return PutList(r, &(AudioValueRange){RATE, RATE}, sizeof(AudioValueRange), 1);
    case kAudioDevicePropertyIsHidden: return PutU32(r, !mic);
    case kAudioDevicePropertyZeroTimeStampPeriod: return PutU32(r, RING);
    case kAudioDevicePropertyClockAlgorithm: return PutU32(r, kAudioDeviceClockAlgorithmRaw); // our stamps are exact
    case kAudioDevicePropertyClockIsStable: return PutU32(r, 1);
    case kAudioDevicePropertyPreferredChannelsForStereo: return Put(r, (UInt32[]){1, 2}, 2 * sizeof(UInt32));
    case kAudioDevicePropertyPreferredChannelLayout: {
      struct { AudioChannelLayoutTag tag; UInt32 bitmap, count; AudioChannelDescription ch[CHANNELS]; } l;
      memset(&l, 0, sizeof l);
      l.tag = kAudioChannelLayoutTag_UseChannelDescriptions;
      l.count = CHANNELS;
      l.ch[0].mChannelLabel = kAudioChannelLabel_Left;
      l.ch[1].mChannelLabel = kAudioChannelLabel_Right;
      return Put(r, &l, sizeof l);
    }
    default: return kAudioHardwareUnknownPropertyError;
  }
}

static OSStatus StreamProperty(AudioObjectID o, Address a, Reply r) {
  const int mic = o == kMicStream;
  const AudioStreamBasicDescription f = Format();
  switch (a->mSelector) {
    case kAudioObjectPropertyBaseClass: return PutU32(r, kAudioObjectClassID);
    case kAudioObjectPropertyClass: return PutU32(r, kAudioStreamClassID);
    case kAudioObjectPropertyOwner: return PutU32(r, mic ? kMic : kSink);
    case kAudioObjectPropertyOwnedObjects: return PutList(r, NULL, sizeof(AudioObjectID), 0);
    case kAudioObjectPropertyName: return PutString(r, mic ? CFSTR("Voice Changer Mic") : CFSTR("Voice Changer Sink"));
    case kAudioStreamPropertyIsActive: return PutU32(r, 1);
    case kAudioStreamPropertyDirection: return PutU32(r, mic); // 1 = input
    case kAudioStreamPropertyTerminalType: return PutU32(r, mic ? kAudioStreamTerminalTypeMicrophone : kAudioStreamTerminalTypeLine);
    case kAudioStreamPropertyStartingChannel: return PutU32(r, 1);
    case kAudioStreamPropertyLatency: return PutU32(r, 0);
    case kAudioStreamPropertyVirtualFormat:
    case kAudioStreamPropertyPhysicalFormat: return Put(r, &f, sizeof f);
    case kAudioStreamPropertyAvailableVirtualFormats:
    case kAudioStreamPropertyAvailablePhysicalFormats:
      return PutList(r, &(AudioStreamRangedDescription){f, {RATE, RATE}}, sizeof(AudioStreamRangedDescription), 1);
    default: return kAudioHardwareUnknownPropertyError;
  }
}

static OSStatus Property(AudioServerPlugInDriverRef self, AudioObjectID o, Address a, UInt32 qs, const void *q, Reply r) {
  if (self != DRIVER) return kAudioHardwareBadObjectError;
  if (!a) return kAudioHardwareIllegalOperationError;
  switch (o) {
    case kPlugIn: return PlugInProperty(a, qs, q, r);
    case kMic:
    case kSink: return DeviceProperty(o, a, qs, q, r);
    case kMicStream:
    case kSinkStream: return StreamProperty(o, a, r);
    default: return kAudioHardwareBadObjectError;
  }
}

static Boolean HasProperty(AudioServerPlugInDriverRef self, AudioObjectID o, pid_t pid, Address a) {
  (void)pid;
  return Property(self, o, a, 0, NULL, (Reply){0, NULL, NULL}) == 0;
}

static OSStatus GetPropertyDataSize(AudioServerPlugInDriverRef self, AudioObjectID o, pid_t pid, Address a, UInt32 qs, const void *q, UInt32 *size) {
  (void)pid;
  if (!size) return kAudioHardwareIllegalOperationError;
  return Property(self, o, a, qs, q, (Reply){0, size, NULL});
}

static OSStatus GetPropertyData(AudioServerPlugInDriverRef self, AudioObjectID o, pid_t pid, Address a, UInt32 qs, const void *q, UInt32 capacity, UInt32 *size, void *out) {
  (void)pid;
  if (!size || !out) return kAudioHardwareIllegalOperationError;
  return Property(self, o, a, qs, q, (Reply){capacity, size, out});
}

static int Settable(AudioObjectID o, Address a) {
  if (IsDevice(o)) return a->mSelector == kAudioDevicePropertyNominalSampleRate;
  if (o != kMicStream && o != kSinkStream) return 0;
  return a->mSelector == kAudioStreamPropertyVirtualFormat || a->mSelector == kAudioStreamPropertyPhysicalFormat || a->mSelector == kAudioStreamPropertyIsActive;
}

static OSStatus IsPropertySettable(AudioServerPlugInDriverRef self, AudioObjectID o, pid_t pid, Address a, Boolean *settable) {
  if (!settable) return kAudioHardwareIllegalOperationError;
  if (!HasProperty(self, o, pid, a)) return Property(self, o, a, 0, NULL, (Reply){0, NULL, NULL});
  *settable = Settable(o, a) != 0;
  return 0;
}

// There is one rate and one format: setting it again succeeds, anything else is refused.
static OSStatus SetPropertyData(AudioServerPlugInDriverRef self, AudioObjectID o, pid_t pid, Address a, UInt32 qs, const void *q, UInt32 size, const void *data) {
  (void)qs, (void)q;
  if (!HasProperty(self, o, pid, a)) return Property(self, o, a, 0, NULL, (Reply){0, NULL, NULL});
  if (!Settable(o, a)) return kAudioHardwareUnsupportedOperationError;
  if (!data) return kAudioHardwareIllegalOperationError;
  if (a->mSelector == kAudioDevicePropertyNominalSampleRate) {
    Float64 rate;
    if (size != sizeof rate) return kAudioHardwareBadPropertySizeError;
    memcpy(&rate, data, sizeof rate);
    return rate == RATE ? 0 : kAudioHardwareIllegalOperationError;
  }
  if (a->mSelector == kAudioStreamPropertyIsActive) return size == sizeof(UInt32) ? 0 : kAudioHardwareBadPropertySizeError;
  AudioStreamBasicDescription want, have = Format();
  if (size != sizeof want) return kAudioHardwareBadPropertySizeError;
  memcpy(&want, data, sizeof want);
  int same = want.mSampleRate == have.mSampleRate && want.mFormatID == have.mFormatID && want.mFormatFlags == have.mFormatFlags &&
             want.mBytesPerFrame == have.mBytesPerFrame && want.mChannelsPerFrame == have.mChannelsPerFrame && want.mBitsPerChannel == have.mBitsPerChannel;
  return same ? 0 : kAudioDeviceUnsupportedFormatError;
}

// ---- IO -----------------------------------------------------------------------------------------

static OSStatus StartIO(AudioServerPlugInDriverRef self, AudioObjectID o, UInt32 client) {
  (void)client;
  if (self != DRIVER || !IsDevice(o)) return kAudioHardwareBadObjectError;
  atomic_fetch_add(&gRunning[o == kSink], 1);
  return 0;
}

static OSStatus StopIO(AudioServerPlugInDriverRef self, AudioObjectID o, UInt32 client) {
  (void)client;
  if (self != DRIVER || !IsDevice(o)) return kAudioHardwareBadObjectError;
  uint32_t n = atomic_load(&gRunning[o == kSink]);
  while (n > 0 && !atomic_compare_exchange_weak(&gRunning[o == kSink], &n, n - 1)) {}
  return n > 0 ? 0 : kAudioHardwareNotRunningError;
}

// The clock is the Mac's own. Both devices get the same answer, so a frame written for sample time t
// is the frame read at sample time t.
static OSStatus GetZeroTimeStamp(AudioServerPlugInDriverRef self, AudioObjectID o, UInt32 client, Float64 *sample, UInt64 *host, UInt64 *seed) {
  (void)client;
  if (self != DRIVER || !IsDevice(o)) return kAudioHardwareBadObjectError;
  if (!sample || !host || !seed) return kAudioHardwareIllegalOperationError;
  const double period = gTicksPerFrame * RING;
  uint64_t n = (uint64_t)((double)(mach_absolute_time() - gAnchor) / period);
  *sample = (Float64)(n * RING);
  *host = gAnchor + (uint64_t)((double)n * period);
  *seed = 1;
  return 0;
}

static OSStatus WillDoIOOperation(AudioServerPlugInDriverRef self, AudioObjectID o, UInt32 client, UInt32 op, Boolean *will, Boolean *inPlace) {
  (void)client;
  if (self != DRIVER || !IsDevice(o)) return kAudioHardwareBadObjectError;
  if (will) *will = o == kMic ? op == kAudioServerPlugInIOOperationReadInput : op == kAudioServerPlugInIOOperationWriteMix;
  if (inPlace) *inPlace = true;
  return 0;
}

static OSStatus EdgeIOOperation(AudioServerPlugInDriverRef self, AudioObjectID o, UInt32 client, UInt32 op, UInt32 frames, const AudioServerPlugInIOCycleInfo *cycle) {
  (void)client, (void)op, (void)frames, (void)cycle;
  return self == DRIVER && IsDevice(o) ? 0 : kAudioHardwareBadObjectError;
}

// Sample time as an integer, or 0 for values no clock can reach (also rules out overflow).
static int ValidTime(Float64 t, int64_t *out) {
  if (!(fabs(t) < 0x1p52)) return 0;
  *out = llrint(t);
  return 1;
}

static void Store(int64_t t, uint64_t w) { atomic_store_explicit(&gRing[t & (RING - 1)], w, memory_order_relaxed); }

// Only the sink's IO thread gets here, so there is one writer.
static void WriteMix(int64_t t, UInt32 n, const Frame *in) {
  const int64_t ring = RING, stop = t + n;
  int64_t end = atomic_load_explicit(&gEnd, memory_order_relaxed);
  if (stop + ring <= end) {
    // Time went back by more than the ring holds. It never should; start over rather than stay
    // silent until time catches up.
    atomic_store_explicit(&gReserve, INT64_MAX, memory_order_relaxed);
    atomic_thread_fence(memory_order_release);
    for (int64_t k = 0; k < ring; k++) Store(k, 0);
    end = t;
  }
  const int64_t top = stop > end ? stop : end;
  atomic_store_explicit(&gReserve, top, memory_order_relaxed);
  atomic_thread_fence(memory_order_release);
  // Frames the sender skipped are silence, not whatever the ring held a third of a second ago.
  for (int64_t k = t - end > ring ? t - ring : end; k < t; k++) Store(k, 0);
  for (int64_t k = t > top - ring ? t : top - ring; k < stop; k++) {
    uint64_t w;
    memcpy(&w, &in[k - t], sizeof w);
    Store(k, w);
  }
  atomic_store_explicit(&gEnd, top, memory_order_release);
}

static void ReadInput(int64_t t, UInt32 n, Frame *out) {
  const int64_t end = atomic_load_explicit(&gEnd, memory_order_acquire);
  for (UInt32 i = 0; i < n; i++) {
    const int64_t k = t + i;
    uint64_t w = k < end ? atomic_load_explicit(&gRing[k & (RING - 1)], memory_order_relaxed) : 0;
    memcpy(&out[i], &w, sizeof w);
  }
  // Frames too old for the ring, or overwritten while we copied, become silence.
  atomic_thread_fence(memory_order_acquire);
  const int64_t lost = atomic_load_explicit(&gReserve, memory_order_relaxed) - (int64_t)RING - t;
  if (lost > 0) memset(out, 0, (size_t)(lost < n ? lost : n) * sizeof *out);
}

static OSStatus DoIOOperation(AudioServerPlugInDriverRef self, AudioObjectID o, AudioObjectID stream, UInt32 client, UInt32 op, UInt32 frames,
                              const AudioServerPlugInIOCycleInfo *cycle, void *buffer, void *second) {
  (void)client, (void)second;
  if (self != DRIVER || !((o == kMic && stream == kMicStream) || (o == kSink && stream == kSinkStream))) return kAudioHardwareBadObjectError;
  if (!cycle || !buffer) return kAudioHardwareIllegalOperationError;
  int64_t t;
  if (o == kSink && op == kAudioServerPlugInIOOperationWriteMix) {
    if (ValidTime(cycle->mOutputTime.mSampleTime, &t)) WriteMix(t, frames, buffer);
  } else if (o == kMic && op == kAudioServerPlugInIOOperationReadInput) {
    if (ValidTime(cycle->mInputTime.mSampleTime, &t)) ReadInput(t, frames, buffer);
    else memset(buffer, 0, (size_t)frames * sizeof(Frame));
  }
  return 0;
}

static AudioServerPlugInDriverInterface gInterface = {
    ._reserved = NULL,
    .QueryInterface = QueryInterface,
    .AddRef = AddRef,
    .Release = Release,
    .Initialize = Initialize,
    .CreateDevice = CreateDevice,
    .DestroyDevice = DestroyDevice,
    .AddDeviceClient = DeviceClient,
    .RemoveDeviceClient = DeviceClient,
    .PerformDeviceConfigurationChange = ConfigurationChange,
    .AbortDeviceConfigurationChange = ConfigurationChange,
    .HasProperty = HasProperty,
    .IsPropertySettable = IsPropertySettable,
    .GetPropertyDataSize = GetPropertyDataSize,
    .GetPropertyData = GetPropertyData,
    .SetPropertyData = SetPropertyData,
    .StartIO = StartIO,
    .StopIO = StopIO,
    .GetZeroTimeStamp = GetZeroTimeStamp,
    .WillDoIOOperation = WillDoIOOperation,
    .BeginIOOperation = EdgeIOOperation,
    .DoIOOperation = DoIOOperation,
    .EndIOOperation = EdgeIOOperation,
};

// Named in Info.plist under CFPlugInFactories. The only exported symbol.
__attribute__((visibility("default"))) void *VoiceChangerMic_Create(CFAllocatorRef allocator, CFUUIDRef type) {
  (void)allocator;
  return type && CFEqual(type, kAudioServerPlugInTypeUUID) ? (void *)DRIVER : NULL;
}
