# Store the words of TEXT from word K on: TEXT holds decimal words split by commas.
# An empty field is a word of zeros, which is not stored when SKIP is set.
function Rt_DataWords(k, text, skip,  w, n, i) {
  n = split(text, w, ",")
  for (i = 1; i <= n; i++) {
    if (w[i] != "") Rt_M[k + i - 1] = w[i] + 0
    else if (!skip) Rt_M[k + i - 1] = 0
  }
}
