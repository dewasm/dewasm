# The trailing zero bits of an i32, by halving search.
def rt_ctz32:
  if . == 0 then 32
  else
    reduce (16, 8, 4, 2, 1) as $k
      ([., 0];
       if .[0] % pow(2; $k) == 0 then [.[0] / pow(2; $k), .[1] + $k] else . end)
    | .[1]
  end;
