# The world is the array every function takes and returns.
# Slot 0 is the pending branch, 1 the arguments and results, 2 the spilled variables.
# Slot 3 is the WASI state, 4 a request to the glue, 5 the glue's own, 6 the byte AND table.
# Slot 7 holds the arguments of a runtime helper that writes the world; instances follow.
