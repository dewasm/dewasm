# The bundled WASI keeps its state in `.[3]`.
# `args` and `env` are the strings of the guest's arguments and environment.
# `out` is the chunks of bytes written to standard output, kept until the program ends.
# `in` is the bytes of standard input once read, and `pos` how many the guest took.
# A function takes [M, ARGS...] in `.[1]`, M the memory's slot, and leaves its error code there.
