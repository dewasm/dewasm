# An i64 with its sign bit flipped, which maps the signed order onto jq's array order.
def rt_i64flip: [(.[0] + 2147483648) % 4294967296, .[1]];
