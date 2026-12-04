# requires: rt/f2i64
# The time in nanoseconds since the epoch, as an i64; `now` has microseconds at best.
# jq has no monotonic clock, so every clock reads this one.
def wasi_Now: now * 1000000000 | floor | rt_f2i64;
