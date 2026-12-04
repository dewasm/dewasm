# The exit carries the world, so the output kept so far is still written.
def wasi_proc_exit: error({"wasm": "exit", "code": .[1][1], "world": .});
