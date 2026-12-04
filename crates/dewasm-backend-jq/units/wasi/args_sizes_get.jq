# requires: wasi/StringListSizes
def wasi_args_sizes_get: .[1] as [$M, $c, $s] | wasi_StringListSizes(.[3].args | if . == null then [] else . end; $M; $c; $s);
