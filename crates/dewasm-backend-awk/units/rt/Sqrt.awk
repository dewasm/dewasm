# gawk warns on a negative argument to `sqrt`, so a negative X gives NaN here first.
function Rt_Sqrt(x) {
  return x < 0 ? Rt_NAN : sqrt(x)
}
