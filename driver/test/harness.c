// Loads the driver bundle the way coreaudiod's host does and tries to break it.
//
//   harness BUNDLE [scale]     scale multiplies the amount of fuzzing and stress (default 1)
//
// Runs entirely in this process: nothing is installed and no sound is made.

#include <CoreAudio/AudioServerPlugIn.h>
#include <Security/Security.h>
#include <mach/mach_time.h>
#include <mach/thread_policy.h>
#include <mach/mach_init.h>
#include <mach/thread_act.h>
#include <math.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>

enum { kPlugIn = 1, kMic = 2, kMicStream = 3, kSink = 4, kSinkStream = 5, RING = 16384 };
#define G kAudioObjectPropertyScopeGlobal
#define I kAudioObjectPropertyScopeInput
#define O kAudioObjectPropertyScopeOutput

static AudioServerPlugInDriverRef d;
static atomic_long gChecks, gFailures;

#define CHECK(cond, ...)                                           \
  do {                                                             \
    atomic_fetch_add_explicit(&gChecks, 1, memory_order_relaxed);  \
    if (!(cond) && atomic_fetch_add(&gFailures, 1) < 30) {         \
      printf("FAIL line %d: %s: ", __LINE__, #cond);               \
      printf(__VA_ARGS__);                                         \
      printf("\n");                                                \
    }                                                              \
  } while (0)

static const char *Code(UInt32 c) {
  static _Thread_local char b[4][5];
  static _Thread_local int i;
  char *s = b[i = (i + 1) & 3];
  for (int k = 0; k < 4; k++) s[k] = (char)(c >> (24 - 8 * k));
  s[4] = 0;
  return s;
}

static uint64_t Random(uint64_t *s) { // xorshift64*
  *s ^= *s >> 12, *s ^= *s << 25, *s ^= *s >> 27;
  return *s * 0x2545F4914F6CDD1DULL;
}

// ---- a buffer that ends exactly at an unmapped page -----------------------------------------------

typedef struct { char *base, *end; size_t page; } Guarded;
static Guarded GuardedNew(void) {
  size_t p = (size_t)getpagesize();
  char *m = mmap(NULL, 2 * p, PROT_READ | PROT_WRITE, MAP_ANON | MAP_PRIVATE, -1, 0);
  if (m == MAP_FAILED || mprotect(m + p, p, PROT_NONE)) abort();
  return (Guarded){m, m + p, p};
}

// ---- host side of the interface -------------------------------------------------------------------

static OSStatus HostChanged(AudioServerPlugInHostRef h, AudioObjectID o, UInt32 n, const AudioObjectPropertyAddress *a) { (void)h, (void)o, (void)n, (void)a; return 0; }
static OSStatus HostCopy(AudioServerPlugInHostRef h, CFStringRef k, CFPropertyListRef *v) { (void)h, (void)k; *v = NULL; return 0; }
static OSStatus HostWrite(AudioServerPlugInHostRef h, CFStringRef k, CFPropertyListRef v) { (void)h, (void)k, (void)v; return 0; }
static OSStatus HostDelete(AudioServerPlugInHostRef h, CFStringRef k) { (void)h, (void)k; return 0; }
static OSStatus HostRequest(AudioServerPlugInHostRef h, AudioObjectID o, UInt64 a, void *i) { (void)h, (void)o, (void)a, (void)i; return 0; }
static const AudioServerPlugInHostInterface kHost = {HostChanged, HostCopy, HostWrite, HostDelete, HostRequest};

static int Load(const char *path) {
  CFURLRef url = CFURLCreateFromFileSystemRepresentation(NULL, (const UInt8 *)path, (CFIndex)strlen(path), true);
  SecStaticCodeRef code = NULL;
  OSStatus s = SecStaticCodeCreateWithPath(url, kSecCSDefaultFlags, &code);
  if (!s) s = SecStaticCodeCheckValidity(code, 7, NULL); // the flags macOS 27's plug-in host uses
  CHECK(s == 0, "signature check: %d", (int)s);

  CFPlugInRef plugin = CFPlugInCreate(NULL, url);
  CFArrayRef factories = plugin ? CFPlugInFindFactoriesForPlugInTypeInPlugIn(kAudioServerPlugInTypeUUID, plugin) : NULL;
  CHECK(factories && CFArrayGetCount(factories) == 1, "one factory");
  if (!factories || CFArrayGetCount(factories) != 1) return 0;
  CFUUIDRef factory = CFArrayGetValueAtIndex(factories, 0);
  CHECK(CFPlugInInstanceCreate(NULL, factory, IUnknownUUID) == NULL, "a wrong type must be refused");
  IUnknownVTbl **u = CFPlugInInstanceCreate(NULL, factory, kAudioServerPlugInTypeUUID);
  CHECK(u != NULL, "instance");
  if (!u) return 0;
  LPVOID other = (LPVOID)1;
  CHECK((*u)->QueryInterface(u, CFUUIDGetUUIDBytes(kAudioServerPlugInTypeUUID), &other) == E_NOINTERFACE && !other, "unknown interface");
  (*u)->QueryInterface(u, CFUUIDGetUUIDBytes(kAudioServerPlugInDriverInterfaceUUID), (LPVOID *)&d);
  CHECK(d != NULL, "driver interface");
  if (!d) return 0;
  ULONG before = (*d)->AddRef(d);
  CHECK((*d)->Release(d) == before - 1, "reference count");
  (*u)->Release(u);
  CHECK((*d)->Initialize(d, &kHost) == 0, "Initialize");
  return 1;
}

// ---- properties ------------------------------------------------------------------------------------

static OSStatus Get(AudioObjectID o, UInt32 sel, UInt32 scope, void *out, UInt32 *size) {
  AudioObjectPropertyAddress a = {sel, scope, 0};
  return (*d)->GetPropertyData(d, o, 0, &a, 0, NULL, *size, size, out);
}
static UInt32 U32(AudioObjectID o, UInt32 sel, UInt32 scope) {
  UInt32 v = 0xDEADBEEF, n = sizeof v;
  OSStatus e = Get(o, sel, scope, &v, &n);
  CHECK(e == 0 && n == 4, "object %u '%s'", o, Code(sel));
  return v;
}
static void Is(AudioObjectID o, UInt32 sel, UInt32 scope, UInt32 want) {
  UInt32 v = U32(o, sel, scope);
  CHECK(v == want, "object %u '%s' '%s' is %u, not %u", o, Code(sel), Code(scope), v, want);
}
static void Text(AudioObjectID o, UInt32 sel, const char *want) {
  CFStringRef s = NULL;
  UInt32 n = sizeof s;
  CHECK(Get(o, sel, G, &s, &n) == 0 && s, "object %u '%s'", o, Code(sel));
  if (!s) return;
  char b[128] = "";
  CFStringGetCString(s, b, sizeof b, kCFStringEncodingUTF8);
  CHECK(strcmp(b, want) == 0, "object %u '%s' is \"%s\"", o, Code(sel), b);
  CFRelease(s);
}
static void List(AudioObjectID o, UInt32 sel, UInt32 scope, UInt32 count, const UInt32 *want) {
  UInt32 v[8] = {0}, n = sizeof v;
  CHECK(Get(o, sel, scope, v, &n) == 0 && n == 4 * count && (count == 0 || !memcmp(v, want, n)), "object %u '%s' '%s': %u bytes", o, Code(sel), Code(scope), n);
}

// What apps and the audio server rely on.
static void Values(void) {
  const UInt32 both[] = {kMic, kSink};
  Is(kPlugIn, 'clas', G, 'aplg'), Is(kPlugIn, 'bcls', G, 'aobj'), Is(kPlugIn, 'stdv', G, 0);
  List(kPlugIn, 'dev#', G, 2, both), List(kPlugIn, 'ownd', G, 2, both), List(kPlugIn, 'box#', G, 0, NULL), List(kPlugIn, 'clk#', G, 0, NULL);
  Text(kPlugIn, 'lmak', "Voice Changer"), Text(kPlugIn, 'rsrc', "");

  Text(kMic, 'uid ', "dev.voicechanger.audio.mic"), Text(kSink, 'uid ', "dev.voicechanger.audio.sink");
  Text(kMic, 'lnam', "Voice Changer Mic"), Text(kSink, 'lnam', "Voice Changer Sink");
  struct { CFStringRef uid; UInt32 id; } uids[] = {{CFSTR("dev.voicechanger.audio.mic"), kMic}, {CFSTR("dev.voicechanger.audio.sink"), kSink}, {CFSTR("other"), 0}, {NULL, 0}};
  for (int i = 0; i < 4; i++) {
    AudioObjectPropertyAddress a = {'uidd', G, 0};
    UInt32 v = 99, n = 4;
    CHECK((*d)->GetPropertyData(d, kPlugIn, 0, &a, sizeof(CFStringRef), &uids[i].uid, 4, &n, &v) == 0 && v == uids[i].id, "UID %d gives %u", i, v);
  }

  for (int k = 0; k < 2; k++) {
    AudioObjectID dev = k ? kSink : kMic, st = k ? kSinkStream : kMicStream;
    UInt32 own = k ? O : I, foreign = k ? I : O;
    Is(dev, 'clas', G, 'adev'), Is(dev, 'bcls', G, 'aobj'), Is(dev, 'stdv', G, kPlugIn);
    List(dev, 'stm#', G, 1, &st), List(dev, 'stm#', own, 1, &st), List(dev, 'stm#', foreign, 0, NULL), List(dev, 'ownd', G, 1, &st);
    List(dev, 'ctrl', G, 0, NULL), List(dev, 'akin', G, 2, both);
    Is(dev, 'tran', G, 'virt'), Is(dev, 'livn', G, 1), Is(dev, 'goin', G, 0), Is(dev, 'hidn', G, (UInt32)k);
    Is(dev, 'dflt', own, !k), Is(dev, 'dflt', foreign, 0), Is(dev, 'sflt', own, 0);
    Is(dev, 'ltnc', own, 0), Is(dev, 'saft', own, 0), Is(dev, 'ring', G, RING), Is(dev, 'clok', G, 'raww'), Is(dev, 'cstb', G, 1);
    CHECK(U32(dev, 'clkd', G) != 0 && U32(dev, 'clkd', G) == U32(kMic, 'clkd', G), "shared clock domain");
    Float64 rate = 0;
    UInt32 n = sizeof rate;
    CHECK(Get(dev, 'nsrt', G, &rate, &n) == 0 && rate == 48000, "rate %f", rate);
    AudioValueRange r[2];
    n = sizeof r;
    CHECK(Get(dev, 'nsr#', G, r, &n) == 0 && n == sizeof *r && r[0].mMinimum == 48000 && r[0].mMaximum == 48000, "rates");
    UInt32 pair[2] = {0};
    n = sizeof pair;
    CHECK(Get(dev, 'dch2', own, pair, &n) == 0 && pair[0] == 1 && pair[1] == 2, "stereo pair");
    union { AudioChannelLayout l; char b[256]; } l;
    n = sizeof l;
    CHECK(Get(dev, 'srnd', own, &l, &n) == 0 && n == offsetof(AudioChannelLayout, mChannelDescriptions) + 2 * sizeof(AudioChannelDescription) && l.l.mNumberChannelDescriptions == 2, "layout of %u bytes", n);

    Is(st, 'clas', G, 'astr'), Is(st, 'bcls', G, 'aobj'), Is(st, 'stdv', G, dev), Is(st, 'sact', G, 1), Is(st, 'sdir', G, !k), Is(st, 'schn', G, 1), Is(st, 'ltnc', G, 0);
    Is(st, 'term', G, k ? 'line' : 'micr');
    for (int p = 0; p < 2; p++) {
      AudioStreamBasicDescription f;
      n = sizeof f;
      CHECK(Get(st, p ? 'pft ' : 'sfmt', G, &f, &n) == 0 && n == sizeof f && f.mSampleRate == 48000 && f.mChannelsPerFrame == 2 && f.mBytesPerFrame == 8 && f.mFormatFlags == 9, "format");
      AudioStreamRangedDescription fs[2];
      n = sizeof fs;
      CHECK(Get(st, p ? 'pfta' : 'sfma', G, fs, &n) == 0 && n == sizeof *fs && !memcmp(&fs[0].mFormat, &f, sizeof f), "formats");
      AudioObjectPropertyAddress a = {p ? 'pft ' : 'sfmt', G, 0};
      CHECK((*d)->SetPropertyData(d, st, 0, &a, 0, NULL, sizeof f, &f) == 0, "setting the current format");
      f.mSampleRate = 44100;
      CHECK((*d)->SetPropertyData(d, st, 0, &a, 0, NULL, sizeof f, &f) != 0, "setting another format");
    }
    AudioObjectPropertyAddress a = {'nsrt', G, 0};
    Float64 same = 48000, wrong = 44100, nan = NAN;
    CHECK((*d)->SetPropertyData(d, dev, 0, &a, 0, NULL, 8, &same) == 0 && (*d)->SetPropertyData(d, dev, 0, &a, 0, NULL, 8, &wrong) != 0 && (*d)->SetPropertyData(d, dev, 0, &a, 0, NULL, 8, &nan) != 0, "rate setting");
  }
  // The class filter of OwnedObjects.
  AudioObjectPropertyAddress a = {'ownd', G, 0};
  UInt32 cls[] = {'astr', 'actl'}, n = 99;
  CHECK((*d)->GetPropertyDataSize(d, kMic, 0, &a, 8, cls, &n) == 0 && n == 4, "streams of the mic: %u", n);
  CHECK((*d)->GetPropertyDataSize(d, kPlugIn, 0, &a, 8, cls, &n) == 0 && n == 0, "streams of the plug-in: %u", n);
}

static const UInt32 kSelectors[] = {
    'bcls', 'clas', 'stdv', 'lnam', 'lmod', 'lmak', 'lchn', 'lccn', 'lcnn', 'ownd', 'iden', 'snum', 'fwvn', 'cust', 'dev#', 'uidd', 'tdev', 'box#', 'uidb', 'clk#', 'uidc', 'rsrc',
    'ctrl', 'uid ', 'muid', 'tran', 'akin', 'clkd', 'livn', 'goin', 'dflt', 'sflt', 'ltnc', 'saft', 'stm#', 'nsrt', 'nsr#', 'icon', 'hidn', 'ring', 'clok', 'cstb', 'dch2', 'srnd',
    'sact', 'sdir', 'term', 'schn', 'sfmt', 'pft ', 'sfma', 'pfta', 'fsiz', 'fsz#', 'slay', 'suse', 'volm', 'mute', 'capp', 'plug', 'oink', 'oisg'};
#define SELECTORS (sizeof kSelectors / sizeof *kSelectors)

// Has, Size and Data must tell one story, and nothing may be written beyond the stated capacity.
static void Consistent(AudioObjectID o, const AudioObjectPropertyAddress *a, UInt32 qs, const void *q, Guarded *g, uint64_t *seed) {
  Boolean has = (*d)->HasProperty(d, o, 0, a), settable = 7;
  UInt32 need = 0xABCD, got = 0xABCD;
  OSStatus e = (*d)->GetPropertyDataSize(d, o, 0, a, qs, q, &need);
  CHECK(has == (e == 0), "object %u '%s': has %d, size error %d", o, Code(a->mSelector), has, (int)e);
  OSStatus s = (*d)->IsPropertySettable(d, o, 0, a, &settable);
  CHECK(has == (s == 0) && (!has || settable <= 1), "object %u '%s': settable", o, Code(a->mSelector));
  if (!has) {
    CHECK((*d)->GetPropertyData(d, o, 0, a, qs, q, 64, &got, g->base) != 0, "data without property");
    return;
  }
  CHECK(need <= g->page, "size %u", need);
  // Exactly enough room, ending at an unmapped page; the bytes before must stay as they were.
  char *p = g->end - need;
  size_t before = need + 32 <= g->page ? 32 : 0;
  memset(p - before, 0xA5, need + before);
  e = (*d)->GetPropertyData(d, o, 0, a, qs, q, need, &got, p);
  CHECK(e == 0 && got == need, "object %u '%s': error %d, %u of %u bytes", o, Code(a->mSelector), (int)e, got, need);
  for (size_t i = 1; i <= before; i++) CHECK((unsigned char)p[-(ptrdiff_t)i] == 0xA5, "wrote before the buffer");
  // Any smaller room: refuse, or fill a shorter list.
  if (need) {
    UInt32 room = (UInt32)(Random(seed) % need);
    got = 0xABCD;
    e = (*d)->GetPropertyData(d, o, 0, a, qs, q, room, &got, g->end - room);
    CHECK(e != 0 || got <= room, "object %u '%s': %u bytes into %u", o, Code(a->mSelector), got, room);
  }
}

static void EveryAddress(void) {
  Guarded g = GuardedNew();
  uint64_t seed = 42;
  UInt32 scopes[] = {G, I, O, kAudioObjectPropertyScopePlayThrough, '****', 0}, elements[] = {0, 1, 2, 3, 0xFFFFFFFF};
  for (AudioObjectID o = 0; o < 8; o++)
    for (size_t i = 0; i < SELECTORS; i++)
      for (int s = 0; s < 6; s++)
        for (int e = 0; e < 5; e++) {
          AudioObjectPropertyAddress a = {kSelectors[i], scopes[s], elements[e]};
          Consistent(o, &a, 0, NULL, &g, &seed);
        }
  munmap(g.base, 2 * g.page);
}

typedef struct { uint64_t seed; long rounds; atomic_bool *stop; } FuzzArgs;

static void *Fuzz(void *arg) {
  FuzzArgs *f = arg;
  uint64_t seed = f->seed;
  Guarded g = GuardedNew(), in = GuardedNew();
  // The host only passes live objects, but not always of the expected type.
  int one = 1;
  CFTypeRef objects[] = {CFSTR("dev.voicechanger.audio.mic"), CFSTR(""), CFSTR("x"), CFNumberCreate(NULL, kCFNumberIntType, &one), NULL};
  for (long r = 0; f->stop ? !atomic_load(f->stop) : r < f->rounds; r++) {
    uint64_t x = Random(&seed), y = Random(&seed);
    AudioObjectID o = x % 16 ? (x >> 8) % 7 : (UInt32)(x >> 32);
    AudioObjectPropertyAddress a = {
        y % 8 ? kSelectors[(y >> 8) % SELECTORS] : (UInt32)(y >> 32),
        (y >> 3) % 8 ? (UInt32[]){G, I, O, '****'}[(y >> 16) % 4] : (UInt32)(x >> 16),
        (y >> 6) % 4 ? 0 : (UInt32)(y >> 24),
    };
    const void *q = NULL;
    UInt32 qs = 0;
    CFTypeRef object = objects[(x >> 20) % 5];
    if ((x >> 24) % 3 == 0) {
      if (a.mSelector == 'uidd') {
        q = &object, qs = sizeof object;
      } else {
        qs = (UInt32)((x >> 28) % 64);
        q = in.end - qs;
        for (UInt32 i = 0; i < qs; i++) in.end[-(int)i - 1] = (char)Random(&seed);
      }
    }
    Consistent(o, &a, qs, q, &g, &seed);
    if ((x >> 40) % 2) {
      UInt32 n = (x >> 41) % 4 ? (UInt32[]){4, 8, 40, 56}[(x >> 44) % 4] : (UInt32)((x >> 46) % 300);
      char *p = in.end - n;
      for (UInt32 i = 0; i < n; i++) p[i] = (char)Random(&seed);
      if (n == sizeof(AudioStreamBasicDescription) && (x >> 50) % 2) {
        UInt32 fs = n;
        if (Get(kMicStream, 'sfmt', G, p, &fs) == 0) p[(x >> 51) % n] ^= 1 << ((x >> 57) % 8);
      }
      (*d)->SetPropertyData(d, o, 0, &a, qs, q, n, p);
    }
    (void)(*d)->HasProperty((AudioServerPlugInDriverRef)(void *)&seed, o, 0, &a); // a foreign driver pointer
  }
  CFRelease(objects[3]);
  munmap(g.base, 2 * g.page), munmap(in.base, 2 * in.page);
  return NULL;
}

// Calls with missing arguments must fail, not crash.
static void Nulls(void) {
  AudioObjectPropertyAddress a = {'lnam', G, 0};
  UInt32 n = 8;
  Float64 s;
  UInt64 h, z;
  char b[64];
  AudioServerPlugInIOCycleInfo c = {0};
  CHECK((*d)->HasProperty(d, kMic, 0, NULL) == 0, "null address");
  CHECK((*d)->GetPropertyDataSize(d, kMic, 0, &a, 0, NULL, NULL) != 0, "null size");
  CHECK((*d)->GetPropertyData(d, kMic, 0, &a, 0, NULL, 8, NULL, b) != 0, "null size");
  CHECK((*d)->GetPropertyData(d, kMic, 0, &a, 0, NULL, 8, &n, NULL) != 0, "null data");
  CHECK((*d)->IsPropertySettable(d, kMic, 0, &a, NULL) != 0, "null flag");
  a.mSelector = 'nsrt';
  CHECK((*d)->SetPropertyData(d, kMic, 0, &a, 0, NULL, 8, NULL) != 0, "null data");
  CHECK((*d)->GetZeroTimeStamp(d, kMic, 1, NULL, &h, &z) != 0 && (*d)->GetZeroTimeStamp(d, kMicStream, 1, &s, &h, &z) != 0, "zero timestamp");
  CHECK((*d)->DoIOOperation(d, kMic, kMicStream, 1, 'read', 16, NULL, b, NULL) != 0, "null cycle");
  CHECK((*d)->DoIOOperation(d, kMic, kMicStream, 1, 'read', 16, &c, NULL, NULL) != 0, "null buffer");
  CHECK((*d)->DoIOOperation(d, kMic, kSinkStream, 1, 'read', 1, &c, b, NULL) != 0, "foreign stream");
  CHECK((*d)->StartIO(d, kMicStream, 1) != 0 && (*d)->StopIO(d, 77, 1) != 0, "IO on something that is no device");
  CHECK((*d)->StopIO(d, kMic, 1) != 0 && U32(kMic, 'goin', G) == 0, "stop without start");
  CHECK((*d)->CreateDevice(d, NULL, NULL, &n) != 0 && (*d)->DestroyDevice(d, kMic) != 0, "device creation");
}

// ---- IO --------------------------------------------------------------------------------------------

typedef struct { float l, r; } Frame;
// Every frame says which sample time it belongs to. Never zero.
static Frame Truth(int64_t t) { return (Frame){(float)((uint64_t)t % 16777213 + 1), (float)-((double)((uint64_t)t % 8388593) + 1)}; }

static void Write(int64_t t, UInt32 n, Frame *b) {
  AudioServerPlugInIOCycleInfo c = {0};
  c.mOutputTime.mSampleTime = (Float64)t;
  for (UInt32 i = 0; i < n; i++) b[i] = Truth(t + i);
  (*d)->DoIOOperation(d, kSink, kSinkStream, 1, kAudioServerPlugInIOOperationWriteMix, n, &c, b, NULL);
}
static void Read(int64_t t, UInt32 n, Frame *b) {
  AudioServerPlugInIOCycleInfo c = {0};
  c.mInputTime.mSampleTime = (Float64)t;
  memset(b, 0x5A, n * sizeof *b);
  (*d)->DoIOOperation(d, kMic, kMicStream, 2, kAudioServerPlugInIOOperationReadInput, n, &c, b, NULL);
}
// Counts frames that are their own truth, silent, or wrong.
typedef struct { long good, silent, wrong; } Tally;
static void Judge(int64_t t, UInt32 n, const Frame *b, Tally *y) {
  for (UInt32 i = 0; i < n; i++) {
    Frame w = Truth(t + i);
    if (b[i].l == w.l && b[i].r == w.r) y->good++;
    else if (b[i].l == 0 && b[i].r == 0) y->silent++;
    else y->wrong++;
  }
}
static Tally ReadAndJudge(int64_t t, UInt32 n) {
  static Frame b[RING * 3];
  Tally y = {0, 0, 0};
  Read(t, n, b);
  Judge(t, n, b, &y);
  return y;
}
#define EXPECT(t, n, g, s)                                                                                       \
  do {                                                                                                           \
    Tally y = ReadAndJudge(t, n);                                                                                \
    CHECK(y.good == (g) && y.silent == (s) && y.wrong == 0, "good %ld silent %ld wrong %ld", y.good, y.silent, y.wrong); \
  } while (0)

static void Loopback(void) {
  static Frame b[RING * 3];
  Boolean w, p;
  for (UInt32 k = 0; k < 2; k++) {
    AudioObjectID dev = k ? kSink : kMic;
    UInt32 ops[] = {'thrd', 'cycl', 'read', 'cinp', 'pinp', 'pout', 'mixo', 'pmix', 'cmix', 'rite'};
    for (int i = 0; i < 10; i++) {
      CHECK((*d)->WillDoIOOperation(d, dev, 1, ops[i], &w, &p) == 0 && p && w == (ops[i] == (k ? 'rite' : 'read')), "'%s'", Code(ops[i]));
    }
  }
  CHECK((*d)->StartIO(d, kSink, 1) == 0 && (*d)->StartIO(d, kMic, 2) == 0 && (*d)->StartIO(d, kMic, 3) == 0, "start");
  CHECK(U32(kMic, 'goin', G) == 1 && U32(kSink, 'goin', G) == 1, "running");

  int64_t t = 1000000;
  EXPECT(t, 512, 0, 512); // nobody has played yet
  Write(t, 512, b);
  EXPECT(t, 512, 512, 0);
  EXPECT(t - 100, 612, 512, 100); // before the first frame
  EXPECT(t + 256, 512, 256, 256); // the sender is late
  for (int i = 1; i < 200; i++) Write(t + 512 * i, 512, b);
  t += 512 * 200;
  EXPECT(t - RING, RING, RING, 0);       // the whole ring
  EXPECT(t - RING - 10, 20, 10, 10);     // one step too old
  EXPECT(t - 3 * RING, RING, 0, RING);   // far too old
  Write(t + 1000, 128, b);               // the sender skipped 1000 frames
  EXPECT(t - 128, 128 + 1000 + 128, 256, 1000);
  t += 1128;
  Write(t + 50 * RING, 64, b);           // and then a very long time
  t += 50 * RING + 64;
  EXPECT(t - RING, RING, 64, RING - 64);
  Write(t, RING * 2 + 7, b);             // a block longer than the ring
  t += RING * 2 + 7;
  EXPECT(t - RING, RING, RING, 0);
  Write(t - 100, 200, b);                // overlapping blocks
  t += 100;
  EXPECT(t - 4096, 4096, 4096, 0);
  Write(t - 5 * RING, 256, b);           // time runs backwards
  EXPECT(t - 5 * RING - 256, 512, 256, 256);
  EXPECT(t - 256, 256, 0, 256);
  t += (int64_t)1 << 40;                 // 265 days of uptime at 48 kHz
  Write(t, 333, b);
  EXPECT(t, 333, 333, 0);

  // Times no clock can have.
  Float64 bad[] = {NAN, INFINITY, -INFINITY, 1e300, -1e300, 9.3e18, -9.3e18, 0x1p52};
  for (int i = 0; i < 8; i++) {
    AudioServerPlugInIOCycleInfo c = {0};
    c.mInputTime.mSampleTime = c.mOutputTime.mSampleTime = bad[i];
    (*d)->DoIOOperation(d, kSink, kSinkStream, 1, 'rite', 128, &c, b, NULL);
    memset(b, 0x5A, 128 * sizeof *b);
    (*d)->DoIOOperation(d, kMic, kMicStream, 2, 'read', 128, &c, b, NULL);
    for (int k = 0; k < 128; k++) CHECK(b[k].l == 0 && b[k].r == 0, "time %g", bad[i]);
  }
  EXPECT(t, 333, 333, 0); // and they changed nothing

  CHECK((*d)->StopIO(d, kSink, 1) == 0 && (*d)->StopIO(d, kMic, 2) == 0 && U32(kMic, 'goin', G) == 1, "one mic client left");
  CHECK((*d)->StopIO(d, kMic, 3) == 0 && U32(kMic, 'goin', G) == 0, "stopped");
}

static void Clock(void) {
  struct mach_timebase_info tb;
  mach_timebase_info(&tb);
  double ticks = 1e9 / 48000 * tb.denom / tb.numer;
  Float64 s0 = -1, s = 0;
  UInt64 h0 = 0, h = 0, seed = 0, first = 0;
  int periods = 0;
  uint64_t until = mach_absolute_time() + (uint64_t)(48000 * ticks * 1.2);
  while (mach_absolute_time() < until) {
    AudioObjectID dev = periods & 1 ? kSink : kMic;
    CHECK((*d)->GetZeroTimeStamp(d, dev, 1, &s, &h, &seed) == 0, "timestamp");
    uint64_t now = mach_absolute_time();
    if (!first) first = seed;
    CHECK(h <= now && now - h < (uint64_t)(ticks * RING) + 24000 && seed == first, "stamp age %llu", now - h);
    if (s0 >= 0 && s != s0) {
      periods++;
      CHECK(s - s0 == RING && fabs((double)(h - h0) - ticks * RING) <= 1, "period of %f frames", s - s0);
    } else if (s0 >= 0) {
      CHECK(h == h0, "same period, same stamp");
    }
    s0 = s, h0 = h;
    usleep(500);
  }
  CHECK(periods >= 3, "%d periods", periods);
}

// Paced by the driver's own clock like the real server: the sink a buffer ahead of now, the mic a
// buffer behind, several mic clients with their own buffer sizes.
static atomic_bool gStop, gStopSink;
typedef struct { UInt32 frames; long cycles, skipped; Tally y; } Client;

static double NowFrames(double ticks) {
  Float64 s;
  UInt64 h, seed;
  (*d)->GetZeroTimeStamp(d, kMic, 1, &s, &h, &seed);
  return s + (double)(mach_absolute_time() - h) / ticks;
}
static double Ticks(void) {
  struct mach_timebase_info tb;
  mach_timebase_info(&tb);
  return 1e9 / 48000 * tb.denom / tb.numer;
}
static void WaitFor(double frames, double ticks) {
  double left;
  while ((left = frames - NowFrames(ticks)) > 0) usleep((useconds_t)(left / 48000 * 1e6 * 0.8) + 1);
}

// The audio server's IO threads are real-time threads; so are these.
static void RealTime(UInt32 frames, double ticks) {
  uint32_t period = (uint32_t)(frames * ticks);
  thread_time_constraint_policy_data_t p = {period, period / 5, period / 2, 1};
  thread_policy_set(mach_thread_self(), THREAD_TIME_CONSTRAINT_POLICY, (thread_policy_t)&p, THREAD_TIME_CONSTRAINT_POLICY_COUNT);
}

static void *PacedSink(void *arg) {
  Client *c = arg;
  double ticks = Ticks();
  RealTime(c->frames, ticks);
  Frame b[4096];
  int64_t t = (int64_t)NowFrames(ticks) + 2 * c->frames;
  while (!atomic_load(&gStopSink)) {
    WaitFor((double)(t - c->frames), ticks);
    if (NowFrames(ticks) > (double)t) { // overload: skip, as the server does
      int64_t next = (int64_t)NowFrames(ticks) + c->frames;
      c->skipped += next - t, t = next;
    }
    Write(t, c->frames, b);
    if (NowFrames(ticks) > (double)t) c->skipped += c->frames; // descheduled while writing: too late as well
    t += c->frames, c->cycles++;
  }
  return NULL;
}
static void *PacedMic(void *arg) {
  Client *c = arg;
  double ticks = Ticks();
  RealTime(c->frames, ticks);
  Frame b[4096];
  int64_t t = (int64_t)NowFrames(ticks) + 9600; // let the sink run in
  while (!atomic_load(&gStop)) {
    WaitFor((double)(t + c->frames), ticks);
    Read(t, c->frames, b);
    Judge(t, c->frames, b, &c->y);
    t += c->frames, c->cycles++;
  }
  return NULL;
}

static void Paced(double seconds) {
  Client sink = {.frames = 128}, mics[3] = {{.frames = 64}, {.frames = 480}, {.frames = 4096}};
  pthread_t s, m[3];
  atomic_store(&gStop, false);
  atomic_store(&gStopSink, false);
  pthread_create(&s, NULL, PacedSink, &sink);
  for (int i = 0; i < 3; i++) pthread_create(&m[i], NULL, PacedMic, &mics[i]);
  usleep((useconds_t)(seconds * 1e6));
  atomic_store(&gStop, true);
  long wrong = 0, good = 0, silent = 0;
  for (int i = 0; i < 3; i++) pthread_join(m[i], NULL), wrong += mics[i].y.wrong, good += mics[i].y.good, silent += mics[i].y.silent;
  atomic_store(&gStopSink, true); // last, or the mics would rightly hear silence
  pthread_join(s, NULL);
  CHECK(wrong == 0 && good > 48000 * seconds, "good %ld wrong %ld", good, wrong);
  // Silence is right only where the sender was late.
  CHECK(silent <= 3 * sink.skipped, "%ld silent frames but only %ld late", silent, sink.skipped);
  printf("  paced: 1 sender, 3 mic clients, %.0f s: %ld frames exact, %ld silent, %ld wrong; %ld sink cycles, %ld frames late\n", seconds, good, silent, wrong, sink.cycles, sink.skipped);
}

// As fast as possible, readers deliberately at the edges of the ring, while other threads fuzz
// properties and start and stop IO. A frame may be silent but never wrong.
static _Atomic int64_t gHead;
static void *RacingSink(void *arg) {
  (void)arg;
  Frame b[600];
  uint64_t seed = 5;
  int64_t t = (int64_t)1 << 42;
  while (!atomic_load(&gStop)) {
    UInt32 n = 1 + (UInt32)(Random(&seed) % 600);
    if (Random(&seed) % 64 == 0) t += (int64_t)(Random(&seed) % 40000);
    Write(t, n, b);
    t += n;
    atomic_store(&gHead, t);
  }
  return NULL;
}
static void *RacingMic(void *arg) {
  Client *c = arg;
  Frame b[4096];
  uint64_t seed = 77 + c->frames;
  while (!atomic_load(&gHead)) usleep(10);
  while (!atomic_load(&gStop)) {
    static const int64_t back[] = {RING, RING - 64, RING + 64, 128, 0, 4096, RING - 600};
    UInt32 n = 1 + (UInt32)(Random(&seed) % c->frames);
    int64_t t = atomic_load(&gHead) - back[Random(&seed) % 7] - (int64_t)(Random(&seed) % 100);
    Read(t, n, b);
    Judge(t, n, b, &c->y);
    c->cycles++;
  }
  return NULL;
}
static void *StartStop(void *arg) {
  uint64_t seed = (uint64_t)(uintptr_t)arg;
  while (!atomic_load(&gStop)) {
    AudioObjectID dev = Random(&seed) % 2 ? kMic : kSink;
    AudioServerPlugInClientInfo ci = {.mClientID = 9, .mProcessID = 1};
    CHECK((*d)->AddDeviceClient(d, dev, &ci) == 0 && (*d)->StartIO(d, dev, 9) == 0, "start");
    CHECK(U32(dev, 'goin', G) == 1, "running");
    CHECK((*d)->StopIO(d, dev, 9) == 0 && (*d)->RemoveDeviceClient(d, dev, &ci) == 0, "stop");
  }
  return NULL;
}

static void Racing(double seconds) {
  Client mics[2] = {{.frames = 256}, {.frames = 4096}};
  FuzzArgs fuzz = {.seed = 1234, .stop = &gStop};
  pthread_t th[6];
  atomic_store(&gStop, false);
  atomic_store(&gHead, 0);
  pthread_create(&th[0], NULL, RacingSink, NULL);
  pthread_create(&th[1], NULL, RacingMic, &mics[0]);
  pthread_create(&th[2], NULL, RacingMic, &mics[1]);
  pthread_create(&th[3], NULL, Fuzz, &fuzz);
  pthread_create(&th[4], NULL, StartStop, (void *)11);
  pthread_create(&th[5], NULL, StartStop, (void *)22);
  usleep((useconds_t)(seconds * 1e6));
  atomic_store(&gStop, true);
  for (int i = 0; i < 6; i++) pthread_join(th[i], NULL);
  long good = mics[0].y.good + mics[1].y.good, silent = mics[0].y.silent + mics[1].y.silent, wrong = mics[0].y.wrong + mics[1].y.wrong;
  CHECK(wrong == 0 && good > 10000 && silent > 0, "good %ld silent %ld wrong %ld", good, silent, wrong);
  CHECK(U32(kMic, 'goin', G) == 0 && U32(kSink, 'goin', G) == 0, "balanced starts and stops");
  printf("  racing: %ld frames exact, %ld silent, %ld wrong in %ld reads\n", good, silent, wrong, mics[0].cycles + mics[1].cycles);
}

int main(int argc, char **argv) {
  if (argc < 2) return fprintf(stderr, "usage: harness BUNDLE [scale]\n"), 2;
  double scale = argc > 2 ? atof(argv[2]) : 1;
  setvbuf(stdout, NULL, _IONBF, 0);
  if (!Load(argv[1])) return printf("cannot load the driver\n"), 1;
  Values(), Nulls(), EveryAddress();
  printf("  properties: %ld checks\n", atomic_load(&gChecks));
  Clock();
  FuzzArgs f = {.seed = 2026, .rounds = (long)(400000 * scale)};
  Fuzz(&f);
  Values(); // fuzzing must not have changed anything
  Loopback();
  Paced(4);
  Racing(4 * scale);
  Values();
  printf("%ld checks, %ld failures\n", atomic_load(&gChecks), atomic_load(&gFailures));
  return atomic_load(&gFailures) != 0;
}
