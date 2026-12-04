# requires: rt/s32
# [A, N] shifted right by N in [0, 64), signed.
def rt_i64shrs:
  .[0] as [$h, $l]
  | .[1] as $n
  | ($h | rt_s32) as $sh
  | if $n == 0 then [$h, $l]
    elif $n >= 32 then
      [(if $sh < 0 then 4294967295 else 0 end),
       ($sh / pow(2; $n - 32) | floor | if . < 0 then . + 4294967296 else . end)]
    else
      [($sh / pow(2; $n) | floor | if . < 0 then . + 4294967296 else . end),
       ($l / pow(2; $n) | floor) + ($h % pow(2; $n)) * pow(2; 32 - $n)]
    end;
