# requires: rt/quiet_nan
def fceil(x)
  return quiet_nan(x) if x.nan?
  # Every double of magnitude 2**52 or more, infinity included, is an integer already.
  # Returning it here keeps the result from passing through a Bignum.
  return x if x.abs >= 4503599627370496.0
  return x if x == 0.0 # preserves -0.0
  r = x.ceil
  r == 0 && x < 0.0 ? -0.0 : r.to_f
end
