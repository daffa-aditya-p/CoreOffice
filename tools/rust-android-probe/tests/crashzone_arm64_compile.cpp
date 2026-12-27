#include <atomic>
#include <csignal>
#include <type_traits>

#include <comphelper/crashzone.hxx>

struct CoreOfficeArm64CrashZoneProbe final {};

using ExpectedCounter = std::atomic<std::make_unsigned_t<std::sig_atomic_t>>;
using ActualCounterReference =
    decltype(CrashZone<CoreOfficeArm64CrashZoneProbe>::enterCount());

static_assert(std::is_same_v<ActualCounterReference, ExpectedCounter const&>);
static_assert(ExpectedCounter::is_always_lock_free);
