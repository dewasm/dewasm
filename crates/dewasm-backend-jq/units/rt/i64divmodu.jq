# requires: rt/i64sub
# [QUOTIENT, REMAINDER] of [A, B] for i64 pairs, unsigned; the divisor is not 0.
# Below 2^53 the operands are exact doubles, and jq's `%` is exact on 64-bit integers.
# A divisor below 2^21 divides the halves in turn, each step below 2^53.
# Any other division takes one quotient bit a step.
def rt_i64divmodu:
  .[0] as [$ah, $al]
  | .[1] as [$bh, $bl]
  | if $ah < 2097152 and $bh < 2097152 then
      ($ah * 4294967296 + $al) as $a
      | ($bh * 4294967296 + $bl) as $b
      | ($a % $b) as $r
      | (($a - $r) / $b) as $q
      | [[($q / 4294967296 | floor), $q % 4294967296], [($r / 4294967296 | floor), $r % 4294967296]]
    elif $bh == 0 and $bl < 2097152 then
      ($ah % $bl) as $r1
      | (($ah - $r1) / $bl) as $qh
      | ($r1 * 4294967296 + $al) as $x
      | ($x % $bl) as $r
      | [[$qh, ($x - $r) / $bl], [0, $r]]
    else
      reduce range(63; -1; -1) as $i ([[0, 0], [0, 0]];
        .[0] as $q
        | .[1] as $r
        | (if $i >= 32 then ($ah / pow(2; $i - 32) | floor) % 2 else ($al / pow(2; $i) | floor) % 2 end)
          as $bit
        | ($r[0] >= 2147483648) as $carry
        | [($r[0] * 2 + ($r[1] / 2147483648 | floor)) % 4294967296, ($r[1] * 2) % 4294967296 + $bit]
          as $r2
        | [($q[0] * 2 + ($q[1] / 2147483648 | floor)) % 4294967296, ($q[1] * 2) % 4294967296] as $q2
        | if $carry or $r2 >= [$bh, $bl] then [[$q2[0], $q2[1] + 1], ([$r2, [$bh, $bl]] | rt_i64sub)]
          else [$q2, $r2]
          end)
    end;
