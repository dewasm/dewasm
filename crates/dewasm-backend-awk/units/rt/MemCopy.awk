# requires: rt/Oob, rt/L8, rt/S8
# The ranges may overlap, so a copy to a higher address runs from the end down.
# When the two addresses agree modulo 4, the whole words in the middle move as words.
function Rt_MemCopy(d, s, n,  i, k, j, e) {
  if (d + n > Rt_MS || s + n > Rt_MS) return Rt_Oob()
  if (n == 0 || d == s) return
  if ((d - s) % 4 == 0 && n >= 8) {
    if (d < s) {
      while (d % 4) { Rt_S8(d++, Rt_L8(s++)); n-- }
      e = int(n / 4)
      k = d / 4
      j = s / 4
      for (i = 0; i < e; i++) Rt_M[k + i] = Rt_M[j + i] + 0
      d += 4 * e
      s += 4 * e
      n -= 4 * e
      while (n-- > 0) Rt_S8(d++, Rt_L8(s++))
    } else {
      d += n
      s += n
      while (d % 4) { Rt_S8(--d, Rt_L8(--s)); n-- }
      e = int(n / 4)
      k = d / 4 - 1
      j = s / 4 - 1
      for (i = 0; i < e; i++) Rt_M[k - i] = Rt_M[j - i] + 0
      d -= 4 * e
      s -= 4 * e
      n -= 4 * e
      while (n-- > 0) Rt_S8(--d, Rt_L8(--s))
    }
    return
  }
  if (d < s) {
    for (i = 0; i < n; i++) Rt_S8(d + i, Rt_L8(s + i))
  } else {
    for (i = n - 1; i >= 0; i--) Rt_S8(d + i, Rt_L8(s + i))
  }
}
