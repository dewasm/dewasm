# requires: wasi/StringListSizes
def wasi_environ_sizes_get: .[1] as [$M, $c, $s] | wasi_StringListSizes(.[3].env | if . == null then [] else . end; $M; $c; $s);
