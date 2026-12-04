# requires: rt/s32
# The signed remainder of [A, B]; jq's `%` takes the sign of the dividend, as wasm does.
def rt_rems32:
  ((.[0] | rt_s32) % (.[1] | rt_s32)) | if . < 0 then . + 4294967296 else . end;
