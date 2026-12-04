# A trap carries the world, so the code that catches it keeps the state the guest left.
def rt_trap($msg): error({"wasm": "trap", "msg": $msg, "world": .});
