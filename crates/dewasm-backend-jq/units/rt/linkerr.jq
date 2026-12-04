# A link error carries the world, though the instance it belongs to stays unfinished.
def rt_linkerr($msg): error({"wasm": "link", "msg": $msg, "world": .});
