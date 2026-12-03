# Each step clears the lowest set bit.
def Rt_Popcnt(a: number): number
  var x = a
  var n = 0
  while x != 0
    x = and(x, x - 1)
    n += 1
  endwhile
  return n
enddef
